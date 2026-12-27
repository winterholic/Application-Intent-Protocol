//! One surface over the three code registries (founder decision 2026-10-13, audit F9).
//!
//! Every code is `AREA.NAME`:
//! - `DEF`: a diagnostic of the product definition checker (`aip service check`), registry in `spike-v1-fixture`
//! - `WIRE`: an error the product HTTP API answers with, registry in `spike-v6-transport`
//! - `CLIENT`: an error the SDKs (TypeScript, Python) raise themselves, registry in `spike-v6-transport`
//! - `POC`: the PoC language: checker (`POC.E100`, `POC.W603`), Core IR validation (`POC.I110`) and the PoC runtime
//!   (`POC.INPUT.INVALID`), registry in `aip-ir`
//!
//! The data stays with the crate that emits the codes; this module lists, looks up and explains all of them, and
//! points a code of an old scheme (`AIP-E103`, `AIP.AUTH.FORBIDDEN`, a bare `UNKNOWN_FIELD`) to its new name.

use serde_json::{Value, json};

pub const AREAS: [&str; 4] = ["poc", "def", "wire", "client"];

/// One registry entry as JSON, tagged with its area. The fields besides `code`, `area`, `explain` and `fix` depend
/// on the area: a checker diagnostic has a title and an example, a wire code a class and a retry guidance.
pub fn entries(area: &str) -> Vec<Value> {
    match area {
        "poc" => aip_ir::codes::all()
            .iter()
            .map(|c| {
                let mut v = serde_json::to_value(c).unwrap_or_default();
                v["area"] = json!("poc");
                v
            })
            .collect(),
        "def" => aip_service::definition_registry::all().iter().map(definition_entry).collect(),
        "wire" => aip_service::wire_registry::all().iter().map(wire_entry).collect(),
        "client" => aip_service::client_registry::all().iter().map(client_entry).collect(),
        _ => Vec::new(),
    }
}

pub fn all_entries() -> Vec<Value> {
    AREAS.iter().flat_map(|a| entries(a)).collect()
}

fn definition_entry(c: &aip_service::definition_registry::Info) -> Value {
    let mut entry = c.json();
    entry["area"] = json!("def");
    entry["kind"] = json!("definition");
    entry
}

fn wire_entry(c: &aip_service::wire_registry::Info) -> Value {
    json!({"code": c.code, "area": "wire", "kind": "wire", "class": c.class.name(), "retry": c.retry.name(), "explain": c.explain, "fix": c.fix})
}

fn client_entry(c: &aip_service::client_registry::Info) -> Value {
    json!({"code": c.code, "area": "client", "kind": "client", "retry": c.retry.name(), "explain": c.explain, "fix": c.fix})
}

/// One line for a listing: the title, or the first sentence of the explanation when the registry has no title.
pub fn summary(entry: &Value) -> String {
    if let Some(t) = entry["title"].as_str() {
        return t.to_string();
    }
    let e = entry["explain"].as_str().unwrap_or_default();
    e.split_inclusive(". ").next().unwrap_or(e).trim().to_string()
}

pub fn render_markdown(area: &str) -> Option<String> {
    match area {
        "poc" => Some(aip_ir::codes::render_markdown()),
        "def" => Some(aip_service::definition_registry::render_markdown()),
        "wire" => Some(aip_service::wire_registry::render_markdown()),
        "client" => Some(aip_service::client_registry::render_markdown()),
        _ => None,
    }
}

/// The text of `aip explain-code` for a registered code.
fn render_text(code: &str) -> Option<String> {
    if let Some(c) = aip_ir::codes::lookup(code) {
        return Some(aip_ir::codes::render_text(c));
    }
    if let Some(c) = aip_service::definition_registry::lookup(code) {
        return Some(aip_service::definition_registry::render_text(c));
    }
    if let Some(c) = aip_service::wire_registry::lookup(code) {
        return Some(aip_service::wire_registry::render_text(c));
    }
    aip_service::client_registry::lookup(code).map(aip_service::client_registry::render_text)
}

fn entry_json(code: &str) -> Option<Value> {
    all_entries().into_iter().find(|e| e["code"] == code)
}

/// The codes an old-scheme code became. Empty for a code that is not an old one.
///
/// Old schemes: PoC checker `AIP-E100`/`AIP-W603`/`AIP-I110` -> `POC.E100`; PoC runtime `AIP.INPUT.INVALID` ->
/// `POC.INPUT.INVALID`; the bare names of the product (`UNKNOWN_FIELD`, `PROTOCOL_ERROR`) -> `DEF.`, `WIRE.` and/or `CLIENT.`
/// plus the name, whichever of them exist.
pub fn renamed_from(code: &str) -> Vec<String> {
    let mut candidates = Vec::new();
    if let Some(rest) = code.strip_prefix("AIP-") {
        candidates.push(format!("POC.{rest}"));
    } else if let Some(rest) = code.strip_prefix("AIP.") {
        candidates.push(format!("POC.{rest}"));
    } else if !code.contains('.') {
        candidates.push(format!("DEF.{code}"));
        candidates.push(format!("WIRE.{code}"));
        candidates.push(format!("CLIENT.{code}"));
    }
    candidates.retain(|c| render_text(c).is_some());
    candidates
}

/// A failure `aip service` reports that is not a rejected definition: `{"ok":false,"code":"BAD_CONFIG","message":..}`.
/// These codes carry no area prefix and stay outside the `AREA.NAME` registries (decision D-E5 is still open), so they are
/// not listed by `aip diagnostics`. Only the codes a developer meets in the first run are explained here; the code a
/// command prints is unchanged.
struct Operator {
    code: &'static str,
    why: &'static str,
    fix: &'static str,
}

const OPERATOR: &[Operator] = &[
    Operator {
        code: "SOURCE_IO",
        why: "A definition file, option file or other input could not be read: it does not exist, is not a regular file, is not UTF-8 or is larger than the limit. The `reason` field of the output (`OPEN_FAILED`, `NOT_A_REGULAR_FILE`, `NOT_UTF8`, ...) names which.",
        fix: "Check the path and permissions, and that the file is a regular UTF-8 text file.",
    },
    Operator {
        code: "UNSUPPORTED_FORM",
        why: "The definition file's name does not end in one of the five authoring forms: `.aip`, `.e.ts`, `.e.py`, `.h.ts` or `.h.py`.",
        fix: "Rename the file. A PoC program (`.aipoc`) is read by `aip check`, not by `aip service`.",
    },
    Operator {
        code: "BAD_CONFIG",
        why: "The service configuration file (`service.json`) is not valid: a required field such as `auth` is missing, a value has the wrong shape, or an environment variable name was given where a name is required. The message names the field and, for a JSON error, the line and column. This is an `aip service` operator failure, not the wire code `WIRE.BAD_CONFIG` (a Mongo or Redis capability setting).",
        fix: "Fix the setting the message names. `database_url_env` is the NAME of an environment variable, never the connection string; the field list is in product/OPERATIONS.md. `aip service preflight DEFINITION --config service.json` reports configuration problems without a database.",
    },
    Operator {
        code: "BAD_SCHEMA",
        why: "The `schema` of the configuration is not a lowercase ASCII identifier of at most 63 bytes starting with `aip_`.",
        fix: "Use a name such as `aip_demo`. It must be a new schema; for existing tables use `aip service introspect` and `adopt-external` (product/GETTING-STARTED.md).",
    },
    Operator {
        code: "SCHEMA_EXISTS",
        why: "`aip service init` found the schema (or an object in it) already present. `init` only creates a fresh schema.",
        fix: "Use a new schema name, or change a deployed definition with `aip service migrate` (product/OPERATIONS.md).",
    },
    Operator {
        code: "DB_CONFIG",
        why: "The environment variable named by `database_url_env` (or `migrate_database_url_env`) is not set or is empty, or its value is not a PostgreSQL connection string. The service never reads `.env` files.",
        fix: "Export the variable in the shell that runs the command, for example `export AIP_DATABASE_URL='postgres://user:password@127.0.0.1:5432/aip_demo'`.",
    },
    Operator {
        code: "DB_CONNECT",
        why: "The database did not accept a connection in time or refused it. The message never includes the address or the password.",
        fix: "Check that PostgreSQL 17 is running, the host, port, user, password and database in the variable are right, and the role may connect.",
    },
    Operator {
        code: "EXTERNAL_DEFAULT_REQUIRED",
        why: "The definition uses `default database` (a column the existing database fills) but is being initialized as a new AIP-owned schema. That form belongs to adopted external tables only.",
        fix: "Adopt the existing tables with `aip service adopt-external` (set `external_mapping`), or remove `default database` for an AIP-owned schema.",
    },
    Operator {
        code: "EXTERNAL_MAPPING_REQUIRED",
        why: "The command works on adopted external tables but the configuration has no `external_mapping`.",
        fix: "Create the mapping with `aip service introspect --config service.json --source-schema <schema> --out draft.aip --mapping-out mapping.json` and set `\"external_mapping\": \"./mapping.json\"` in the configuration.",
    },
    Operator {
        code: "WORKERS_REQUIRED",
        why: "`aip service preflight` found a durable job or worker implementation in the definition but no `workers` section in the configuration. The service still starts, and the worker routes answer `WIRE.NOT_AVAILABLE`.",
        fix: "Add `workers` (directory, language) to `service.json` (product/MANAGED-EXECUTION.md), or remove the job or extension.",
    },
    Operator {
        code: "OUTPUT_IO",
        why: "A file the command had to write (a generated binding, a draft, a manifest) could not be created or replaced.",
        fix: "Check the output directory exists and is writable. `aip service introspect` refuses to overwrite either of its two outputs.",
    },
    Operator {
        code: "BAD_ARGUMENT",
        why: "A combination of command-line options is not allowed (for example one that must be given together with another).",
        fix: "Read the message; `aip service <command> --help` lists the options.",
    },
];

fn operator(code: &str) -> Option<&'static Operator> {
    OPERATOR.iter().find(|o| o.code == code)
}

/// The same-named codes of the areas, for the note that tells them apart from the operator code.
fn same_name_elsewhere(code: &str) -> Vec<String> {
    renamed_from(code)
}

fn operator_text(o: &Operator) -> String {
    let others = same_name_elsewhere(o.code);
    let mut text = format!("{}  operator failure of `aip service` (no area prefix)\n\nwhy:\n  {}\n\nfix:\n  {}\n", o.code, o.why, o.fix);
    if !others.is_empty() {
        text.push_str(&format!("\nnot to be confused with: {}\n", others.join(", ")));
    }
    text
}

fn operator_json(o: &Operator) -> Value {
    json!({"code": o.code, "area": "operator", "kind": "operator", "explain": o.why, "fix": o.fix, "sameNameIn": same_name_elsewhere(o.code)})
}

/// What `aip explain-code` prints: the entry of a registered code, or, for a code of an old scheme, a note with the new
/// name(s) and their entries. `None` when the code is unknown.
pub fn explain(code: &str, json: bool) -> Option<String> {
    let code = code.to_uppercase();
    if let Some(o) = operator(&code) {
        return if json { serde_json::to_string_pretty(&operator_json(o)).ok().map(|s| s + "\n") } else { Some(operator_text(o)) };
    }
    let (note, found): (Option<String>, Vec<String>) = if render_text(&code).is_some() {
        (None, vec![code.clone()])
    } else {
        let new = renamed_from(&code);
        if new.is_empty() {
            return None;
        }
        let note = if new.len() == 1 {
            format!("note: `{code}` is the old name of {}; the code was renamed.\n\n", new[0])
        } else {
            format!("note: `{code}` was renamed; the name now belongs to {} areas: {}.\n\n", new.len(), new.join(", "))
        };
        (Some(note), new)
    };
    if json {
        let values: Vec<Value> = found.iter().filter_map(|c| entry_json(c)).collect();
        let mut out = if values.len() == 1 { values[0].clone() } else { Value::Array(values) };
        if let (Some(_), Some(o)) = (&note, out.as_object_mut()) {
            o.insert("renamedFrom".into(), json!(code));
        }
        return serde_json::to_string_pretty(&out).ok().map(|s| s + "\n");
    }
    let mut text = note.unwrap_or_default();
    text.push_str(&found.iter().filter_map(|c| render_text(c)).collect::<Vec<_>>().join("\n"));
    Some(text)
}
