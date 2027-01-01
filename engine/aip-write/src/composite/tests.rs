use super::*;
use crate::{compose_plan, Applied, OpSpan};
use spike_v2_read::id_wire::EntityId;

fn facts() -> Value {
    json!({"resources":{"Item":{
        "fields":{"id":{"ty":"Id<Item>"},"n":{"ty":"Int"}},
        "exposeApply":{"touch":{"bulkMaxRows":400,"target":["id","where"]}},
        "transitions":{"touch":{"effects":[{"create":"Audit"}]}},
        "exposeCompose":{"bulkMaxRows":400,"transitions":["touch"],"creates":{}}
    }}})
}

#[test]
fn row_budget_counts_all_work_and_retains_adapter_callback() {
    let facts = facts();
    let request = json!([
        {"create":"Item","values":{}},
        {"apply":"Item.touch","target":{"created":0}},
        {"apply":"Item.touch","target":{"ids":["1","2"]}},
        {"apply":"Item.touch","target":{"where":[]}},
        {"compose":"Item","targets":{"ids":["1","2","3"]},"steps":[{"transition":"touch"},{"transition":"touch"}]}
    ]);
    let ops = request.as_array().unwrap();
    let (planned, rows) = plan_admission(&facts, ops, IdWire::DecimalString, compose_plan).unwrap();
    assert_eq!(rows, 410);
    assert_eq!(planned.len(), 5);
    assert!(planned[4].is_some());
    let result = plan_admission(&facts, ops, IdWire::DecimalString, |_, _, _| rej("WIRE.ADAPTER_UNSUPPORTED", "fixture"));
    assert_eq!(result.err().unwrap().code, "WIRE.ADAPTER_UNSUPPORTED");
}

#[test]
fn composite_limits_use_checked_arithmetic_and_refuse_invalid_descriptors() {
    let facts = facts();
    let full = json!({"apply":"Item.touch","target":{"ids":vec!["1"; BUNDLE_MAX_ROWS]}});
    let ops = [full.clone()];
    assert_eq!(plan_admission(&facts, &ops, IdWire::DecimalString, compose_plan).unwrap().1, BUNDLE_MAX_ROWS);
    assert_eq!(plan_admission(&facts, &[full, json!({"create":"Item"})], IdWire::DecimalString, compose_plan).err().unwrap().code, "WIRE.BULK_LIMIT");
    assert_eq!(compose_row_bound(usize::MAX, 2).unwrap_err().code, "WIRE.BULK_LIMIT");
    assert_eq!(compose_row_bound(100, 10).unwrap(), 1000);
    assert_eq!(compose_row_bound(101, 10).unwrap_err().code, "WIRE.BULK_LIMIT");
    for invalid in [json!(null), json!(-1), json!(0), json!("100")] {
        let mut changed = facts.clone();
        changed["resources"]["Item"]["exposeApply"]["touch"]["bulkMaxRows"] = invalid;
        assert_eq!(
            plan_admission(&changed, &[json!({"apply":"Item.touch","target":{"where":[]}})], IdWire::DecimalString, compose_plan).err().unwrap().code,
            "WIRE.INTERNAL"
        );
    }
    assert!(validate_operation_count(0).is_err());
    assert!(validate_operation_count(BUNDLE_MAX_OPS + 1).is_err());
}

#[test]
fn parameterized_compose_steps_are_refused_at_planning_time() {
    let mut facts = facts();
    let req = json!({"compose":"Item","targets":{"ids":["1"]},"steps":[{"transition":"touch"}]});
    assert!(compose_plan(&facts, &req, IdWire::DecimalString).is_ok());
    for key in ["patch", "expect", "input"] {
        facts["resources"]["Item"]["transitions"]["touch"][key] = json!([]);
        assert_eq!(compose_plan(&facts, &req, IdWire::DecimalString).err().unwrap().code, "WIRE.BAD_VALUE");
        facts["resources"]["Item"]["transitions"]["touch"].as_object_mut().unwrap().remove(key);
    }
}

#[test]
fn scope_is_checked_without_indexing_an_empty_result() {
    let contract = json!({"sameScope":{"path":"group"}});
    assert!(validate_scope(&contract, &[Some("a".into()), Some("a".into())]).is_ok());
    for invalid in [vec![], vec![None], vec![Some("a".into()), None], vec![Some("a".into()), Some("b".into())]] {
        assert_eq!(validate_scope(&contract, &invalid).unwrap_err().code, "WIRE.NOT_SAME_SCOPE");
    }
    assert!(validate_scope(&json!({}), &[]).is_ok());
}

fn request() -> Value {
    json!({"atomic":[
        {"create":"Item","values":{}},
        {"apply":"Item.touch","target":{"ids":["2"]}},
        {"compose":"Item","targets":{"ids":["2","3"]},"steps":[{"transition":"touch"},{"create":"Note","values":{}}]}
    ]})
}
fn outcome() -> BundleResult {
    BundleResult {
        applied: vec![
            Applied { changed: vec![EntityId::Number(2)], unchanged: vec![] },
            Applied { changed: vec![EntityId::Number(3)], unchanged: vec![EntityId::Number(2)] },
        ],
        created: 3,
        created_rows: vec![("Item".into(), Some(EntityId::Number(1))), ("Note".into(), Some(EntityId::Number(4))), ("Note".into(), None)],
        ops: vec![
            OpSpan { kind: "create", applied: 0..0, created: 0..1 },
            OpSpan { kind: "apply", applied: 0..1, created: 1..1 },
            OpSpan { kind: "compose", applied: 1..2, created: 1..3 },
        ],
    }
}

#[test]
fn mixed_bundle_receipt_is_stable_and_keeps_legacy_span_option() {
    let req = request();
    let tags = bundle_tags(&facts(), &req);
    assert_eq!(tags, vec!["Audit", "Item", "Note"]);
    let with = encode_result(outcome(), &req, IdWire::DecimalString, tags.clone(), true).unwrap();
    assert_eq!(with["applied"][0], json!({"changed":["2"],"unchanged":[]}));
    assert_eq!(with["created"][2], json!({"resource":"Note","id":null}));
    assert_eq!(with["ops"][2], json!({"kind":"compose","applied":[1,2],"created":[1,3]}));
    let without = encode_result(outcome(), &req, IdWire::DecimalString, tags, false).unwrap();
    let mut expected = with;
    expected.as_object_mut().unwrap().remove("ops");
    assert_eq!(without, expected);
}

#[test]
fn malformed_internal_receipts_are_never_encoded_as_success() {
    let edits: [fn(&mut BundleResult); 7] = [
        |o| o.created += 1,
        |o| {
            o.ops.pop();
        },
        |o| o.ops[0].kind = "apply",
        |o| o.ops[1].created.start = 0,
        |o| o.ops[2].created.end = 2,
        |o| o.ops[2].applied.end = 3,
        |o| o.applied.push(Applied { changed: vec![], unchanged: vec![] }),
    ];
    for edit in edits {
        let mut value = outcome();
        edit(&mut value);
        assert_eq!(encode_result(value, &request(), IdWire::DecimalString, vec![], false).unwrap_err().code, "WIRE.INTERNAL");
    }
}

#[test]
fn unrepresentable_id_aborts_before_receipt_serialization() {
    let mut value = outcome();
    value.created_rows[0].1 = Some(EntityId::Number(9_007_199_254_740_992));
    assert!(encode_result(value, &request(), IdWire::SafeNumber, vec![], true).is_err());
}

#[test]
fn prior_created_compose_receipt_uses_actual_direct_create_resource_and_singleton_count() {
    let request = json!({"atomic":[
        {"create":"Item","values":{}},
        {"compose":"Item","targets":{"created":0},"steps":[{"transition":"touch"},{"create":"Note","values":{}}]}
    ]});
    let result = || BundleResult {
        applied: vec![Applied { changed: vec![EntityId::Number(1)], unchanged: vec![] }],
        created: 2,
        created_rows: vec![("Item".into(), Some(EntityId::Number(1))), ("Note".into(), Some(EntityId::Number(2)))],
        ops: vec![
            OpSpan { kind: "create", applied: 0..0, created: 0..1 },
            OpSpan { kind: "compose", applied: 0..1, created: 1..2 },
        ],
    };
    for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
        let encoded = encode_result(result(), &request, wire, vec![], true).expect("valid earlier created target");
        assert_eq!(encoded["ops"][1], json!({"kind":"compose","applied":[0,1],"created":[1,2]}));
        assert_eq!(encoded["created"][0]["id"], encoded["applied"][0]["changed"][0]);
        for target in [json!({"created":1}), json!({"created":-1}), json!({"created":0,"ids":["1"]})] {
            let mut invalid = request.clone();
            invalid["atomic"][1]["targets"] = target;
            assert_eq!(encode_result(result(), &invalid, wire, vec![], true).unwrap_err().code, "WIRE.INTERNAL");
        }
        let mut invalid = request.clone();
        invalid["atomic"][0]["create"] = json!("Other");
        assert_eq!(encode_result(result(), &invalid, wire, vec![], true).unwrap_err().code, "WIRE.INTERNAL");
        for prior in [("Other".into(), Some(EntityId::Number(1))), ("Item".into(), None)] {
            let mut invalid = result();
            invalid.created_rows[0] = prior;
            assert_eq!(encode_result(invalid, &request, wire, vec![], true).unwrap_err().code, "WIRE.INTERNAL");
        }
        for affected in [
            Applied {changed:vec![],unchanged:vec![]},
            Applied {changed:vec![EntityId::Number(7)],unchanged:vec![]},
            Applied {changed:vec![EntityId::Number(1)],unchanged:vec![EntityId::Number(1)]},
        ] {
            let mut invalid = result();
            invalid.applied[0] = affected;
            assert_eq!(encode_result(invalid, &request, wire, vec![], true).unwrap_err().code, "WIRE.INTERNAL");
        }
        let mut self_request = request.clone();
        self_request["atomic"][1]["steps"][0]["on"] = json!("self");
        let mut self_result = result();
        self_result.applied[0] = Applied {changed:vec![],unchanged:vec![EntityId::Number(7)]};
        assert!(encode_result(self_result,&self_request,wire,vec![],true).is_ok());
        let mut unchanged = result();
        unchanged.applied[0] = Applied {changed:vec![],unchanged:vec![EntityId::Number(1)]};
        assert!(encode_result(unchanged,&request,wire,vec![],true).is_ok());
        let mut invalid = result();
        invalid.created = 3;
        invalid.created_rows.push(("Note".into(), Some(EntityId::Number(3))));
        invalid.ops[1].created.end = 3;
        assert_eq!(encode_result(invalid, &request, wire, vec![], true).unwrap_err().code, "WIRE.INTERNAL");
    }
}
