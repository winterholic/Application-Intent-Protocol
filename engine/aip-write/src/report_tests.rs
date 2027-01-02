//! Unit tests of the failure report (kept apart from `report.rs`: the wire-code scan reads that file, not `*_tests.rs`).
use super::*;

fn refusal(code: &'static str, msg: &str) -> Reject {
    Reject { code, msg: msg.into() }
}

#[test]
fn disabled_returns_the_first_error_at_once_and_records_nothing() {
    let mut failures = Failures::new(None);
    assert_eq!(failures.refuse(EntityId::Number(1), refusal("WIRE.INVALID_STATE", "x")), Err(refusal("WIRE.INVALID_STATE", "x")));
    assert!(Failures::new(None).finish(&[EntityId::Number(2)], 5).is_ok());
}

#[test]
fn enabled_lists_the_refused_rows_in_judged_order_then_the_missing_ones_and_the_first_entry_is_the_top_level_answer() {
    let mut failures = Failures::new(Some(IdWire::DecimalString));
    assert!(failures.refuse(EntityId::Number(7), refusal("WIRE.INVALID_STATE", "7 bad")).is_ok());
    assert!(failures.refuse(EntityId::Number(9), refusal("WIRE.FORBIDDEN", "9 no")).is_ok());
    let error = failures.finish(&[EntityId::Number(3)], 5).unwrap_err();
    let (top, list) = split(&error).expect("report suffix");
    assert_eq!(top, refusal("WIRE.INVALID_STATE", "7 bad"));
    assert_eq!(
        list,
        json!([{"target":"7","code":"WIRE.INVALID_STATE"},{"target":"9","code":"WIRE.FORBIDDEN"},{"target":"3","code":"WIRE.MISSING_TARGET"}])
    );
}

#[test]
fn only_missing_targets_answer_with_the_missing_count_and_the_list_is_bounded() {
    let failures = Failures::new(Some(IdWire::Legacy));
    let missing: Vec<EntityId> = (1..=4).map(EntityId::Number).collect();
    let (top, list) = split(&failures.finish(&missing, 3).unwrap_err()).unwrap();
    assert_eq!(top, refusal("WIRE.MISSING_TARGET", "대상 4개를 찾을 수 없음"));
    assert_eq!(list.as_array().unwrap().len(), 3, "bounded by the declared bulk maxRows");
}

#[test]
fn a_declared_refusal_lists_its_app_code_and_nothing_else_of_it() {
    let mut failures = Failures::new(Some(IdWire::Legacy));
    let tagged = crate::refusal::tagged("NOT_READY", "Lot is not ready");
    assert!(failures.refuse(EntityId::Number(4), refusal(crate::refusal::CODE, &tagged)).is_ok());
    let (top, list) = split(&failures.finish(&[], 5).unwrap_err()).unwrap();
    assert_eq!(top.msg, tagged, "the top level is the ordinary typed refusal");
    assert_eq!(list, json!([{"target":4,"code":"WIRE.RULE_REFUSED","appCode":"NOT_READY"}]));
}

#[test]
fn nothing_refused_is_ok_and_only_this_process_can_make_a_suffix() {
    assert!(Failures::new(Some(IdWire::Legacy)).finish(&[], 5).is_ok());
    assert!(split(&refusal("WIRE.INVALID_STATE", "plain")).is_none());
    // A caller-echoed string with the control character is never taken for a list and is never cut: split answers None, so the
    // message stays exactly as it was.
    let list = r#"[{"target":"1","code":"WIRE.FORBIDDEN"}]"#;
    for echoed in [
        "x\u{1e}not json".to_string(),
        format!("x\u{1e}{list}"),
        format!("x\u{1e}0000000000000000\u{1e}{list}"),
        format!("x\u{1e}{}\u{1e}[]", nonce()),
        format!("x\u{1e}{}\u{1e}{{\"target\":\"1\"}}", nonce()),
    ] {
        assert!(split(&refusal("WIRE.INVALID_STATE", &echoed)).is_none(), "{echoed:?}");
    }
    assert!(split(&refusal("WIRE.INVALID_STATE", &format!("x\u{1e}{}\u{1e}{list}", nonce()))).is_some(), "control: the right nonce and list pass");
}

#[test]
fn a_list_must_hold_only_listed_codes_in_the_entry_shape_and_within_the_cap() {
    let carry = |list: Value| split(&refusal("WIRE.INVALID_STATE", &format!("x\u{1e}{}\u{1e}{list}", nonce()))).is_some();
    assert!(carry(json!([{"target":4,"code":"WIRE.RULE_REFUSED","appCode":"NOT_READY"}])));
    assert!(!carry(json!([{"target":"1","code":"WIRE.BAD_VALUE"}])), "a code a target cannot carry");
    assert!(!carry(json!([{"target":"1","code":"WIRE.INVALID_STATE","appCode":"NOT_READY"}])), "appCode only for a declared refusal");
    assert!(!carry(json!([{"target":"1","code":"WIRE.RULE_REFUSED","appCode":"not ready"}])));
    assert!(!carry(json!([{"target":true,"code":"WIRE.FORBIDDEN"}])));
    assert!(!carry(json!([{"target":"1","code":"WIRE.FORBIDDEN","msg":"leak"}])), "no extra key");
    assert!(!carry(json!([1])));
    assert!(!carry(Value::Array(vec![json!({"target":"1","code":"WIRE.FORBIDDEN"}); MAX_ENTRIES + 1])));
    assert!(carry(Value::Array(vec![json!({"target":"1","code":"WIRE.FORBIDDEN"}); MAX_ENTRIES])));
}

#[test]
fn the_option_accepts_only_all() {
    let request = |value: Value| json!({"report": value}).as_object().unwrap().clone();
    assert_eq!(requested(&request(json!("all")), IdWire::Legacy).unwrap(), Some(IdWire::Legacy));
    assert_eq!(requested(&Map::new(), IdWire::Legacy).unwrap(), None);
    for bad in [json!("first"), json!(true), json!(null), json!(["all"]), json!("ALL")] {
        assert_eq!(requested(&request(bad), IdWire::Legacy).unwrap_err().code, "WIRE.BAD_VALUE");
    }
}
