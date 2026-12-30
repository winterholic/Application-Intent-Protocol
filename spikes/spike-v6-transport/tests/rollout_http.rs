//! OPS-11 over HTTP against a real PostgreSQL: rollout gates are versioned, restrict-only and fail closed.
//!
//! One server pair serves one schema. The tests drive the operator API (the code behind `aip service rollout`) and observe what a
//! caller sees on `/operation` and `/jobs/enqueue`.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    rollout::{self, Document, Options, Rollout},
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, Server, ServerOptions, WorkerLang},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

struct SchemaCleanup(Vec<String>);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schemas = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    for schema in schemas {
                        let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                    }
                }
            });
        });
        let _ = cleanup.join();
    }
}

/// Token `u<N>` is actor N; the principal row must exist or the token is refused.
struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let actor_id: i64 = token.strip_prefix('u').and_then(|n| n.parse().ok()).ok_or(AuthError::BadSignature)?;
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id, issued_at: self.iat, min_iat: 0 };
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

async fn post(addr: std::net::SocketAddr, path: &str, token: &str, fp: &str, body: Value) -> Value {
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

const SOURCE_EXTRA: &str = r#"
operation read forbidden {
  input { text: Text }
  output { length: Int }
  allow false
  effect none
  deadline 2s
  implementation "jobs.count"
}
"#;

struct Fixture {
    schema: String,
    infra: String,
    facts: Value,
    fp: String,
    auth: Arc<Auth>,
    db: spike_v2_read::OwnedConnection,
}

impl Fixture {
    async fn start(&self, options: Options) -> std::io::Result<Server> {
        let rollout = Arc::new(Rollout::new(&self.schema, options).unwrap());
        listen_with_infrastructure(
            self.facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/jobs").into() }),
            ServerOptions::default(),
            false,
            self.auth.clone(),
            Some(DeploymentFence::new(self.schema.clone(), spike_v1_fixture::digest(&self.facts)).unwrap()),
            None,
            false,
            Infrastructure { rollout: Some(rollout), ..Default::default() },
        )
        .await
    }

    async fn length(&self, server: &Server, token: &str) -> Value {
        post(server.address, "/operation", token, &self.fp, json!({"operation":"length","input":{"text":"abc"}})).await
    }

    async fn enqueue(&self, server: &Server, token: &str, operation: &str, key: &str) -> Value {
        let input = if operation == "slow" { json!({}) } else { json!({"text":"abc"}) };
        post(server.address, "/jobs/enqueue", token, &self.fp, json!({"operation":operation,"input":input,"key":key,"delayMs":0})).await
    }

    async fn append(&self, document: &str, expected: Option<i64>) -> Result<i64, String> {
        rollout::append(&self.db, &self.infra, &Document::parse(document)?, expected, "test", "", None).await
    }

    async fn wait_for(&self, what: &str, mut check: impl AsyncFnMut() -> bool) {
        for _ in 0..100 {
            if check().await {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("timed out waiting for: {what}");
    }
}

fn options() -> Options {
    Options { refresh: Duration::from_millis(100), max_staleness: Duration::from_millis(900) }
}

const BETA: &str = r#"{"version":"aip-rollout/1",
  "flags":{"beta":{"enabled":true,"percent":0,"allow":[2,3]},"kill":{"enabled":false},"all":{"enabled":true}},
  "gates":{"operation:length":"beta","operation:count":"kill","operation:forbidden":"all"}}"#;
const OPEN: &str = r#"{"version":"aip-rollout/1"}"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn gates_restrict_per_caller_converge_across_instances_and_fail_closed() {
    let schema = format!("aip_rollout_http_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()]);
    let facts = load_str(&format!("{}\n{SOURCE_EXTRA}", include_str!("fixtures/jobs.aip")), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1),(2),(3); \
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','u1',1),('test','u2',2)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let fx = Fixture {
        schema: schema.clone(),
        infra: infra.clone(),
        fp: spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber),
        facts,
        auth: Arc::new(Auth { schema: schema.clone(), iat }),
        db,
    };

    // A server configured with rollout and no tables does not start, and says what to run.
    let missing = fx.start(options()).await.err().expect("must refuse to start");
    assert!(missing.to_string().contains("aip service rollout enable"), "{missing}");

    fx.db.batch_execute(&rollout::ddl(&infra)).await.unwrap();
    fx.db.batch_execute(&rollout::ddl(&infra)).await.unwrap();
    let a = fx.start(options()).await.unwrap();

    // Generation 0 changes nothing for anyone.
    assert_eq!(fx.length(&a, "u1").await["ok"], true);
    assert_eq!(fx.enqueue(&a, "u1", "count", "k0").await["ok"], true);

    // The operator validates before writing: nothing malformed becomes a generation.
    for bad in [
        r#"{"version":"aip-rollout/1","gates":{"operation:length":"missing"}}"#,
        r#"{"version":"aip-rollout/1","flags":{"f":{"enabled":true,"percent":101}}}"#,
        r#"{"version":"aip-rollout/1","bypass":["auth"]}"#,
        r#"{"version":"aip-rollout/1","flags":{"F":{"enabled":true}}}"#,
    ] {
        assert!(fx.append(bad, None).await.is_err(), "{bad}");
    }
    assert!(Document::parse(&" ".repeat(70_000)).is_err());
    let none: i64 = fx.db.query_one(&format!("SELECT count(*) FROM {infra}.aip_rollout_generation"), &[]).await.unwrap().get(0);
    assert_eq!(none, 0);

    // Generation 1. A second instance joins the same schema and converges on its own.
    let before = fx.length(&a, "u1").await;
    let denied_policy_before = post(a.address, "/operation", "u1", &fx.fp, json!({"operation":"forbidden","input":{"text":"x"}})).await;
    assert_eq!(denied_policy_before["ok"], false);
    assert_ne!(denied_policy_before["code"], "WIRE.FEATURE_DISABLED");
    assert_eq!(fx.append(BETA, Some(0)).await.unwrap(), 1);
    let b = fx.start(options()).await.unwrap();
    for server in [&a, &b] {
        fx.wait_for("gate visible", async || fx.length(server, "u1").await["code"] == "WIRE.FEATURE_DISABLED").await;
    }
    assert_eq!(before["ok"], true);

    for server in [&a, &b] {
        // Cohort: actor 1 is outside (percent 0, not allowed), actor 2 is allowed. Same answers on both instances.
        let outside = fx.length(server, "u1").await;
        assert_eq!((outside["ok"].clone(), outside["code"].clone()), (json!(false), json!("WIRE.FEATURE_DISABLED")), "{outside}");
        assert!(outside.get("output").is_none());
        assert_eq!(fx.length(server, "u2").await["output"], json!({"length":3}));
        // Kill switch beats everyone, jobs included: nothing is queued.
        let killed = fx.enqueue(server, "u2", "count", &format!("kill-{}", server.address.port())).await;
        assert_eq!(killed["code"], "WIRE.FEATURE_DISABLED", "{killed}");
        // An ungated job is not affected.
        assert_eq!(fx.enqueue(server, "u1", "slow", &format!("slow-{}", server.address.port())).await["ok"], true);
        // A flag never grants: policy still refuses even with the flag fully on, and the answer is the policy's own.
        let policy = post(server.address, "/operation", "u1", &fx.fp, json!({"operation":"forbidden","input":{"text":"x"}})).await;
        assert_eq!((policy["ok"].clone(), policy["code"].clone()), (json!(false), denied_policy_before["code"].clone()), "{policy}");
        // Allow-listing an actor that holds no principal does not authenticate it: authentication runs first.
        let unauthenticated = fx.length(server, "u3").await;
        assert_eq!(unauthenticated["code"], "WIRE.UNAUTHENTICATED", "{unauthenticated}");
        // Neither does a wrong contract pin get past a gate that would allow the caller.
        let no_contract = post(server.address, "/operation", "u2", &"a".repeat(64), json!({"operation":"length","input":{"text":"abc"}})).await;
        assert_eq!(no_contract["code"], "WIRE.CONTRACT_MISMATCH", "{no_contract}");
    }
    let killed_rows: i64 = fx
        .db
        .query_one(&format!("SELECT count(*) FROM {schema}.aip_jobs WHERE operation = 'count' AND idempotency_key LIKE 'kill-%'"), &[])
        .await
        .unwrap()
        .get(0);
    assert_eq!(killed_rows, 0, "a refused enqueue leaves no row");
    let admitted_rows: i64 =
        fx.db.query_one(&format!("SELECT count(*) FROM {schema}.aip_jobs WHERE idempotency_key = 'k0'"), &[]).await.unwrap().get(0);
    assert_eq!(admitted_rows, 1, "the same query sees rows that were admitted");

    // Both instances report generation 1; status says so.
    fx.wait_for("both instances report generation 1", async || {
        let status = rollout::status(&fx.db, &infra, 60).await.unwrap();
        status["converged"] == true && status["instances"].as_array().unwrap().len() == 2
    })
    .await;

    // Optimistic concurrency: a stale operator view is refused, and nothing is appended.
    assert!(fx.append(OPEN, Some(0)).await.unwrap_err().contains("newest is 1"));
    // Generation 2 opens everything; generation 3 is a rollback to 1. History only grows.
    assert_eq!(fx.append(OPEN, Some(1)).await.unwrap(), 2);
    for server in [&a, &b] {
        fx.wait_for("open", async || fx.length(server, "u1").await["ok"] == true).await;
    }
    let restored = rollout::document_of(&fx.db, &infra, 1).await.unwrap();
    assert_eq!(rollout::append(&fx.db, &infra, &restored, Some(2), "test", "rollback to 1", Some(1)).await.unwrap(), 3);
    for server in [&a, &b] {
        fx.wait_for("gate back", async || fx.length(server, "u1").await["code"] == "WIRE.FEATURE_DISABLED").await;
    }
    let history = rollout::history(&fx.db, &infra, 10).await.unwrap();
    assert_eq!(history.iter().map(|h| h["generation"].as_i64().unwrap()).collect::<Vec<_>>(), vec![3, 2, 1]);
    assert_eq!(history[0]["parent"], 1);
    assert_eq!(history[0]["digest"], history[2]["digest"], "a rollback repeats the document exactly");

    // The table is append-only for everyone, the owner included.
    for sql in [
        format!("UPDATE {infra}.aip_rollout_generation SET note='x' WHERE generation=1"),
        format!("DELETE FROM {infra}.aip_rollout_generation WHERE generation=1"),
        format!("TRUNCATE {infra}.aip_rollout_generation"),
    ] {
        let refused = fx.db.batch_execute(&sql).await.unwrap_err();
        assert!(refused.as_db_error().is_some_and(|e| e.message().contains("append-only")), "{sql}: {refused:?}");
    }

    // Fail closed when the table cannot be read: gated targets refuse after `max_staleness`, ungated ones keep working,
    // and the instance recovers by itself.
    fx.db.batch_execute(&format!("ALTER TABLE {infra}.aip_rollout_generation RENAME TO aip_rollout_generation_away")).await.unwrap();
    for server in [&a, &b] {
        fx.wait_for("stale", async || fx.length(server, "u2").await["code"] == "WIRE.ROLLOUT_UNAVAILABLE").await;
        // Even a cohort member and the kill-switched target answer the same unavailability: no state is guessed.
        assert_eq!(fx.enqueue(server, "u2", "count", "while-stale").await["code"], "WIRE.ROLLOUT_UNAVAILABLE");
        assert_eq!(fx.enqueue(server, "u1", "slow", &format!("slow2-{}", server.address.port())).await["ok"], true, "ungated targets are unaffected");
    }
    fx.db.batch_execute(&format!("ALTER TABLE {infra}.aip_rollout_generation_away RENAME TO aip_rollout_generation")).await.unwrap();
    for server in [&a, &b] {
        fx.wait_for("recovered", async || fx.length(server, "u2").await["ok"] == true).await;
    }

    // Tampering behind the append-only guard: the row no longer matches its digest, so the instance stops trusting it.
    // A new, valid generation repairs it.
    let guard = format!("ALTER TABLE {infra}.aip_rollout_generation DISABLE TRIGGER aip_rollout_append_only");
    let unguard = format!("ALTER TABLE {infra}.aip_rollout_generation ENABLE TRIGGER aip_rollout_append_only");
    fx.db.batch_execute(&guard).await.unwrap();
    fx.db
        .batch_execute(&format!(
            "UPDATE {infra}.aip_rollout_generation SET doc = jsonb_set(doc, '{{flags,beta,percent}}', '100') WHERE generation = 3"
        ))
        .await
        .unwrap();
    fx.db.batch_execute(&unguard).await.unwrap();
    for server in [&a, &b] {
        fx.wait_for("tamper detected", async || fx.length(server, "u1").await["code"] == "WIRE.ROLLOUT_UNAVAILABLE").await;
        assert_eq!(fx.length(server, "u1").await["ok"], json!(false), "a forged percentage must not open the gate");
    }
    assert_eq!(fx.append(BETA, Some(3)).await.unwrap(), 4);
    for server in [&a, &b] {
        fx.wait_for("repaired", async || fx.length(server, "u1").await["code"] == "WIRE.FEATURE_DISABLED").await;
    }

    // A history that shrinks (restored copy, lagging replica, deleted row) never moves an instance backwards and makes it stale.
    fx.db.batch_execute(&guard).await.unwrap();
    fx.db.batch_execute(&format!("DELETE FROM {infra}.aip_rollout_generation WHERE generation = 4")).await.unwrap();
    fx.db.batch_execute(&unguard).await.unwrap();
    for server in [&a, &b] {
        fx.wait_for("shrunk history is stale", async || fx.length(server, "u2").await["code"] == "WIRE.ROLLOUT_UNAVAILABLE").await;
    }
    // The same generation number reappearing with other content is a fork, not a refresh.
    assert_eq!(fx.append(OPEN, Some(3)).await.unwrap(), 4);
    for server in [&a, &b] {
        fx.wait_for("fork refused", async || fx.length(server, "u1").await["code"] == "WIRE.ROLLOUT_UNAVAILABLE").await;
        assert_ne!(fx.length(server, "u1").await["ok"], json!(true), "the forked, open generation 4 is not applied");
    }

    // A fresh instance refuses to start on an invalid newest row instead of serving on a guess.
    fx.db.batch_execute(&guard).await.unwrap();
    fx.db
        .batch_execute(&format!("UPDATE {infra}.aip_rollout_generation SET note = 'edited', digest = repeat('0', 64) WHERE generation = 4"))
        .await
        .unwrap();
    fx.db.batch_execute(&unguard).await.unwrap();
    let refused = fx.start(options()).await.err().expect("fresh start on an invalid newest row");
    assert!(refused.to_string().contains("invalid"), "{refused}");

    a.shutdown().await.unwrap();
    b.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_runtime_role_can_read_and_report_but_never_write_a_generation() {
    let schema = format!("aip_rollout_role_{}", std::process::id());
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let role = format!("aip_rollout_rt_{}", std::process::id());
    let _cleanup = SchemaCleanup(vec![infra.clone()]);
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&rollout::ddl(&infra)).await.unwrap();
    let document = Document::parse(OPEN).unwrap();
    rollout::append(&db, &infra, &document, Some(0), "operator", "", None).await.unwrap();
    db.batch_execute(&format!(
        "DROP ROLE IF EXISTS {role}; CREATE ROLE {role}; GRANT USAGE ON SCHEMA {infra} TO {role}; \
         GRANT SELECT ON {infra}.aip_rollout_generation TO {role}; GRANT INSERT, UPDATE ON {infra}.aip_rollout_instances TO {role}"
    ))
    .await
    .unwrap();
    db.batch_execute(&format!("SET ROLE {role}")).await.unwrap();
    async {
        let rollout = Rollout::new(&schema, options()).unwrap();
        rollout.refresh(&db).await.expect("a read-only role can refresh");
        assert_eq!(rollout.generation(), 1);
        let write = rollout::append(&db, &infra, &document, None, "intruder", "", None).await;
        assert!(write.is_err(), "the runtime role must not append: {write:?}");
        // The failed append left the session usable and wrote nothing.
        let n: i64 = db.query_one(&format!("SELECT count(*) FROM {infra}.aip_rollout_generation"), &[]).await.unwrap().get(0);
        assert_eq!(n, 1);
    }
    .await;
    db.batch_execute("RESET ROLE").await.unwrap();
    db.batch_execute(&format!("DROP OWNED BY {role}; DROP ROLE {role}")).await.unwrap();
}
