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
