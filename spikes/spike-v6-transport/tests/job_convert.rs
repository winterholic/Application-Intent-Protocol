//! RT-06 / APP-08: a resource-free (actor-only) application converts uploaded files in managed jobs. A PNG becomes a thumbnail and a CSV
//! becomes a summary through `ctx.files.get` / `ctx.files.put`, in Node and Python workers, with no business table. Refusals leave no
//! output, an endless converter is stopped by the job deadline and leaves no worker behind, and another principal reaches neither
//! the input nor the output.
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    server::{listen_with_managed, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{process::Command, sync::Arc, time::Duration};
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
    for _ in 0..300 {
        let status = post(addr, token, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { 0xedb8_8320 ^ (crc >> 1) } else { crc >> 1 };
        }
    }
    !crc
}

fn png_chunk(kind: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = (data.len() as u32).to_be_bytes().to_vec();
    let mut body = kind.to_vec();
    body.extend_from_slice(data);
    out.extend_from_slice(&body);
    out.extend_from_slice(&crc32(&body).to_be_bytes());
    out
}

/// A 32x16 RGB PNG in four 16x8 quadrants (red, green / blue, white), written with stored deflate blocks so the test needs no codec.
fn synthetic_png() -> Vec<u8> {
    let (width, height) = (32usize, 16usize);
    let mut scan = Vec::new();
    for y in 0..height {
        scan.push(0);
        for x in 0..width {
            scan.extend_from_slice(match (x < 16, y < 8) {
                (true, true) => &[255, 0, 0],
                (false, true) => &[0, 255, 0],
                (true, false) => &[0, 0, 255],
                (false, false) => &[255, 255, 255],
            });
        }
    }
    let mut zlib = vec![0x78, 0x01, 0x01];
    zlib.extend_from_slice(&(scan.len() as u16).to_le_bytes());
    zlib.extend_from_slice(&(!(scan.len() as u16)).to_le_bytes());
    zlib.extend_from_slice(&scan);
    let (mut a, mut b) = (1u32, 0u32);
    for byte in &scan {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut header = Vec::new();
    header.extend_from_slice(&(width as u32).to_be_bytes());
    header.extend_from_slice(&(height as u32).to_be_bytes());
    header.extend_from_slice(&[8, 2, 0, 0, 0]);
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.extend(png_chunk(b"IHDR", &header));
    png.extend(png_chunk(b"IDAT", &zlib));
    png.extend(png_chunk(b"IEND", &[]));
    png
}

/// Independent oracle: Python decodes the produced PNG and checks size and the four quadrant colours.
const PNG_ORACLE: &str = r#"
import struct, sys, zlib
raw = open(sys.argv[1], "rb").read()
assert raw[:8] == b"\x89PNG\r\n\x1a\n"
off, header, idat = 8, None, b""
while off < len(raw):
    n = struct.unpack(">I", raw[off:off+4])[0]; kind = raw[off+4:off+8]; data = raw[off+8:off+8+n]
    assert struct.unpack(">I", raw[off+8+n:off+12+n])[0] == zlib.crc32(kind + data) & 0xffffffff, "bad crc"
    if kind == b"IHDR": header = struct.unpack(">IIBBBBB", data)
    if kind == b"IDAT": idat += data
    off += 12 + n
w, h = header[0], header[1]
scan = zlib.decompress(idat)
stride = w * 3 + 1
assert (w, h) == (16, 8), (w, h)
def px(x, y):
    row = scan[y*stride:(y+1)*stride]; assert row[0] == 0
    return tuple(row[1+3*x:4+3*x])
assert px(2, 1) == (255, 0, 0) and px(12, 2) == (0, 255, 0) and px(3, 6) == (0, 0, 255) and px(13, 5) == (255, 255, 255)
print("ok")
"#;

/// Workers are children of this process (under bubblewrap the child is the wrapper), whatever their command line shows.
fn leftover_workers() -> usize {
    let output = Command::new("pgrep").args(["-P", &std::process::id().to_string()]).output().expect("pgrep");
    String::from_utf8_lossy(&output.stdout).lines().filter(|line| !line.trim().is_empty()).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actor_only_app_converts_uploaded_files_in_managed_jobs_with_bounded_failures_and_cleanup() {
    let schema = format!("aip_job_convert_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/job-convert.aip"), Form::A).unwrap().execution;
    assert!(facts["resources"].as_object().is_none_or(|resources| resources.keys().all(|name| name == "principal")), "{}", facts["resources"]);
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1),('test','other',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let scratch = std::env::temp_dir().join(format!("aip-job-convert-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let png = synthetic_png();

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();
        let server = listen_with_managed(
            facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-convert").into() }),
            ServerOptions::default(),
            false,
            auth.clone(),
            Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
            None,
            true,
        )
        .await
        .unwrap();
        let addr = server.address;
        let upload = |token: &'static str, name: &'static str, media: &'static str, bytes: Vec<u8>| {
            let fp = fp.clone();
            async move {
                let reply =
                    post(addr, token, "/files/put", &fp, json!({"bucket":"uploads","name":name,"mediaType":media,"base64":B64.encode(bytes)})).await;
                assert_eq!(reply["ok"], true, "{reply}");
                reply["file"]["id"].as_str().unwrap().to_owned()
            }
        };
        let enqueue = |token: &'static str, operation: &str, file_id: &str, key: String| {
            let (fp, operation, file_id) = (fp.clone(), operation.to_owned(), file_id.to_owned());
            async move {
                let queued =
                    post(addr, token, "/jobs/enqueue", &fp, json!({"operation":operation,"input":{"fileId":file_id},"key":key,"delayMs":0})).await;
                let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
                settle(addr, token, &fp, &id).await
            }
        };
        let thumbs = || async {
            db.query_one(&format!("SELECT count(*) FROM {schema}.aip_files WHERE bucket='thumbnails'"), &[]).await.unwrap().get::<_, i64>(0)
        };

        // Image: PNG in, thumbnail out, bytes checked by an independent decoder.
        let image = upload("owner", "in.png", "image/png", png.clone()).await;
        let done = enqueue("owner", "thumbnail", &image, format!("thumb-{label}")).await;
        assert_eq!(done["run"]["state"], "SUCCEEDED", "{label}: {done}");
        let result = post(addr, "owner", "/jobs/result", &fp, json!({"id":done["run"]["id"]})).await;
        let output = &result["output"];
        assert_eq!((output["width"].as_i64(), output["height"].as_i64()), (Some(16), Some(8)), "{label}: {result}");
        let stored = post(addr, "owner", "/files/get", &fp, json!({"id":output["fileId"]})).await;
        let thumb = B64.decode(stored["base64"].as_str().unwrap()).unwrap();
        assert_eq!(thumb.len() as i64, output["bytes"].as_i64().unwrap());
        assert_eq!(stored["file"]["mediaType"], "image/png");
        let path = scratch.join(format!("thumb-{label}.png"));
        std::fs::write(&path, &thumb).unwrap();
        let verdict = Command::new("python3").args(["-I", "-c", PNG_ORACLE]).arg(&path).output().expect("python3");
        assert!(verdict.status.success(), "{label}: oracle rejected the thumbnail: {}", String::from_utf8_lossy(&verdict.stderr));
        // Another principal reaches neither the output nor the input.
        assert_eq!(post(addr, "other", "/files/get", &fp, json!({"id":output["fileId"]})).await["code"], "WIRE.NOT_FOUND", "{label}");
        let stolen = enqueue("other", "thumbnail", &image, format!("steal-{label}")).await;
        assert_eq!(stolen["run"]["state"], "FAILED", "{label}: {stolen}");
        assert!(stolen["run"]["output"].is_null(), "{label}: {stolen}");
        // Replay of the same key returns the same run and output, no second thumbnail.
        let before = thumbs().await;
        let replay = post(
            addr,
            "owner",
            "/jobs/enqueue",
            &fp,
            json!({"operation":"thumbnail","input":{"fileId":image},"key":format!("thumb-{label}"),"delayMs":0}),
        )
        .await;
        assert_eq!(replay["run"]["id"], done["run"]["id"], "{label}");
        assert_eq!(thumbs().await, before, "{label}: replay created no new output");

        // Document: CSV summarised; malformed input is a business refusal with no output.
        let csv = upload("owner", "in.csv", "text/csv", b"name,qty,price\nbolt,2,10\nnut,5,20\nwasher,1,30\n".to_vec()).await;
        let summary = enqueue("owner", "summarizeCsv", &csv, format!("csv-{label}")).await;
        assert_eq!(summary["run"]["state"], "SUCCEEDED", "{label}: {summary}");
        let result = post(addr, "owner", "/jobs/result", &fp, json!({"id":summary["run"]["id"]})).await;
        assert_eq!(result["output"], json!({"rows":3,"columns":3,"total":60}), "{label}");
        let ragged = upload("owner", "bad.csv", "text/csv", b"a,b\n1\n".to_vec()).await;
        let refused = enqueue("owner", "summarizeCsv", &ragged, format!("ragged-{label}")).await;
        assert_eq!(
            (refused["run"]["state"].as_str(), refused["run"]["error"].as_str()),
            (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")),
            "{label}: {refused}"
        );
        let text = upload("owner", "notes.txt", "text/plain", b"not an image".to_vec()).await;
        let not_png = enqueue("owner", "thumbnail", &text, format!("notpng-{label}")).await;
        assert_eq!(
            (not_png["run"]["state"].as_str(), not_png["run"]["error"].as_str()),
            (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")),
            "{label}: {not_png}"
        );
        let after_refusals = thumbs().await;
        assert_eq!(after_refusals, before, "{label}: refusals published no output");

        // An output the managed file store refuses leaves nothing behind.
        let too_big = enqueue("owner", "oversize", &image, format!("huge-{label}")).await;
        assert_eq!(too_big["run"]["state"], "FAILED", "{label}: {too_big}");
        assert_eq!(thumbs().await, after_refusals, "{label}: the refused output was not stored");

        // A converter that never returns is stopped by the declared deadline and no worker process survives it.
        let started = std::time::Instant::now();
        let spinning = enqueue("owner", "spin", &image, format!("spin-{label}")).await;
        assert_eq!(spinning["run"]["state"], "FAILED", "{label}: {spinning}");
        assert!(started.elapsed() < Duration::from_secs(20), "{label}: deadline enforcement took {:?}", started.elapsed());
        assert!(spinning["run"]["output"].is_null(), "{label}: {spinning}");
        let mut remaining = leftover_workers();
        for _ in 0..40 {
            if remaining == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            remaining = leftover_workers();
        }
        assert_eq!(remaining, 0, "{label}: a stopped converter left worker processes running");
        // The service is still healthy afterwards.
        let again = enqueue("owner", "summarizeCsv", &csv, format!("csv-after-spin-{label}")).await;
        assert_eq!(again["run"]["state"], "SUCCEEDED", "{label}: {again}");
        server.shutdown().await.unwrap();
    }
    let _ = std::fs::remove_dir_all(&scratch);
    let business_tables: i64 = db
        .query_one(&format!("SELECT count(*) FROM information_schema.tables WHERE table_schema='{schema}' AND table_name NOT LIKE 'aip\\_%'"), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(business_tables, 0, "the application has no business table");
}
