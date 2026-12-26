//! HTTP-12 inbound webhook operations: secret rotation with a keyring, signatures produced by independent Node and Python
//! implementations, replay across a rotation, and the counters an operator watches.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
    triggers::{ServicePrincipal, Signature, Triggers, Webhook},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const OLD: &str = "orders-old-secret-0123456789";
const NEW: &str = "orders-new-secret-0123456789";
// Standard Webhooks secrets are `whsec_` + base64 of the key bytes.
const SVIX_OLD: &str = "whsec_b2xkLXN2aXgtc2VjcmV0LTAxMjM0NTY3ODk=";
const SVIX_NEW: &str = "whsec_bmV3LXN2aXgtc2VjcmV0LTAxMjM0NTY3ODk=";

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

async fn raw(addr: std::net::SocketAddr, path: &str, headers: &[(&str, String)], body: &str) -> (u16, Value) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    stream
        .write_all(format!("POST {path} HTTP/1.1\r\nhost: localhost\r\n{extra}content-length: {}\r\n\r\n{body}", body.len()).as_bytes())
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    let text = String::from_utf8(out).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap())
}

async fn status(addr: std::net::SocketAddr, token: &str, fp: &str, id: &str) -> Value {
    for _ in 0..200 {
        let (_, body) =
            raw(addr, "/jobs/status", &[("authorization", format!("Bearer {token}")), ("x-aip-contract", fp.into())], &json!({"id":id}).to_string())
                .await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&body["run"]["state"].as_str().unwrap_or("")) {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

/// Signs with an implementation that shares no code with the service: the stdlib of the named language.
fn external(lang: &str, scheme: &str, secret: &[u8], id: &str, timestamp: u64, body: &str) -> String {
    use std::process::Command;
    let key = secret.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let output = match (lang, scheme) {
        ("node", "hex") => Command::new("node")
            .args(["-e", "const c=require('crypto');process.stdout.write('sha256='+c.createHmac('sha256',Buffer.from(process.argv[1],'hex')).update(process.argv[2]).digest('hex'))", &key, body])
            .output(),
        ("node", _) => Command::new("node")
            .args(["-e", "const c=require('crypto');const[k,i,t,b]=process.argv.slice(1);process.stdout.write('v1,'+c.createHmac('sha256',Buffer.from(k,'hex')).update(i+'.'+t+'.'+b).digest('base64'))", &key, id, &timestamp.to_string(), body])
            .output(),
        (_, "hex") => Command::new("python3")
            .args(["-I", "-c", "import hmac,hashlib,sys;sys.stdout.write('sha256='+hmac.new(bytes.fromhex(sys.argv[1]),sys.argv[2].encode(),hashlib.sha256).hexdigest())", &key, body])
            .output(),
        _ => Command::new("python3")
            .args(["-I", "-c", "import hmac,hashlib,sys,base64;k,i,t,b=sys.argv[1:];sys.stdout.write('v1,'+base64.b64encode(hmac.new(bytes.fromhex(k),(i+'.'+t+'.'+b).encode(),hashlib.sha256).digest()).decode())", &key, id, &timestamp.to_string(), body])
            .output(),
    }
    .expect("signer runs");
    assert!(output.status.success(), "{lang} signer: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).expect("utf-8")
}

fn svix_key(secret: &str) -> Vec<u8> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    STANDARD.decode(secret.strip_prefix("whsec_").expect("prefix")).expect("base64")
}

async fn scrape(addr: std::net::SocketAddr) -> String {
    let mut stream = TcpStream::connect(addr).await.expect("connect");
    stream.write_all(b"GET /metrics HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer scrape-token\r\n\r\n").await.expect("send");
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).to_string()
}

fn inbound(text: &str, webhook: &str, outcome: &str) -> u64 {
    let needle = format!("aip_webhook_inbound_total{{webhook=\"{webhook}\",outcome=\"{outcome}\"}} ");
    text.lines().find_map(|line| line.strip_prefix(&needle)).and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inbound_secret_rotation_interop_replay_and_counters() {
    let schema = format!("aip_webhook_rot_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/triggers.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','svc-hooks',1)"
    ))
    .await
    .unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.\"order\"(id,member_id,paid) VALUES(11,1,false),(12,1,false),(13,1,false),(14,1,false),(15,1,false)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let principal = || ServicePrincipal { issuer: "test".into(), subject: "svc-hooks".into(), tenant: None };
    let triggers = |previous: bool| {
        Arc::new(Triggers {
            schedules: vec![],
            webhooks: vec![
                Webhook {
                    name: "orders".into(),
                    path: "/hooks/orders".into(),
                    operation: "receive".into(),
                    principal: principal(),
                    secret: NEW.as_bytes().to_vec(),
                    previous_secrets: if previous { vec![OLD.as_bytes().to_vec()] } else { vec![] },
                    signature: Signature::HmacSha256 { header: "x-hub-signature-256".into(), prefix: "sha256=".into(), base64: false },
                    max_body_bytes: 4096,
                },
                Webhook {
                    name: "svix".into(),
                    path: "/hooks/svix".into(),
                    operation: "receive".into(),
                    principal: principal(),
                    secret: svix_key(SVIX_NEW),
                    previous_secrets: if previous { vec![svix_key(SVIX_OLD)] } else { vec![] },
                    signature: Signature::StandardWebhooks { tolerance: Duration::from_secs(300) },
                    max_body_bytes: 4096,
                },
            ],
            outbox: vec![],
            messages: vec![],
        })
    };
    let start = |previous: bool| {
        listen_with_infrastructure(
            facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-data").into() }),
            ServerOptions::default(),
            false,
            auth.clone(),
            Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
            None,
            false,
            Infrastructure { triggers: triggers(previous), metrics_token: Some("scrape-token".into()), ..Default::default() },
        )
    };

    let server = start(true).await.unwrap();
    let addr = server.address;
    let baseline = scrape(addr).await;
    let (mut accepted, mut redelivered) = (0, 0);
    let mut jobs = Vec::new();
    for (index, lang) in ["node", "python"].into_iter().enumerate() {
        let order = 11 + index as u64;
        let body = format!(r#"{{"order":{order}}}"#);
        let generic = |secret: &str| {
            vec![("x-hub-signature-256", external(lang, "hex", secret.as_bytes(), "", 0, &body)), ("content-type", "application/json".into())]
        };

        // A delivery signed with the retired secret is accepted while the keyring holds it.
        let (code, first) = raw(addr, "/hooks/orders", &generic(OLD), &body).await;
        assert_eq!(code, 202, "{lang}: {first}");
        accepted += 1;
        // The provider switches to the new secret and retries the same delivery: same job, not a second one.
        let (code, retried) = raw(addr, "/hooks/orders", &generic(NEW), &body).await;
        assert_eq!((code, &retried["id"]), (202, &first["id"]), "{lang}: {retried}");
        redelivered += 1;
        jobs.push(first["id"].as_str().unwrap().to_string());
        // A secret that is neither, and a valid signature over another body, are refused before the job store.
        let (code, _) = raw(addr, "/hooks/orders", &generic("orders-other-secret-0123456789"), &body).await;
        assert_eq!(code, 401, "{lang}");
        let (code, _) = raw(addr, "/hooks/orders", &generic(OLD), r#"{"order":15}"#).await;
        assert_eq!(code, 401, "{lang}: signature of another body");

        // Standard Webhooks: old only, both listed (the provider's own rotation window), a stale timestamp, an unknown secret.
        let id = format!("msg_{lang}_1");
        let svix_body = format!(r#"{{"order":{}}}"#, 13 + index);
        let signed_with = |secret: &str, id: &str, timestamp: u64| external(lang, "std", &svix_key(secret), id, timestamp, &svix_body);
        let headers = |id: &str, timestamp: u64, signature: String| {
            vec![("webhook-id", id.to_string()), ("webhook-timestamp", timestamp.to_string()), ("webhook-signature", signature)]
        };
        let t = now();
        let (code, svix_first) = raw(addr, "/hooks/svix", &headers(&id, t, signed_with(SVIX_OLD, &id, t)), &svix_body).await;
        assert_eq!(code, 202, "{lang}: {svix_first}");
        accepted += 1;
        let both = format!("{} {}", signed_with(SVIX_OLD, &id, t), signed_with(SVIX_NEW, &id, t));
        let (code, svix_again) = raw(addr, "/hooks/svix", &headers(&id, t, both), &svix_body).await;
        assert_eq!((code, &svix_again["id"]), (202, &svix_first["id"]), "{lang}: dedupes on the delivery id across secrets");
        redelivered += 1;
        let other = format!("msg_{lang}_2");
        let (code, stale) = raw(addr, "/hooks/svix", &headers(&other, t - 1000, signed_with(SVIX_NEW, &other, t - 1000)), &svix_body).await;
        assert_eq!((code, stale["code"].as_str()), (401, Some("WIRE.SIGNATURE_EXPIRED")), "{lang}");
        let (code, unknown) =
            raw(addr, "/hooks/svix", &headers(&other, t, signed_with("whsec_dW5rbm93bi1zdml4LXNlY3JldC0wMTIzNDU2Nzg5", &other, t)), &svix_body).await;
        assert_eq!((code, unknown["code"].as_str()), (401, Some("WIRE.SIGNATURE_INVALID")), "{lang}");
        jobs.push(svix_first["id"].as_str().unwrap().to_string());
    }
    for id in &jobs {
        let settled = status(addr, "svc-hooks", &fp, id).await;
        assert_eq!(settled["run"]["state"], "SUCCEEDED", "{settled}");
    }
    let after = scrape(addr).await;
    let delta = |webhook: &str, outcome: &str| inbound(&after, webhook, outcome) - inbound(&baseline, webhook, outcome);
    // A first delivery and a repeat of one the store already holds are counted apart, whatever secret signed them.
    assert_eq!(delta("orders", "accepted") + delta("svix", "accepted"), accepted);
    assert_eq!(delta("orders", "redelivered") + delta("svix", "redelivered"), redelivered);
    assert_eq!((accepted, redelivered), (4, 4));
    assert_eq!((delta("orders", "secret_previous"), delta("orders", "secret_current")), (2, 2), "orders rotation progress");
    assert_eq!((delta("svix", "secret_previous"), delta("svix", "secret_current")), (2, 2), "svix rotation progress");
    assert_eq!(delta("orders", "bad_signature"), 4);
    assert_eq!((delta("svix", "stale"), delta("svix", "bad_signature")), (2, 2));
    assert!(!after.contains("whsec_") && !after.contains(NEW) && !after.contains("msg_"), "no secret or delivery id in the scrape");
    server.shutdown().await.unwrap();

    // Retirement: with the previous entries removed the old secrets stop authenticating at once.
    let server = start(false).await.unwrap();
    let addr = server.address;
    let before = scrape(addr).await;
    let body = r#"{"order":15}"#;
    let (code, _) = raw(addr, "/hooks/orders", &[("x-hub-signature-256", external("node", "hex", OLD.as_bytes(), "", 0, body))], body).await;
    assert_eq!(code, 401);
    let (code, _) = raw(addr, "/hooks/orders", &[("x-hub-signature-256", external("python", "hex", NEW.as_bytes(), "", 0, body))], body).await;
    assert_eq!(code, 202);
    let after = scrape(addr).await;
    assert_eq!(inbound(&after, "orders", "bad_signature"), inbound(&before, "orders", "bad_signature") + 1);
    server.shutdown().await.unwrap();
}
