//! Opt-in REST aliases for existing public native operations. This module
//! translates bounded HTTP input into the existing wire envelope; it does
//! not authenticate, query, authorize, execute, or create a second engine.
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::{Map, Value, json};
use spike_v2_read::id_wire::{IdWire, id_cast, parse_typed_id};
use std::collections::{BTreeMap, BTreeSet};

const PREFIX: &str = "/rest";
const MAX_ROUTES: usize = 128;
const MAX_TARGET: usize = 4096;
const MAX_SEGMENTS: usize = 16;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RestRoute {
    /// GET, declared native keyed read, path and query keys use input names.
    Read { path: String, operation: String },
    /// POST, one declared public transition and one {id} target.
    Apply { path: String, transition: String },
    /// POST, one declared public create; JSON object contains create values.
    Create { path: String, resource: String },
}

impl RestRoute {
    pub fn path(&self) -> &str {
        match self {
            Self::Read { path, .. } | Self::Apply { path, .. } | Self::Create { path, .. } => path,
        }
    }

    pub fn method(&self) -> &'static str {
        match self {
            Self::Read { .. } => "GET",
            _ => "POST",
        }
    }

    pub(crate) fn canonical_path(&self) -> &'static str {
        match self {
            Self::Read { .. } => "/operation",
            _ => "/apply",
        }
    }

    pub(crate) fn write(&self) -> bool {
        !matches!(self, Self::Read { .. })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Part<'a> {
    Literal(&'a str),
    Parameter(&'a str),
}

fn identifier(s: &str) -> bool {
    let mut bytes = s.bytes();
    s.len() <= 64 && bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_') && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn template(path: &str) -> Result<Vec<Part<'_>>, &'static str> {
    if !path.starts_with("/rest/") || path.len() > 256 {
        return Err("REST route path must be a bounded /rest/ path");
    }
    let mut params = BTreeSet::new();
    let mut out = Vec::new();
    for part in path.strip_prefix('/').unwrap_or("").split('/') {
        if let Some(name) = part.strip_prefix('{').and_then(|p| p.strip_suffix('}')) {
            if !identifier(name) || !params.insert(name) {
                return Err("REST path has an invalid or duplicate parameter");
            }
            out.push(Part::Parameter(name));
        } else if !part.is_empty() && part.len() <= 64 && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
            out.push(Part::Literal(part));
        } else {
            return Err("REST path has an invalid literal segment");
        }
    }
    if out.len() < 2 || out.len() > MAX_SEGMENTS {
        return Err("REST route segment count out of range");
    }
    Ok(out)
}

fn parameters(parts: &[Part<'_>]) -> BTreeSet<String> {
    parts
        .iter()
        .filter_map(|p| match p {
            Part::Parameter(name) => Some((*name).to_owned()),
            _ => None,
        })
        .collect()
}

/// Reserve /rest only on opt-in deployments. Empty configuration preserves
/// the old static/file/webhook namespaces and existing response bytes.
pub(crate) fn namespace(path: &str) -> bool {
    let path = path.split_once('?').map_or(path, |(path, _)| path);
    path == PREFIX || path.starts_with("/rest/")
}

pub(crate) fn overlaps_namespace(path: &str) -> bool {
    path == "/" || namespace(path) || PREFIX.strip_prefix(path).is_some_and(|tail| tail.starts_with('/'))
}

/// Shared static namespace and adapter gate used by startup and offline tooling.
pub fn validate_context<'a>(routes: &[RestRoute], occupied: impl IntoIterator<Item = &'a str>, relational: bool) -> Result<(), &'static str> {
    if routes.is_empty() {
        return Ok(());
    }
    if occupied.into_iter().any(overlaps_namespace) {
        return Err("REST routes conflict with an existing mount or webhook namespace");
    }
    if relational && routes.iter().any(|route| route.method() == "GET") {
        return Err("REST native keyed read is not supported by this relational adapter");
    }
    Ok(())
}

pub fn validate_routes(routes: &[RestRoute]) -> Result<(), &'static str> {
    if routes.len() > MAX_ROUTES {
        return Err("REST route count exceeds 128");
    }
    for (index, route) in routes.iter().enumerate() {
        let parts = template(route.path())?;
        let names = parameters(&parts);
        match route {
            RestRoute::Read { operation, .. } if !identifier(operation) => return Err("REST operation name is invalid"),
            RestRoute::Apply { transition, .. }
                if transition.split_once('.').is_none_or(|(r, t)| !identifier(r) || !identifier(t)) || names.len() != 1 || !names.contains("id") =>
            {
                return Err("REST apply requires one {id} path parameter and a declared Resource.transition");
            }
            RestRoute::Create { resource, .. } if !identifier(resource) || !names.is_empty() => {
                return Err("REST create requires a literal path and a declared resource");
            }
            _ => {}
        }
        for old in &routes[..index] {
            if old.method() != route.method() {
                continue;
            }
            let previous = template(old.path())?;
            if previous.len() == parts.len()
                && previous.iter().zip(&parts).all(|(a, b)| match (a, b) {
                    (Part::Literal(a), Part::Literal(b)) => a == b,
                    _ => true,
                })
            {
                return Err("REST routes have overlapping paths for the same method");
            }
        }
    }
    Ok(())
}

/// Operator declaration is validated against real compiled facts at startup,
/// not inferred from a caller's URL/body. Every selected target remains
/// subject to its original public execution contract at request time.
pub fn validate_facts(routes: &[RestRoute], facts: &Value) -> Result<(), &'static str> {
    validate_routes(routes)?;
    for route in routes {
        match route {
            RestRoute::Read { operation, path } => {
                let op = &facts["operations"][operation];
                if op["kind"] != "read"
                    || op["effect"] != "none"
                    || op["internal"] == true
                    || op["nativePlan"]["kind"] != "keyed"
                    || !op["implementation"].as_str().is_some_and(str::is_empty)
                    || !op["access"].as_object().is_some_and(|v| v.is_empty())
                    || !op["dependencies"]["worker"].as_array().is_some_and(|v| v.is_empty())
                {
                    return Err("REST read must name a public checked worker-free keyed read operation");
                }
                let inputs = op["input"].as_array().ok_or("REST operation input facts must be a record")?;
                let key = &op["nativePlan"]["key"];
                let resource = op["nativePlan"]["resource"].as_str().filter(|name| identifier(name)).ok_or("REST native source invalid")?;
                let name = key["input"].as_str().filter(|name| identifier(name)).ok_or("REST native key input invalid")?;
                if inputs.len() != 1
                    || inputs[0][0].as_str() != Some(name)
                    || inputs[0][1] != format!("Id<{resource}>")
                    || key["field"] != "id"
                    || op["deadlineMs"] != 2000
                    || !facts["resources"][resource].is_object()
                {
                    return Err("REST read requires the compiler's exact one non-null typed Id keyed plan");
                }
                let names = parameters(&template(path)?);
                if names.len() > 1 || (!names.is_empty() && !names.contains(name)) {
                    return Err("REST path parameter must name the native operation key");
                }
            }
            RestRoute::Apply { transition, .. } => {
                let (resource, name) = transition.split_once('.').ok_or("REST transition name invalid")?;
                let res = &facts["resources"][resource];
                let expose = &res["exposeApply"][name];
                if !res["transitions"][name].is_object()
                    || !expose.is_object()
                    || expose["internal"] == true
                    || !expose["target"].as_array().is_some_and(|targets| targets.iter().any(|t| t == "id"))
                {
                    return Err("REST apply must name a public id-target transition");
                }
            }
            RestRoute::Create { resource, .. } => {
                let expose = &facts["resources"][resource]["exposeCreate"];
                if !expose.is_object()
                    || expose["internal"] == true
                    || !expose["fields"].as_array().is_some_and(|fields| fields.iter().all(Value::is_string))
                {
                    return Err("REST create must name a public declared create contract");
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum LookupError {
    InvalidTarget,
    NotFound,
    MethodNotAllowed(&'static str),
}

pub(crate) struct Match<'a> {
    pub(crate) route: &'a RestRoute,
    path: BTreeMap<String, String>,
    query: BTreeMap<String, String>,
}

fn decode(value: &str, query: bool) -> Result<String, LookupError> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    fn hex(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            let hi = bytes.get(i + 1).and_then(|b| hex(*b)).ok_or(LookupError::InvalidTarget)?;
            let lo = bytes.get(i + 2).and_then(|b| hex(*b)).ok_or(LookupError::InvalidTarget)?;
            out.push(16 * hi + lo);
            i += 3;
        } else {
            out.push(if query && b == b'+' { b' ' } else { b });
            i += 1;
        }
    }
    let decoded = String::from_utf8(out).map_err(|_| LookupError::InvalidTarget)?;
    if decoded.chars().any(char::is_control)
        || (!query && (decoded.is_empty() || decoded == "." || decoded == ".." || decoded.contains(['/', '\\', '%', '?', '#'])))
    {
        return Err(LookupError::InvalidTarget);
    }
    Ok(decoded)
}

pub(crate) fn lookup<'a>(routes: &'a [RestRoute], method: &str, target: &str) -> Result<Match<'a>, LookupError> {
    if target.len() > MAX_TARGET || !target.is_ascii() || target.contains('#') || !namespace(target) {
        return Err(LookupError::InvalidTarget);
    }
    let (path, query) = target.split_once('?').map_or((target, None), |(p, q)| (p, Some(q)));
    let parts: Vec<String> =
        path.strip_prefix('/').ok_or(LookupError::InvalidTarget)?.split('/').map(|p| decode(p, false)).collect::<Result<_, _>>()?;
    if parts.len() > MAX_SEGMENTS {
        return Err(LookupError::InvalidTarget);
    }
    let mut query_values = BTreeMap::new();
    if let Some(query) = query {
        if query.is_empty() {
            return Err(LookupError::InvalidTarget);
        }
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=').ok_or(LookupError::InvalidTarget)?;
            let name = decode(k, true)?;
            if !identifier(&name) || query_values.insert(name, decode(v, true)?).is_some() || query_values.len() > 64 {
                return Err(LookupError::InvalidTarget);
            }
        }
    }
    let mut allowed_get = false;
    let mut allowed_post = false;
    for route in routes {
        let spec = template(route.path()).map_err(|_| LookupError::InvalidTarget)?;
        if spec.len() != parts.len() {
            continue;
        }
        let mut path_values = BTreeMap::new();
        let matches = spec.iter().zip(&parts).all(|(part, value)| match part {
            Part::Literal(s) => *s == value.as_str(),
            Part::Parameter(name) => {
                path_values.insert((*name).to_owned(), value.clone());
                true
            }
        });
        if !matches {
            continue;
        }
        if route.method() == method {
            return Ok(Match { route, path: path_values, query: query_values });
        }
        allowed_get |= route.method() == "GET";
        allowed_post |= route.method() == "POST";
    }
    match (allowed_get, allowed_post) {
        (true, true) => Err(LookupError::MethodNotAllowed("GET, POST")),
        (true, false) => Err(LookupError::MethodNotAllowed("GET")),
        (false, true) => Err(LookupError::MethodNotAllowed("POST")),
        _ => Err(LookupError::NotFound),
    }
}

fn id_value(facts: &Value, ty: &str, text: &str, wire: IdWire) -> Result<Value, &'static str> {
    let value = if id_cast(facts, ty) == "uuid" {
        json!(text)
    } else if wire == IdWire::SafeNumber {
        let number = text.parse::<i64>().map_err(|_| "REST Id must match the selected wire")?;
        if number.to_string() != text {
            return Err("REST Id must use canonical decimal text");
        }
        json!(number)
    } else {
        if text.len() > 1 && text.starts_with('0') {
            return Err("REST Id must use canonical decimal text");
        }
        json!(text)
    };
    parse_typed_id(facts, ty, &value, wire).map_err(|_| "REST Id must match the selected wire")?;
    Ok(value)
}

impl Match<'_> {
    /// Only call after the shared authentication, tenant, admission and
    /// exact contract gate. The returned envelope runs in the normal path.
    pub(crate) fn bind(&self, facts: &Value, wire: IdWire, body: Value, key: Option<&str>) -> Result<Value, &'static str> {
        match self.route {
            RestRoute::Read { operation, .. } => {
                if key.is_some() {
                    return Err("REST GET does not accept an idempotency key");
                }
                let op = &facts["operations"][operation];
                let key = op["nativePlan"]["key"]["input"].as_str().ok_or("REST native operation key invalid")?;
                let ty = op["input"][0][1].as_str().ok_or("REST operation key type invalid")?;
                let text = match self.path.get(key) {
                    Some(text) if self.query.is_empty() => text,
                    None if self.path.is_empty() && self.query.len() == 1 => self.query.get(key).ok_or("REST required native key missing")?,
                    _ => return Err("REST GET accepts its declared key exactly once, in path or query as configured"),
                };
                let mut input = Map::new();
                input.insert(key.to_owned(), id_value(facts, ty, text, wire)?);
                Ok(json!({"operation":operation,"input":input}))
            }
            RestRoute::Apply { transition, .. } => {
                if !self.query.is_empty() {
                    return Err("REST apply does not accept query parameters");
                }
                let key = key.filter(|k| super::valid_key(k)).ok_or("REST write requires one valid Idempotency-Key")?;
                let (resource, _) = transition.split_once('.').ok_or("REST transition invalid")?;
                let target = id_value(facts, &format!("Id<{resource}>"), self.path.get("id").ok_or("REST id missing")?, wire)?;
                let mut request = body.as_object().cloned().ok_or("REST apply body must be a JSON object")?;
                if request.keys().any(|n| !matches!(n.as_str(), "values" | "expect" | "input")) {
                    return Err("REST apply body accepts only values, expect and input");
                }
                request.insert("apply".into(), json!(transition));
                request.insert("target".into(), json!({"ids":[target]}));
                Ok(json!({"key":key,"request":request}))
            }
            RestRoute::Create { resource, .. } => {
                if !self.query.is_empty() || !self.path.is_empty() {
                    return Err("REST create does not accept query/path inputs");
                }
                let key = key.filter(|k| super::valid_key(k)).ok_or("REST write requires one valid Idempotency-Key")?;
                let values = body.as_object().ok_or("REST create body must be a JSON object")?;
                let allowed = facts["resources"][resource]["exposeCreate"]["fields"].as_array().ok_or("REST create facts invalid")?;
                if values.keys().any(|n| !allowed.iter().any(|v| v.as_str() == Some(n.as_str()))) {
                    return Err("REST create body contains a field outside the public create contract");
                }
                Ok(json!({"key":key,"request":{"atomic":[{"create":resource,"values":values}]}}))
            }
        }
    }
}

// REST object keys must be unambiguous, including nested values and decoded
// Unicode escapes; do not leak the offending key/value in the response.
struct Unique;
struct UniqueVisitor;
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_any(UniqueVisitor)
    }
}
impl<'de> de::Visitor<'de> for UniqueVisitor {
    type Value = Unique;
    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("unique JSON keys")
    }
    fn visit_bool<E: de::Error>(self, _: bool) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_i64<E: de::Error>(self, _: i64) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_u64<E: de::Error>(self, _: u64) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_f64<E: de::Error>(self, _: f64) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_str<E: de::Error>(self, _: &str) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_unit<E: de::Error>(self) -> Result<Unique, E> {
        Ok(Unique)
    }
    fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Unique, A::Error> {
        while seq.next_element::<Unique>()?.is_some() {}
        Ok(Unique)
    }
    fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Unique, A::Error> {
        let mut keys = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !keys.insert(key) {
                return Err(de::Error::custom("duplicate object key"));
            }
            map.next_value::<Unique>()?;
        }
        Ok(Unique)
    }
}

pub(crate) fn parse_json(raw: &[u8]) -> Result<Value, &'static str> {
    serde_json::from_slice::<Unique>(raw).map_err(|_| "REST JSON must have unique object keys")?;
    serde_json::from_slice(raw).map_err(|_| "REST JSON is invalid")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Value {
        json!({
            "resources":{
                "Item":{"idKind":"number","fields":{"id":{"ty":"Id<Item>"},"title":{"ty":"Text"}},
                    "transitions":{"archive":{},"secret":{}},
                    "exposeApply":{"archive":{"target":["id"]},"secret":{"target":["id"],"internal":true}},
                    "exposeCreate":{"fields":["title"]}},
                "Hidden":{"idKind":"number","fields":{"id":{"ty":"Id<Hidden>"}}}
            },
            "operations":{"inspect":{"kind":"read","effect":"none","implementation":"","access":{},"deadlineMs":2000,
                "dependencies":{"worker":[]},"nativePlan":{"kind":"keyed","resource":"Item","key":{"input":"item","field":"id"}},
                "input":[["item","Id<Item>"]]},
                "worker":{"kind":"read","effect":"none","implementation":"x.run","access":{}}}
        })
    }

    fn routes() -> Vec<RestRoute> {
        serde_json::from_value(json!([
            {"kind":"read","path":"/rest/items/{item}","operation":"inspect"},
            {"kind":"read","path":"/rest/by-key","operation":"inspect"},
            {"kind":"apply","path":"/rest/items/{id}","transition":"Item.archive"},
            {"kind":"create","path":"/rest/items","resource":"Item"}
        ]))
        .unwrap()
    }

    #[test]
    fn configured_method_path_and_fixed_public_targets_are_validated_before_listen() {
        let f = facts();
        let r = routes();
        assert!(validate_facts(&r, &f).is_ok());
        assert!(validate_facts(&[], &f).is_ok());
        for input in [
            json!([{"kind":"read","path":"/read","operation":"inspect"}]),
            json!([{"kind":"read","path":"/rest/{wrong}","operation":"inspect"}]),
            json!([{"kind":"read","path":"/rest/{item}/{item}","operation":"inspect"}]),
            json!([{"kind":"read","path":"/rest/{item}","operation":"worker"}]),
            json!([{"kind":"read","path":"/rest/{item}","operation":"inspect"},{"kind":"read","path":"/rest/fixed","operation":"inspect"}]),
            json!([{"kind":"apply","path":"/rest/items/{id}","transition":"Item.secret"}]),
            json!([{"kind":"apply","path":"/rest/items/{different}","transition":"Item.archive"}]),
            json!([{"kind":"create","path":"/rest/items/{id}","resource":"Item"}]),
            json!([{"kind":"create","path":"/rest/items","resource":"Hidden"}]),
        ] {
            let routes: Vec<RestRoute> = serde_json::from_value(input).unwrap();
            assert!(validate_facts(&routes, &f).is_err());
        }
        assert!(serde_json::from_value::<RestRoute>(json!({"kind":"read","path":"/rest/{item}","operation":"inspect","bypass_auth":true})).is_err());
        let mut stale = f.clone();
        stale["operations"]["inspect"]["input"] = json!([["item", "Text"]]);
        assert!(validate_facts(&r, &stale).is_err());
        assert!(overlaps_namespace("/rest") && overlaps_namespace("/rest/a") && overlaps_namespace("/"));
        assert!(!overlaps_namespace("/restaurant") && !overlaps_namespace("/static"));
    }

    #[test]
    fn bounded_alias_path_query_types_and_exact_normalized_wire_envelopes() {
        let f = facts();
        let r = routes();
        for (wire, id) in [(IdWire::SafeNumber, json!(13)), (IdWire::DecimalString, json!("13"))] {
            for target in ["/rest/items/13", "/rest/items/%31%33", "/rest/by-key?item=13"] {
                assert_eq!(
                    lookup(&r, "GET", target).unwrap().bind(&f, wire, json!({}), None).unwrap(),
                    json!({"operation":"inspect","input":{"item":id}})
                );
            }
            let apply = lookup(&r, "POST", "/rest/items/13").unwrap();
            assert_eq!(
                apply.bind(&f, wire, json!({}), Some("request-1")).unwrap(),
                json!({"key":"request-1","request":{"apply":"Item.archive","target":{"ids":[id]}}})
            );
            let create = lookup(&r, "POST", "/rest/items").unwrap();
            assert_eq!(
                create.bind(&f, wire, json!({"title":"item"}), Some("write-1")).unwrap(),
                json!({"key":"write-1","request":{"atomic":[{"create":"Item","values":{"title":"item"}}]}})
            );
            for body in [json!({"apply":"Item.secret"}), json!({"target":{"where":[]}}), json!({"key":"caller"})] {
                assert!(apply.bind(&f, wire, body, Some("k")).is_err());
            }
            assert!(apply.bind(&f, wire, json!({}), None).is_err());
            assert!(create.bind(&f, wire, json!({"title":"item","hidden":true}), Some("k")).is_err());
        }
        for target in [
            "/rest/items/01",
            "/rest/items/1?item=1",
            "/rest/items/1?other=1",
            "/rest/by-key",
            "/rest/by-key?other=1",
            "/rest/by-key?item=9007199254740992",
        ] {
            assert!(lookup(&r, "GET", target).unwrap().bind(&f, IdWire::SafeNumber, json!({}), None).is_err(), "{target}");
        }
        for target in [
            "/rest/items/a%2Fb",
            "/rest/items/%2e%2e",
            "/rest/items/%25",
            "/rest/items/%00",
            "/rest/items/%ZZ",
            "/rest/items/%FF",
            "/rest/by-key?item=1&%69tem=2",
            "/rest/by-key?item",
            "/rest/items/1#x",
        ] {
            assert!(matches!(lookup(&r, "GET", target), Err(LookupError::InvalidTarget)), "{target}");
        }
        assert!(matches!(lookup(&r, "DELETE", "/rest/items/1"), Err(LookupError::MethodNotAllowed("GET, POST"))));
        assert!(matches!(lookup(&r, "GET", "/rest/missing"), Err(LookupError::NotFound)));
        assert!(parse_json(br#"{"values":{"title":"first","title":"second"}}"#).is_err());
        assert!(parse_json(br#"{"values":{"title":"first","\u0074itle":"second"}}"#).is_err());
        assert!(parse_json(br#"{"values":{"title":null}}"#).is_ok());
    }
}
