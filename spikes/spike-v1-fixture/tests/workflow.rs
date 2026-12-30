//! JOB-02/03/04/12 definition syntax: `workflow { ... }` and `priority` on `operation job`, one contract in all five forms,
//! and fail-closed diagnostics for every malformed graph.
use serde_json::json;
use spike_v1_fixture::{load_str, Form};

const CHILDREN: &str = r#"
actor principal
operation job fetchPage {
  input { url: Text(1..100); tag: Text(1..20) }
  output { length: Int }
  allow actor != null
  access events.notifications
  effect managed
  deadline 30s
  implementation "wf.fetchPage"
  priority high
}
operation job mergePages {
  input { lengths: List(Int,16) }
  output { total: Int }
  allow actor != null
  effect none
  deadline 30s
  implementation "wf.mergePages"
}
"#;

const FLOW: &str = r#"
operation job ingest {
  input { urls: List(Text,16); tag: Text(1..20) }
  output { total: Int; failed: Int; approved: Bool }
  allow actor != null
  effect none
  workflow {
    expire 3 days
    failure collect
    step fetch {
      each input.urls as url max 4
      operation fetchPage
      with { url: url; tag: input.tag }
    }
    step merge {
      after fetch
      operation mergePages
      with { lengths: fetch.length }
    }
    step approval {
      after merge
      wait approve timeout 2 days
      payload { approved: Bool }
      allow actor != null
    }
    result { total: merge.total; failed: fetch.failed; approved: approval.approved }
  }
}
"#;

fn source() -> String {
    format!("{CHILDREN}{FLOW}")
}

/// Written out as text: step order is meaningful, and a `serde_json` map would sort the keys.
fn host() -> &'static str {
    r#"{"actor":"principal","resources":{},"operations":{
        "fetchPage":{"kind":"job","input":{"url":"Text(1..100)","tag":"Text(1..20)"},"output":{"length":"Int"},"allow":"actor != null",
            "access":["events.notifications"],"effect":"managed","deadline":"30s","implementation":"wf.fetchPage","priority":"high"},
        "mergePages":{"kind":"job","input":{"lengths":"List(Int,16)"},"output":{"total":"Int"},"allow":"actor != null",
            "effect":"none","deadline":"30s","implementation":"wf.mergePages"},
        "ingest":{"kind":"job","input":{"urls":"List(Text,16)","tag":"Text(1..20)"},"output":{"total":"Int","failed":"Int","approved":"Bool"},
            "allow":"actor != null","effect":"none","workflow":{
                "expire":"3 days","failure":"collect",
                "steps":{
                    "fetch":{"each":{"over":"input.urls","as":"url","max":4},"operation":"fetchPage","with":{"url":"url","tag":"input.tag"}},
                    "merge":{"after":["fetch"],"operation":"mergePages","with":{"lengths":"fetch.length"}},
                    "approval":{"after":["merge"],"wait":{"signal":"approve","timeout":"2 days"},"payload":{"approved":"Bool"},"allow":"actor != null"}
                },
                "result":{"total":"merge.total","failed":"fetch.failed","approved":"approval.approved"}}}
    }}"#
}

#[test]
fn workflow_and_priority_have_one_contract_in_all_five_forms() {
    let source = source();
    let host = host();
    let mut canonical = None;
    for (form, wrapped) in [
        (Form::A, source.clone()),
        (Form::ETs, format!("import {{ aip }} from '@aip/define'; export default aip`{source}`;")),
        (Form::EPy, format!("from aip.define import aip\nSPEC = aip(\"\"\"{source}\"\"\")")),
        (Form::HTs, format!("import {{ define }} from '@aip/define'; export const spec = define({host});")),
        (Form::HPy, format!("from aip.define import define\nSPEC = define({host})")),
    ] {
        let facts = load_str(&wrapped, form).unwrap_or_else(|e| panic!("{form:?}: {e:?}")).execution;
        let flow = &facts["operations"]["ingest"]["workflow"];
        assert_eq!(flow["expireMs"], 3 * 86_400_000);
        assert_eq!(flow["failure"], "collect");
        assert_eq!(facts["operations"]["fetchPage"]["priority"], "high");
        assert!(facts["operations"]["mergePages"].get("priority").is_none(), "no declaration, no fact: existing digests stay");
        assert_eq!(flow["steps"][0]["each"]["max"], 4);
        assert_eq!(flow["steps"][1]["with"]["lengths"], json!({"path":["fetch","length"]}));
        assert_eq!(flow["steps"][2]["wait"], json!({"signal":"approve","timeoutMs":172_800_000}));
        assert_eq!(flow["result"]["failed"], json!({"path":["fetch","failed"]}));
        // The signer policy sees the workflow input and the payload as one namespace.
        let names: Vec<_> = flow["steps"][2]["signal"]["input"].as_array().unwrap().iter().map(|entry| entry[0].as_str().unwrap()).collect();
        assert_eq!(names, ["urls", "tag", "approved"]);
        if let Some(expected) = &canonical {
            assert_eq!(&facts, expected, "{form:?}");
        } else {
            canonical = Some(facts);
        }
    }
}

#[test]
fn a_definition_without_workflow_or_priority_keeps_its_facts_and_digest() {
    let facts = load_str(CHILDREN.replace("  priority high\n", "").as_str(), Form::A).unwrap().execution;
    for name in ["fetchPage", "mergePages"] {
        let operation = &facts["operations"][name];
        assert!(operation.get("workflow").is_none() && operation.get("priority").is_none(), "{operation}");
    }
}

fn rejected(edit: impl Fn(&str) -> String) -> String {
    let text = edit(&source());
    match load_str(&text, Form::A) {
        Ok(_) => panic!("accepted:\n{text}"),
        Err(diags) => diags.iter().map(|d| format!("{} {}", d.code, d.msg)).collect::<Vec<_>>().join("\n"),
    }
}

#[test]
fn malformed_workflows_are_refused_with_a_reason() {
    type Edit = Box<dyn Fn(&str) -> String>;
    let cases: Vec<(&str, Edit, &str)> = vec![
        (
            "forward or unknown dependency (also rules out cycles)",
            Box::new(|s| s.replace("after fetch\n      operation mergePages", "after approval\n      operation mergePages")),
            "after",
        ),
        ("unknown operation", Box::new(|s| s.replace("operation mergePages\n      with", "operation nowhere\n      with")), "nowhere"),
        (
            "step must not be the workflow itself",
            Box::new(|s| s.replace("operation mergePages\n      with", "operation ingest\n      with")),
            "ingest",
        ),
        ("child input left unfilled", Box::new(|s| s.replace("with { url: url; tag: input.tag }", "with { url: url }")), "tag"),
        (
            "child input that does not exist",
            Box::new(|s| s.replace("with { url: url; tag: input.tag }", "with { url: url; tag: input.tag; extra: 1 }")),
            "extra",
        ),
        ("type mismatch", Box::new(|s| s.replace("tag: input.tag }", "tag: 7 }")), "Int"),
        ("each over a non-list", Box::new(|s| s.replace("each input.urls as url", "each input.tag as url")), "List"),
        ("each parallelism above the ceiling", Box::new(|s| s.replace("as url max 4", "as url max 17")), "max"),
        (
            "reading a step that is not an ancestor",
            Box::new(|s| s.replace("with { lengths: fetch.length }", "with { lengths: approval.approved }")),
            "approval",
        ),
        ("unknown field of a step", Box::new(|s| s.replace("fetch.length", "fetch.nothing")), "nothing"),
        ("result must cover every output", Box::new(|s| s.replace("; approved: approval.approved }", " }")), "approved"),
        ("result of a wrong type", Box::new(|s| s.replace("total: merge.total;", "total: approval.approved;")), "Bool"),
        ("wait step without a signer policy", Box::new(|s| s.replace("      allow actor != null\n    }\n    result", "    }\n    result")), "allow"),
        ("wait timeout beyond expire", Box::new(|s| s.replace("timeout 2 days", "timeout 4 days")), "timeout"),
        ("expire above seven days", Box::new(|s| s.replace("expire 3 days", "expire 8 days")), "expire"),
        ("unknown failure policy", Box::new(|s| s.replace("failure collect", "failure ignore")), "ignore"),
        ("duplicate step name", Box::new(|s| s.replace("step merge {", "step fetch {")), "fetch"),
        (
            "workflow with an implementation",
            Box::new(|s| s.replace("effect none\n  workflow", "effect none\n  implementation \"x.y\"\n  workflow")),
            "implementation",
        ),
        ("workflow with a deadline", Box::new(|s| s.replace("effect none\n  workflow", "effect none\n  deadline 5s\n  workflow")), "deadline"),
        ("payload colliding with the input namespace", Box::new(|s| s.replace("payload { approved: Bool }", "payload { tag: Text }")), "tag"),
        ("unknown priority level", Box::new(|s| s.replace("priority high", "priority urgent")), "urgent"),
        (
            "step operation that is itself a workflow",
            Box::new(|s| {
                format!(
                    "{s}\noperation job outer {{ input {{ tag: Text(1..20) }} output {{ total: Int }} allow actor != null effect none workflow {{ step only {{ operation ingest }} result {{ total: only.total }} }} }}"
                )
            }),
            "ingest",
        ),
    ];
    for (label, edit, needle) in cases {
        let reason = rejected(edit);
        assert!(reason.contains(needle), "{label}: expected `{needle}` in\n{reason}");
    }
}

#[test]
fn priority_is_only_for_worker_jobs_and_lists_only_for_jobs() {
    assert!(load_str(&CHILDREN.replace("priority high", "priority low"), Form::A).is_ok());
    let on_read = "actor principal\noperation read r { input { a: Text } output { b: Int } allow actor != null effect none deadline 2s implementation \"x.y\" priority high }";
    assert!(load_str(on_read, Form::A).is_err(), "priority belongs to jobs");
    let list_read = "actor principal\noperation read r { input { a: List(Text,4) } output { b: Int } allow actor != null effect none deadline 2s implementation \"x.y\" }";
    assert!(load_str(list_read, Form::A).is_err(), "a read operation keeps scalar input");
    let allow_reads_list = "actor principal\noperation job j { input { a: List(Text,4) } output { b: Int } allow input.a != null effect none deadline 2s implementation \"x.y\" }";
    assert!(load_str(allow_reads_list, Form::A).is_err(), "allow cannot see a list input");
}
