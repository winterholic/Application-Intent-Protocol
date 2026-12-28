//! Ordinary query defaults and partial composition across the supported read planners.
use aip_definition::{load_str, Form};
use aip_read::id_wire::IdWire;
use aip_read::plan::{plan_read_in, Caller, Plan};
use aip_read::sqlgen::{self, Dialect};
use aip_read::{connect, execute};
use serde_json::{json, Value};
use std::sync::Once;

const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Bin {
  fields { id: Id; label: Text }
  rows read when true
  expose read { select id, label; budget { rows 3; depth 1; deadline 2s; cost 100 } }
}
resource Parcel {
  fields { id: Id; bin: Bin; priority: Int; label: Text }
  rows read when true
  expose read {
    select id, priority, label
    traverse bin { select label }
    filter priority.gte
    sort priority, id
    budget { rows 3; depth 2; deadline 2s; cost 100; cursor }
  }
}
"#;

static SCHEMA: Once = Once::new();

fn facts() -> Value {
    SCHEMA.call_once(|| sqlgen::set_schema(&format!("aip_ordinary_query_defaults_{}", std::process::id())));
    load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-28T00:00:00Z".into() }
}

fn query() -> Value {
    json!({"read":"Parcel","select":["id","priority","label",{"bin":{"select":["label"]}}],"filter":[{"field":"priority","op":"gte","value":2}]})
}

fn plan(facts: &Value, dialect: Dialect, request: &Value) -> Plan {
    plan_read_in(dialect, facts, request, &caller(), IdWire::SafeNumber).unwrap_or_else(|error| panic!("{error:?}"))
}

#[test]
fn omitted_and_explicit_ascending_direction_agree_on_both_dialects() {
    let facts = facts();
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        let mut omitted = query();
        omitted["sort"] = json!([{"field":"priority"}]);
        let mut explicit = omitted.clone();
        explicit["sort"][0]["dir"] = json!("asc");
        let a = plan(&facts, dialect, &omitted);
        let b = plan(&facts, dialect, &explicit);
        assert_eq!((&a.sql, &a.params, &a.output_type, a.cost), (&b.sql, &b.params, &b.output_type, b.cost));
        assert_eq!(a.output_type["maxRows"], 3);
        explicit["limit"] = json!(2);
        let smaller = plan(&facts, dialect, &explicit);
        assert_eq!(smaller.output_type["maxRows"], 2);
        assert_eq!(smaller.deadline_ms, a.deadline_ms);
        assert_eq!(smaller.output_type["rows"], a.output_type["rows"]);

        // A malformed explicitly supplied value is not the same as omission.
        for value in [json!(null), json!(1), json!(false), json!({}), json!([]), json!("sideways")] {
            explicit["sort"][0]["dir"] = value;
            let error = plan_read_in(dialect, &facts, &explicit, &caller(), IdWire::SafeNumber).err().expect("invalid direction");
            assert_eq!(error.code, "WIRE.BAD_REQUEST");
        }
    }
}

#[test]
fn explicit_identity_order_uses_one_tie_breaker_on_both_dialects() {
    let facts = facts();
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        let mut request = query();
        request["sort"] = json!([{"field":"priority"},{"field":"id","dir":"desc"}]);
        let p = plan(&facts, dialect, &request);
        match dialect {
            Dialect::Postgres => {
                assert!(p.sql.contains("ORDER BY t.priority ASC, t.id DESC LIMIT"), "{}", p.sql);
            }
            Dialect::MySql => {
                assert!(
                    p.sql.contains("ORDER BY (t.`priority` IS NULL) ASC, t.`priority` ASC, (t.`id` IS NULL) DESC, t.`id` DESC LIMIT"),
                    "{}",
                    p.sql
                );
            }
        }
        request["sort"] = json!([{"field":"priority"}]);
        let implicit = plan(&facts, dialect, &request);
        match dialect {
            Dialect::Postgres => assert!(implicit.sql.contains("ORDER BY t.priority ASC, t.id ASC LIMIT")),
            Dialect::MySql => assert!(implicit.sql.contains("ORDER BY (t.`priority` IS NULL) ASC, t.`priority` ASC, t.`id` ASC LIMIT")),
        }
    }
}

#[tokio::test]
async fn ordinary_partial_query_changes_preserve_filter_projection_and_pagination() {
    let facts = facts();
    let mut db = connect().await;
    let schema = sqlgen::schema();
    for statement in sqlgen::ddl(&facts).unwrap() {
        db.batch_execute(&statement).await.unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES (1);
         INSERT INTO {schema}.bin(id,label) VALUES (1,'east'),(2,'west');
         INSERT INTO {schema}.parcel(id,bin_id,priority,label) VALUES
         (11,1,3,'alder'),(12,2,2,'birch'),(13,1,2,'cedar'),
         (14,2,4,'dogwood'),(15,1,1,'elm'),(16,2,3,'fir')"
    ))
    .await
    .unwrap();

    let entries = [
        (11, 3, "alder", "east"),
        (12, 2, "birch", "west"),
        (13, 2, "cedar", "east"),
        (14, 4, "dogwood", "west"),
        (15, 1, "elm", "east"),
        (16, 3, "fir", "west"),
    ];
    let projection = |entry: &(i32, i32, &str, &str)| json!({"id":entry.0,"priority":entry.1,"label":entry.2,"bin":{"label":entry.3}});
    let visible: Vec<_> = entries.iter().filter(|entry| entry.1 >= 2).collect();

    // No sort and no limit: the contract uses id ascending and the declared budget.
    let expected: Vec<_> = visible.iter().take(3).map(|entry| projection(entry)).collect();
    let actual = execute(&mut db, &plan(&facts, Dialect::Postgres, &query())).await.unwrap();
    assert_eq!(actual, expected);

    // Changing only order and page size should preserve the predicate and nested projection.
    // Compare the full cursor traversal to an in-memory oracle, including priority ties.
    for explicit_id in [false, true] {
        let mut request = query();
        request["sort"] = if explicit_id { json!([{"field":"priority"},{"field":"id","dir":"desc"}]) } else { json!([{"field":"priority"}]) };
        request["limit"] = json!(2);
        let mut expected_entries = visible.clone();
        expected_entries.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| if explicit_id { b.0.cmp(&a.0) } else { a.0.cmp(&b.0) }));
        let expected: Vec<_> = expected_entries.iter().map(|entry| projection(entry)).collect();
        let mut actual = vec![];
        for _ in 0..expected.len() {
            let page = execute(&mut db, &plan(&facts, Dialect::Postgres, &request)).await.unwrap();
            if page.is_empty() {
                break;
            }
            let last = page.last().unwrap();
            request["after"] = json!({"priority":last["priority"], "id":last["id"]});
            actual.extend(page);
        }
        assert_eq!(actual, expected);
    }

    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
