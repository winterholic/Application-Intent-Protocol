//! Request metrics in the Prometheus text exposition format, without an exporter dependency.
//!
//! Every finished request is counted by route name, status and AIP error code, and its duration goes into a
//! per-route histogram. Labels come only from fixed sets (the route names of `trace`, the status number, the
//! server's own error codes), so a caller cannot grow the series count with paths or values.
//!
//! `/metrics` is served only when the operator configured a token; the scrape sends it as a Bearer token.

use crate::relational_jobs::{MaintenanceBackend, MaintenanceLane, MaintenanceOutcome, SettlementEvent};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Duration;

/// Upper bounds in seconds. Requests are bounded by the 30 s request deadline, so larger buckets add nothing.
pub const BUCKETS: [f64; 12] = [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0];

static OTLP_SPANS_DROPPED: AtomicU64 = AtomicU64::new(0);
static OTLP_EXPORT_FAILURES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static REQUEST_LOG_DROPPED: AtomicU64 = AtomicU64::new(0);

/// Inbound webhook outcomes by configured webhook name (operator-defined, so bounded) and a fixed outcome class, plus which
/// secret authenticated. Never a path, header, delivery id or body.
static WEBHOOK_INBOUND: Mutex<BTreeMap<(String, &'static str), u64>> = Mutex::new(BTreeMap::new());
/// What the managed-file scanner decided (RT-05): fixed classes, never a handle, owner, bucket or signature name.
const FILE_SCAN_OUTCOMES: [&str; 5] = ["accepted", "rejected", "timeout", "deferred", "store_error"];
static FILE_SCAN: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// The callback the scan worker counts with.
pub(crate) fn file_scan_observer() -> aip_execution::file_scan::Observer {
    Arc::new(|outcome| {
        if let Some(index) = FILE_SCAN_OUTCOMES.iter().position(|name| *name == outcome) {
            FILE_SCAN[index].fetch_add(1, Ordering::Relaxed);
        }
    })
}

const WEBHOOK_OUTBOUND_OUTCOMES: [&str; 3] = ["delivered", "failed", "unknown"];
static WEBHOOK_OUTBOUND: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];

/// `outcome` is one of: accepted, redelivered, bad_signature, stale, conflict, too_large, bad_request, quota, unavailable.
/// `redelivered` is a delivery whose key already had a run in the job store; it maps to that same job, which the job metrics show once.
pub(crate) fn observe_webhook_inbound(webhook: &str, outcome: &'static str) {
    if let Ok(mut counts) = WEBHOOK_INBOUND.lock() {
        count_bounded(&mut counts, (sanitize_label(webhook), outcome), ("overflow".to_owned(), outcome));
    }
}

/// Which secret authenticated an accepted delivery: `current`, or `previous` while a provider is still rotating.
pub(crate) fn observe_webhook_secret(webhook: &str, previous: bool) {
    observe_webhook_inbound(webhook, if previous { "secret_previous" } else { "secret_current" });
}

/// An outbound delivery attempt. `delivered` is a 2xx receipt, `failed` a refusal or non-2xx that is known not to be accepted,
/// `unknown` a lost answer (the effect may have happened). The destination is never a label.
pub(crate) fn observe_webhook_outbound(outcome: &str) {
    if let Some(index) = WEBHOOK_OUTBOUND_OUTCOMES.iter().position(|name| *name == outcome) {
        WEBHOOK_OUTBOUND[index].fetch_add(1, Ordering::Relaxed);
    }
}

/// Fixed outcome classes: no database URL, principal, query or error text becomes a label.
#[derive(Clone, Copy, Debug)]
pub(crate) enum PoolOutcome {
    Acquired,
    AcquireTimeout,
    AcquireClosed,
    AcquireConnect,
    AcquireCancelled,
    Released,
    ReleaseClosed,
    ReleaseReset,
    ReleaseCancelled,
    Discarded,
}
const POOL_OUTCOMES: [(PoolOutcome, &str, &str); 10] = [
    (PoolOutcome::Acquired, "acquire", "ok"),
    (PoolOutcome::AcquireTimeout, "acquire", "timeout"),
    (PoolOutcome::AcquireClosed, "acquire", "closed"),
    (PoolOutcome::AcquireConnect, "acquire", "connect"),
    (PoolOutcome::AcquireCancelled, "acquire", "cancelled"),
    (PoolOutcome::Released, "release", "ok"),
    (PoolOutcome::ReleaseClosed, "release", "closed"),
    (PoolOutcome::ReleaseReset, "release", "reset"),
    (PoolOutcome::ReleaseCancelled, "release", "cancelled"),
    (PoolOutcome::Discarded, "release", "discarded"),
];
static POOL_COUNTS: [AtomicU64; POOL_OUTCOMES.len()] = [const { AtomicU64::new(0) }; POOL_OUTCOMES.len()];

pub(crate) fn observe_pool(outcome: PoolOutcome) {
    POOL_COUNTS[outcome as usize].fetch_add(1, Ordering::Relaxed);
}

fn pool_counts() -> Vec<((String, String), u64)> {
    POOL_OUTCOMES
        .iter()
        .map(|(outcome, phase, result)| (((*phase).to_owned(), (*result).to_owned()), POOL_COUNTS[*outcome as usize].load(Ordering::Relaxed)))
        .collect()
}

const MAINTENANCE_BACKENDS: [(MaintenanceBackend, &str); 2] = [(MaintenanceBackend::Postgres, "postgres"), (MaintenanceBackend::Mysql, "mysql")];
const MAINTENANCE_LANES: [(MaintenanceLane, &str); 6] = [
    (MaintenanceLane::Claim, "claim"),
    (MaintenanceLane::Schedule, "schedule"),
    (MaintenanceLane::Outbox, "outbox"),
    (MaintenanceLane::Message, "message"),
    (MaintenanceLane::Cleanup, "cleanup"),
    (MaintenanceLane::Workflow, "workflow"),
];
const MAINTENANCE_OUTCOMES: [(MaintenanceOutcome, &str); 4] = [
    (MaintenanceOutcome::Completed, "completed"),
    (MaintenanceOutcome::Error, "error"),
    (MaintenanceOutcome::Timeout, "timeout"),
    (MaintenanceOutcome::Cancelled, "cancelled"),
];
const MAINTENANCE_SERIES: usize = MAINTENANCE_BACKENDS.len() * MAINTENANCE_LANES.len() * MAINTENANCE_OUTCOMES.len();
static MAINTENANCE_COUNTS: [AtomicU64; MAINTENANCE_SERIES] = [const { AtomicU64::new(0) }; MAINTENANCE_SERIES];

fn maintenance_index(backend: MaintenanceBackend, lane: MaintenanceLane, outcome: MaintenanceOutcome) -> usize {
    (backend as usize * MAINTENANCE_LANES.len() + lane as usize) * MAINTENANCE_OUTCOMES.len() + outcome as usize
}

pub(crate) fn observe_maintenance(backend: MaintenanceBackend, lane: MaintenanceLane, outcome: MaintenanceOutcome) {
    MAINTENANCE_COUNTS[maintenance_index(backend, lane, outcome)].fetch_add(1, Ordering::Relaxed);
}

fn maintenance_counts() -> Vec<((String, String, String), u64)> {
    let mut counts = Vec::with_capacity(MAINTENANCE_SERIES);
    for (backend, backend_name) in MAINTENANCE_BACKENDS {
        for (lane, lane_name) in MAINTENANCE_LANES {
            for (outcome, outcome_name) in MAINTENANCE_OUTCOMES {
                let count = MAINTENANCE_COUNTS[maintenance_index(backend, lane, outcome)].load(Ordering::Relaxed);
                counts.push(((backend_name.to_owned(), lane_name.to_owned(), outcome_name.to_owned()), count));
            }
        }
    }
    counts
}

const SETTLEMENT_EVENTS: [(SettlementEvent, &str); 6] = [
    (SettlementEvent::Confirmed, "confirmed"),
    (SettlementEvent::PrecommitError, "precommit_error"),
    (SettlementEvent::AckUnknown, "ack_unknown"),
    (SettlementEvent::LeaseLost, "lease_lost"),
    (SettlementEvent::AbandonedUnknown, "abandoned_unknown"),
    (SettlementEvent::AbandonedOther, "abandoned_other"),
];
const SETTLEMENT_SERIES: usize = MAINTENANCE_BACKENDS.len() * SETTLEMENT_EVENTS.len();
static SETTLEMENT_COUNTS: [AtomicU64; SETTLEMENT_SERIES] = [const { AtomicU64::new(0) }; SETTLEMENT_SERIES];

pub(crate) fn observe_settlement(backend: MaintenanceBackend, event: SettlementEvent) {
    SETTLEMENT_COUNTS[backend as usize * SETTLEMENT_EVENTS.len() + event as usize].fetch_add(1, Ordering::Relaxed);
}

fn settlement_counts() -> Vec<((String, String), u64)> {
    let mut counts = Vec::with_capacity(SETTLEMENT_SERIES);
    for (backend, backend_name) in MAINTENANCE_BACKENDS {
        for (event, event_name) in SETTLEMENT_EVENTS {
            let count = SETTLEMENT_COUNTS[backend as usize * SETTLEMENT_EVENTS.len() + event as usize].load(Ordering::Relaxed);
            counts.push(((backend_name.to_owned(), event_name.to_owned()), count));
        }
    }
    counts
}

pub(crate) fn observe_request_log_drop() {
    REQUEST_LOG_DROPPED.fetch_add(1, Ordering::Relaxed);
}

const MAX_OPERATION_LABELS: usize = 256;
const MAX_COUNTER_SERIES: usize = 4096;

#[derive(Clone, Copy)]
pub(crate) enum OtlpSignal {
    Traces,
    Metrics,
}

pub(crate) fn observe_otlp_export_failure(signal: OtlpSignal) {
    OTLP_EXPORT_FAILURES[signal as usize].fetch_add(1, Ordering::Relaxed);
}

fn otlp_export_failure_counts() -> Vec<(String, u64)> {
    [(OtlpSignal::Traces, "traces"), (OtlpSignal::Metrics, "metrics")]
        .iter()
        .map(|(signal, label)| ((*label).to_owned(), OTLP_EXPORT_FAILURES[*signal as usize].load(Ordering::Relaxed)))
        .collect()
}

/// Queue overflow must remain nonblocking and independent of the resettable log batch.
pub(crate) fn observe_otlp_span_drop() {
    OTLP_SPANS_DROPPED.fetch_add(1, Ordering::Relaxed);
}

pub(crate) fn dropped_span_count() -> u64 {
    OTLP_SPANS_DROPPED.load(Ordering::Relaxed)
}

#[derive(Clone, Default)]
struct Histogram {
    buckets: [u64; BUCKETS.len()],
    count: u64,
    sum: f64,
}

/// Fixed phase labels for the duration and in-flight metrics. A checkout
/// includes semaphore wait, idle selection and (when needed) DB connection.
#[derive(Clone, Copy)]
pub(crate) enum PoolPhase {
    Acquire,
    Release,
}

const POOL_PHASES: [(PoolPhase, &str); 2] = [(PoolPhase::Acquire, "acquire"), (PoolPhase::Release, "release")];

struct PoolPhaseStats {
    in_flight: u64,
    duration: Histogram,
}

impl PoolPhaseStats {
    const fn new() -> Self {
        Self { in_flight: 0, duration: Histogram { buckets: [0; BUCKETS.len()], count: 0, sum: 0.0 } }
    }

    fn begin(&mut self) {
        self.in_flight = self.in_flight.saturating_add(1);
    }

    fn finish(&mut self, elapsed: Duration) {
        self.in_flight = self.in_flight.saturating_sub(1);
        let seconds = elapsed.as_secs_f64();
        for (slot, bound) in self.duration.buckets.iter_mut().zip(BUCKETS) {
            if seconds <= bound {
                *slot = slot.saturating_add(1);
            }
        }
        self.duration.count = self.duration.count.saturating_add(1);
        self.duration.sum += seconds;
    }
}

static POOL_PHASE_STATS: Mutex<[PoolPhaseStats; 2]> = Mutex::new([PoolPhaseStats::new(), PoolPhaseStats::new()]);

pub(crate) fn begin_pool_phase(phase: PoolPhase) {
    let mut stats = POOL_PHASE_STATS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    stats[phase as usize].begin();
}

pub(crate) fn end_pool_phase(phase: PoolPhase, elapsed: Duration) {
    POOL_PHASE_STATS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[phase as usize].finish(elapsed);
}

type PoolPhaseSnapshot = (Vec<(String, u64)>, Vec<DurationHistogramData>);

fn pool_phase_snapshot() -> PoolPhaseSnapshot {
    let stats = POOL_PHASE_STATS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut in_flight = Vec::with_capacity(POOL_PHASES.len());
    let mut durations = Vec::with_capacity(POOL_PHASES.len());
    for (phase, label) in POOL_PHASES {
        let current = &stats[phase as usize];
        in_flight.push((label.to_owned(), current.in_flight));
        let h = &current.duration;
        durations.push((label.to_owned(), BUCKETS.iter().copied().zip(h.buckets).collect(), h.count, h.sum));
    }
    (in_flight, durations)
}

#[derive(Default)]
struct Registry {
    requests: BTreeMap<(&'static str, u16, String), u64>,
    durations: BTreeMap<&'static str, Histogram>,
    operations: BTreeMap<(String, u16, String), u64>,
    operation_durations: BTreeMap<String, Histogram>,
    jobs: BTreeMap<(String, String, String), u64>,
    job_durations: BTreeMap<String, Histogram>,
}

static REGISTRY: Mutex<Registry> = Mutex::new(Registry {
    requests: BTreeMap::new(),
    durations: BTreeMap::new(),
    operations: BTreeMap::new(),
    operation_durations: BTreeMap::new(),
    jobs: BTreeMap::new(),
    job_durations: BTreeMap::new(),
});

fn sanitize_label(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '_' | '-' | '.')).take(64).collect();
    if cleaned.is_empty() {
        "unknown".to_string()
    } else {
        cleaned
    }
}

// Reject unsafe metric labels rather than logging caller-supplied error text.
fn code_label(code: Option<&str>) -> String {
    match code {
        None | Some("") => String::new(),
        Some(code) if crate::wire_codes::lookup(code).is_some() => code.to_owned(),
        _ => "unknown".to_owned(),
    }
}

fn bounded_operation(histograms: &BTreeMap<String, Histogram>, operation: &str) -> String {
    let op = sanitize_label(operation);
    if histograms.contains_key(&op) || histograms.len() < MAX_OPERATION_LABELS {
        op
    } else {
        "overflow".to_owned()
    }
}

fn count_bounded<K: Ord>(map: &mut BTreeMap<K, u64>, key: K, overflow: K) {
    let key = if map.contains_key(&key) || map.len() < MAX_COUNTER_SERIES { key } else { overflow };
    let count = map.entry(key).or_default();
    *count = count.saturating_add(1);
}

/// Counts one finished request. `status` 0 means the connection ended before a reply was written.
pub(crate) fn observe(route: &'static str, status: Option<u16>, code: Option<&str>, elapsed: Duration) {
    let Ok(mut registry) = REGISTRY.lock() else { return };
    count_bounded(&mut registry.requests, (route, status.unwrap_or(0), code_label(code)), ("overflow", 0, "unknown".into()));
    let seconds = elapsed.as_secs_f64();
    let histogram = registry.durations.entry(route).or_default();
    for (slot, bound) in histogram.buckets.iter_mut().zip(BUCKETS) {
        if seconds <= bound {
            *slot += 1;
        }
    }
    histogram.count += 1;
    histogram.sum += seconds;
}

/// Counts one finished operation execution.
pub(crate) fn observe_operation(operation: &str, status: u16, code: Option<&str>, elapsed: Duration) {
    let Ok(mut registry) = REGISTRY.lock() else { return };
    let op = bounded_operation(&registry.operation_durations, operation);
    count_bounded(&mut registry.operations, (op.clone(), status, code_label(code)), ("overflow".into(), 0, "unknown".into()));
    let seconds = elapsed.as_secs_f64();
    let histogram = registry.operation_durations.entry(op).or_default();
    for (slot, bound) in histogram.buckets.iter_mut().zip(BUCKETS) {
        if seconds <= bound {
            *slot += 1;
        }
    }
    histogram.count += 1;
    histogram.sum += seconds;
}

/// Counts one finished durable job attempt or outcome.
pub(crate) fn observe_job(operation: &str, state: &str, code: Option<&str>, elapsed: Duration) {
    let Ok(mut registry) = REGISTRY.lock() else { return };
    let op = bounded_operation(&registry.job_durations, operation);
    let state_str = match state {
        "SUCCEEDED" | "FAILED" | "RETRY" | "CANCELLED" => state.to_string(),
        _ => "unknown".to_owned(),
    };
    count_bounded(&mut registry.jobs, (op.clone(), state_str, code_label(code)), ("overflow".into(), "unknown".into(), "unknown".into()));
    let seconds = elapsed.as_secs_f64();
    let histogram = registry.job_durations.entry(op).or_default();
    for (slot, bound) in histogram.buckets.iter_mut().zip(BUCKETS) {
        if seconds <= bound {
            *slot += 1;
        }
    }
    histogram.count += 1;
    histogram.sum += seconds;
}

pub type DurationHistogramData = (String, Vec<(f64, u64)>, u64, f64);

#[derive(Clone, Debug, Default)]
pub struct MetricsSnapshot {
    pub request_log_dropped: u64,
    pub pool_outcomes: Vec<((String, String), u64)>,
    pub pool_in_flight: Vec<(String, u64)>,
    pub pool_phase_durations: Vec<DurationHistogramData>,
    pub mysql_pool_acquisitions: Vec<((String, String), u64)>,
    pub mysql_pool_in_flight: Vec<(String, u64)>,
    pub mysql_pool_acquisition_durations: Vec<DurationHistogramData>,
    pub maintenance_outcomes: Vec<((String, String, String), u64)>,
    pub settlement_events: Vec<((String, String), u64)>,
    pub otlp_spans_dropped: u64,
    pub otlp_export_failures: u64,
    pub otlp_signal_failures: Vec<(String, u64)>,
    pub requests: Vec<((String, u16, String), u64)>,
    pub request_durations: Vec<DurationHistogramData>,
    pub operations: Vec<((String, u16, String), u64)>,
    pub operation_durations: Vec<DurationHistogramData>,
    pub jobs: Vec<((String, String, String), u64)>,
    pub job_durations: Vec<DurationHistogramData>,
}

/// Takes a snapshot of all accumulated metrics for exporters.
pub fn snapshot() -> MetricsSnapshot {
    let Ok(registry) = REGISTRY.lock() else { return MetricsSnapshot::default() };
    let (pool_in_flight, pool_phase_durations) = pool_phase_snapshot();
    let (mysql_pool_in_flight, mysql_pool_acquisition_durations) = aip_execution::mysql_pool_telemetry::timing_snapshot();
    let otlp_signal_failures = otlp_export_failure_counts();
    MetricsSnapshot {
        request_log_dropped: REQUEST_LOG_DROPPED.load(Ordering::Relaxed),
        pool_outcomes: pool_counts(),
        pool_in_flight,
        pool_phase_durations,
        mysql_pool_acquisitions: aip_execution::mysql_pool_telemetry::snapshot(),
        mysql_pool_in_flight,
        mysql_pool_acquisition_durations,
        maintenance_outcomes: maintenance_counts(),
        settlement_events: settlement_counts(),
        otlp_spans_dropped: dropped_span_count(),
        otlp_export_failures: otlp_signal_failures.iter().map(|(_, count)| count).copied().sum(),
        otlp_signal_failures,
        requests: registry.requests.iter().map(|((r, s, c), n)| ((r.to_string(), *s, c.clone()), *n)).collect(),
        request_durations: registry
            .durations
            .iter()
            .map(|(r, h)| (r.to_string(), BUCKETS.iter().copied().zip(h.buckets).collect(), h.count, h.sum))
            .collect(),
        operations: registry.operations.iter().map(|(k, n)| (k.clone(), *n)).collect(),
        operation_durations: registry
            .operation_durations
            .iter()
            .map(|(op, h)| (op.clone(), BUCKETS.iter().copied().zip(h.buckets).collect(), h.count, h.sum))
            .collect(),
        jobs: registry.jobs.iter().map(|(k, n)| (k.clone(), *n)).collect(),
        job_durations: registry
            .job_durations
            .iter()
            .map(|(op, h)| (op.clone(), BUCKETS.iter().copied().zip(h.buckets).collect(), h.count, h.sum))
            .collect(),
    }
}

/// The current values as Prometheus text (version 0.0.4).
pub(crate) fn render() -> String {
    let Ok(registry) = REGISTRY.lock() else { return String::new() };
    let mut out = String::new();
    out.push_str("# HELP aip_request_log_dropped_total Request log lines dropped from the bounded writer queue.\n# TYPE aip_request_log_dropped_total counter\n");
    out.push_str(&format!("aip_request_log_dropped_total {}\n", REQUEST_LOG_DROPPED.load(Ordering::Relaxed)));
    out.push_str("# HELP aip_webhook_inbound_total Inbound webhook deliveries by configured webhook and outcome (secret_current and secret_previous show rotation progress).\n# TYPE aip_webhook_inbound_total counter\n");
    if let Ok(counts) = WEBHOOK_INBOUND.lock() {
        for ((webhook, outcome), count) in counts.iter() {
            out.push_str(&format!("aip_webhook_inbound_total{{webhook=\"{webhook}\",outcome=\"{outcome}\"}} {count}\n"));
        }
    }
    out.push_str("# HELP aip_webhook_outbound_total Outbound webhook delivery attempts: delivered, failed (known refusal) or unknown (lost answer).\n# TYPE aip_webhook_outbound_total counter\n");
    for (name, count) in WEBHOOK_OUTBOUND_OUTCOMES.iter().zip(&WEBHOOK_OUTBOUND) {
        out.push_str(&format!("aip_webhook_outbound_total{{outcome=\"{name}\"}} {}\n", count.load(Ordering::Relaxed)));
    }
    out.push_str("# HELP aip_file_scan_total Scan results of quarantined managed files: accepted, rejected (infected), timeout (rejected for waiting too long), deferred (scanner unavailable, retried) and store_error.\n# TYPE aip_file_scan_total counter\n");
    for (name, count) in FILE_SCAN_OUTCOMES.iter().zip(&FILE_SCAN) {
        out.push_str(&format!("aip_file_scan_total{{outcome=\"{name}\"}} {}\n", count.load(Ordering::Relaxed)));
    }
    crate::rollout::render_metrics(&mut out);
    crate::job_pools::render_metrics(&mut out);
    out.push_str("# HELP aip_db_pool_operations_total PostgreSQL pool lifecycle outcomes.\n# TYPE aip_db_pool_operations_total counter\n");
    for ((phase, result), count) in pool_counts() {
        out.push_str(&format!("aip_db_pool_operations_total{{phase=\"{phase}\",result=\"{result}\"}} {count}\n"));
    }
    let (pool_in_flight, pool_phase_durations) = pool_phase_snapshot();
    out.push_str("# HELP aip_db_pool_in_flight Polled PostgreSQL pool operations still in progress.\n# TYPE aip_db_pool_in_flight gauge\n");
    for (phase, count) in pool_in_flight {
        out.push_str(&format!("aip_db_pool_in_flight{{phase=\"{phase}\"}} {count}\n"));
    }
    out.push_str("# HELP aip_db_pool_operation_duration_seconds PostgreSQL acquire or release operation elapsed time, including cancellations.\n");
    out.push_str("# TYPE aip_db_pool_operation_duration_seconds histogram\n");
    for (phase, buckets, count, sum) in pool_phase_durations {
        for (bound, n) in buckets {
            out.push_str(&format!("aip_db_pool_operation_duration_seconds_bucket{{phase=\"{phase}\",le=\"{bound}\"}} {n}\n"));
        }
        out.push_str(&format!("aip_db_pool_operation_duration_seconds_bucket{{phase=\"{phase}\",le=\"+Inf\"}} {count}\n"));
        out.push_str(&format!("aip_db_pool_operation_duration_seconds_count{{phase=\"{phase}\"}} {count}\n"));
        out.push_str(&format!("aip_db_pool_operation_duration_seconds_sum{{phase=\"{phase}\"}} {sum}\n"));
    }
    out.push_str("# HELP aip_mysql_pool_acquisitions_total MySQL bounded connection and transaction acquisition outcomes.\n# TYPE aip_mysql_pool_acquisitions_total counter\n");
    for ((kind, result), count) in aip_execution::mysql_pool_telemetry::snapshot() {
        out.push_str(&format!("aip_mysql_pool_acquisitions_total{{kind=\"{kind}\",result=\"{result}\"}} {count}\n"));
    }
    let (mysql_in_flight, mysql_durations) = aip_execution::mysql_pool_telemetry::timing_snapshot();
    out.push_str("# HELP aip_mysql_pool_in_flight Polled MySQL acquisition operations still in progress.\n# TYPE aip_mysql_pool_in_flight gauge\n");
    for (kind, count) in mysql_in_flight {
        out.push_str(&format!("aip_mysql_pool_in_flight{{kind=\"{kind}\"}} {count}\n"));
    }
    out.push_str(
        "# HELP aip_mysql_pool_acquisition_duration_seconds MySQL connection or transaction acquisition elapsed time, including cancellations.\n",
    );
    out.push_str("# TYPE aip_mysql_pool_acquisition_duration_seconds histogram\n");
    for (kind, buckets, count, sum) in mysql_durations {
        for (bound, n) in buckets {
            out.push_str(&format!("aip_mysql_pool_acquisition_duration_seconds_bucket{{kind=\"{kind}\",le=\"{bound}\"}} {n}\n"));
        }
        out.push_str(&format!("aip_mysql_pool_acquisition_duration_seconds_bucket{{kind=\"{kind}\",le=\"+Inf\"}} {count}\n"));
        out.push_str(&format!("aip_mysql_pool_acquisition_duration_seconds_count{{kind=\"{kind}\"}} {count}\n"));
        out.push_str(&format!("aip_mysql_pool_acquisition_duration_seconds_sum{{kind=\"{kind}\"}} {sum}\n"));
    }
    out.push_str("# HELP aip_job_supervisor_waits_total Local durable supervisor waits by backend, lane and outcome.\n# TYPE aip_job_supervisor_waits_total counter\n");
    for ((backend, lane, outcome), count) in maintenance_counts() {
        out.push_str(&format!("aip_job_supervisor_waits_total{{backend=\"{backend}\",lane=\"{lane}\",outcome=\"{outcome}\"}} {count}\n"));
    }
    out.push_str(
        "# HELP aip_job_settlement_events_total Local durable settlement events by backend.\n# TYPE aip_job_settlement_events_total counter\n",
    );
    for ((backend, event), count) in settlement_counts() {
        out.push_str(&format!("aip_job_settlement_events_total{{backend=\"{backend}\",event=\"{event}\"}} {count}\n"));
    }
    out.push_str("# HELP aip_otlp_spans_dropped_total Spans dropped because the OTLP export queue was full or closed.\n");
    out.push_str("# TYPE aip_otlp_spans_dropped_total counter\n");
    out.push_str(&format!("aip_otlp_spans_dropped_total {}\n", dropped_span_count()));
    out.push_str("# HELP aip_otlp_export_failures_total Failed OTLP HTTP export batches.\n");
    out.push_str("# TYPE aip_otlp_export_failures_total counter\n");
    let signal_failures = otlp_export_failure_counts();
    let total: u64 = signal_failures.iter().map(|(_, count)| count).copied().sum();
    out.push_str(&format!("aip_otlp_export_failures_total {total}\n"));
    out.push_str("# HELP aip_otlp_signal_export_failures_total Failed OTLP HTTP batches by signal.\n");
    out.push_str("# TYPE aip_otlp_signal_export_failures_total counter\n");
    for (signal, count) in signal_failures {
        out.push_str(&format!("aip_otlp_signal_export_failures_total{{signal=\"{signal}\"}} {count}\n"));
    }
    out.push_str("# HELP aip_requests_total Finished HTTP requests by route, status and AIP error code.\n");
    out.push_str("# TYPE aip_requests_total counter\n");
    for ((route, status, code), n) in &registry.requests {
        out.push_str(&format!("aip_requests_total{{route=\"{route}\",status=\"{status}\",code=\"{code}\"}} {n}\n"));
    }
    out.push_str("# HELP aip_request_duration_seconds Time from accepting a request to finishing its reply.\n");
    out.push_str("# TYPE aip_request_duration_seconds histogram\n");
    for (route, histogram) in &registry.durations {
        for (n, bound) in histogram.buckets.iter().zip(BUCKETS) {
            out.push_str(&format!("aip_request_duration_seconds_bucket{{route=\"{route}\",le=\"{bound}\"}} {n}\n"));
        }
        out.push_str(&format!("aip_request_duration_seconds_bucket{{route=\"{route}\",le=\"+Inf\"}} {}\n", histogram.count));
        out.push_str(&format!("aip_request_duration_seconds_sum{{route=\"{route}\"}} {}\n", histogram.sum));
        out.push_str(&format!("aip_request_duration_seconds_count{{route=\"{route}\"}} {}\n", histogram.count));
    }
    out.push_str("# HELP aip_operations_total Finished operations by name, status and AIP error code.\n");
    out.push_str("# TYPE aip_operations_total counter\n");
    for ((operation, status, code), n) in &registry.operations {
        out.push_str(&format!("aip_operations_total{{operation=\"{operation}\",status=\"{status}\",code=\"{code}\"}} {n}\n"));
    }
    out.push_str("# HELP aip_operation_duration_seconds Duration of operation executions.\n");
    out.push_str("# TYPE aip_operation_duration_seconds histogram\n");
    for (operation, histogram) in &registry.operation_durations {
        for (n, bound) in histogram.buckets.iter().zip(BUCKETS) {
            out.push_str(&format!("aip_operation_duration_seconds_bucket{{operation=\"{operation}\",le=\"{bound}\"}} {n}\n"));
        }
        out.push_str(&format!("aip_operation_duration_seconds_bucket{{operation=\"{operation}\",le=\"+Inf\"}} {}\n", histogram.count));
        out.push_str(&format!("aip_operation_duration_seconds_sum{{operation=\"{operation}\"}} {}\n", histogram.sum));
        out.push_str(&format!("aip_operation_duration_seconds_count{{operation=\"{operation}\"}} {}\n", histogram.count));
    }
    out.push_str("# HELP aip_jobs_total Finished durable job runs and attempts by operation, state and AIP error code.\n");
    out.push_str("# TYPE aip_jobs_total counter\n");
    for ((operation, state, code), n) in &registry.jobs {
        out.push_str(&format!("aip_jobs_total{{operation=\"{operation}\",state=\"{state}\",code=\"{code}\"}} {n}\n"));
    }
    out.push_str("# HELP aip_job_duration_seconds Duration of durable job attempts.\n");
    out.push_str("# TYPE aip_job_duration_seconds histogram\n");
    for (operation, histogram) in &registry.job_durations {
        for (n, bound) in histogram.buckets.iter().zip(BUCKETS) {
            out.push_str(&format!("aip_job_duration_seconds_bucket{{operation=\"{operation}\",le=\"{bound}\"}} {n}\n"));
        }
        out.push_str(&format!("aip_job_duration_seconds_bucket{{operation=\"{operation}\",le=\"+Inf\"}} {}\n", histogram.count));
        out.push_str(&format!("aip_job_duration_seconds_sum{{operation=\"{operation}\"}} {}\n", histogram.sum));
        out.push_str(&format!("aip_job_duration_seconds_count{{operation=\"{operation}\"}} {}\n", histogram.count));
    }
    out
}

/// Compares the scrape token without an early exit on the first differing byte.
pub(crate) fn token_matches(expected: &str, authorization: Option<&str>) -> bool {
    use sha2::{Digest, Sha256};
    let Some(given) = authorization.and_then(|value| value.strip_prefix("Bearer ")) else { return false };
    let (a, b) = (Sha256::digest(expected.as_bytes()), Sha256::digest(given.as_bytes()));
    a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhook_counters_use_fixed_outcomes_and_a_sanitized_configured_name() {
        observe_webhook_inbound("orders", "accepted");
        observe_webhook_inbound("orders", "bad_signature");
        observe_webhook_secret("orders", true);
        observe_webhook_inbound("evil\"name{}\n", "stale");
        observe_webhook_outbound("delivered");
        observe_webhook_outbound("unknown");
        observe_webhook_outbound("https://subscriber.example/hook");
        let text = render();
        assert!(text.contains("aip_webhook_inbound_total{webhook=\"orders\",outcome=\"accepted\"}"), "{text}");
        assert!(text.contains("aip_webhook_inbound_total{webhook=\"orders\",outcome=\"secret_previous\"}"));
        assert!(text.contains("aip_webhook_outbound_total{outcome=\"unknown\"}"));
        assert!(!text.contains("subscriber.example") && !text.contains("evil\""), "no free text becomes a label");
    }

    #[test]
    fn histogram_buckets_are_cumulative_and_codes_stay_labels() {
        observe("metrics_test", Some(200), None, Duration::from_millis(3));
        observe("metrics_test", Some(200), Some("WIRE.BAD_VALUE"), Duration::from_millis(70));
        let text = render();
        assert!(text.contains("aip_requests_total{route=\"metrics_test\",status=\"200\",code=\"\"} 1\n"), "{text}");
        assert!(text.contains("aip_requests_total{route=\"metrics_test\",status=\"200\",code=\"WIRE.BAD_VALUE\"} 1\n"), "{text}");
        assert!(text.contains("aip_request_duration_seconds_bucket{route=\"metrics_test\",le=\"0.005\"} 1\n"), "{text}");
        assert!(text.contains("aip_request_duration_seconds_bucket{route=\"metrics_test\",le=\"0.1\"} 2\n"), "{text}");
        assert!(text.contains("aip_request_duration_seconds_count{route=\"metrics_test\"} 2\n"), "{text}");
    }

    #[test]
    fn operations_and_jobs_metrics_render_properly() {
        observe_operation("compute_summary", 200, None, Duration::from_millis(15));
        observe_operation("compute_summary", 400, Some("WIRE.ACCESS_DENIED"), Duration::from_millis(50));
        observe_job("backup", "SUCCEEDED", None, Duration::from_millis(250));
        observe_job("backup", "FAILED", Some("WIRE.WORKER_FAILED"), Duration::from_millis(500));
        let text = render();
        assert!(text.contains("aip_operations_total{operation=\"compute_summary\",status=\"200\",code=\"\"} 1\n"), "{text}");
        assert!(text.contains("aip_operations_total{operation=\"compute_summary\",status=\"400\",code=\"WIRE.ACCESS_DENIED\"} 1\n"), "{text}");
        assert!(text.contains("aip_operation_duration_seconds_count{operation=\"compute_summary\"} 2\n"), "{text}");
        assert!(text.contains("aip_jobs_total{operation=\"backup\",state=\"SUCCEEDED\",code=\"\"} 1\n"), "{text}");
        assert!(text.contains("aip_jobs_total{operation=\"backup\",state=\"FAILED\",code=\"WIRE.WORKER_FAILED\"} 1\n"), "{text}");
        assert!(text.contains("aip_job_duration_seconds_count{operation=\"backup\"} 2\n"), "{text}");

        let snap = snapshot();
        assert!(snap.operations.iter().any(|((op, s, c), n)| op == "compute_summary" && *s == 200 && c.is_empty() && *n == 1));
        assert!(snap.jobs.iter().any(|((op, state, c), n)| op == "backup" && state == "SUCCEEDED" && c.is_empty() && *n == 1));
    }

    #[test]
    fn unsafe_labels_and_unbounded_series_are_not_exposed() {
        assert_eq!(code_label(Some("WIRE.BAD_VALUE")), "WIRE.BAD_VALUE");
        assert_eq!(code_label(Some(&"private_secret".to_ascii_uppercase())), "unknown");
        assert_eq!(code_label(Some("secret\"\n")), "unknown");
        let mut map = BTreeMap::new();
        for index in 0..MAX_COUNTER_SERIES + 100 {
            count_bounded(&mut map, index, usize::MAX);
        }
        assert_eq!(map.len(), MAX_COUNTER_SERIES + 1);
        assert_eq!(map.get(&usize::MAX), Some(&100));
        assert_eq!(map.values().sum::<u64>(), (MAX_COUNTER_SERIES + 100) as u64);
        let histograms = (0..MAX_OPERATION_LABELS).map(|n| (format!("op{n}"), Histogram::default())).collect();
        assert_eq!(bounded_operation(&histograms, "op1"), "op1");
        assert_eq!(bounded_operation(&histograms, "new"), "overflow");
    }

    #[test]
    fn pool_and_request_log_counters_have_fixed_labels_and_are_cumulative() {
        let before = snapshot();
        for (outcome, _, _) in POOL_OUTCOMES {
            observe_pool(outcome);
        }
        observe_request_log_drop();
        let after = snapshot();
        assert!(after.request_log_dropped > before.request_log_dropped);
        assert_eq!(after.pool_outcomes.len(), POOL_OUTCOMES.len());
        let scrape = render();
        for (((phase, result), old), ((next_phase, next_result), new)) in before.pool_outcomes.iter().zip(&after.pool_outcomes) {
            assert_eq!((phase, result), (next_phase, next_result));
            assert!(new > old);
            assert!(scrape.contains(&format!("aip_db_pool_operations_total{{phase=\"{phase}\",result=\"{result}\"}} ")));
        }
        assert!(scrape.contains("aip_request_log_dropped_total "));
    }

    #[test]
    fn pool_phase_stats_track_in_flight_and_cumulative_buckets() {
        let mut stats = PoolPhaseStats::new();
        assert_eq!(stats.in_flight, 0);
        stats.begin();
        stats.begin();
        assert_eq!(stats.in_flight, 2);
        stats.finish(Duration::from_millis(3));
        assert_eq!(stats.in_flight, 1);
        stats.finish(Duration::from_millis(70));
        assert_eq!(stats.in_flight, 0);
        assert_eq!(stats.duration.count, 2);
        assert_eq!(stats.duration.buckets[0], 1);
        assert_eq!(stats.duration.buckets[4], 2);
        assert!((stats.duration.sum - 0.073).abs() < 1e-12);
        stats.begin();
        stats.finish(Duration::from_secs(31));
        assert_eq!(stats.duration.count, 3);
        assert_eq!(stats.duration.buckets[BUCKETS.len() - 1], 2);
        assert_eq!(stats.in_flight, 0);

        let snap = snapshot();
        assert_eq!(snap.pool_in_flight.len(), 2);
        assert_eq!(snap.pool_phase_durations.len(), 2);
        let text = render();
        assert!(text.contains("# TYPE aip_db_pool_in_flight gauge"));
        assert!(text.contains("# TYPE aip_db_pool_operation_duration_seconds histogram"));
        for (_, phase) in POOL_PHASES {
            assert!(text.contains(&format!("aip_db_pool_in_flight{{phase=\"{phase}\"}} ")));
            assert!(text.contains(&format!("aip_db_pool_operation_duration_seconds_bucket{{phase=\"{phase}\",le=\"+Inf\"}} ")));
            assert!(text.contains(&format!("aip_db_pool_operation_duration_seconds_count{{phase=\"{phase}\"}} ")));
        }
    }

    #[test]
    fn otlp_failure_snapshot_preserves_total_and_fixed_signal_labels() {
        let snap = snapshot();
        assert_eq!(snap.otlp_signal_failures.len(), 2);
        let total: u64 = snap.otlp_signal_failures.iter().map(|(_, count)| count).copied().sum();
        assert_eq!(snap.otlp_export_failures, total);
        let scrape = render();
        for signal in ["traces", "metrics"] {
            assert!(scrape.contains(&format!("aip_otlp_signal_export_failures_total{{signal=\"{signal}\"}} ")));
        }
    }

    #[test]
    fn mysql_pool_timing_exports_only_fixed_kind_series() {
        let snap = snapshot();
        assert_eq!(snap.mysql_pool_in_flight.len(), 2);
        assert_eq!(snap.mysql_pool_acquisition_durations.len(), 2);
        let text = render();
        assert!(text.contains("# TYPE aip_mysql_pool_in_flight gauge"));
        assert!(text.contains("# TYPE aip_mysql_pool_acquisition_duration_seconds histogram"));
        for kind in ["connection", "transaction"] {
            assert!(text.contains(&format!("aip_mysql_pool_in_flight{{kind=\"{kind}\"}} ")));
            assert!(text.contains(&format!("aip_mysql_pool_acquisition_duration_seconds_bucket{{kind=\"{kind}\",le=\"+Inf\"}} ")));
            assert!(text.contains(&format!("aip_mysql_pool_acquisition_duration_seconds_count{{kind=\"{kind}\"}} ")));
            assert!(text.contains(&format!("aip_mysql_pool_acquisition_duration_seconds_sum{{kind=\"{kind}\"}} ")));
        }
    }

    #[test]
    fn settlement_events_keep_unknown_and_abandoned_separate() {
        let before = snapshot();
        for (backend, _) in MAINTENANCE_BACKENDS {
            for (event, _) in SETTLEMENT_EVENTS {
                observe_settlement(backend, event);
            }
            crate::relational_jobs::observe_abandoned_settlement(backend, true);
            crate::relational_jobs::observe_abandoned_settlement(backend, false);
        }
        let after = snapshot();
        assert_eq!(after.settlement_events.len(), 12);
        let scrape = render();
        for ((labels, old), (next_labels, new)) in before.settlement_events.iter().zip(&after.settlement_events) {
            assert_eq!(labels, next_labels);
            let minimum = if labels.1.starts_with("abandoned_") { 2 } else { 1 };
            assert!(new.saturating_sub(*old) >= minimum);
            let (backend, event) = labels;
            assert!(scrape.contains(&format!("aip_job_settlement_events_total{{backend=\"{backend}\",event=\"{event}\"}} ")));
        }
    }

    #[test]
    fn only_the_exact_bearer_token_opens_the_scrape() {
        assert!(token_matches("s3cret-token", Some("Bearer s3cret-token")));
        for given in [None, Some("s3cret-token"), Some("Bearer s3cret-toke"), Some("bearer s3cret-token"), Some("Bearer ")] {
            assert!(!token_matches("s3cret-token", given), "{given:?}");
        }
    }
}
