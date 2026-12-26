//! EXEC-03 / EXEC-06: a durable job reaches data only through its declared grants and the caller's policies, and the one named
//! rule `working` decides read rows, the public transition, the standalone aggregate, a synchronous operation and the job alike.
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

/// Tokens `a1`, `a2`, `a3` authenticate actors 1, 2 and 3; a durable grant is valid only while its principal row is.
struct Auth {
    schema: String,
    iat: i64,
}
impl Auth {
    fn actor(token: &str) -> Result<i64, AuthError> {
        token.strip_prefix('a').and_then(|id| id.parse().ok()).ok_or(AuthError::BadSignature)
    }
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let grant =
                DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: Self::actor(token)?, issued_at: self.iat, min_iat: 0 };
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

async fn post(addr: std::net::SocketAddr, token: &str, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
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

async fn settle(addr: std::net::SocketAddr, token: &str, fp: &str, id: &str) -> Value {
    for _ in 0..200 {
        let status = post(addr, token, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

fn codes(response: &Value) -> String {
    response["code"].as_str().unwrap_or("ok").to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn job_ctx_data_obeys_grants_budgets_and_the_shared_named_rule() {
    let schema = format!("aip_job_ctx_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/job-ctx.aip"), Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    assert_eq!(facts["operations"]["sweep"]["access"], json!({"read.Ticket":true,"apply.Ticket.close":true}));
    // The rule body exists once; every guarded path refers to it by name.
    let source = include_str!("fixtures/job-ctx.aip");
    assert_eq!(source.matches("not m.suspended").count(), 1);
    assert!(!source.contains("actor.suspended"));
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id,suspended) VALUES(1,false),(2,true),(3,false);
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','a1',1),('test','a2',2),('test','a3',3)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        db.batch_execute(&format!(
            "DELETE FROM {schema}.ticket; DELETE FROM {schema}.secret; UPDATE {schema}.member SET suspended=(id=2);
             INSERT INTO {schema}.ticket(id,owner_id,seq,title,note,closed) VALUES
               (101,1,5,'t101','n',false),(102,1,1,'t102','n',false),(103,1,3,'t103','n',false),(104,1,4,'t104','n',false),
               (105,1,2,'t105','n',false),(106,1,900,'t106','n',false),(201,3,0,'t201','n',false),(301,2,1,'t301','n',false),(302,2,7,'t302','n',false);
             INSERT INTO {schema}.secret(id,owner_id,body) VALUES(1,1,'mine'),(2,3,'theirs')"
        ))
        .await
        .unwrap();
        let server = listen_with_managed(
            facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-ctx").into() }),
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

        // The working actor's job: pages by offset and by keyset see only the actor's own rows in the declared order, the aggregate
        // applies the same rule, one transition commits, and every refusal below carries a stable code.
        let queued =
            post(addr, "a1", "/jobs/enqueue", &fp, json!({"operation":"sweep","input":{"upTo":5},"key":format!("sweep-{label}"),"delayMs":0})).await;
        let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{lang:?} enqueue: {queued}")).to_string();
        let status = settle(addr, "a1", &fp, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let result = post(addr, "a1", "/jobs/result", &fp, json!({"id":id})).await;
        let output = &result["output"];
        assert_eq!(output["offsetIds"], "102,105,103,104,101", "{lang:?}: {result}");
        assert_eq!(output["cursorIds"], "102,105,103,104,101", "{lang:?}: {result}");
        assert_eq!(output["total"], 915, "{lang:?}: {result}");
        assert_eq!(output["closed"], 1, "{lang:?}: {result}");
        // Business refusals inside the run are catchable and carry stable codes; the field policy and the declared budget bind jobs too.
        assert_eq!(output["hidden"], "WIRE.FIELD_NOT_EXPOSED", "{lang:?}: {result}");
        assert_eq!(output["overBudget"], "WIRE.ROWS_EXCEEDED", "{lang:?}: {result}");
        let closed: Vec<i64> =
            db.query(&format!("SELECT id FROM {schema}.ticket WHERE closed ORDER BY id"), &[]).await.unwrap().iter().map(|r| r.get(0)).collect();
        assert_eq!(closed, vec![102], "{lang:?}: only the granted transition on the caller's own visible row committed");
        let receipts: i64 = db
            .query_one(&format!("SELECT count(*) FROM {schema}.aip_effects WHERE run_id=$1::text::uuid AND state='SUCCEEDED'"), &[&id])
            .await
            .unwrap()
            .get(0);
        assert_eq!(receipts, 1, "{lang:?}: reads leave no journal entry; the one transition leaves one");

        // Host-owned capability failures end the whole run before any SQL, whatever the extension catches, and leave no effect.
        for (operation, input, code) in [
            ("peek", json!({"which":"secret"}), "WIRE.ACCESS_NOT_DECLARED"),
            ("peek", json!({"which":"aggregate"}), "WIRE.BAD_VALUE"),
            ("unkeyed", json!({"id":103}), "WIRE.BAD_VALUE"),
        ] {
            let key = format!("{operation}-{}-{label}", input.to_string().len());
            let queued = post(addr, "a1", "/jobs/enqueue", &fp, json!({"operation":operation,"input":input,"key":key,"delayMs":0})).await;
            let run = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{lang:?} {operation}: {queued}")).to_string();
            let status = settle(addr, "a1", &fp, &run).await;
            assert_eq!(status["run"]["state"], "FAILED", "{lang:?} {operation}: {status}");
            assert_eq!(status["run"]["error"], code, "{lang:?} {operation}: {status}");
            assert!(status["run"]["output"].is_null(), "{lang:?} {operation}: {status}");
            let effects: i64 =
                db.query_one(&format!("SELECT count(*) FROM {schema}.aip_effects WHERE run_id=$1::text::uuid"), &[&run]).await.unwrap().get(0);
            assert_eq!(effects, 0, "{lang:?} {operation}: no effect before the refusal");
        }
        let still_open: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.ticket WHERE closed"), &[]).await.unwrap().get(0);
        assert_eq!(still_open, 1, "{lang:?}: a refused run closed nothing");

        // A declared `check` guards the transition identically for a direct /apply and for the job's ctx.data.apply: the same refusal
        // code, nothing written, and the job (which may catch it) still succeeds. A legal value goes through both paths.
        let direct = post(
            addr,
            "a1",
            "/apply",
            &fp,
            json!({"key":format!("rename-direct-{label}"),"request":{"apply":"Ticket.rename","target":{"ids":[103]},"values":{"title":"blocked"}}}),
        )
        .await;
        let refusal = direct["code"].as_str().unwrap_or_else(|| panic!("{lang:?}: the check did not refuse a direct apply: {direct}")).to_string();
        let title = |id: i64| {
            let db = &db;
            let schema = &schema;
            async move { db.query_one(&format!("SELECT title FROM {schema}.ticket WHERE id=$1"), &[&id]).await.unwrap().get::<_, String>(0) }
        };
        assert_eq!(title(103).await, "t103", "{lang:?}: the refused direct apply wrote nothing");
        for (suffix, new_title, expected) in [("blocked", "blocked", refusal.as_str()), ("legal", "renamed", "none")] {
            let queued = post(
                addr,
                "a1",
                "/jobs/enqueue",
                &fp,
                json!({"operation":"renameTicket","input":{"id":103,"title":new_title,"key":format!("rename-{suffix}")},"key":format!("rename-job-{suffix}-{label}"),"delayMs":0}),
            )
            .await;
            let run = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{lang:?}: {queued}")).to_string();
            let status = settle(addr, "a1", &fp, &run).await;
            assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?} {suffix}: {status}");
            let result = post(addr, "a1", "/jobs/result", &fp, json!({"id":run})).await;
            assert_eq!(result["output"]["outcome"], expected, "{lang:?} {suffix}: {result}");
            assert_eq!(title(103).await, if suffix == "legal" { "renamed" } else { "t103" }, "{lang:?} {suffix}");
        }
        let direct_legal = post(
            addr,
            "a1",
            "/apply",
            &fp,
            json!({"key":format!("rename-direct-legal-{label}"),"request":{"apply":"Ticket.rename","target":{"ids":[104]},"values":{"title":"renamed"}}}),
        )
        .await;
        assert_eq!(direct_legal["changed"], json!([104]), "{lang:?}: {direct_legal}");

        // One named rule, five paths. A suspended actor is refused everywhere (the row policy hides the data, the allow-based paths
        // deny) and the same database flip admits it on every path at once. The Python worker's `measure` runs the real operation.
        for (round, suspended) in [true, false, true].into_iter().enumerate() {
            db.batch_execute(&format!(
                "UPDATE {schema}.member SET suspended={suspended} WHERE id=2; UPDATE {schema}.ticket SET closed=false WHERE owner_id=2"
            ))
            .await
            .unwrap();
            let state = format!("{lang:?} suspended={suspended}");
            let read = post(addr, "a2", "/read", &fp, json!({"query":{"read":"Ticket","select":["id","seq"]}})).await;
            let aggregate = post(addr, "a2", "/read", &fp, json!({"query":{"aggregate":"Ticket.openSeq","input":{}}})).await;
            let measure = post(addr, "a2", "/operation", &fp, json!({"operation":"measure","input":{"text":"가😀A"}})).await;
            let queued = post(
                addr,
                "a2",
                "/jobs/enqueue",
                &fp,
                json!({"operation":"sweep","input":{"upTo":5},"key":format!("sweep2-{label}-{round}"),"delayMs":0}),
            )
            .await;
            let mut job_output = Value::Null;
            if queued["ok"] == true {
                let run = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{state}: {queued}")).to_string();
                let status = settle(addr, "a2", &fp, &run).await;
                assert_eq!(status["run"]["state"], "SUCCEEDED", "{state}: {status}");
                job_output = post(addr, "a2", "/jobs/result", &fp, json!({"id":run})).await["output"].clone();
            }
            let apply = post(
                addr,
                "a2",
                "/apply",
                &fp,
                json!({"key":format!("close-{label}-{round}"),"request":{"apply":"Ticket.close","target":{"ids":[302]}}}),
            )
            .await;
            if suspended {
                assert_eq!(read["rows"], json!([]), "{state}: {read}");
                assert_eq!(codes(&aggregate), "WIRE.ACCESS_DENIED", "{state}: {aggregate}");
                assert_eq!(codes(&apply), "WIRE.MISSING_TARGET", "{state}: {apply}");
                assert_eq!(codes(&measure), "WIRE.ACCESS_DENIED", "{state}: {measure}");
                assert_eq!(codes(&queued), "WIRE.ACCESS_DENIED", "{state}: {queued}");
                let touched: i64 =
                    db.query_one(&format!("SELECT count(*) FROM {schema}.ticket WHERE closed AND owner_id=2"), &[]).await.unwrap().get(0);
                assert_eq!(touched, 0, "{state}: a refused path changed data");
            } else {
                assert_eq!(read["rows"], json!([{"id":301,"seq":1},{"id":302,"seq":7}]), "{state}: {read}");
                assert_eq!(aggregate["rows"], json!([8]), "{state}: {aggregate}");
                assert_eq!(measure["output"], json!({"length":3}), "{state}: {measure}");
                assert_eq!(job_output["offsetIds"], "301", "{state}: {job_output}");
                assert_eq!(job_output["total"], 8, "{state}: {job_output}");
                assert_eq!(job_output["closed"], 1, "{state}: {job_output}");
                assert_eq!(apply["changed"], json!([302]), "{state}: {apply}");
            }
        }

        server.shutdown().await.unwrap();
    }
}
