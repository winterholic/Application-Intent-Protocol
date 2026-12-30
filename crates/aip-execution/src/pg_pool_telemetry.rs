//! Fixed-cardinality PostgreSQL pool operation telemetry.
//!
//! The pool drives these counters and timings; transport only renders snapshots.
//! No connection, tenant, timeout or pool lifecycle policy belongs here.
use std::{
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

pub const BUCKETS: [f64; 12] = [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0];

/// Fixed outcome classes: no database URL, principal, query or error text becomes a label.
#[derive(Clone, Copy, Debug)]
pub enum PoolOutcome {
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
pub const POOL_OUTCOMES: [(PoolOutcome, &str, &str); 10] = [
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

pub fn observe_pool(outcome: PoolOutcome) {
    POOL_COUNTS[outcome as usize].fetch_add(1, Ordering::Relaxed);
}

pub fn pool_counts() -> Vec<((String, String), u64)> {
    POOL_OUTCOMES
        .iter()
        .map(|(outcome, phase, result)| (((*phase).to_owned(), (*result).to_owned()), POOL_COUNTS[*outcome as usize].load(Ordering::Relaxed)))
        .collect()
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
pub enum PoolPhase {
    Acquire,
    Release,
}

pub const POOL_PHASES: [(PoolPhase, &str); 2] = [(PoolPhase::Acquire, "acquire"), (PoolPhase::Release, "release")];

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

pub fn begin_pool_phase(phase: PoolPhase) {
    let mut stats = POOL_PHASE_STATS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    stats[phase as usize].begin();
}

pub fn end_pool_phase(phase: PoolPhase, elapsed: Duration) {
    POOL_PHASE_STATS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[phase as usize].finish(elapsed);
}

pub type PoolPhaseSnapshot = (Vec<(String, u64)>, Vec<DurationHistogramData>);

pub fn pool_phase_snapshot() -> PoolPhaseSnapshot {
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

pub type DurationHistogramData = (String, Vec<(f64, u64)>, u64, f64);

#[cfg(test)]
mod tests {
    use super::*;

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
    }

    #[test]
    fn actual_global_counters_and_phase_snapshots_preserve_fixed_series() {
        // The only unit test in this crate that touches the global PG telemetry registry.
        // The arithmetic test above uses local stats; transport pool tests use a different test binary.
        let before = pool_counts();
        let (before_flight, before_timing) = pool_phase_snapshot();
        for (outcome, _, _) in POOL_OUTCOMES {
            observe_pool(outcome);
        }
        begin_pool_phase(PoolPhase::Acquire);
        begin_pool_phase(PoolPhase::Acquire);
        begin_pool_phase(PoolPhase::Release);
        let (in_flight, _) = pool_phase_snapshot();
        assert_eq!(in_flight, vec![("acquire".to_owned(), before_flight[0].1 + 2), ("release".to_owned(), before_flight[1].1 + 1)]);
        end_pool_phase(PoolPhase::Acquire, Duration::from_millis(3));
        end_pool_phase(PoolPhase::Acquire, Duration::from_millis(70));
        end_pool_phase(PoolPhase::Release, Duration::from_secs(31));
        let after = pool_counts();
        for ((labels, old), (next_labels, new)) in before.iter().zip(&after) {
            assert_eq!(labels, next_labels);
            assert_eq!(*new, old + 1);
        }
        let (after_flight, after_timing) = pool_phase_snapshot();
        assert_eq!(after_flight, before_flight);
        assert_eq!(after_timing[0].2, before_timing[0].2 + 2);
        assert_eq!(after_timing[1].2, before_timing[1].2 + 1);
        assert_eq!(after_timing[0].1[0].1, before_timing[0].1[0].1 + 1);
        assert_eq!(after_timing[0].1[4].1, before_timing[0].1[4].1 + 2);
        assert_eq!(after_timing[1].1.last().unwrap().1, before_timing[1].1.last().unwrap().1);
        assert!((after_timing[0].3 - before_timing[0].3 - 0.073).abs() < 1e-12);
        assert!((after_timing[1].3 - before_timing[1].3 - 31.0).abs() < 1e-12);
    }
}
