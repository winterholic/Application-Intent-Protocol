#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! OPS-07 follow-up: trace export of a MySQL durable job that uses Redis and MongoDB, through the real `aip service` binary, MySQL 8.4,
//! a real MongoDB and Redis, the Python worker sandbox and a mock OTLP collector.
//!
//! What it proves (fixture: `product/tests/fixtures/job-native-spans`, tables of `external-effects`):
//!  * with `otlp` configured, a job enqueued with a `traceparent` is exported as `JOB tally`, one `EFFECT redis`/`EFFECT mongo` span per
//!    managed call, and one `STORE redis`/`STORE mongo` client span per driver exchange, all in the caller's trace, each effect a child
//!    of the job span and each store span a child of its effect;
//!  * the label set is bounded (job id and depth, the fixed kind, the declared capability name or the declared Redis pattern, the
//!    read/write mode, the stable code on failure); keys, values, filters, effect keys and the Mongo/Redis addresses never reach the
//!    collector (canary strings);
//!  * a refused call (an undeclared key) is stopped at the worker boundary: no effect and no store span, and the failed job span carries
//!    `WIRE.ACCESS_NOT_DECLARED` (nothing of the request is named);
//!  * without `otlp` the same job exports nothing.
//!
//! Run with `-- --ignored` against run-owned containers: `AIP_TEST_MYSQL_URL` (MySQL 8.4 admin), `AIP_TEST_MONGO_URL`, `AIP_TEST_REDIS_URL`.
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async::prelude::Queryable};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    path::Path,
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{TcpListener, TcpStream},
    process::{Child, Command},
};

const DEFINITION: &str = include_str!("../../../product/tests/fixtures/job-native-spans/spans.aip");
const EXTENSION: &str = include_str!("../../../product/tests/fixtures/job-native-spans/extensions/spans.py");
const MAPPING: &str = include_str!("../../../product/tests/fixtures/external-effects/mapping.json");
const SCHEMA: &str = include_str!("../../../product/tests/fixtures/external-effects/schema.sql");
const SEED: &str = include_str!("../../../product/tests/fixtures/external-effects/seed.sql");
const META: &str = "aip_t_nsp_meta";
const SOURCE: &str = "aip_t_nsp_src";
const MONGO_DB: &str = "aip_t_nsp_fr";
const ISSUER: &str = "https://issuer.example";
const ALICE: &str = "11111111-1111-4111-8111-111111111111";

struct Env {
    adopt_url: String,
    runtime_url: String,
    mongo_url: String,
    redis_url: String,
}

fn cli(env: &Env, args: &[&str], config: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_aip"));
    command.arg("service");
    if args.first() == Some(&"principal") {
        command.arg("principal").arg("--config").arg(config).args(&args[1..]);
    } else {
        command.args(args).arg("--config").arg(config);
    }
    command
        .env("AIP_T_NSP_ADOPT_URL", &env.adopt_url)
        .env("AIP_T_NSP_RUNTIME_URL", &env.runtime_url)
        .env("AIP_T_NSP_MONGO_URL", &env.mongo_url)
        .env("AIP_T_NSP_REDIS_URL", &env.redis_url);
    command
}

async fn run(env: &Env, args: &[&str], config: &Path) -> Result<Value, Value> {
    let output = cli(env, args, config).output().await.expect("run aip");
    if output.status.success() {
        Ok(serde_json::from_slice(&output.stdout).expect("stdout JSON"))
    } else {
        Err(serde_json::from_slice(&output.stderr).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&output.stderr)})))
    }
}

async fn start_server(env: &Env, file: &Path, config: &Path) -> (Child, String, String) {
    let mut child = cli(env, &["serve", file.to_str().unwrap()], config)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("start aip serve");
    let mut line = String::new();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let count = tokio::time::timeout(Duration::from_secs(60), reader.read_line(&mut line)).await.expect("startup deadline").expect("read startup");
    if count == 0 {
        let output = child.wait_with_output().await.unwrap();
        panic!("serve did not start: {}", String::from_utf8_lossy(&output.stderr));
    }
    tokio::spawn(async move { while reader.read_line(&mut String::new()).await.is_ok_and(|count| count > 0) {} });
    let mut stderr = BufReader::new(child.stderr.take().unwrap());
    tokio::spawn(async move {
        let mut line = String::new();
        while stderr.read_line(&mut line).await.is_ok_and(|count| count > 0) {
            eprintln!("server: {}", line.trim_end());
            line.clear();
        }
    });
    let listening: Value = serde_json::from_str(&line).expect("listening event");
    (child, listening["address"].as_str().unwrap().to_string(), listening["fingerprint"].as_str().unwrap().to_string())
}

async fn post(address: &str, path: &str, token: &str, fingerprint: &str, headers: &str, body: &Value) -> Value {
    let text = body.to_string();
    let mut socket = TcpStream::connect(address).await.expect("connect");
    socket
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {token}\r\nx-aip-contract: {fingerprint}\r\n{headers}Content-Length: {}\r\n\r\n{text}",
                text.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(120), socket.read_to_string(&mut response)).await.expect("response deadline").expect("read response");
    serde_json::from_str(response.split_once("\r\n\r\n").expect("HTTP response").1).unwrap_or(Value::Null)
}

fn token(private: &RsaPrivateKey, subject: &str) -> String {
    let key = private.to_pkcs1_der().unwrap();
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some("current".into());
    let issued = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    encode(
        &header,
        &json!({"iss": ISSUER, "aud": "aip-api", "sub": subject, "iat": issued, "nbf": issued, "exp": issued + 600}),
        &EncodingKey::from_rsa_der(key.as_bytes()),
    )
    .unwrap()
}

async fn run_script(conn: &mut aip_migrate::mysql_driver::mysql_async::Conn, script: &str) {
    for chunk in script.split(";\n") {
        let statement: String = chunk.lines().filter(|line| !line.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
        if statement.trim().is_empty() {
            continue;
        }
        conn.query_drop(&statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
    }
}

/// Collects every raw OTLP/HTTP request body so the test can search the bytes for canaries as well as read the spans.
struct Collector {
    address: SocketAddr,
    bodies: Arc<Mutex<Vec<String>>>,
}

impl Collector {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let bodies: Arc<Mutex<Vec<String>>> = Arc::default();
        let store = bodies.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let store = store.clone();
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut chunk = [0u8; 8192];
                    loop {
                        let Ok(Ok(read)) = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut chunk)).await else { return };
                        if read == 0 {
                            return;
                        }
                        request.extend_from_slice(&chunk[..read]);
                        let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") else { continue };
                        let head = String::from_utf8_lossy(&request[..end]).to_string();
                        let length: usize = head
                            .lines()
                            .filter_map(|line| line.split_once(':'))
                            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .and_then(|(_, value)| value.trim().parse().ok())
                            .unwrap_or(0);
                        if request.len() >= end + 4 + length {
                            let path = head.lines().next().unwrap_or_default().to_string();
                            store.lock().unwrap().push(format!("{path}\n{}", String::from_utf8_lossy(&request[end + 4..end + 4 + length])));
                            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{}").await;
                            return;
                        }
                    }
                });
            }
        });
        Self { address, bodies }
    }

    fn raw(&self) -> String {
        self.bodies.lock().unwrap().join("\n")
    }

    fn spans(&self, trace_id: &str) -> Vec<Value> {
        let mut spans = Vec::new();
        for body in self.bodies.lock().unwrap().iter() {
            let Some((path, json)) = body.split_once('\n') else { continue };
            if !path.contains("/v1/traces") {
                continue;
            }
            let Ok(batch) = serde_json::from_str::<Value>(json) else { continue };
            for resource in batch["resourceSpans"].as_array().into_iter().flatten() {
                for scope in resource["scopeSpans"].as_array().into_iter().flatten() {
                    for span in scope["spans"].as_array().into_iter().flatten() {
                        if span["traceId"].as_str() == Some(trace_id) {
                            spans.push(span.clone());
                        }
                    }
                }
            }
        }
        spans
    }
}

fn attribute(span: &Value, key: &str) -> Option<Value> {
    span["attributes"].as_array()?.iter().find(|entry| entry["key"] == key).map(|entry| entry["value"].clone())
}

fn keys_of(span: &Value) -> Vec<String> {
    let mut keys: Vec<String> = span["attributes"].as_array().unwrap().iter().map(|entry| entry["key"].as_str().unwrap().to_string()).collect();
    keys.sort();
    keys
}

async fn enqueue_and_finish(address: &str, fingerprint: &str, bearer: &str, trace_id: &str, key: &str, mode: &str) -> Value {
    let parent = "00f067aa0ba902b7";
    let headers = format!("traceparent: 00-{trace_id}-{parent}-01\r\n");
    let accepted = post(
        address,
        "/jobs/enqueue",
        bearer,
        fingerprint,
        &headers,
        &json!({"operation": "tally", "input": {"tag": key, "mode": mode}, "key": key, "delayMs": 0}),
    )
    .await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    let id = accepted["run"]["id"].as_str().unwrap().to_string();
    for _ in 0..600 {
        let status = post(address, "/jobs/status", bearer, fingerprint, "", &json!({"id": id})).await;
        assert_eq!(status["ok"], true, "{status}");
        if ["SUCCEEDED", "FAILED", "CANCELLED"].contains(&status["run"]["state"].as_str().unwrap()) {
            return status["run"].clone();
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the run did not finish");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs MySQL 8.4 (AIP_TEST_MYSQL_URL), MongoDB (AIP_TEST_MONGO_URL), Redis (AIP_TEST_REDIS_URL) and a worker sandbox; run with -- --ignored"]
async fn mysql_jobs_export_bounded_redis_and_mongo_spans_only_when_otlp_is_configured() {
    let admin_url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
    aip_test_support::validate_mysql_admin_url(&admin_url).unwrap_or_else(|reason| panic!("AIP_TEST_MYSQL_URL is unsafe: {reason}"));
    let mongo_url = std::env::var("AIP_TEST_MONGO_URL").expect("set AIP_TEST_MONGO_URL to a run-owned MongoDB");
    let redis_url = std::env::var("AIP_TEST_REDIS_URL").expect("set AIP_TEST_REDIS_URL to a run-owned Redis");
    for (name, value) in [("MongoDB", &mongo_url), ("Redis", &redis_url)] {
        let parsed = url::Url::parse(value).expect("fixture URL");
        assert_eq!(parsed.host_str(), Some("127.0.0.1"), "the {name} fixture must bind loopback only");
        assert!(parsed.port().is_some_and(|port| port > 1024 && port != 27017 && port != 6379), "the {name} fixture must use a dedicated high port");
    }

    let directory = tempfile::tempdir().unwrap();
    let file = directory.path().join("spans.aip");
    std::fs::write(&file, DEFINITION).unwrap();
    let extensions = directory.path().join("extensions");
    std::fs::create_dir(&extensions).unwrap();
    std::fs::write(extensions.join("spans.py"), EXTENSION).unwrap();

    let admin = MysqlDriver::connect(&admin_url).await.expect("admin connection");
    let mut setup = admin.pool().get_conn().await.unwrap();
    for schema in [META, SOURCE] {
        setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
    }
    setup.query_drop(format!("CREATE DATABASE `{SOURCE}` DEFAULT CHARSET utf8mb4 COLLATE utf8mb4_0900_ai_ci")).await.unwrap();
    setup.query_drop(format!("USE `{SOURCE}`")).await.unwrap();
    run_script(&mut setup, SCHEMA).await;
    run_script(&mut setup, SEED).await;
    setup.query_drop("DROP USER IF EXISTS 'aip_t_nsp_rt'@'%'").await.unwrap();
    setup.query_drop("CREATE USER 'aip_t_nsp_rt'@'%' IDENTIFIED BY 'runtime_test_only'").await.unwrap();
    for schema in [SOURCE, META] {
        setup
            .query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE, CREATE TEMPORARY TABLES ON `{schema}`.* TO 'aip_t_nsp_rt'@'%'"))
            .await
            .unwrap();
    }
    let host = admin_url.split_once('@').unwrap().1.split('/').next().unwrap().to_string();
    let env = Env {
        adopt_url: admin_url.clone(),
        runtime_url: format!("mysql://aip_t_nsp_rt:runtime_test_only@{host}/{SOURCE}"),
        mongo_url: mongo_url.clone(),
        redis_url: redis_url.clone(),
    };

    let mongo = mongodb::Client::with_uri_str(&mongo_url).await.expect("MongoDB fixture");
    mongo.database(MONGO_DB).drop().await.expect("drop the run-owned database");
    let redis = redis::Client::open(redis_url.as_str()).expect("Redis fixture");
    let mut redis = redis.get_multiplexed_async_connection().await.expect("Redis connection");
    let keys: Vec<String> = redis::cmd("KEYS").arg("spans:*").query_async(&mut redis).await.unwrap();
    for key in keys {
        let _: () = redis::cmd("DEL").arg(key).query_async(&mut redis).await.unwrap();
    }

    let collector = Collector::start().await;
    let mut mapping: Value = serde_json::from_str(MAPPING).unwrap();
    mapping["schema"] = json!(SOURCE);
    std::fs::write(directory.path().join("mapping.json"), mapping.to_string()).unwrap();
    let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let public = private.to_public_key();
    std::fs::write(
        directory.path().join("jwks.json"),
        json!({"keys": [{"kty": "RSA", "kid": "current", "alg": "RS256", "use": "sig",
            "n": URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()), "e": URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]})
        .to_string(),
    )
    .unwrap();
    let config = directory.path().join("service.json");
    let write_config = |otlp: bool| {
        let mut document = json!({
            "schema": META, "external_mapping": "mapping.json", "database_adapter": "mysql",
            "database_url_env": "AIP_T_NSP_RUNTIME_URL", "migrate_database_url_env": "AIP_T_NSP_ADOPT_URL",
            "listen": "127.0.0.1:0", "wire": "decimal", "rate_limit": null,
            "auth": {"issuer": ISSUER, "audience": "aip-api", "jwks": {"kind": "file", "path": "jwks.json"}},
            "workers": {
                "directory": "extensions", "language": "python", "enable_writes": true,
                "mongo": {"uri_env": "AIP_T_NSP_MONGO_URL", "database": MONGO_DB, "max_pool_size": 4, "timeout_ms": 3000,
                          "write_collections": ["youtube_watching_data"], "ensure_indexes": true},
                "redis": {"uri_env": "AIP_T_NSP_REDIS_URL", "prefixes": ["spans:"], "max_in_flight": 8, "timeout_ms": 3000},
            },
        });
        if otlp {
            document["otlp"] = json!({"endpoint": format!("http://{}", collector.address)});
        }
        std::fs::write(&config, document.to_string()).unwrap();
    };
    write_config(true);
    let file_arg = file.to_str().unwrap();
    let plan = run(&env, &["adopt-external", file_arg], &config).await.expect("plan");
    let digest = plan["digest"].as_str().unwrap().to_string();
    run(&env, &["adopt-external", file_arg, "--apply", &digest], &config).await.expect("apply");
    run(&env, &["principal", "bind", "--subject", "alice", "--actor", ALICE], &config).await.expect("bind");
    let bearer = token(&private, "alice");

    // ---- With otlp: a succeeding run and a run that asks for an undeclared key. ----
    let (_server, address, fingerprint) = start_server(&env, &file, &config).await;
    let trace = "4bf92f3577b34da6a3ce929d0e0e4738";
    let run_ok = enqueue_and_finish(&address, &fingerprint, &bearer, trace, "okrun", "plain").await;
    assert_eq!(run_ok["state"], "SUCCEEDED", "{run_ok}");
    let deny_trace = "5bf92f3577b34da6a3ce929d0e0e4739";
    let run_denied = enqueue_and_finish(&address, &fingerprint, &bearer, deny_trace, "denyrun", "deny").await;
    assert_eq!(run_denied["state"], "FAILED", "{run_denied}");

    let wait_for = |trace: &'static str, count: usize| {
        let collector = &collector;
        async move {
            for _ in 0..100 {
                let spans = collector.spans(trace);
                if spans.iter().any(|span| span["name"] == "JOB tally") && spans.len() >= count {
                    return spans;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            panic!(
                "the collector never received the spans of {trace}: {:?}\nall spans: {}",
                collector.spans(trace).iter().map(|s| s["name"].clone()).collect::<Vec<_>>(),
                collector
                    .bodies
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|b| b.contains("/v1/traces"))
                    .map(|b| b.split_once('\n').unwrap().1.to_string())
                    .collect::<Vec<_>>()
                    .join("\n")
            );
        }
    };
    // Job + (redis set, redis get, mongo upsert, mongo find) x (effect + store) = 9.
    let spans = wait_for("4bf92f3577b34da6a3ce929d0e0e4738", 9).await;
    let named = |name: &str| spans.iter().filter(|span| span["name"] == name).cloned().collect::<Vec<_>>();
    let job = &named("JOB tally")[0].clone();
    assert_eq!(named("EFFECT redis").len(), 2, "{:?}", spans.iter().map(|s| s["name"].clone()).collect::<Vec<_>>());
    assert_eq!(named("EFFECT mongo").len(), 2);
    assert_eq!(named("STORE redis").len(), 2);
    assert_eq!(named("STORE mongo").len(), 2);
    assert_eq!(attribute(job, "job.state"), Some(json!({"stringValue": "SUCCEEDED"})));
    assert_eq!(job["status"]["code"], 1, "an OK job");
    for effect in named("EFFECT redis").iter().chain(named("EFFECT mongo").iter()) {
        assert_eq!(effect["parentSpanId"], job["spanId"], "an effect is a child of its job: {effect}");
        assert_eq!(keys_of(effect), ["aip.effect.kind", "aip.effect.name", "job.depth", "job.id"], "bounded labels: {effect}");
        assert_eq!(effect["status"]["code"], 1);
    }
    for effect in named("EFFECT redis") {
        // The declared pattern that covers the key, never the key.
        assert_eq!(attribute(&effect, "aip.effect.name"), Some(json!({"stringValue": "spans:*"})));
    }
    let mut mongo_names: Vec<String> = named("EFFECT mongo")
        .iter()
        .map(|effect| attribute(effect, "aip.effect.name").unwrap()["stringValue"].as_str().unwrap().to_string())
        .collect();
    mongo_names.sort();
    assert_eq!(mongo_names, ["video_distribution", "youtube_watching_data"], "the declared collections, never a filter or document");
    let mut modes: Vec<(String, String)> = Vec::new();
    for store in named("STORE redis").iter().chain(named("STORE mongo").iter()) {
        assert_eq!(store["kind"], 3, "a client span");
        assert_eq!(keys_of(store), ["aip.effect.kind", "aip.effect.name", "aip.store.mode", "job.depth", "job.id"], "bounded labels: {store}");
        let parent = spans.iter().find(|candidate| candidate["spanId"] == store["parentSpanId"]).expect("the store span has a parent in the trace");
        assert!(parent["name"].as_str().unwrap().starts_with("EFFECT "), "the parent of a store span is an effect: {parent}");
        assert_eq!(attribute(parent, "aip.effect.kind"), attribute(store, "aip.effect.kind"));
        modes.push((
            store["name"].as_str().unwrap().to_string(),
            attribute(store, "aip.store.mode").unwrap()["stringValue"].as_str().unwrap().to_string(),
        ));
    }
    modes.sort();
    assert_eq!(
        modes,
        [("STORE mongo", "read"), ("STORE mongo", "write"), ("STORE redis", "read"), ("STORE redis", "write")]
            .map(|(a, b)| (a.to_string(), b.to_string()))
    );

    // The refused call: an error effect that names nothing and never reached a store.
    let denied = wait_for("5bf92f3577b34da6a3ce929d0e0e4739", 10).await;
    let job = denied.iter().find(|span| span["name"] == "JOB tally").unwrap();
    assert_eq!(job["status"]["code"], 2, "a failed job: {job}");
    // The worker boundary refuses an undeclared key before the host (and so any store) is reached: no effect and no store span for
    // it, the refusal is on the job span as the stable code. The granted calls before it are exported as usual.
    assert_eq!(denied.iter().filter(|span| span["name"] == "EFFECT redis").count(), 2, "only the two granted Redis calls are effects");
    assert_eq!(denied.iter().filter(|span| span["name"] == "STORE redis").count(), 2);
    assert!(
        denied.iter().all(|span| attribute(span, "aip.code").is_none() || span["name"] == "JOB tally"),
        "the code sits on the job span only: {:?}",
        denied.iter().map(|s| (s["name"].clone(), attribute(s, "aip.code"))).collect::<Vec<_>>()
    );
    assert_eq!(attribute(job, "aip.code"), Some(json!({"stringValue": "WIRE.ACCESS_NOT_DECLARED"})), "{job}");
    assert_eq!(attribute(job, "job.state"), Some(json!({"stringValue": "FAILED"})));

    // Nothing that is request data reached the collector, in any request, any field.
    let raw = collector.raw();
    for canary in [
        "KEY_CANARY",
        "VALUE_CANARY",
        "FILTER_CANARY",
        "EFFECT_KEY_CANARY",
        "MONGO_KEY_CANARY",
        "UNDECLARED_CANARY",
        "other:",
        "okrun",
        "denyrun",
        &redis_url,
        &mongo_url,
        &host,
    ] {
        assert!(!raw.contains(canary), "{canary} reached the collector");
    }
    drop(_server);

    // ---- Without otlp the same job exports nothing. ----
    let before = collector.raw().len();
    write_config(false);
    let (_plain, address, fingerprint) = start_server(&env, &file, &config).await;
    let quiet_trace = "6bf92f3577b34da6a3ce929d0e0e473a";
    let quiet = enqueue_and_finish(&address, &fingerprint, &bearer, quiet_trace, "quietrun", "plain").await;
    assert_eq!(quiet["state"], "SUCCEEDED", "{quiet}");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(collector.spans(quiet_trace).is_empty(), "no otlp configured, so nothing is exported");
    assert_eq!(collector.raw().len(), before, "and the collector saw no request at all from the second server");
}
