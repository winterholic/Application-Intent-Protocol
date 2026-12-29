//! Optional developer advice must use actual structural reachability, not the mere presence of an incoming edge.
use aip_definition::{digest, load_str, Form};
use aip_definition_checks::load_checked;
use aip_read::{id_wire::IdWire, plan::{plan_read_with_wire, Caller}};
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn source(depth: u8, allow_nested: bool, alternate: bool) -> String {
    let select = if allow_nested { "id, sensor" } else { "id" };
    let extra_field = if alternate { "; rackAlt: Rack" } else { "" };
    let extra_edge = if alternate { "traverse rackAlt { select id, sensor }" } else { "" };
    format!(r#"
actor principal
resource Depot {{
  fields {{ id: Id; rack: Rack {extra_field} }}
  rows read when true
  expose read {{
    select id
    traverse rack {{ select {select} }}
    {extra_edge}
    traverse records via Visit.depot {{ select id, detail; limit 3 }}
    budget {{ rows 10; depth {depth}; deadline 1s; cost 1000 }}
  }}
}}
resource Rack {{
  fields {{ id: Id; sensor: Sensor }}
  rows read when true
  expose read {{ select id, sensor; traverse sensor {{ select id }} }}
}}
resource Sensor {{ fields {{ id: Id }} rows read when true expose read {{ select id }} }}
resource Visit {{
  fields {{ id: Id; depot: Depot; detail: VisitDetail }}
  rows read when true
  expose read {{ select id, detail; traverse detail {{ select id }} }}
}}
resource VisitDetail {{ fields {{ id: Id }} rows read when true expose read {{ select id }} }}
resource CycleA {{
  fields {{ id: Id; peer: CycleB? }}
  rows read when true
  expose read {{ select id, peer; traverse peer {{ select id }} }}
}}
resource CycleB {{
  fields {{ id: Id; peer: CycleA? }}
  rows read when true
  expose read {{ select id, peer; traverse peer {{ select id }} }}
}}
resource Unlinked {{ fields {{ id: Id }} rows read when true expose read {{ select id }} }}
resource Standalone {{
  fields {{ id: Id }}
  rows read when true
  expose read {{ select id; budget {{ rows 10; depth 1; deadline 1s; cost 1000 }} }}
}}
"#)
}

fn anchors(source: &str, form: Form) -> BTreeSet<String> {
    let off = load_checked(source, form, &json!({"devChecks":false})).unwrap_or_else(|e| panic!("{form:?}: {e:?}"));
    let on = load_checked(source, form, &json!({"devChecks":true})).unwrap_or_else(|e| panic!("{form:?}: {e:?}"));
    assert_eq!(digest(&on.output.execution), digest(&off.output.execution), "advice cannot change facts");
    assert!(!off.advisories.iter().any(|a| a.code == "DEF.ADVISORY_UNREACHABLE_READ"));
    on.advisories.iter().filter(|a| a.code == "DEF.ADVISORY_UNREACHABLE_READ").map(|a| a.anchor.clone()).collect()
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-29T00:00:00Z".into() }
}

fn code(facts: &Value, request: Value) -> Option<&'static str> {
    plan_read_with_wire(facts, &request, &caller(), IdWire::DecimalString).err().map(|error| error.code)
}

fn nested(relation: &str) -> Value {
    json!({"read":"Depot","select":["id",{(relation):{"select":["id",{"sensor":{"select":["id"]}}]}}],"limit":1})
}

#[test]
fn root_reachability_respects_nested_allowlists_depth_and_many_boundaries() {
    let mut mismatches = Vec::new();
    for (depth, allowed, alternate, sensor_reachable, planner_code) in [
        (2,true,false,false,Some("WIRE.DEPTH_EXCEEDED")),
        (3,false,false,false,Some("WIRE.TRAVERSE_NOT_ALLOWED")),
        (3,true,false,true,None),
        (3,false,true,true,Some("WIRE.TRAVERSE_NOT_ALLOWED")),
    ] {
        let source = source(depth, allowed, alternate);
        let facts = load_str(&source, Form::A).expect("neutral read graph").execution;
        let mut expected: BTreeSet<String> = ["CycleA","CycleB","VisitDetail","Unlinked"]
            .into_iter().map(|name| format!("resource:{name}")).collect();
        if !sensor_reachable { expected.insert("resource:Sensor".into()); }
        let variants = [
            (Form::A, source.clone()),
            (Form::ETs, format!("import {{ aip }} from '@aip/define'; export default aip`{source}`;")),
            (Form::EPy, format!("from aip.define import aip\nSPEC = aip(\"\"\"{source}\"\"\")")),
        ];
        for (form, text) in variants {
            let actual = anchors(&text, form);
            if actual != expected { mismatches.push((depth,allowed,alternate,form,expected.clone(),actual)); }
        }
        assert_eq!(code(&facts,nested("rack")), planner_code, "actual planner depth/allowlist");
        if alternate { assert_eq!(code(&facts,nested("rackAlt")),None,"independent incoming edge remains usable"); }
        assert_eq!(code(&facts,json!({"read":"Depot","select":["id",{"records":{"select":["id"]}}],"limit":1})),None);
        assert_eq!(code(&facts,json!({"read":"Depot","select":["id",{"records":{"select":[{"detail":{"select":["id"]}}]}}],"limit":1})),Some("WIRE.NESTED_TRAVERSE_NOT_ALLOWED"));
        assert_eq!(code(&facts,json!({"read":"CycleA","select":["id"],"limit":1})),Some("WIRE.NOT_ROOT_QUERYABLE"));
    }
    assert!(mismatches.is_empty(), "structurally unreachable read advice differs: {mismatches:?}");
}

#[test]
fn direct_depth_one_traversal_is_still_a_compiler_error() {
    let errors = load_str(&source(1,true,false),Form::A).err().expect("the existing compiler rejects a direct depth-one traversal");
    assert!(errors.iter().any(|d| d.code == "DEF.BUDGET_DEPTH_TOO_SMALL"), "{errors:?}");
}

#[test]
fn hard_to_one_depth_limit_stops_structural_paths_even_when_root_budget_is_larger() {
    let source = r#"
actor principal
resource Root {
  fields { id: Id; a: StepA } rows read when true
  expose read { select id; traverse a { select id, b }; budget { rows 10; depth 5; deadline 1s; cost 1000 } }
}
resource StepA { fields { id: Id; b: StepB } rows read when true expose read { select id, b; traverse b { select id, c } } }
resource StepB { fields { id: Id; c: StepC } rows read when true expose read { select id, c; traverse c { select id, d } } }
resource StepC { fields { id: Id; d: StepD } rows read when true expose read { select id, d; traverse d { select id } } }
resource StepD { fields { id: Id } rows read when true expose read { select id } }
"#;
    let facts = load_str(source, Form::A).expect("valid deep read graph").execution;
    let to_c = json!({"read":"Root","select":[{"a":{"select":[{"b":{"select":[{"c":{"select":["id"]}}]}}]}}],"limit":1});
    let to_d = json!({"read":"Root","select":[{"a":{"select":[{"b":{"select":[{"c":{"select":[{"d":{"select":["id"]}}]}}]}}]}}],"limit":1});
    assert_eq!(code(&facts,to_c),None);
    assert_eq!(code(&facts,to_d),Some("WIRE.DEPTH_EXCEEDED"));
    assert_eq!(anchors(source,Form::A),BTreeSet::from(["resource:StepD".to_string()]));
}
