//! JOB-02 regression net for the guarantee that an effect whose outcome is unknown is never resent by the platform and stays
//! unknown until an operator settles it. Real PostgreSQL, the real `aip service jobs` commands, and (last test) the real server
//! claim loop. Journal rows are written by the test; the Worker is involved in only one scenario, whose first step is the real
//! Worker-produced UNKNOWN of `job_effects_cli.rs`.
//!
//! 1. The effect-journal state x `jobs list`/`jobs retry` matrix (which receipts count as unresolved).
//! 2. The operator sequence on a run with unresolved effects, with a provider that records every request it receives.
//! 3. The server: runs that are refused before any Worker starts (changed deployment or implementation) never retry, and a
//!    recovered or forcibly redriven run with an unknown effect fails as unknown without a second provider request, across a
//!    restart of the server.
use aip_execution::integrations::{Broker, EndpointConfig};
use aip_execution::{NewRun, Store};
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
const DB_ENV: &str = "AIP_JOB_UNKNOWN_CLI_TEST_DATABASE";
const FIXTURES: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-v6-transport/tests/fixtures");
/// `spike_v2_read::sqlgen` fixes one schema per process, so the tests of this file take turns on that one schema.
static SCHEMA_TURN: Mutex<()> = Mutex::new(());

struct Fixture {
    schema: String,
    infra: String,
    config: std::path::PathBuf,
    facts: Value,
    db: spike_v2_read::OwnedConnection,
    store: Store,
    _turn: std::sync::MutexGuard<'static, ()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let psql = |sql: String| {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &sql]).output();
        };
        psql(format!("DROP SCHEMA IF EXISTS {} CASCADE", self.schema));
        psql(format!("DROP SCHEMA IF EXISTS {} CASCADE", self.infra));
        let _ = std::fs::remove_file(&self.config);
    }
}

impl Fixture {
    async fn new(integrations: Value) -> Self {
        let turn = SCHEMA_TURN.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let schema = format!("aip_jobunk_{}", std::process::id());
        let infra = aip_execution::infrastructure_schema(&schema).unwrap();
        for name in [&schema, &infra] {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {name} CASCADE")]).output();
        }
        let config = std::env::temp_dir().join(format!("{schema}.json"));
        // SAFETY: every test sets the same value and no thread reads it concurrently with a different one.
        unsafe { std::env::set_var(DB_ENV, DB) };
        spike_v2_read::sqlgen::try_set_schema(&schema).unwrap();
        let facts = load_str(include_str!("../../../spikes/spike-v6-transport/tests/fixtures/job-breaker.aip"), Form::A).unwrap().execution;
        aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        db.batch_execute(&format!(
            "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
        ))
        .await
        .unwrap();
        std::fs::write(
            &config,
            json!({"schema":schema,"database_url_env":DB_ENV,
                "auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},
                "workers":{"directory":format!("{FIXTURES}/job-retry"),"language":"node","integrations":integrations}})
            .to_string(),
        )
        .unwrap();
        let store = Store::new(&schema).unwrap();
        Self { schema, infra, config, facts, db, store, _turn: turn }
    }

    fn deployment(&self) -> String {
        spike_v1_fixture::digest(&self.facts)
    }

    fn fingerprint(&self) -> String {
        spike_v5_sdk::contract_fingerprint_with_all_extensions(&self.facts, IdWire::SafeNumber)
    }

    fn run_request(&self, key: &str) -> NewRun {
        NewRun {
            owner: "test|owner".into(),
            actor: 1,
            grant: json!({"issuer":"test","subject":"owner"}),
            operation: "callout".into(),
            contract: self.fingerprint(),
            deployment: self.deployment(),
            implementation: "impl".into(),
            input: json!({}),
            key: key.into(),
            timeout_ms: 10_000,
            max_attempts: 3,
            ttl_ms: 86_400_000,
            delay_ms: 0,
            trace_id: None,
        }
    }

    /// A run that ended FAILED through the store, with the given journal rows.
    async fn failed_run(&self, key: &str, code: &str, effects: &[(&str, &str, Option<Value>)]) -> String {
        let run = self.store.enqueue(&*self.db, self.run_request(key)).await.unwrap();
        let lease = self.store.claim(&*self.db, "worker").await.unwrap().unwrap();
        assert_eq!(lease.run_id.to_string(), run.id);
        assert!(self.store.fail(&*self.db, &lease, code).await.unwrap());
        for (effect_key, state, result) in effects {
            self.effect(&run.id, effect_key, state, result.clone()).await;
        }
        run.id
    }

    async fn effect(&self, run: &str, key: &str, state: &str, result: Option<Value>) {
        let schema = &self.schema;
        // Every NOT NULL column without a default, so the fixture follows the real journal table.
        let required: Vec<String> = self
            .db
            .query(
                "SELECT column_name::text FROM information_schema.columns WHERE table_schema=$1 AND table_name='aip_effects' AND is_nullable='NO' AND column_default IS NULL",
                &[schema],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect();
        let mut names = vec!["result".to_owned()];
        let mut values = vec!["$4::jsonb".to_owned()];
        for column in &required {
            let value = match column.as_str() {
                "run_id" => "$1::text::uuid".to_owned(),
                "effect_key" => "$2".to_owned(),
                "state" => "$3".to_owned(),
                "kind" => "'http'".to_owned(),
                "request_digest" => "'digest-1'".to_owned(),
                other => format!("'{other}'"),
            };
            names.push(column.clone());
            values.push(value);
        }
        self.db
            .execute(&format!("INSERT INTO {schema}.aip_effects({}) VALUES({})", names.join(","), values.join(",")), &[&run, &key, &state, &result])
            .await
            .unwrap();
    }

    async fn journal(&self, run: &str) -> Vec<(String, String, Option<Value>)> {
        self.db
            .query(
                &format!("SELECT effect_key,state,result FROM {}.aip_effects WHERE run_id=$1::text::uuid ORDER BY effect_key", self.schema),
                &[&run],
            )
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get(1), row.get(2)))
            .collect()
    }

    async fn job(&self, run: &str) -> (String, Option<String>, i32, i64) {
        let row = self
            .db
            .query_one(&format!("SELECT state,error,attempt,lease_epoch FROM {}.aip_jobs WHERE id=$1::text::uuid", self.schema), &[&run])
            .await
            .unwrap();
        (row.get(0), row.get(1), row.get(2), row.get(3))
    }

    async fn cli(&self, command: Jobs) -> Result<Value, Value> {
        aip_service::run(Command::Jobs { config: self.config.clone(), command }).await
    }

    async fn effects(&self, command: Effects) -> Result<Value, Value> {
        self.cli(Jobs::Effects { command }).await
    }

    async fn listed(&self) -> std::collections::BTreeMap<String, Value> {
        let listed = self.cli(Jobs::List { state: None, operation: None, limit: 500 }).await.unwrap();
        listed["jobs"].as_array().unwrap().iter().map(|job| (job["id"].as_str().unwrap().to_owned(), job.clone())).collect()
    }
}

fn settle(run: &str, key: &str, outcome: Option<&str>, reason: Option<&str>) -> SettleEffect {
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

// ---------------------------------------------------------------------------------------------------------------------
// 1. Which journal rows make a FAILED run unredrivable
// ---------------------------------------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unresolved_journal_row_blocks_the_operator_retry_and_a_settled_one_does_not() {
    let fixture = Fixture::new(json!([])).await;
    let applied = json!({"status":200,"body":{"id":"ch_1"},"retryAfterSeconds":null});
    let not_sent = json!({"code":"WIRE.CIRCUIT_OPEN","retryableHttp":true});
    let rejected = json!({"code":"WIRE.INTEGRATION_AUTH_FAILED"});
    // (label, stored state, stored result, unresolved while the result window is open, unresolved after it ended)
    let rows: Vec<(&str, &str, Option<Value>, bool, bool)> = vec![
        ("pending, no receipt", "PENDING", None, true, true),
        ("unknown, no receipt", "UNKNOWN", None, true, true),
        ("unknown state with a result", "UNKNOWN", Some(json!({"status":200})), true, true),
        ("succeeded without a receipt", "SUCCEEDED", None, true, false),
        ("failed without a receipt", "FAILED", None, true, false),
        ("failed, receipt says effect unknown", "FAILED", Some(json!({"code":"WIRE.EFFECT_UNKNOWN"})), true, false),
        ("failed, receipt says commit unknown", "FAILED", Some(json!({"code":"WIRE.COMMIT_UNKNOWN"})), true, false),
        ("failed, receipt says cancellation unconfirmed", "FAILED", Some(json!({"code":"WIRE.CANCELLATION_UNCONFIRMED"})), true, false),
        ("failed, empty code", "FAILED", Some(json!({"code":""})), true, false),
        ("failed, code is not text", "FAILED", Some(json!({"code":5})), true, false),
        ("succeeded, receipt", "SUCCEEDED", Some(applied), false, false),
        ("failed, certain not sent", "FAILED", Some(not_sent), false, false),
        ("failed, provider auth refused", "FAILED", Some(rejected), false, false),
    ];
    let mut window_open = vec![];
    let mut window_over = vec![];
    for (index, (label, state, result, open, over)) in rows.iter().enumerate() {
        let key = format!("http.crm:row-{index}");
        let id = fixture.failed_run(&format!("open-{index}"), "WIRE.EFFECT_UNKNOWN", &[(&key, state, result.clone())]).await;
        window_open.push((label, id, *open));
        let id = fixture.failed_run(&format!("over-{index}"), "WIRE.EFFECT_UNKNOWN", &[(&key, state, result.clone())]).await;
        fixture
            .db
            .execute(
                &format!("UPDATE {}.aip_jobs SET result_expires_at=clock_timestamp()-interval '1 second' WHERE id=$1::text::uuid", fixture.schema),
                &[&id],
            )
            .await
            .unwrap();
        window_over.push((label, id, *over));
    }
    let listed = fixture.listed().await;
    for (label, id, unresolved) in window_open.iter().chain(window_over.iter()) {
        let job = &listed[id];
        assert_eq!(job["unsettledEffects"], i64::from(*unresolved), "{label}: {job}");
    }
    for (label, id, unresolved) in &window_open {
        assert_eq!(listed[id]["redrivable"], !*unresolved, "{label}");
        let journal = fixture.journal(id).await;
        let outcome = fixture.cli(Jobs::Retry { id: id.clone() }).await;
        if *unresolved {
            assert_eq!(outcome.unwrap_err()["code"], "WIRE.EFFECT_UNKNOWN", "{label}");
            assert_eq!(fixture.job(id).await.0, "FAILED", "{label}: a refused retry leaves the run FAILED");
        } else {
            assert_eq!(outcome.unwrap()["state"], "QUEUED", "{label}");
            assert_eq!(fixture.job(id).await.0, "QUEUED");
        }
        assert_eq!(fixture.journal(id).await, journal, "{label}: the command never edits the journal");
    }
    for (label, id, unresolved) in &window_over {
        let journal = fixture.journal(id).await;
        let outcome = fixture.cli(Jobs::Retry { id: id.clone() }).await.unwrap_err();
        // After the result window the payload is gone, so only the uncertainty decides which refusal the operator sees.
        assert_eq!(outcome["code"], if *unresolved { "WIRE.EFFECT_UNKNOWN" } else { "JOB_EXPIRED" }, "{label}");
        assert_eq!(fixture.journal(id).await, journal);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_run_is_listed_with_counts_only_and_a_retry_is_refused_for_other_deployments_and_non_failed_runs() {
    let fixture = Fixture::new(json!([])).await;
    let unknown = fixture.failed_run("a", "WIRE.EFFECT_UNKNOWN", &[("http.crm:a", "UNKNOWN", None), ("http.crm:b", "PENDING", None)]).await;
    let plain = fixture.failed_run("b", "WIRE.JOB_FAILED", &[]).await;
    let queued = fixture.store.enqueue(&*fixture.db, fixture.run_request("c")).await.unwrap().id;
    let mut other_deployment = fixture.run_request("d");
    other_deployment.deployment = "an-older-deployment".into();
    let older = fixture.store.enqueue(&*fixture.db, other_deployment).await.unwrap().id;
    let lease = fixture.store.claim(&*fixture.db, "worker").await.unwrap().unwrap();
    assert_eq!(lease.run_id.to_string(), queued, "oldest queued run first");
    let lease2 = fixture.store.claim(&*fixture.db, "worker").await.unwrap().unwrap();
    assert_eq!(lease2.run_id.to_string(), older);
    assert!(fixture.store.fail(&*fixture.db, &lease2, "WIRE.JOB_FAILED").await.unwrap());

    let listed = fixture.listed().await;
    assert_eq!(listed[&unknown]["unsettledEffects"], 2, "{}", listed[&unknown]);
    assert_eq!(
        (listed[&unknown]["redrivable"].as_bool(), listed[&plain]["redrivable"].as_bool(), listed[&older]["redrivable"].as_bool()),
        (Some(false), Some(true), Some(false)),
        "unresolved effects and another deployment both make a run not redrivable"
    );
    assert_eq!((listed[&queued]["state"].as_str(), listed[&queued]["redrivable"].as_bool()), (Some("RUNNING"), Some(false)));
    assert!(!serde_json::to_string(&listed).unwrap().contains("issuer"), "no grant in the listing");
    for bad in [0, 501, -3] {
        assert_eq!(fixture.cli(Jobs::List { state: None, operation: None, limit: bad }).await.unwrap_err()["code"], "BAD_JOBS_QUERY", "limit {bad}");
    }
    assert_eq!(
        fixture.cli(Jobs::List { state: Some("FAILED".into()), operation: Some("callout".into()), limit: 1 }).await.unwrap()["jobs"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        fixture.cli(Jobs::List { state: Some("FAILED".into()), operation: Some("nothing".into()), limit: 50 }).await.unwrap()["jobs"]
            .as_array()
            .unwrap()
            .len(),
        0
    );

    assert_eq!(fixture.cli(Jobs::Retry { id: older.clone() }).await.unwrap_err()["code"], "WIRE.DEPLOYMENT_CHANGED");
    assert_eq!(fixture.cli(Jobs::Retry { id: queued.clone() }).await.unwrap_err()["code"], "JOB_NOT_FAILED", "a running run is not redriven");
    assert_eq!(fixture.cli(Jobs::Retry { id: "00000000-0000-4000-8000-000000000000".into() }).await.unwrap_err()["code"], "JOB_NOT_FOUND");
    assert_eq!(fixture.cli(Jobs::Retry { id: unknown.clone() }).await.unwrap_err()["code"], "WIRE.EFFECT_UNKNOWN");
    // The plain failure is redriven as the same run with a fresh budget; a second redrive is refused.
    let before = fixture.job(&plain).await;
    assert_eq!(before.2, 1);
    assert_eq!(fixture.cli(Jobs::Retry { id: plain.clone() }).await.unwrap()["state"], "QUEUED");
    let after = fixture.job(&plain).await;
    assert_eq!((after.0.as_str(), after.1, after.2, after.3), ("QUEUED", None, 0, before.3), "same run, attempts reset, fence epoch kept");
    assert_eq!(fixture.cli(Jobs::Retry { id: plain }).await.unwrap_err()["code"], "JOB_NOT_FAILED");
}

// ---------------------------------------------------------------------------------------------------------------------
// 2. The operator sequence, against a provider that records every request
// ---------------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
}

/// `post_mode` 0: a POST is read and never answered (the caller times out: UNKNOWN). 1: it answers 200. GET answers `lookup`.
struct Provider {
    post_mode: AtomicU8,
    lookup: Mutex<(u16, Value)>,
    seen: Mutex<Vec<Seen>>,
}

impl Provider {
    fn count(&self, method: &str) -> usize {
        self.seen.lock().unwrap().iter().filter(|seen| seen.method == method).count()
    }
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
                let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                let head = String::from_utf8_lossy(&request[..end]).to_string();
                let length: usize =
                    head.to_ascii_lowercase().lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |v| v.trim().parse().unwrap_or(0));
                if request.len() < end + 4 + length {
                    continue;
                }
                let first = head.lines().next().unwrap_or_default().to_owned();
                let mut parts = first.split(' ');
                let (method, path) = (parts.next().unwrap_or_default().to_owned(), parts.next().unwrap_or_default().to_owned());
                state.seen.lock().unwrap().push(Seen { method: method.clone(), path });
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
        });
    }
}

fn integrations(address: std::net::SocketAddr) -> Value {
    let endpoint = |name: &str, path: &str, method: &str, extra: Value| {
        let mut value = json!({"name":name,"url":format!("http://{address}{path}"),"method":method,"timeout_ms":1000,"max_request_bytes":4096,
            "max_response_bytes":4096,"allow_loopback":true,"dns_refresh_seconds":0});
        value.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        value
    };
    json!([
        endpoint(
            "crm",
            "/crm",
            "POST",
            json!({"status_lookup":{"endpoint":"crm.status","key_param":"key","applied_statuses":[200],"applied_json_pointer":"/state","applied_values":["captured"],"not_applied_statuses":[404]}})
        ),
        endpoint("crm.status", "/status", "GET", json!({"query_params":["key"]})),
    ])
}

async fn provider() -> (Arc<Provider>, std::net::SocketAddr, tokio::task::JoinHandle<()>) {
    let state = Arc::new(Provider { post_mode: AtomicU8::new(0), lookup: Mutex::new((404, json!({}))), seen: Mutex::new(Vec::new()) });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    (state.clone(), address, tokio::spawn(serve_provider(listener, state)))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_operator_sequence_settles_each_unknown_effect_explicitly_and_the_platform_sends_nothing() {
    let (provider, address, task) = provider().await;
    let fixture = Fixture::new(integrations(address)).await;
    let id = fixture.failed_run("sequence", "WIRE.EFFECT_UNKNOWN", &[("http.crm:a", "PENDING", None), ("http.crm:b", "UNKNOWN", None)]).await;
    let epoch = fixture.job(&id).await.3;

    let listed = fixture.effects(Effects::List { run: Some(id.clone()), limit: 50, lookup: false }).await.unwrap();
    let rows = listed["effects"].as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|row| (row["effectKey"].as_str().unwrap(), row["state"].as_str().unwrap(), row["settleable"].as_bool().unwrap()))
            .collect::<Vec<_>>(),
        [("http.crm:a", "PENDING", true), ("http.crm:b", "UNKNOWN", true)]
    );
    assert_eq!(fixture.cli(Jobs::Retry { id: id.clone() }).await.unwrap_err()["code"], "WIRE.EFFECT_UNKNOWN");
    assert!(fixture.effects(Effects::Settle(settle(&id, "http.crm:a", None, None))).await.is_err(), "neither outcome nor lookup");
    // Every refusal leaves every row unresolved and writes no ledger entry.
    let untouched = fixture.journal(&id).await;
    let refusals = [
        ("reason missing", SettleEffect { status: Some(200), ..settle(&id, "http.crm:a", Some("applied"), None) }, "BAD_EFFECT_SETTLEMENT"),
        ("receipt missing for applied", settle(&id, "http.crm:a", Some("applied"), Some("seen")), "BAD_EFFECT_SETTLEMENT"),
        ("unknown key", SettleEffect { status: Some(200), ..settle(&id, "http.crm:zzz", Some("applied"), Some("seen")) }, "EFFECT_NOT_FOUND"),
        (
            "data effect key",
            SettleEffect { status: Some(200), ..settle(&id, "apply.Order:x", Some("applied"), Some("seen")) },
            "EFFECT_NOT_SETTLEABLE",
        ),
    ];
    for (label, args, code) in refusals {
        assert_eq!(fixture.effects(Effects::Settle(args)).await.unwrap_err()["code"], code, "{label}");
    }
    assert_eq!(fixture.journal(&id).await, untouched);
    assert!(fixture.effects(Effects::History { run: Some(id.clone()), limit: 10 }).await.unwrap()["settlements"].as_array().unwrap().is_empty());

    // A lookup that cannot decide changes nothing, however often it is asked.
    for (status, body) in [(200, json!({"state":"pending"})), (500, json!({})), (200, json!({"state":"captured","extra":true})), (503, json!({}))] {
        *provider.lookup.lock().unwrap() = (status, body.clone());
        let lookup = SettleEffect { lookup: true, ..settle(&id, "http.crm:a", None, None) };
        let outcome = fixture.effects(Effects::Settle(lookup)).await;
        if status == 200 && body["state"] == "captured" {
            // A conclusive answer settles as applied and records the provider evidence in the ledger.
            assert_eq!(outcome.unwrap()["outcome"], "APPLIED");
            break;
        }
        assert_eq!(outcome.unwrap_err()["code"], "LOOKUP_INCONCLUSIVE", "{status} {body}");
        assert_eq!(fixture.journal(&id).await, untouched, "an inconclusive lookup leaves the effect unknown");
    }
    assert_eq!(fixture.journal(&id).await[0].1, "SUCCEEDED", "the conclusive lookup settled the first effect");
    assert_eq!(
        fixture.cli(Jobs::Retry { id: id.clone() }).await.unwrap_err()["code"],
        "WIRE.EFFECT_UNKNOWN",
        "one settled effect does not free the run"
    );
    assert_eq!(fixture.listed().await[&id]["unsettledEffects"], 1);

    // The second effect: the provider says it never saw the request (declared not-applied status): reopened, not resent.
    *provider.lookup.lock().unwrap() = (404, json!({}));
    let second = fixture.effects(Effects::Settle(SettleEffect { lookup: true, ..settle(&id, "http.crm:b", None, None) })).await.unwrap();
    assert_eq!(second["outcome"], "NOT_APPLIED");
    let journal = fixture.journal(&id).await;
    assert_eq!(journal[1].1, "FAILED");
    assert_eq!(journal[1].2, Some(json!({"code":"WIRE.DELIVERY_FAILED","retryableHttp":true})), "the marker a later explicit redrive reopens");
    let again = SettleEffect { status: Some(200), ..settle(&id, "http.crm:b", Some("applied"), Some("again")) };
    assert_eq!(
        fixture.effects(Effects::Settle(again)).await.unwrap_err()["code"],
        "EFFECT_NOT_UNRESOLVED",
        "a settled effect cannot be settled twice"
    );
    let ledger = fixture.effects(Effects::History { run: Some(id.clone()), limit: 10 }).await.unwrap();
    assert_eq!(ledger["settlements"].as_array().unwrap().len(), 2, "each settlement is one audit row");
    assert!(fixture.db.execute(&format!("DELETE FROM {}.aip_effect_settlements", fixture.infra), &[]).await.is_err(), "the ledger is append-only");

    // Only now may the operator redrive: same run, same key, same journal, attempts reset, fence epoch kept.
    let listed = fixture.listed().await;
    assert_eq!((listed[&id]["unsettledEffects"].as_i64(), listed[&id]["redrivable"].as_bool()), (Some(0), Some(true)));
    assert_eq!(fixture.cli(Jobs::Retry { id: id.clone() }).await.unwrap()["state"], "QUEUED");
    let after = fixture.job(&id).await;
    assert_eq!((after.0.as_str(), after.1, after.2, after.3), ("QUEUED", None, 0, epoch));
    assert_eq!(fixture.journal(&id).await, journal, "the redrive replays the journal, it does not rewrite it");
    assert_eq!(
        fixture
            .effects(Effects::Settle(SettleEffect { status: Some(200), ..settle(&id, "http.crm:a", Some("applied"), Some("late")) }))
            .await
            .unwrap_err()["code"],
        "JOB_NOT_FAILED"
    );
    assert_eq!((provider.count("POST"), provider.count("GET") >= 2), (0, true), "operator commands asked the provider, and never sent the effect");
    task.abort();
}

// ---------------------------------------------------------------------------------------------------------------------
// 3. The real server
// ---------------------------------------------------------------------------------------------------------------------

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

async fn start_server(fixture: &Fixture, address: std::net::SocketAddr) -> spike_v6_transport::server::Server {
    let iat = fixture.db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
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
    listen_with_infrastructure(
        fixture.facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        DB.into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: format!("{FIXTURES}/job-retry").into() }),
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: fixture.schema.clone(), iat }),
        Some(DeploymentFence::new(fixture.schema.clone(), fixture.deployment()).unwrap()),
        Some(Arc::new(broker)),
        false,
        Infrastructure::default(),
    )
    .await
    .unwrap()
}

/// Waits for the run to leave QUEUED/RUNNING, by the row rather than by the projected status.
async fn ended(fixture: &Fixture, id: &str) -> (String, Option<String>, i32, i64) {
    for _ in 0..600 {
        let job = fixture.job(id).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&job.0.as_str()) {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("run {id} did not end: {:?}", fixture.job(id).await);
}

/// Makes a run that was accepted through the real endpoint due now, as if it were a retry or a recovered run.
async fn release(fixture: &Fixture, id: &str, set: &str) {
    fixture
        .db
        .execute(
            &format!("UPDATE {}.aip_jobs SET next_run_at=clock_timestamp()-interval '1 second',{set} WHERE id=$1::text::uuid", fixture.schema),
            &[&id],
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_refused_before_any_worker_starts_never_retries_and_never_hides_an_unknown_effect() {
    let (provider, address, task) = provider().await;
    let fixture = Fixture::new(integrations(address)).await;
    let server = start_server(&fixture, address).await;
    let fp = fixture.fingerprint();
    let applied = json!({"status":200,"body":{},"retryAfterSeconds":null});
    // (label, what changed, journal rows, the code the run must end with)
    let cases: Vec<(&str, &str, Vec<(&str, &str, Option<Value>)>, &str)> = vec![
        ("implementation changed", "stale-implementation", vec![], "WIRE.IMPLEMENTATION_CHANGED"),
        ("implementation changed, effect unknown", "stale-implementation", vec![("http.crm:x", "UNKNOWN", None)], "WIRE.EFFECT_UNKNOWN"),
        ("implementation changed, effect pending", "stale-implementation", vec![("http.crm:x", "PENDING", None)], "WIRE.EFFECT_UNKNOWN"),
        ("implementation changed, corrupt receipt", "stale-implementation", vec![("http.crm:x", "SUCCEEDED", None)], "WIRE.EFFECT_UNKNOWN"),
        (
            "implementation changed, effect applied",
            "stale-implementation",
            vec![("http.crm:x", "SUCCEEDED", Some(applied.clone()))],
            "WIRE.IMPLEMENTATION_CHANGED",
        ),
        (
            "implementation changed, certain not sent",
            "stale-implementation",
            vec![("http.crm:x", "FAILED", Some(json!({"code":"WIRE.CIRCUIT_OPEN","retryableHttp":true})))],
            "WIRE.IMPLEMENTATION_CHANGED",
        ),
        ("deployment changed", "stale-deployment", vec![], "WIRE.DEPLOYMENT_CHANGED"),
        ("deployment changed, effect unknown", "stale-deployment", vec![("http.crm:x", "UNKNOWN", None)], "WIRE.EFFECT_UNKNOWN"),
    ];
    for (index, (label, change, journal, expected)) in cases.iter().enumerate() {
        let queued = post(
            server.address,
            "/jobs/enqueue",
            &fp,
            json!({"operation":"callout","input":{},"key":format!("pre-spawn-{index}"),"delayMs":3_600_000}),
        )
        .await;
        let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
        for (key, state, result) in journal {
            fixture.effect(&id, key, state, result.clone()).await;
        }
        let before = fixture.journal(&id).await;
        let set = match *change {
            "stale-implementation" => "implementation_digest='sha256:stale'",
            _ => "deployment_digest='an-older-deployment'",
        };
        release(&fixture, &id, set).await;
        let (state, error, attempt, _) = ended(&fixture, &id).await;
        assert_eq!((state.as_str(), error.as_deref(), attempt), ("FAILED", Some(*expected), 1), "{label}: one attempt, no retry");
        assert_eq!(fixture.journal(&id).await, before, "{label}: the journal is exactly as it was");
    }
    assert_eq!(provider.count("POST"), 0, "no run that was refused before its worker started reached the provider");
    server.shutdown().await.unwrap();
    task.abort();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unknown_effect_is_not_resent_by_recovery_a_forced_redrive_or_a_restart_until_an_operator_settles_it() {
    let (provider, address, task) = provider().await;
    let fixture = Fixture::new(integrations(address)).await;
    let fp = fixture.fingerprint();
    let server = start_server(&fixture, address).await;
    // The real Worker calls the provider, which never answers: the outcome is unknown (the scenario of `job_effects_cli.rs`).
    let queued = post(server.address, "/jobs/enqueue", &fp, json!({"operation":"callout","input":{},"key":"unknown-1","delayMs":0})).await;
    let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
    let (state, error, attempt, epoch) = ended(&fixture, &id).await;
    assert_eq!((state.as_str(), error.as_deref(), attempt), ("FAILED", Some("WIRE.EFFECT_UNKNOWN"), 1));
    assert_eq!(provider.count("POST"), 1);
    let journal = fixture.journal(&id).await;
    assert_eq!((journal.len(), journal[0].1.as_str(), journal[0].2.clone()), (1, "UNKNOWN", None));
    assert_eq!(fixture.cli(Jobs::Retry { id: id.clone() }).await.unwrap_err()["code"], "WIRE.EFFECT_UNKNOWN");
    server.shutdown().await.unwrap();

    // The instance died while an attempt was running: the run is RUNNING with a lease nobody renews, and the journal still says
    // unknown. A restarted server reclaims it (a new fence epoch) and must not send the effect again.
    release(&fixture, &id, "state='RUNNING',lease_owner='dead-instance',lease_until=clock_timestamp()-interval '1 second',attempt_deadline=clock_timestamp()-interval '1 second',error=NULL,result_expires_at=NULL").await;
    let server = start_server(&fixture, address).await;
    let (state, error, attempt, recovered_epoch) = ended(&fixture, &id).await;
    assert_eq!(
        (state.as_str(), error.as_deref(), attempt),
        ("FAILED", Some("WIRE.EFFECT_UNKNOWN"), 2),
        "the takeover is the second attempt and ends unknown"
    );
    assert!(recovered_epoch > epoch, "a takeover fences the dead lease");
    assert_eq!(provider.count("POST"), 1, "recovery after a restart did not resend");
    assert_eq!(fixture.journal(&id).await, journal, "the journal still says unknown");

    // The store itself now refuses a redrive while the journal holds an unknown effect, so a caller other than the operator command
    // cannot requeue the run either. The run stays as it was.
    assert_eq!(fixture.store.redrive(&*fixture.db, &id, &fixture.deployment()).await.unwrap(), aip_execution::Redrive::UnresolvedEffect);
    assert_eq!(ended(&fixture, &id).await, (state.clone(), error.clone(), attempt, recovered_epoch), "the refused redrive changed nothing");
    assert_eq!(provider.count("POST"), 1, "a refused redrive sent nothing");
    assert_eq!(fixture.journal(&id).await, journal);

    // Defence in depth below the refusal: a run requeued by hand (what the old unguarded redrive did) still cannot resend. The claimed
    // run replays the unknown journal entry and ends unknown again.
    release(&fixture, &id, "state='QUEUED',attempt=0,error=NULL,lease_owner=NULL,lease_until=NULL,attempt_deadline=NULL,cancel_requested_at=NULL,result_expires_at=NULL,run_deadline=clock_timestamp()+interval '5 minutes'").await;
    let (state, error, attempt, _) = ended(&fixture, &id).await;
    assert_eq!((state.as_str(), error.as_deref(), attempt), ("FAILED", Some("WIRE.EFFECT_UNKNOWN"), 1), "a fresh attempt budget, and unknown again");
    assert_eq!(provider.count("POST"), 1, "a requeued run did not resend");
    assert_eq!(fixture.journal(&id).await, journal);
    assert_eq!(fixture.cli(Jobs::Retry { id: id.clone() }).await.unwrap_err()["code"], "WIRE.EFFECT_UNKNOWN");
    server.shutdown().await.unwrap();

    // A restart with nothing to recover leaves it exactly as it was, and the operator can still see and settle it.
    let server = start_server(&fixture, address).await;
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(fixture.journal(&id).await, journal);
    assert_eq!(ended(&fixture, &id).await.0, "FAILED");
    assert_eq!(provider.count("POST"), 1);
    assert_eq!(fixture.effects(Effects::List { run: Some(id.clone()), limit: 5, lookup: false }).await.unwrap()["effects"][0]["state"], "UNKNOWN");
    server.shutdown().await.unwrap();
    task.abort();
}
