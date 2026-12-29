//! Current product HTTP proof for the same independent ordinary measurement
//! definition used by aip-write's direct transaction/projection oracle.
use aip_definition::{digest, load_str, Form};
use aip_read::{connect_owned_with_url, id_wire::IdWire, sqlgen};
use aip_transport::{
    auth::{AuthError, Authenticator, Session},
    server::{listen_with_authenticator_and_deployment, DeploymentFence, Server, ServerOptions},
};
use serde_json::{json, Value};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = include_str!("../../aip-write/tests/fixtures/ordinary-measurement-reassignment.aip");

struct FixtureIdentity;
impl Authenticator for FixtureIdentity {
    fn verify_session<'a>(&'a self, token: &'a str) -> Pin<Box<dyn Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            if token == "operator" {
                Session::new(1, i64::MAX)
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        if let Ok(thread) = std::thread::Builder::new().name("measurement-http-cleanup".into()).spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = connect_owned_with_url(DB).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        }) {
            let _ = thread.join();
        }
    }
}

async fn start(facts: &Value, schema: &str) -> Server {
    listen_with_authenticator_and_deployment(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        DB.into(),
        None,
        ServerOptions::default(),
        false,
        Arc::new(FixtureIdentity),
        Some(DeploymentFence::new(schema.to_owned(), digest(facts)).unwrap()),
    )
    .await
    .unwrap()
}

async fn post(http: &reqwest::Client, server: &Server, fp: &str, path: &str, body: Value) -> Value {
    let response = http
        .post(format!("http://{}{path}", server.address))
        .bearer_auth("operator")
        .header("x-aip-contract", fp)
        .json(&body)
        .send()
        .await
        .unwrap();
    let answer: Value = response.json().await.unwrap();
    assert_eq!(answer["ok"], true, "{path}: {answer}");
    answer
}

async fn apply(http: &reqwest::Client, server: &Server, fp: &str, key: &str, request: Value) -> Value {
    post(http, server, fp, "/apply", json!({"key":key,"request":request})).await
}

fn action(name: &str, id: i64) -> Value {
    json!({"apply":name,"target":{"ids":[id]}})
}

fn transfer() -> Value {
    json!({"apply":"Measurement.transfer","target":{"ids":[12]},"values":{"bench":2}})
}

fn overview(first: Value, second: Value) -> Value {
    json!([first,second,{"id":103,"bench":3,"selected":15,"reading":10,"remark":"unrelated"}])
}

fn summary(id: i64, bench: i64, selected: Value, reading: Value, remark: Value) -> Value {
    json!({"id":id,"bench":bench,"selected":selected,"reading":reading,"remark":remark})
}

fn membership(moved: bool, withdrawn: bool) -> Vec<(i64,i64,i64,bool)> {
    vec![(11,1,7,!withdrawn),(12,if moved {2} else {1},7,true),(13,2,5,true),(14,2,15,false),(15,3,1,true)]
}

async fn assert_committed(
    http: &reqwest::Client,
    server: &Server,
    fp: &str,
    schema: &str,
    db: &tokio_postgres::Client,
    expected: &Value,
    expected_membership: &[(i64,i64,i64,bool)],
    expected_revisions: [i64;3],
) {
    let served = post(http, server, fp, "/read", json!({"query":{
        "read":"Overview","select":["id","bench","selected","reading","remark"],"sort":[{"field":"id"}]
    }})).await;
    assert_eq!(&served["rows"], expected, "fresh HTTP projection");
    let stored = db
        .query(&format!("SELECT id,bench_id,selected_id,reading,remark FROM {schema}.overview ORDER BY id"), &[])
        .await.unwrap().iter().map(|r| json!({"id":r.get::<_,i64>(0),"bench":r.get::<_,i64>(1),
            "selected":r.get::<_,Option<i64>>(2),"reading":r.get::<_,Option<i64>>(3),"remark":r.get::<_,Option<String>>(4)}))
        .collect::<Vec<_>>();
    assert_eq!(&json!(stored), expected, "stored projection");
    let actual_membership: Vec<(i64,i64,i64,bool)> = db
        .query(&format!("SELECT id,bench_id,sequence,active FROM {schema}.measurement ORDER BY id"), &[])
        .await.unwrap().iter().map(|r| (r.get(0),r.get(1),r.get(2),r.get(3))).collect();
    assert_eq!(actual_membership, expected_membership, "stable measurement IDs, order and membership");
    let revisions: Vec<i64> = db.query(&format!("SELECT revision FROM {schema}.bench ORDER BY id"), &[])
        .await.unwrap().iter().map(|r| r.get(0)).collect();
    assert_eq!(revisions, expected_revisions, "no extra or unrelated refresh");
}

fn assert_replay(original: &Value, replay: &Value) {
    assert_eq!(replay["replayed"], true, "{replay}");
    for field in ["applied","created","tags"] {
        assert_eq!(replay[field], original[field], "{replay}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ordinary_latest_group_transfer_and_withdrawal_restore_replay_over_real_http() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_measurement_http_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = Cleanup(schema.clone());
    aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
    let db = connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.operator(id) VALUES (1);
         INSERT INTO {schema}.bench(id,baseline,revision) VALUES (1,'unmeasured-a',0),(2,'unmeasured-b',0),(3,'unmeasured-c',0);
         INSERT INTO {schema}.overview(id,bench_id) VALUES (101,1),(102,2),(103,3);
         INSERT INTO {schema}.measurement(id,bench_id,sequence,active,reading,remark) VALUES
         (11,1,7,true,25,'initial'),(12,1,7,true,NULL,NULL),(13,2,5,true,33,'secondary'),
         (14,2,15,false,99,'withdrawn'),(15,3,1,true,10,'unrelated')"
    ))
    .await.unwrap();
    let fp = aip_sdk_gen::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let server = start(&facts, &schema).await;

    // An independent explicit expectation: higher ID wins the equal-sequence
    // tie; a selected NULL stays NULL, not the default for an empty group.
    let initial = overview(summary(101,1,json!(12),Value::Null,Value::Null),
                           summary(102,2,json!(13),json!(33),json!("secondary")));
    apply(&http,&server,&fp,"refresh-initial",json!({"atomic":[action("Bench.refresh",1),action("Bench.refresh",2),action("Bench.refresh",3)]})).await;
    assert_committed(&http,&server,&fp,&schema,&db,&initial,&membership(false,false),[1,1,1]).await;

    let moved = overview(summary(101,1,json!(11),json!(25),json!("initial")),
                         summary(102,2,json!(12),Value::Null,Value::Null));
    let move_request = json!({"atomic":[transfer(),action("Bench.refresh",1),action("Bench.refresh",2)]});
    let move_receipt = apply(&http,&server,&fp,"move-measurement",move_request.clone()).await;
    assert_eq!(move_receipt["applied"], json!([
        {"changed":[12],"unchanged":[]},{"changed":[1],"unchanged":[]},{"changed":[2],"unchanged":[]}
    ]));
    assert_committed(&http,&server,&fp,&schema,&db,&moved,&membership(true,false),[2,2,1]).await;

    let empty = overview(summary(101,1,Value::Null,Value::Null,json!("unmeasured-a")),
                         summary(102,2,json!(12),Value::Null,Value::Null));
    let withdraw_request = json!({"atomic":[action("Measurement.withdraw",11),action("Bench.refresh",1)]});
    let withdraw_receipt = apply(&http,&server,&fp,"withdraw-measurement",withdraw_request.clone()).await;
    assert_eq!(withdraw_receipt["applied"], json!([{"changed":[11],"unchanged":[]},{"changed":[1],"unchanged":[]}]));
    assert_committed(&http,&server,&fp,&schema,&db,&empty,&membership(true,true),[3,2,1]).await;

    server.shutdown().await.unwrap();
    drop(http);
    drop(db);
    let server = start(&facts,&schema).await;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let db = connect_owned_with_url(DB).await.unwrap();
    // Fresh listener/connection sees committed state. Replaying both previous
    // keys must return their own stored receipts, not refresh any group again.
    assert_committed(&http,&server,&fp,&schema,&db,&empty,&membership(true,true),[3,2,1]).await;
    let replay_move = apply(&http,&server,&fp,"move-measurement",move_request).await;
    assert_replay(&move_receipt,&replay_move);
    let replay_withdraw = apply(&http,&server,&fp,"withdraw-measurement",withdraw_request).await;
    assert_replay(&withdraw_receipt,&replay_withdraw);
    assert_committed(&http,&server,&fp,&schema,&db,&empty,&membership(true,true),[3,2,1]).await;

    let restored = apply(&http,&server,&fp,"restore-measurement",
                        json!({"atomic":[action("Measurement.restore",11),action("Bench.refresh",1)]})).await;
    assert_eq!(restored["applied"], json!([{"changed":[11],"unchanged":[]},{"changed":[1],"unchanged":[]}]));
    assert_committed(&http,&server,&fp,&schema,&db,&moved,&membership(true,false),[4,2,1]).await;
    server.shutdown().await.unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
