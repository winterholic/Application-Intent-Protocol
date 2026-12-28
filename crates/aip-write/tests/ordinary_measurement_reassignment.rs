//! Independent ordinary data projection across atomic group reassignment.
use aip_definition::{load_str, Form};
use aip_read::{
    connect_with_url, execute,
    plan::{plan_read, Caller},
    sqlgen,
};
use aip_write::{bundle, Knobs};
use serde_json::{json, Value};
use std::time::{SystemTime, UNIX_EPOCH};

const DB: &str = aip_test_support::test_database_url!();

const SOURCE: &str = r#"
resource Operator { fields { id: Id } }
actor Operator
resource Bench {
  fields { id: Id; baseline: Text; revision: Int }
  rows read when true
  transition refresh {
    allow actor != null
    from true
    to revision = revision + 1
    update Overview where bench = this.id {
      selected = latest Measurement m where m.bench = this.id and m.active = true order by m.sequence select m.id
      reading = latest Measurement m where m.bench = this.id and m.active = true order by m.sequence select m.reading
      remark = latest Measurement m where m.bench = this.id and m.active = true order by m.sequence select m.remark otherwise this.baseline
    }
  }
  expose apply refresh { target id; bulk maxRows 1 }
}
resource Measurement {
  fields { id: Id; bench: Bench; sequence: Int; active: Bool; reading: Int?; remark: Text? }
  rows read when true
  transition transfer { allow actor != null; from true; patch bench }
  transition withdraw { allow actor != null; from active = true; to active = false }
  transition restore { allow actor != null; from active = false; to active = true }
  expose apply transfer { target id; bulk maxRows 1 }
  expose apply withdraw { target id; bulk maxRows 1 }
  expose apply restore { target id; bulk maxRows 1 }
}
resource Overview {
  fields { id: Id; bench: Bench; selected: Measurement?; reading: Int?; remark: Text? }
  rows read when true
  unique bench
  expose read {
    select id, bench, selected, reading, remark
    sort id
    budget { rows 10; depth 2; deadline 2s; cost 300 }
  }
}
"#;

#[derive(Clone, Copy)]
struct Measurement {
    id: i64,
    bench: i64,
    sequence: i64,
    active: bool,
    reading: Option<i64>,
    remark: Option<&'static str>,
}

fn oracle(measurements: &[Measurement]) -> Vec<Value> {
    [(1, "unmeasured-a"), (2, "unmeasured-b"), (3, "unmeasured-c")]
        .iter()
        .map(|(bench, baseline)| {
            let selected = measurements.iter().filter(|m| m.bench == *bench && m.active).max_by_key(|m| (m.sequence, m.id));
            let remark = match selected {
                Some(m) => m.remark,
                None => Some(*baseline),
            };
            json!({"id":100 + bench,"bench":bench,"selected":selected.map(|m| m.id),"reading":selected.and_then(|m| m.reading),"remark":remark})
        })
        .collect()
}

fn apply(resource: &str, id: i64) -> Value {
    json!({"apply":resource,"target":{"ids":[id.to_string()]}})
}

fn transfer(id: i64, bench: i64) -> Value {
    let mut req = apply("Measurement.transfer", id);
    req["values"] = json!({"bench":bench.to_string()});
    req
}

async fn committed(db: &mut tokio_postgres::Client, facts: &Value, schema: &str, caller: &Caller, measurements: &[Measurement], revisions: &[i64]) {
    let expected = oracle(measurements);
    let request = json!({"read":"Overview","select":["id","bench","selected","reading","remark"],"sort":[{"field":"id"}]});
    let actual = execute(db, &plan_read(facts, &request, caller).unwrap()).await.unwrap();
    assert_eq!(actual, expected, "served overview must match independent selection oracle");
    let raw = db
        .query(&format!("SELECT id,bench_id,selected_id,reading,remark FROM {schema}.overview ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|row| {
            json!({"id":row.get::<_,i64>(0),"bench":row.get::<_,i64>(1),"selected":row.get::<_,Option<i64>>(2),
                   "reading":row.get::<_,Option<i64>>(3),"remark":row.get::<_,Option<String>>(4)})
        })
        .collect::<Vec<_>>();
    assert_eq!(raw, expected, "stored projection must also agree");
    let raw_membership = db
        .query(&format!("SELECT id,bench_id,active FROM {schema}.measurement ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|row| (row.get::<_, i64>(0), row.get::<_, i64>(1), row.get::<_, bool>(2)))
        .collect::<Vec<_>>();
    assert_eq!(raw_membership, measurements.iter().map(|m| (m.id, m.bench, m.active)).collect::<Vec<_>>());
    let actual_revisions = db
        .query(&format!("SELECT revision FROM {schema}.bench ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get::<_, i64>(0))
        .collect::<Vec<_>>();
    assert_eq!(actual_revisions, revisions, "unrelated bench must not be refreshed");
}

#[tokio::test]
async fn reassignment_and_restore_recompute_both_projections_atomically() {
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let schema = format!("aip_measurement_reassignment_{}_{}", std::process::id(), nonce);
    sqlgen::set_schema(&schema);
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let mut db = connect_with_url(DB).await.unwrap();
    for statement in sqlgen::create_ddl_in(&schema, &facts).unwrap() {
        db.batch_execute(&statement).await.unwrap_or_else(|error| panic!("{statement}: {error}"));
    }
    let mut measurements = [
        Measurement { id: 11, bench: 1, sequence: 7, active: true, reading: Some(25), remark: Some("initial") },
        Measurement { id: 12, bench: 1, sequence: 7, active: true, reading: None, remark: None },
        Measurement { id: 13, bench: 2, sequence: 5, active: true, reading: Some(33), remark: Some("secondary") },
        Measurement { id: 14, bench: 2, sequence: 15, active: false, reading: Some(99), remark: Some("withdrawn") },
        Measurement { id: 15, bench: 3, sequence: 1, active: true, reading: Some(10), remark: Some("unrelated") },
    ];
    db.batch_execute(&format!(
        "INSERT INTO {schema}.operator(id) VALUES (1);
         INSERT INTO {schema}.bench(id,baseline,revision) VALUES (1,'unmeasured-a',0),(2,'unmeasured-b',0),(3,'unmeasured-c',0);
         INSERT INTO {schema}.overview(id,bench_id) VALUES (101,1),(102,2),(103,3);
         INSERT INTO {schema}.measurement(id,bench_id,sequence,active,reading,remark) VALUES
         (11,1,7,true,25,'initial'),(12,1,7,true,NULL,NULL),(13,2,5,true,33,'secondary'),
         (14,2,15,false,99,'withdrawn'),(15,3,1,true,10,'unrelated')"
    ))
    .await
    .unwrap();
    let caller = Caller { actor_id: Some(1), now: "2026-12-28T00:00:00Z".into() };
    let knobs = Knobs::default();
    bundle(&mut db, &facts, &json!({"atomic":[apply("Bench.refresh",1),apply("Bench.refresh",2),apply("Bench.refresh",3)]}), &caller, &knobs)
        .await
        .unwrap();
    committed(&mut db, &facts, &schema, &caller, &measurements, &[1, 1, 1]).await;

    // Moving the higher-id member of a rank tie exposes the former runner-up.
    // The new group selects the moved member and preserves its explicit nullable values.
    bundle(&mut db, &facts, &json!({"atomic":[transfer(12,2),apply("Bench.refresh",1),apply("Bench.refresh",2)]}), &caller, &knobs).await.unwrap();
    measurements[1].bench = 2;
    committed(&mut db, &facts, &schema, &caller, &measurements, &[2, 2, 1]).await;

    // An empty active group gets the declared baseline, not a stale pointer or reading.
    bundle(&mut db, &facts, &json!({"atomic":[apply("Measurement.withdraw",11),apply("Bench.refresh",1)]}), &caller, &knobs).await.unwrap();
    measurements[0].active = false;
    committed(&mut db, &facts, &schema, &caller, &measurements, &[3, 2, 1]).await;

    bundle(&mut db, &facts, &json!({"atomic":[apply("Measurement.restore",11),apply("Bench.refresh",1)]}), &caller, &knobs).await.unwrap();
    measurements[0].active = true;
    committed(&mut db, &facts, &schema, &caller, &measurements, &[4, 2, 1]).await;

    // The failed final business transition must not commit the preceding move or summaries.
    let rollback = json!({"atomic":[transfer(12,1),apply("Bench.refresh",1),apply("Bench.refresh",2),apply("Measurement.restore",11)]});
    assert_eq!(bundle(&mut db, &facts, &rollback, &caller, &knobs).await.unwrap_err().code, "WIRE.INVALID_STATE");
    committed(&mut db, &facts, &schema, &caller, &measurements, &[4, 2, 1]).await;
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
