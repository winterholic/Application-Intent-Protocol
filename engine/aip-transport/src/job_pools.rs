//! Named job queues, per-queue worker pools and the queue metrics (JOB-12).
//!
//! A queue is a label a job operation declares (`queue payments`); an operation that declares none is in the `default` queue.
//! Nothing is stored per run: the queue of a run is derived from its operation and the definition's facts, so declaring or
//! moving a queue needs no migration and applies to runs that are already queued.
//!
//! A pool is one claim loop with its own concurrency cap that only takes runs of one queue. Without configuration an instance
//! runs one pool over every queue with `limits.jobs` slots, exactly as before.
use crate::relational_jobs::MaintenanceBackend;
use aip_execution::QueueScope;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

pub const DEFAULT_QUEUE: &str = "default";
/// The label of the single pool an unconfigured instance runs.
pub const ALL_QUEUES: &str = "all";
/// An instance never runs more concurrent jobs than this, however the pools split them (the bound `limits.jobs` already has).
pub const MAX_TOTAL_SLOTS: usize = 32;

/// Operation name to declared queue, for the operations that declare one.
pub fn declared_queues(facts: &Value) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    if let Some(operations) = facts["operations"].as_object() {
        for (name, operation) in operations {
            if let Some(queue) = operation["queue"].as_str() {
                out.insert(name.clone(), queue.to_owned());
            }
        }
    }
    out
}

/// The queue a run of `operation` belongs to.
pub fn queue_of<'a>(declared: &'a BTreeMap<String, String>, operation: &str) -> &'a str {
    declared.get(operation).map_or(DEFAULT_QUEUE, String::as_str)
}

/// A pool name as service configuration writes it: the same grammar the definition enforces for a declared queue.
pub fn valid_queue_name(name: &str) -> bool {
    name.len() <= 32
        && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// Checks the pool section of the service configuration without a definition: names, caps, and the instance-wide total.
pub fn validate_config(pools: &BTreeMap<String, usize>) -> Result<(), String> {
    if pools.is_empty() {
        return Err("job_pools is empty: list at least one queue or remove the section".into());
    }
    for (name, cap) in pools {
        if !valid_queue_name(name) {
            return Err(format!("job_pools: `{name}` is not a queue name"));
        }
        if !(1..=MAX_TOTAL_SLOTS).contains(cap) {
            return Err(format!("job_pools: the cap of `{name}` must be 1..={MAX_TOTAL_SLOTS}"));
        }
    }
    let total: usize = pools.values().sum();
    if total > MAX_TOTAL_SLOTS {
        return Err(format!("job_pools: the caps add up to {total}, more than the {MAX_TOTAL_SLOTS} concurrent jobs an instance may run"));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pool {
    pub name: String,
    pub cap: usize,
    pub scope: QueueScope,
}

/// The pools one instance runs. `configured` is `job_pools` from the service configuration; `jobs_cap` is `limits.jobs`. A pool
/// for a queue that no operation declares (and is not `default`) is a typo that would silently leave jobs unserved or a pool idle:
/// it is refused when the server starts.
pub fn plan(facts: &Value, configured: Option<&BTreeMap<String, usize>>, jobs_cap: usize) -> Result<Vec<Pool>, String> {
    let Some(configured) = configured else {
        return Ok(vec![Pool { name: ALL_QUEUES.into(), cap: jobs_cap, scope: QueueScope::All }]);
    };
    validate_config(configured)?;
    let declared = declared_queues(facts);
    let known: BTreeSet<&str> = declared.values().map(String::as_str).chain([DEFAULT_QUEUE]).collect();
    let mut pools = Vec::new();
    for (name, cap) in configured {
        if !known.contains(name.as_str()) {
            return Err(format!("job_pools: no operation declares the queue `{name}`"));
        }
        let scope = if name == DEFAULT_QUEUE {
            QueueScope::Except(declared.keys().cloned().collect())
        } else {
            QueueScope::Only(declared.iter().filter(|(_, queue)| *queue == name).map(|(operation, _)| operation.clone()).collect())
        };
        pools.push(Pool { name: name.clone(), cap: *cap, scope });
    }
    Ok(pools)
}

/// One occupied slot of a pool. Held by the task that runs the job, so the count falls when that task ends in any way,
/// including a panic or an abort when the supervisor is dropped.
pub struct Slot(Arc<AtomicUsize>);

impl Slot {
    pub fn take(running: &Arc<AtomicUsize>) -> Self {
        running.fetch_add(1, Ordering::SeqCst);
        Self(running.clone())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn backend_name(backend: MaintenanceBackend) -> &'static str {
    match backend {
        MaintenanceBackend::Postgres => "postgres",
        MaintenanceBackend::Mysql => "mysql",
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimOutcome {
    /// A run was leased.
    Claimed,
    /// No runnable run in the pool's queue.
    Empty,
    /// Runnable work existed but concurrent claimants took every candidate first.
    Contended,
    Error,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeaseEvent {
    /// A claim took over a run whose earlier lease had expired.
    Reclaimed,
    /// A running job found its lease gone (reclaimed by another instance, expired, or cancelled) when it heartbeated or settled.
    Lost,
}

#[derive(Default)]
struct State {
    claims: BTreeMap<(&'static str, String, &'static str), u64>,
    events: BTreeMap<(&'static str, String, &'static str), u64>,
    depth: BTreeMap<(&'static str, String), Depth>,
    pools: BTreeMap<(&'static str, String), (usize, usize)>,
    sample_errors: BTreeMap<&'static str, u64>,
}

/// What the last sample of the jobs table saw for one queue.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub struct Depth {
    pub ready: u64,
    pub delayed: u64,
    pub running: u64,
    pub expired: u64,
    pub oldest_ready_seconds: f64,
}

static STATE: Mutex<State> = Mutex::new(State {
    claims: BTreeMap::new(),
    events: BTreeMap::new(),
    depth: BTreeMap::new(),
    pools: BTreeMap::new(),
    sample_errors: BTreeMap::new(),
});

fn state() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub fn observe_claim(backend: MaintenanceBackend, pool: &str, outcome: ClaimOutcome) {
    let outcome = match outcome {
        ClaimOutcome::Claimed => "claimed",
        ClaimOutcome::Empty => "empty",
        ClaimOutcome::Contended => "contended",
        ClaimOutcome::Error => "error",
    };
    *state().claims.entry((backend_name(backend), pool.to_owned(), outcome)).or_default() += 1;
}

pub fn observe_lease_event(backend: MaintenanceBackend, queue: &str, event: LeaseEvent) {
    let event = match event {
        LeaseEvent::Reclaimed => "reclaimed",
        LeaseEvent::Lost => "lost",
    };
    *state().events.entry((backend_name(backend), queue.to_owned(), event)).or_default() += 1;
}

pub fn set_pool(backend: MaintenanceBackend, pool: &str, running: usize, cap: usize) {
    state().pools.insert((backend_name(backend), pool.to_owned()), (running, cap));
}

pub fn observe_sample_error(backend: MaintenanceBackend) {
    *state().sample_errors.entry(backend_name(backend)).or_default() += 1;
}

/// One row of the jobs table sample: an operation and what it has in each state.
pub struct DepthRow {
    pub operation: String,
    pub depth: Depth,
}

/// Replaces the queue depth of one backend with a fresh sample. A queue missing from the sample goes away instead of keeping its last
/// value, and every declared queue (and `default`) is reported even when it has no work, so an empty queue reads 0, not absent.
pub fn record_depth(backend: MaintenanceBackend, facts: &Value, rows: Vec<DepthRow>) {
    let declared = declared_queues(facts);
    let mut by_queue: BTreeMap<String, Depth> = declared.values().map(|q| (q.clone(), Depth::default())).collect();
    by_queue.entry(DEFAULT_QUEUE.into()).or_default();
    for row in rows {
        let entry = by_queue.entry(queue_of(&declared, &row.operation).to_owned()).or_default();
        entry.ready += row.depth.ready;
        entry.delayed += row.depth.delayed;
        entry.running += row.depth.running;
        entry.expired += row.depth.expired;
        entry.oldest_ready_seconds = entry.oldest_ready_seconds.max(row.depth.oldest_ready_seconds);
    }
    let name = backend_name(backend);
    let mut state = state();
    state.depth.retain(|(b, _), _| *b != name);
    for (queue, depth) in by_queue {
        state.depth.insert((name, queue), depth);
    }
}

pub(crate) fn render_metrics(out: &mut String) {
    let state = state();
    out.push_str("# HELP aip_job_queue_depth Durable job runs per queue by state at the last sample: ready (queued and due), delayed (queued for later), running (live lease), expired (lease ran out, waiting to be reclaimed). Every instance samples the same table, so aggregate with max, not sum.\n# TYPE aip_job_queue_depth gauge\n");
    for ((backend, queue), depth) in &state.depth {
        for (label, value) in [("ready", depth.ready), ("delayed", depth.delayed), ("running", depth.running), ("expired", depth.expired)] {
            out.push_str(&format!("aip_job_queue_depth{{backend=\"{backend}\",queue=\"{queue}\",state=\"{label}\"}} {value}\n"));
        }
    }
    out.push_str("# HELP aip_job_queue_oldest_ready_seconds Age of the longest-waiting due run per queue at the last sample (0 when nothing is due).\n# TYPE aip_job_queue_oldest_ready_seconds gauge\n");
    for ((backend, queue), depth) in &state.depth {
        out.push_str(&format!("aip_job_queue_oldest_ready_seconds{{backend=\"{backend}\",queue=\"{queue}\"}} {:.3}\n", depth.oldest_ready_seconds));
    }
    out.push_str("# HELP aip_job_claims_total Claim rounds of this instance's pools: claimed, empty, contended (runnable work existed but concurrent claimants took every candidate first) or error.\n# TYPE aip_job_claims_total counter\n");
    for ((backend, pool, outcome), count) in &state.claims {
        out.push_str(&format!("aip_job_claims_total{{backend=\"{backend}\",pool=\"{pool}\",outcome=\"{outcome}\"}} {count}\n"));
    }
    out.push_str("# HELP aip_job_lease_events_total Lease contention seen by this instance per queue: reclaimed (took over an expired lease) and lost (a running job found its lease gone at heartbeat or settlement).\n# TYPE aip_job_lease_events_total counter\n");
    for ((backend, queue, event), count) in &state.events {
        out.push_str(&format!("aip_job_lease_events_total{{backend=\"{backend}\",queue=\"{queue}\",event=\"{event}\"}} {count}\n"));
    }
    out.push_str("# HELP aip_job_pool_running Jobs this instance runs now in each pool.\n# TYPE aip_job_pool_running gauge\n");
    for ((backend, pool), (running, _)) in &state.pools {
        out.push_str(&format!("aip_job_pool_running{{backend=\"{backend}\",pool=\"{pool}\"}} {running}\n"));
    }
    out.push_str("# HELP aip_job_pool_capacity Concurrency cap of each pool of this instance.\n# TYPE aip_job_pool_capacity gauge\n");
    for ((backend, pool), (_, cap)) in &state.pools {
        out.push_str(&format!("aip_job_pool_capacity{{backend=\"{backend}\",pool=\"{pool}\"}} {cap}\n"));
    }
    out.push_str("# HELP aip_job_queue_sample_errors_total Queue depth samples that failed (database unavailable or slow).\n# TYPE aip_job_queue_sample_errors_total counter\n");
    for (backend, count) in &state.sample_errors {
        out.push_str(&format!("aip_job_queue_sample_errors_total{{backend=\"{backend}\"}} {count}\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn facts() -> Value {
        json!({"operations":{
            "charge":{"kind":"job","queue":"payments"},
            "refund":{"kind":"job","queue":"payments"},
            "report":{"kind":"job"},
            "email":{"kind":"job","queue":"mail"},
            "list":{"kind":"read"}
        }})
    }

    #[test]
    fn without_configuration_one_pool_serves_every_queue_with_the_jobs_limit() {
        let pools = plan(&facts(), None, 3).unwrap();
        assert_eq!(pools, vec![Pool { name: "all".into(), cap: 3, scope: QueueScope::All }]);
    }

    #[test]
    fn named_pools_split_the_operations_and_the_default_pool_takes_the_rest() {
        let configured = BTreeMap::from([("payments".to_string(), 2), ("default".to_string(), 1)]);
        let pools = plan(&facts(), Some(&configured), 9).unwrap();
        let payments = pools.iter().find(|p| p.name == "payments").unwrap();
        assert_eq!(payments.scope, QueueScope::Only(vec!["charge".into(), "refund".into()]));
        let default = pools.iter().find(|p| p.name == "default").unwrap();
        assert!(default.scope.contains("report") && !default.scope.contains("charge") && !default.scope.contains("email"));
        assert_eq!(pools.iter().map(|p| p.cap).sum::<usize>(), 3, "limits.jobs does not add to configured pools");
    }

    #[test]
    fn a_bad_pool_section_refuses_to_start() {
        let one = |name: &str, cap: usize| BTreeMap::from([(name.to_string(), cap)]);
        for (what, configured) in [
            ("typo", one("paymnts", 1)),
            ("uppercase", one("Payments", 1)),
            ("zero", one("payments", 0)),
            ("over the instance bound", one("payments", 33)),
            ("sum over the bound", BTreeMap::from([("payments".to_string(), 20), ("mail".to_string(), 20)])),
            ("empty", BTreeMap::new()),
        ] {
            assert!(plan(&facts(), Some(&configured), 2).is_err(), "{what}");
        }
        assert!(plan(&facts(), Some(&one("mail", 32)), 2).is_ok());
    }

    #[test]
    fn a_slot_is_released_when_its_holder_ends() {
        let running = Arc::new(AtomicUsize::new(0));
        let slot = Slot::take(&running);
        assert_eq!(running.load(Ordering::SeqCst), 1);
        drop(slot);
        assert_eq!(running.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn depth_is_folded_per_queue_and_empty_queues_read_zero() {
        let row = |operation: &str, ready, oldest| DepthRow {
            operation: operation.into(),
            depth: Depth { ready, oldest_ready_seconds: oldest, ..Depth::default() },
        };
        record_depth(MaintenanceBackend::Postgres, &facts(), vec![row("charge", 2, 1.5), row("refund", 1, 4.0), row("report", 5, 0.5)]);
        let state = state();
        let at = |queue: &str| state.depth[&("postgres", queue.to_string())];
        assert_eq!((at("payments").ready, at("payments").oldest_ready_seconds), (3, 4.0));
        assert_eq!(at("default").ready, 5);
        assert_eq!(at("mail"), Depth::default());
    }
}
