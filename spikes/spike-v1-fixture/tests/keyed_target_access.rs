use serde_json::Value;
use spike_v1_fixture::{digest, load_str, Form};

const BASE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Note {
  fields { id: Id; deleted: Bool }
  rows read when false
  transition remove { allow true; from deleted = false; delete }
  expose apply remove { target id; bulk maxRows 1 }
}
"#;

fn execution(source: &str) -> Value {
    load_str(source, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution
}

#[test]
fn target_access_allow_is_optional_and_only_changes_opted_in_delete_facts() {
    let old = execution(BASE);
    let opted = execution(&BASE.replace("bulk maxRows 1", "bulk maxRows 1; targetAccess allow"));
    assert_eq!(old["resources"]["Note"]["exposeApply"]["remove"].get("targetAccess"), None);
    assert_eq!(
        old["resources"]["Note"]["exposeApply"]["remove"],
        serde_json::json!({
            "target": ["id"], "bulkMaxRows": 1, "sameScope": null, "internal": false
        })
    );
    assert_eq!(opted["resources"]["Note"]["exposeApply"]["remove"]["targetAccess"], "allow");

    let mut normalized = opted;
    normalized["resources"]["Note"]["exposeApply"]["remove"].as_object_mut().unwrap().remove("targetAccess");
    assert_eq!(normalized, old, "the optional key is the sole facts delta");
}

#[test]
fn target_access_rejects_unknown_modes_non_delete_where_and_multirow_contracts() {
    for source in [
        BASE.replace("target id; bulk maxRows 1", "target id; bulk maxRows 1; targetAccess visible"),
        BASE.replace("; delete }", "; to deleted = true }").replace("bulk maxRows 1", "bulk maxRows 1; targetAccess allow"),
        BASE.replace("target id", "target where").replace("bulk maxRows 1", "bulk maxRows 1; targetAccess allow"),
        BASE.replace("bulk maxRows 1", "bulk maxRows 2; targetAccess allow"),
    ] {
        let errors = load_str(&source, Form::A).err().expect("invalid keyed target access must fail semantic validation");
        assert!(errors.iter().any(|error| error.code == "DEF.BAD_TARGET_ACCESS"), "{errors:?}");
    }
}

#[test]
fn host_map_accepts_the_optional_key_and_preserves_its_value() {
    let host = r#"import { define } from '@aip/define';
export const spec = define({"actor":"Member","resources":{"Member":{"fields":{"id":"Id"}},"Note":{"fields":{"id":"Id","deleted":"Bool"},"rows":"false","transitions":{"remove":{"from":"deleted = false","delete":true,"allow":"true"}},"exposeApply":{"remove":{"target":["id"],"bulkMaxRows":1,"targetAccess":"allow"}}}}});"#;
    let facts = load_str(host, Form::HTs).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    assert_eq!(facts["resources"]["Note"]["exposeApply"]["remove"]["targetAccess"], "allow");

    let omitted = host.replace(",\"targetAccess\":\"allow\"", "");
    let old_host_facts = load_str(&omitted, Form::HTs).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let old_text_facts = execution(BASE);
    assert_eq!(old_host_facts, old_text_facts);
    assert_eq!(digest(&old_host_facts), digest(&old_text_facts), "the option-free facts digest stays identical across parser paths");
}
