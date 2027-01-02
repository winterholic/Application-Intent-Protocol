//! Local worker authoring types over checked facts. Never used by a deployed
//! worker, public declarations, or default caller binding/fingerprint.
use crate::{
    aggregate_sidecar::Language,
    canonical::{self, Base, WireType},
    create_fields, may_be_null,
};
use serde_json::Value;
use spike_v1_fixture::contract_metadata::IdWire;
use std::{collections::BTreeMap, fmt::Write};

pub const VERSION: &str = "aip-worker-author/1";
type Result<T> = std::result::Result<T, &'static str>;
const BAD: &str = "Unsupported worker authoring contract";
#[derive(Clone)]
struct Field {
    name: String,
    ty: WireType,
    optional: bool,
}
struct Render {
    lang: Language,
    wire: IdWire,
    types: String,
    next: usize,
}
impl Render {
    fn ts(&self) -> bool {
        matches!(self.lang, Language::Ts)
    }
    fn literal(&self, values: &[String]) -> String {
        if values.is_empty() {
            return if self.ts() { "never" } else { "Never" }.into();
        }
        let items = values.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>();
        if self.ts() {
            items.join(" | ")
        } else {
            format!("Literal[{}]", items.join(", "))
        }
    }
    fn null(&self) -> &'static str {
        if self.ts() {
            "null"
        } else {
            "None"
        }
    }
    fn missing(&self) -> &'static str {
        if self.ts() {
            "undefined"
        } else {
            "None"
        }
    }
    fn string(&self) -> &'static str {
        if self.ts() {
            "string"
        } else {
            "str"
        }
    }
    fn number(&self) -> &'static str {
        if self.ts() {
            "number"
        } else {
            "int"
        }
    }
    fn list(&self, t: &str) -> String {
        if self.ts() {
            format!("readonly ({t})[]")
        } else {
            format!("list[{t}]")
        }
    }
    fn union(&self, a: &str, b: &str) -> String {
        format!("{a} | {b}")
    }
    fn unique(&mut self, prefix: &str) -> String {
        self.next += 1;
        format!("{prefix}{}", self.next)
    }
    fn value(&mut self, ty: &WireType) -> Result<String> {
        let mut value = match &ty.base {
            Base::Text | Base::Email | Base::Url | Base::Time | Base::Date | Base::Int64 | Base::Decimal { .. } => self.string().into(),
            Base::Int => self.number().into(),
            Base::Float => if self.ts() { "number" } else { "float" }.into(),
            Base::Bool => if self.ts() { "boolean" } else { "bool" }.into(),
            Base::Json => "JsonValue".into(),
            Base::Id { uuid, .. } => if *uuid || self.wire == IdWire::DecimalString { self.string() } else { self.number() }.into(),
            Base::Enum { values: Some(values), .. } if !values.is_empty() => self.literal(values),
            Base::List { element, .. } => {
                let item = self.value(element)?;
                self.list(&item)
            }
            Base::Record { fields, .. } => {
                let name = self.unique("RecordValue");
                let fields = fields.iter().map(|f| Field { name: f.name.clone(), ty: f.ty.clone(), optional: f.optional }).collect::<Vec<_>>();
                self.record(&name, &fields, false)?;
                name
            }
            _ => return Err(BAD),
        };
        if ty.nullable {
            value = self.union(&value, self.null());
        }
        Ok(value)
    }
    fn alias(&mut self, name: &str, value: &str) {
        if self.ts() {
            writeln!(self.types, "export type {name} = {value};").unwrap();
        } else {
            writeln!(self.types, "{name} = {value}").unwrap();
        }
    }
    // Field names are always quoted by the generator. Nested typed records
    // are emitted first, so Python aliases never refer to an undefined name.
    fn record_raw(&mut self, name: &str, fields: &[(String, String, bool)]) {
        if self.ts() {
            if fields.is_empty() {
                self.alias(name, "Record<string, never>");
                return;
            }
            let members = fields.iter().map(|(n, t, o)| format!("readonly {n:?}{}: {t}", if *o { "?" } else { "" })).collect::<Vec<_>>().join("; ");
            self.alias(name, &format!("{{ {members} }}"));
        } else {
            let members = fields
                .iter()
                .map(|(n, t, o)| format!("{n:?}: {}", if *o { format!("NotRequired[{t}]") } else { t.clone() }))
                .collect::<Vec<_>>()
                .join(", ");
            writeln!(self.types, "{name} = TypedDict({name:?}, {{{members}}})").unwrap();
        }
    }
    fn record(&mut self, name: &str, fields: &[Field], partial: bool) -> Result<()> {
        let rows = fields.iter().map(|f| Ok((f.name.clone(), self.value(&f.ty)?, partial || f.optional))).collect::<Result<Vec<_>>>()?;
        self.record_raw(name, &rows);
        Ok(())
    }
    // PATCH requires a nonempty subset of the declared fields, not an
    // optional dictionary that accidentally admits an empty patch.
    fn patch(&mut self, name: &str, fields: &[Field]) -> Result<()> {
        if fields.is_empty() {
            return Err(BAD);
        }
        let mut cases = Vec::new();
        for focus in fields {
            let case = self.unique("PatchChoice");
            let rows = fields.iter().map(|f| Field { name: f.name.clone(), ty: f.ty.clone(), optional: f.name != focus.name }).collect::<Vec<_>>();
            self.record(&case, &rows, false)?;
            cases.push(case);
        }
        self.alias(name, &cases.join(" | "));
        Ok(())
    }
    fn protocol(&mut self, name: &str, methods: &BTreeMap<String, Vec<(String, String)>>) {
        if self.ts() {
            writeln!(self.types, "export interface {name} {{").unwrap();
            for (method, overloads) in methods {
                for (args, out) in overloads {
                    writeln!(self.types, "  {method}({args}): Promise<{out}>;").unwrap();
                }
            }
            self.types.push_str("}\n");
        } else {
            writeln!(self.types, "class {name}(Protocol):").unwrap();
            for (method, overloads) in methods {
                for (args, out) in overloads {
                    if overloads.len() > 1 {
                        self.types.push_str("    @overload\n");
                    }
                    writeln!(self.types, "    async def {method}(self, {args}, /) -> {out}: ...").unwrap();
                }
            }
            if methods.is_empty() {
                self.types.push_str("    pass\n");
            }
        }
    }
}

fn names(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
}
fn callable(facts: &Value, v: &Value) -> Result<Vec<Field>> {
    v.as_array()
        .ok_or(BAD)?
        .iter()
        .map(|f| Ok(Field { name: f[0].as_str().ok_or(BAD)?.to_owned(), ty: canonical::parse(facts, f[1].as_str().ok_or(BAD)?), optional: false }))
        .collect()
}
fn stored(facts: &Value, rf: &Value, fields: &[String], create: bool) -> Result<Vec<Field>> {
    fields
        .iter()
        .map(|name| {
            let f = &rf["fields"][name];
            let ty = canonical::parse(facts, f["ty"].as_str().ok_or(BAD)?);
            let optional = create && (ty.nullable || f["databaseDefault"] == true || f.get("default").is_some());
            Ok(Field { name: name.clone(), ty, optional })
        })
        .collect()
}
fn id(facts: &Value, res: &str) -> WireType {
    canonical::parse(facts, &format!("Id<{res}>"))
}
fn member<'a>(facts: &'a Value, name: &str) -> Result<(&'a Value, &'static str)> {
    if let Some((res, ext)) = name.split_once('.') {
        let value = facts["resources"][res]["extensions"].get(ext).ok_or(BAD)?;
        match value["kind"].as_str() {
            Some("read") => Ok((value, "read-extension")),
            Some("write") => Ok((value, "write-extension")),
            _ => Err(BAD),
        }
    } else {
        let value = facts["operations"].get(name).ok_or(BAD)?;
        // A graph/native operation has no app-owned Worker implementation.
        if value["workflow"].is_object()
            || value["dependencies"]["nativePlan"].is_object()
            || value["implementation"].as_str().is_none_or(str::is_empty)
        {
            return Err(BAD);
        }
        match value["kind"].as_str() {
            Some("read") => Ok((value, "sync")),
            Some("job") => Ok((value, "job")),
            _ => Err(BAD),
        }
    }
}
type Methods = BTreeMap<String, Vec<(String, String)>>;
fn method(m: &mut Methods, name: &str, args: String, out: String) {
    m.entry(name.into()).or_default().push((args, out));
}
fn grants(v: &Value, prefix: &str) -> Vec<String> {
    v.as_object().into_iter().flatten().filter_map(|(g, _)| g.strip_prefix(prefix).map(str::to_owned)).collect()
}
fn flat_read(facts: &Value, r: &mut Render, resource: &str, methods: &mut Methods) -> Result<()> {
    let rf = &facts["resources"][resource];
    let ex = &rf["exposeRead"];
    if ex["rootQueryable"] != true {
        return Ok(());
    }
    let mut fields = Vec::new();
    for (name, kind) in ex["select"].as_object().ok_or(BAD)? {
        let (ty, redacted) = if kind == "aggregate" {
            let agg = &rf["aggregates"][name];
            (agg["ty"].as_str().ok_or(BAD)?, facts["accesses"][agg["sourceAccess"]["ref"].as_str().unwrap_or("")]["kind"] == "guard")
        } else {
            (rf["fields"][name]["ty"].as_str().ok_or(BAD)?, kind.as_str().is_some_and(may_be_null))
        };
        let mut ty = canonical::parse(facts, ty);
        ty.nullable |= redacted;
        fields.push(Field { name: name.clone(), ty, optional: true });
    }
    if fields.is_empty() {
        return Ok(());
    }
    let row = r.unique("ReadRow");
    r.record(&row, &fields, true)?;
    let query = r.unique("ReadQuery");
    let string = r.string().to_owned();
    let n = r.number().to_owned();
    let literal = r.literal(&[resource.into()]);
    let selected = r.literal(&fields.iter().map(|f| f.name.clone()).collect::<Vec<_>>());
    let mut entries = vec![("read".into(), literal, false), ("select".into(), r.list(&selected), false), ("limit".into(), n.clone(), true)];
    let mut filters = Vec::new();
    for filter in names(&ex["filter"]) {
        let Some((field, op)) = filter.split_once('.') else {
            continue;
        };
        if field.contains('.') || op.contains('.') {
            continue;
        }
        let fd = &rf["fields"][field];
        let Some(ty) = fd["ty"].as_str() else {
            continue;
        }; // aggregate/related filters deliberately outside flat profile
        let base = canonical::parse(facts, ty).non_null();
        let v = match op {
            "isNull" => {
                if r.ts() {
                    "boolean".into()
                } else {
                    "bool".into()
                }
            }
            "in" => {
                let value = r.value(&base)?;
                r.list(&value)
            }
            "contains" | "prefix" | "like" | "fullText" => string.clone(),
            "eq" | "ne" | "gt" | "gte" | "lt" | "lte" => r.value(&base)?,
            _ => continue,
        };
        let alias = r.unique("ReadFilter");
        r.record_raw(
            &alias,
            &[("field".into(), r.literal(&[field.into()]), false), ("op".into(), r.literal(&[op.into()]), false), ("value".into(), v, false)],
        );
        filters.push(alias);
    }
    if !filters.is_empty() {
        entries.push(("filter".into(), r.list(&filters.join(" | ")), true));
    }
    let sorts = names(&ex["sort"]);
    if !sorts.is_empty() {
        let sort = r.unique("ReadSort");
        r.record_raw(&sort, &[("field".into(), r.literal(&sorts), false), ("dir".into(), r.literal(&["asc".into(), "desc".into()]), true)]);
        entries.push(("sort".into(), r.list(&sort), true));
    }
    if ex["budget"]["maxOffset"].is_number() {
        entries.push(("offset".into(), n, true));
    }
    r.record_raw(&query, &entries);
    let reply = r.unique("ReadReply");
    r.record_raw(&reply, &[("rows".into(), r.list(&row), false)]);
    method(methods, "read", format!("query: {query}"), reply);
    Ok(())
}
fn aggregate(facts: &Value, r: &mut Render, res: &str, name: &str, methods: &mut Methods) -> Result<()> {
    let agg = &facts["resources"][res]["aggregates"][name];
    if !agg.is_object() {
        return Err(BAD);
    }
    let args = r.unique("AggregateInput");
    r.record(&args, &callable(facts, &agg["input"])?, false)?;
    let result = r.unique("AggregateReply");
    let ty = canonical::parse(facts, agg["ty"].as_str().ok_or(BAD)?);
    let value = r.value(&ty)?;
    r.record_raw(&result, &[("value".into(), value, false)]);
    method(methods, "aggregate", format!("res: {}, name: {}, inp: {args}", r.literal(&[res.into()]), r.literal(&[name.into()])), result);
    Ok(())
}
fn create(facts: &Value, r: &mut Render, res: &str, job: bool, methods: &mut Methods) -> Result<()> {
    let rf = &facts["resources"][res];
    let args = r.unique("CreateValues");
    r.record(&args, &stored(facts, rf, &create_fields(rf), true)?, false)?;
    let key = if job {
        format!("key: {}", r.string())
    } else if r.ts() {
        format!("key?: {}", r.string())
    } else {
        format!("key: {} | None = None", r.string())
    };
    let ret = if rf["fields"].get("id").is_some() {
        r.value(&id(facts, res))?
    } else if r.ts() {
        "null | undefined".into()
    } else {
        "None".into()
    };
    method(methods, "create", format!("res: {}, values: {args}, {key}", r.literal(&[res.into()])), ret);
    Ok(())
}
fn apply(facts: &Value, r: &mut Render, res: &str, action: &str, job: bool, methods: &mut Methods) -> Result<()> {
    let rf = &facts["resources"][res];
    let decl = &rf["transitions"][action];
    if !decl.is_object() || !names(&rf["exposeApply"][action]["target"]).iter().any(|x| x == "id") {
        return Ok(());
    }
    let mut args = vec![format!("res: {}", r.literal(&[res.into()])), format!("name: {}", r.literal(&[action.into()]))];
    let identity = r.value(&id(facts, res))?;
    args.push(format!("ids: {}", r.list(&identity)));
    let patch = names(&decl["patch"]);
    let expect = names(&decl["expect"]);
    let input = decl["input"].as_array().is_some_and(|v| !v.is_empty());
    let last = if input {
        3
    } else if !expect.is_empty() {
        2
    } else if !patch.is_empty() {
        1
    } else {
        0
    };
    let key = if job {
        format!("key: {}", r.string())
    } else if last > 0 {
        format!("key: {} | {}", r.string(), r.missing())
    } else if r.ts() {
        format!("key?: {}", r.string())
    } else {
        format!("key: {} | None = None", r.string())
    };
    args.push(key);
    if last >= 1 {
        if patch.is_empty() {
            args.push(format!("values: {}", r.missing()));
        } else {
            let n = r.unique("ApplyValues");
            r.patch(&n, &stored(facts, rf, &patch, false)?)?;
            args.push(format!("values: {n}"));
        }
    }
    if last >= 2 {
        if expect.is_empty() {
            args.push(format!("expect: {}", r.missing()));
        } else {
            let n = r.unique("ApplyExpect");
            r.record(&n, &stored(facts, rf, &expect, false)?, false)?;
            args.push(format!("expect: {n}"));
        }
    }
    if last >= 3 {
        let n = r.unique("ApplyInput");
        r.record(&n, &callable(facts, &decl["input"])?, false)?;
        args.push(format!("input: {n}"));
    }
    let out = r.unique("ApplyReply");
    r.record_raw(&out, &[("changed".into(), r.list(&identity), false), ("unchanged".into(), r.list(&identity), false)]);
    method(methods, "apply", args.join(", "), out);
    Ok(())
}

/// Private local projection for a single checked definition member. No
/// implementation names, policy expressions, credentials, config or runtime
/// decisions are copied; exact named grants appear only in this owned output.
pub fn generate(facts: &Value, name: &str, wire: IdWire, lang: Language) -> Result<String> {
    let (declaration, kind) = member(facts, name)?;
    let job = kind == "job";
    let mut r = Render { lang, wire, types: String::new(), next: 0 };
    let digest = spike_v1_fixture::digest(facts);
    let source = if r.ts() {
        format!("// Generated local Worker author types; {VERSION}. ABI1; never publish or import at runtime.\n// Member: {name}; wire: {}; kind: {kind}; execution facts: {digest}.\n// Flat ordinary reads only; relation/report/window/cursor helpers and experimental stream/Mongo/Redis/webhooks not projected. Read rows expose optional selected fields; bounds, runtime policy and config still checked by host.\n// Types are authoring guidance, not authority or deployment/adapter/support validation.\nexport type JsonValue = null | boolean | number | string | readonly JsonValue[] | {{ readonly [key: string]: JsonValue }};\n",wire.label())
    } else {
        format!("# Generated local Worker author types; {VERSION}. ABI1; never publish or import at runtime.\n# Member: {name}; wire: {}; kind: {kind}; execution facts: {digest}.\n# Flat ordinary reads only; relation/report/window/cursor helpers and experimental surfaces not projected.\n# Types are authoring guidance, not authority or deployment/adapter/support validation.\nfrom typing import Protocol, TypedDict, Literal, NotRequired, Never, Awaitable, Callable, overload, TypeAlias\nJsonValue: TypeAlias = None | bool | int | float | str | list['JsonValue'] | dict[str, 'JsonValue']\n",wire.label())
    };
    r.types = source;
    r.record("Input", &callable(facts, &declaration["input"])?, false)?;
    r.record("Output", &callable(facts, &declaration["output"])?, false)?;
    let access = &declaration["access"];
    let mut data = Methods::new();
    let reads = if kind == "read-extension" {
        if declaration["reads"].is_array() {
            names(&declaration["reads"])
        } else {
            facts["resources"].as_object().ok_or(BAD)?.keys().cloned().collect()
        }
    } else if kind == "write-extension" || job {
        grants(access, "read.")
    } else {
        vec![]
    };
    for res in &reads {
        flat_read(facts, &mut r, res, &mut data)?;
        if job {
            for agg in names(&facts["resources"][res]["exposeAggregates"]) {
                aggregate(facts, &mut r, res, &agg, &mut data)?;
            }
        }
    }
    if kind == "read-extension" {
        for (name, _) in access.as_object().into_iter().flatten() {
            if name.starts_with("mongo.") || name.starts_with("redis.") {
                continue;
            }
            let (res, agg) = name.split_once('.').ok_or(BAD)?;
            if names(&facts["resources"][res]["exposeAggregates"]).iter().any(|a| a == agg) {
                aggregate(facts, &mut r, res, agg, &mut data)?;
            }
        }
    }
    if job || kind == "write-extension" {
        for res in grants(access, "create.") {
            create(facts, &mut r, &res, job, &mut data)?;
        }
        for (grant, marker) in access.as_object().into_iter().flatten() {
            let action = if job {
                grant.strip_prefix("apply.")
            } else if marker == "transition" {
                Some(grant.as_str())
            } else {
                None
            };
            if let Some(action) = action {
                let (res, tr) = action.split_once('.').ok_or(BAD)?;
                apply(facts, &mut r, res, tr, job, &mut data)?;
            }
        }
    }
    let mut sections = BTreeMap::new();
    if !data.is_empty() {
        r.protocol("Data", &data);
        sections.insert("data", "Data");
    }
    if job {
        for (prefix, property, proto) in [
            ("http.", "http", "Http"),
            ("files.", "files", "Files"),
            ("events.", "events", "Events"),
            ("messages.", "messages", "Messages"),
            ("jobs.", "jobs", "Jobs"),
        ] {
            let list = grants(access, prefix);
            if list.is_empty() {
                continue;
            }
            let mut methods = Methods::new();
            let target = r.literal(&list);
            let key = r.string();
            let opaque = if r.ts() { "unknown" } else { "object" };
            match prefix {
                "http." => method(&mut methods, "call", format!("name: {target}, inp: JsonValue, key: {key}"), opaque.into()),
                "files." => {
                    let payload = r.unique("FilePut");
                    r.record_raw(
                        &payload,
                        &[("name".into(), key.into(), false), ("mediaType".into(), key.into(), false), ("base64".into(), key.into(), false)],
                    );
                    method(&mut methods, "put", format!("bucket: {target}, inp: {payload}, key: {key}"), opaque.into());
                    method(&mut methods, "get", format!("bucket: {target}, id: {key}"), opaque.into());
                }
                "events." => method(&mut methods, "publish", format!("stream: {target}, key: {key}, payload: JsonValue"), opaque.into()),
                "messages." => method(&mut methods, "publish", format!("queue: {target}, payload: JsonValue, key: {key}"), opaque.into()),
                "jobs." => {
                    for child in list {
                        let child_decl = &facts["operations"][&child];
                        if child_decl["workflow"].is_object()
                            || child_decl["dependencies"]["nativePlan"].is_object()
                            || child_decl["implementation"].as_str().is_none_or(str::is_empty)
                            || child_decl["access"].as_object().is_some_and(|grants| grants.keys().any(|grant| access.get(grant).is_none()))
                        {
                            continue;
                        }
                        let inp = r.unique("NestedInput");
                        let out = r.unique("NestedOutput");
                        r.record(&inp, &callable(facts, &child_decl["input"])?, false)?;
                        r.record(&out, &callable(facts, &child_decl["output"])?, false)?;
                        method(&mut methods, "run", format!("name: {}, inp: {inp}, key: {key}", r.literal(&[child])), out);
                    }
                }
                _ => return Err(BAD),
            }
            if !methods.is_empty() {
                r.protocol(proto, &methods);
                sections.insert(property, proto);
            }
        }
    }
    if r.ts() {
        r.types.push_str("export interface Ctx {\n  readonly abi: 1;\n");
        if job {
            r.types.push_str("  readonly job: { readonly id: string; readonly attempt: number };\n  retryLater(reason?: string, options?: { readonly afterMs?: number }): Error;\n");
        } else {
            r.types.push_str("  readonly job: null;\n");
        }
        for (name, proto) in sections {
            writeln!(r.types, "  readonly {name}: {proto};").unwrap();
        }
        r.types.push_str(
            "  reject(appCode: string, message?: string): Error;\n}\nexport type Handler = (input: Input, ctx: Ctx) => Output | Promise<Output>;\n",
        );
    } else {
        if job {
            r.types.push_str("JobContext = TypedDict(\"JobContext\", {\"id\": str, \"attempt\": int})\n");
        }
        r.types.push_str("class Ctx(Protocol):\n    abi: Literal[1]\n");
        if job {
            r.types.push_str(
                "    job: JobContext\n    def retry_later(self, reason: str | None = None, after_ms: int | None = None) -> Exception: ...\n",
            );
        } else {
            r.types.push_str("    job: None\n");
        }
        for (name, proto) in sections {
            writeln!(r.types, "    {name}: {proto}").unwrap();
        }
        r.types.push_str("    def reject(self, app_code: str, message: str | None = None) -> Exception: ...\nHandler = Callable[[Input, Ctx], Awaitable[Output] | Output]\n");
    }
    Ok(r.types)
}
