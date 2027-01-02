//! Actual PostgreSQL policy timing, accepted deadline and stale-lease controls.
use aip_execution::{
    NewRun, Redrive, Store,
    durable_admission::run_budget_ms_with_backoff,
    job_backoff::{BackoffPolicy, Jitter},
};
use serde_json::json;
use tokio_postgres::{Client, NoTls};
const DB: &str = aip_test_support::test_database_url!();
const OWNER: &str = "neutral-retry-owner";

struct Fixture {
    db: Client,
    schema: String,
    oid: u32,
    cleaned: bool,
}
impl Fixture {
    async fn new() -> Self {
        assert_eq!(aip_test_support::database_url(), DB, "explicit test DSN");
        let (db, driver) = tokio_postgres::connect(DB, NoTls).await.unwrap();
        tokio::spawn(async move {
            let _ = driver.await;
        });
        let schema = format!("aip_retry_policy_{}", uuid::Uuid::new_v4().simple());
        assert!(db.query_one("SELECT to_regnamespace($1) IS NULL", &[&schema]).await.unwrap().get::<_, bool>(0));
        db.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        let oid = db
            .query_one("SELECT oid FROM pg_namespace WHERE nspname=$1 AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)", &[&schema])
            .await
            .unwrap()
            .get(0);
        let this = Self { db, schema, oid, cleaned: false };
        this.db.batch_execute(&aip_execution::ddl(&this.schema).unwrap()).await.unwrap();
        this
    }
    fn store(&self) -> Store {
        Store::new(&self.schema).unwrap()
    }
    async fn row(&self, id: &str) -> (i64, i64, i64, String, i32) {
        let row=self.db.query_one(&format!("SELECT (extract(epoch FROM created_at)*1000)::bigint,(extract(epoch FROM next_run_at)*1000)::bigint,(extract(epoch FROM run_deadline)*1000)::bigint,state,max_attempts FROM {}.aip_jobs WHERE id=$1::text::uuid",self.schema),&[&id]).await.unwrap();
        (row.get(0), row.get(1), row.get(2), row.get(3), row.get(4))
    }
    async fn now(&self) -> i64 {
        self.db.query_one("SELECT (extract(epoch FROM clock_timestamp())*1000)::bigint", &[]).await.unwrap().get(0)
    }
    async fn due(&self, id: &str) {
        self.db
            .execute(
                &format!(
                    "UPDATE {}.aip_jobs SET next_run_at=clock_timestamp()-interval '1 millisecond' WHERE id=$1::text::uuid AND state='QUEUED'",
                    self.schema
                ),
                &[&id],
            )
            .await
            .unwrap();
    }
    fn cleanup_sql(&self) -> String {
        let s = &self.schema;
        let oid = self.oid;
        format!(
            "DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname='{s}' AND oid={oid}::oid AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)) THEN EXECUTE 'DROP SCHEMA {s} CASCADE'; END IF; END $$"
        )
    }
    async fn cleanup(&mut self) {
        self.db.batch_execute(&self.cleanup_sql()).await.unwrap();
        assert!(
            self.db.query_one("SELECT to_regnamespace($1) IS NULL", &[&self.schema]).await.unwrap().get::<_, bool>(0),
            "owned fixture must be removed"
        );
        self.cleaned = true;
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        if self.cleaned {
            return;
        }
        let sql = self.cleanup_sql();
        if !std::process::Command::new("psql")
            .args(["-X", "-q", "-v", "ON_ERROR_STOP=1", "-d", DB, "-c", &sql])
            .output()
            .is_ok_and(|result| result.status.success())
        {
            eprintln!("owned retry policy fixture emergency cleanup failed");
        }
    }
}
fn job(key: &str, attempts: i32, timeout: i64) -> NewRun {
    NewRun {
        owner: OWNER.into(),
        actor: 1,
        grant: json!({"scope":"neutral"}),
        operation: "normalize".into(),
        contract: "c".into(),
        deployment: "d".into(),
        implementation: "i".into(),
        input: json!({"value":1}),
        key: key.into(),
        timeout_ms: timeout,
        max_attempts: attempts,
        ttl_ms: 60000,
        delay_ms: 0,
        trace_id: None,
    }
}
fn within(actual: i64, lo: i64, hi: i64) {
    assert!((lo - 1..=hi + 1).contains(&actual), "observed {actual}, bounds {lo}..{hi}");
}

#[tokio::test]
async fn configured_curves_budget_replay_and_terminal_attempts() {
    let mut f = Fixture::new().await;
    let store = f.store();
    for (name, p, expected) in [
        ("fast", BackoffPolicy::new(100, 700, 3, Jitter::None).unwrap(), vec![100, 300, 700]),
        ("fixed", BackoffPolicy::new(250, 250, 1, Jitter::None).unwrap(), vec![250, 250, 250]),
        ("slow", BackoffPolicy::new(2500, 4000, 2, Jitter::None).unwrap(), vec![2500, 4000, 4000]),
    ] {
        let input = job(name, 4, 30000);
        let run = store.enqueue_with_backoff(&f.db, input, p).await.unwrap();
        let initial = f.row(&run.id).await;
        let budget = run_budget_ms_with_backoff(30000, 4, 0, p);
        within(initial.2 - initial.0, budget - 100, budget);
        // Policy is operator configuration, not part of idempotency identity.
        let replay = store.enqueue_with_backoff(&f.db, job(name, 1, 30000), BackoffPolicy::default()).await.unwrap();
        assert_eq!(replay.id, run.id);
        assert!(replay.replayed);
        assert_eq!(f.row(&run.id).await, initial);
        for (index, wait) in expected.into_iter().enumerate() {
            f.due(&run.id).await;
            let lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
            assert_eq!(lease.run_id.to_string(), run.id);
            assert_eq!(lease.attempt, (index + 1) as i32);
            let before = f.now().await;
            assert_eq!(store.retry_after_state_with_backoff(&f.db, &lease, "WIRE.WORKER_FAILED", None, p).await.unwrap(), Some("QUEUED"));
            let after = f.now().await;
            let row = f.row(&run.id).await;
            within(row.1, before + wait, after + wait);
            assert_eq!(row.2, initial.2);
            assert_eq!(row.4, 4);
            assert_eq!(store.retry_after_state_with_backoff(&f.db, &lease, "WIRE.WORKER_FAILED", None, p).await.unwrap(), None);
            assert_eq!(f.row(&run.id).await, row);
        }
        f.due(&run.id).await;
        let last = store.claim(&f.db, "worker").await.unwrap().unwrap();
        assert_eq!(store.retry_after_state_with_backoff(&f.db, &last, "WIRE.WORKER_FAILED", None, p).await.unwrap(), Some("FAILED"));
        assert_eq!(f.row(&run.id).await.2, initial.2);
        // Explicit operator redrive is a new accepted budget, retaining
        // original attempt count, identity and lease epoch.
        let redrive_before = f.now().await;
        assert_eq!(store.redrive_with_backoff(&f.db, &run.id, "d", p).await.unwrap(), Redrive::Queued);
        let redrive_after = f.now().await;
        let row = f.row(&run.id).await;
        within(row.2, redrive_before + budget, redrive_after + budget);
        assert_eq!(row.4, 4);
        let retry = store.claim(&f.db, "worker").await.unwrap().unwrap();
        assert!(retry.epoch > last.epoch);
        assert!(store.finish(&f.db, &retry, json!({"done":true})).await.unwrap());
    }
    f.cleanup().await;
}

#[tokio::test]
async fn full_jitter_and_explicit_retrylater_keep_the_accepted_budget_contract() {
    let mut f = Fixture::new().await;
    let store = f.store();
    let p = BackoffPolicy::new(5000, 10000, 2, Jitter::Full).unwrap();
    let mut strictly_below_cap = false;
    for i in 0..16 {
        let run = store.enqueue_with_backoff(&f.db, job(&format!("jitter-{i}"), 2, 30000), p).await.unwrap();
        let prior = f.row(&run.id).await;
        let lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
        let before = f.now().await;
        assert_eq!(store.retry_after_state_with_backoff(&f.db, &lease, "WIRE.WORKER_FAILED", None, p).await.unwrap(), Some("QUEUED"));
        let after = f.now().await;
        let row = f.row(&run.id).await;
        within(row.1, before, after + 5000);
        strictly_below_cap |= row.1 < before + 4999;
        assert_eq!(row.2, prior.2);
        f.due(&run.id).await;
        let final_lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
        assert!(store.finish(&f.db, &final_lease, json!({"done":true})).await.unwrap());
    }
    assert!(strictly_below_cap, "full jitter is not a fixed cap");
    for (key, asked, wait, extension) in [("short", 5, 1000, 0), ("long", 90000, 90000, 85000), ("cap", i64::MAX, 3600000, 3595000)] {
        let run = store.enqueue_with_backoff(&f.db, job(key, 2, 30000), p).await.unwrap();
        let prior = f.row(&run.id).await;
        let lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
        let before = f.now().await;
        assert_eq!(store.retry_after_state_with_backoff(&f.db, &lease, "WIRE.RETRY_LATER", Some(asked), p).await.unwrap(), Some("QUEUED"));
        let after = f.now().await;
        let row = f.row(&run.id).await;
        within(row.1, before + wait, after + wait);
        assert_eq!(row.2 - prior.2, extension);
        f.due(&run.id).await;
        let final_lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
        assert!(store.finish(&f.db, &final_lease, json!({"done":true})).await.unwrap());
    }
    f.cleanup().await;
}

#[tokio::test]
async fn slower_new_policy_does_not_extend_or_resurrect_an_accepted_run() {
    let mut f = Fixture::new().await;
    let store = f.store();
    let old = BackoffPolicy::new(100, 100, 1, Jitter::None).unwrap();
    let new = BackoffPolicy::new(60000, 60000, 1, Jitter::None).unwrap();
    let run = store.enqueue_with_backoff(&f.db, job("drift", 2, 5000), old).await.unwrap();
    let original = f.row(&run.id).await;
    let lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
    assert_eq!(store.retry_after_state_with_backoff(&f.db, &lease, "WIRE.WORKER_FAILED", None, new).await.unwrap(), Some("FAILED"));
    let failed = f.row(&run.id).await;
    assert_eq!(failed.2, original.2);
    assert_eq!(failed.1, original.1);
    assert_eq!(failed.3, "FAILED");
    assert_eq!(store.retry_after_state_with_backoff(&f.db, &lease, "WIRE.RETRY_LATER", Some(3600000), new).await.unwrap(), None);
    assert_eq!(f.row(&run.id).await, failed);
    f.cleanup().await;
}

/// D-8b: a provider's `Retry-After` is a floor under the policy's own wait, decided in the statement that takes the jitter draw.
#[tokio::test]
async fn a_provider_hint_is_a_floor_under_the_wait_including_a_full_jitter_draw() {
    let mut f = Fixture::new().await;
    let store = f.store();
    let code = "WIRE.INTEGRATION_RETRY_STATUS";
    let hinted = |p: BackoffPolicy, key: String, attempts: i32, hint: Option<i64>, asked: Option<i64>| {
        let (store, f) = (&store, &f);
        async move {
            let run = store.enqueue_with_backoff(&f.db, job(&key, attempts, 30000), p).await.unwrap();
            let prior = f.row(&run.id).await;
            let lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
            let before = f.now().await;
            let state = store.retry_after_state_with_hint(&f.db, &lease, code, asked, hint, p).await.unwrap();
            let after = f.now().await;
            let row = f.row(&run.id).await;
            (run.id, state, prior, row, before, after)
        }
    };

    // Full jitter, worst case 5 s: the wait is never below a 1 s hint, and the draw still decides above it (not one fixed wait).
    let jitter = BackoffPolicy::new(5000, 10000, 2, Jitter::Full).unwrap();
    let (mut above_hint, mut below_cap) = (false, false);
    for i in 0..24 {
        let (id, state, prior, row, before, after) = hinted(jitter, format!("floor-{i}"), 2, Some(1000), None).await;
        assert_eq!(state, Some("QUEUED"));
        assert!(row.1 >= before + 1000 - 1 && row.1 <= after + 5000 + 1, "wait {} outside {}..{}", row.1, before + 1000, after + 5000);
        above_hint |= row.1 > after + 1500;
        below_cap |= row.1 < before + 4999;
        assert_eq!(row.2, prior.2, "a hint inside the worst case never moves the deadline");
        f.due(&id).await;
        let lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
        assert!(store.finish(&f.db, &lease, json!({"done":true})).await.unwrap());
    }
    assert!(above_hint && below_cap, "the draw must survive a hint inside the worst case");

    // A hint above the worst case is the wait, and the deadline grows by the excess exactly as for retryLater.
    let (_, state, prior, row, before, after) = hinted(jitter, "above".into(), 2, Some(8000), None).await;
    assert_eq!(state, Some("QUEUED"));
    within(row.1, before + 8000, after + 8000);
    assert_eq!(row.2 - prior.2, 3000);

    // No jitter (a non-default policy): the larger of hint and backoff. The default policy takes the same shape through its own path.
    for (name, policy) in [("fixed", BackoffPolicy::new(1000, 4000, 2, Jitter::None).unwrap()), ("default", BackoffPolicy::default())] {
        let (_, _, prior, row, before, after) = hinted(policy, format!("{name}-short"), 2, Some(500), None).await;
        within(row.1, before + 1000, after + 1000);
        assert_eq!(row.2, prior.2, "{name}: a shorter hint leaves the backoff and deadline alone");
        let (_, _, prior, row, before, after) = hinted(policy, format!("{name}-long"), 2, Some(6000), None).await;
        within(row.1, before + 6000, after + 6000);
        assert_eq!(row.2 - prior.2, 5000, "{name}");
        // retryLater(afterMs) from the extension replaces the backoff and the hint is not consulted.
        let (_, _, _, row, before, after) = hinted(policy, format!("{name}-asked"), 2, Some(60000), Some(3000)).await;
        within(row.1, before + 3000, after + 3000);
    }

    // The run deadline still ends the run: a hint cannot rescue a retry whose ordinary wait does not fit.
    let tight = BackoffPolicy::new(5000, 5000, 1, Jitter::None).unwrap();
    for (key, hint) in [("tight-short", 2000), ("tight-long", 8000)] {
        let run = store.enqueue_with_backoff(&f.db, job(key, 3, 1000), tight).await.unwrap();
        let lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
        f.db.execute(
            &format!("UPDATE {}.aip_jobs SET run_deadline=clock_timestamp()+interval '1500 milliseconds' WHERE id=$1::text::uuid", f.schema),
            &[&run.id],
        )
        .await
        .unwrap();
        assert_eq!(store.retry_after_state_with_hint(&f.db, &lease, code, None, Some(hint), tight).await.unwrap(), Some("FAILED"), "{key}");
        assert_eq!(f.row(&run.id).await.3, "FAILED");
    }
    f.cleanup().await;
}

#[tokio::test]
async fn default_provider_hint_cannot_queue_past_the_accepted_deadline() {
    let mut f = Fixture::new().await;
    let store = f.store();
    let policy = BackoffPolicy::default();
    let code = "WIRE.INTEGRATION_RETRY_STATUS";
    let mut observed = Vec::new();
    // Keep the attempt/lease live, but leave less than its ordinary 1 s wait.
    // Even a larger provider hint may extend only the excess over that wait.
    for (key, hint) in [("default-tight-short", 500), ("default-tight-long", 5000)] {
        let run = store.enqueue_with_backoff(&f.db, job(key, 3, 30000), policy).await.unwrap();
        let lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
        assert_eq!(lease.run_id.to_string(), run.id);
        assert_eq!(lease.attempt, 1);
        f.db.execute(
            &format!("UPDATE {}.aip_jobs SET run_deadline=clock_timestamp()+interval '800 milliseconds' WHERE id=$1::text::uuid", f.schema),
            &[&run.id],
        )
        .await
        .unwrap();
        let prior = f.row(&run.id).await;
        let before = f.now().await;
        assert!((1..1000).contains(&(prior.2 - before)), "{key}: fixture needs a live deadline shorter than the ordinary wait");
        let state = store.retry_after_state_with_hint(&f.db, &lease, code, None, Some(hint), policy).await.unwrap();
        let after = f.now().await;
        assert!(after < prior.2, "{key}: fixture expired during settlement; no valid observation");
        let row = f.row(&run.id).await;
        let result = store.status(&f.db, &run.id, OWNER).await.unwrap().unwrap();
        let terminal_metadata = f.db.query_one(
            &format!(
                "SELECT lease_owner IS NULL AND lease_until IS NULL, result_expires_at>clock_timestamp() FROM {}.aip_jobs WHERE id=$1::text::uuid",
                f.schema
            ),
            &[&run.id],
        )
        .await
        .unwrap();
        observed.push((key, state, prior, row, result.error, terminal_metadata.get::<_, bool>(0), terminal_metadata.get::<_, Option<bool>>(1)));
        // Baseline queues the broken run. Keep that observation but prevent it
        // from being claimed by a later case in this owned fixture.
        assert!(store.cancel(&f.db, &run.id, OWNER).await.unwrap().is_some());
    }

    // Controls: no provider preference is the ordinary default, and an
    // explicit worker wait overrides even a much larger provider hint.
    for (key, hint, asked, wait, extension) in [
        ("default-no-hint", None, None, 1000, 0),
        ("default-zero-hint", Some(0), None, 1000, 0),
        ("default-negative-hint", Some(-1), None, 1000, 0),
        ("default-short-hint", Some(500), None, 1000, 0),
        ("default-long-hint", Some(5000), None, 5000, 4000),
        ("default-explicit", Some(60000), Some(3000), 3000, 2000),
    ] {
        let run = store.enqueue_with_backoff(&f.db, job(key, 3, 30000), policy).await.unwrap();
        let prior = f.row(&run.id).await;
        let lease = store.claim(&f.db, "worker").await.unwrap().unwrap();
        assert_eq!(lease.run_id.to_string(), run.id);
        assert_eq!(lease.attempt, 1);
        let before = f.now().await;
        assert_eq!(store.retry_after_state_with_hint(&f.db, &lease, code, asked, hint, policy).await.unwrap(), Some("QUEUED"));
        let after = f.now().await;
        let row = f.row(&run.id).await;
        within(row.1, before + wait, after + wait);
        assert_eq!(row.2 - prior.2, extension, "{key}");
        assert!(row.1 < row.2, "{key}");
        assert!(store.cancel(&f.db, &run.id, OWNER).await.unwrap().is_some());
    }
    f.cleanup().await;
    eprintln!("default provider hint deadline observations: {observed:?}");
    for (key, state, prior, row, error, cleared, expires) in observed {
        assert_eq!(state, Some("FAILED"), "{key}: no queued retry can fit the deadline");
        assert_eq!(row.3, "FAILED", "{key}");
        assert_eq!(row.1, prior.1, "{key}: terminal settlement keeps the old due time");
        assert_eq!(row.2, prior.2, "{key}: terminal settlement must not extend the deadline");
        assert_eq!(error.as_deref(), Some(code), "{key}");
        assert!(cleared, "{key}: lease released");
        assert_eq!(expires, Some(true), "{key}: terminal result retention");
    }
}
