//! SEC-02 tenant isolation of the surfaces that used to answer `WIRE.TENANT_UNSUPPORTED`: messages, objects, RAG, file mounts,
//! realtime subscriptions, operation streams, privacy, and the triggers (schedules, webhooks, outbox and message handlers). Real HTTP,
//! real PostgreSQL, an unprivileged runtime role: the row-level-security fence plus the tenant-bound owner string are the only things
//! separating the tenants, so every test below is an attack from one tenant (or from no tenant, or from a member who just left) on the
//! data of another.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
    tenancy::{TenancyConfig, TenancyRuntime},
    triggers::{MessageHandler, OutboxHandler, Schedule, ServicePrincipal, Signature, Triggers, Webhook},
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const SOURCE: &str = include_str!("fixtures/tenancy-surfaces.aip");
const WEBHOOK_SECRET: &[u8] = b"tenant-webhook-secret-0123456789";

struct SchemaCleanup(Vec<String>, String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let (schemas, role) = (self.0.clone(), self.1.clone());
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    for schema in schemas {
                        let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                    }
                    let _ = db.batch_execute(&format!("DROP ROLE IF EXISTS {role}")).await;
                }
            });
        });
        let _ = cleanup.join();
    }
}

/// A token is the subject of a bound principal; the actor comes from the principal table.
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

async fn post_as(addr: SocketAddr, token: &str, path: &str, fp: &str, body: Value, tenant: Option<&str>) -> Value {
    let (_, _, bytes) = http(addr, "POST", path, token, Some(fp), tenant, &[], body.to_string().as_bytes()).await;
    serde_json::from_slice(&bytes).unwrap_or_else(|e| panic!("{path}: {e}: {}", String::from_utf8_lossy(&bytes)))
}

/// One request, read to the end. Returns the status, the lower-cased head and the (de-chunked) body.
#[allow(clippy::too_many_arguments)]
async fn http(
    addr: SocketAddr,
    method: &str,
    path: &str,
    token: &str,
    fp: Option<&str>,
    tenant: Option<&str>,
    extra: &[(&str, String)],
    body: &[u8],
) -> (u16, String, Vec<u8>) {
    let mut head = format!("{method} {path} HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n");
    if !token.is_empty() {
        head.push_str(&format!("authorization: Bearer {token}\r\n"));
    }
    if let Some(fp) = fp {
        head.push_str(&format!("x-aip-contract: {fp}\r\n"));
    }
    if let Some(tenant) = tenant {
        head.push_str(&format!("x-aip-tenant: {tenant}\r\n"));
    }
    for (name, value) in extra {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str(&format!("content-length: {}\r\n\r\n", body.len()));
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(body).await.unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(15), stream.read_to_end(&mut out)).await.expect("a reply in time").unwrap();
    let split = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or_else(|| panic!("no head: {}", String::from_utf8_lossy(&out)));
    let head = String::from_utf8_lossy(&out[..split]).to_ascii_lowercase();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    let mut body = out[split + 4..].to_vec();
    if head.contains("transfer-encoding: chunked") {
        body = dechunk(&body);
    }
    (status, head, body)
}

fn dechunk(mut raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    loop {
        let Some(line_end) = raw.windows(2).position(|w| w == b"\r\n") else { return out };
        let size = usize::from_str_radix(std::str::from_utf8(&raw[..line_end]).unwrap().trim(), 16).unwrap_or(0);
        if size == 0 {
            return out;
        }
        out.extend_from_slice(&raw[line_end + 2..line_end + 2 + size]);
        raw = &raw[line_end + 2 + size + 2..];
    }
}

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    schema: String,
    infra: String,
    owner: spike_v2_read::OwnedConnection,
    fp: String,
    addr: SocketAddr,
    server: spike_v6_transport::server::Server,
    _cleanup: SchemaCleanup,
    _serial: tokio::sync::MutexGuard<'static, ()>,
}

fn declaration() -> TenancyConfig {
    serde_json::from_value(json!({
        "root": "Org",
        "membership": {"resource": "Membership", "actor": "user", "tenant": "org", "active": "active"},
        "scoped": {"Note": "org", "Tag": "org"},
        "global": []
    }))
    .unwrap()
}

/// What a test configures: the infrastructure the surface under test needs, and a plain deployment for the negative cases.
struct Setup {
    tenancy: bool,
    configure: Box<dyn FnOnce(&mut Infrastructure, &str) + Send>,
}

impl Setup {
    fn with(configure: impl FnOnce(&mut Infrastructure, &str) + Send + 'static) -> Self {
        Self { tenancy: true, configure: Box::new(configure) }
    }
}

async fn start(setup: Setup) -> std::io::Result<Fixture> {
    let guard = SERIAL.lock().await;
    let schema = format!("aip_tsurf_{}", std::process::id());
    let role = format!("aip_tsurf_rt_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()], role.clone());
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let mut owner = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    owner
        .batch_execute(&format!(
            "CREATE SCHEMA IF NOT EXISTS {infra}; {audit}; {privacy}; \
             CREATE TABLE IF NOT EXISTS {infra}.aip_outbox_dispatch(outbox_id bigint NOT NULL, outbox_created_at timestamptz NOT NULL, run_id uuid NOT NULL, dispatched_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(outbox_id,outbox_created_at)); \
             INSERT INTO {schema}.\"user\"(id) VALUES (1),(2),(3),(4),(5); \
             INSERT INTO {schema}.org(id,name) VALUES (1,'alpha'),(2,'beta'); \
             INSERT INTO {schema}.membership(id,user_id,org_id,active) VALUES (1,1,1,true),(2,2,2,true),(3,3,1,true),(4,3,2,true),(5,4,1,false),(6,4,2,true); \
             INSERT INTO {schema}.note(id,org_id,owner_id,title,seq,closed) VALUES \
               (11,1,1,'shared',5,false),(12,1,1,'a-only',7,false),(21,2,2,'shared',100,false),(22,2,2,'b-secret',200,false), \
               (13,1,3,'u3-a',9,false),(23,2,3,'u3-b',10,false); \
             INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES \
               ('test','u1',1),('test','u2',2),('test','u3',3),('test','u4',4),('test','u5',5),('test','svc1',1),('test','svc2',2),('test','svc3',3)",
            audit = spike_v3_write::audit_ddl(&infra),
            privacy = spike_v6_transport::privacy::privacy_ddl(&infra),
        ))
        .await
        .unwrap();
    let model = declaration().validate(&facts).unwrap();
    model.enable(&mut owner, &schema, &infra).await.unwrap();
    owner.batch_execute(&format!("DROP ROLE IF EXISTS {role}")).await.ok();
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN; GRANT USAGE ON SCHEMA {schema} TO {role}; GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {schema} TO {role}; \
             GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA {schema} TO {role}; GRANT USAGE ON SCHEMA {infra} TO {role}; \
             GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {infra} TO {role}; GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA {infra} TO {role}"
        ))
        .await
        .unwrap();
    let server_url = aip_test_support::test_database_url!().replace("user=runner", &format!("user={role}"));
    let iat: i64 = owner.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let mut infrastructure = Infrastructure {
        tenancy: setup.tenancy.then(|| Arc::new(TenancyRuntime { model: model.clone(), schema: schema.clone() })),
        worker_launch: spike_v4_worker::WorkerLaunchConfig::default(),
        ..Infrastructure::default()
    };
    infrastructure.streams.recheck_interval = Duration::from_millis(200);
    infrastructure.realtime.poll_interval = Duration::from_millis(100);
    (setup.configure)(&mut infrastructure, &schema);
    let digest = spike_v1_fixture::digest(&facts);
    let server = listen_with_infrastructure(
        facts,
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        server_url,
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tenancy-surfaces").into() }),
        ServerOptions::default(),
        true,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema.clone(), digest).unwrap()),
        None,
        false,
        infrastructure,
    )
    .await?;
    let addr = server.address;
    Ok(Fixture { schema, infra, owner, fp, addr, server, _cleanup: cleanup, _serial: guard })
}

impl Fixture {
    async fn revoke(&self, user: i64, org: i64) {
        self.owner.batch_execute(&format!("UPDATE {}.membership SET active=false WHERE user_id={user} AND org_id={org}", self.schema)).await.unwrap();
    }
    async fn call(&self, token: &str, path: &str, body: Value, tenant: Option<&str>) -> Value {
        post_as(self.addr, token, path, &self.fp, body, tenant).await
    }
}

fn messaging(infrastructure: &mut Infrastructure, _: &str) {
    infrastructure.messaging = true;
    infrastructure.client_publish = true;
    infrastructure.client_consume = true;
}

// ----------------------------------------------------------------------------------------------------------------------------
// /messages/*
// ----------------------------------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn messages_published_in_one_tenant_are_invisible_to_every_other_tenant_and_to_no_tenant() {
    let f = start(Setup::with(messaging)).await.unwrap();
    let fr = &f;
    let enqueue = |tenant: &'static str, key: &'static str, order: i64| {
        let body = json!({"queue": "orders", "key": key, "payload": {"order": order}});
        async move { fr.call("u3", "/messages/enqueue", body, Some(tenant)).await }
    };
    // One principal, a member of both tenants, publishes under the same key in each: two messages, not one replayed.
    let (a, b) = (enqueue("1", "k1", 1).await, enqueue("2", "k1", 2).await);
    assert_eq!((a["ok"].clone(), b["ok"].clone()), (json!(true), json!(true)), "{a} {b}");
    assert_ne!(a["message"]["id"], b["message"]["id"], "the same key in another tenant is another message: {a} {b}");

    let claim = |tenant: Option<&'static str>| f.call("u3", "/messages/claim", json!({"queue": "orders", "worker": "w1", "leaseMs": 30000}), tenant);
    // A no-tenant caller and a stranger claim nothing of either tenant.
    let none = claim(None).await;
    assert_eq!(none["lease"], Value::Null, "no active tenant, no message: {none}");
    let stranger = f.call("u1", "/messages/claim", json!({"queue": "orders", "worker": "w1"}), Some("2")).await;
    assert_eq!(stranger["code"], "WIRE.TENANT_FORBIDDEN", "{stranger}");
    let dead_none = f.call("u3", "/messages/dead", json!({"queue": "orders"}), None).await;
    assert_eq!(dead_none["ok"], true, "{dead_none}");

    // Each tenant claims exactly its own message.
    let lease_a = claim(Some("1")).await;
    assert_eq!(lease_a["lease"]["payload"], json!({"order": 1}), "{lease_a}");
    let lease_b = claim(Some("2")).await;
    assert_eq!(lease_b["lease"]["payload"], json!({"order": 2}), "{lease_b}");
    // Nothing is left for either tenant, and no tenant sees the other's lease run out into its own queue.
    assert_eq!(claim(Some("1")).await["lease"], Value::Null);
    assert_eq!(claim(Some("2")).await["lease"], Value::Null);

    // Attack: settle tenant 1's lease from tenant 2, from no tenant, and from the same tenant after the member left.
    for tenant in [Some("2"), None] {
        let ack = f.call("u3", "/messages/ack", json!({"queue": "orders", "lease": lease_a["lease"]}), tenant).await;
        assert_eq!(ack["acknowledged"], false, "{tenant:?}: a foreign lease settles nothing: {ack}");
        let nack = f.call("u3", "/messages/nack", json!({"queue": "orders", "lease": lease_a["lease"]}), tenant).await;
        assert_eq!(nack["released"], false, "{tenant:?}: {nack}");
    }
    let still_leased: String =
        f.owner.query_one(&format!("SELECT state FROM {}.aip_messages WHERE payload->>'order' = '1'", f.schema), &[]).await.unwrap().get(0);
    assert_eq!(still_leased, "CLAIMED", "the foreign settle attempts left the message alone");
    assert_eq!(f.call("u3", "/messages/ack", json!({"queue": "orders", "lease": lease_a["lease"]}), Some("1")).await["acknowledged"], true);

    // Redrive and the dead-letter list are per tenant too.
    let nacked = f.call("u3", "/messages/nack", json!({"queue": "orders", "lease": lease_b["lease"], "error": "x"}), Some("2")).await;
    assert_eq!(nacked["released"], true, "{nacked}");
    for tenant in [Some("1"), None] {
        let dead = f.call("u3", "/messages/dead", json!({"queue": "orders"}), tenant).await;
        assert_eq!(dead["ok"], true, "{dead}");
        assert_eq!(dead["messages"].as_array().map(Vec::len).unwrap_or(0) + dead["dead"].as_array().map(Vec::len).unwrap_or(0), 0, "{dead}");
    }

    // The member leaves tenant 2: the same call is refused, not answered empty, and nothing it left behind is reachable.
    f.revoke(3, 2).await;
    let gone = f.call("u3", "/messages/claim", json!({"queue": "orders", "worker": "w1"}), Some("2")).await;
    assert_eq!(gone["code"], "WIRE.TENANT_FORBIDDEN", "{gone}");
    f.server.shutdown().await.unwrap();
}

// ----------------------------------------------------------------------------------------------------------------------------
// triggers
// ----------------------------------------------------------------------------------------------------------------------------

fn principal(subject: &str, tenant: Option<&str>) -> ServicePrincipal {
    ServicePrincipal { issuer: "test".into(), subject: subject.into(), tenant: tenant.map(str::to_owned) }
}

fn schedule(name: &str, subject: &str, tenant: Option<&str>) -> Schedule {
    Schedule {
        name: name.into(),
        operation: "tick".into(),
        cron: spike_v6_transport::schedule::Cron::parse("* * * * *", "Asia/Seoul").unwrap(),
        input: json!({}),
        principal: principal(subject, tenant),
        misfire_grace: Duration::from_secs(120),
    }
}

/// The ids a handler's run saw, from the events its job published into the tenant it ran in.
async fn handler_events(f: &Fixture, token: &str, tenant: &str) -> Vec<(String, Vec<i64>)> {
    let page = f.call(token, "/events/read", json!({"stream": "documentReady", "after": "0", "limit": 100}), Some(tenant)).await;
    let mut seen: Vec<(String, Vec<i64>)> = page["events"]
        .as_array()
        .unwrap_or_else(|| panic!("{page}"))
        .iter()
        .map(|e| {
            let ids = e["payload"]["ids"].as_array().map(|a| a.iter().map(|v| v.as_i64().unwrap()).collect()).unwrap_or_default();
            let source = e["payload"]["source"].as_str().unwrap_or(if e["payload"]["order"].is_null() { "" } else { "message" });
            (source.to_owned(), ids)
        })
        .collect();
    seen.sort();
    seen
}

async fn wait_for_events(f: &Fixture, token: &str, tenant: &str, count: usize) -> Vec<(String, Vec<i64>)> {
    for _ in 0..150 {
        let seen = handler_events(f, token, tenant).await;
        if seen.len() >= count {
            return seen;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let jobs: Vec<String> = f
        .owner
        .query(&format!("SELECT row_to_json(j)::text FROM {}.aip_jobs j ORDER BY created_at", f.schema), &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    let first: Option<String> =
        f.owner.query_opt(&format!("SELECT id::text FROM {}.aip_jobs ORDER BY created_at LIMIT 1", f.schema), &[]).await.unwrap().map(|r| r.get(0));
    let detail = match first {
        Some(id) => f.call(token, "/jobs/status", json!({"id": id}), Some(tenant)).await.to_string(),
        None => String::new(),
    };
    panic!("no {count} event(s) for {token} in tenant {tenant}: {:?}; jobs: {jobs:?}; {detail}", handler_events(f, token, tenant).await);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_trigger_must_name_a_tenant_that_exists_in_the_deployments_own_terms() {
    let with = |triggers: Triggers| {
        move |infrastructure: &mut Infrastructure, _: &str| {
            infrastructure.triggers = Arc::new(triggers);
        }
    };
    // Tenancy configured: a trigger without a tenant, or with a malformed one, never starts.
    for tenant in [None, Some("abc"), Some("0"), Some("01"), Some("1;DROP")] {
        let triggers = Triggers { schedules: vec![schedule("s", "svc1", tenant)], ..Default::default() };
        let refused = start(Setup::with(with(triggers))).await.err();
        let message = refused.map(|e| e.to_string());
        assert!(message.as_deref().is_some_and(|m| m.contains("trigger")), "{tenant:?} must be refused at start: {message:?}");
    }
    // No tenancy: naming a tenant is a configuration error, not something to ignore.
    let triggers = Triggers { schedules: vec![schedule("s", "svc1", Some("1"))], ..Default::default() };
    let plain = Setup { tenancy: false, configure: Box::new(with(triggers)) };
    let message = start(plain).await.err().map(|e| e.to_string());
    assert!(message.as_deref().is_some_and(|m| m.contains("trigger")), "{message:?}");
    // The same tenant named twice for one outbox topic is a duplicate; two tenants for one topic are two routes.
    let handler =
        |tenant: &str| OutboxHandler { topic: "note.sealed".into(), operation: "onSealed".into(), principal: principal("svc3", Some(tenant)) };
    let duplicate = Triggers { outbox: vec![handler("1"), handler("1")], ..Default::default() };
    assert!(start(Setup::with(with(duplicate))).await.is_err());
    let routes = Triggers { outbox: vec![handler("1"), handler("2")], ..Default::default() };
    start(Setup::with(with(routes))).await.unwrap().server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schedule_runs_inside_its_tenant_and_only_while_the_service_principal_is_a_member() {
    let make = |subject: &'static str, tenant: &'static str| {
        move |infrastructure: &mut Infrastructure, _: &str| {
            infrastructure.triggers = Arc::new(Triggers { schedules: vec![schedule("tick", subject, Some(tenant))], ..Default::default() });
        }
    };
    // The membership is gone before the first firing: it fails closed and starts no job.
    let revoked_first = {
        let f = start(Setup::with(make("svc1", "1"))).await.unwrap();
        f.revoke(1, 1).await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        let jobs: i64 = f.owner.query_one(&format!("SELECT count(*) FROM {}.aip_jobs", f.schema), &[]).await.unwrap().get(0);
        f.server.shutdown().await.unwrap();
        jobs
    };
    assert_eq!(revoked_first, 0, "a schedule of a tenant its principal left starts nothing");

    // With a live membership the firing runs in tenant 1: it saw tenant 1's two notes and left its event in tenant 1 only.
    let f = start(Setup::with(make("svc1", "1"))).await.unwrap();
    let seen = wait_for_events(&f, "svc1", "1", 1).await;
    assert_eq!(seen[0], ("schedule".to_owned(), vec![11, 12, 13]), "{seen:?}");
    // The principal belongs to no other tenant, so no other tenant can even name its data.
    let foreign = f.call("svc1", "/events/read", json!({"stream": "documentReady", "after": "0", "limit": 100}), Some("2")).await;
    assert_eq!(foreign["code"], "WIRE.TENANT_FORBIDDEN", "{foreign}");
    let none = f.call("svc1", "/events/read", json!({"stream": "documentReady", "after": "0", "limit": 100}), None).await;
    assert_eq!(none["events"], json!([]), "{none}");
    // The run's owner carries the tenant: a member of both tenants cannot see the run from the other one.
    let owner: String = f.owner.query_one(&format!("SELECT owner FROM {}.aip_jobs ORDER BY created_at LIMIT 1", f.schema), &[]).await.unwrap().get(0);
    assert!(owner.contains("|tenant=1|actor=1"), "{owner}");
    f.server.shutdown().await.unwrap();
}

fn sign(body: &str) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(WEBHOOK_SECRET).unwrap();
    mac.update(body.as_bytes());
    format!("sha256={}", mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect::<String>())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_signed_webhook_runs_as_its_tenants_member_and_stops_when_the_membership_is_revoked() {
    let f = start(Setup::with(|infrastructure, _| {
        infrastructure.triggers = Arc::new(Triggers {
            webhooks: vec![Webhook {
                name: "notes".into(),
                path: "/hooks/notes".into(),
                operation: "onHook".into(),
                principal: principal("svc2", Some("2")),
                secret: WEBHOOK_SECRET.to_vec(),
                previous_secrets: vec![],
                signature: Signature::HmacSha256 { header: "x-hub-signature-256".into(), prefix: "sha256=".into(), base64: false },
                max_body_bytes: 4096,
            }],
            ..Default::default()
        });
    }))
    .await
    .unwrap();
    let deliver = |body: &'static str| {
        let addr = f.addr;
        async move {
            let (status, _, reply) =
                http(addr, "POST", "/hooks/notes", "", None, None, &[("x-hub-signature-256", sign(body))], body.as_bytes()).await;
            (status, serde_json::from_slice::<Value>(&reply).unwrap_or(Value::Null))
        }
    };
    let (status, accepted) = deliver(r#"{"n":1}"#).await;
    assert_eq!(status, 202, "{accepted}");
    let seen = wait_for_events(&f, "svc2", "2", 1).await;
    assert_eq!(seen[0], ("webhook".to_owned(), vec![21, 22, 23]), "the webhook's job read tenant 2 only: {seen:?}");
    assert_eq!(f.call("svc2", "/events/read", json!({"stream": "documentReady", "after": "0", "limit": 100}), None).await["events"], json!([]));

    f.revoke(2, 2).await;
    let (status, refused) = deliver(r#"{"n":2}"#).await;
    assert_ne!(status, 202, "a delivery for a tenant its principal left is not accepted: {refused}");
    let jobs: i64 = f.owner.query_one(&format!("SELECT count(*) FROM {}.aip_jobs", f.schema), &[]).await.unwrap().get(0);
    assert_eq!(jobs, 1, "the refused delivery created no job");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn outbox_rows_are_routed_to_the_handler_of_the_tenant_that_wrote_them() {
    let f = start(Setup::with(|infrastructure, _| {
        let handler =
            |tenant: &str| OutboxHandler { topic: "note.sealed".into(), operation: "onSealed".into(), principal: principal("svc3", Some(tenant)) };
        infrastructure.triggers = Arc::new(Triggers { outbox: vec![handler("1"), handler("2")], ..Default::default() });
    }))
    .await
    .unwrap();
    // Each tenant's member seals one of its own notes; the same actor-less definition would tell both handlers about both rows.
    let sealed_a = f.call("u1", "/apply", json!({"key": "s1", "request": {"apply": "Note.seal", "target": {"ids": [11]}}}), Some("1")).await;
    let sealed_b = f.call("u2", "/apply", json!({"key": "s2", "request": {"apply": "Note.seal", "target": {"ids": [21]}}}), Some("2")).await;
    assert_eq!((sealed_a["ok"].clone(), sealed_b["ok"].clone()), (json!(true), json!(true)), "{sealed_a} {sealed_b}");
    let a = wait_for_events(&f, "svc3", "1", 1).await;
    let b = wait_for_events(&f, "svc3", "2", 1).await;
    assert_eq!(a, vec![("outbox".to_owned(), vec![11, 12, 13])]);
    assert_eq!(b, vec![("outbox".to_owned(), vec![21, 22, 23])]);
    // Give a misrouting handler the time to act, then count: one run per tenant, none for the foreign row.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(handler_events(&f, "svc3", "1").await.len(), 1);
    assert_eq!(handler_events(&f, "svc3", "2").await.len(), 1);
    let dispatched: i64 = f.owner.query_one(&format!("SELECT count(*) FROM {}.aip_outbox_dispatch", f.infra), &[]).await.unwrap().get(0);
    assert_eq!(dispatched, 2, "each row is dispatched once, by its own tenant's handler");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_handler_consumes_only_its_tenants_messages_and_waits_out_a_revoked_membership() {
    let handlers = |infrastructure: &mut Infrastructure, _: &str| {
        messaging(infrastructure, "");
        let handler = |tenant: &str| MessageHandler {
            queue: "orders".into(),
            operation: "consumeOrder".into(),
            principal: principal("svc3", Some(tenant)),
            owner: None,
        };
        infrastructure.triggers = Arc::new(Triggers { messages: vec![handler("1"), handler("2")], ..Default::default() });
    };
    let f = start(Setup::with(handlers)).await.unwrap();
    // The service principal publishes into its own scope of each tenant, as its own jobs would.
    for (tenant, key, order) in [("1", "o1", 1), ("2", "o2", 2)] {
        let sent = f.call("svc3", "/messages/enqueue", json!({"queue": "orders", "key": key, "payload": {"order": order}}), Some(tenant)).await;
        assert_eq!(sent["ok"], true, "{sent}");
    }
    let a = wait_for_events(&f, "svc3", "1", 1).await;
    let b = wait_for_events(&f, "svc3", "2", 1).await;
    assert_eq!((a, b), (vec![("message".to_owned(), vec![11, 12, 13])], vec![("message".to_owned(), vec![21, 22, 23])]));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(handler_events(&f, "svc3", "1").await.len(), 1, "tenant 1's handler never took tenant 2's message");
    assert_eq!(handler_events(&f, "svc3", "2").await.len(), 1);
    // A message published in tenant 2 that arrives after the principal left it stays queued: the handler fails closed.
    let queued = f.call("svc3", "/messages/enqueue", json!({"queue": "orders", "key": "o3", "payload": {"order": 3}}), Some("2")).await;
    assert_eq!(queued["ok"], true, "{queued}");
    f.revoke(3, 2).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let waiting: i64 = f
        .owner
        .query_one(&format!("SELECT count(*) FROM {}.aip_messages WHERE payload->>'order' = '3' AND deliveries = 0", f.schema), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(waiting, 1, "the message of a tenant whose member left was not delivered to a job");
    f.server.shutdown().await.unwrap();
}
