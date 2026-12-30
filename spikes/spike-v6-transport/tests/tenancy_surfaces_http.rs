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
type Configure = Box<dyn FnOnce(&mut Infrastructure, &str) + Send>;

struct Setup {
    tenancy: bool,
    configure: Configure,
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
             GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {infra} TO {role}; GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA {infra} TO {role}; \
             GRANT EXECUTE ON FUNCTION {infra}.aip_privacy_erase_consent(bigint,bigint), {infra}.aip_privacy_redact_audit(bigint,bigint,text,text[],text[]) TO {role}"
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
        true,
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
    // A message in tenant 2's scope that is there after the principal left tenant 2 stays queued: the handler fails closed. It is
    // written straight into the store after the revocation, so no handler can have taken it before the membership was gone.
    f.revoke(3, 2).await;
    {
        use aip_execution::messages::{MessageStore, NewMessage};
        let owner = format!("{}|tenant=2|actor=3", spike_v1_fixture::digest(&json!(["test", "svc3", 3, 0])));
        let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let message = NewMessage {
            owner,
            queue: "orders".into(),
            key: "o3".into(),
            payload: json!({"order": 3}),
            max_deliveries: 3,
            ttl_ms: 600_000,
            delay_ms: 0,
        };
        MessageStore::new(&f.schema).unwrap().enqueue(&*db, message).await.unwrap();
    }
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

// ----------------------------------------------------------------------------------------------------------------------------
// realtime and operation streams
// ----------------------------------------------------------------------------------------------------------------------------

/// An open event stream and the frames read from it.
struct Frames {
    reader: tokio::io::BufReader<TcpStream>,
}

impl Frames {
    /// `Err` is the JSON refusal of a request the server answered without opening a stream.
    async fn open(addr: SocketAddr, path: &str, token: &str, fp: Option<&str>, tenant: Option<&str>, body: Value) -> Result<Self, Value> {
        use tokio::io::AsyncBufReadExt;
        let mut socket = TcpStream::connect(addr).await.unwrap();
        let body = body.to_string();
        let mut head = format!("POST {path} HTTP/1.1\r\nhost: {addr}\r\nauthorization: Bearer {token}\r\naccept: text/event-stream\r\ncontent-type: application/json\r\n");
        if let Some(fp) = fp {
            head.push_str(&format!("x-aip-contract: {fp}\r\n"));
        }
        if let Some(tenant) = tenant {
            head.push_str(&format!("x-aip-tenant: {tenant}\r\n"));
        }
        head.push_str(&format!("content-length: {}\r\n\r\n{body}", body.len()));
        socket.write_all(head.as_bytes()).await.unwrap();
        let mut reader = tokio::io::BufReader::new(socket);
        let mut line = String::new();
        reader.read_line(&mut line).await.unwrap();
        let (mut streaming, mut length) = (false, None);
        loop {
            line.clear();
            reader.read_line(&mut line).await.unwrap();
            if line == "\r\n" {
                break;
            }
            let lower = line.to_ascii_lowercase();
            streaming |= lower.starts_with("content-type: text/event-stream");
            if let Some(value) = lower.strip_prefix("content-length:") {
                length = value.trim().parse::<usize>().ok();
            }
        }
        if streaming {
            return Ok(Self { reader });
        }
        let mut body = vec![0u8; length.expect("a JSON refusal states its length")];
        reader.read_exact(&mut body).await.unwrap();
        Err(serde_json::from_slice(&body).unwrap())
    }

    /// The next `event`/`data` frame, `None` at the end of the stream or when nothing arrives in `within`.
    async fn next(&mut self, within: Duration) -> Option<(String, Value)> {
        use tokio::io::AsyncBufReadExt;
        let deadline = tokio::time::Instant::now() + within;
        let (mut event, mut data) = (String::from("message"), String::new());
        loop {
            let mut line = String::new();
            match tokio::time::timeout_at(deadline, self.reader.read_line(&mut line)).await {
                Err(_) | Ok(Ok(0)) | Ok(Err(_)) => return None,
                Ok(Ok(_)) => {}
            }
            let line = line.trim_end();
            if let Some(name) = line.strip_prefix("event: ") {
                event = name.to_owned();
            } else if let Some(text) = line.strip_prefix("data: ") {
                data.push_str(text);
            } else if line.is_empty() && !data.is_empty() {
                return Some((event, serde_json::from_str(&data).unwrap_or(Value::Null)));
            }
        }
    }
}

/// Puts an event into the stream a member of `tenant` would read: the same owner string the server builds for that member.
async fn publish_event(f: &Fixture, token: &str, actor: i64, tenant: &str, key: &str, payload: Value) {
    let owner = format!("{}|tenant={tenant}|actor={actor}", spike_v1_fixture::digest(&json!(["test", token, actor, 0])));
    let mut db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    aip_execution::events::Store::new(&f.schema).unwrap().publish(&mut db, &owner, "documentReady", key, payload).await.unwrap();
}

fn subscription(f: &Fixture, after: &str) -> Value {
    json!({"stream": "documentReady", "after": after, "contractFingerprint": f.fp})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_event_subscription_follows_only_the_active_tenant_and_ends_when_the_member_leaves() {
    let f = start(Setup::with(|_, _| {})).await.unwrap();
    publish_event(&f, "u3", 3, "1", "e1", json!({"t": 1})).await;
    publish_event(&f, "u3", 3, "2", "e2", json!({"t": 2})).await;
    let open = |token: &'static str, tenant: Option<&'static str>| {
        let body = subscription(&f, "0");
        let addr = f.addr;
        async move { Frames::open(addr, "/events/subscribe", token, None, tenant, body).await }
    };
    for (tenant, expected) in [("1", 1), ("2", 2)] {
        let mut stream = open("u3", Some(tenant)).await.expect("a member's subscription opens");
        let (event, data) = stream.next(Duration::from_secs(5)).await.expect("the tenant's own event");
        assert_eq!((event.as_str(), data["t"].clone()), ("message", json!(expected)), "{data}");
        assert!(stream.next(Duration::from_millis(700)).await.is_none(), "the other tenant's event is never delivered");
    }
    // No active tenant: the subscription may open (the member has no tenant data), but it carries nothing of either tenant.
    if let Ok(mut stream) = open("u3", None).await {
        let frame = stream.next(Duration::from_millis(800)).await;
        assert!(frame.as_ref().is_none_or(|(event, _)| event != "message"), "{frame:?}");
    }
    // A stranger naming the tenant is refused before any stream opens, in the one voice of every route.
    let refused = open("u1", Some("2")).await.err().expect("refused");
    assert_eq!(refused["code"], "WIRE.TENANT_FORBIDDEN", "{refused}");

    // Mid-stream revocation: the member leaves tenant 1 while subscribed. The next event is not delivered; the stream ends with a reason.
    let mut stream = open("u3", Some("1")).await.expect("opens");
    assert_eq!(stream.next(Duration::from_secs(5)).await.expect("first event").1["t"], 1);
    f.revoke(3, 1).await;
    publish_event(&f, "u3", 3, "1", "e3", json!({"t": 11})).await;
    let mut delivered_after_revocation = false;
    let mut ended_with = None;
    while let Some((event, data)) = stream.next(Duration::from_secs(5)).await {
        if event == "message" {
            delivered_after_revocation |= data["t"] == 11;
        } else {
            ended_with = Some(data["code"].clone());
            break;
        }
    }
    assert!(!delivered_after_revocation, "an event written after the revocation reached the revoked member");
    assert_eq!(ended_with, Some(json!("WIRE.TENANT_FORBIDDEN")), "the stream ends with the tenant refusal");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_data_subscription_shows_only_the_active_tenants_rows_and_ends_when_the_member_leaves() {
    let f = start(Setup::with(|infrastructure, _| infrastructure.realtime.query_poll_interval = Duration::from_millis(300))).await.unwrap();
    let query = json!({"read": "Note", "select": ["id", "title"], "sort": [{"field": "id"}]});
    let body = json!({"query": query, "contractFingerprint": f.fp});
    let ids = |frame: &Value| -> Vec<i64> { frame["rows"].as_array().unwrap().iter().map(|r| r["id"].as_i64().unwrap()).collect() };
    let mut a = Frames::open(f.addr, "/events/subscribe", "u3", None, Some("1"), body.clone()).await.unwrap();
    let mut b = Frames::open(f.addr, "/events/subscribe", "u3", None, Some("2"), body.clone()).await.unwrap();
    let first_a = a.next(Duration::from_secs(5)).await.unwrap().1;
    let first_b = b.next(Duration::from_secs(5)).await.unwrap().1;
    assert_eq!((ids(&first_a), ids(&first_b)), (vec![11, 12, 13], vec![21, 22, 23]), "{first_a} {first_b}");
    // A write in tenant 2 changes tenant 2's subscription and is invisible to tenant 1's: no changed frame, not even an identical one.
    let created = f.call("u2", "/apply", json!({"key": "c1", "request": {"apply": "Note.close", "target": {"ids": [21]}}}), Some("2")).await;
    assert_eq!(created["ok"], true, "{created}");
    f.owner
        .batch_execute(&format!("INSERT INTO {}.note(id,org_id,owner_id,title,seq,closed) VALUES (24,2,2,'late',1,false)", f.schema))
        .await
        .unwrap();
    let changed = b.next(Duration::from_secs(5)).await.expect("tenant 2 sees its own change").1;
    assert!(ids(&changed).contains(&24), "{changed}");
    assert!(a.next(Duration::from_millis(900)).await.is_none(), "tenant 1's subscriber is not told about tenant 2's change");
    // Revocation mid-stream.
    f.revoke(3, 1).await;
    let end = a.next(Duration::from_secs(5)).await.expect("the stream says why it ends");
    assert_eq!((end.0.as_str(), end.1["code"].clone()), ("error", json!("WIRE.TENANT_FORBIDDEN")), "{end:?}");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn websocket_subscriptions_bind_a_tenant_in_the_header_or_the_auth_frame_and_stop_on_revocation() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
    let f = start(Setup::with(|_, _| {})).await.unwrap();
    publish_event(&f, "u3", 3, "1", "e1", json!({"t": 1})).await;
    publish_event(&f, "u3", 3, "2", "e2", json!({"t": 2})).await;
    let request = |token: Option<&str>, tenant: Option<&str>| {
        let mut request = format!("ws://{}/events/socket", f.addr).into_client_request().unwrap();
        request.headers_mut().insert("origin", format!("http://{}", f.addr).parse().unwrap());
        if let Some(token) = token {
            request.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
        }
        if let Some(tenant) = tenant {
            request.headers_mut().insert("x-aip-tenant", tenant.parse().unwrap());
        }
        request
    };
    let subscribe = json!({"stream": "documentReady", "after": "0", "contractFingerprint": f.fp}).to_string();
    async fn next(socket: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>) -> Option<Value> {
        match tokio::time::timeout(Duration::from_secs(5), socket.next()).await {
            Ok(Some(Ok(Message::Text(text)))) => Some(serde_json::from_str::<Value>(&text).unwrap()),
            _ => None,
        }
    }
    // Header auth: the tenant header of the upgrade request binds the connection.
    let (mut socket, _) = tokio_tungstenite::connect_async(request(Some("u3"), Some("2"))).await.unwrap();
    socket.send(Message::Text(subscribe.clone().into())).await.unwrap();
    let frame = next(&mut socket).await.expect("an event");
    assert_eq!(frame["payload"]["t"], 2, "{frame}");
    assert!(tokio::time::timeout(Duration::from_millis(600), socket.next()).await.is_err(), "tenant 1's event never arrives on tenant 2's socket");
    drop(socket);

    // Browser auth: no headers can be sent, so the first frame names the token and the tenant.
    let browser = |tenant: Option<&'static str>, token: &'static str| {
        let subscribe = json!({"type": "subscribe", "stream": "documentReady", "after": "0", "contractFingerprint": f.fp}).to_string();
        let request = request(None, None);
        async move {
            let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
            let auth = match tenant {
                Some(tenant) => json!({"type": "auth", "token": token, "tenant": tenant}),
                None => json!({"type": "auth", "token": token}),
            };
            socket.send(Message::Text(auth.to_string().into())).await.unwrap();
            let ack = match tokio::time::timeout(Duration::from_secs(5), socket.next()).await {
                Ok(Some(Ok(Message::Text(text)))) => serde_json::from_str::<Value>(&text).unwrap(),
                other => json!({"closed": format!("{other:?}")}),
            };
            if ack["type"] == "authenticated" {
                socket.send(Message::Text(subscribe.into())).await.unwrap();
            }
            (socket, ack)
        }
    };
    let (mut one, ack) = browser(Some("1"), "u3").await;
    assert_eq!(ack, json!({"type": "authenticated"}), "{ack}");
    let frame = next(&mut one).await.expect("an event");
    assert_eq!(frame["payload"]["t"], 1, "{frame}");
    let (_stranger, refusal) = browser(Some("2"), "u1").await;
    assert_ne!(refusal["type"], "authenticated", "a stranger is not authenticated into tenant 2: {refusal}");
    assert!(refusal.to_string().contains("WIRE.TENANT_FORBIDDEN"), "{refusal}");
    let (mut none, ack) = browser(None, "u3").await;
    assert_eq!(ack, json!({"type": "authenticated"}), "{ack}");
    assert!(tokio::time::timeout(Duration::from_millis(700), none.next()).await.is_err(), "no tenant, no tenant events");

    // The member leaves tenant 1 while the browser socket is open: the next poll ends it with the refusal.
    f.revoke(3, 1).await;
    publish_event(&f, "u3", 3, "1", "e3", json!({"t": 11})).await;
    let mut reason = None;
    while let Some(frame) = next(&mut one).await {
        assert_ne!(frame["payload"]["t"], 11, "an event after the revocation reached the revoked member: {frame}");
        if frame["type"] == "error" {
            reason = Some(frame["code"].clone());
            break;
        }
    }
    assert_eq!(reason, Some(json!("WIRE.TENANT_FORBIDDEN")));
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_operation_stream_runs_for_a_member_and_ends_with_the_refusal_when_the_member_leaves() {
    let f = start(Setup::with(|_, _| {})).await.unwrap();
    let body = json!({"operation": "ticker", "input": {}});
    let stranger = Frames::open(f.addr, "/operation/stream", "u1", Some(&f.fp), Some("2"), body.clone()).await.err().expect("refused");
    assert_eq!(stranger["code"], "WIRE.TENANT_FORBIDDEN", "{stranger}");
    let mut stream = Frames::open(f.addr, "/operation/stream", "u3", Some(&f.fp), Some("1"), body.clone()).await.expect("a member's stream opens");
    let (event, _) = stream.next(Duration::from_secs(10)).await.expect("a chunk");
    assert_eq!(event, "chunk");
    f.revoke(3, 1).await;
    let mut ended = None;
    while let Some((event, data)) = stream.next(Duration::from_secs(8)).await {
        if event == "error" || event == "done" {
            ended = Some((event, data["code"].clone()));
            break;
        }
    }
    assert_eq!(ended, Some(("error".to_owned(), json!("WIRE.TENANT_FORBIDDEN"))), "the stream ends with the tenant refusal, never as `done`");
    // The same call under the tenant that still has the member is unaffected.
    let mut other = Frames::open(f.addr, "/operation/stream", "u3", Some(&f.fp), Some("2"), body).await.expect("tenant 2 still serves");
    assert_eq!(other.next(Duration::from_secs(10)).await.expect("a chunk").0, "chunk");
    f.server.shutdown().await.unwrap();
}

// ----------------------------------------------------------------------------------------------------------------------------
// objects, RAG, file mounts
// ----------------------------------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn durable_objects_belong_to_the_tenant_that_stored_them() {
    use aip_execution::objects::{LocalConfig, LocalStore};
    let root = std::env::temp_dir().join(format!("ten2-tsurf-objects-{}", std::process::id()));
    let store = LocalStore::new(LocalConfig::new(&root).with_max_bytes(1024 * 1024).with_owner_quota(4 * 1024 * 1024, 8)).unwrap();
    let f = start(Setup::with(move |infrastructure, _| {
        infrastructure.objects = Some(spike_v6_transport::infrastructure::ObjectStorage::Local(Arc::new(store)));
    }))
    .await
    .unwrap();
    let object = |method: &'static str, id: String, token: &'static str, tenant: Option<&'static str>| {
        let (addr, fp) = (f.addr, f.fp.clone());
        async move { http(addr, method, &format!("/objects/{id}"), token, Some(&fp), tenant, &[], &[]).await }
    };
    let put = |token: &'static str, tenant: Option<&'static str>, bytes: &'static [u8]| {
        let (addr, fp) = (f.addr, f.fp.clone());
        async move { http(addr, "POST", "/objects/put", token, Some(&fp), tenant, &[("content-type", "application/octet-stream".into())], bytes).await }
    };
    let (status, _, body) = put("u3", Some("1"), b"tenant one secret").await;
    assert_eq!(status, 201, "{}", String::from_utf8_lossy(&body));
    let id_a = serde_json::from_slice::<Value>(&body).unwrap()["id"].as_str().unwrap().to_owned();
    // The same bytes under tenant 2 are another object, in another place.
    let (status, _, body) = put("u3", Some("2"), b"tenant two secret").await;
    assert_eq!(status, 201, "{}", String::from_utf8_lossy(&body));
    let id_b = serde_json::from_slice::<Value>(&body).unwrap()["id"].as_str().unwrap().to_owned();
    // Without an active tenant a member of both stores into no tenant's space (its own tenant-less space).
    let (status, _, body) = put("u3", None, b"no tenant").await;
    assert_eq!(status, 201, "{}", String::from_utf8_lossy(&body));
    let id_none = serde_json::from_slice::<Value>(&body).unwrap()["id"].as_str().unwrap().to_owned();

    // Read, head, delete and list across tenants: every one of them is "not found", the answer of an unknown id.
    let (status, _, bytes) = object("GET", id_a.clone(), "u3", Some("1")).await;
    assert_eq!((status, bytes.as_slice()), (200, b"tenant one secret".as_slice()));
    for (tenant, label) in [(Some("2"), "tenant 2"), (None, "no tenant")] {
        for method in ["GET", "HEAD", "DELETE"] {
            let (status, _, body) = object(method, id_a.clone(), "u3", tenant).await;
            assert_eq!(status, 404, "{method} of tenant 1's object from {label}: {}", String::from_utf8_lossy(&body));
        }
    }
    let (status, _, bytes) = object("GET", id_b.clone(), "u3", Some("2")).await;
    assert_eq!((status, bytes.as_slice()), (200, b"tenant two secret".as_slice()));
    assert_eq!(object("GET", id_none.clone(), "u3", Some("1")).await.0, 404, "a tenant-less object is not a tenant's");
    assert_eq!(object("GET", id_none.clone(), "u3", None).await.0, 200);
    // Tenant 1's object survived every foreign delete.
    assert_eq!(object("HEAD", id_a.clone(), "u3", Some("1")).await.0, 200);

    // A stranger naming the tenant never reaches the store; the body is the one refusal every route gives.
    let (_, _, body) = object("GET", id_a.clone(), "u1", Some("2")).await;
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["code"], "WIRE.TENANT_FORBIDDEN");
    let (_, _, body) = put("u1", Some("2"), b"x").await;
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["code"], "WIRE.TENANT_FORBIDDEN");

    // The member leaves tenant 1: the object is no longer reachable by anyone who names tenant 1 for them, bytes included.
    f.revoke(3, 1).await;
    let (_, _, body) = object("GET", id_a.clone(), "u3", Some("1")).await;
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["code"], "WIRE.TENANT_FORBIDDEN", "{}", String::from_utf8_lossy(&body));
    let (_, _, body) = put("u3", Some("1"), b"after").await;
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["code"], "WIRE.TENANT_FORBIDDEN");
    assert_eq!(object("GET", id_b, "u3", Some("2")).await.0, 200, "tenant 2 is unaffected");
    f.server.shutdown().await.unwrap();
    let _ = std::fs::remove_dir_all(root);
}

fn rag_engine(embed: Arc<dyn aip_execution::rag::EmbeddingProvider>) -> aip_execution::rag::RagEngine {
    use aip_execution::rag::{CorpusSpec, MemoryVectorStore, OwnerAuthorizer, RagEngine};
    RagEngine::new(
        vec![CorpusSpec {
            name: "manuals".into(),
            embedding_provider: "embed".into(),
            answer_provider: None,
            dimensions: 2,
            chunk_chars: 128,
            overlap_chars: 0,
            max_document_bytes: 1024,
            max_document_chunks: 10,
            max_corpus_chunks: 100,
            max_owner_chunks: None,
            max_top_k: 10,
            max_context_chars: 1024,
            max_prompt_tokens: 4096,
            max_answer_tokens: 128,
            timeout_ms: 1000,
        }],
        std::collections::HashMap::from([("embed".to_owned(), embed)]),
        std::collections::HashMap::new(),
        Arc::new(MemoryVectorStore::default()),
        Arc::new(OwnerAuthorizer),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rag_corpora_are_per_tenant_for_index_search_and_delete() {
    use aip_execution::rag::{EmbeddingProvider, RagFuture};
    struct Embed;
    impl EmbeddingProvider for Embed {
        fn profile_id(&self) -> String {
            "test-v1".into()
        }
        fn embed<'a>(&'a self, inputs: &'a [String]) -> RagFuture<'a, Vec<Vec<f32>>> {
            Box::pin(async move { Ok(inputs.iter().map(|_| vec![1.0, 0.0]).collect()) })
        }
    }
    let engine = rag_engine(Arc::new(Embed));
    let f = start(Setup::with(move |infrastructure, _| {
        infrastructure.rag = Some(Arc::new(engine));
        infrastructure.rag_client_index = true;
    }))
    .await
    .unwrap();
    let index = |tenant: Option<&'static str>, text: &'static str| {
        f.call("u3", "/rag/index", json!({"corpus": "manuals", "documentId": "doc", "source": "manual", "text": text}), tenant)
    };
    let search =
        |token: &'static str, tenant: Option<&'static str>| f.call(token, "/rag/search", json!({"corpus": "manuals", "query": "operations"}), tenant);
    let texts =
        |reply: &Value| -> Vec<String> { reply["hits"].as_array().unwrap_or_else(|| panic!("{reply}")).iter().map(|h| h.to_string()).collect() };
    assert_eq!(index(Some("1"), "tenant one backend operations").await["chunks"], 1);
    // Another tenant (and no tenant) searching the same corpus finds nothing of tenant 1's.
    for tenant in [Some("2"), None] {
        let reply = search("u3", tenant).await;
        assert!(texts(&reply).is_empty(), "{tenant:?} must not hit tenant 1's document: {reply}");
    }
    let own = search("u3", Some("1")).await;
    assert_eq!(texts(&own).len(), 1, "{own}");
    assert!(texts(&own)[0].contains("tenant one"), "{own}");
    // The same document id in tenant 2 is a different document: indexing it neither replaces nor reveals tenant 1's.
    assert_eq!(index(Some("2"), "tenant two backend operations").await["chunks"], 1);
    assert!(texts(&search("u3", Some("2")).await)[0].contains("tenant two"));
    assert!(texts(&search("u3", Some("1")).await)[0].contains("tenant one"));
    // Deleting "doc" from tenant 2 touches only tenant 2's.
    let deleted = f.call("u3", "/rag/delete", json!({"corpus": "manuals", "documentId": "doc"}), Some("2")).await;
    assert_eq!(deleted["ok"], true, "{deleted}");
    assert!(texts(&search("u3", Some("2")).await).is_empty());
    assert_eq!(texts(&search("u3", Some("1")).await).len(), 1, "tenant 1's document survived tenant 2's delete");
    // A stranger, then a revoked member.
    assert_eq!(search("u1", Some("2")).await["code"], "WIRE.TENANT_FORBIDDEN");
    f.revoke(3, 1).await;
    let gone = search("u3", Some("1")).await;
    assert_eq!(gone["code"], "WIRE.TENANT_FORBIDDEN", "{gone}");
    assert_eq!(index(Some("1"), "after").await["code"], "WIRE.TENANT_FORBIDDEN");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_managed_file_mount_serves_a_file_only_to_the_tenant_that_stored_it() {
    let f = start(Setup::with(|infrastructure, _| {
        infrastructure.file_mounts.push(spike_v6_transport::hosting::ManagedFileMount::new("/docs".into(), "documents".into()).unwrap());
    }))
    .await
    .unwrap();
    let put = |tenant: Option<&'static str>, name: &'static str, base64: &'static str| {
        f.call("u3", "/files/put", json!({"bucket": "documents", "name": name, "mediaType": "text/plain", "base64": base64}), tenant)
    };
    let a = put(Some("1"), "a.txt", "dGVuYW50IG9uZQ==").await;
    let b = put(Some("2"), "b.txt", "dGVuYW50IHR3bw==").await;
    let (id_a, id_b) =
        (a["file"]["id"].as_str().unwrap_or_else(|| panic!("{a}")).to_owned(), b["file"]["id"].as_str().unwrap_or_else(|| panic!("{b}")).to_owned());
    let get = |id: &str, token: &'static str, tenant: Option<&'static str>| {
        let (addr, fp, path) = (f.addr, f.fp.clone(), format!("/docs/{id}"));
        async move { http(addr, "GET", &path, token, Some(&fp), tenant, &[], &[]).await }
    };
    let (status, _, bytes) = get(&id_a, "u3", Some("1")).await;
    assert_eq!((status, bytes.as_slice()), (200, b"tenant one".as_slice()));
    // A mount answers an unknown file with the JSON `WIRE.NOT_FOUND` (and never the bytes).
    let not_found = |reply: (u16, String, Vec<u8>)| serde_json::from_slice::<Value>(&reply.2).is_ok_and(|v| v["code"] == "WIRE.NOT_FOUND");
    for tenant in [Some("2"), None] {
        assert!(not_found(get(&id_a, "u3", tenant).await), "{tenant:?}");
    }
    assert!(not_found(get(&id_b, "u3", Some("1")).await));
    let (status, _, bytes) = get(&id_b, "u3", Some("2")).await;
    assert_eq!((status, bytes.as_slice()), (200, b"tenant two".as_slice()));
    let (_, _, body) = get(&id_a, "u1", Some("2")).await;
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["code"], "WIRE.TENANT_FORBIDDEN");
    f.revoke(3, 1).await;
    let (_, _, body) = get(&id_a, "u3", Some("1")).await;
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap()["code"], "WIRE.TENANT_FORBIDDEN", "{}", String::from_utf8_lossy(&body));
    f.server.shutdown().await.unwrap();
}

// ----------------------------------------------------------------------------------------------------------------------------
// privacy
// ----------------------------------------------------------------------------------------------------------------------------

fn privacy_config(infrastructure: &mut Infrastructure, _: &str) {
    let config: spike_v6_transport::privacy::PrivacyConfig = serde_json::from_value(json!({
        "export": {"ttl_secs": 3600, "reads": [{"name": "notes", "query": {"read": "Note", "select": ["id", "title"], "sort": [{"field": "id"}]}}]},
        "erase": {"resources": [{"resource": "Note", "owner_field": "owner", "disposition": "delete"}]}
    }))
    .unwrap();
    config.validate().unwrap();
    infrastructure.privacy = Some(Arc::new(spike_v6_transport::privacy::PrivacyRuntime { config, delivery_secret: None }));
}

async fn note_ids(f: &Fixture) -> Vec<i64> {
    f.owner.query(&format!("SELECT id FROM {}.note ORDER BY id", f.schema), &[]).await.unwrap().iter().map(|r| r.get(0)).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_privacy_export_collects_the_accounts_rows_per_active_tenant_and_never_a_tenant_it_left() {
    let f = start(Setup::with(privacy_config)).await.unwrap();
    // Exporting is an account-level request: it names no tenant, and reads every tenant the account is an active member of.
    let made = f.call("u3", "/privacy/export", json!({}), None).await;
    assert_eq!(made["ok"], true, "{made}");
    let id = made["id"].as_str().or(made["export"]["id"].as_str()).unwrap_or_else(|| panic!("{made}")).to_owned();
    let got = f.call("u3", "/privacy/export/get", json!({"id": id}), None).await;
    let tenants = &got["export"]["tenants"];
    let ids = |tenant: &str| -> Vec<i64> {
        tenants[tenant]["notes"].as_array().unwrap_or_else(|| panic!("{got}")).iter().map(|r| r["id"].as_i64().unwrap()).collect()
    };
    assert_eq!((ids("1"), ids("2")), (vec![11, 12, 13], vec![21, 22, 23]), "{got}");
    assert!(got["export"]["data"].get("notes").is_none(), "a tenant-scoped read is never filed as tenant-less data: {got}");
    // A member of one tenant exports that tenant only.
    let made = f.call("u1", "/privacy/export", json!({}), None).await;
    let id = made["id"].as_str().or(made["export"]["id"].as_str()).unwrap_or_else(|| panic!("{made}")).to_owned();
    let got = f.call("u1", "/privacy/export/get", json!({"id": id}), None).await;
    assert_eq!(got["export"]["tenants"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["1"], "{got}");
    // The member leaves tenant 2 after the export was made: reading the artifact again no longer hands out tenant 2's rows,
    // and a new export lists the tenant as unreachable instead of dropping it silently.
    let made = f.call("u3", "/privacy/export", json!({}), None).await;
    let id = made["id"].as_str().or(made["export"]["id"].as_str()).unwrap().to_owned();
    f.revoke(3, 2).await;
    let got = f.call("u3", "/privacy/export/get", json!({"id": id}), None).await;
    assert_eq!(got["export"]["tenants"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["1"], "{got}");
    let again = f.call("u3", "/privacy/export", json!({}), None).await;
    let id = again["id"].as_str().or(again["export"]["id"].as_str()).unwrap().to_owned();
    let got = f.call("u3", "/privacy/export/get", json!({"id": id}), None).await;
    assert_eq!(got["export"]["unreachableTenants"], json!(["2"]), "{got}");
    assert_eq!(got["export"]["tenants"].as_object().unwrap().keys().collect::<Vec<_>>(), vec!["1"], "{got}");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_privacy_erase_reaches_every_tenant_of_the_account_and_says_so_when_it_cannot() {
    let f = start(Setup::with(privacy_config)).await.unwrap();
    assert_eq!(note_ids(&f).await, vec![11, 12, 13, 21, 22, 23]);
    // The account's rows in both tenants go; everybody else's stay, and so does the data of a tenant the account never belonged to.
    let done = f.call("u3", "/privacy/erase", json!({"confirm": "erase-my-data"}), None).await;
    assert_eq!(done["request"]["state"], "DONE", "{done}");
    assert_eq!(note_ids(&f).await, vec![11, 12, 21, 22]);

    // Another account (user 4: active in tenant 2, departed from tenant 1): tenant 2 is erased, tenant 1 is reported unreachable.
    f.owner
        .batch_execute(&format!(
            "INSERT INTO {s}.note(id,org_id,owner_id,title,seq,closed) VALUES (14,1,4,'again-a',1,false),(24,2,4,'again-b',1,false)",
            s = f.schema
        ))
        .await
        .unwrap();
    let partial = f.call("u4", "/privacy/erase", json!({"confirm": "erase-my-data"}), None).await;
    assert_eq!(partial["request"]["state"], "FAILED", "{partial}");
    let targets: Vec<(String, String, Option<String>)> = partial["request"]["targets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| (t["target"].as_str().unwrap().to_owned(), t["state"].as_str().unwrap().to_owned(), t["code"].as_str().map(str::to_owned)))
        .collect();
    assert!(targets.contains(&("tenant:2:resource:Note".into(), "DONE".into(), None)), "{targets:?}");
    assert!(targets.contains(&("tenant:1:resource:Note".into(), "FAILED".into(), Some("WIRE.ERASE_TENANT_UNREACHABLE".into()))), "{targets:?}");
    assert_eq!(note_ids(&f).await, vec![11, 12, 14, 21, 22], "the tenant the account left was not touched, and not claimed erased");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_socketio_connect_binds_its_tenant_in_the_auth_packet_and_refuses_a_stranger() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message};
    let f = start(Setup::with(|infrastructure, _| {
        infrastructure.socketio =
            Some(spike_v6_transport::socketio::SocketIoOptions { connect_timeout: Duration::from_secs(3), ..Default::default() });
    }))
    .await
    .unwrap();
    let connect = |auth: Value| {
        let addr = f.addr;
        async move {
            let mut request = format!("ws://{addr}/socket.io/?EIO=4&transport=websocket").into_client_request().unwrap();
            request.headers_mut().insert("origin", format!("http://{addr}").parse().unwrap());
            let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
            let open = socket.next().await.unwrap().unwrap().into_text().unwrap();
            assert!(open.starts_with("0{"), "{open}");
            socket.send(Message::Text(format!("40{auth}").into())).await.unwrap();
            match tokio::time::timeout(Duration::from_secs(5), socket.next()).await {
                Ok(Some(Ok(Message::Text(text)))) => text.to_string(),
                other => format!("{other:?}"),
            }
        }
    };
    // A member naming a tenant it belongs to connects; so does a member naming none (it will simply see no tenant data).
    assert!(connect(json!({"token": "u3", "tenant": "1"})).await.starts_with("40{\"sid\""));
    assert!(connect(json!({"token": "u3"})).await.starts_with("40{\"sid\""));
    // A stranger, an unknown tenant and a revoked member are refused with the one tenant code, before any frame is accepted.
    for (token, tenant) in [("u1", "2"), ("u3", "99"), ("u4", "1")] {
        let answer = connect(json!({"token": token, "tenant": tenant})).await;
        assert!(answer.starts_with("44") && answer.contains("WIRE.TENANT_FORBIDDEN"), "{token}/{tenant}: {answer}");
    }
    // A malformed intent never reaches the membership check.
    for tenant in [json!(7), json!(""), json!("x".repeat(65))] {
        let answer = connect(json!({"token": "u3", "tenant": tenant})).await;
        assert!(answer.starts_with("44") && answer.contains("WIRE.BAD_REQUEST"), "{answer}");
    }
    f.server.shutdown().await.unwrap();
}

/// A member who leaves while a RAG call is running gets no result: the call is checked again before its answer is delivered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rag_call_whose_member_leaves_while_it_runs_delivers_no_result() {
    use aip_execution::rag::{EmbeddingProvider, RagFuture};
    use std::sync::atomic::{AtomicBool, Ordering};
    struct Gated {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        armed: Arc<AtomicBool>,
    }
    impl EmbeddingProvider for Gated {
        fn profile_id(&self) -> String {
            "test-v1".into()
        }
        fn embed<'a>(&'a self, inputs: &'a [String]) -> RagFuture<'a, Vec<Vec<f32>>> {
            Box::pin(async move {
                if self.armed.load(Ordering::SeqCst) {
                    self.entered.notify_one();
                    self.release.notified().await;
                }
                Ok(inputs.iter().map(|_| vec![1.0, 0.0]).collect())
            })
        }
    }
    let (entered, release, armed) = (Arc::new(tokio::sync::Notify::new()), Arc::new(tokio::sync::Notify::new()), Arc::new(AtomicBool::new(false)));
    let engine = rag_engine(Arc::new(Gated { entered: entered.clone(), release: release.clone(), armed: armed.clone() }));
    let f = start(Setup::with(move |infrastructure, _| {
        infrastructure.rag = Some(Arc::new(engine));
        infrastructure.rag_client_index = true;
    }))
    .await
    .unwrap();
    let index = |text: &'static str| {
        f.call("u3", "/rag/index", json!({"corpus": "manuals", "documentId": "doc", "source": "manual", "text": text}), Some("1"))
    };
    assert_eq!(index("before the member leaves").await["chunks"], 1);
    armed.store(true, Ordering::SeqCst);
    let (reply, ()) = tokio::join!(index("while the member leaves"), async {
        entered.notified().await;
        f.revoke(3, 1).await;
        release.notify_one();
    });
    assert_eq!(reply["code"], "WIRE.TENANT_FORBIDDEN", "no result reaches a member who left mid-call: {reply}");
    assert!(reply.get("chunks").is_none(), "{reply}");
    f.server.shutdown().await.unwrap();
}
