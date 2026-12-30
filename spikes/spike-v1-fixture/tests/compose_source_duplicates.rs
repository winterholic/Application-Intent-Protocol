use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};

#[derive(Clone, Copy, Debug)]
enum Case {
    Unique,
    DuplicateResource,
    DuplicateExactSource,
    DuplicateFieldAlias,
    DuplicateIdentityAlias,
}

fn sources(case: Case) -> Vec<(Form, String)> {
    let slip_sources = match case {
        Case::Unique | Case::DuplicateResource => "sourceA, this",
        Case::DuplicateExactSource => "sourceA, sourceA",
        Case::DuplicateFieldAlias => "sourceA, this.sourceA",
        Case::DuplicateIdentityAlias => "this, this.id",
    };
    let create_lines = if matches!(case, Case::DuplicateResource) {
        "create Slip from sourceA; create Slip from sourceB".to_string()
    } else {
        format!("create Slip from {slip_sources}")
    };
    let text = format!(
        r#"actor principal
resource WorkItem {{
  fields {{ id: Id; sourceA: Text; sourceB: Text; finished: Bool }}
  rows read when true
  transition finish {{ from finished = false; to finished = true; allow actor != null }}
  expose apply finish {{ target id; bulk maxRows 2 }}
  expose compose {{
    bulk maxRows 2; transitions finish
    {create_lines}
    create Artifact from this.sourceB, sourceA
  }}
}}
resource Slip {{
  fields {{ id: Id; work: WorkItem?; label: Text }}
  expose create {{ fields work, label; allow true }}
}}
resource Artifact {{
  fields {{ id: Id; label: Text }}
  expose create {{ fields label; allow true }}
}}
"#
    );
    let object = json!({
        "actor":"principal",
        "resources":{
            "WorkItem":{
                "fields":{"id":"Id","sourceA":"Text","sourceB":"Text","finished":"Bool"},
                "rows":"true",
                "transitions":{"finish":{"from":"finished = false","to":"finished = true","allow":"actor != null"}},
                "exposeApply":{"finish":{"target":["id"],"bulkMaxRows":2}},
                "exposeCompose":{
                    "bulkMaxRows":2, "transitions":["finish"],
                    "creates":{"Slip":slip_sources.split(", ").collect::<Vec<_>>(),"Artifact":["this.sourceB","sourceA"]}
                }
            },
            "Slip":{"fields":{"id":"Id","work":"WorkItem?","label":"Text"},"exposeCreate":{"fields":["work","label"],"allow":"true"}},
            "Artifact":{"fields":{"id":"Id","label":"Text"},"exposeCreate":{"fields":["label"],"allow":"true"}}
        }
    });
    let mut object = object.to_string();
    if matches!(case, Case::DuplicateResource) {
        // Keep the duplicate keys in the actual host source. A JSON map
        // would normalize them before the compiler could diagnose them.
        let anchor = r#""Slip":["sourceA","this"]"#;
        assert_eq!(object.matches(anchor).count(), 1);
        object = object.replace(anchor, r#""Slip":["sourceA"],"Slip":["sourceB"]"#);
    }
    vec![
        (
            Form::ETs,
            format!("import {{ aip }} from '@aip/define'; export default aip\x60{text}\x60;"),
        ),
        (
            Form::EPy,
            format!("from aip.define import aip\nSPEC = aip(\"\"\"{text}\"\"\")"),
        ),
        (
            Form::HTs,
            format!(
                "import {{ define }} from '@aip/define'; export const spec = define({object});"
            ),
        ),
        (
            Form::HPy,
            format!("from aip.define import define\nSPEC = define({object})"),
        ),
        (Form::A, text),
    ]
}

fn assert_duplicate(form: Form, text: &str, detail: &str) {
    let errors = load_str(text, form)
        .err()
        .unwrap_or_else(|| panic!("{form:?} silently accepted duplicate {detail}"));
    assert!(
        errors
            .iter()
            .any(|error| error.code == "DEF.DUPLICATE" && error.msg.contains(detail)),
        "{form:?}: {errors:?}"
    );
}

#[test]
fn unique_compose_creates_preserve_sources_order_and_canonical_facts_in_five_forms() {
    let mut expected: Option<Value> = None;
    for (form, source) in sources(Case::Unique) {
        let facts = load_str(&source, form)
            .unwrap_or_else(|errors| panic!("{form:?}: {errors:?}"))
            .execution;
        let creates = facts["resources"]["WorkItem"]["exposeCompose"]["creates"]
            .as_object()
            .unwrap();
        assert_eq!(creates.len(), 2);
        assert_eq!(
            creates["Slip"]["sources"][0]["path"],
            json!({"root":"this","segs":["sourceA"]})
        );
        assert_eq!(
            creates["Slip"]["sources"][1]["path"],
            json!({"root":"this","segs":[]})
        );
        assert_eq!(
            creates["Artifact"]["sources"][0]["path"],
            json!({"root":"this","segs":["sourceB"]})
        );
        assert_eq!(
            creates["Artifact"]["sources"][1]["path"],
            json!({"root":"this","segs":["sourceA"]})
        );
        // The same source may independently be exposed for distinct targets.
        assert_eq!(creates["Slip"]["sources"].as_array().unwrap().len(), 2);
        assert_eq!(creates["Artifact"]["sources"].as_array().unwrap().len(), 2);
        if let Some(canonical) = &expected {
            assert_eq!(&facts, canonical, "{form:?}");
            assert_eq!(digest(&facts), digest(canonical));
        } else {
            expected = Some(facts);
        }
    }
}

#[test]
fn repeated_compose_create_resource_cannot_overwrite_an_earlier_source_list() {
    for (form, source) in sources(Case::DuplicateResource) {
        if matches!(form, Form::A | Form::ETs | Form::EPy) {
            assert_duplicate(form, &source, "Slip");
        }
    }
}

#[test]
fn host_duplicate_compose_resource_key_remains_rejected() {
    for (form, source) in sources(Case::DuplicateResource) {
        if matches!(form, Form::HTs | Form::HPy) {
            assert_duplicate(form, &source, "Slip");
        }
    }
}

#[test]
fn duplicate_compose_source_spelling_is_rejected_in_all_five_forms() {
    for (form, source) in sources(Case::DuplicateExactSource) {
        assert_duplicate(form, &source, "출처 중복");
    }
}

#[test]
fn equivalent_field_and_identity_aliases_are_single_compose_sources() {
    for case in [Case::DuplicateFieldAlias, Case::DuplicateIdentityAlias] {
        for (form, source) in sources(case) {
            assert_duplicate(form, &source, "출처 중복");
        }
    }
}
