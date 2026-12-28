//! Compiler evidence for ordinary named business conditions, not a runtime or
//! authorization acceptance test. No worker implementation is used.
use aip_definition::{digest, load_str, Form};
use serde_json::Value;

const DEFINITION: &str = r#"
actor principal
predicate fits(used: Int, capacity: Int) = used <= capacity
predicate available(used: Int, capacity: Int) = used < capacity
predicate validBin(row: SupplyBin) = fits(row.used, row.capacity)
predicate canAdd(row: SupplyBin) = available(row.used, row.capacity)
predicate validSession(row: WorkshopSession) = fits(row.reserved, row.spaces)
predicate canReserve(row: WorkshopSession) = available(row.reserved, row.spaces)
resource SupplyBin {
  fields { id: Uuid; used: Int(0..100); capacity: Int(1..100) }
  rows read when true
  check withinCapacity when validBin(this)
  transition addUnit { allow actor != null; from canAdd(this); to used = this.used + 1 }
  expose apply addUnit { target id; bulk maxRows 1 }
}
resource WorkshopSession {
  fields { id: Uuid; reserved: Int(0..100); spaces: Int(1..100) }
  rows read when true
  check withinCapacity when validSession(this)
  transition reserveSeat { allow actor != null; from canReserve(this); to reserved = this.reserved + 1 }
  expose apply reserveSeat { target id; bulk maxRows 1 }
}
operation read supplyStatus {
  input { binId: SupplyBin.Id }
  output { available: Bool }
  allow validBin(this)
  effect none
  deadline 2s
  native keyed SupplyBin {
    key binId = id
    predicate available = canAdd
  }
}
operation read sessionStatus {
  input { sessionId: WorkshopSession.Id }
  output { available: Bool }
  allow validSession(this)
  effect none
  deadline 2s
  native keyed WorkshopSession {
    key sessionId = id
    predicate available = canReserve
  }
}
"#;

fn facts(source: &str) -> Value {
    load_str(source, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution
}

#[test]
fn named_rules_link_two_independent_native_read_and_write_domains() {
    let f = facts(DEFINITION);
    for (resource, transition, operation, condition, check) in [
        ("SupplyBin", "addUnit", "supplyStatus", "canAdd", "validBin"),
        ("WorkshopSession", "reserveSeat", "sessionStatus", "canReserve", "validSession"),
    ] {
        let r = &f["resources"][resource];
        let transition_condition = &r["transitions"][transition]["from"];
        let op = &f["operations"][operation];
        let projection = &op["nativePlan"]["projections"]["available"];
        assert_eq!(transition_condition["call"], condition);
        assert_eq!(projection["value"], *transition_condition);
        assert_eq!(projection["ty"], "Bool");
        assert_eq!(r["checks"]["withinCapacity"]["call"], check);
        assert_eq!(f["predicates"][check]["body"]["call"], "fits");
        assert_eq!(f["predicates"][condition]["body"]["call"], "available");
        assert_eq!(op["dependencies"]["worker"], serde_json::json!([]));
        assert_eq!(op["implementation"], "");
    }
}

#[test]
fn one_business_rule_change_changes_one_fact_not_four_call_sites() {
    let before = facts(DEFINITION);
    let modified = DEFINITION.replace(
        "predicate available(used: Int, capacity: Int) = used < capacity",
        "predicate available(used: Int, capacity: Int) = used < capacity and capacity <= 80",
    );
    assert_ne!(modified, DEFINITION);
    let mut after = facts(&modified);
    assert_ne!(before["predicates"]["available"]["body"], after["predicates"]["available"]["body"]);
    assert_ne!(digest(&before), digest(&after));
    after["predicates"]["available"] = before["predicates"]["available"].clone();
    assert_eq!(before, after, "all read and transition call sites, checks, and other declarations remain identical");
}
