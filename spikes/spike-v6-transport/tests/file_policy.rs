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

static SCHEMA_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct SchemaCleanup(String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::Builder::new().name("aip-file-policy-cleanup".into()).spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        });
        if let Ok(cleanup) = cleanup {
            let _ = cleanup.join();
        }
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

async fn post(addr: SocketAddr, token: &str, path: &str, fp: &str, body: Value) -> Value {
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

async fn settle(addr: SocketAddr, token: &str, fp: &str, id: &str) -> Value {
    for _ in 0..300 {
        let status = post(addr, token, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

/// Archives are built by an independent writer (Python `zipfile` plus raw header edits), not by this crate's own parser's inverse.
const ZIP_MAKER: &str = r#"
import io, json, struct, sys, zipfile
kind = sys.argv[1]
buf = io.BytesIO()
def add(z, name, data, mode=zipfile.ZIP_DEFLATED, external=None, flag=None):
    info = zipfile.ZipInfo(name)
    info.compress_type = mode
    if external is not None: info.external_attr = external; info.create_system = 3
    if flag is not None: info.flag_bits |= flag
    z.writestr(info, data)
with zipfile.ZipFile(buf, "w") as z:
    if kind == "ok": add(z, "docs/a.txt", b"hello hello hello"); add(z, "b.csv", b"1,2\n")
    elif kind == "traversal": add(z, "../../etc/cron.d/x", b"* * * * * root id")
    elif kind == "absolute": add(z, "/etc/passwd", b"x")
    elif kind == "symlink": add(z, "link", b"/etc/passwd", external=0o120777 << 16)
    elif kind == "nested": add(z, "inner.zip", b"PK\x03\x04")
    elif kind == "bomb": add(z, "zeros.bin", bytes(900 * 1024))
    elif kind == "many": [add(z, "f%d" % i, b"x", mode=zipfile.ZIP_STORED) for i in range(300)]
    elif kind == "encrypted": add(z, "s.txt", b"secret", mode=zipfile.ZIP_STORED, flag=1)
data = bytearray(buf.getvalue())
if kind == "encrypted":
    # zipfile clears the flag; set the "encrypted" bit in the local and the central header as an encrypting writer would.
    data[6] |= 1
    data[data.index(b"PK\x01\x02") + 8] |= 1
sys.stdout.write(json.dumps(list(data)))
"#;

fn zip_of(kind: &str) -> Vec<u8> {
    let out = std::process::Command::new("python3").args(["-I", "-c", ZIP_MAKER, kind]).output().expect("python3");
    assert!(out.status.success(), "{kind}: {}", String::from_utf8_lossy(&out.stderr));
    serde_json::from_slice::<Vec<u8>>(&out.stdout).unwrap()
}

fn png() -> Vec<u8> {
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    png.extend_from_slice(b"\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89");
    png.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82]);
    png
}

fn policy() -> aip_execution::file_policy::FilePolicy {
    serde_json::from_value(json!({
        "bucket": "reports",
        "types": [
            {"media_type": "text/plain", "extensions": ["txt"]},
            {"media_type": "image/png", "extensions": ["png"]},
            {"media_type": "application/zip", "extensions": ["zip"]},
        ],
        "max_bytes": 262144,
    }))
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bucket_policy_refuses_forged_unsafe_and_bomb_uploads_for_clients_and_jobs_and_keeps_download_owner_scoped() {
    let _schema_lock = SCHEMA_LOCK.lock().await;
    let schema = format!("aip_file_policy_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/jobs.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!("INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',1)")).await.unwrap();
    let iat: i64 = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let start = |file_policies: std::collections::HashMap<String, aip_execution::file_policy::FilePolicy>| {
        let (facts, auth, schema, digest) = (facts.clone(), auth.clone(), schema.clone(), digest.clone());
        async move {
            listen_with_infrastructure(
                facts,
                IdWire::SafeNumber,
                "127.0.0.1:0".parse().unwrap(),
                aip_test_support::test_database_url!().into(),
                Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/jobs").into() }),
                ServerOptions::default(),
                false,
                auth,
                Some(DeploymentFence::new(schema, digest).unwrap()),
                None,
                true,
                Infrastructure {
                    file_mounts: vec![ManagedFileMount::new("/reports".into(), "reports".into()).unwrap()],
                    file_policies,
                    ..Infrastructure::default()
                },
            )
            .await
        }
    };
    // A policy for a bucket no job declares is a typo that would protect nothing: startup refuses it.
    let mut typo = policy();
    typo.bucket = "reportz".into();
    assert!(start([("reportz".to_owned(), typo)].into()).await.is_err());
    let mut mismatched = policy();
    mismatched.bucket = "other".into();
    assert!(start([("reports".to_owned(), mismatched)].into()).await.is_err(), "map key and policy bucket must agree");
    let mut invalid = policy();
    invalid.types[0].extensions = vec!["php".into()];
    assert!(start([("reports".to_owned(), invalid)].into()).await.is_err(), "executable extension in the allow list");

    let server = start([("reports".to_owned(), policy())].into()).await.unwrap();
    let addr = server.address;
    let count = || async { db.query_one(&format!("SELECT count(*) FROM {schema}.aip_files"), &[]).await.unwrap().get::<_, i64>(0) };
    let put = |token: &'static str, name: &str, media: &str, bytes: &[u8]| {
        let (fp, body) = (fp.clone(), json!({"bucket":"reports","name":name,"mediaType":media,"base64":B64.encode(bytes)}));
        async move { post(addr, token, "/files/put", &fp, body).await }
    };

    // Accepted: every type the policy allows, with a matching name.
    let text = put("owner", "notes.txt", "text/plain", "안녕 hello".as_bytes()).await;
    assert_eq!(text["ok"], true, "{text}");
    let image = put("owner", "dot.png", "image/png", &png()).await;
    assert_eq!(image["ok"], true, "{image}");
    let archive = put("owner", "bundle.zip", "application/zip", &zip_of("ok")).await;
    assert_eq!(archive["ok"], true, "{archive}");
    let accepted = count().await;
    assert_eq!(accepted, 3);

    // Refused: each attack leaves no row behind and says WIRE.FILE_REJECTED (never a distinct oracle for the reason).
    let mut appended = png();
    appended.extend_from_slice(b"<?php system($_GET[0]);");
    let zero_in_text = b"line\0hidden".to_vec();
    let attacks: Vec<(&str, &str, &str, Vec<u8>)> = vec![
        ("script declared as image", "x.png", "image/png", b"<script>alert(1)</script>".to_vec()),
        ("png bytes declared as text", "x.txt", "text/plain", png()),
        ("png with payload appended", "x.png", "image/png", appended),
        ("double extension", "shell.php.png", "image/png", png()),
        ("forged extension", "x.txt", "image/png", png()),
        ("no extension", "x", "image/png", png()),
        ("type outside the allow list", "x.gif", "image/gif", b"GIF89a\x01\0\x01\0;".to_vec()),
        ("svg is not allowed", "x.svg", "image/svg+xml", b"<svg onload=alert(1)/>".to_vec()),
        ("nul inside text", "x.txt", "text/plain", zero_in_text),
        ("zip path traversal", "x.zip", "application/zip", zip_of("traversal")),
        ("zip absolute path", "x.zip", "application/zip", zip_of("absolute")),
        ("zip symlink entry", "x.zip", "application/zip", zip_of("symlink")),
        ("zip nested archive", "x.zip", "application/zip", zip_of("nested")),
        ("zip expansion bomb", "x.zip", "application/zip", zip_of("bomb")),
        ("zip entry flood", "x.zip", "application/zip", zip_of("many")),
        ("zip encrypted entry", "x.zip", "application/zip", zip_of("encrypted")),
        ("not a zip at all", "x.zip", "application/zip", b"PK\x03\x04 junk junk junk".to_vec()),
        ("over the bucket size cap", "big.txt", "text/plain", vec![b'a'; 262145]),
    ];
    for (label, name, media, bytes) in attacks {
        let reply = put("owner", name, media, &bytes).await;
        assert_eq!(reply["code"], "WIRE.FILE_REJECTED", "{label}: {reply}");
    }
    assert_eq!(count().await, accepted, "refused uploads store nothing");

    // Download stays owner-scoped and the mount keeps its private, no-sniff headers for accepted files.
    let id = text["file"]["id"].as_str().unwrap();
    assert_eq!(post(addr, "other", "/files/get", &fp, json!({"id":id})).await["code"], "WIRE.NOT_FOUND");
    assert_eq!(post(addr, "owner", "/files/get", &fp, json!({"id":id})).await["ok"], true);

    // The same policy applies when a job writes through `ctx.files.put`.
    let run = |key: &'static str, text: &'static str| {
        let fp = fp.clone();
        async move {
            let queued = post(addr, "owner", "/jobs/enqueue", &fp, json!({"operation":"report","input":{"text":text},"key":key,"delayMs":0})).await;
            let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
            settle(addr, "owner", &fp, &id).await
        }
    };
    let good = run("job-good", "plain report").await;
    assert_eq!(good["run"]["state"], "SUCCEEDED", "{good}");
    assert_eq!(count().await, accepted + 1);
    let bad = run("job-bad", "\u{1b}[31mred").await;
    assert_eq!(bad["run"]["state"], "FAILED", "{bad}");
    assert_eq!(count().await, accepted + 1, "a rejected job write stores nothing");
    server.shutdown().await.unwrap();

    // Without a policy the bucket keeps its previous behavior: any well-formed upload is stored.
    let open = start(Default::default()).await.unwrap();
    let reply = post(
        open.address,
        "owner",
        "/files/put",
        &fp,
        json!({"bucket":"reports","name":"whatever","mediaType":"image/png","base64":B64.encode(b"not a png")}),
    )
    .await;
    assert_eq!(reply["ok"], true, "{reply}");
    open.shutdown().await.unwrap();
}
