use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
resource Category {
  fields { id: Id; owner: Member; title: Text; rank: Int; hidden: Int; note: Text? }
  rows read when owner = actor
  field hidden read when actor != null
  expose read { select id, title, rank, hidden, note }
}
resource Sale {
  fields { id: Id; category: Category? }
  rows read when true
  expose read {
    select id
    traverse category { select title, rank, hidden, note }
    relationFilter category.title.eq, category.title.contains, category.title.prefix, category.rank.gte, category.rank.isNull, category.note.isNull, entries.label.eq, entries.score.eq
    relationSort category.rank
    traverse entries via SaleEntry.sale { select label, score, hidden; limit 1 }
    sort id
    budget { rows 20; depth 2; deadline 2s; cost 200; offset 10 }
  }
}
resource SaleEntry {
  fields { id: Id; sale: Sale; owner: Member; label: Text?; score: Int; hidden: Text }
  rows read when owner = actor
  field hidden read when actor != null
  expose read { select label, score, hidden }
}
";

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-07T00:00:00Z".into() }
}

#[test]
fn relationship_contract_rejects_unexposed_and_guarded_paths() {
    sqlgen::set_schema(&format!("aip_relation_query_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    assert_eq!(f["resources"]["Sale"]["exposeRead"]["filter"], json!([]));
    assert_eq!(f["resources"]["Sale"]["exposeRead"]["relationFields"]["category.rank"], "Int");
    let req = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.rank","op":"gte","value":2}],"sort":[{"field":"category.rank"}]});
    let plan = plan_read(&f, &req, &caller()).unwrap();
    assert!(plan.sql.contains("SELECT"));
    assert!(plan.deps.contains(&"Category".to_string()));
    assert!(plan_read(&f, &json!({"read":"Sale","select":["id"],"filter":[{"field":"category.hidden","op":"eq","value":1}]}), &caller()).is_err());
    for bad in [
        DEF.replace("category.rank.gte", "category.hidden.eq"),
        DEF.replace("category.rank.gte", "category.rank.in"),
        DEF.replace("category.rank.gte", "category.rank.contains"),
        DEF.replace("category.rank.gte", "category.hidden.prefix"),
        DEF.replace("category.note.isNull", "category.hidden.isNull"),
        DEF.replace("category.rank.gte", "category.missing.eq"),
        DEF.replace("relationSort category.rank", "relationSort category.hidden"),
        DEF.replace("entries.label.eq", "entries.hidden.eq"),
        DEF.replace("entries.label.eq", "entries.label.isNull"),
        DEF.replace("relationSort category.rank", "relationSort entries.label"),
        DEF.replace("depth 2", "depth 1"),
    ] {
        assert!(load_str(&bad, Form::A).is_err());
    }
}

#[tokio::test]
async fn relation_filter_sort_respect_target_row_policy_and_nulls() {
    sqlgen::set_schema(&format!("aip_relation_query_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.member(id) VALUES (1),(2);
         INSERT INTO {s}.category(id,owner_id,title,rank,hidden,note) VALUES (1,1,'visible',2,9,'known'),(2,2,'private',999,9,'private'),(3,1,'other',1,9,NULL);
         INSERT INTO {s}.sale(id,category_id) VALUES (1,1),(2,2),(3,NULL),(4,3),(5,1)"
    ))
    .await
    .unwrap();
    let req = json!({"read":"Sale","select":["id"],"sort":[{"field":"category.rank"}]});
    let rows = execute(&mut db, &plan_read(&f, &req, &caller()).unwrap()).await.unwrap();
    assert_eq!(rows, json!([{"id":4},{"id":1},{"id":5},{"id":2},{"id":3}]).as_array().unwrap().clone());
    let q = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.rank","op":"gte","value":2}],"sort":[{"field":"category.rank"}]});
    assert_eq!(execute(&mut db, &plan_read(&f, &q, &caller()).unwrap()).await.unwrap(), vec![json!({"id":1}), json!({"id":5})]);
    let q = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.title","op":"eq","value":"private"}]});
    assert!(execute(&mut db, &plan_read(&f, &q, &caller()).unwrap()).await.unwrap().is_empty());
    // Compare the relation predicate under two actor scopes against a policy-aware SQL oracle.
    for actor in [1i64, 2] {
        let who = Caller { actor_id: Some(actor), ..caller() };
        let q = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.rank","op":"gte","value":2}],"sort":[{"field":"id"}]});
        let plan = plan_read(&f, &q, &who).unwrap();
        let expected: Vec<_> = db
            .query(
                &format!(
                    "SELECT s.id FROM {s}.sale s JOIN {s}.category c ON c.id=s.category_id
                     WHERE c.owner_id=$1 AND c.rank>=2 ORDER BY s.id"
                ),
                &[&actor],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| json!({"id":r.get::<_, i64>(0)}))
            .collect();
        assert_eq!(execute(&mut db, &plan).await.unwrap(), expected);
    }

    // The independent join must treat a forbidden target exactly like a missing one.
    // Compare both directions, including ties, against a PostgreSQL oracle.
    for (dir, sql_dir) in [("asc", "ASC"), ("desc", "DESC")] {
        let q = json!({"read":"Sale","select":["id"],"sort":[{"field":"category.rank","dir":dir}]});
        let plan = plan_read(&f, &q, &caller()).unwrap();
        let expected: Vec<_> = db
            .query(
                &format!(
                    "SELECT s.id FROM {s}.sale s LEFT JOIN {s}.category c ON c.id=s.category_id AND c.owner_id=1
                     ORDER BY c.rank {sql_dir}, s.id ASC"
                ),
                &[],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| json!({"id":r.get::<_, i64>(0)}))
            .collect();
        assert_eq!(execute(&mut db, &plan).await.unwrap(), expected);
        for limit in [1usize, 2, 4] {
            let mut limited = q.clone();
            limited["limit"] = json!(limit);
            let actual = execute(&mut db, &plan_read(&f, &limited, &caller()).unwrap()).await.unwrap();
            assert_eq!(actual, expected[..limit]);
        }
        db.batch_execute(&format!("UPDATE {s}.category SET rank=-999 WHERE id=2")).await.unwrap();
        assert_eq!(execute(&mut db, &plan).await.unwrap(), expected);
        let filtered = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.rank","op":"gte","value":2}],"sort":[{"field":"id"}]});
        assert_eq!(execute(&mut db, &plan_read(&f, &filtered, &caller()).unwrap()).await.unwrap(), vec![json!({"id":1}), json!({"id":5})]);
        db.batch_execute(&format!("UPDATE {s}.category SET rank=999 WHERE id=2")).await.unwrap();
    }

    // Explicit relation null predicates operate on the visible scalar, not the raw FK.
    for (field, is_null, expected) in [
        ("category.rank", true, vec![2, 3]),
        ("category.rank", false, vec![1, 4, 5]),
        ("category.note", true, vec![2, 3, 4]),
        ("category.note", false, vec![1, 5]),
    ] {
        let q = json!({"read":"Sale","select":["id"],"filter":[{"field":field,"op":"isNull","value":is_null}],"sort":[{"field":"id"}]});
        let plan = plan_read(&f, &q, &caller()).unwrap();
        let column = if field == "category.rank" { "rank" } else { "note" };
        let expected_rows: Vec<_> = expected.into_iter().map(|id| json!({"id":id})).collect();
        let oracle: Vec<_> = db
            .query(
                &format!(
                    "SELECT s.id FROM {s}.sale s LEFT JOIN {s}.category c ON c.id=s.category_id AND c.owner_id=1
                     WHERE (c.{column} IS NULL)=$1 ORDER BY s.id"
                ),
                &[&is_null],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| json!({"id":r.get::<_, i64>(0)}))
            .collect();
        assert_eq!(oracle, expected_rows);
        assert_eq!(execute(&mut db, &plan).await.unwrap(), oracle);
        db.batch_execute(&format!("UPDATE {s}.category SET note=NULL WHERE id=2")).await.unwrap();
        assert_eq!(execute(&mut db, &plan).await.unwrap(), oracle);
        db.batch_execute(&format!("UPDATE {s}.category SET note='private' WHERE id=2")).await.unwrap();
    }
    for value in [json!(null), json!("true"), json!(1)] {
        let q = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.rank","op":"isNull","value":value}]});
        assert_eq!(plan_read(&f, &q, &caller()).err().unwrap().code, "WIRE.BAD_VALUE");
    }
    let missing = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.rank","op":"isNull"}]});
    assert_eq!(plan_read(&f, &missing, &caller()).err().unwrap().code, "WIRE.BAD_VALUE");
    let undeclared = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.title","op":"isNull","value":true}]});
    assert_eq!(plan_read(&f, &undeclared, &caller()).err().unwrap().code, "WIRE.FILTER_NOT_ALLOWED");

    // A caller's NULL partition and page boundaries must depend on its own visible targets.
    // Test both actor scopes, both boolean directions, and both sort directions.
    for actor in [1i64, 2] {
        let who = Caller { actor_id: Some(actor), ..caller() };
        for (field, column) in [("category.rank", "rank"), ("category.note", "note")] {
            for is_null in [true, false] {
                for (dir, sql_dir) in [("asc", "ASC"), ("desc", "DESC")] {
                    let q = json!({
                        "read":"Sale","select":["id"],
                        "filter":[{"field":field,"op":"isNull","value":is_null}],
                        "sort":[{"field":"category.rank","dir":dir}]
                    });
                    let expected: Vec<_> = db
                        .query(
                            &format!(
                                "SELECT s.id FROM {s}.sale s
                                 LEFT JOIN {s}.category c ON c.id=s.category_id AND c.owner_id=$1
                                 WHERE (c.{column} IS NULL)=$2 ORDER BY c.rank {sql_dir}, s.id ASC"
                            ),
                            &[&actor, &is_null],
                        )
                        .await
                        .unwrap()
                        .iter()
                        .map(|r| json!({"id":r.get::<_, i64>(0)}))
                        .collect();
                    assert_eq!(execute(&mut db, &plan_read(&f, &q, &who).unwrap()).await.unwrap(), expected);
                    // Page through the entire result and one empty page without losing or duplicating IDs.
                    for offset in 0..=expected.len() {
                        let mut page = q.clone();
                        page["limit"] = json!(2);
                        page["offset"] = json!(offset);
                        let actual = execute(&mut db, &plan_read(&f, &page, &who).unwrap()).await.unwrap();
                        assert_eq!(actual, expected[offset..(offset + 2).min(expected.len())]);
                    }
                }
            }
        }
    }

    // Search literals, including SQL wildcard characters, only over visible target values.
    db.batch_execute(&format!("UPDATE {s}.category SET title='a%_b' WHERE id IN (1,2)")).await.unwrap();
    for (actor, expected) in [(1i64, vec![1, 5]), (2, vec![2])] {
        let who = Caller { actor_id: Some(actor), ..caller() };
        for (op, value) in [("contains", "%_"), ("prefix", "a%_")] {
            let q = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.title","op":op,"value":value}],"sort":[{"field":"id"}]});
            let plan = plan_read(&f, &q, &who).unwrap();
            assert_eq!(execute(&mut db, &plan).await.unwrap(), expected.iter().map(|id| json!({"id":id})).collect::<Vec<_>>());
        }
        for (op, value) in [("contains", "A%_"), ("prefix", "%_"), ("contains", "missing")] {
            let q = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.title","op":op,"value":value}]});
            assert!(execute(&mut db, &plan_read(&f, &q, &who).unwrap()).await.unwrap().is_empty());
        }
    }
    for (value, code) in [(json!(""), "WIRE.BAD_VALUE"), (json!(1), "WIRE.BAD_VALUE"), (json!("x".repeat(201)), "WIRE.VALUE_TOO_LONG")] {
        let q = json!({"read":"Sale","select":["id"],"filter":[{"field":"category.title","op":"contains","value":value}]});
        assert_eq!(plan_read(&f, &q, &caller()).err().unwrap().code, code);
    }

    // To-many equality is an EXISTS over all visible children, not the limited projection.
    db.batch_execute(&format!(
        "INSERT INTO {s}.sale_entry(id,sale_id,owner_id,label,score,hidden) VALUES
         (1,1,1,'first',7,'x'),(2,1,1,'match',0,'x'),(3,2,2,'match',7,'x'),(4,3,1,NULL,7,'x'),(5,1,1,'match',0,'x')"
    ))
    .await
    .unwrap();
    for actor in [1i64, 2] {
        let who = Caller { actor_id: Some(actor), ..caller() };
        let q = json!({"read":"Sale","select":["id"],"filter":[{"field":"entries.label","op":"eq","value":"match"}],"sort":[{"field":"id"}]});
        let oracle: Vec<_> = db
            .query(
                &format!(
                    "SELECT s.id FROM {s}.sale s WHERE EXISTS
                     (SELECT 1 FROM {s}.sale_entry e WHERE e.sale_id=s.id AND e.owner_id=$1 AND e.label='match') ORDER BY s.id"
                ),
                &[&actor],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| json!({"id":r.get::<_, i64>(0)}))
            .collect();
        assert_eq!(oracle, vec![json!({"id":actor})]);
        assert_eq!(execute(&mut db, &plan_read(&f, &q, &who).unwrap()).await.unwrap(), oracle);
    }

    let filters = json!([{"field":"entries.label","op":"eq","value":"match"},{"field":"entries.score","op":"eq","value":7}]);
    let separate = json!({"read":"Sale","select":["id"],"filter":filters});
    let grouped = json!({"read":"Sale","select":["id"],"filter":[{"sameChild":filters}]});
    assert_eq!(execute(&mut db, &plan_read(&f, &separate, &caller()).unwrap()).await.unwrap(), vec![json!({"id":1})]);
    assert!(execute(&mut db, &plan_read(&f, &grouped, &caller()).unwrap()).await.unwrap().is_empty());
    let who = Caller { actor_id: Some(2), ..caller() };
    assert_eq!(execute(&mut db, &plan_read(&f, &grouped, &who).unwrap()).await.unwrap(), vec![json!({"id":2})]);
    for bad in [
        json!([{"field":"entries.label","op":"eq","value":"match"}]),
        json!([{"field":"entries.label","op":"eq","value":"match"},{"field":"category.title","op":"eq","value":"first"}]),
        json!([{"field":"entries.label","op":"eq","value":"match"},{"field":"entries.hidden","op":"eq","value":"x"}]),
        json!([{"field":"entries.label","op":"eq","value":"match"},{"field":"entries.label","op":"eq","value":"first"}]),
    ] {
        let q = json!({"read":"Sale","select":["id"],"filter":[{"sameChild":bad}]});
        assert!(plan_read(&f, &q, &caller()).is_err());
    }

    // Relation cursors require explicit nullable opt-in even for non-null target scalars.
    let mut cursor_facts = f.clone();
    cursor_facts["resources"]["Sale"]["exposeRead"]["budget"]["cursor"] = json!(true);
    let cursor_query = json!({"read":"Sale","select":["id"],"sort":[{"field":"category.rank"}],"after":{"category.rank":2,"id":1}});
    assert_eq!(plan_read(&cursor_facts, &cursor_query, &caller()).err().unwrap().code, "WIRE.CURSOR_FIELD_NOT_ALLOWED");
    let cursor_definition = DEF.replace("offset 10", "offset 10; cursor; nullableCursor");
    let cursor_facts = load_str(&cursor_definition, Form::A).unwrap().execution;
    assert!(load_str(&cursor_definition.replace("; nullableCursor", ""), Form::A).is_err());
    for actor in [1i64, 2] {
        let who = Caller { actor_id: Some(actor), ..caller() };
        for (dir, sql_dir) in [("asc", "ASC"), ("desc", "DESC")] {
            let oracle = db
                .query(
                    &format!(
                        "SELECT s.id,c.rank FROM {s}.sale s LEFT JOIN {s}.category c ON c.id=s.category_id AND c.owner_id=$1
                         ORDER BY c.rank {sql_dir}, s.id ASC"
                    ),
                    &[&actor],
                )
                .await
                .unwrap();
            for (i, row) in oracle.iter().enumerate() {
                let id: i64 = row.get(0);
                let rank: Option<i64> = row.get(1);
                let q = json!({
                    "read":"Sale","select":["id"],"sort":[{"field":"category.rank","dir":dir}],
                    "after":{"category.rank":rank,"id":id},"limit":2
                });
                let expected: Vec<_> = oracle.iter().skip(i + 1).take(2).map(|r| json!({"id":r.get::<_, i64>(0)})).collect();
                assert_eq!(execute(&mut db, &plan_read(&cursor_facts, &q, &who).unwrap()).await.unwrap(), expected);
            }
        }
    }
    let wrong = json!({"read":"Sale","select":["id"],"sort":[{"field":"category.rank"}],"after":{"id":1}});
    assert_eq!(plan_read(&cursor_facts, &wrong, &caller()).err().unwrap().code, "WIRE.BAD_CURSOR");
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}
