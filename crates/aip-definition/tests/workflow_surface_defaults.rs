//! All five authoring forms share the same omitted and explicit workflow
//! defaults. The independent domain is an instrument inspection.
use aip_definition::{digest, load_str, Form};
use serde_json::Value;

fn compile_five(expire: Option<&str>, failure: Option<&str>) -> Value {
    let expire_text = expire.map_or(String::new(), |x| format!("expire {x};"));
    let failure_text = failure.map_or(String::new(), |x| format!("failure {x};"));
    let text = format!(
        r#"
actor principal
operation job inspect {{
  input {{ instrument: Text }}
  output {{ reading: Int }}
  allow actor != null
  effect none
  deadline 30s
  implementation "inspection.inspect"
}}
operation job inspection {{
  input {{ instrument: Text }}
  output {{ reading: Int }}
  allow actor != null
  effect none
  workflow {{
    {expire_text}
    {failure_text}
    step measure {{
      operation inspect
      with {{ instrument: input.instrument }}
    }}
    result {{ reading: measure.reading }}
  }}
}}
"#
    );
    let expire_host = expire.map_or(String::new(), |x| format!(r#""expire":"{x}","#));
    let failure_host = failure.map_or(String::new(), |x| format!(r#""failure":"{x}","#));
    let host = format!(
        r#"{{"actor":"principal","resources":{{}},"operations":{{
        "inspect":{{"kind":"job","input":{{"instrument":"Text"}},"output":{{"reading":"Int"}},"allow":"actor != null",
            "effect":"none","deadline":"30s","implementation":"inspection.inspect"}},
        "inspection":{{"kind":"job","input":{{"instrument":"Text"}},"output":{{"reading":"Int"}},"allow":"actor != null",
            "effect":"none","workflow":{{
                {expire_host}{failure_host}
                "steps":{{"measure":{{"operation":"inspect","with":{{"instrument":"input.instrument"}}}}}},
                "result":{{"reading":"measure.reading"}}}}}}
    }}}}"#
    );
    let mut baseline = None;
    for (form, source) in [
        (Form::A, text.clone()),
        (Form::ETs, format!("import {{ aip }} from '@aip/define'; export default aip`{text}`;")),
        (Form::EPy, format!("from aip.define import aip\nSPEC = aip(\"\"\"{text}\"\"\")")),
        (Form::HTs, format!("import {{ define }} from '@aip/define'; export const spec = define({host});")),
        (Form::HPy, format!("from aip.define import define\nSPEC = define({host})")),
    ] {
        let facts = load_str(&source, form).unwrap_or_else(|e| panic!("{form:?}: {e:?}")).execution;
        if let Some(expected) = &baseline {
            assert_eq!(&facts, expected, "{form:?}");
            assert_eq!(digest(&facts), digest(expected), "{form:?}");
        } else {
            baseline = Some(facts);
        }
    }
    baseline.unwrap()
}

#[test]
fn explicit_default_is_equivalent_to_omission_in_every_surface() {
    let default = compile_five(None, None);
    let explicit = compile_five(Some("1 day"), Some("failFast"));
    assert_eq!(default, explicit);
    assert_eq!(digest(&default), digest(&explicit));
    let operation = &default["operations"]["inspection"];
    assert_eq!(operation["workflow"]["expireMs"], 86_400_000);
    assert_eq!(operation["workflow"]["failure"], "failFast");
    assert!(operation.get("priority").is_none());
    assert!(default["operations"]["inspect"].get("workflow").is_none());
}

#[test]
fn partial_override_changes_only_the_selected_workflow_fact() {
    let mut default = compile_five(None, None);
    let failure = compile_five(None, Some("collect"));
    default["operations"]["inspection"]["workflow"]["failure"] = "collect".into();
    assert_eq!(default, failure);

    let expire = compile_five(Some("2 days"), Some("collect"));
    default["operations"]["inspection"]["workflow"]["expireMs"] = 172_800_000.into();
    // The existing compiled operation deadline mirrors workflow expiry.
    default["operations"]["inspection"]["deadlineMs"] = 172_800_000.into();
    assert_eq!(default, expire);
}
