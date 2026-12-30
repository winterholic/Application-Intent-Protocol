//! Public scalar boolean filters reuse parameter binding and never negate hidden-reference checks.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
actor principal
resource Entry {
  fields { id: Id; title: Text; n: Int?; visible: Bool; hidden: Text }
  rows read when visible = true
  field hidden read when false
  expose read {
    select id, title, n, hidden
    filter title.eq, n.eq, n.gte, n.isNull
    sort id
    budget { rows 10; depth 1; deadline 2s; cost 200; booleanFilter }
  }
}
";

fn caller() -> Caller {
    Caller { actor_id: None, now: "2026-12-07T00:00:00Z".into() }
}

fn query(tree: Value) -> Value {
    json!({"read":"Entry","select":["id"],"filterTree":tree,"limit":10})
}

#[test]
fn tree_validates_shape_boundaries_and_declarations() {
    sqlgen::set_schema(&format!("aip_filter_tree_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    let leaf = json!({"field":"title","op":"eq","value":"x'; DROP TABLE entry; --"});
    let p = plan_read(&f, &query(leaf.clone()), &caller()).unwrap();
    assert!(!p.sql.contains("DROP TABLE"));
    assert!(p.params.contains(&Some("x'; DROP TABLE entry; --".into())));
    let deep = json!({"not":{"not":{"not":{"not":leaf.clone()}}}});
    for tree in [
        deep,
        json!({"and":[]}),
        json!({"or":vec![leaf.clone();11]}),
        json!({"not":leaf.clone(),"or":[]}),
        json!({"field":"hidden","op":"eq","value":"x"}),
    ] {
        assert!(plan_read(&f, &query(tree), &caller()).is_err());
    }
    let old = load_str(&DEF.replace("; booleanFilter", ""), Form::A).unwrap().execution;
    assert!(plan_read(&old, &query(leaf.clone()), &caller()).is_err());
    let mut both = query(leaf);
    both["filter"] = json!([]);
    assert!(plan_read(&f, &both, &caller()).is_err());
}

#[test]
fn tree_leaf_budget_counts_nested_predicates() {
    sqlgen::set_schema(&format!("aip_filter_tree_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    let leaf = json!({"field":"n","op":"gte","value":2});
    let group = json!({"or":vec![leaf.clone();8]});
    let mut request = query(json!({"and":vec![group.clone();4]}));
    request["limit"] = json!(1);
    let plan = plan_read(&f, &request, &caller()).unwrap();
    let mut single = query(leaf.clone());
    single["limit"] = json!(1);
    let single_cost = plan_read(&f, &single, &caller()).unwrap().cost;
    assert!(plan.cost > single_cost, "nested leaves must contribute to the estimated cost");

    request["filterTree"] = json!({"and":[group.clone(),group.clone(),group.clone(),group,leaf]});
    let err = plan_read(&f, &request, &caller()).err().expect("33 leaves must be rejected");
    assert_eq!(err.code, "WIRE.OR_LIST_EXCEEDED");

    let mut constrained = f.clone();
    constrained["resources"]["Entry"]["exposeRead"]["budget"]["cost"] = json!(single_cost);
    let mut multiple = query(json!({"and":[{"field":"n","op":"gte","value":2},{"field":"title","op":"eq","value":"a"}]}));
    multiple["limit"] = json!(1);
    let err = plan_read(&constrained, &multiple, &caller()).err().expect("nested filters must respect the cost budget");
    assert_eq!(err.code, "WIRE.COST_EXCEEDED");
}

#[tokio::test]
async fn nested_boolean_logic_matches_sql_null_and_row_policy() {
    sqlgen::set_schema(&format!("aip_filter_tree_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.entry(id,title,n,visible,hidden) VALUES
        (1,'a',2,true,'x'),(2,'b',3,true,'x'),(3,'a',NULL,true,'x'),(4,'c',1,true,'x'),(5,'a',2,false,'x')"
    ))
    .await
    .unwrap();
    let tree = json!({"and":[{"or":[{"field":"title","op":"eq","value":"a"},{"field":"n","op":"gte","value":3}]},{"not":{"field":"n","op":"eq","value":1}}]});
    let rows = execute(&mut db, &plan_read(&f, &query(tree), &caller()).unwrap()).await.unwrap();
    assert_eq!(rows, vec![json!({"id":1}), json!({"id":2})]);
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}
