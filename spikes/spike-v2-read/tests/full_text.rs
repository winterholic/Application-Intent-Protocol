//! PostgreSQL full-text filters are declared, parameterized and subject to row visibility.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::plan::{plan_read, plan_read_in, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
actor principal
resource Article {
  fields { id: Id; body: Text?; visible: Bool; secret: Text }
  rows read when visible = true
  field secret read when false
  expose read {
    select id, body, secret
    filter body.fullText
    sort id
    budget { rows 10; depth 1; deadline 2s; cost 100 }
  }
}
";

fn caller() -> Caller {
    Caller { actor_id: None, now: "2026-12-07T00:00:00Z".into() }
}

fn request(value: Value) -> Value {
    json!({"read":"Article","select":["id"],"filter":[{"field":"body","op":"fullText","value":value}],"limit":10})
}

#[test]
fn search_contract_bounds_input_and_rejects_unsupported_paths() {
    sqlgen::set_schema(&format!("aip_fulltext_{}", std::process::id()));
    let facts = load_str(DEF, Form::A).unwrap().execution;
    let injection = "rust'; DROP TABLE article; --";
    let req = request(json!(injection));
    let plan = plan_read(&facts, &req, &caller()).unwrap();
    assert!(plan.sql.contains("plainto_tsquery('pg_catalog.simple'"));
    assert!(!plan.sql.contains("DROP TABLE"));
    assert!(plan.params.contains(&Some(injection.into())));
    assert!(plan_read_in(sqlgen::Dialect::MySql, &facts, &req, &caller(), IdWire::Legacy).is_err());
    for bad in [json!(""), json!("   "), json!("x".repeat(201)), json!(42), json!(null)] {
        assert!(plan_read(&facts, &request(bad), &caller()).is_err());
    }
    for invalid in [
        DEF.replace("body.fullText", "secret.fullText"),
        DEF.replace("body.fullText", "visible.fullText"),
        DEF.replace("select id, body, secret", "select id, secret"),
    ] {
        assert!(load_str(&invalid, Form::A).is_err());
    }
    let old = load_str(&DEF.replace("body.fullText", "body.eq"), Form::A).unwrap().execution;
    assert!(plan_read(&old, &req, &caller()).is_err());
    let mut constrained = facts.clone();
    constrained["resources"]["Article"]["exposeRead"]["budget"]["cost"] = json!(plan.cost - 1);
    assert_eq!(plan_read(&constrained, &req, &caller()).err().unwrap().code, "WIRE.COST_EXCEEDED");
}

#[tokio::test]
async fn plain_token_search_respects_null_and_row_visibility() {
    sqlgen::set_schema(&format!("aip_fulltext_{}", std::process::id()));
    let facts = load_str(DEF, Form::A).unwrap().execution;
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&facts).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.article(id,body,visible,secret) VALUES
         (1,'Rust database',true,'x'),(2,'database RUST',true,'x'),(3,'rustacean database',true,'x'),
         (4,'Rust database',false,'x'),(5,NULL,true,'x'),(6,'Rust only',true,'x')"
    ))
    .await
    .unwrap();
    let q = request(json!("rust database"));
    let rows = execute(&mut db, &plan_read(&facts, &q, &caller()).unwrap()).await.unwrap();
    assert_eq!(rows, vec![json!({"id":1}), json!({"id":2})]);
    // Compare actual execution with an independent PostgreSQL full-text expression.
    // Hidden documents must not affect membership, even when they contain all terms.
    db.batch_execute(&format!(
        "INSERT INTO {s}.article(id,body,visible,secret) VALUES
         (7,'Rust, DATABASE!',true,'x'),(8,'rust database rust',false,'x'),
         (9,'',true,'x'),(10,'rust OR database',true,'x')"
    ))
    .await
    .unwrap();
    for terms in ["rust database", "RUST", "rust OR database", "rustacean", "notpresent", "rust' --"] {
        let q = request(json!(terms));
        let plan = plan_read(&facts, &q, &caller()).unwrap();
        let expected: Vec<_> = db
            .query(
                &format!(
                    "SELECT id FROM {s}.article WHERE visible AND
                     to_tsvector('pg_catalog.simple',body) @@ plainto_tsquery('pg_catalog.simple',$1)
                     ORDER BY id"
                ),
                &[&terms],
            )
            .await
            .unwrap()
            .iter()
            .map(|r| json!({"id":r.get::<_, i64>(0)}))
            .collect();
        assert_eq!(execute(&mut db, &plan).await.unwrap(), expected, "terms={terms}");
    }
    // An explicitly provisioned expression index can serve the exact generated
    // predicate. Force a bitmap plan only to prove eligibility, not speed.
    db.batch_execute(&format!(
        "CREATE INDEX article_body_fts_probe ON {s}.article USING gin (to_tsvector('pg_catalog.simple',body)); ANALYZE {s}.article"
    ))
    .await
    .unwrap();
    let plan = plan_read(&facts, &request(json!("rust database")), &caller()).unwrap();
    let before = execute(&mut db, &plan).await.unwrap();
    let tx = db.transaction().await.unwrap();
    tx.batch_execute("SET LOCAL enable_seqscan=off; SET LOCAL enable_indexscan=off; SET LOCAL enable_indexonlyscan=off").await.unwrap();
    let types = vec![tokio_postgres::types::Type::TEXT; plan.params.len()];
    let params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = plan.params.iter().map(|p| p as _).collect();
    let explain = tx.prepare_typed(&format!("EXPLAIN (COSTS OFF) {}", plan.sql), &types).await.unwrap();
    let lines: Vec<String> = tx.query(&explain, &params).await.unwrap().iter().map(|row| row.get(0)).collect();
    assert!(lines.iter().any(|line| line.contains("article_body_fts_probe")), "{lines:?}");
    assert_eq!(spike_v2_read::execute_in(&tx, &plan).await.unwrap(), before);
    tx.rollback().await.unwrap();
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}
