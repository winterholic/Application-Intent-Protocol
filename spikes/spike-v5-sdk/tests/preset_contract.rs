//! DEFAULT-02: budget presets and name-list `expose apply` are compile-time expansion, so the canonical contract, both
//! fingerprints, the public model and the generated contract module of a preset definition are byte-identical to the
//! hand-expanded definition, in every deployment scope and on both id wires.
use serde_json::Value;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::canonical;
use spike_v5_sdk::compatibility::Scope;

const NAMED: &str = r#"
actor principal
budget Standard { rows 100; depth 1; deadline 2s; cost 1000 }
resource Post {
  fields { id: Id; published: Bool; archived: Bool }
  rows read when true
  transition publish { from published = false; to published = true; allow true }
  transition archive { from archived = false; to archived = true; allow true }
  transition restore { from archived = true; to archived = false; allow true }
  expose apply publish, archive, restore { target id; bulk maxRows 1 }
  expose read { select id, published, archived; sort id; budget Standard }
}
resource Lot {
  fields { id: Uuid; level: Int; shipped: Bool; recalled: Bool }
  rows read when level >= 0
  transition ship { from shipped = false; to shipped = true; allow true }
  transition recall { from recalled = false; to recalled = true; allow true }
  expose apply ship, recall { target id; bulk maxRows 5 }
  expose read { select id, level; sort id; budget Standard { rows 50; cost 400; cursor } }
}
"#;

const EXPANDED: &str = r#"
actor principal
resource Post {
  fields { id: Id; published: Bool; archived: Bool }
  rows read when true
  transition publish { from published = false; to published = true; allow true }
  transition archive { from archived = false; to archived = true; allow true }
  transition restore { from archived = true; to archived = false; allow true }
  expose apply publish { target id; bulk maxRows 1 }
  expose apply archive { target id; bulk maxRows 1 }
  expose apply restore { target id; bulk maxRows 1 }
  expose read { select id, published, archived; sort id; budget { rows 100; depth 1; deadline 2s; cost 1000 } }
}
resource Lot {
  fields { id: Uuid; level: Int; shipped: Bool; recalled: Bool }
  rows read when level >= 0
  transition ship { from shipped = false; to shipped = true; allow true }
  transition recall { from recalled = false; to recalled = true; allow true }
  expose apply ship { target id; bulk maxRows 5 }
  expose apply recall { target id; bulk maxRows 5 }
  expose read { select id, level; sort id; budget { rows 50; depth 1; deadline 2s; cost 400; cursor } }
}
"#;

const WIRES: [IdWire; 2] = [IdWire::DecimalString, IdWire::SafeNumber];
const SCOPES: [Scope; 3] = [Scope::Apply, Scope::Extensions, Scope::AllExtensions];

fn facts(source: &str) -> Value {
    load_str(source, Form::A).unwrap_or_else(|e| panic!("{:?}", e.iter().map(|d| format!("{} {}", d.code, d.msg)).collect::<Vec<_>>())).execution
}

#[test]
fn canonical_model_and_fingerprints_are_byte_identical() {
    let (named, expanded) = (facts(NAMED), facts(EXPANDED));
    assert_eq!(named, expanded);
    for wire in WIRES {
        for scope in SCOPES {
            let (a, b) = (canonical::model(&named, wire, scope), canonical::model(&expanded, wire, scope));
            assert_eq!(canonical::canonical_string(&a), canonical::canonical_string(&b), "{wire:?} {scope:?}");
            assert_eq!(canonical::fingerprint(&named, wire, scope), canonical::fingerprint(&expanded, wire, scope), "{wire:?} {scope:?}");
            assert_eq!(scope.fingerprint(&named, wire), scope.fingerprint(&expanded, wire), "legacy {wire:?} {scope:?}");
        }
    }
}

#[test]
fn generated_contract_module_is_byte_identical() {
    let (named, expanded) = (facts(NAMED), facts(EXPANDED));
    for wire in WIRES {
        assert_eq!(spike_v5_sdk::contract_ts_with_all_extensions(&named, wire), spike_v5_sdk::contract_ts_with_all_extensions(&expanded, wire));
        assert_eq!(
            spike_v5_sdk::contract_module_with_all_extensions(&named, "./binding", wire),
            spike_v5_sdk::contract_module_with_all_extensions(&expanded, "./binding", wire)
        );
        assert_eq!(
            spike_v5_sdk::contract_fingerprint_with_all_extensions(&named, wire),
            spike_v5_sdk::contract_fingerprint_with_all_extensions(&expanded, wire)
        );
    }
    assert_eq!(spike_v5_sdk::read_descriptors(&named), spike_v5_sdk::read_descriptors(&expanded));
    assert_eq!(spike_v5_sdk::apply_input_descriptors(&named), spike_v5_sdk::apply_input_descriptors(&expanded));
}

#[test]
fn a_different_preset_value_is_a_different_contract() {
    // The equality above is not vacuous: change one number of the preset and the fingerprint moves.
    let tighter = NAMED.replace("budget Standard { rows 100;", "budget Standard { rows 90;");
    assert_ne!(
        canonical::fingerprint(&facts(NAMED), IdWire::DecimalString, Scope::AllExtensions),
        canonical::fingerprint(&facts(&tighter), IdWire::DecimalString, Scope::AllExtensions)
    );
}
