#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! HTTP-12 on MySQL 8.4: the MySQL twin of `webhook_rotation.rs` and `webhook_lifecycle.rs` of `spike-v6-transport`, through the
//! real `aip service serve` binary and Node and Python workers (see `mysql_worker_harness`).
//!
//! Inbound: three schemes (generic HMAC, Stripe, Standard Webhooks) with a retired secret, signed by independent Node and Python
//! implementations, a retry of the same delivery under the new secret converges on the same job and is counted as `redelivered`
//! (not `accepted`), refusals never reach the job table, and retiring the entry stops the old secret at once.
//! Outbound: one `v1,` signature per key while rotating, a single signature after retirement, and the delivered/failed counters.
//!
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use mysql_worker_harness::{Harness, Server, Spec};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const APP: &str = r#"resource Member { fields { id: Id } }
actor Member
operation job receive {
  input { body: Text(1..4096) }
  output { length: Int }
  allow actor != null
  effect managed
  deadline 10s
  implementation "hooks.receive"
}
operation job sendHook {
  input { url: Text; event: Text }
  output { delivered: Int }
  allow actor != null
  access http.subscribers
  effect managed
  deadline 10s
  implementation "hooks.sendHook"
}
"#;
const HOOKS_MJS: &str = r#"export async function receive(input, ctx) { return { length: input.body.length }; }
export async function sendHook(input, ctx) {
  await ctx.webhooks.deliver("subscribers", input.url, { type: "order.paid", event: input.event }, input.event);
  return { delivered: 1 };
}
"#;
const HOOKS_PY: &str = r#"async def receive(input, ctx):
    return {"length": len(input["body"])}


async def sendHook(input, ctx):
    await ctx.webhooks.deliver("subscribers", input["url"], {"type": "order.paid", "event": input["event"]}, input["event"])
    return {"delivered": 1}
"#;

const ORDERS_OLD: &str = "orders-old-secret-0123456789";
const ORDERS_NEW: &str = "orders-new-secret-0123456789";
const STRIPE_OLD: &str = "stripe-old-secret-0123456789";
const STRIPE_NEW: &str = "stripe-new-secret-0123456789";
const SVIX_OLD: &str = "whsec_b2xkLXN2aXgtc2VjcmV0LTAxMjM0NTY3ODk=";
const SVIX_NEW: &str = "whsec_bmV3LXN2aXgtc2VjcmV0LTAxMjM0NTY3ODk=";
const SEND_OLD: &str = "subscriber-signing-secret-old";
const SEND_NEW: &str = "subscriber-signing-secret-new";
const SCRAPE: &str = "scrape-token-0123456789-0123456789-0123456789";
const SVC: &str = "svc-hooks";

async fn harness() -> Harness {
    Harness::new(Spec {
        tag: "hook",
        app: APP.to_string(),
        source_sql: "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;\nINSERT INTO member (id) VALUES (1);\n",
        mapping_tables: json!({"Member": {"table": "member", "columns": {"id": "id"}}}),
        extensions: vec![("hooks.mjs", HOOKS_MJS.to_string()), ("hooks.py", HOOKS_PY.to_string())],
        subjects: vec![(SVC, 1)],
    })
    .await
}

fn live_guard() {
    assert!(std::env::var_os("AIP_TEST_MYSQL_URL").is_some(), "set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn svix_key(secret: &str) -> Vec<u8> {
    use base64::{Engine, engine::general_purpose::STANDARD};
    STANDARD.decode(secret.strip_prefix("whsec_").unwrap()).unwrap()
}

/// Signs with an implementation that shares no code with the service: the stdlib of the named language.
fn external(lang: &str, scheme: &str, secret: &[u8], id: &str, timestamp: u64, body: &str) -> String {
    use std::process::Command;
    let key = hex(secret);
    let ts = timestamp.to_string();
    let output = match (lang, scheme) {
        ("node", "hex") => Command::new("node")
            .args(["-e", "const c=require('crypto');process.stdout.write('sha256='+c.createHmac('sha256',Buffer.from(process.argv[1],'hex')).update(process.argv[2]).digest('hex'))", &key, body])
            .output(),
        ("node", "std") => Command::new("node")
            .args(["-e", "const c=require('crypto');const[k,i,t,b]=process.argv.slice(1);process.stdout.write('v1,'+c.createHmac('sha256',Buffer.from(k,'hex')).update(i+'.'+t+'.'+b).digest('base64'))", &key, id, &ts, body])
            .output(),
        ("node", _) => Command::new("node")
            .args(["-e", "const c=require('crypto');const[k,t,b]=process.argv.slice(1);process.stdout.write('t='+t+',v1='+c.createHmac('sha256',Buffer.from(k,'hex')).update(t+'.'+b).digest('hex'))", &key, &ts, body])
            .output(),
        (_, "hex") => Command::new("python3")
            .args(["-I", "-c", "import hmac,hashlib,sys;sys.stdout.write('sha256='+hmac.new(bytes.fromhex(sys.argv[1]),sys.argv[2].encode(),hashlib.sha256).hexdigest())", &key, body])
            .output(),
        (_, "std") => Command::new("python3")
            .args(["-I", "-c", "import hmac,hashlib,sys,base64;k,i,t,b=sys.argv[1:];sys.stdout.write('v1,'+base64.b64encode(hmac.new(bytes.fromhex(k),(i+'.'+t+'.'+b).encode(),hashlib.sha256).digest()).decode())", &key, id, &ts, body])
            .output(),
        _ => Command::new("python3")
            .args(["-I", "-c", "import hmac,hashlib,sys;k,t,b=sys.argv[1:];sys.stdout.write('t='+t+',v1='+hmac.new(bytes.fromhex(k),(t+'.'+b).encode(),hashlib.sha256).hexdigest())", &key, &ts, body])
            .output(),
    }
    .expect("signer runs");
    assert!(output.status.success(), "{lang} signer: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

async fn raw(address: &str, path: &str, headers: &[(&str, String)], body: &str) -> (u16, Value) {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    stream
        .write_all(format!("POST {path} HTTP/1.1\r\nhost: localhost\r\n{extra}content-length: {}\r\n\r\n{body}", body.len()).as_bytes())
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    let text = String::from_utf8(out).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap())
}

async fn scrape(address: &str) -> String {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(format!("GET /metrics HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {SCRAPE}\r\n\r\n").as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).to_string()
}

fn counter(text: &str, series: &str) -> u64 {
    text.lines().find_map(|line| line.strip_prefix(series)).and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}
fn inbound(text: &str, webhook: &str, outcome: &str) -> u64 {
    counter(text, &format!("aip_webhook_inbound_total{{webhook=\"{webhook}\",outcome=\"{outcome}\"}} "))
}
fn outbound(text: &str, outcome: &str) -> u64 {
    counter(text, &format!("aip_webhook_outbound_total{{outcome=\"{outcome}\"}} "))
}

/// A subscriber that records every request (target and its `webhook-*` headers) and answers 204, or 500 while `refuse` is set.
struct Subscriber {
    port: u16,
    seen: Arc<Mutex<Vec<(String, Vec<(String, String)>, String)>>>,
    refuse: Arc<AtomicBool>,
}

async fn subscriber() -> Subscriber {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let refuse = Arc::new(AtomicBool::new(false));
    let (log, refusing) = (seen.clone(), refuse.clone());
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut raw = Vec::new();
            let mut buffer = [0_u8; 8192];
            loop {
                let n = stream.read(&mut buffer).await.unwrap_or(0);
                raw.extend_from_slice(&buffer[..n]);
                let text = String::from_utf8_lossy(&raw).to_string();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length: usize = head
                        .lines()
                        .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length: ").map(|v| v.trim().parse().unwrap_or(0)))
                        .unwrap_or(0);
                    if body.len() >= length {
                        break;
                    }
                }
                if n == 0 {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&raw).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let headers: Vec<(String, String)> = head
                    .lines()
                    .skip(1)
                    .filter_map(|line| line.split_once(": ").map(|(k, v)| (k.to_ascii_lowercase(), v.to_string())))
                    .collect();
                log.lock().unwrap().push((head.lines().next().unwrap_or("").to_string(), headers, body.to_string()));
            }
            let status = if refusing.load(Ordering::SeqCst) { "500 Internal Server Error" } else { "204 No Content" };
            let _ = stream.write_all(format!("HTTP/1.1 {status}\r\nconnection: close\r\ncontent-length: 0\r\n\r\n").as_bytes()).await;
        }
    });
    Subscriber { port, seen, refuse }
}

/// How many `v1,` entries of a Standard Webhooks header verify under each of the two subscriber secrets.
fn verify_entries(entry: &(String, Vec<(String, String)>, String)) -> Vec<(bool, bool)> {
    let header = |name: &str| entry.1.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone());
    let (Some(id), Some(timestamp), Some(value)) = (header("webhook-id"), header("webhook-timestamp"), header("webhook-signature")) else {
        return vec![];
    };
    let sign = |secret: &str| external("node", "std", secret.as_bytes(), &id, timestamp.parse().unwrap(), &entry.2);
    value.split(' ').filter_map(|part| part.strip_prefix("v1,")).map(|signature| (format!("v1,{signature}") == sign(SEND_OLD), format!("v1,{signature}") == sign(SEND_NEW))).collect()
}

fn service_config(previous: bool, subscriber_port: u16) -> Value {
    let _ = subscriber_port;
    let prev = |name: &str| if previous { json!([name]) } else { json!([]) };
    json!({
        "metrics": {"token_env": "AIP_WH_SCRAPE"},
        "webhooks": [
            {"name": "orders", "path": "/hooks/orders", "operation": "receive", "principal": SVC, "secret_env": "AIP_WH_ORDERS_NEW",
             "previous_secret_envs": prev("AIP_WH_ORDERS_OLD"), "signature": {"kind": "hmac-sha256", "header": "x-hub-signature-256", "prefix": "sha256="}},
            {"name": "stripe", "path": "/hooks/stripe", "operation": "receive", "principal": SVC, "secret_env": "AIP_WH_STRIPE_NEW",
             "previous_secret_envs": prev("AIP_WH_STRIPE_OLD"), "signature": {"kind": "stripe"}},
            {"name": "svix", "path": "/hooks/svix", "operation": "receive", "principal": SVC, "secret_env": "AIP_WH_SVIX_NEW",
             "previous_secret_envs": prev("AIP_WH_SVIX_OLD"), "signature": {"kind": "standard-webhooks"}},
        ],
        "workers": {"outbound_webhooks": [{"name": "subscribers", "signing_secret_env": "AIP_WH_SEND_NEW",
            "previous_signing_secret_envs": prev("AIP_WH_SEND_OLD"), "timeout_ms": 2000, "allow_loopback": true}]},
    })
}

fn env(h: &Harness) {
    h.set_env(&[
        ("AIP_WH_SCRAPE", SCRAPE),
        ("AIP_WH_ORDERS_NEW", ORDERS_NEW),
        ("AIP_WH_ORDERS_OLD", ORDERS_OLD),
        ("AIP_WH_STRIPE_NEW", STRIPE_NEW),
        ("AIP_WH_STRIPE_OLD", STRIPE_OLD),
        ("AIP_WH_SVIX_NEW", SVIX_NEW),
        ("AIP_WH_SVIX_OLD", SVIX_OLD),
        ("AIP_WH_SEND_NEW", SEND_NEW),
        ("AIP_WH_SEND_OLD", SEND_OLD),
    ]);
}

async fn job_count(h: &Harness) -> i64 {
    h.count(&format!("SELECT COUNT(*) FROM {} WHERE idempotency_key LIKE 'webhook:%'", h.meta_table("aip_jobs"))).await
}

async fn settled(h: &Harness, server: &Server, id: &str) -> Value {
    h.settled(server, SVC, id, 60).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn mysql_inbound_rotation_replay_counters_and_retirement() {
    live_guard();
    let h = harness().await;
    env(&h);
    let server = h.start("node", service_config(true, 0)).await;
    let address = server.address.clone();
    let baseline = scrape(&address).await;
    let (mut accepted, mut redelivered) = (0, 0);
    let mut jobs = Vec::new();
    for (index, lang) in ["node", "python"].into_iter().enumerate() {
        // Generic HMAC: first delivery under the retired secret, retry under the new one converges on the same job.
        let body = format!(r#"{{"order":{}}}"#, 11 + index);
        let generic = |secret: &str| vec![("x-hub-signature-256", external(lang, "hex", secret.as_bytes(), "", 0, &body))];
        let (code, first) = raw(&address, "/hooks/orders", &generic(ORDERS_OLD), &body).await;
        assert_eq!(code, 202, "{lang}: {first}");
        accepted += 1;
        let (code, retried) = raw(&address, "/hooks/orders", &generic(ORDERS_NEW), &body).await;
        assert_eq!((code, &retried["id"]), (202, &first["id"]), "{lang}: {retried}");
        redelivered += 1;
        jobs.push(first["id"].as_str().unwrap().to_string());
        // Neither secret, and a valid signature over another body, are refused before the job store.
        let (code, _) = raw(&address, "/hooks/orders", &generic("orders-other-secret-0123456789"), &body).await;
        assert_eq!(code, 401, "{lang}");
        let (code, _) = raw(&address, "/hooks/orders", &generic(ORDERS_OLD), r#"{"order":99}"#).await;
        assert_eq!(code, 401, "{lang}: signature of another body");

        // Stripe: one `v1` per active secret during a rotation.
        let stripe_body = format!(r#"{{"charge":{index}}}"#);
        let t = now();
        let stripe = |secret: &str| vec![("stripe-signature", external(lang, "stripe", secret.as_bytes(), "", t, &stripe_body))];
        let (code, s_first) = raw(&address, "/hooks/stripe", &stripe(STRIPE_OLD), &stripe_body).await;
        assert_eq!(code, 202, "{lang}: {s_first}");
        accepted += 1;
        let (code, s_again) = raw(&address, "/hooks/stripe", &stripe(STRIPE_NEW), &stripe_body).await;
        assert_eq!((code, &s_again["id"]), (202, &s_first["id"]), "{lang}: stripe retry converges on one job");
        redelivered += 1;
        jobs.push(s_first["id"].as_str().unwrap().to_string());
        let (code, _) = raw(&address, "/hooks/stripe", &stripe("stripe-other-secret-0123456789"), &stripe_body).await;
        assert_eq!(code, 401, "{lang}");

        // Standard Webhooks: old only, both listed (the provider's rotation window), a stale timestamp, an unknown secret.
        let id = format!("msg_{lang}_1");
        let svix_body = format!(r#"{{"order":{}}}"#, 13 + index);
        let signed = |secret: &str, id: &str, timestamp: u64| external(lang, "std", &svix_key(secret), id, timestamp, &svix_body);
        let headers = |id: &str, timestamp: u64, signature: String| {
            vec![("webhook-id", id.to_string()), ("webhook-timestamp", timestamp.to_string()), ("webhook-signature", signature)]
        };
        let (code, v_first) = raw(&address, "/hooks/svix", &headers(&id, t, signed(SVIX_OLD, &id, t)), &svix_body).await;
        assert_eq!(code, 202, "{lang}: {v_first}");
        accepted += 1;
        let both = format!("{} {}", signed(SVIX_OLD, &id, t), signed(SVIX_NEW, &id, t));
        let (code, v_again) = raw(&address, "/hooks/svix", &headers(&id, t, both), &svix_body).await;
        assert_eq!((code, &v_again["id"]), (202, &v_first["id"]), "{lang}: dedupes on the delivery id across secrets");
        redelivered += 1;
        jobs.push(v_first["id"].as_str().unwrap().to_string());
        let other = format!("msg_{lang}_2");
        let (code, stale) = raw(&address, "/hooks/svix", &headers(&other, t - 1000, signed(SVIX_NEW, &other, t - 1000)), &svix_body).await;
        assert_eq!((code, stale["code"].as_str()), (401, Some("WIRE.SIGNATURE_EXPIRED")), "{lang}");
        let unknown = signed("whsec_dW5rbm93bi1zdml4LXNlY3JldC0wMTIzNDU2Nzg5", &other, t);
        let (code, bad) = raw(&address, "/hooks/svix", &headers(&other, t, unknown), &svix_body).await;
        assert_eq!((code, bad["code"].as_str()), (401, Some("WIRE.SIGNATURE_INVALID")), "{lang}");
    }
    // One job per distinct delivery, every one ran as the bound service principal, nothing refused reached the table.
    assert_eq!(job_count(&h).await, jobs.len() as i64, "refusals and repeats create no job");
    for id in &jobs {
        let status = settled(&h, &server, id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    }
    let after = scrape(&address).await;
    let delta = |webhook: &str, outcome: &str| inbound(&after, webhook, outcome) - inbound(&baseline, webhook, outcome);
    let sum = |outcome: &str| delta("orders", outcome) + delta("stripe", outcome) + delta("svix", outcome);
    assert_eq!((sum("accepted"), sum("redelivered")), (accepted, redelivered), "first deliveries and repeats are counted apart");
    assert_eq!((accepted, redelivered), (6, 6));
    for webhook in ["orders", "stripe", "svix"] {
        assert_eq!((delta(webhook, "secret_previous"), delta(webhook, "secret_current")), (2, 2), "{webhook} rotation progress");
    }
    assert_eq!(delta("orders", "bad_signature"), 4);
    assert_eq!(delta("stripe", "bad_signature"), 2);
    assert_eq!((delta("svix", "stale"), delta("svix", "bad_signature")), (2, 2));
    assert!(!after.contains("whsec_") && !after.contains(ORDERS_NEW) && !after.contains("msg_"), "no secret or delivery id in the scrape");
    drop(server);

    // Retirement: with the previous entries removed the old secrets stop authenticating at once, and a restart (a new instance
    // on the same job table) still converges a repeated delivery on the stored job.
    let server = h.start("node", service_config(false, 0)).await;
    let address = server.address.clone();
    let before = scrape(&address).await;
    let body = r#"{"order":11}"#;
    let sign = |lang: &str, secret: &str| vec![("x-hub-signature-256", external(lang, "hex", secret.as_bytes(), "", 0, body))];
    let (code, _) = raw(&address, "/hooks/orders", &sign("node", ORDERS_OLD), body).await;
    assert_eq!(code, 401, "the retired secret no longer authenticates");
    let (code, again) = raw(&address, "/hooks/orders", &sign("python", ORDERS_NEW), body).await;
    assert_eq!((code, again["id"].as_str()), (202, Some(jobs[0].as_str())), "a restarted instance converges on the stored job: {again}");
    let after = scrape(&address).await;
    assert_eq!(inbound(&after, "orders", "bad_signature"), inbound(&before, "orders", "bad_signature") + 1);
    assert_eq!(inbound(&after, "orders", "redelivered"), inbound(&before, "orders", "redelivered") + 1);
    assert_eq!(job_count(&h).await, jobs.len() as i64);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn mysql_outbound_dual_signature_and_delivery_counters() {
    live_guard();
    let h = harness().await;
    env(&h);
    let subscriber = subscriber().await;
    let url = format!("http://127.0.0.1:{}/hook", subscriber.port);
    for lang in ["node", "python"] {
        // Rotation window: one `v1,` entry per key, newest first. A subscriber on either secret verifies the delivery.
        let server = h.start(lang, service_config(true, subscriber.port)).await;
        let before = outbound(&scrape(&server.address).await, "delivered");
        let from = subscriber.seen.lock().unwrap().len();
        let id = h.enqueue_id(&server, SVC, "sendHook", json!({"url": url, "event": format!("rot-{lang}")}), &format!("rot-{lang}")).await;
        let status = settled(&h, &server, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang}: {status}");
        let hits = subscriber.seen.lock().unwrap()[from..].to_vec();
        assert_eq!(hits.len(), 1, "{lang}: {hits:?}");
        assert_eq!(verify_entries(&hits[0]), vec![(false, true), (true, false)], "{lang}: newest first, retired second");
        assert_eq!(outbound(&scrape(&server.address).await, "delivered"), before + 1, "{lang}: delivered counter");
        drop(server);

        // After retirement the sender signs once, and a refusing subscriber is counted as failed.
        let server = h.start(lang, service_config(false, subscriber.port)).await;
        let from = subscriber.seen.lock().unwrap().len();
        let id = h.enqueue_id(&server, SVC, "sendHook", json!({"url": url, "event": format!("ret-{lang}")}), &format!("ret-{lang}")).await;
        assert_eq!(settled(&h, &server, &id).await["run"]["state"], "SUCCEEDED", "{lang}");
        let hits = subscriber.seen.lock().unwrap()[from..].to_vec();
        assert_eq!(verify_entries(&hits[0]), vec![(false, true)], "{lang}: exactly one signature after retirement");
        let failed_before = outbound(&scrape(&server.address).await, "failed");
        subscriber.refuse.store(true, Ordering::SeqCst);
        let id = h.enqueue_id(&server, SVC, "sendHook", json!({"url": url, "event": format!("bad-{lang}")}), &format!("bad-{lang}")).await;
        assert_eq!(settled(&h, &server, &id).await["run"]["state"], "FAILED", "{lang}: a refusing subscriber fails the job");
        subscriber.refuse.store(false, Ordering::SeqCst);
        assert!(outbound(&scrape(&server.address).await, "failed") > failed_before, "{lang}: failed counter");
        drop(server);
    }
}
