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
fn enabled_keeps_every_refusal_sorted_by_id_and_the_top_level_answer_of_the_first_row() {
    let mut failures = Failures::new(Some(IdWire::DecimalString));
    assert!(failures.refuse(EntityId::Number(7), refusal("WIRE.INVALID_STATE", "7 bad")).is_ok());
    assert!(failures.refuse(EntityId::Number(9), refusal("WIRE.FORBIDDEN", "9 no")).is_ok());
    let error = failures.finish(&[EntityId::Number(3)], 5).unwrap_err();
    let (top, list) = split(&error).expect("report suffix");
    assert_eq!(top, refusal("WIRE.INVALID_STATE", "7 bad"));
    assert_eq!(
        list.unwrap(),
        json!([{"target":"3","code":"WIRE.MISSING_TARGET"},{"target":"7","code":"WIRE.INVALID_STATE"},{"target":"9","code":"WIRE.FORBIDDEN"}])
    );
}

#[test]
fn only_missing_targets_answer_with_the_missing_count_and_the_list_is_bounded() {
    let failures = Failures::new(Some(IdWire::Legacy));
    let missing: Vec<EntityId> = (1..=4).map(EntityId::Number).collect();
    let (top, list) = split(&failures.finish(&missing, 3).unwrap_err()).unwrap();
    assert_eq!(top, refusal("WIRE.MISSING_TARGET", "대상 4개를 찾을 수 없음"));
    assert_eq!(list.unwrap().as_array().unwrap().len(), 3, "bounded by the declared bulk maxRows");
}

#[test]
fn a_declared_refusal_lists_its_app_code_and_nothing_else_of_it() {
    let mut failures = Failures::new(Some(IdWire::Legacy));
    let tagged = crate::refusal::tagged("NOT_READY", "Lot is not ready");
    assert!(failures.refuse(EntityId::Number(4), refusal(crate::refusal::CODE, &tagged)).is_ok());
    let (top, list) = split(&failures.finish(&[], 5).unwrap_err()).unwrap();
    assert_eq!(top.msg, tagged, "the top level is the ordinary typed refusal");
    assert_eq!(list.unwrap(), json!([{"target":4,"code":"WIRE.RULE_REFUSED","appCode":"NOT_READY"}]));
}

#[test]
fn nothing_refused_is_ok_and_a_broken_suffix_fails_closed() {
    assert!(Failures::new(Some(IdWire::Legacy)).finish(&[], 5).is_ok());
    let (plain, list) = split(&refusal("WIRE.INVALID_STATE", "x\u{1e}not json")).unwrap();
    assert_eq!((plain.msg.as_str(), list), ("x", None));
    assert!(split(&refusal("WIRE.INVALID_STATE", "plain")).is_none());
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
