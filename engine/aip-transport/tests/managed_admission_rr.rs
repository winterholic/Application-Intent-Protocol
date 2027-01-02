//! Actual managed HTTP quotas under a non-default PostgreSQL session isolation.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions},
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
operation job queueWork {
 input { text: Text }
 output { done: Bool }
 allow true
 effect managed
 access files.binary, messages.ordinary
 deadline 2s
 implementation "quota.noop"
}
"#;
struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(&format!("SELECT actor_id,min_iat FROM {}.aip_principals WHERE issuer='test' AND subject=$1", self.schema), &[&token])
                .await
                .map_err(|_| AuthError::Unavailable)?
                .ok_or(AuthError::BadSignature)?;
            let grant =
                DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: row.get(0), issued_at: self.iat, min_iat: row.get(1) };
            self.verify_durable(&grant).await?;
            Session::new_durable(grant, self.iat + 600)
        })
    }
    fn verify_durable<'a>(
        &'a self,
        grant: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&grant.issuer, &grant.subject, &grant.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|row| row.get::<_, bool>(0) && row.get::<_, i64>(1) == grant.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

async fn request(addr: SocketAddr, path: &str, token: Option<&str>, fingerprint: Option<&str>, kind: &str, body: &[u8]) -> Value {
    let mut conn = TcpStream::connect(addr).await.unwrap();
    let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
    let contract = fingerprint.map(|f| format!("x-aip-contract: {f}\r\n")).unwrap_or_default();
    let header = format!(
        "POST {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n{auth}{contract}content-type: {kind}\r\ncontent-length: {}\r\n\r\n",
        body.len()
    );
    conn.write_all(header.as_bytes()).await.unwrap();
    conn.write_all(body).await.unwrap();
    let mut response = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), conn.read_to_end(&mut response)).await.unwrap().unwrap();
    let at = response.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
    serde_json::from_slice(&response[at..]).unwrap()
}

struct Owned {
    schemas: Vec<(String, u32)>,
    workers: std::path::PathBuf,
}
impl Owned {
    async fn claim(&mut self, db: &tokio_postgres::Client, name: &str) {
        let oid = db
            .query_one("SELECT oid FROM pg_namespace WHERE nspname=$1 AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)", &[&name])
            .await
            .unwrap()
            .get(0);
        self.schemas.push((name.into(), oid));
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        for (s, oid) in &self.schemas {
            let sql=format!("DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname='{s}' AND oid={oid}::oid AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)) THEN EXECUTE 'DROP SCHEMA {s} CASCADE'; END IF; END $$");
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", &sql]).output();
        }
        let _ = std::fs::remove_dir_all(&self.workers);
    }
}
async fn call(addr: SocketAddr, path: &str, token: &str, fp: &str, body: Value) -> Value {
    request(addr, path, Some(token), Some(fp), "application/json", body.to_string().as_bytes()).await
}
async fn count(db: &tokio_postgres::Client, sql: &str, owner: &str) -> i64 {
    db.query_one(sql, &[&owner]).await.unwrap().get(0)
}
async fn race(addr: SocketAddr, fp: &str, app: &str, path: &str, namespace: Option<i32>, key: &str, bodies: [Value; 2]) -> [Value; 2] {
    let mut holder = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    let watch = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    let pid: i32 = holder.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    let lock = holder.transaction().await.unwrap();
    if let Some(ns) = namespace {
        lock.query_one("SELECT pg_advisory_xact_lock($1,hashtext($2))", &[&ns, &key]).await.unwrap();
    } else {
        lock.query_one("SELECT pg_advisory_xact_lock(hashtext($1))", &[&key]).await.unwrap();
    }
    let start = |body: Value| {
        let fp = fp.to_owned();
        let path = path.to_owned();
        tokio::spawn(async move { call(addr, &path, "u1", &fp, body).await })
    };
    let a = start(bodies[0].clone());
    let b = start(bodies[1].clone());
    let observed=tokio::time::timeout(Duration::from_millis(1300),async {
   loop {
     let n:i64=watch.query_one("SELECT count(*) FROM pg_stat_activity WHERE application_name=$1 AND wait_event_type='Lock' AND wait_event='advisory' AND $2=ANY(pg_blocking_pids(pid))",&[&app,&pid]).await.unwrap().get(0);
     if n==2 {break}
     tokio::time::sleep(Duration::from_millis(5)).await;
   }
 }).await;
    lock.commit().await.unwrap();
    let result = [a.await.unwrap(), b.await.unwrap()];
    assert!(observed.is_ok(), "both real HTTP admissions must wait on the owner lock: {path}: {result:?}");
    result
}
fn file(name: &str) -> Value {
    json!({"bucket":"binary","name":name,"mediaType":"application/octet-stream","base64":"eA=="})
}
fn job(key: &str) -> Value {
    json!({"operation":"queueWork","input":{"text":"x"},"key":key,"delayMs":3600000})
}
fn msg(key: &str) -> Value {
    json!({"queue":"ordinary","key":key,"payload":{"value":1},"delayMs":3600000,"ttlMs":7200000})
}
fn ok(v: &Value) -> bool {
    v["ok"] == true
}
async fn replay(addr: SocketAddr, fp: &str, path: &str, field: &str, bodies: [Value; 2], results: &[Value; 2]) {
    let i = results.iter().position(ok).expect("at least one actual admission");
    let repeated = call(addr, path, "u1", fp, bodies[i].clone()).await;
    assert!(ok(&repeated), "{repeated}");
    assert_eq!(repeated[field]["id"], results[i][field]["id"]);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_remaining_managed_owner_slot_admits_exactly_once() {
    assert_eq!(aip_test_support::database_url(), DB, "one explicit test DSN");
    aip_test_support::validate_database_url(DB).unwrap();
    let schema = format!("aip_admission_{}", uuid::Uuid::new_v4().simple());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra_schema = aip_execution::infrastructure_schema(&schema).unwrap();
    let workers = std::env::temp_dir().join(format!("aip-quota-worker-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir(&workers).unwrap();
    let mut owned = Owned { schemas: Vec::new(), workers };
    std::fs::write(
        owned.workers.join("quota.mjs"),
        "export async function noop(input,ctx) { throw new Error('delayed fixture must never execute'); }\n",
    )
    .unwrap();
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    for name in [&schema, &infra_schema] {
        assert!(db.query_one("SELECT to_regnamespace($1) IS NULL", &[&name]).await.unwrap().get::<_, bool>(0));
    }
    aip_migrate::init_with_wire(DB, &schema, &facts, "decimal").await.unwrap();
    owned.claim(&db, &schema).await;
    db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES(1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','u1',1),('test','u2',2)")).await.unwrap();
    let app = format!("quota_{}", uuid::Uuid::new_v4().simple());
    let url = aip_test_support::database_url_with_option(DB, "options", r"-c default_transaction_isolation=repeatable\ read");
    let url = aip_test_support::database_url_with_option(&url, "application_name", &app);
    aip_test_support::validate_database_url(&url).unwrap();
    let probe = spike_v2_read::connect_owned_with_url(&url).await.unwrap();
    assert_eq!(probe.query_one("SHOW application_name", &[]).await.unwrap().get::<_, String>(0), app);
    assert_eq!(probe.query_one("SHOW default_transaction_isolation", &[]).await.unwrap().get::<_, String>(0), "repeatable read");
    drop(probe);
    let mut infra = Infrastructure { messaging: true, client_publish: true, ..Default::default() };
    // Existing trusted synthetic test profile. Every job is delayed an hour;
    // no Worker effect is requested. The real product Auto gate is unchanged.
    infra.worker_launch.isolation = spike_v4_worker::Isolation::None;
    let wire = IdWire::DecimalString;
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire);
    let iat = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let server = listen_with_infrastructure(
        facts.clone(),
        wire,
        "127.0.0.1:0".parse().unwrap(),
        url,
        Some(ReadExtensions { lang: spike_v4_worker::Lang::Node, dir: owned.workers.clone() }),
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema.clone(), spike_v1_fixture::digest(&facts)).unwrap()),
        None,
        true,
        infra,
    )
    .await
    .unwrap();
    owned.claim(&db, &infra_schema).await;
    let addr = server.address;
    let owner = spike_v1_fixture::digest(&json!(["test", "u1", 1, 0]));
    let fs = call(addr, "/files/put", "u1", &fp, file("seed")).await;
    assert!(ok(&fs), "{fs}");
    let js = call(addr, "/jobs/enqueue", "u1", &fp, job("seed")).await;
    assert!(ok(&js), "{js}");
    let ms = call(addr, "/messages/enqueue", "u1", &fp, msg("seed")).await;
    assert!(ok(&ms), "{ms}");
    // Clone real admitted canonical rows into the same disposable deployment;
    // only unique identities/keys change. No provider or worker calls.
    db.execute(&format!("INSERT INTO {schema}.aip_files(handle,owner,bucket,name,media_type,content,expires_at,object_key) SELECT gen_random_uuid(),owner,bucket,'seed-'||g,media_type,content,expires_at,object_key FROM {schema}.aip_files CROSS JOIN generate_series(1,98) g WHERE handle=$1::text::uuid"),&[&fs["file"]["id"].as_str().unwrap()]).await.unwrap();
    db.execute(&format!("INSERT INTO {schema}.aip_jobs(id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,idempotency_key,state,max_attempts,timeout_ms,run_deadline,next_run_at,result_ttl_ms,initial_delay_ms,trace_id) SELECT gen_random_uuid(),owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,'seed-'||g,state,max_attempts,timeout_ms,run_deadline,next_run_at,result_ttl_ms,initial_delay_ms,trace_id FROM {schema}.aip_jobs CROSS JOIN generate_series(1,98) g WHERE id=$1::text::uuid"),&[&js["run"]["id"].as_str().unwrap()]).await.unwrap();
    db.execute(&format!("INSERT INTO {schema}.aip_messages(id,owner,queue,idempotency_key,payload,payload_digest,state,max_deliveries,available_at,expires_at) SELECT gen_random_uuid(),owner,queue,'seed-'||g,payload,payload_digest,state,max_deliveries,available_at,expires_at FROM {schema}.aip_messages CROSS JOIN generate_series(1,998) g WHERE id=$1::text::uuid"),&[&ms["message"]["id"].as_str().unwrap()]).await.unwrap();
    let fc = format!("SELECT count(*) FROM {schema}.aip_files WHERE owner=$1");
    let jc = format!("SELECT count(*) FROM {schema}.aip_jobs WHERE owner=$1");
    let mc = format!("SELECT count(*) FROM {schema}.aip_messages WHERE owner=$1");
    assert_eq!([count(&db, &fc, &owner).await, count(&db, &jc, &owner).await, count(&db, &mc, &owner).await], [99, 99, 999]);
    let fr = race(addr, &fp, &app, "/files/put", None, &format!("aip-files:{schema}:{owner}"), [file("a"), file("b")]).await;
    let jr = race(addr, &fp, &app, "/jobs/enqueue", None, &format!("aip-jobs:{schema}:{owner}"), [job("a"), job("b")]).await;
    let mr = race(addr, &fp, &app, "/messages/enqueue", Some(1095323727), &format!("{schema}:{owner}"), [msg("a"), msg("b")]).await;
    replay(addr, &fp, "/files/put", "file", [file("a"), file("b")], &fr).await;
    replay(addr, &fp, "/jobs/enqueue", "run", [job("a"), job("b")], &jr).await;
    replay(addr, &fp, "/messages/enqueue", "message", [msg("a"), msg("b")], &mr).await;
    let totals = [count(&db, &fc, &owner).await, count(&db, &jc, &owner).await, count(&db, &mc, &owner).await];
    let worker_attempts =
        count(&db, &format!("SELECT count(*) FROM {schema}.aip_jobs WHERE owner=$1 AND (attempt<>0 OR state<>'QUEUED')"), &owner).await;
    eprintln!("actual file={fr:?}, job={jr:?}, message={mr:?}, totals={totals:?}, worker_attempts={worker_attempts}");
    for result in [&fr, &jr, &mr] {
        assert_eq!(result.iter().filter(|v| ok(v)).count(), 1);
        assert_eq!(result.iter().filter(|v| v["code"] == "WIRE.QUOTA_EXCEEDED").count(), 1);
    }
    assert_eq!(totals, [100, 100, 1000]);
    assert_eq!(worker_attempts, 0);
    assert!(ok(&call(addr, "/files/put", "u2", &fp, file("independent")).await));
    assert!(ok(&call(addr, "/jobs/enqueue", "u2", &fp, job("independent")).await));
    assert!(ok(&call(addr, "/messages/enqueue", "u2", &fp, msg("independent")).await));
    server.shutdown().await.unwrap();
}
