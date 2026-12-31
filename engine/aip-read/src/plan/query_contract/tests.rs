use super::*;
use crate::id_wire::IdWire;
use crate::plan::{plan_read_in, Caller};
use serde_json::json;

fn facts() -> Value {
    spike_v1_fixture::load_str(
        "actor principal resource Entry { fields { id: Id; title: Text; rank: Int?; at: Time } rows read when true expose read { select id, title, rank, at; filter title.contains, title.prefix, title.like, at.eq; sort rank, at, id; budget { rows 20; depth 1; cost 200; deadline 2s; cursor; nullableCursor; offset 100 } } }",
        spike_v1_fixture::Form::A,
    ).unwrap().execution
}

fn caller() -> Caller {
    Caller { actor_id: None, now: "2026-12-30T00:00:00Z".into() }
}

#[test]
fn checked_query_limits_reject_invalid_facts_and_explicit_nulls() {
    let budget = json!({"rows":20,"cost":200,"deadlineMs":2000});
    let limits = ReadBudget::from_facts(&budget).unwrap();
    assert_eq!(limits.limit(None).unwrap(), 20);
    assert_eq!(limits.limit(Some(&json!(1))).unwrap(), 1);
    for value in [json!(null), json!(0), json!(-1), json!("2"), json!(1.5)] {
        assert_eq!(limits.limit(Some(&value)).unwrap_err().code, "WIRE.BAD_VALUE");
    }
    assert_eq!(limits.limit(Some(&json!(21))).unwrap_err().code, "WIRE.ROWS_EXCEEDED");
    for key in ["rows", "cost", "deadlineMs"] {
        for value in [json!(null), json!(0), json!(-1)] {
            let mut bad = budget.clone();
            bad[key] = value;
            assert!(ReadBudget::from_facts(&bad).is_err());
        }
    }
    assert_eq!(offset(Some(&json!(100)), Some(100)).unwrap(), Some(100));
    assert_eq!(offset(Some(&json!(101)), Some(100)).unwrap_err().code, "WIRE.OFFSET_EXCEEDED");
    assert!(offset(Some(&json!(null)), Some(100)).is_err());
}

#[test]
fn literal_search_keeps_unicode_bounds_and_wildcard_contract() {
    let literal = "%_\\한";
    for op in ["contains", "prefix", "like", "fullText"] {
        let actual = validate_text_search(op, "Text?", literal).unwrap();
        assert_eq!(actual, if op == "like" { format!("%{literal}%") } else { literal.into() });
        assert!(validate_text_search(op, "Text", &"한".repeat(200)).is_ok());
        assert_eq!(validate_text_search(op, "Text", &"한".repeat(201)).unwrap_err().code, "WIRE.VALUE_TOO_LONG");
        assert!(validate_text_search(op, "Int", "1").is_err());
    }
    assert!(validate_text_search("contains", "Text", "").is_err());
    assert!(validate_text_search("fullText", "Text", "  ").is_err());
    assert!(validate_text_search("prefix", "Text", "").is_ok());
    assert_eq!(text_predicate(Dialect::Postgres, "contains", "t.title", "$1").unwrap(), "(strpos(t.title, $1) > 0)");
    assert_eq!(text_predicate(Dialect::MySql, "contains", "t.title", "?").unwrap(), "(LOCATE(?, t.title) > 0)");
}

#[test]
fn nullable_boundary_and_order_agree_in_both_directions() {
    assert_eq!(order_term(Dialect::Postgres, "x", false), "x ASC");
    assert_eq!(order_term(Dialect::MySql, "x", true), "(x IS NULL) DESC, x DESC");
    assert_eq!(cursor_boundary("x", None, true, false), ("x IS NULL".into(), "FALSE".into()));
    assert_eq!(cursor_boundary("x", None, true, true), ("x IS NULL".into(), "x IS NOT NULL".into()));
    let bounds = [cursor_boundary("x", Some("$1"), true, false), cursor_boundary("id", Some("$2"), false, true)];
    assert_eq!(lexicographic_after(&bounds), "(((x > $1 OR x IS NULL)) OR (x = $1 AND id < $2))");
}

#[test]
fn planner_rejects_malformed_direction_and_invalid_budget_in_both_adapters() {
    let f = facts();
    let q = json!({"read":"Entry","select":["id","rank"],"sort":[{"field":"rank","dir":"desc"}],"after":{"rank":null,"id":"7"}});
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        let plan = plan_read_in(dialect, &f, &q, &caller(), IdWire::DecimalString).unwrap();
        assert!(plan.sql.contains("IS NOT NULL"));
        for value in [json!(null), json!(1), json!(true), json!({}), json!("descending")] {
            let mut invalid = q.clone();
            invalid["sort"][0]["dir"] = value;
            assert_eq!(plan_read_in(dialect, &f, &invalid, &caller(), IdWire::DecimalString).err().unwrap().code, "WIRE.BAD_REQUEST");
        }
        for key in ["rows", "cost", "deadlineMs"] {
            let mut invalid = f.clone();
            invalid["resources"]["Entry"]["exposeRead"]["budget"][key] = Value::Null;
            assert_eq!(plan_read_in(dialect, &invalid, &q, &caller(), IdWire::DecimalString).err().unwrap().code, "WIRE.INTERNAL");
        }
    }
}

#[test]
fn timezone_equivalent_filters_bind_the_same_instant_and_exact_mysql_precision() {
    let f = facts();
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        let plan = |time: &str| {
            plan_read_in(
                dialect,
                &f,
                &json!({"read":"Entry","select":["id"],"filter":[{"field":"at","op":"eq","value":time}]}),
                &caller(),
                IdWire::DecimalString,
            )
        };
        let a = plan("2026-12-30T09:00:00.123456+09:00").unwrap();
        let b = plan("2026-12-30T00:00:00.123456Z").unwrap();
        assert_eq!(a.sql, b.sql);
        assert_eq!(a.params, b.params);
        if dialect == Dialect::MySql {
            assert_eq!(plan("2026-12-30T00:00:00.1234567Z").err().unwrap().code, "WIRE.BAD_VALUE");
        }
    }
}
