//! Durable jobs reach business data only through declared read/apply capabilities and the job principal's policies.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    server::{listen_with_managed, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

struct SchemaCleanup(String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        });
        let _ = cleanup.join();
    }
}

struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: 1, issued_at: self.iat, min_iat: 0 };
            self.verify_durable(&grant).await?;
            Session::new_durable(grant, self.iat + 600)
        })
    }
    fn verify_durable<'a>(
        &'a self,
        g: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&g.issuer, &g.subject, &g.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

async fn post(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer owner\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

async fn settle(addr: std::net::SocketAddr, fp: &str, id: &str) -> Value {
    for _ in 0..200 {
        let status = post(addr, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn durable_jobs_read_and_apply_business_data_with_principal_policies_and_atomic_journal() {
    let schema = format!("aip_job_data_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/job-data.aip"), Form::A).unwrap().execution;
    assert_eq!(facts["operations"]["settle"]["access"], json!({"read.Order":true,"apply.Order.pay":true}));
    assert_eq!(facts["operations"]["settle"]["dependencies"]["worker"], json!(["database"]));
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        db.batch_execute(&format!(
            "DELETE FROM {schema}.\"order\"; INSERT INTO {schema}.\"order\"(id,member_id,paid) VALUES(11,1,false),(12,1,false),(99,2,false)"
        ))
        .await
        .unwrap();
        let server = listen_with_managed(
            facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-data").into() }),
            ServerOptions::default(),
            false,
            auth.clone(),
            Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
            None,
            false,
        )
        .await
        .unwrap();
        let addr = server.address;
        let label = format!("{lang:?}").to_lowercase();
        let queued =
            post(addr, "/jobs/enqueue", &fp, json!({"operation":"settle","input":{"other":99},"key":format!("settle-{label}"),"delayMs":0})).await;
        let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{lang:?} enqueue: {queued}")).to_string();
        let status = settle(addr, &fp, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &fp, json!({"id":id})).await;
        let output = &result["output"];
        // Row policy hides member 2's order from both the read and the transition.
        assert_eq!(output["visible"], 2, "{lang:?}: {result}");
        assert_eq!(output["paid"], 2, "{lang:?}: {result}");
        // Same code as a direct /apply on an invisible row, so the job learns nothing about rows its principal cannot see.
        assert_eq!(output["denied"], "WIRE.MISSING_TARGET", "{lang:?}: {result}");
        // The repeated key replays the journaled result instead of re-running a now-invalid transition.
        assert_eq!(output["replayed"], true, "{lang:?}: {result}");
        let paid: Vec<(i64, bool)> = db
            .query(&format!("SELECT id,paid FROM {schema}.\"order\" ORDER BY id"), &[])
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect();
        assert_eq!(paid, vec![(11, true), (12, true), (99, false)], "{lang:?}");
        let journal: Vec<(String, String)> = db
            .query(&format!("SELECT effect_key,state FROM {schema}.aip_effects WHERE run_id=$1::text::uuid ORDER BY effect_key"), &[&id])
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get(1)))
            .collect();
        assert_eq!(journal.len(), 3, "{lang:?}: {journal:?}");
        assert_eq!(journal.iter().filter(|(_, state)| state == "SUCCEEDED").count(), 2, "{lang:?}: {journal:?}");
        assert_eq!(journal.iter().filter(|(_, state)| state == "FAILED").count(), 1, "{lang:?}: {journal:?}");

        // A job without the transition capability cannot write, even for rows its principal could change.
        db.batch_execute(&format!("UPDATE {schema}.\"order\" SET paid=false WHERE id=11")).await.unwrap();
        let queued = post(addr, "/jobs/enqueue", &fp, json!({"operation":"sneaky","input":{},"key":format!("sneaky-{label}"),"delayMs":0})).await;
        let id = queued["run"]["id"].as_str().unwrap().to_string();
        let status = settle(addr, &fp, &id).await;
        assert_eq!(status["run"]["state"], "FAILED", "{lang:?}: {status}");
        assert_eq!(status["run"]["error"], "WIRE.ACCESS_NOT_DECLARED", "{lang:?}: {status}");
        let changed: bool = db.query_one(&format!("SELECT paid FROM {schema}.\"order\" WHERE id=11"), &[]).await.unwrap().get(0);
        assert!(!changed, "{lang:?}: undeclared apply changed data");

        // A worker crash after a committed transition retries the job; the retry replays the journaled result.
        db.batch_execute(&format!("UPDATE {schema}.\"order\" SET paid=false WHERE id=11")).await.unwrap();
        let queued = post(addr, "/jobs/enqueue", &fp, json!({"operation":"crashy","input":{},"key":format!("crashy-{label}"),"delayMs":0})).await;
        let id = queued["run"]["id"].as_str().unwrap().to_string();
        let status = settle(addr, &fp, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        assert_eq!(status["run"]["attempt"], 2, "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &fp, json!({"id":id})).await;
        assert_eq!(result["output"], json!({"seenPaid":true,"changed":1}), "{lang:?}: {result}");
        let queued = post(addr, "/jobs/enqueue", &fp, json!({"operation":"modifyNote","input":{},"key":format!("note-{label}"),"delayMs":0})).await;
        let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
        let status = settle(addr, &fp, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let output = post(addr, "/jobs/result", &fp, json!({"id":id})).await["output"].clone();
        assert_eq!(output["replayed"], true, "{output}");
        assert_eq!(output["conflict"], true, "{output}");
        assert_eq!(output["denied"], "WIRE.MISSING_TARGET", "{output}");
        let row = db
            .query_one(&format!("SELECT title,version,stock FROM {schema}.job_note WHERE id=$1"), &[&output["id"].as_i64().unwrap()])
            .await
            .unwrap();
        assert_eq!(row.get::<_, String>(0), "edited");
        assert_eq!(row.get::<_, i64>(1), 1);
        assert_eq!(row.get::<_, i64>(2), 7);
        let journal = db.query_one(
            &format!("SELECT count(*) FILTER (WHERE state='SUCCEEDED'),count(*) FILTER (WHERE state='FAILED'),count(*) FILTER (WHERE state='PENDING') FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"),
            &[&id],
        ).await.unwrap();
        assert_eq!((journal.get::<_, i64>(0), journal.get::<_, i64>(1), journal.get::<_, i64>(2)), (3, 1, 0));
        db.batch_execute(&format!("DELETE FROM {schema}.job_note")).await.unwrap();

        // Collection checkpoint: crash after the committed advance, then replay
        // its original receipt. A new run with a stale version cannot overwrite it.
        db.batch_execute(&format!(
            "DELETE FROM {schema}.collection_cursor; INSERT INTO {schema}.collection_cursor(id,owner_id,cursor,collected,version) VALUES(21,1,0,0,0),(22,2,0,0,0)"
        )).await.unwrap();
        let request = json!({"operation":"collectWindow","input":{"checkpoint":21,"version":0,"cursor":20,"collected":20},"key":format!("collect-{label}"),"delayMs":0});
        let queued = post(addr, "/jobs/enqueue", &fp, request.clone()).await;
        let collection_id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
        let status = settle(addr, &fp, &collection_id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        assert_eq!(status["run"]["attempt"], 2, "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &fp, json!({"id":collection_id})).await;
        assert_eq!(result["output"], json!({"changed":1,"cursor":20,"collected":20,"version":1}), "{lang:?}: {result}");
        let duplicate = post(addr, "/jobs/enqueue", &fp, request.clone()).await;
        assert_eq!(duplicate["run"]["id"], collection_id);
        let stale = post(addr, "/jobs/enqueue", &fp, json!({"operation":"collectWindow","input":{"checkpoint":21,"version":0,"cursor":5,"collected":5},"key":format!("collect-stale-{label}"),"delayMs":0})).await;
        let stale_id = stale["run"]["id"].as_str().unwrap();
        let status = settle(addr, &fp, stale_id).await;
        assert_eq!(status["run"]["state"], "FAILED", "{status}");
        // A caught capability error remains distinguishable (see settle and
        // modifyNote above); an uncaught error has the public job classification.
        assert_eq!(status["run"]["error"], "WIRE.EXTENSION_ERROR", "{status}");
        let stale_effects: i64 = db
            .query_one(&format!("SELECT count(*) FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&stale_id])
            .await
            .unwrap()
            .get(0);
        assert_eq!(stale_effects, 0, "rolled-back optimistic conflict has no committed effect");
        let backward = post(addr, "/jobs/enqueue", &fp, json!({"operation":"collectWindow","input":{"checkpoint":21,"version":1,"cursor":5,"collected":20},"key":format!("collect-backward-{label}"),"delayMs":0})).await;
        let backward_id = backward["run"]["id"].as_str().unwrap();
        let status = settle(addr, &fp, backward_id).await;
        assert_eq!(status["run"]["state"], "FAILED", "{status}");
        assert_eq!(status["run"]["error"], "WIRE.EXTENSION_REJECTED", "{status}");
        let backward_effects: i64 = db
            .query_one(&format!("SELECT count(*) FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&backward_id])
            .await
            .unwrap()
            .get(0);
        assert_eq!(backward_effects, 0, "intentional refusal precedes the effect");
        let foreign = post(addr, "/jobs/enqueue", &fp, json!({"operation":"collectWindow","input":{"checkpoint":22,"version":0,"cursor":20,"collected":20},"key":format!("collect-foreign-{label}"),"delayMs":0})).await;
        let foreign_id = foreign["run"]["id"].as_str().unwrap();
        let status = settle(addr, &fp, foreign_id).await;
        assert_eq!(status["run"]["state"], "FAILED", "{status}");
        assert_eq!(status["run"]["error"], "WIRE.EXTENSION_ERROR", "{status}");
        assert!(status["run"]["output"].is_null(), "{status}");
        let effects = db
            .query(&format!("SELECT state,result->>'code' FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&foreign_id])
            .await
            .unwrap();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].get::<_, String>(0), "FAILED");
        assert_eq!(effects[0].get::<_, String>(1), "WIRE.MISSING_TARGET");
        let rows: Vec<(i64, i64, i64, i64)> = db
            .query(&format!("SELECT id,cursor,collected,version FROM {schema}.collection_cursor ORDER BY id"), &[])
            .await
            .unwrap()
            .iter()
            .map(|r| (r.get(0), r.get(1), r.get(2), r.get(3)))
            .collect();
        assert_eq!(rows, vec![(21, 20, 20, 1), (22, 0, 0, 0)]);
        let receipt_count: i64 = db
            .query_one(&format!("SELECT count(*) FROM {schema}.aip_effects WHERE run_id=$1::text::uuid AND state='SUCCEEDED'"), &[&collection_id])
            .await
            .unwrap()
            .get(0);
        assert_eq!(receipt_count, 1, "checkpoint advancement must retain one successful effect receipt");
        // A later collection window must not change the earlier job receipt.
        let next = post(addr, "/jobs/enqueue", &fp, json!({"operation":"collectWindow","input":{"checkpoint":21,"version":1,"cursor":40,"collected":35},"key":format!("collect-next-{label}"),"delayMs":0})).await;
        let next_id = next["run"]["id"].as_str().unwrap_or_else(|| panic!("{next}"));
        let status = settle(addr, &fp, next_id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
        assert_eq!(status["run"]["attempt"], 2, "{status}");
        let result = post(addr, "/jobs/result", &fp, json!({"id":next_id})).await;
        assert_eq!(result["output"], json!({"changed":1,"cursor":40,"collected":35,"version":2}));
        let replay = post(addr, "/jobs/enqueue", &fp, request).await;
        assert_eq!(replay["run"]["id"], collection_id);
        let earlier = post(addr, "/jobs/result", &fp, json!({"id":collection_id})).await;
        assert_eq!(earlier["output"], json!({"changed":1,"cursor":20,"collected":20,"version":1}));
        let row = db.query_one(&format!("SELECT cursor,collected,version FROM {schema}.collection_cursor WHERE id=21"), &[]).await.unwrap();
        assert_eq!((row.get::<_, i64>(0), row.get::<_, i64>(1), row.get::<_, i64>(2)), (40, 35, 2));
        let count: i64 = db
            .query_one(&format!("SELECT count(*) FROM {schema}.aip_effects WHERE run_id=$1::text::uuid AND state='SUCCEEDED'"), &[&next_id])
            .await
            .unwrap()
            .get(0);
        assert_eq!(count, 1, "the later window commits exactly one effect");

        // SQL-free document conversion: file and ready event are individually
        // journaled, so a worker exit after both commits must not duplicate either.
        let before = post(addr, "/events/read", &fp, json!({"stream":"documentReady","after":"0","limit":100})).await;
        assert_eq!(before["ok"], true, "{before}");
        let after = before["cursor"].as_str().unwrap();
        let document_request =
            json!({"operation":"normalizeDocument","input":{"text":"one\r\ntwo\rthree"},"key":format!("document-{label}"),"delayMs":0});
        let queued = post(addr, "/jobs/enqueue", &fp, document_request.clone()).await;
        let document_id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
        let status = settle(addr, &fp, &document_id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        assert_eq!(status["run"]["attempt"], 2, "{status}");
        let result = post(addr, "/jobs/result", &fp, json!({"id":document_id})).await;
        let output = &result["output"];
        assert_eq!(output["bytes"], 13, "{result}");
        let file_id = output["fileId"].as_str().unwrap();
        let file = post(addr, "/files/get", &fp, json!({"id":file_id})).await;
        assert_eq!(file["ok"], true, "{file}");
        assert_eq!(file["file"]["size"], 13);
        assert_eq!(file["base64"], "b25lCnR3bwp0aHJlZQ==");
        let page = post(addr, "/events/read", &fp, json!({"stream":"documentReady","after":after,"limit":100})).await;
        assert_eq!(page["ok"], true, "{page}");
        assert_eq!(page["events"].as_array().unwrap().len(), 1);
        assert_eq!(page["events"][0]["payload"], json!({"fileId":file_id,"bytes":13}));
        assert_eq!(page["cursor"], output["cursor"]);
        let resumed = post(addr, "/events/read", &fp, json!({"stream":"documentReady","after":page["cursor"],"limit":100})).await;
        assert_eq!(resumed["ok"], true, "{resumed}");
        assert_eq!(resumed["events"], json!([]));
        assert_eq!(resumed["cursor"], page["cursor"]);
        let receipts: i64 = db
            .query_one(&format!("SELECT count(*) FROM {schema}.aip_effects WHERE run_id=$1::text::uuid AND state='SUCCEEDED'"), &[&document_id])
            .await
            .unwrap()
            .get(0);
        assert_eq!(receipts, 2, "one file and one completion event receipt");
        // Re-submission after the completion event was consumed must replay the
        // original file and cursor, not publish a second completion event.
        let replay = post(addr, "/jobs/enqueue", &fp, document_request).await;
        assert_eq!(replay["run"]["id"], document_id);
        let replay = post(addr, "/jobs/result", &fp, json!({"id":document_id})).await;
        assert_eq!(replay["output"], *output);
        let empty = post(addr, "/events/read", &fp, json!({"stream":"documentReady","after":page["cursor"],"limit":100})).await;
        assert_eq!(empty["ok"], true);
        assert_eq!(empty["events"], json!([]));
        assert_eq!(empty["cursor"], page["cursor"]);

        server.shutdown().await.unwrap();
    }
}

#[test]
fn actor_only_document_definition_has_no_business_resource_dependencies() {
    // This still needs a Member principal and durable infrastructure; it is
    // not a claim that the product runs without a database or actor resource.
    let source = r#"
resource Member { fields { id: Id } }
actor Member
operation job normalizeDocument {
  input { text: Text(1..4096) }
  output { fileId: Text; cursor: Text; bytes: Int }
  allow actor != null
  access files.documents, events.documentReady
  effect managed
  deadline 10s
  implementation "data.normalizeDocument"
}
"#;
    let facts = load_str(source, Form::A).unwrap().execution;
    let resources = facts["resources"].as_object().unwrap();
    assert_eq!(resources.len(), 1);
    assert!(resources.contains_key("Member"));
    let operation = &facts["operations"]["normalizeDocument"];
    assert_eq!(operation["access"], json!({"files.documents":true,"events.documentReady":true}));
    let descriptors = spike_v5_sdk::operation_descriptors(&facts);
    assert_eq!(descriptors["normalizeDocument"]["lifetime"], "durable");
}
