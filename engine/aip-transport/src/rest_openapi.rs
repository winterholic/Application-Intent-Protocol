//! Offline OpenAPI 3.1 projection of the configured native REST aliases.
//! This is a declaration, never an authentication or deployment probe.
use crate::rest_transport::{validate_facts, RestRoute};
use serde_json::{json, Map, Value};
use spike_v2_read::id_wire::{id_cast, IdWire, MAX_SAFE_ID};

fn object(properties: Map<String, Value>, required: Vec<String>) -> Value {
    let mut out = json!({"type":"object","properties":properties,"additionalProperties":false});
    if !required.is_empty() {
        out["required"] = json!(required);
    }
    out
}

fn id_schema(facts: &Value, ty: &str, wire: IdWire, url: bool) -> Value {
    if id_cast(facts, ty) == "uuid" {
        // The runtime parser remains authoritative about canonical UUID syntax.
        return json!({"type":"string","format":"uuid","x-aip-type":ty});
    }
    let mut out = if url || wire != IdWire::SafeNumber {
        let max = if wire == IdWire::SafeNumber { MAX_SAFE_ID.to_string() } else { i64::MAX.to_string() };
        json!({"type":"string","pattern":"^(0|[1-9][0-9]*)$","maxLength":max.len(),"x-aip-maximum-decimal":max})
    } else {
        json!({"type":"integer","minimum":0,"maximum":MAX_SAFE_ID})
    };
    out["x-aip-type"] = json!(ty);
    out
}

fn value_schema(facts: &Value, descriptor: &Value, wire: IdWire) -> Result<Value, &'static str> {
    let ty = descriptor["ty"].as_str().ok_or("REST declaration type missing")?;
    let base = ty.strip_suffix('?').unwrap_or(ty);
    let mut schema = if base.starts_with("Id<") || base.starts_with("Ref<") {
        id_schema(facts, base, wire, false)
    } else {
        match base {
            "Bool" => json!({"type":"boolean"}),
            "Int" => json!({"type":"integer"}),
            "Text" | "Email" | "Date" | "Time" | "Url" => json!({"type":"string"}),
            "Json" => json!({"not":{"type":"null"}}),
            other if other.starts_with("Decimal<") => json!({"type":"string"}),
            other if other.starts_with("Enum<") => {
                let name = other.strip_prefix("Enum<").and_then(|s| s.strip_suffix('>')).ok_or("REST enum invalid")?;
                let members = facts["enums"][name].as_array().ok_or("REST enum facts missing")?;
                json!({"type":"string","enum":members})
            }
            // Do not fabricate a portable request contract for an unsupported
            // native write type. The offline generator fails closed.
            _ => return Err("REST OpenAPI has no native scalar schema for a declared type"),
        }
    };
    if let Some(bounds) = descriptor["range"].as_array().filter(|a| a.len() == 2) {
        if base == "Int" {
            schema["minimum"] = bounds[0].clone();
            schema["maximum"] = bounds[1].clone();
        }
        // Length in JSON Schema is Unicode code points. Do not claim that is
        // the server's unit for every string or adapter.
        schema["x-aip-range"] = json!(bounds);
    }
    schema["x-aip-type"] = json!(ty);
    if ty.ends_with('?') {
        Ok(json!({"anyOf":[schema,{"type":"null"}],"x-aip-type":ty}))
    } else {
        Ok(schema)
    }
}

fn field_object(facts: &Value, resource: &str, names: &Value, wire: IdWire, require_all: bool, create: bool) -> Result<Value, &'static str> {
    let mut props = Map::new();
    let mut required = Vec::new();
    for name in names.as_array().ok_or("REST field list missing")? {
        let name = name.as_str().ok_or("REST field name invalid")?;
        let field = &facts["resources"][resource]["fields"][name];
        let ty = field["ty"].as_str().ok_or("REST field type missing")?;
        let mut val = value_schema(facts, field, wire)?;
        if field["databaseDefault"] == true {
            val["x-aip-database-default"] = json!(true);
        }
        props.insert(name.to_owned(), val);
        if require_all
            || (create
                && !ty.ends_with('?')
                && field["databaseDefault"] != true
                && field.get("default").is_none()
                && !(name == "id" && ty == format!("Id<{resource}>")))
        {
            required.push(name.to_owned());
        }
    }
    Ok(object(props, required))
}

fn apply_schema(facts: &Value, transition: &str, wire: IdWire) -> Result<Value, &'static str> {
    let (resource, name) = transition.split_once('.').ok_or("REST transition missing")?;
    let decl = &facts["resources"][resource]["transitions"][name];
    let mut props = Map::new();
    let mut required = Vec::new();
    for (member, key) in [("values", "patch"), ("expect", "expect")] {
        if decl[key].as_array().is_some_and(|a| !a.is_empty()) {
            let mut schema = field_object(facts, resource, &decl[key], wire, key == "expect", false)?;
            schema["minProperties"] = json!(1);
            props.insert(member.to_owned(), schema);
            required.push(member.to_owned());
        }
    }
    if let Some(inputs) = decl["input"].as_array() {
        let mut nested = Map::new();
        let mut fields = Vec::new();
        for input in inputs {
            let name = input[0].as_str().ok_or("REST transition input name missing")?;
            let mut schema = value_schema(facts, &json!({"ty":input[1],"range":input[2]}), wire)?;
            schema["x-aip-positive-counter"] = json!(true);
            nested.insert(name.to_owned(), schema);
            fields.push(name.to_owned());
        }
        props.insert("input".into(), object(nested, fields));
        required.push("input".into());
    }
    Ok(object(props, required))
}
fn parameter(name: &str, place: &str, required: bool, schema: Value) -> Value {
    json!({"name":name,"in":place,"required":required,"schema":schema})
}

fn write_success(facts: &Value, resource: &str, wire: IdWire, create: bool) -> Value {
    let identity = id_schema(facts, &format!("Id<{resource}>"), wire, false);
    let tags = json!({"type":"array","items":{"type":"string"}});
    let replayed = json!({"type":"boolean"});
    if create {
        let row = json!({"type":"object","required":["resource","id"],"properties":{"resource":{"const":resource},"id":{"anyOf":[identity,{"type":"null"}]}}});
        json!({"type":"object","required":["ok","applied","created","tags"],"properties":{"ok":{"const":true},"applied":{"type":"array"},"created":{"type":"array","items":row},"tags":tags,"replayed":replayed}})
    } else {
        let ids = json!({"type":"array","items":identity});
        json!({"type":"object","required":["ok","changed","unchanged","tags"],"properties":{"ok":{"const":true},"changed":ids,"unchanged":ids,"tags":tags,"replayed":replayed}})
    }
}
fn response(success: Value) -> Value {
    let failure = json!({"type":"object","required":["ok","code"],"properties":{"ok":{"const":false},"code":{"type":"string"},"msg":{"type":"string"},"retry":{"type":"string"},"requestId":{"type":"string"}}});
    json!({
        "200":{"description":"Existing AIP envelope: HTTP 200 may be a refusal; check ok and code.",
            "content":{"application/json":{"schema":{"oneOf":[success,failure.clone()]}}}},
        "default":{"description":"Transport refusal when applicable; JSON AIP envelope.","content":{"application/json":{"schema":failure}}}
    })
}

/// Generate only registered, validated routes. No base URL, auth tokens,
/// private configuration, SQL, business data or policy expressions.
pub fn generate(routes: &[RestRoute], facts: &Value, wire: IdWire, tenancy: bool) -> Result<Value, &'static str> {
    validate_facts(routes, facts)?;
    if wire == IdWire::Legacy {
        return Err("REST OpenAPI requires safe or decimal wire");
    }
    let fingerprint = spike_v5_sdk::contract_fingerprint_with_all_extensions(facts, wire);
    let mut paths = Map::new();
    // OpenAPI forbids two templated path keys with the same hierarchy
    // even if different methods use different parameter names. Normalize
    // the document key deterministically, retaining the configured target.
    let mut canonical_paths = std::collections::BTreeMap::<String, String>::new();
    for route in routes {
        let shape = route.path().split('/').map(|part| if part.starts_with('{') { "{}" } else { part }).collect::<Vec<_>>().join("/");
        canonical_paths
            .entry(shape)
            .and_modify(|path| {
                if route.path() < path.as_str() {
                    *path = route.path().to_owned();
                }
            })
            .or_insert_with(|| route.path().to_owned());
    }
    for route in routes {
        let shape = route.path().split('/').map(|part| if part.starts_with('{') { "{}" } else { part }).collect::<Vec<_>>().join("/");
        let document_path = &canonical_paths[&shape];
        let document_parameter = document_path.split('/').find_map(|part| part.strip_prefix('{').and_then(|p| p.strip_suffix('}')));

        let mut parameters = vec![parameter("x-aip-contract", "header", true, json!({"type":"string","const":fingerprint}))];
        if tenancy {
            parameters.push(parameter(
                "x-aip-tenant",
                "header",
                false,
                json!({"type":"string","description":"Existing runtime membership and tenant fences apply."}),
            ));
        }
        let (target, request, success) = match route {
            RestRoute::Read { operation, path } => {
                let op = &facts["operations"][operation];
                let name = op["nativePlan"]["key"]["input"].as_str().ok_or("REST key missing")?;
                let ty = op["input"][0][1].as_str().ok_or("REST key type missing")?;
                let place = if path.contains(format!("{{{name}}}").as_str()) { "path" } else { "query" };
                let mut key = parameter(
                    if place == "path" { document_parameter.ok_or("REST document parameter missing")? } else { name },
                    place,
                    true,
                    id_schema(facts, ty, wire, true),
                );
                key["x-aip-input-name"] = json!(name);
                parameters.push(key);
                let mut output = Map::new();
                let mut required = Vec::new();
                for item in op["output"].as_array().ok_or("REST output facts invalid")? {
                    let name = item[0].as_str().ok_or("REST output field invalid")?;
                    output.insert(name.to_owned(), value_schema(facts, &json!({"ty":item[1],"range":item[2]}), wire)?);
                    required.push(name.to_owned());
                }
                (
                    operation.clone(),
                    None,
                    json!({"type":"object","required":["ok","output"],"properties":{"ok":{"const":true},"output":object(output,required)}}),
                )
            }
            RestRoute::Apply { transition, .. } => {
                let (resource, _) = transition.split_once('.').ok_or("REST transition invalid")?;
                let mut key = parameter(
                    document_parameter.ok_or("REST document id missing")?,
                    "path",
                    true,
                    id_schema(facts, &format!("Id<{resource}>"), wire, true),
                );
                key["x-aip-input-name"] = json!("id");
                parameters.push(key);
                (transition.clone(), Some(apply_schema(facts, transition, wire)?), write_success(facts, resource, wire, false))
            }
            RestRoute::Create { resource, .. } => {
                let fields = &facts["resources"][resource]["exposeCreate"]["fields"];
                (
                    format!("{resource}.$create"),
                    Some(field_object(facts, resource, fields, wire, false, true)?),
                    write_success(facts, resource, wire, true),
                )
            }
        };
        if request.is_some() {
            parameters.push(parameter("Idempotency-Key","header",true,json!({"type":"string","minLength":1,"maxLength":100,"description":"Existing AIP key rules and exact native request replay/mismatch semantics apply."})));
        }
        // A method and byte-encoded literal template are unique even after
        // sanitizing punctuation in a downstream client generator.
        let suffix = route.path().bytes().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("");
        let method = route.method().to_ascii_lowercase();
        let mut operation = json!({"operationId":format!("{method}_{suffix}"),"summary":format!("Native {target}"),"x-aip-target":target,
            "x-aip-configured-path":route.path(),"x-aip-canonical-path":route.canonical_path(),"parameters":parameters,"security":[{"aipBearer":[]}],"responses":response(success)});
        if let Some(body) = request {
            operation["requestBody"] = json!({"required":true,"content":{"application/json":{"schema":body}}});
        }
        paths.entry(document_path.to_owned()).or_insert_with(|| json!({}))[method] = operation;
    }
    Ok(
        json!({"openapi":"3.1.0","info":{"title":"AIP declared REST routes","version":"1","description":"Offline declared surface only. Authentication, authorization, tenancy, adapter, admission and deployment are checked by the server. AIP envelopes preserve native semantics."},
        "paths":paths,"components":{"securitySchemes":{"aipBearer":{"type":"http","scheme":"bearer"}}},
        "x-aip-id-wire":wire.label(),"x-aip-contract-fingerprint":fingerprint,"x-aip-authority":"checked-on-call"}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rest_transport::{lookup, validate_context};
    use spike_v1_fixture::{load_str, Form};

    #[test]
    fn native_write_schemas_follow_compiler_fields_and_existing_validators() {
        let facts = load_str(
            r#"
resource Member { fields { id: Id } }
actor Member
resource Note {
  fields { id: Id; owner: Member; label: Text(1..30); detail: Text?; visible: Bool }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, label, detail, visible }
  transition revise { allow owner = actor; from true; patch label, detail; expect visible }
  expose apply revise { target id; bulk maxRows 1 }
}
"#,
            Form::A,
        )
        .unwrap()
        .execution;
        let routes: Vec<RestRoute> = serde_json::from_value(json!([
            {"kind":"create","path":"/rest/notes","resource":"Note"},
            {"kind":"apply","path":"/rest/notes/{id}","transition":"Note.revise"}
        ]))
        .unwrap();
        for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
            let doc = generate(&routes, &facts, wire, false).unwrap();
            let create = &doc["paths"]["/rest/notes"]["post"];
            let schema = &create["requestBody"]["content"]["application/json"]["schema"];
            assert_eq!(schema["additionalProperties"], false);
            assert_eq!(schema["required"], json!(["label", "owner", "visible"]));
            assert!(schema["properties"].get("id").is_none());
            assert_eq!(schema["properties"]["detail"]["anyOf"][1]["type"], "null");
            assert_eq!(schema["properties"]["owner"]["type"], if wire == IdWire::SafeNumber { "integer" } else { "string" });
            let body = json!({"owner":if wire==IdWire::SafeNumber {json!(1)}else{json!("1")},"label":"hello","visible":true});
            let request = lookup(&routes, "POST", "/rest/notes").ok().unwrap().bind(&facts, wire, body, Some("key")).unwrap();
            assert!(crate::public_write_preflight(&facts, &request["request"], wire).is_ok());
            let apply = &doc["paths"]["/rest/notes/{id}"]["post"]["requestBody"]["content"]["application/json"]["schema"];
            assert_eq!(apply["required"], json!(["values", "expect"]));
            assert_eq!(apply["properties"]["values"]["minProperties"], 1);
            assert!(apply["properties"]["values"].get("required").is_none());
            assert_eq!(apply["properties"]["expect"]["required"], json!(["visible"]));
            assert!(apply["properties"].get("input").is_none());
            let request = lookup(&routes, "POST", "/rest/notes/1")
                .ok()
                .unwrap()
                .bind(&facts, wire, json!({"values":{"label":"new"},"expect":{"visible":true}}), Some("revise"))
                .unwrap();
            assert!(crate::public_write_preflight(&facts, &request["request"], wire).is_ok());
            let invalid =
                lookup(&routes, "POST", "/rest/notes/1").ok().unwrap().bind(&facts, wire, json!({"values":{"label":"new"}}), Some("revise")).unwrap();
            assert!(crate::public_write_preflight(&facts, &invalid["request"], wire).is_err());
            assert_eq!(doc["x-aip-contract-fingerprint"], spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire));
        }
        assert!(validate_context(&routes, ["/rest/assets"], false).is_err());
        assert!(validate_context(&routes, ["/assets"], false).is_ok());
        assert!(generate(&[], &facts, IdWire::DecimalString, false).unwrap()["paths"].as_object().unwrap().is_empty());
        let hidden: Vec<RestRoute> = serde_json::from_value(json!([{"kind":"apply","path":"/rest/notes/{id}","transition":"Note.hidden"}])).unwrap();
        assert!(generate(&hidden, &facts, IdWire::DecimalString, false).is_err());
    }
}
