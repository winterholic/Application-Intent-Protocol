//! Bounded to-one paths use the enclosing allowlist and every hop's visibility policies.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
resource Country {
  fields { id: Id; name: Text }
  rows read when true
  expose read { select id, name }
}
resource Region {
  fields { id: Id; owner: Member; name: Text; country: Country }
  rows read when owner = actor
  expose read { select id, name, country; traverse country { select id, name } }
}
resource Category {
  fields { id: Id; owner: Member; region: Region?; visible: Bool }
  rows read when owner = actor
  field region read when visible = true
  expose read { select id, region; traverse region { select id, name, country } }
}
resource Sale {
  fields { id: Id; category: Category? }
  rows read when true
  expose read {
    select id
    traverse category { select id, region }
    sort id
    budget { rows 10; depth 4; deadline 2s; cost 200 }
  }
}
";

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-07T00:00:00Z".into() }
}

fn request(selection: Value) -> Value {
    json!({"read":"Sale","select":["id",{"category":{"select":selection}}],"limit":10})
}

#[test]
fn nested_paths_require_each_allowlist_and_count_toward_budget() {
    sqlgen::set_schema(&format!("aip_nested_traverse_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    let shallow = plan_read(&f, &request(json!(["id"])), &caller()).unwrap();
    let two = request(json!(["id",{"region":{"select":["id","name"]}}]));
    let three = request(json!(["id",{"region":{"select":["id","name",{"country":{"select":["name"]}}]}}]));
    let p2 = plan_read(&f, &two, &caller()).unwrap();
    let p3 = plan_read(&f, &three, &caller()).unwrap();
    assert!(shallow.cost < p2.cost && p2.cost < p3.cost);
    assert!(p3.deps.contains(&"Country".to_string()));
    assert_eq!(p3.output_type["rows"]["category"]["object"]["region"]["object"]["country"]["nullable"], true);

    let no_path = load_str(&DEF.replace("traverse category { select id, region }", "traverse category { select id }"), Form::A).unwrap().execution;
    assert_eq!(plan_read(&no_path, &two, &caller()).err().unwrap().code, "WIRE.TRAVERSE_NOT_ALLOWED");
    let no_declaration = load_str(&DEF.replace("; traverse region { select id, name, country }", ""), Form::A).unwrap().execution;
    assert_eq!(plan_read(&no_declaration, &two, &caller()).err().unwrap().code, "WIRE.TRAVERSE_NOT_ALLOWED");
    let shallow_only = load_str(&DEF.replace("depth 4", "depth 2"), Form::A).unwrap().execution;
    assert_eq!(plan_read(&shallow_only, &two, &caller()).err().unwrap().code, "WIRE.DEPTH_EXCEEDED");
    let two_only = load_str(&DEF.replace("depth 4", "depth 3"), Form::A).unwrap().execution;
    assert_eq!(plan_read(&two_only, &three, &caller()).err().unwrap().code, "WIRE.DEPTH_EXCEEDED");

    let mut limited = f.clone();
    limited["resources"]["Sale"]["exposeRead"]["budget"]["cost"] = json!(p2.cost);
    assert_eq!(plan_read(&limited, &three, &caller()).err().unwrap().code, "WIRE.COST_EXCEEDED");
    let duplicate = request(json!(["region",{"region":{"select":["id"]}}]));
    assert_eq!(plan_read(&f, &duplicate, &caller()).err().unwrap().code, "WIRE.DUPLICATE");
}

#[tokio::test]
async fn nested_to_one_reapplies_row_and_source_field_policy_at_every_hop() {
    sqlgen::set_schema(&format!("aip_nested_traverse_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.member(id) VALUES (1),(2);
         INSERT INTO {s}.country(id,name) VALUES (1,'public');
         INSERT INTO {s}.region(id,owner_id,name,country_id) VALUES (1,1,'visible',1),(2,2,'private',1);
         INSERT INTO {s}.category(id,owner_id,region_id,visible) VALUES (1,1,1,true),(2,1,2,true),(3,1,1,false),(4,2,1,true),(5,1,NULL,true);
         INSERT INTO {s}.sale(id,category_id) VALUES (1,1),(2,2),(3,3),(4,4),(5,5),(6,NULL)"
    ))
    .await
    .unwrap();
    let q = request(json!(["id",{"region":{"select":["id","name",{"country":{"select":["name"]}}]}}]));
    let rows = execute(&mut db, &plan_read(&f, &q, &caller()).unwrap()).await.unwrap();
    assert_eq!(
        rows,
        vec![
            json!({"id":1,"category":{"id":1,"region":{"id":1,"name":"visible","country":{"name":"public"}}}}),
            json!({"id":2,"category":{"id":2,"region":null}}),
            json!({"id":3,"category":{"id":3,"region":null}}),
            json!({"id":4,"category":null}),
            json!({"id":5,"category":{"id":5,"region":null}}),
            json!({"id":6,"category":null}),
        ]
    );
    // Empty to-one selection is a visibility-only projection, not an invalid request.
    let rows = execute(&mut db, &plan_read(&f, &request(json!([])), &caller()).unwrap()).await.unwrap();
    assert_eq!(
        rows,
        vec![
            json!({"id":1,"category":{}}),
            json!({"id":2,"category":{}}),
            json!({"id":3,"category":{}}),
            json!({"id":4,"category":null}),
            json!({"id":5,"category":{}}),
            json!({"id":6,"category":null}),
        ]
    );
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}

#[test]
fn fanout_ceiling_includes_root_siblings_and_preserves_empty_projection() {
    sqlgen::set_schema(&format!("aip_nested_traverse_{}", std::process::id()));
    let base = load_str(DEF, Form::A).unwrap().execution;
    let empty = request(json!([]));
    assert!(plan_read(&base, &empty, &caller()).is_ok());

    // 32 root branches with two edges each exactly reach the hard limit.
    // The final shallow sibling previously bypassed it because its depth is two.
    let fields = (0..33).map(|i| format!("category{i}: Category?")).collect::<Vec<_>>().join("; ");
    let traversals = (0..33).map(|i| format!("traverse category{i} {{ select id, region }}")).collect::<Vec<_>>().join("\n    ");
    let source =
        DEF.replace("category: Category?", &fields).replace("traverse category { select id, region }", &traversals).replace("cost 200", "cost 10000");
    let facts = load_str(&source, Form::A).unwrap().execution;
    let mut selection = vec![json!("id")];
    for i in 0..32 {
        let name = format!("category{i}");
        selection.push(json!({(name): {"select":["id",{"region":{"select":["id"]}}]}}));
    }
    let q = json!({"read":"Sale","select":selection,"limit":1});
    assert!(plan_read(&facts, &q, &caller()).is_ok());
    selection.push(json!({"category32":{"select":["id"]}}));
    let q = json!({"read":"Sale","select":selection,"limit":1});
    assert_eq!(plan_read(&facts, &q, &caller()).err().unwrap().code, "WIRE.COST_EXCEEDED");
    // Reordering cannot make the same fan-out valid.
    selection.reverse();
    let q = json!({"read":"Sale","select":selection,"limit":1});
    assert_eq!(plan_read(&facts, &q, &caller()).err().unwrap().code, "WIRE.COST_EXCEEDED");
}
