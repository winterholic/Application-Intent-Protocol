//! FINAL-01: golden canonical fingerprints for every loadable definition in the repository, and the reviewable canonical model of two
//! reference definitions. A diff here is a change of the canonical contract meaning of some definition, which must be deliberate.
//! Like the legacy golden, the pin is keyed by the execution digest: a definition whose facts changed or that was added later is not
//! compared, so editing a fixture elsewhere never fails this test. Re-bless with `AIP_BLESS=1 cargo test --test canonical_golden`.
use serde_json::{json, Map, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::canonical;
use spike_v5_sdk::compatibility::Scope;
use std::path::Path;

mod common;
use common::corpus;

const GOLDEN: &str = include_str!("golden/canonical-fingerprints.json");
const WIRE_TYPES: &str = include_str!("fixtures/contract/wire-types.aip");
// A frozen copy: the reference model must not move when another track edits the shared recruitment fixture.
const RECRUITMENT: &str = include_str!("fixtures/contract/recruitment-reference.aip");

fn bless() -> bool {
    std::env::var_os("AIP_BLESS").is_some()
}

fn golden_path(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name)
}

#[test]
fn canonical_fingerprints_of_every_definition_are_pinned() {
    let mut all = Map::new();
    for (name, facts) in corpus() {
        let mut entry = Map::new();
        entry.insert("executionDigest".into(), json!(spike_v1_fixture::digest(&facts)));
        for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
            for scope in [Scope::Apply, Scope::Extensions, Scope::AllExtensions] {
                let model = canonical::model(&facts, wire, scope);
                let fingerprint = canonical::fingerprint_of_model(&model);
                // Deterministic: a second build is byte-identical.
                assert_eq!(canonical::canonical_string(&model), canonical::canonical_string(&canonical::model(&facts, wire, scope)), "{name}");
                entry.insert(format!("{}/{}", wire.label(), scope.label()), json!(fingerprint));
            }
        }
        all.insert(name, Value::Object(entry));
    }
    let actual = Value::Object(all);
    if bless() {
        std::fs::write(golden_path("canonical-fingerprints.json"), serde_json::to_string_pretty(&actual).unwrap() + "\n").unwrap();
        return;
    }
    let expected: Value = serde_json::from_str(GOLDEN).unwrap();
    let mut compared = 0;
    for (name, entry) in expected.as_object().unwrap() {
        let Some(now) = actual.get(name.as_str()) else { continue };
        if now["executionDigest"] != entry["executionDigest"] {
            continue;
        }
        compared += 1;
        assert_eq!(now, entry, "canonical contract of {name} changed for the same facts");
    }
    assert!(compared >= 50, "only {compared} pinned definitions still match; re-bless deliberately");
}

#[test]
fn canonical_models_of_reference_definitions_are_reviewable_goldens() {
    for (name, source) in [("wire-types", WIRE_TYPES), ("recruitment", RECRUITMENT)] {
        let facts = load_str(source, Form::A).unwrap().execution;
        let model = canonical::model(&facts, IdWire::DecimalString, Scope::AllExtensions);
        let text = serde_json::to_string_pretty(&model).unwrap() + "\n";
        let path = golden_path(&format!("canonical/{name}.decimal.all-extensions.json"));
        if bless() {
            std::fs::write(&path, &text).unwrap();
            continue;
        }
        let expected = std::fs::read_to_string(&path).unwrap_or_else(|_| panic!("missing golden {}", path.display()));
        assert_eq!(text, expected, "canonical model of {name} changed");
    }
}
