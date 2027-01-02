//! BIZ-02: `step.failures`, the failed items of a `failure collect` fan-out. It exists only for a collecting `each` step, carries
//! a marker in the facts only where it is read, and leaves every other definition's facts (and so digests) as they were.
use serde_json::json;
use spike_v1_fixture::{load_str, Form};

const CHILDREN: &str = r#"
actor principal
operation job fetchPage {
  input { url: Text(1..100) }
  output { length: Int }
  allow actor != null
  effect none
  deadline 30s
  implementation "wf.fetchPage"
}
operation job reportFailures {
  input { failures: List(Text,8) }
  output { count: Int }
  allow actor != null
  effect none
  deadline 30s
  implementation "wf.report"
}
"#;

fn flow(policy: &str, output: &str, result: &str) -> String {
    format!(
        r#"{CHILDREN}
operation job ingest {{
  input {{ urls: List(Text,8) }}
  output {{ {output} }}
  allow actor != null
  effect none
  workflow {{
    expire 1 hours
    failure {policy}
    step fetch {{
      each input.urls as url max 2
      operation fetchPage
      with {{ url: url }}
    }}
    result {{ {result} }}
  }}
}}
"#
    )
}

fn diagnostics(text: &str) -> String {
    match load_str(text, Form::A) {
        Ok(_) => panic!("accepted:\n{text}"),
        Err(diags) => diags.iter().map(|d| format!("{} {}", d.code, d.msg)).collect::<Vec<_>>().join("\n"),
    }
}

#[test]
fn a_collecting_fan_out_exposes_its_failures_with_a_marker_only_where_they_are_read() {
    let facts = load_str(&flow("collect", "failures: List(Text,8); failed: Int", "failures: fetch.failures; failed: fetch.failed"), Form::A)
        .unwrap_or_else(|e| panic!("{e:?}"))
        .execution;
    let result = &facts["operations"]["ingest"]["workflow"]["result"];
    assert_eq!(result["failures"], json!({"path":["fetch","failures"],"failures":true}));
    assert_eq!(result["failed"], json!({"path":["fetch","failed"]}), "the neighbouring read keeps its exact old fact");

    // A definition that never reads the list compiles to the facts it always did: no marker anywhere.
    let plain = load_str(&flow("collect", "failed: Int", "failed: fetch.failed"), Form::A).unwrap().execution;
    assert!(!plain["operations"]["ingest"].to_string().contains("\"failures\""), "{plain}");
    let fail_fast = load_str(&flow("failFast", "failed: Int", "failed: fetch.failed"), Form::A).unwrap().execution;
    assert!(!fail_fast["operations"]["ingest"].to_string().contains("\"failures\""), "{fail_fast}");
}

#[test]
fn the_failure_list_is_offered_only_to_a_collecting_policy() {
    let refused = diagnostics(&flow("failFast", "failures: List(Text,8)", "failures: fetch.failures"));
    assert!(refused.contains("DEF.UNSUPPORTED") && refused.contains("fetch.failures"), "{refused}");
    // The declared type is a bounded list of text: a scalar slot refuses it.
    let wrong = diagnostics(&flow("collect", "failures: Int", "failures: fetch.failures"));
    assert!(wrong.contains("DEF.TYPE_MISMATCH"), "{wrong}");
}

#[test]
fn a_failure_list_can_feed_a_later_step_as_a_bounded_list() {
    let text = format!(
        r#"{CHILDREN}
operation job ingest {{
  input {{ urls: List(Text,8) }}
  output {{ count: Int }}
  allow actor != null
  effect none
  workflow {{
    expire 1 hours
    failure collect
    step fetch {{
      each input.urls as url max 2
      operation fetchPage
      with {{ url: url }}
    }}
    step report {{
      after fetch
      operation reportFailures
      with {{ failures: fetch.failures }}
    }}
    result {{ count: report.count }}
  }}
}}
"#
    );
    let facts = load_str(&text, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    assert_eq!(facts["operations"]["ingest"]["workflow"]["steps"][1]["with"]["failures"], json!({"path":["fetch","failures"],"failures":true}));
}

#[test]
fn a_single_job_step_has_no_item_failures_and_a_child_output_named_failures_keeps_its_old_meaning() {
    let single = format!(
        r#"{CHILDREN}
operation job ingest {{
  input {{ url: Text(1..100) }}
  output {{ failures: List(Text,8) }}
  allow actor != null
  effect none
  workflow {{
    expire 1 hours
    failure collect
    step fetch {{
      operation fetchPage
      with {{ url: input.url }}
    }}
    result {{ failures: fetch.failures }}
  }}
}}
"#
    );
    assert!(diagnostics(&single).contains("DEF.UNKNOWN_SYMBOL"), "a step without a fan-out has no failure list");
    // A child that itself declares an output `failures` is collected from the succeeded items, as before this feature.
    let old = CHILDREN.replace("output { length: Int }", "output { failures: Text(1..20) }");
    let text = format!(
        r#"{old}
operation job ingest {{
  input {{ urls: List(Text,8) }}
  output {{ failures: List(Text,8) }}
  allow actor != null
  effect none
  workflow {{
    expire 1 hours
    failure failFast
    step fetch {{
      each input.urls as url max 2
      operation fetchPage
      with {{ url: url }}
    }}
    result {{ failures: fetch.failures }}
  }}
}}
"#
    );
    let facts = load_str(&text, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    assert_eq!(facts["operations"]["ingest"]["workflow"]["result"]["failures"], json!({"path":["fetch","failures"]}), "no marker: the old source");
}
