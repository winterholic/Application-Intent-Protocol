//! JOB-12: claim order is priority first, then fair share between owners, then oldest first.
use aip_execution::{NewRun, Store, ddl};
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        let schema = format!("aip_fairness_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
        Self { client, schema }
    }
    fn store(&self) -> Store {
        Store::new(&self.schema).unwrap()
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        let schema = self.schema.clone();
        std::thread::spawn(move || {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        })
        .join()
        .unwrap();
    }
}

fn run(owner: &str, operation: &str, key: &str) -> NewRun {
    NewRun {
        owner: owner.into(),
        actor: 17,
        grant: json!({"scope":"x"}),
        operation: operation.into(),
        contract: "contract-a".into(),
        deployment: "deployment-a".into(),
        implementation: "sha256:impl-a".into(),
        input: json!({"k":key}),
        key: key.into(),
        timeout_ms: 30_000,
        max_attempts: 3,
        ttl_ms: 60_000,
        delay_ms: 0,
        trace_id: None,
    }
}

async fn enqueue(db: &Db, owner: &str, operation: &str, key: &str) {
    db.store().enqueue(&db.client, run(owner, operation, key)).await.unwrap();
    // created_at uses clock_timestamp(); keep the order of the calls observable.
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
}

async fn claim(db: &Db, priorities: &[(String, i32)]) -> Option<(String, String)> {
    let lease = db.store().claim_with_priorities(&db.client, "worker", priorities).await.unwrap()?;
    Some((lease.owner.clone(), lease.input["k"].as_str().unwrap().to_string()))
}

/// One owner with a long backlog queued first, a second owner queued later: the second owner is served as soon as the
/// first owner holds a slot, not after the whole backlog. Equal share while both have work.
#[tokio::test]
async fn a_backlog_of_one_owner_does_not_starve_another_owner() {
    let db = Db::new().await;
    for n in 0..20 {
        enqueue(&db, "owner-flood", "normalize", &format!("flood-{n}")).await;
    }
    enqueue(&db, "owner-small", "normalize", "small-0").await;
    enqueue(&db, "owner-small", "normalize", "small-1").await;
    let mut order = vec![];
    for _ in 0..4 {
        order.push(claim(&db, &[]).await.unwrap());
    }
    assert_eq!(
        order,
        vec![
            ("owner-flood".to_string(), "flood-0".to_string()),
            ("owner-small".to_string(), "small-0".to_string()),
            ("owner-flood".to_string(), "flood-1".to_string()),
            ("owner-small".to_string(), "small-1".to_string()),
        ],
        "leased slots alternate between owners while both have work"
    );
    // Both owners hold two slots now; the flood owner's remaining jobs go on in age order.
    assert_eq!(claim(&db, &[]).await.unwrap(), ("owner-flood".to_string(), "flood-2".to_string()));
}

/// Finishing a job returns the slot: the owner with fewer leased jobs is preferred, regardless of age.
#[tokio::test]
async fn share_is_measured_in_currently_leased_jobs_not_in_history() {
    let db = Db::new().await;
    enqueue(&db, "owner-a", "normalize", "a-0").await;
    enqueue(&db, "owner-a", "normalize", "a-1").await;
    enqueue(&db, "owner-b", "normalize", "b-0").await;
    let first = db.store().claim(&db.client, "worker").await.unwrap().unwrap();
    assert_eq!(first.owner, "owner-a");
    let second = db.store().claim(&db.client, "worker").await.unwrap().unwrap();
    assert_eq!(second.owner, "owner-b", "owner-b holds nothing while owner-a holds one");
    assert!(db.store().finish(&db.client, &first, json!({"ok":true})).await.unwrap());
    enqueue(&db, "owner-b", "normalize", "b-1").await;
    // owner-a leases 0 now, owner-b leases 1: owner-a's older job goes first.
    let third = db.store().claim(&db.client, "worker").await.unwrap().unwrap();
    assert_eq!((third.owner.as_str(), third.input["k"].as_str().unwrap()), ("owner-a", "a-1"));
}

/// Priority is strict between levels; fair share applies inside a level; unlisted operations are normal.
#[tokio::test]
async fn declared_priority_orders_levels_and_fair_share_orders_owners_inside_a_level() {
    let db = Db::new().await;
    enqueue(&db, "owner-a", "batch", "a-batch").await;
    enqueue(&db, "owner-a", "normalize", "a-normal").await;
    enqueue(&db, "owner-a", "urgent", "a-urgent-0").await;
    enqueue(&db, "owner-a", "urgent", "a-urgent-1").await;
    enqueue(&db, "owner-b", "urgent", "b-urgent").await;
    let priorities = vec![("urgent".to_string(), 2), ("batch".to_string(), 0)];
    let mut order = vec![];
    while let Some((_, key)) = claim(&db, &priorities).await {
        order.push(key);
    }
    assert_eq!(order, ["a-urgent-0", "b-urgent", "a-urgent-1", "a-normal", "a-batch"]);
}

#[tokio::test]
async fn invalid_priority_tables_are_refused_and_delayed_or_expired_work_is_not_claimed() {
    let db = Db::new().await;
    assert!(db.store().claim_with_priorities(&db.client, "w", &[("x".into(), 3)]).await.is_err());
    assert!(db.store().claim_with_priorities(&db.client, "w", &[("x".into(), -1)]).await.is_err());
    let mut delayed = run("owner-a", "normalize", "later");
    delayed.delay_ms = 60_000;
    db.store().enqueue(&db.client, delayed).await.unwrap();
    assert!(claim(&db, &[]).await.is_none(), "a delayed job is not claimable and does not block others");
    enqueue(&db, "owner-b", "normalize", "now").await;
    assert_eq!(claim(&db, &[]).await.unwrap().1, "now");
}

fn only(operations: &[&str]) -> aip_execution::QueueScope {
    aip_execution::QueueScope::Only(operations.iter().map(|o| o.to_string()).collect())
}

async fn claim_in(db: &Db, scope: &aip_execution::QueueScope, priorities: &[(String, i32)]) -> Option<(String, String)> {
    let claimed = db.store().claim_scoped(&db.client, "worker", priorities, scope).await.unwrap();
    let lease = claimed.lease?;
    Some((lease.owner.clone(), lease.input["k"].as_str().unwrap().to_string()))
}

/// JOB-12 queues: a claim in a queue only sees that queue's operations, and the fair share between owners counts only the leases
/// that owner holds inside the same queue.
#[tokio::test]
async fn a_queue_claim_sees_only_its_operations_and_fairness_counts_only_its_own_leases() {
    let db = Db::new().await;
    let payments = only(&["charge", "refund"]);
    let default = aip_execution::QueueScope::Except(vec!["charge".into(), "refund".into(), "email".into()]);
    // The report backlog belongs to the default queue; flood holds three of its slots.
    for n in 0..3 {
        enqueue(&db, "flood", "report", &format!("flood-report-{n}")).await;
    }
    for n in 0..3 {
        enqueue(&db, "flood", "charge", &format!("flood-charge-{n}")).await;
    }
    for n in 0..2 {
        enqueue(&db, "small", "charge", &format!("small-charge-{n}")).await;
    }
    enqueue(&db, "small", "email", "small-email").await;
    for _ in 0..3 {
        let (owner, key) = claim_in(&db, &default, &[]).await.expect("report work");
        assert!(owner == "flood" && key.starts_with("flood-report"), "the default queue serves only operations that declare no queue: {key}");
    }
    assert!(claim_in(&db, &default, &[]).await.is_none(), "charge and email are not default work");
    // flood holds 3 leases in the default queue. With a global count small would go first; inside payments both hold none.
    let mut order = vec![];
    while let Some((_, key)) = claim_in(&db, &payments, &[]).await {
        order.push(key);
    }
    assert_eq!(order, ["flood-charge-0", "small-charge-0", "flood-charge-1", "small-charge-1", "flood-charge-2"]);
    assert!(claim_in(&db, &only(&["nobody"]), &[]).await.is_none());
    assert!(claim_in(&db, &only(&[]), &[]).await.is_none(), "an empty queue matches nothing, not everything");
    assert_eq!(claim_in(&db, &only(&["email"]), &[]).await.unwrap().1, "small-email");
}

/// Declared priority still orders runs inside a queue, and applies only to the operations the queue contains.
#[tokio::test]
async fn priority_holds_inside_a_queue() {
    let db = Db::new().await;
    enqueue(&db, "a", "refund", "a-refund").await;
    enqueue(&db, "a", "charge", "a-charge").await;
    enqueue(&db, "a", "report", "a-report-urgent").await;
    let priorities = vec![("charge".to_string(), 2), ("refund".to_string(), 0), ("report".to_string(), 2)];
    let payments = only(&["charge", "refund"]);
    assert_eq!(claim_in(&db, &payments, &priorities).await.unwrap().1, "a-charge");
    assert_eq!(claim_in(&db, &payments, &priorities).await.unwrap().1, "a-refund");
    assert!(claim_in(&db, &payments, &priorities).await.is_none());
    assert_eq!(claim_in(&db, &aip_execution::QueueScope::All, &priorities).await.unwrap().1, "a-report-urgent");
}

/// The contention signals: a round that finds runnable work but loses every candidate to a concurrent claimant is `contended`, an
/// empty queue is not, and taking over an expired lease says so.
#[tokio::test]
async fn contended_claims_and_reclaimed_leases_are_reported() {
    let db = Db::new().await;
    let payments = only(&["charge"]);
    let empty = db.store().claim_scoped(&db.client, "w", &[], &payments).await.unwrap();
    assert!((empty.lease.is_none(), empty.contended) == (true, false));
    enqueue(&db, "a", "charge", "only-job").await;
    // Another instance is in the middle of claiming the only runnable run: its row lock is held.
    let (other, connection) = tokio_postgres::connect(DB, NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    other.batch_execute("BEGIN").await.unwrap();
    let held = db.store().claim_scoped(&other, "other", &[], &payments).await.unwrap();
    assert!(held.lease.is_some() && !held.lease.as_ref().unwrap().reclaimed, "a queued run is not a reclaim");
    let lost = db.store().claim_scoped(&db.client, "w", &[], &payments).await.unwrap();
    assert!(lost.lease.is_none() && lost.contended, "work existed, a concurrent claimant had it");
    other.batch_execute("COMMIT").await.unwrap();
    let after = db.store().claim_scoped(&db.client, "w", &[], &payments).await.unwrap();
    assert!(after.lease.is_none() && !after.contended, "a leased run is not runnable work");
    // The lease runs out: the next claim takes the run over and reports it.
    db.client.batch_execute(&format!("UPDATE {}.aip_jobs SET lease_until = clock_timestamp() - interval '1 second'", db.schema)).await.unwrap();
    let taken = db.store().claim_scoped(&db.client, "w", &[], &payments).await.unwrap().lease.expect("expired lease is claimable");
    assert!(taken.reclaimed && taken.attempt == 2);
}
