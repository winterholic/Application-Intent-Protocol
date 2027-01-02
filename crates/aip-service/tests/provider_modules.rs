//! HTTP-09 / HTTP-10: the shipped notify and payment modules (`product/modules`) run unchanged as Node and Python job
//! extensions against synthetic loopback providers, real PostgreSQL and real workers. Row policies are the ownership
//! authorization; a lost reply goes through the JOB-07 operator settlement. Real providers are not claimed: see
//! `plan-docs/backend-capability/http09-10-provider-modules-impl-2026-12-26-claude.md`.
use aip_execution::integrations::{Broker, EndpointConfig, QueryConfig};
use aip_service::{Command, Effects, Jobs, SettleEffect};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::Sha256;
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::id_wire::IdWire;
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{DeploymentFence, ReadExtensions, ServerOptions, WorkerLang, listen_with_infrastructure},
    triggers::{ServicePrincipal, Signature, Triggers, Webhook},
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// `sqlgen::try_set_schema` is process-global, so the tests of this binary take turns.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_PROVIDER_MODULES_TEST_DATABASE";
const SECRET: &[u8] = b"test-webhook-secret-0123456789";
const APP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/provider-modules");
const MODULES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../product/modules");

/// Actor ids of the fixture: 1 alice (customer), 2 bob (customer), 3 svc (service), 4 staff.
fn actor(subject: &str) -> i64 {
    match subject {
        "alice" => 1,
        "bob" => 2,
        "svc" => 3,
        "staff" => 4,
        _ => 0,
    }
}

struct Cleanup {
    schema: String,
    infra: String,
    paths: Vec<PathBuf>,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        for schema in [&self.schema, &self.infra] {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        }
        for path in &self.paths {
            let _ = std::fs::remove_dir_all(path);
            let _ = std::fs::remove_file(path);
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
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: actor(token), issued_at: self.iat, min_iat: 0 };
            self.verify_durable(&grant).await?;
            Session::new_durable(grant, self.iat + 600)
        })
    }
    fn verify_durable<'a>(
        &'a self,
        g: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(DB).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&g.issuer, &g.subject, &g.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) { Ok(()) } else { Err(AuthError::BadSignature) }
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
    (status, serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap_or(Value::Null))
}

async fn post(addr: std::net::SocketAddr, who: &str, path: &str, fp: &str, body: Value) -> Value {
    raw(addr, path, &[("authorization", format!("Bearer {who}")), ("x-aip-contract", fp.into())], &body.to_string()).await.1
}

fn signed(body: &str) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(SECRET).unwrap();
    mac.update(body.as_bytes());
    format!("sha256={}", mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>())
}

#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    key: Option<String>,
    body: String,
}

#[derive(Clone)]
enum Mode {
    Ok,
    /// Reads the request and never answers; the broker times out and the outcome is unknown.
    Stall,
    Fixed(u16, String),
}

/// One synthetic provider for mail, SMS, push and payment. Sessions live in memory; the test decides what the provider says
/// about them.
struct Provider {
    modes: Mutex<HashMap<String, Mode>>,
    sessions: Mutex<HashMap<String, (i64, String, String)>>,
    seen: Mutex<Vec<Seen>>,
}
impl Provider {
    fn new() -> Arc<Self> {
        Arc::new(Self { modes: Mutex::new(HashMap::new()), sessions: Mutex::new(HashMap::new()), seen: Mutex::new(Vec::new()) })
    }
    fn mode(&self, path: &str, mode: Mode) {
        self.modes.lock().unwrap().insert(path.into(), mode);
    }
    fn session(&self, id: &str, state: &str, amount: i64, currency: &str) {
        self.sessions.lock().unwrap().insert(id.into(), (amount, currency.into(), state.into()));
    }
    fn count(&self, method: &str, path: &str) -> usize {
        self.seen.lock().unwrap().iter().filter(|s| s.method == method && s.path.split('?').next() == Some(path)).count()
    }
    fn all(&self, method: &str, path: &str) -> Vec<Seen> {
        self.seen.lock().unwrap().iter().filter(|s| s.method == method && s.path.split('?').next() == Some(path)).cloned().collect()
    }
}

async fn serve(listener: tokio::net::TcpListener, state: Arc<Provider>) {
    while let Ok((mut stream, _)) = listener.accept().await {
        let state = state.clone();
        tokio::spawn(async move {
            let mut request = Vec::new();
            let mut buffer = [0_u8; 4096];
            loop {
                let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buffer)).await else { return };
                if n == 0 {
                    return;
                }
                request.extend_from_slice(&buffer[..n]);
                let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                let head = String::from_utf8_lossy(&request[..end]).to_string();
                let lower = head.to_ascii_lowercase();
                let length: usize = lower.lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |v| v.trim().parse().unwrap_or(0));
                if request.len() < end + 4 + length {
                    continue;
                }
                let body = String::from_utf8_lossy(&request[end + 4..end + 4 + length]).to_string();
                let first = head.lines().next().unwrap_or_default().to_owned();
                let mut parts = first.split(' ');
                let (method, target) = (parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned());
                let key = lower.lines().find_map(|l| l.strip_prefix("idempotency-key:")).map(|v| v.trim().to_owned());
                let path = target.split('?').next().unwrap_or_default().to_owned();
                state.seen.lock().unwrap().push(Seen { method: method.clone(), path: target.clone(), key, body: body.clone() });
                let mode = state.modes.lock().unwrap().get(&path).cloned().unwrap_or(Mode::Ok);
                let (status, reply) = match mode {
                    Mode::Stall => {
                        tokio::time::sleep(Duration::from_secs(4)).await;
                        return;
                    }
                    Mode::Fixed(status, reply) => (status, reply),
                    Mode::Ok => match (method.as_str(), path.as_str()) {
                        ("POST", "/pay") => {
                            let n = state.sessions.lock().unwrap().len() + 1;
                            let id = format!("cs_{n}");
                            let parsed: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
                            state.sessions.lock().unwrap().insert(
                                id.clone(),
                                (parsed["amount"].as_i64().unwrap_or(0), parsed["currency"].as_str().unwrap_or("").into(), "open".into()),
                            );
                            (200, json!({"id":id,"url":format!("https://pay.example.test/{id}")}).to_string())
                        }
                        ("GET", "/status") => {
                            let id = target.split("id=").nth(1).unwrap_or_default().to_owned();
                            match state.sessions.lock().unwrap().get(&id) {
                                Some((amount, currency, st)) => (200, json!({"state":st,"amount":amount,"currency":currency}).to_string()),
                                None => (404, json!({"error":"no such session"}).to_string()),
                            }
                        }
                        ("POST", "/refund") => (200, json!({"state":"refunded"}).to_string()),
                        _ => (200, json!({"id":"msg_1"}).to_string()),
                    },
                };
                let _ = stream
                    .write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{reply}",
                            reply.len()
                        )
                        .as_bytes(),
                    )
                    .await;
                return;
            }
        });
    }
}

fn endpoint(name: &str, address: std::net::SocketAddr, path: &str, method: &str, query: Option<Vec<String>>) -> EndpointConfig {
    EndpointConfig {
        name: name.into(),
        url: format!("http://{address}{path}"),
        method: method.into(),
        timeout: Duration::from_secs(1),
        max_request_bytes: 8192,
        max_response_bytes: 8192,
        secret_header: None,
        resolved: vec![address],
        allow_loopback: true,
        allow_private_networks: false,
        circuit_breaker: None,
        oauth: None,
        query: query.map(|allowed| QueryConfig { allowed, secret: None }),
    }
}

/// Copies the shipped modules next to the app, the way an application adopts them.
fn extension_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("lib")).unwrap();
    for file in ["app.mjs", "app.py"] {
        std::fs::copy(Path::new(APP).join(file), dir.join(file)).unwrap();
    }
    for (folder, file) in [("notify", "aip-notify.mjs"), ("notify", "aip_notify.py"), ("payment", "aip-payment.mjs"), ("payment", "aip_payment.py")] {
        std::fs::copy(Path::new(MODULES).join(folder).join(file), dir.join("lib").join(file)).unwrap();
    }
    dir
}

struct World {
    schema: String,
    fp: String,
    addr: std::net::SocketAddr,
    provider: Arc<Provider>,
    config: PathBuf,
    db: spike_v2_read::OwnedConnection,
    server: spike_v6_transport::server::Server,
    task: tokio::task::JoinHandle<()>,
}

impl World {
    async fn job(&self, who: &str, op: &str, input: Value, key: &str) -> Value {
        let queued = post(self.addr, who, "/jobs/enqueue", &self.fp, json!({"operation":op,"input":input,"key":key,"delayMs":0})).await;
        let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
        self.settled(who, &id).await
    }
    async fn settled(&self, who: &str, id: &str) -> Value {
        for _ in 0..400 {
            let status = post(self.addr, who, "/jobs/status", &self.fp, json!({"id":id})).await;
            if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("job did not settle");
    }
    async fn order(&self, id: i64) -> (String, Option<String>) {
        let row = self.db.query_one(&format!("SELECT state,session_id FROM {}.\"order\" WHERE id=$1", self.schema), &[&id]).await.unwrap();
        (row.get(0), row.get(1))
    }
    async fn stop(self) {
        self.server.shutdown().await.unwrap();
        self.task.abort();
    }
}

fn state_of(status: &Value) -> (Option<&str>, Option<&str>) {
    (status["run"]["state"].as_str(), status["run"]["error"].as_str())
}

async fn world(lang: WorkerLang, tag: &str, mail: Option<(std::net::SocketAddr, &str)>) -> (World, Cleanup) {
    let schema = format!("aip_modules_{}", std::process::id());
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let dir = extension_dir(&format!("modimpl-{tag}"));
    let config = std::env::temp_dir().join(format!("{schema}.json"));
    let cleanup = Cleanup { schema: schema.clone(), infra: infra.clone(), paths: vec![dir.clone(), config.clone()] };
    spike_v2_read::sqlgen::try_set_schema(&schema).unwrap();
    let facts = load_str(include_str!("fixtures/provider-modules/app.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id,service,staff) VALUES(1,false,false),(2,false,false),(3,true,false),(4,false,true);
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','alice',1),('test','bob',2),('test','svc',3),('test','staff',4);
         INSERT INTO {schema}.contact_point(id,owner_id,channel,address,verified,opt_in) VALUES
           (101,1,'mail','alice@example.test',true,true),(102,1,'sms','+15550100',true,true),(103,1,'push','device-token-alice',true,true),
           (104,1,'mail','unverified@example.test',false,true),(105,1,'mail','optout@example.test',true,false),(106,2,'mail','bob@example.test',true,true);
         INSERT INTO {schema}.\"order\"(id,owner_id,amount_minor,currency,state) VALUES
           (201,1,5000,'USD','OPEN'),(202,1,7000,'USD','OPEN'),(203,2,900,'USD','OPEN'),(204,1,1200,'USD','OPEN')"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    // SAFETY: set before any other thread of this test binary reads it; the same value for every test.
    unsafe {
        std::env::set_var(DB_ENV, DB);
    }

    let provider = Provider::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let task = tokio::spawn(serve(listener, provider.clone()));
    let (mail_address, mail_path) = mail.unwrap_or((address, "/mail"));
    let broker = Broker::new(vec![
        endpoint("mail", mail_address, mail_path, "POST", None),
        endpoint("sms", address, "/sms", "POST", None),
        endpoint("push", address, "/push", "POST", None),
        endpoint("pay", address, "/pay", "POST", None),
        endpoint("pay_status", address, "/status", "GET", Some(vec!["id".into()])),
        endpoint("pay_refund", address, "/refund", "POST", None),
    ])
    .unwrap();
    let integration = |name: &str, path: &str, method: &str, extra: Value| {
        let mut value = json!({"name":name,"url":format!("http://{address}{path}"),"method":method,"timeout_ms":1000,"max_request_bytes":8192,
            "max_response_bytes":8192,"allow_loopback":true,"dns_refresh_seconds":0});
        value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        value
    };
    std::fs::write(
        &config,
        json!({"schema":schema,"database_url_env":DB_ENV,"migrate_database_url_env":DB_ENV,
            "auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "workers":{"directory":dir,"language":"node","integrations":[
                integration("mail","/mail","POST",json!({})),integration("sms","/sms","POST",json!({})),integration("push","/push","POST",json!({})),
                integration("pay","/pay","POST",json!({})),integration("pay_status","/status","GET",json!({"query_params":["id"]})),
                integration("pay_refund","/refund","POST",json!({}))]}})
        .to_string(),
    )
    .unwrap();
    let triggers = Arc::new(Triggers {
        schedules: vec![],
        webhooks: vec![Webhook {
            name: "pay".into(),
            path: "/hooks/pay".into(),
            operation: "callback".into(),
            principal: ServicePrincipal { issuer: "test".into(), subject: "svc".into(), tenant: None },
            secret: SECRET.to_vec(),
            previous_secrets: vec![],
            signature: Signature::HmacSha256 { header: "x-signature".into(), prefix: "sha256=".into(), base64: false },
            max_body_bytes: 4096,
        }],
        outbox: vec![],
        messages: vec![],
    });
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        DB.into(),
        Some(ReadExtensions { lang, dir: dir.clone() }),
        ServerOptions::default(),
        false,
        auth,
        Some(DeploymentFence::new(schema.clone(), digest).unwrap()),
        Some(Arc::new(broker)),
        false,
        Infrastructure { triggers, ..Default::default() },
    )
    .await
    .unwrap();
    let addr = server.address;
    (World { schema, fp, addr, provider, config, db, server, task }, cleanup)
}

async fn effects(config: &Path, command: Effects) -> Result<Value, Value> {
    aip_service::run(Command::Jobs { config: config.to_path_buf(), command: Jobs::Effects { command } }).await
}

fn applied(run: &str, key: &str, body: &str) -> SettleEffect {
    SettleEffect {
        run: run.into(),
        key: key.into(),
        outcome: Some("applied".into()),
        lookup: false,
        operator: "ops-alice".into(),
        reason: Some("provider dashboard shows the request".into()),
        status: Some(200),
        body: Some(body.into()),
        endpoint: None,
        effect_name: None,
        prefix: None,
    }
}

async fn run_notify(lang: WorkerLang) {
    let _turn = TURN.lock().await;
    let (w, _cleanup) = world(lang, "notify", None).await;
    let welcome = |contact: i64| json!({"contact":contact,"template":"welcome","vars":{"name":"Ada","code":"123456"},"key":"signup-1"});

    // Recipient, not address: the row decides where each channel goes.
    for (contact, path) in [(101, "/mail"), (102, "/sms"), (103, "/push")] {
        let status = w.job("alice", "notify", welcome(contact), &format!("n-{contact}")).await;
        assert_eq!(state_of(&status), (Some("SUCCEEDED"), None), "{lang:?} {contact}: {status}");
        let result = post(w.addr, "alice", "/jobs/result", &w.fp, json!({"id":status["run"]["id"]})).await;
        assert_eq!(result["output"]["accepted"], true, "{result}");
        let sent = w.provider.all("POST", path);
        assert_eq!(sent.len(), 1, "{lang:?} {path}");
        assert!(sent[0].key.as_deref().is_some_and(|k| k.len() == 64), "provider idempotency key present: {:?}", sent[0]);
        let body: Value = serde_json::from_str(&sent[0].body).unwrap();
        match path {
            "/mail" => {
                assert_eq!(body["To"][0]["Email"], "alice@example.test");
                assert_eq!(body["Subject"], "Welcome Ada");
                assert_eq!(body["Text"], "Hello Ada, your code is 123456");
            }
            "/sms" => assert_eq!((body["to"].as_str(), body["channel"].as_str()), (Some("+15550100"), Some("sms"))),
            _ => assert_eq!(body["to"], "device-token-alice"),
        }
    }
    // The same enqueue key is the same job: one provider request.
    let before = w.provider.count("POST", "/mail");
    let again = w.job("alice", "notify", welcome(101), "n-101").await;
    assert_eq!(state_of(&again), (Some("SUCCEEDED"), None));
    assert_eq!(w.provider.count("POST", "/mail"), before, "{lang:?}: a repeated enqueue sends nothing");

    // Attacks: nothing reaches a provider. A missing contact and another member's contact are the same answer.
    let sent_before = (w.provider.count("POST", "/mail"), w.provider.count("POST", "/sms"), w.provider.count("POST", "/push"));
    let mut refusals = Vec::new();
    let cases: Vec<(&str, Value, &str)> = vec![
        ("foreign contact", welcome(106), "NOTIFY_RECIPIENT_NOT_AUTHORIZED"),
        ("missing contact", welcome(9999), "NOTIFY_RECIPIENT_NOT_AUTHORIZED"),
        ("unverified", welcome(104), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"),
        ("opted out", welcome(105), "NOTIFY_RECIPIENT_NOT_ELIGIBLE"),
        ("unknown template", json!({"contact":101,"template":"nope","vars":{},"key":"k"}), "NOTIFY_UNKNOWN_TEMPLATE"),
        ("undeclared variable", json!({"contact":101,"template":"welcome","vars":{"name":"A","code":"1","extra":"x"},"key":"k"}), "NOTIFY_BAD_INPUT"),
        ("missing variable", json!({"contact":101,"template":"welcome","vars":{"name":"A"},"key":"k"}), "NOTIFY_BAD_INPUT"),
        (
            "header injection",
            json!({"contact":101,"template":"welcome","vars":{"name":"A\r\nBcc: evil@example.test","code":"1"},"key":"k"}),
            "NOTIFY_BAD_INPUT",
        ),
        ("oversized variable", json!({"contact":101,"template":"welcome","vars":{"name":"A".repeat(2500),"code":"1"},"key":"k"}), "NOTIFY_BAD_INPUT"),
    ];
    for (index, (label, input, _reason)) in cases.into_iter().enumerate() {
        let status = w.job("alice", "notify", input, &format!("attack-{index}")).await;
        assert_eq!(state_of(&status), (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")), "{lang:?} {label}: {status}");
        refusals.push(status.to_string());
    }
    assert_eq!(
        (w.provider.count("POST", "/mail"), w.provider.count("POST", "/sms"), w.provider.count("POST", "/push")),
        sent_before,
        "{lang:?}: no refused job reached a provider"
    );
    let shape = |text: &str| {
        let mut value: Value = serde_json::from_str(text).unwrap();
        value["run"]["id"] = Value::Null;
        value
    };
    assert!(!refusals[0].contains("bob@example.test"), "a foreign contact leaks nothing: {}", refusals[0]);
    assert_eq!(shape(&refusals[0]), shape(&refusals[1]), "foreign and missing contacts are indistinguishable to the caller");

    // The provider answers 500: a recorded outcome, not a silent success.
    w.provider.mode("/mail", Mode::Fixed(500, "{}".into()));
    let rejected = w.job("alice", "notify", welcome(101), "n-500").await;
    assert_eq!(state_of(&rejected), (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")), "{rejected}");

    // A lost reply: UNKNOWN, never resent; the operator settles it and the redrive replays the receipt.
    w.provider.mode("/mail", Mode::Stall);
    let unknown = w.job("alice", "notify", welcome(101), "n-unknown").await;
    assert_eq!(state_of(&unknown), (Some("FAILED"), Some("WIRE.EFFECT_UNKNOWN")), "{lang:?}: {unknown}");
    let id = unknown["run"]["id"].as_str().unwrap().to_owned();
    let listed = effects(&w.config, Effects::List { run: Some(id.clone()), limit: 5, lookup: false }).await.unwrap();
    let key = listed["effects"][0]["effectKey"].as_str().unwrap().to_owned();
    assert!(key.starts_with("http.mail:"), "{key}");
    let posts = w.provider.count("POST", "/mail");
    w.provider.mode("/mail", Mode::Ok);
    let refused = aip_service::run(Command::Jobs { config: w.config.clone(), command: Jobs::Retry { id: id.clone() } }).await.unwrap_err();
    assert_eq!(refused["code"], "WIRE.EFFECT_UNKNOWN", "an unsettled unknown effect is never resent: {refused}");
    assert_eq!(w.provider.count("POST", "/mail"), posts);
    effects(&w.config, Effects::Settle(applied(&id, &key, "{\"id\":\"msg_dashboard\"}"))).await.unwrap();
    aip_service::run(Command::Jobs { config: w.config.clone(), command: Jobs::Retry { id: id.clone() } }).await.unwrap();
    let done = w.settled("alice", &id).await;
    assert_eq!(state_of(&done), (Some("SUCCEEDED"), None), "{lang:?}: {done}");
    assert_eq!(w.provider.count("POST", "/mail"), posts, "{lang:?}: settlement and redrive sent nothing");
    w.stop().await;
}

async fn run_payment(lang: WorkerLang) {
    let _turn = TURN.lock().await;
    let (w, _cleanup) = world(lang, "payment", None).await;
    let order = |id: i64| json!({"order":id});

    // Checkout: money comes from the row. Bob cannot start a payment for alice's order; a missing order is the same answer.
    for (who, id) in [("bob", 201), ("bob", 9999)] {
        let denied = w.job(who, "checkout", order(id), &format!("co-{who}-{id}")).await;
        assert_eq!(state_of(&denied), (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")), "{denied}");
    }
    assert_eq!(w.provider.count("POST", "/pay"), 0);
    let first = w.job("alice", "checkout", order(201), "checkout-201").await;
    assert_eq!(state_of(&first), (Some("SUCCEEDED"), None), "{lang:?}: {first}");
    let created = w.provider.all("POST", "/pay");
    assert_eq!(created.len(), 1);
    assert_eq!(serde_json::from_str::<Value>(&created[0].body).unwrap(), json!({"reference":"201","amount":5000,"currency":"USD"}));
    assert!(created[0].key.is_some());
    let (state, session) = w.order(201).await;
    assert_eq!((state.as_str(), session.as_deref()), ("PENDING", Some("cs_1")));
    // Starting it again (another job key) does not create a second provider session.
    let second = w.job("alice", "checkout", order(201), "checkout-201-again").await;
    assert_eq!(state_of(&second), (Some("SUCCEEDED"), None), "{second}");
    assert_eq!(w.provider.count("POST", "/pay"), 1, "{lang:?}: a pending order has exactly one provider session");

    // Callbacks: unsigned and forged ones never become jobs.
    let jobs_before: i64 = w.db.query_one(&format!("SELECT count(*) FROM {}.aip_jobs", w.schema), &[]).await.unwrap().get(0);
    let event = json!({"id":"evt_1","session":"cs_1"}).to_string();
    let (code, _) = raw(w.addr, "/hooks/pay", &[], &event).await;
    assert_eq!(code, 401);
    let (code, _) = raw(w.addr, "/hooks/pay", &[("x-signature", signed("{}"))], &event).await;
    assert_eq!(code, 401);
    let jobs_after: i64 = w.db.query_one(&format!("SELECT count(*) FROM {}.aip_jobs", w.schema), &[]).await.unwrap().get(0);
    assert_eq!(jobs_after, jobs_before, "{lang:?}: an unsigned or forged callback creates no job");
    // A signed callback is only a hint. The provider still says open: nothing is paid.
    let hook = |body: &str| {
        let headers = vec![("x-signature", signed(body))];
        let body = body.to_owned();
        let addr = w.addr;
        async move { raw(addr, "/hooks/pay", &headers, &body).await }
    };
    let (code, accepted) = hook(&event).await;
    assert_eq!(code, 202, "{accepted}");
    let open = w.settled("svc", accepted["id"].as_str().unwrap()).await;
    assert_eq!(state_of(&open), (Some("SUCCEEDED"), None), "{open}");
    assert_eq!(w.order(201).await.0, "PENDING", "{lang:?}: a callback alone does not pay an order the provider reports open");
    // The provider reports a different amount: refused, not paid.
    w.provider.session("cs_1", "paid", 4999, "USD");
    let mismatch_event = json!({"id":"evt_2","session":"cs_1"}).to_string();
    let (_, accepted) = hook(&mismatch_event).await;
    let mismatch = w.settled("svc", accepted["id"].as_str().unwrap()).await;
    assert_eq!(state_of(&mismatch), (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")), "{mismatch}");
    assert_eq!(w.order(201).await.0, "PENDING");
    // A callback naming a session nobody owns, and malformed bodies, do nothing.
    for (index, body) in
        [json!({"id":"evt_x","session":"cs_999"}).to_string(), "not json".to_owned(), json!({"id":"evt_y"}).to_string()].iter().enumerate()
    {
        let (_, accepted) = hook(body).await;
        let refused = w.settled("svc", accepted["id"].as_str().unwrap()).await;
        assert_eq!(state_of(&refused), (Some("FAILED"), Some("WIRE.EXTENSION_REJECTED")), "{index}: {refused}");
    }
    // The provider confirms: the order is paid by the service principal; a redelivery of the same event is the same job.
    w.provider.session("cs_1", "paid", 5000, "USD");
    let paid_event = json!({"id":"evt_3","session":"cs_1"}).to_string();
    let (_, accepted) = hook(&paid_event).await;
    let confirmed = w.settled("svc", accepted["id"].as_str().unwrap()).await;
    assert_eq!(state_of(&confirmed), (Some("SUCCEEDED"), None), "{confirmed}");
    assert_eq!(w.order(201).await.0, "PAID");
    let (code, replay) = hook(&paid_event).await;
    assert_eq!((code, replay["id"].as_str()), (202, accepted["id"].as_str()), "a repeated delivery is the same job");

    // The customer cannot mark an order paid through the module: reconcile as alice is refused by the transition.
    w.job("alice", "checkout", order(202), "checkout-202").await;
    w.provider.session("cs_2", "paid", 7000, "USD");
    let forged = w.job("alice", "reconcile", order(202), "reconcile-alice").await;
    assert_eq!(state_of(&forged).0, Some("FAILED"), "{lang:?}: {forged}");
    assert_eq!(w.order(202).await.0, "PENDING", "{lang:?}: alice cannot pay her own order");
    let reconciled = w.job("svc", "reconcile", order(202), "reconcile-svc").await;
    assert_eq!(state_of(&reconciled), (Some("SUCCEEDED"), None), "{reconciled}");
    assert_eq!(w.order(202).await.0, "PAID", "{lang:?}: the service principal settles a lost callback");

    // Refund: authorization before provider traffic. Alice is refused and no provider request goes out.
    let denied = w.job("alice", "refund", order(201), "refund-201-alice").await;
    assert_eq!(state_of(&denied).0, Some("FAILED"), "{denied}");
    assert_eq!(w.provider.count("POST", "/refund"), 0);
    assert_eq!(w.order(201).await.0, "PAID");
    let refunded = w.job("staff", "refund", order(201), "refund-201").await;
    assert_eq!(state_of(&refunded), (Some("SUCCEEDED"), None), "{lang:?}: {refunded}");
    assert_eq!(w.order(201).await.0, "REFUNDED");
    let sent = w.provider.all("POST", "/refund");
    assert_eq!(sent.len(), 1);
    assert_eq!(serde_json::from_str::<Value>(&sent[0].body).unwrap(), json!({"session":"cs_1","amount":5000,"currency":"USD","reference":"201"}));
    let repeat = w.job("staff", "refund", order(201), "refund-201-again").await;
    assert_eq!(state_of(&repeat), (Some("SUCCEEDED"), None));
    assert_eq!(w.provider.count("POST", "/refund"), 1, "{lang:?}: a refunded order is never refunded twice");
    // A provider that answers "pending" leaves the order REFUND_PENDING; the retry finishes it.
    w.provider.mode("/refund", Mode::Fixed(200, json!({"state":"pending"}).to_string()));
    let pending = w.job("staff", "refund", order(202), "refund-202").await;
    assert_eq!(state_of(&pending), (Some("SUCCEEDED"), None), "{pending}");
    assert_eq!(w.order(202).await.0, "REFUND_PENDING");
    w.provider.mode("/refund", Mode::Ok);
    let finished = w.job("staff", "refund", order(202), "refund-202-second").await;
    assert_eq!(state_of(&finished), (Some("SUCCEEDED"), None), "{finished}");
    assert_eq!(w.order(202).await.0, "REFUNDED");

    // Unknown outcome of a checkout: the order stays OPEN, the job fails UNKNOWN, the operator settles, the redrive completes.
    w.provider.mode("/pay", Mode::Stall);
    let unknown = w.job("alice", "checkout", order(204), "checkout-204").await;
    assert_eq!(state_of(&unknown), (Some("FAILED"), Some("WIRE.EFFECT_UNKNOWN")), "{lang:?}: {unknown}");
    assert_eq!(w.order(204).await.0, "OPEN");
    let id = unknown["run"]["id"].as_str().unwrap().to_owned();
    let key = effects(&w.config, Effects::List { run: Some(id.clone()), limit: 5, lookup: false }).await.unwrap()["effects"][0]["effectKey"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(key, "http.pay:".to_owned() + key.trim_start_matches("http.pay:"));
    let posts = w.provider.count("POST", "/pay");
    w.provider.mode("/pay", Mode::Ok);
    effects(&w.config, Effects::Settle(applied(&id, &key, "{\"id\":\"cs_manual\",\"url\":\"https://pay.example.test/cs_manual\"}"))).await.unwrap();
    aip_service::run(Command::Jobs { config: w.config.clone(), command: Jobs::Retry { id: id.clone() } }).await.unwrap();
    let done = w.settled("alice", &id).await;
    assert_eq!(state_of(&done), (Some("SUCCEEDED"), None), "{lang:?}: {done}");
    assert_eq!(w.provider.count("POST", "/pay"), posts, "settlement and redrive create no second session");
    let (state, session) = w.order(204).await;
    assert_eq!((state.as_str(), session.as_deref()), ("PENDING", Some("cs_manual")));
    w.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notify_module_authorizes_recipients_and_settles_lost_replies_node() {
    run_notify(WorkerLang::Node).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notify_module_authorizes_recipients_and_settles_lost_replies_python() {
    run_notify(WorkerLang::Python).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn payment_module_checkout_callback_refund_and_unknown_outcome_node() {
    run_payment(WorkerLang::Node).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn payment_module_checkout_callback_refund_and_unknown_outcome_python() {
    run_payment(WorkerLang::Python).await;
}

/// Mail through a real Mailpit SMTP sink. Runs when `AIP_MAILPIT_URL` (for example `http://127.0.0.1:8025`) is set; CI sets it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notify_module_mail_lands_in_mailpit() {
    let _turn = TURN.lock().await;
    let Ok(url) = std::env::var("AIP_MAILPIT_URL") else {
        eprintln!("AIP_MAILPIT_URL is not set: Mailpit proof skipped");
        return;
    };
    let address: std::net::SocketAddr = url.trim_start_matches("http://").trim_end_matches('/').parse().unwrap();
    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let (w, _cleanup) = world(lang, "mailpit", Some((address, "/api/v1/send"))).await;
        let marker = format!("{lang:?}-{}", std::process::id());
        let status = w
            .job("alice", "notify", json!({"contact":101,"template":"welcome","vars":{"name":marker,"code":"424242"},"key":"mailpit"}), "mailpit-1")
            .await;
        assert_eq!(state_of(&status), (Some("SUCCEEDED"), None), "{lang:?}: {status}");
        let mut found = None;
        for _ in 0..40 {
            let mut stream = TcpStream::connect(address).await.unwrap();
            stream.write_all(b"GET /api/v1/messages HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n").await.unwrap();
            let mut out = Vec::new();
            stream.read_to_end(&mut out).await.unwrap();
            let text = String::from_utf8_lossy(&out).to_string();
            let body: Value = serde_json::from_str(
                text.split_once("\r\n\r\n").unwrap().1.trim_start_matches(|c: char| !c.is_ascii_whitespace() && c != '{').trim(),
            )
            .unwrap_or(Value::Null);
            found = body["messages"].as_array().and_then(|m| m.iter().find(|m| m["Subject"].as_str() == Some(&format!("Welcome {marker}"))).cloned());
            if found.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        let message = found.unwrap_or_else(|| panic!("{lang:?}: the message did not reach Mailpit"));
        assert_eq!(message["To"][0]["Address"], "alice@example.test");
        assert_eq!(message["From"]["Address"], "noreply@example.test");
        w.stop().await;
    }
}
