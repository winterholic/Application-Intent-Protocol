//! JOB-07: `aip service jobs effects` resolves an UNKNOWN external effect without ever resending it. Real server, real
//! PostgreSQL, real Node and Python workers, a synthetic loopback provider that can stall or answer.
use aip_execution::integrations::{Broker, EndpointConfig};
use aip_service::{Command, Effects, Jobs, SettleEffect};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::id_wire::IdWire;
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{DeploymentFence, ReadExtensions, ServerOptions, WorkerLang, listen_with_infrastructure},
};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_EFFECTS_CLI_TEST_DATABASE";
const RESTRICTED_ENV: &str = "AIP_EFFECTS_CLI_TEST_RESTRICTED";
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-v6-transport/tests/fixtures");

struct Cleanup {
    schemas: Vec<(String, u32)>,
    role: Option<(String, u32)>,
    config: std::path::PathBuf,
    directory: std::path::PathBuf,
}
impl Cleanup {
    async fn claim_absent(db: &tokio_postgres::Client, schema: &str, infra: &str, role: &str) {
        for name in [schema, infra, role] {
            assert!(name.starts_with("aip_") && name.len() <= 63 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        }
        for name in [schema, infra] {
            assert!(db.query_one("SELECT to_regnamespace($1) IS NULL", &[&name]).await.unwrap().get::<_, bool>(0));
        }
        assert!(db.query_one("SELECT NOT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=$1)", &[&role]).await.unwrap().get::<_, bool>(0));
    }
    async fn record_schema(&mut self, db: &tokio_postgres::Client, name: &str) {
        let oid: u32 = db
            .query_one("SELECT oid FROM pg_namespace WHERE nspname=$1 AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)", &[&name])
            .await
            .unwrap()
            .get(0);
        self.schemas.push((name.into(), oid));
    }
    async fn role_oid(db: &tokio_postgres::Client, name: &str) -> u32 {
        db.query_one("SELECT oid FROM pg_roles WHERE rolname=$1", &[&name]).await.unwrap().get(0)
    }
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let psql = |sql: String| {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &sql]).output();
        };
        for (name, oid) in self.schemas.iter().rev() {
            // Require the exact objects successfully created by this fixture;
            // a failed setup never grants cleanup ownership of pre-existing names.
            psql(format!(
                "DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname='{name}' AND oid={oid}::oid AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)) THEN EXECUTE 'DROP SCHEMA {name} CASCADE'; END IF; END $$"
            ));
        }
        if let Some((name, oid)) = &self.role {
            psql(format!(
                "DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname='{name}' AND oid={oid}::oid) THEN EXECUTE 'DROP ROLE {name}'; END IF; END $$"
            ));
        }
        let _ = std::fs::remove_file(&self.config);
        let _ = std::fs::remove_dir(&self.directory);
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

async fn post(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer owner\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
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

async fn settled(addr: std::net::SocketAddr, fp: &str, id: &str) -> Value {
    for _ in 0..400 {
        let status = post(addr, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    idempotency_key: Option<String>,
}

/// `post_mode` 0: a POST is read and then never answered (the caller times out: UNKNOWN). 1: it answers 200.
/// GET `/status` answers whatever `lookup` holds.
struct Provider {
    post_mode: AtomicU8,
    lookup: Mutex<(u16, Value)>,
    seen: Mutex<Vec<Seen>>,
}

async fn serve_provider(listener: tokio::net::TcpListener, state: Arc<Provider>) {
    while let Ok((mut stream, _)) = listener.accept().await {
        let state = state.clone();
        tokio::spawn(async move {
            let mut request = Vec::new();
            let mut buffer = [0_u8; 2048];
            loop {
                let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(3), stream.read(&mut buffer)).await else { return };
                if n == 0 {
                    return;
                }
                request.extend_from_slice(&buffer[..n]);
                if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&request[..end]).to_string();
                    let lower = head.to_ascii_lowercase();
                    let length: usize = lower.lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |v| v.trim().parse().unwrap_or(0));
                    if request.len() >= end + 4 + length {
                        let first = head.lines().next().unwrap_or_default().to_owned();
                        let mut parts = first.split(' ');
                        let (method, path) = (parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned());
                        let key = lower.lines().find_map(|l| l.strip_prefix("idempotency-key:")).map(|v| v.trim().to_owned());
                        state.seen.lock().unwrap().push(Seen { method: method.clone(), path: path.clone(), idempotency_key: key });
                        let (status, body) = if method == "GET" {
                            let lookup = state.lookup.lock().unwrap().clone();
                            (lookup.0, lookup.1.to_string())
                        } else if state.post_mode.load(Ordering::SeqCst) == 0 {
                            tokio::time::sleep(Duration::from_secs(4)).await;
                            return;
                        } else {
                            (200, json!({"id":"ch_live"}).to_string())
                        };
                        let _ = stream
                            .write_all(
                                format!(
                                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                                    body.len()
                                )
                                .as_bytes(),
                            )
                            .await;
                        return;
                    }
                }
            }
        });
    }
}

fn sh_digest(text: &str) -> String {
    use std::fmt::Write;
    let out = std::process::Command::new("shasum")
        .args(["-a", "256"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut out = out;
    std::io::Write::write_all(&mut out.stdin.take().unwrap(), text.as_bytes()).unwrap();
    let result = out.wait_with_output().unwrap();
    let mut s = String::new();
    write!(s, "{}", String::from_utf8_lossy(&result.stdout).split_whitespace().next().unwrap()).unwrap();
    s
}

async fn effects(config: &std::path::Path, command: Effects) -> Result<Value, Value> {
    aip_service::run(Command::Jobs { config: config.to_path_buf(), command: Jobs::Effects { command } }).await
}
async fn retry(config: &std::path::Path, id: &str) -> Result<Value, Value> {
    aip_service::run(Command::Jobs { config: config.to_path_buf(), command: Jobs::Retry { id: id.to_owned() } }).await
}

fn settle_args(run: &str, key: &str, outcome: Option<&str>, reason: Option<&str>) -> SettleEffect {
    SettleEffect {
        run: run.into(),
        key: key.into(),
        outcome: outcome.map(Into::into),
        lookup: false,
        operator: "ops-alice".into(),
        reason: reason.map(Into::into),
        status: None,
        body: None,
        endpoint: None,
        effect_name: None,
        prefix: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_operator_settles_an_unknown_effect_and_the_job_continues_without_a_blind_resend() {
    aip_test_support::validate_database_url(DB).expect("exclusive dedicated fixture database");
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let schema = format!("aip_effects_cli_{nonce}");
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let role = format!("aip_effects_rt_{nonce}");
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    Cleanup::claim_absent(&db, &schema, &infra, &role).await;
    let directory = std::env::temp_dir().join(format!("aip-effects-cli-{nonce}"));
    let mut directory_builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        directory_builder.mode(0o700);
    }
    directory_builder.create(&directory).unwrap();
    let config_path = directory.join("service.json");
    let mut cleanup = Cleanup { schemas: vec![], role: None, config: config_path.clone(), directory };
    spike_v2_read::sqlgen::try_set_schema(&schema).unwrap();
    let facts = load_str(include_str!("../../../spikes/spike-v6-transport/tests/fixtures/job-breaker.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
    cleanup.record_schema(&db, &schema).await;
    // Create and record the isolated infrastructure schema explicitly, before
    // service startup. No settlement ledger is installed by this fixture.
    db.batch_execute(&format!("CREATE SCHEMA {infra}")).await.unwrap();
    cleanup.record_schema(&db, &infra).await;
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    // SAFETY: this test binary sets these variables before any other thread reads them.
    unsafe {
        std::env::set_var(DB_ENV, DB);
    }

    for (iteration, lang) in [WorkerLang::Node, WorkerLang::Python].into_iter().enumerate() {
        let provider = Arc::new(Provider { post_mode: AtomicU8::new(0), lookup: Mutex::new((404, json!({}))), seen: Mutex::new(Vec::new()) });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let provider_task = tokio::spawn(serve_provider(listener, provider.clone()));
        let integration = |name: &str, path: &str, method: &str, extra: Value| {
            let mut value = json!({"name":name,"url":format!("http://{address}{path}"),"method":method,"timeout_ms":1000,"max_request_bytes":4096,
                "max_response_bytes":4096,"allow_loopback":true,"dns_refresh_seconds":0});
            value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            value
        };
        let config = json!({"schema":schema,"database_url_env":DB_ENV,"migrate_database_url_env":RESTRICTED_ENV,
            "auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
            "workers":{"directory":format!("{FIXTURES}/job-retry"),"language":"node","integrations":[
                integration("crm","/crm","POST",json!({"status_lookup":{"endpoint":"crm.status","key_param":"key","applied_statuses":[200],
                    "applied_json_pointer":"/state","applied_values":["captured"],"not_applied_statuses":[404]}})),
                integration("crm.status","/status","GET",json!({"query_params":["key"]}))],
                "outbound_webhooks":[{"name":"delivery","signing_secret_env":"AIP_EFFECTS_CLI_TEST_WEBHOOK_SECRET","allow_loopback":true}]}});
        std::fs::write(&config_path, config.to_string()).unwrap();

        // The operator role; a restricted role is configured through the same variable for the negative case below.
        unsafe {
            std::env::set_var(RESTRICTED_ENV, DB);
        }

        let broker = Broker::new(vec![EndpointConfig {
            name: "crm".into(),
            url: format!("http://{address}/crm"),
            method: "POST".into(),
            timeout: Duration::from_secs(1),
            max_request_bytes: 4096,
            max_response_bytes: 4096,
            secret_header: None,
            resolved: vec![address],
            allow_loopback: true,
            allow_private_networks: false,
            circuit_breaker: None,
            oauth: None,
            query: None,
        }])
        .unwrap();
        let server = listen_with_infrastructure(
            facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            DB.into(),
            Some(ReadExtensions { lang, dir: format!("{FIXTURES}/job-retry").into() }),
            ServerOptions::default(),
            false,
            auth.clone(),
            Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
            Some(Arc::new(broker)),
            false,
            Infrastructure::default(),
        )
        .await
        .unwrap();
        let addr = server.address;
        let enqueue = |key: String| {
            let fp = fp.clone();
            async move {
                let queued = post(addr, "/jobs/enqueue", &fp, json!({"operation":"callout","input":{},"key":key,"delayMs":0})).await;
                queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned()
            }
        };

        // A. The first call stalls past the timeout: UNKNOWN, FAILED, never resent.
        let id = enqueue(format!("settle-applied-{lang:?}")).await;
        let status = settled(addr, &fp, &id).await;
        assert_eq!(
            (status["run"]["state"].as_str(), status["run"]["error"].as_str()),
            (Some("FAILED"), Some("WIRE.EFFECT_UNKNOWN")),
            "{lang:?}: {status}"
        );
        // The first explicit observation never installs the settlement ledger.
        let ledger_name = format!("{infra}.aip_effect_settlements");
        let ledger_before: bool = db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&ledger_name]).await.unwrap().get(0);
        if iteration == 0 {
            assert!(!ledger_before, "initial owned fixture must not already have a settlement ledger");
        }
        let initial_observed = effects(&config_path, Effects::List { run: Some(id.clone()), limit: 1, lookup: true }).await.unwrap();
        assert_eq!(initial_observed["effects"][0]["lookup"], json!({"status":"conclusive","outcome":"NOT_APPLIED","httpStatus":404}));
        assert_eq!(initial_observed["effects"][0]["state"], "UNKNOWN");
        assert_eq!(db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&ledger_name]).await.unwrap().get::<_, bool>(0), ledger_before);
        assert_eq!(retry(&config_path, &id).await.unwrap_err()["code"], "WIRE.EFFECT_UNKNOWN");
        let listed = effects(&config_path, Effects::List { run: Some(id.clone()), limit: 50, lookup: false }).await.unwrap();
        let rows = listed["effects"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{listed}");
        let key = rows[0]["effectKey"].as_str().unwrap().to_owned();
        assert!(key.starts_with("http.crm:"), "{key}");
        assert_eq!(
            (rows[0]["state"].as_str(), rows[0]["settleable"].as_bool(), rows[0]["endpoint"].as_str()),
            (Some("UNKNOWN"), Some(true), Some("crm")),
            "{listed}"
        );
        assert!(!listed.to_string().contains("business"), "the list carries no payload");
        assert_eq!(retry(&config_path, &id).await.unwrap_err()["code"], "WIRE.EFFECT_UNKNOWN");
        let original_key = provider.seen.lock().unwrap().iter().find(|s| s.method == "POST").and_then(|s| s.idempotency_key.clone()).unwrap();
        assert_eq!(original_key, sh_digest(&format!("aip-effect:crm:{id}:{key}")), "the provider key is derivable from run and effect key");
        let posts_before = provider.seen.lock().unwrap().iter().filter(|s| s.method == "POST").count();
        assert_eq!(posts_before, 1);

        // B. Refusals change nothing.
        let unresolved = || async {
            db.query_one(
                &format!("SELECT count(*) FROM {schema}.aip_effects WHERE state='UNKNOWN' AND result IS NULL AND run_id=$1::text::uuid"),
                &[&id],
            )
            .await
            .unwrap()
            .get::<_, i64>(0)
        };
        let ledger_before: i64 = match db.query_one(&format!("SELECT count(*) FROM {infra}.aip_effect_settlements"), &[]).await {
            Ok(row) => row.get(0),
            Err(_) => 0,
        };
        let refusals: Vec<(&str, SettleEffect, &str)> = vec![
            ("no reason", settle_args(&id, &key, Some("applied"), None), "BAD_EFFECT_SETTLEMENT"),
            (
                "blank operator",
                SettleEffect { operator: "  ".into(), status: Some(200), ..settle_args(&id, &key, Some("applied"), Some("seen in dashboard")) },
                "BAD_EFFECT_SETTLEMENT",
            ),
            ("applied without a status", settle_args(&id, &key, Some("applied"), Some("seen in dashboard")), "BAD_EFFECT_SETTLEMENT"),
            (
                "not-applied with a receipt",
                SettleEffect { status: Some(200), ..settle_args(&id, &key, Some("not-applied"), Some("never arrived")) },
                "BAD_EFFECT_SETTLEMENT",
            ),
            ("unknown outcome word", settle_args(&id, &key, Some("maybe"), Some("x")), "BAD_EFFECT_SETTLEMENT"),
            ("neither outcome nor lookup", settle_args(&id, &key, None, Some("x")), "BAD_EFFECT_SETTLEMENT"),
            ("both outcome and lookup", SettleEffect { lookup: true, ..settle_args(&id, &key, Some("applied"), Some("x")) }, "BAD_EFFECT_SETTLEMENT"),
            ("bad run id", SettleEffect { status: Some(200), ..settle_args("nope", &key, Some("applied"), Some("x")) }, "BAD_JOB_ID"),
            (
                "other run",
                SettleEffect { status: Some(200), ..settle_args("00000000-0000-4000-8000-000000000000", &key, Some("applied"), Some("x")) },
                "JOB_NOT_FOUND",
            ),
            (
                "other key",
                SettleEffect { status: Some(200), ..settle_args(&id, "http.crm:nonexistent", Some("applied"), Some("x")) },
                "EFFECT_NOT_FOUND",
            ),
            (
                "a data effect key",
                SettleEffect { status: Some(200), ..settle_args(&id, "apply.Order:abc", Some("applied"), Some("x")) },
                "EFFECT_NOT_SETTLEABLE",
            ),
        ];
        for (label, args, code) in refusals {
            let refused = effects(&config_path, Effects::Settle(args)).await.unwrap_err();
            assert_eq!(refused["code"], code, "{lang:?} {label}: {refused}");
            let rows: i64 = db.query_one(&format!("SELECT count(*) FROM {infra}.aip_effect_settlements"), &[]).await.map(|r| r.get(0)).unwrap_or(0);
            assert_eq!(rows, ledger_before, "{label} left a ledger row");
        }
        assert_eq!(unresolved().await, 1);

        // C. Authority: a role that cannot write the ledger cannot settle. Nothing changes.
        assert!(cleanup.role.is_none());
        assert!(db.query_one("SELECT NOT EXISTS(SELECT 1 FROM pg_roles WHERE rolname=$1)", &[&role]).await.unwrap().get::<_, bool>(0));
        db.batch_execute(&format!("CREATE ROLE {role} LOGIN")).await.unwrap();
        let role_oid = Cleanup::role_oid(&db, &role).await;
        cleanup.role = Some((role.clone(), role_oid));
        db.batch_execute(&format!(
            "GRANT USAGE ON SCHEMA {schema} TO {role}; GRANT SELECT,UPDATE ON {schema}.aip_effects,{schema}.aip_jobs TO {role}; \
             GRANT USAGE ON SCHEMA {infra} TO {role}; GRANT SELECT ON {infra}.aip_effect_settlements TO {role}"
        ))
        .await
        .unwrap();
        unsafe {
            std::env::set_var(RESTRICTED_ENV, DB.replace("user=runner", &format!("user={role}")));
        }
        let denied = effects(
            &config_path,
            Effects::Settle(SettleEffect { status: Some(200), ..settle_args(&id, &key, Some("applied"), Some("seen in dashboard")) }),
        )
        .await
        .unwrap_err();
        assert!(["EFFECTS_FAILED", "EFFECTS_UNAVAILABLE"].contains(&denied["code"].as_str().unwrap()), "{denied}");
        assert_eq!(unresolved().await, 1, "a role without ledger privileges leaves the effect unresolved");
        unsafe {
            std::env::set_var(RESTRICTED_ENV, DB);
        }
        assert_eq!(Cleanup::role_oid(&db, &role).await, role_oid, "fixture role identity changed");
        db.batch_execute(&format!("REVOKE ALL ON {schema}.aip_effects,{schema}.aip_jobs FROM {role}; REVOKE ALL ON SCHEMA {schema} FROM {role}; REVOKE ALL ON SCHEMA {infra} FROM {role}; REVOKE ALL ON {infra}.aip_effect_settlements FROM {role}; DROP ROLE {role}")).await.unwrap();
        cleanup.role = None;

        // D. Applied: the operator supplies the provider's receipt. Nothing is sent.
        let applied = effects(
            &config_path,
            Effects::Settle(SettleEffect {
                status: Some(200),
                body: Some("{\"id\":\"ch_dashboard\"}".into()),
                ..settle_args(&id, &key, Some("applied"), Some("charge ch_dashboard visible in the provider dashboard"))
            }),
        )
        .await
        .unwrap();
        assert_eq!((applied["outcome"].as_str(), applied["priorState"].as_str()), (Some("APPLIED"), Some("UNKNOWN")), "{applied}");
        assert_eq!(provider.seen.lock().unwrap().iter().filter(|s| s.method == "POST").count(), posts_before, "settling sends nothing");
        let again =
            effects(&config_path, Effects::Settle(SettleEffect { status: Some(200), ..settle_args(&id, &key, Some("applied"), Some("again")) }))
                .await
                .unwrap_err();
        assert_eq!(again["code"], "EFFECT_NOT_UNRESOLVED", "a settled effect cannot be settled twice: {again}");
        let history = effects(&config_path, Effects::History { run: Some(id.clone()), limit: 10 }).await.unwrap();
        let entry = &history["settlements"][0];
        assert_eq!(entry["operator"], "ops-alice");
        assert_eq!((entry["outcome"].as_str(), entry["priorState"].as_str()), (Some("APPLIED"), Some("UNKNOWN")));
        assert_eq!(entry["receipt"], json!({"status":200,"body":{"id":"ch_dashboard"},"retryAfterSeconds":null}));
        assert_eq!(history["settlements"].as_array().unwrap().len(), 1);
        let update = db.execute(&format!("UPDATE {infra}.aip_effect_settlements SET reason='x'"), &[]).await;
        let delete = db.execute(&format!("DELETE FROM {infra}.aip_effect_settlements"), &[]).await;
        assert!(update.is_err() && delete.is_err(), "the ledger is append-only");
        let listed = effects(&config_path, Effects::List { run: Some(id.clone()), limit: 50, lookup: false }).await.unwrap();
        assert!(listed["effects"].as_array().unwrap().is_empty(), "{listed}");

        // E. Redrive is the operator's explicit second step; the first call replays the receipt, the second goes out once.
        provider.post_mode.store(1, Ordering::SeqCst);
        assert_eq!(retry(&config_path, &id).await.unwrap()["state"], "QUEUED");
        let status = settled(addr, &fp, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &fp, json!({"id":id})).await;
        assert_eq!(result["output"], json!({"first":200,"second":"sent","replayed":200}), "{lang:?}: {result}");
        let posts: Vec<Seen> = provider.seen.lock().unwrap().iter().filter(|s| s.method == "POST").cloned().collect();
        assert_eq!(posts.len(), posts_before + 1, "{lang:?}: only the never-attempted second call went out: {posts:?}");
        assert!(posts.iter().skip(1).all(|p| p.idempotency_key.as_deref() != Some(original_key.as_str())), "the applied effect was not resent");

        // F. Not applied: the retry resends the same call under the same provider idempotency key.
        provider.post_mode.store(0, Ordering::SeqCst);
        let id2 = enqueue(format!("settle-not-applied-{lang:?}")).await;
        assert_eq!(settled(addr, &fp, &id2).await["run"]["error"], "WIRE.EFFECT_UNKNOWN");
        let key2 = effects(&config_path, Effects::List { run: Some(id2.clone()), limit: 5, lookup: false }).await.unwrap()["effects"][0]["effectKey"]
            .as_str()
            .unwrap()
            .to_owned();
        let stalled_key = sh_digest(&format!("aip-effect:crm:{id2}:{key2}"));
        let not_applied =
            effects(&config_path, Effects::Settle(settle_args(&id2, &key2, Some("not-applied"), Some("provider confirms no record of the request"))))
                .await
                .unwrap();
        assert_eq!(not_applied["outcome"], "NOT_APPLIED");
        provider.post_mode.store(1, Ordering::SeqCst);
        let before = provider.seen.lock().unwrap().iter().filter(|s| s.method == "POST").count();
        assert_eq!(retry(&config_path, &id2).await.unwrap()["state"], "QUEUED");
        assert_eq!(settled(addr, &fp, &id2).await["run"]["state"], "SUCCEEDED");
        let resent: Vec<Seen> = provider.seen.lock().unwrap().iter().filter(|s| s.method == "POST").skip(before).cloned().collect();
        assert_eq!(resent.len(), 2, "{lang:?}: the not-applied call and the second call: {resent:?}");
        assert_eq!(resent[0].idempotency_key.as_deref(), Some(stalled_key.as_str()), "{lang:?}: same provider idempotency key on the resend");

        // G. Provider status lookup: conclusive answers settle, inconclusive ones refuse.
        provider.post_mode.store(0, Ordering::SeqCst);
        let id3 = enqueue(format!("settle-lookup-{lang:?}")).await;
        assert_eq!(settled(addr, &fp, &id3).await["run"]["error"], "WIRE.EFFECT_UNKNOWN");
        let key3 = effects(&config_path, Effects::List { run: Some(id3.clone()), limit: 5, lookup: false }).await.unwrap()["effects"][0]["effectKey"]
            .as_str()
            .unwrap()
            .to_owned();
        // D-8 A: explicit bulk lookup may observe a whole bounded page, but
        // not settle, create a ledger entry, or resend a provider mutation.
        let digest_key = |name: &str| spike_v1_fixture::digest(&json!(name));
        let nested_key = format!("jobs.callout:{}/http.crm:{}", digest_key("parent"), digest_key("pending"));
        let undeclared = format!("http.other:{}", digest_key("undeclared"));
        let non_http = format!("apply.Memo:{}", digest_key("data"));
        let webhook = format!("http.delivery:{}", digest_key("delivery"));
        let terminal = format!("http.crm:{}", digest_key("terminal"));
        let malformed = [
            "http.crm:".to_owned(),
            format!("garbage/http.crm:{}", digest_key("prefix")),
            format!("jobs.callout:short/http.crm:{}", digest_key("parent")),
            format!("http.crm:{}", "A".repeat(64)),
        ];
        let mut extras =
            vec![(nested_key.clone(), "PENDING"), (undeclared.clone(), "UNKNOWN"), (non_http.clone(), "UNKNOWN"), (webhook.clone(), "UNKNOWN")];
        extras.extend(malformed.iter().cloned().map(|key| (key, "UNKNOWN")));
        for (key, state) in &extras {
            db.execute(
                &format!("INSERT INTO {schema}.aip_effects(run_id,effect_key,request_digest,state) VALUES($1::text::uuid,$2,'d',$3)"),
                &[&id3, key, state],
            )
            .await
            .unwrap();
        }
        db.execute(&format!("INSERT INTO {schema}.aip_effects(run_id,effect_key,request_digest,state,result) VALUES($1::text::uuid,$2,'d','SUCCEEDED','{{}}'::jsonb)"),
            &[&id3,&terminal]).await.unwrap();
        let snapshot = format!("SELECT jsonb_agg(to_jsonb(e) ORDER BY effect_key)::text FROM {schema}.aip_effects e WHERE run_id=$1::text::uuid");
        let before_rows: String = db.query_one(&snapshot, &[&id3]).await.unwrap().get(0);
        let before_job: String =
            db.query_one(&format!("SELECT to_jsonb(j)::text FROM {schema}.aip_jobs j WHERE id=$1::text::uuid"), &[&id3]).await.unwrap().get(0);
        let ledger_before = effects(&config_path, Effects::History { run: Some(id3.clone()), limit: 5 }).await.unwrap();
        let before_calls = provider.seen.lock().unwrap().len();
        assert!(effects(&config_path, Effects::List { run: Some(id3.clone()), limit: 0, lookup: true }).await.is_err());
        let ordinary = effects(&config_path, Effects::List { run: Some(id3.clone()), limit: 20, lookup: false }).await.unwrap();
        assert_eq!(ordinary["effects"].as_array().unwrap().len(), 1 + extras.len());
        assert!(ordinary["effects"].as_array().unwrap().iter().all(|row| row.get("lookup").is_none()));
        assert_eq!(provider.seen.lock().unwrap().len(), before_calls, "default list never contacts a provider");

        // Each eligible row receives exactly the provider key of its own
        // journal entry; invalid kind/no declaration are isolated, not a whole-page error.
        let expected_bulk_keys = [sh_digest(&format!("aip-effect:crm:{id3}:{key3}")), sh_digest(&format!("aip-effect:crm:{id3}:{nested_key}"))];
        for (status, body, expected) in [
            (200, json!({"state":"captured","private":"not-in-list"}), json!({"status":"conclusive","outcome":"APPLIED","httpStatus":200})),
            (404, json!({"private":"not-in-list"}), json!({"status":"conclusive","outcome":"NOT_APPLIED","httpStatus":404})),
            (200, json!({"state":"pending","private":"not-in-list"}), json!({"status":"inconclusive","code":"LOOKUP_INCONCLUSIVE"})),
            (500, json!({"private":"not-in-list"}), json!({"status":"inconclusive","code":"LOOKUP_INCONCLUSIVE"})),
        ] {
            *provider.lookup.lock().unwrap() = (status, body);
            let seen_before = provider.seen.lock().unwrap().len();
            let bulk = effects(&config_path, Effects::List { run: Some(id3.clone()), limit: 20, lookup: true }).await.unwrap();
            assert_eq!(bulk["ok"], true);
            assert!(!bulk.to_string().contains("not-in-list"));
            let mut stripped = bulk.clone();
            for row in stripped["effects"].as_array_mut().unwrap() {
                let lookup = row.as_object_mut().unwrap().remove("lookup").unwrap();
                match row["effectKey"].as_str().unwrap() {
                    value if value == key3 || value == nested_key => assert_eq!(lookup, expected),
                    value if value == undeclared => assert_eq!(lookup, json!({"status":"inconclusive","code":"LOOKUP_NOT_DECLARED"})),
                    value if value == non_http || value == webhook || malformed.iter().any(|key| key == value) => {
                        assert_eq!(lookup, json!({"status":"inconclusive","code":"EFFECT_NOT_SETTLEABLE"}))
                    }
                    other => panic!("unexpected listed effect {other}"),
                }
            }
            assert_eq!(stripped, ordinary, "only lookup observation changes output");
            let calls = provider.seen.lock().unwrap()[seen_before..].to_vec();
            assert_eq!(calls.len(), 2, "only eligible HTTP effects are queried once");
            assert!(calls.iter().all(|call| call.method == "GET"));
            for key in &expected_bulk_keys {
                assert_eq!(calls.iter().filter(|call| call.path.contains(&format!("key={key}"))).count(), 1);
            }
            assert_eq!(db.query_one(&snapshot, &[&id3]).await.unwrap().get::<_, String>(0), before_rows);
            assert_eq!(
                db.query_one(&format!("SELECT to_jsonb(j)::text FROM {schema}.aip_jobs j WHERE id=$1::text::uuid"), &[&id3])
                    .await
                    .unwrap()
                    .get::<_, String>(0),
                before_job
            );
            assert_eq!(effects(&config_path, Effects::History { run: Some(id3.clone()), limit: 5 }).await.unwrap(), ledger_before);
            assert_eq!(retry(&config_path, &id3).await.unwrap_err()["code"], "WIRE.EFFECT_UNKNOWN");
        }
        // An overlapping classification is inconclusive, not a guessed outcome.
        let original_config = std::fs::read(&config_path).unwrap();
        let mut overlapping: Value = serde_json::from_slice(&original_config).unwrap();
        let crm = overlapping["workers"]["integrations"].as_array_mut().unwrap().iter_mut().find(|i| i["name"] == "crm").unwrap();
        crm["status_lookup"]["not_applied_statuses"] = json!([200, 404]);
        std::fs::write(&config_path, overlapping.to_string()).unwrap();
        *provider.lookup.lock().unwrap() = (200, json!({"state":"captured"}));
        let overlap = effects(&config_path, Effects::List { run: Some(id3.clone()), limit: 20, lookup: true }).await;
        std::fs::write(&config_path, original_config).unwrap();
        let overlap = overlap.unwrap();
        assert_eq!(overlap["effects"].as_array().unwrap().iter().filter(|row| row["lookup"]["code"] == "LOOKUP_INCONCLUSIVE").count(), 2);
        assert_eq!(db.query_one(&snapshot, &[&id3]).await.unwrap().get::<_, String>(0), before_rows);
        assert_eq!(effects(&config_path, Effects::History { run: Some(id3.clone()), limit: 5 }).await.unwrap(), ledger_before);

        // Existing explicit single-effect settlement still uses the original
        // receipt and audit semantics; remove only the synthetic extra owned rows.
        for key in extras.iter().map(|(key, _)| key).chain(std::iter::once(&terminal)) {
            db.execute(&format!("DELETE FROM {schema}.aip_effects WHERE run_id=$1::text::uuid AND effect_key=$2"), &[&id3, key]).await.unwrap();
        }
        let single_before = provider.seen.lock().unwrap().len();
        let lookup_args = SettleEffect { lookup: true, ..settle_args(&id3, &key3, None, None) };
        *provider.lookup.lock().unwrap() = (200, json!({"state":"pending"}));
        let inconclusive = effects(&config_path, Effects::Settle(lookup_args.clone())).await.unwrap_err();
        assert_eq!(inconclusive["code"], "LOOKUP_INCONCLUSIVE", "{inconclusive}");
        *provider.lookup.lock().unwrap() = (500, json!({}));
        assert_eq!(effects(&config_path, Effects::Settle(lookup_args.clone())).await.unwrap_err()["code"], "LOOKUP_INCONCLUSIVE");
        let still: i64 = db
            .query_one(&format!("SELECT count(*) FROM {schema}.aip_effects WHERE state='UNKNOWN' AND run_id=$1::text::uuid"), &[&id3])
            .await
            .unwrap()
            .get(0);
        assert_eq!(still, 1, "an inconclusive lookup changes nothing");
        let asked: Vec<Seen> = provider.seen.lock().unwrap()[single_before..].iter().filter(|s| s.method == "GET").cloned().collect();
        let expected_key = sh_digest(&format!("aip-effect:crm:{id3}:{key3}"));
        assert!(asked.iter().all(|s| s.path.contains(&format!("key={expected_key}"))), "{asked:?}: the lookup names the exact provider request");
        *provider.lookup.lock().unwrap() = (200, json!({"state":"captured","id":"ch_found"}));
        let found = effects(&config_path, Effects::Settle(lookup_args.clone())).await.unwrap();
        assert_eq!(found["outcome"], "APPLIED", "{found}");
        let entry = &effects(&config_path, Effects::History { run: Some(id3.clone()), limit: 5 }).await.unwrap()["settlements"][0];
        assert_eq!(entry["evidence"]["lookup"]["endpoint"], "crm.status");
        assert_eq!(entry["evidence"]["lookup"]["status"], 200);
        assert_eq!(entry["receipt"]["body"]["id"], "ch_found");
        let no_declaration =
            effects(&config_path, Effects::Settle(SettleEffect { lookup: true, ..settle_args(&id3, "http.other:x", None, None) })).await.unwrap_err();
        assert_eq!(no_declaration["code"], "LOOKUP_NOT_DECLARED", "{no_declaration}");

        // H. A job that is not FAILED has no settleable effect.
        db.execute(&format!("UPDATE {schema}.aip_jobs SET state='RUNNING' WHERE id=$1::text::uuid"), &[&id2]).await.unwrap();
        db.execute(
            &format!("INSERT INTO {schema}.aip_effects(run_id,effect_key,request_digest,state) VALUES($1::text::uuid,'http.crm:live','d','UNKNOWN')"),
            &[&id2],
        )
        .await
        .unwrap();
        let seen_before = provider.seen.lock().unwrap().len();
        let observed_live = effects(&config_path, Effects::List { run: Some(id2.clone()), limit: 5, lookup: true }).await.unwrap();
        assert_eq!(observed_live["effects"][0]["lookup"], json!({"status":"inconclusive","code":"EFFECT_NOT_SETTLEABLE"}));
        assert_eq!(provider.seen.lock().unwrap().len(), seen_before, "non-FAILED run is never queried");
        let refused = effects(
            &config_path,
            Effects::Settle(SettleEffect { status: Some(200), ..settle_args(&id2, "http.crm:live", Some("applied"), Some("x")) }),
        )
        .await
        .unwrap_err();
        assert_eq!(refused["code"], "JOB_NOT_FAILED", "{refused}");
        db.execute(&format!("DELETE FROM {schema}.aip_effects WHERE effect_key='http.crm:live'"), &[]).await.unwrap();
        db.execute(&format!("UPDATE {schema}.aip_jobs SET state='SUCCEEDED' WHERE id=$1::text::uuid"), &[&id2]).await.unwrap();

        server.shutdown().await.unwrap();
        provider_task.abort();
        let _ = provider_task.await;
    }
}

#[test]
fn effects_list_lookup_is_an_explicit_cli_flag() {
    use clap::Parser;
    #[derive(clap::Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: Command,
    }
    for lookup in [false, true] {
        let mut args = vec!["service", "jobs", "--config", "fixture.json", "effects", "list", "--limit", "7"];
        if lookup {
            args.push("--lookup");
        }
        let parsed = TestCli::try_parse_from(args).unwrap();
        match parsed.command {
            Command::Jobs { command: Jobs::Effects { command: Effects::List { run, limit, lookup: selected } }, .. } => {
                assert!(run.is_none());
                assert_eq!(limit, 7);
                assert_eq!(selected, lookup);
            }
            _ => panic!("wrong parsed command"),
        }
    }
}

/** Worker-free operator evidence: the engine's actual managed table DDL and
 * job store produce the journal context. No Worker, Auto isolation override,
 * server listener, or provider mutation is invoked. Only the owned status
 * endpoint receives requests. Set AIP_D8_CLI_BIN to the exact linked CLI for
 * subprocess proof; otherwise exercise production service parsing/execution. */
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operator_bulk_lookup_observes_owned_journal_without_worker() {
    use aip_execution::{
        NewRun, Store,
        application_schema::{self, Features},
    };
    use clap::Parser;
    #[derive(Parser)]
    struct TestCli {
        #[command(subcommand)]
        command: Command,
    }
    const LOOKUP_DB_ENV: &str = "AIP_D8_OWNED_LOOKUP_DB";
    aip_test_support::validate_database_url(DB).expect("exclusive dedicated fixture database");
    let nonce = uuid::Uuid::new_v4().simple().to_string();
    let schema = format!("aip_d8_{nonce}");
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let role = format!("aip_d8_unused_{nonce}");
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    Cleanup::claim_absent(&db, &schema, &infra, &role).await;
    let directory = std::env::temp_dir().join(format!("aip-d8-owned-{nonce}"));
    let mut builder = std::fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&directory).unwrap();
    let config_path = directory.join("service.json");
    let mut cleanup = Cleanup { schemas: vec![], role: None, config: config_path.clone(), directory };
    db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
    cleanup.record_schema(&db, &schema).await;
    db.batch_execute(&format!("CREATE SCHEMA {infra}")).await.unwrap();
    cleanup.record_schema(&db, &infra).await;
    for statement in application_schema::ddl(&schema, Features { jobs: true, ..Default::default() }).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    let store = Store::new(schema.clone()).unwrap();
    let new_run = |key: &str| NewRun {
        owner: "owned-fixture".into(),
        actor: 1,
        grant: json!({}),
        operation: "callout".into(),
        contract: "fixture-contract".into(),
        deployment: "fixture-deployment".into(),
        implementation: "fixture-impl".into(),
        input: json!({}),
        key: key.into(),
        timeout_ms: 30_000,
        max_attempts: 2,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: None,
    };
    let failed = store.enqueue(&*db, new_run("failed")).await.unwrap();
    let lease = store.claim(&*db, "owned-operator-fixture").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), failed.id);
    assert!(store.fail(&*db, &lease, "WIRE.EFFECT_UNKNOWN").await.unwrap());
    let id = failed.id;
    let live = store.enqueue(&*db, new_run("live")).await.unwrap().id;
    let digest_key = |name: &str| spike_v1_fixture::digest(&json!(name));
    let unknown = format!("http.crm:{}", digest_key("unknown"));
    let nested = format!("jobs.callout:{}/http.crm:{}", digest_key("parent"), digest_key("pending"));
    let undeclared = format!("http.other:{}", digest_key("undeclared"));
    let webhook = format!("http.delivery:{}", digest_key("webhook"));
    let non_http = format!("apply.Memo:{}", digest_key("apply"));
    let terminal = format!("http.crm:{}", digest_key("terminal"));
    let live_key = format!("http.crm:{}", digest_key("live"));
    let malformed = [
        "http.crm:".to_owned(),
        format!("garbage/http.crm:{}", digest_key("prefix")),
        format!("jobs.callout:short/http.crm:{}", digest_key("short")),
        format!("http.crm:{}", "A".repeat(64)),
    ];
    let mut entries = vec![
        (unknown.clone(), "UNKNOWN"),
        (nested.clone(), "PENDING"),
        (undeclared.clone(), "UNKNOWN"),
        (webhook.clone(), "UNKNOWN"),
        (non_http.clone(), "UNKNOWN"),
    ];
    entries.extend(malformed.iter().cloned().map(|key| (key, "UNKNOWN")));
    for (key, state) in &entries {
        db.execute(
            &format!("INSERT INTO {schema}.aip_effects(run_id,effect_key,request_digest,state) VALUES($1::text::uuid,$2,'fixture',$3)"),
            &[&id, key, state],
        )
        .await
        .unwrap();
    }
    db.execute(&format!("INSERT INTO {schema}.aip_effects(run_id,effect_key,request_digest,state,result) VALUES($1::text::uuid,$2,'fixture','SUCCEEDED','{{}}'::jsonb)"), &[&id,&terminal]).await.unwrap();
    db.execute(
        &format!("INSERT INTO {schema}.aip_effects(run_id,effect_key,request_digest,state) VALUES($1::text::uuid,$2,'fixture','UNKNOWN')"),
        &[&live, &live_key],
    )
    .await
    .unwrap();

    let provider = Arc::new(Provider {
        post_mode: AtomicU8::new(1),
        lookup: Mutex::new((200, json!({"state":"captured","private":"redact-me"}))),
        seen: Mutex::new(Vec::new()),
    });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let provider_task = tokio::spawn(serve_provider(listener, provider.clone()));
    let integration = |name: &str, path: &str, method: &str, extra: Value| {
        let mut value = json!({"name":name,"url":format!("http://{address}{path}"),"method":method,"timeout_ms":1000,"max_request_bytes":4096,
            "max_response_bytes":4096,"allow_loopback":true,"dns_refresh_seconds":0});
        value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        value
    };
    let config = json!({"schema":schema,"database_url_env":LOOKUP_DB_ENV,"migrate_database_url_env":LOOKUP_DB_ENV,
        "auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
        "workers":{"directory":cleanup.directory,"language":"node","integrations":[
            integration("crm","/crm","POST",json!({"status_lookup":{"endpoint":"crm.status","key_param":"key","applied_statuses":[200],
                "applied_json_pointer":"/state","applied_values":["captured"],"not_applied_statuses":[404]}})),
            integration("crm.status","/status","GET",json!({"query_params":["key"]}))],
            "outbound_webhooks":[{"name":"delivery","signing_secret_env":"AIP_EFFECTS_CLI_TEST_WEBHOOK_SECRET","allow_loopback":true}]}});
    std::fs::write(&config_path, config.to_string()).unwrap();
    // SAFETY: only this test owns this distinct environment variable.
    unsafe {
        std::env::set_var(LOOKUP_DB_ENV, DB);
    }
    let binary = std::env::var_os("AIP_D8_CLI_BIN");
    let list = |run: String, limit: i64, lookup: bool| {
        let binary = binary.clone();
        let config_path = config_path.clone();
        async move {
            let mut args = vec![
                "jobs".to_owned(),
                "--config".into(),
                config_path.to_str().unwrap().into(),
                "effects".into(),
                "list".into(),
                "--run".into(),
                run,
                "--limit".into(),
                limit.to_string(),
            ];
            if lookup {
                args.push("--lookup".into());
            }
            if let Some(binary) = binary {
                let output = tokio::task::spawn_blocking(move || {
                    std::process::Command::new(binary).arg("service").args(args).env(LOOKUP_DB_ENV, DB).output().unwrap()
                })
                .await
                .unwrap();
                if output.status.success() {
                    Ok(serde_json::from_slice::<Value>(&output.stdout).expect("actual CLI JSON"))
                } else {
                    Err(json!({"exit":output.status.code()}))
                }
            } else {
                let parsed = TestCli::try_parse_from(std::iter::once("service".to_owned()).chain(args)).unwrap();
                aip_service::run(parsed.command).await
            }
        }
    };
    let ledger = format!("{infra}.aip_effect_settlements");
    let effect_snapshot = format!("SELECT jsonb_agg(to_jsonb(e) ORDER BY run_id,effect_key)::text FROM {schema}.aip_effects e");
    let job_snapshot = format!("SELECT jsonb_agg(to_jsonb(j) ORDER BY id)::text FROM {schema}.aip_jobs j");
    let snapshot = |sql: String| {
        let db = &db;
        async move { db.query_one(&sql, &[]).await.unwrap().get::<_, String>(0) }
    };
    let effects_before = snapshot(effect_snapshot.clone()).await;
    let jobs_before = snapshot(job_snapshot.clone()).await;
    assert!(!db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&ledger]).await.unwrap().get::<_, bool>(0));
    assert!(list(id.clone(), 0, true).await.is_err());
    assert!(provider.seen.lock().unwrap().is_empty());
    let first = list(id.clone(), 20, true).await.unwrap();
    assert_eq!(first["effects"].as_array().unwrap().len(), entries.len());
    assert_eq!(first["effects"].as_array().unwrap().iter().filter(|row| row["lookup"]["outcome"] == "APPLIED").count(), 2);
    assert_eq!(provider.seen.lock().unwrap().len(), 2);
    assert!(!db.query_one("SELECT to_regclass($1) IS NOT NULL", &[&ledger]).await.unwrap().get::<_, bool>(0));
    assert_eq!(snapshot(effect_snapshot.clone()).await, effects_before);
    assert_eq!(snapshot(job_snapshot.clone()).await, jobs_before);

    let before = provider.seen.lock().unwrap().len();
    let ordinary = list(id.clone(), 20, false).await.unwrap();
    assert_eq!(ordinary["effects"].as_array().unwrap().len(), entries.len());
    assert!(ordinary["effects"].as_array().unwrap().iter().all(|row| row.get("lookup").is_none()));
    assert_eq!(provider.seen.lock().unwrap().len(), before);
    let ledger_snapshot = format!("SELECT COALESCE(jsonb_agg(to_jsonb(l) ORDER BY id),'[]'::jsonb)::text FROM {ledger} l");
    let ledger_before = snapshot(ledger_snapshot.clone()).await;
    assert_eq!(ledger_before, "[]");
    let keys = [sh_digest(&format!("aip-effect:crm:{id}:{unknown}")), sh_digest(&format!("aip-effect:crm:{id}:{nested}"))];
    for (status, body, expected) in [
        (200, json!({"state":"captured","private":"redact-me"}), json!({"status":"conclusive","outcome":"APPLIED","httpStatus":200})),
        (404, json!({"private":"redact-me"}), json!({"status":"conclusive","outcome":"NOT_APPLIED","httpStatus":404})),
        (200, json!({"state":"pending","private":"redact-me"}), json!({"status":"inconclusive","code":"LOOKUP_INCONCLUSIVE"})),
        (500, json!({"private":"redact-me"}), json!({"status":"inconclusive","code":"LOOKUP_INCONCLUSIVE"})),
    ] {
        *provider.lookup.lock().unwrap() = (status, body);
        let before = provider.seen.lock().unwrap().len();
        let mut bulk = list(id.clone(), 20, true).await.unwrap();
        assert!(!bulk.to_string().contains("redact-me"));
        for row in bulk["effects"].as_array_mut().unwrap() {
            let observation = row.as_object_mut().unwrap().remove("lookup").unwrap();
            let key = row["effectKey"].as_str().unwrap();
            if key == unknown || key == nested {
                assert_eq!(observation, expected);
            } else if key == undeclared {
                assert_eq!(observation, json!({"status":"inconclusive","code":"LOOKUP_NOT_DECLARED"}));
            } else {
                assert!(key == webhook || key == non_http || malformed.iter().any(|item| item == key));
                assert_eq!(observation, json!({"status":"inconclusive","code":"EFFECT_NOT_SETTLEABLE"}));
            }
        }
        assert_eq!(bulk, ordinary);
        let calls = provider.seen.lock().unwrap()[before..].to_vec();
        assert_eq!(calls.len(), 2);
        assert!(calls.iter().all(|call| call.method == "GET" && call.idempotency_key.is_none()));
        for key in &keys {
            assert_eq!(calls.iter().filter(|call| call.path == format!("/status?key={key}")).count(), 1);
        }
        assert_eq!(snapshot(effect_snapshot.clone()).await, effects_before);
        assert_eq!(snapshot(job_snapshot.clone()).await, jobs_before);
        assert_eq!(snapshot(ledger_snapshot.clone()).await, ledger_before);
    }
    let before = provider.seen.lock().unwrap().len();
    let live_result = list(live, 5, true).await.unwrap();
    assert_eq!(live_result["effects"][0]["lookup"], json!({"status":"inconclusive","code":"EFFECT_NOT_SETTLEABLE"}));
    assert_eq!(provider.seen.lock().unwrap().len(), before);
    assert!(provider.seen.lock().unwrap().iter().all(|call| call.method == "GET"));
    assert_eq!(snapshot(effect_snapshot).await, effects_before);
    assert_eq!(snapshot(job_snapshot).await, jobs_before);
    assert_eq!(snapshot(ledger_snapshot).await, ledger_before);
    provider_task.abort();
    let _ = provider_task.await;
}
