//! A cursor walk must equal a full ordered query even at NULL boundaries and tied mixed keys.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
actor principal
resource Entry {
  fields { id: Id; rank: Int?; score: Int?; visible: Bool }
  rows read when visible = true
  expose read {
    select id, rank, score
    sort rank, score, id
    budget { rows 20; depth 1; deadline 2s; cost 200; cursor; nullableCursor }
  }
}
";

fn caller() -> Caller {
    Caller { actor_id: None, now: "2026-12-07T00:00:00Z".into() }
}

#[test]
fn nullable_cursor_is_explicit_and_rejects_bad_boundaries() {
    sqlgen::set_schema(&format!("aip_nullable_cursor_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    assert!(load_str(&DEF.replace("; nullableCursor", ""), Form::A).is_err());
    assert!(load_str(&DEF.replace("; cursor;", ";"), Form::A).is_err());
    let q = json!({"read":"Entry","select":["id","rank"],"sort":[{"field":"rank"}],"after":{"rank":null,"id":1}});
    let p = plan_read(&f, &q, &caller()).unwrap();
    assert!(p.sql.contains("IS NULL"));
    for bad in [json!({"rank":null,"id":null}), json!({"id":1}), json!({"rank":"bad","id":1})] {
        let mut r = q.clone();
        r["after"] = bad;
        assert!(plan_read(&f, &r, &caller()).is_err());
    }
}

#[tokio::test]
async fn walk_matches_full_order_for_every_direction_and_page_size() {
    sqlgen::set_schema(&format!("aip_nullable_cursor_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.entry(id,rank,score,visible) VALUES
        (1,NULL,NULL,true),(2,NULL,1,true),(3,1,NULL,true),(4,1,2,true),(5,1,2,true),
        (6,2,NULL,true),(7,2,1,true),(8,NULL,NULL,true),(9,0,0,false)"
    ))
    .await
    .unwrap();
    for rank in ["asc", "desc"] {
        for score in ["asc", "desc"] {
            let query = json!({"read":"Entry","select":["id","rank","score"],"sort":[{"field":"rank","dir":rank},{"field":"score","dir":score}]});
            let expected = execute(&mut db, &plan_read(&f, &query, &caller()).unwrap()).await.unwrap();
            assert_eq!(expected.len(), 8);
            for limit in [1, 2, 3, 8] {
                let mut q = query.clone();
                q["limit"] = json!(limit);
                let mut seen: Vec<Value> = vec![];
                for _ in 0..10 {
                    let rows = execute(&mut db, &plan_read(&f, &q, &caller()).unwrap()).await.unwrap();
                    let Some(last) = rows.last() else { break };
                    q["after"] = json!({"id":last["id"],"rank":last["rank"],"score":last["score"]});
                    seen.extend(rows);
                }
                assert_eq!(seen, expected, "rank={rank} score={score} limit={limit}");
            }
        }
    }
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}
