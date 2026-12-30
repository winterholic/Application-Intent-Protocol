//! DATA-21: `expose upsert` produces identical facts in all five authoring forms and the checker fails closed.
use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};

const TEXT: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Counter {
  fields { id: Id; owner: Member; code: Text(1..20); memo: Text?; secret: Text?; hits: Int(0..100) }
  rows read when owner = actor
  unique owner, code
  unique memo
  expose create { allow owner = actor; fields owner, code, memo, secret, hits }
  transition bump { from true; allow owner = actor; to hits = hits + 1 }
  transition rename { from true; allow owner = actor; patch code }
  transition drop { from true; allow owner = actor; delete }
  transition hidden { from true; allow owner = actor; to hits = hits + 1 }
  expose apply bump { target id; bulk maxRows 1 }
  expose apply rename { target id; bulk maxRows 1 }
  expose apply drop { target id; bulk maxRows 1 }
  expose upsert { key owner, code; onConflict bump }
}
"#;

fn definition() -> Value {
    json!({
        "actor": "Member",
        "resources": {
            "Member": {"fields": {"id": "Id"}},
            "Counter": {
                "fields": {"id": "Id", "owner": "Member", "code": "Text(1..20)", "memo": "Text?", "secret": "Text?", "hits": "Int(0..100)"},
                "rows": "owner = actor",
                "unique": [["owner", "code"], ["memo"]],
                "exposeCreate": {"allow": "owner = actor", "fields": ["owner", "code", "memo", "secret", "hits"]},
                "transitions": {
                    "bump": {"from": "true", "allow": "owner = actor", "to": "hits = hits + 1"},
                    "rename": {"from": "true", "allow": "owner = actor", "patch": ["code"]},
                    "drop": {"from": "true", "allow": "owner = actor", "delete": true},
                    "hidden": {"from": "true", "allow": "owner = actor", "to": "hits = hits + 1"}
                },
                "exposeApply": {
                    "bump": {"target": ["id"], "bulkMaxRows": 1},
                    "rename": {"target": ["id"], "bulkMaxRows": 1},
                    "drop": {"target": ["id"], "bulkMaxRows": 1}
                },
                "exposeUpsert": {"key": ["owner", "code"], "onConflict": "bump"}
            }
        }
    })
}

fn object_source(form: Form) -> String {
    let data = serde_json::to_string(&definition()).expect("JSON definition");
    match form {
        Form::HTs => format!("import {{ define }} from '@aip/define';\nexport const spec = define({data});"),
        _ => format!("from aip.define import define\nSPEC = define({})", data.replace(":true", ":True").replace(":false", ":False")),
    }
}

fn errors(text: &str) -> Vec<String> {
    match load_str(text, Form::A) {
        Ok(_) => vec![],
        Err(errors) => errors.iter().map(|e| format!("{}: {}", e.code, e.msg)).collect(),
    }
}

#[test]
fn upsert_declarations_produce_identical_facts_in_all_five_forms() {
    let expected = load_str(TEXT, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    assert_eq!(expected["resources"]["Counter"]["exposeUpsert"], json!({"key":["owner","code"],"onConflict":"bump"}));
    assert!(expected["resources"]["Member"]["exposeUpsert"].is_null());
    for form in [Form::ETs, Form::EPy, Form::HTs, Form::HPy] {
        let actual = match form {
            Form::ETs => load_str(&format!("import {{ aip }} from '@aip/define';\nexport default aip`{TEXT}`;"), form).expect("TS block").execution,
            Form::EPy => load_str(&format!("from aip.define import aip\nSPEC = aip('''{TEXT}''')"), form).expect("Python block").execution,
            _ => load_str(&object_source(form), form).unwrap_or_else(|e| panic!("{form:?}: {e:?}")).execution,
        };
        assert_eq!(actual, expected, "{form:?}");
        assert_eq!(digest(&actual), digest(&expected));
    }
}

#[test]
fn definitions_without_upsert_keep_their_facts() {
    let plain = TEXT.replace("  expose upsert { key owner, code; onConflict bump }\n", "");
    let facts = load_str(&plain, Form::A).expect("plain definition").execution;
    let with = load_str(TEXT, Form::A).unwrap().execution;
    let mut stripped = with.clone();
    stripped["resources"]["Counter"].as_object_mut().unwrap().remove("exposeUpsert");
    // A null placeholder would change every digest; the key must be absent when nothing is declared.
    assert!(facts["resources"]["Counter"].get("exposeUpsert").is_none(), "{}", facts["resources"]["Counter"]);
    assert_eq!(facts, stripped);
    assert_ne!(digest(&facts), digest(&with));
}

#[test]
fn the_checker_refuses_upserts_the_runtime_would_have_to_guess() {
    let cases: Vec<(String, &str)> = vec![
        (TEXT.replace("expose create { allow owner = actor; fields owner, code, memo, secret, hits }\n", ""), "expose create"),
        (TEXT.replace("key owner, code; onConflict bump", "key code, owner; onConflict bump"), "unique"),
        (TEXT.replace("key owner, code; onConflict bump", "key owner; onConflict bump"), "unique"),
        (TEXT.replace("key owner, code; onConflict bump", "onConflict bump"), "key"),
        (TEXT.replace("key owner, code; onConflict bump", "key owner, code"), "onConflict"),
        (TEXT.replace("key owner, code; onConflict bump", "key owner, owner; onConflict bump"), "중복"),
        (TEXT.replace("key owner, code; onConflict bump", "key owner, nope; onConflict bump"), "nope"),
        (TEXT.replace("key owner, code; onConflict bump", "key memo; onConflict bump"), "memo"),
        (TEXT.replace("key owner, code; onConflict bump", "key owner, code; onConflict missing"), "missing"),
        (TEXT.replace("key owner, code; onConflict bump", "key owner, code; onConflict drop"), "drop"),
        (TEXT.replace("key owner, code; onConflict bump", "key owner, code; onConflict rename"), "rename"),
        (TEXT.replace("key owner, code; onConflict bump", "key owner, code; onConflict hidden"), "hidden"),
        (
            TEXT.replace("  expose apply bump { target id; bulk maxRows 1 }\n", "  expose apply bump { target id; bulk maxRows 1; internal }\n"),
            "bump",
        ),
        (TEXT.replace("fields owner, code, memo, secret, hits }", "fields owner, memo, secret, hits }"), "code"),
        (TEXT.replace("  rows read when owner = actor\n", "  rows read when owner = actor\n  field code read when actor != null\n"), "code"),
        (
            TEXT.replace(
                "  expose upsert { key owner, code; onConflict bump }\n",
                "  expose upsert { key owner, code; onConflict bump }\n  expose upsert { key owner, code; onConflict bump }\n",
            ),
            "중복",
        ),
        (TEXT.replace("key owner, code; onConflict bump", "key owner, code; key owner, code; onConflict bump"), "key"),
        (TEXT.replace("key owner, code; onConflict bump", "key owner, code; frobnicate bump"), "frobnicate"),
    ];
    for (text, needle) in cases {
        let found = errors(&text);
        assert!(!found.is_empty() && found.iter().any(|e| e.contains(needle)), "expected a refusal mentioning `{needle}`: {found:?}\n{text}");
    }
    assert!(errors(TEXT).is_empty(), "{:?}", errors(TEXT));
}
