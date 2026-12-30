//! RT-05 quarantine and asynchronous scanning on PostgreSQL, through the product server, with a real ClamAV `clamd`.
//!
//! A file stored in a quarantined bucket is unreadable (client read, file mount and job `ctx.files.get`) until the scanner
//! accepts it; the EICAR test file is rejected and its bytes are gone; a scanner that is down never lets anything through; a
//! bucket that is not quarantined, and a file that existed before, behave as before.
//!
//! Needs a clamd (`AIP_TEST_CLAMD=host:port`, the `clamav/clamav` container) and the test PostgreSQL. Ignored otherwise.
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    hosting::ManagedFileMount,
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

/// The standard anti-virus test string: harmless, and every scanner reports it. Assembled at run time so this source file is not
/// itself flagged by a scanner on a developer machine.
fn eicar() -> String {
    ["X5O!P%@AP[4\\PZX54(P^)7CC)7}$", "EICAR-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*"].concat()
}

struct SchemaCleanup(String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let _ =
                        db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE; DROP SCHEMA IF EXISTS aip_infra_{schema} CASCADE")).await;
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

async fn request(addr: SocketAddr, method: &str, token: &str, path: &str, fp: &str, body: &str, extra_headers: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(
            format!(
                "{method} {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\n{extra_headers}content-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    let text = String::from_utf8_lossy(&out).to_string();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, text.split_once("\r\n\r\n").map(|(_, body)| body.to_owned()).unwrap_or_default())
}

async fn post(addr: SocketAddr, token: &str, path: &str, fp: &str, body: Value) -> Value {
    let (_, text) = request(addr, "POST", token, path, fp, &body.to_string(), "").await;
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

async fn settle(addr: SocketAddr, token: &str, fp: &str, id: &str) -> Value {
    for _ in 0..400 {
        let status = post(addr, token, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

fn quarantine(address: &str) -> aip_execution::file_scan::Quarantine {
    let (host, port) = address.rsplit_once(':').unwrap();
    aip_execution::file_scan::Quarantine {
        buckets: ["uploads".to_owned()].into(),
        scanner: Arc::new(aip_execution::file_scan::ClamdScanner::new(host, port.parse().unwrap(), Duration::from_secs(20), true, true).unwrap()),
        settings: aip_execution::file_scan::ScanSettings { poll: Duration::from_millis(100), ..Default::default() },
        store: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a ClamAV clamd (AIP_TEST_CLAMD=host:port, the clamav/clamav container) and the test PostgreSQL"]
async fn quarantined_files_are_unreadable_until_clamav_accepts_them_and_eicar_is_rejected() {
    let clamd = std::env::var("AIP_TEST_CLAMD").expect("AIP_TEST_CLAMD names the clamd address, e.g. 127.0.0.1:3310");
    let schema = format!("aip_file_scan_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/file-scan.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!("INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',1)")).await.unwrap();
    let iat: i64 = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let start = |scan: Option<aip_execution::file_scan::Quarantine>| {
        let (facts, auth, schema, digest) = (facts.clone(), auth.clone(), schema.clone(), digest.clone());
        async move {
            listen_with_infrastructure(
                facts,
                IdWire::SafeNumber,
                "127.0.0.1:0".parse().unwrap(),
                aip_test_support::test_database_url!().into(),
                Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/file-scan").into() }),
                ServerOptions::default(),
                false,
                auth,
                Some(DeploymentFence::new(schema, digest).unwrap()),
                None,
                true,
                Infrastructure {
                    file_mounts: vec![ManagedFileMount::new("/uploads".into(), "uploads".into()).unwrap()],
                    file_scan: scan,
                    ..Infrastructure::default()
                },
            )
            .await
        }
    };

    // A quarantined bucket that no job declares is a typo that would quarantine nothing: startup refuses it.
    let mut typo = quarantine(&clamd);
    typo.buckets = ["uplods".to_owned()].into();
    assert!(start(Some(typo)).await.is_err());

    // A file stored before quarantine was configured stays readable (no scan row means accepted).
    let legacy_server = start(None).await.unwrap();
    let legacy = post(
        legacy_server.address,
        "owner",
        "/files/put",
        &fp,
        json!({"bucket":"uploads","name":"old.txt","mediaType":"text/plain","base64":B64.encode(b"from before")}),
    )
    .await;
    assert_eq!(legacy["ok"], true, "{legacy}");
    assert!(legacy["file"].get("scan").is_none(), "no quarantine, no scan field: {legacy}");
    legacy_server.shutdown().await.unwrap();

    // 1. The scanner is unreachable: files are stored but nothing becomes readable (fail closed).
    let down = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().to_string()
    };
    let server = start(Some(quarantine(&down))).await.unwrap();
    // The helpers below always talk to the server of the current stage.
    let current = std::cell::Cell::new(server.address);
    let put = |token: &'static str, name: &str, bytes: &[u8]| {
        let addr = current.get();
        let body = json!({"bucket":"uploads","name":name,"mediaType":"text/plain","base64":B64.encode(bytes)});
        let fp = fp.clone();
        async move { post(addr, token, "/files/put", &fp, body).await }
    };
    let stuck = put("owner", "stuck.txt", b"clean text").await;
    assert_eq!((stuck["ok"].as_bool(), stuck["file"]["scan"].as_str()), (Some(true), Some("PENDING")), "{stuck}");
    let stuck_id = stuck["file"]["id"].as_str().unwrap().to_owned();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let get = |token: &'static str, id: String| {
        let (fp, addr) = (fp.clone(), current.get());
        async move { post(addr, token, "/files/get", &fp, json!({"id":id})).await }
    };
    assert_eq!(get("owner", stuck_id.clone()).await["code"], "WIRE.FILE_SCAN_PENDING", "a dead scanner never accepts");
    let state = |id: String| {
        let (db, schema) = (&db, &schema);
        async move {
            db.query_one(&format!("SELECT state FROM {schema}.aip_file_scans WHERE handle=$1::text::uuid"), &[&id]).await.unwrap().get::<_, String>(0)
        }
    };
    assert_eq!(state(stuck_id.clone()).await, "PENDING");
    // The legacy file (no scan row) is still readable on the quarantining server.
    let old_id = legacy["file"]["id"].as_str().unwrap();
    assert_eq!(get("owner", old_id.to_owned()).await["ok"], true);
    server.shutdown().await.unwrap();

    // 2. The scanner is back: the pending file is accepted, EICAR is rejected, concurrent uploads converge.
    let server = start(Some(quarantine(&clamd))).await.unwrap();
    current.set(server.address);
    let addr = server.address;
    let wait_state = |id: String, wanted: &'static str| {
        let state = &state;
        async move {
            for _ in 0..300 {
                if state(id.clone()).await == wanted {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!("{id} never became {wanted}");
        }
    };
    wait_state(stuck_id.clone(), "ACCEPTED").await;
    let read = get("owner", stuck_id.clone()).await;
    assert_eq!((read["ok"].as_bool(), read["base64"].as_str()), (Some(true), Some(B64.encode(b"clean text").as_str())), "{read}");

    let put_after = |token: &'static str, name: &str, bytes: Vec<u8>| {
        let body = json!({"bucket":"uploads","name":name,"mediaType":"text/plain","base64":B64.encode(bytes)});
        let fp = fp.clone();
        async move { post(addr, token, "/files/put", &fp, body).await }
    };
    let bad = put_after("owner", "eicar.txt", eicar().into_bytes()).await;
    assert_eq!(bad["file"]["scan"], "PENDING", "{bad}");
    let bad_id = bad["file"]["id"].as_str().unwrap().to_owned();
    // Unreadable right after the upload, whatever the scan is doing: pending or already rejected, never bytes.
    let early = get("owner", bad_id.clone()).await;
    assert!(["WIRE.FILE_SCAN_PENDING", "WIRE.FILE_REJECTED"].contains(&early["code"].as_str().unwrap_or("")), "{early}");
    wait_state(bad_id.clone(), "REJECTED").await;
    assert_eq!(get("owner", bad_id.clone()).await["code"], "WIRE.FILE_REJECTED");
    let (size, reason): (i32, String) = {
        let row = db
            .query_one(
                &format!("SELECT octet_length(f.content), q.reason FROM {schema}.aip_files f JOIN {schema}.aip_file_scans q USING (handle) WHERE f.handle=$1::text::uuid"),
                &[&bad_id],
            )
            .await
            .unwrap();
        (row.get(0), row.get(1))
    };
    assert_eq!((size, reason.as_str()), (0, "infected"), "the rejected bytes are gone");

    // 3. The mount and the job path obey the same rule. A clean upload through a job is pending, then readable.
    let (_, refused) = request(addr, "GET", "owner", &format!("/uploads/{bad_id}"), &fp, "", "").await;
    assert!(refused.contains("WIRE.FILE_REJECTED") && !refused.contains("EICAR"), "the mount never serves a rejected file: {refused}");
    let clean = put_after("owner", "clean2.txt", b"second clean file".to_vec()).await;
    let clean_id = clean["file"]["id"].as_str().unwrap().to_owned();
    wait_state(clean_id.clone(), "ACCEPTED").await;
    let (mount_status, mount_body) = request(addr, "GET", "owner", &format!("/uploads/{clean_id}"), &fp, "", "").await;
    assert_eq!((mount_status, mount_body.as_str()), (200, "second clean file"));
    let run = |token: &'static str, operation: &str, input: Value, key: &str| {
        let (fp, body) = (fp.clone(), json!({"operation":operation,"input":input,"key":key,"delayMs":0}));
        async move {
            let queued = post(addr, token, "/jobs/enqueue", &fp, body).await;
            let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
            let done = settle(addr, token, &fp, &id).await;
            assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");
            post(addr, token, "/jobs/result", &fp, json!({"id":id})).await["output"].clone()
        }
    };
    let by_job = run("owner", "ingest", json!({"text":"written by a job"}), "ingest-1").await;
    assert_eq!(by_job["scan"], "PENDING", "{by_job}");
    let job_file = by_job["file"].as_str().unwrap().to_owned();
    wait_state(job_file.clone(), "ACCEPTED").await;
    assert_eq!(run("owner", "fetch", json!({"file":job_file}), "fetch-1").await["text"], "written by a job");
    assert_eq!(run("owner", "fetch", json!({"file":bad_id}), "fetch-2").await["code"], "WIRE.FILE_REJECTED");
    let by_job_bad = run("owner", "ingest", json!({"text":eicar()}), "ingest-2").await;
    wait_state(by_job_bad["file"].as_str().unwrap().to_owned(), "REJECTED").await;
    assert_eq!(run("owner", "fetch", json!({"file":by_job_bad["file"]}), "fetch-3").await["code"], "WIRE.FILE_REJECTED");

    // 4. Quarantine does not weaken ownership, and an owner can delete a pending or rejected file.
    assert_eq!(get("other", clean_id.clone()).await["code"], "WIRE.NOT_FOUND");
    assert_eq!(post(addr, "other", "/files/delete", &fp, json!({"id":bad_id})).await["code"], "WIRE.NOT_FOUND");
    assert_eq!(post(addr, "owner", "/files/delete", &fp, json!({"id":bad_id})).await["deleted"], true);
    assert_eq!(get("owner", bad_id.clone()).await["code"], "WIRE.NOT_FOUND");
    // The scan row of a deleted file does not outlive it: the worker removes it on its next pass.
    for _ in 0..100 {
        let rows: i64 =
            db.query_one(&format!("SELECT count(*) FROM {schema}.aip_file_scans WHERE handle=$1::text::uuid"), &[&bad_id]).await.unwrap().get(0);
        if rows == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let leftover: i64 =
        db.query_one(&format!("SELECT count(*) FROM {schema}.aip_file_scans WHERE handle=$1::text::uuid"), &[&bad_id]).await.unwrap().get(0);
    assert_eq!(leftover, 0, "no orphaned scan row");

    server.shutdown().await.unwrap();
}
