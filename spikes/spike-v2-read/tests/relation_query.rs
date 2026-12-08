use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
resource Category {
  fields { id: Id; owner: Member; title: Text; rank: Int; hidden: Int }
  rows read when owner = actor
  field hidden read when actor != null
  expose read { select id, title, rank, hidden }
}
resource Sale {
  fields { id: Id; category: Category? }
  rows read when true
  expose read {
    select id
    traverse category { select title, rank, hidden }
    relationFilter category.title.eq, category.rank.gte
    relationSort category.rank
    sort id
    budget { rows 20; depth 2; deadline 2s; cost 200 }
  }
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
        DEF.replace("category.rank.gte", "category.rank.isNull"),
        DEF.replace("category.rank.gte", "category.missing.eq"),
        DEF.replace("relationSort category.rank", "relationSort category.hidden"),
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
         INSERT INTO {s}.category(id,owner_id,title,rank,hidden) VALUES (1,1,'visible',2,9),(2,2,'private',999,9),(3,1,'other',1,9);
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
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}
