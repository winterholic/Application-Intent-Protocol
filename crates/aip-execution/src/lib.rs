mod jobs;

pub mod application_schema;

#[doc(hidden)]
pub mod storage_identity;

pub mod durable_admission;
pub mod durable_lifecycle;
pub mod job_backoff;
/// PostgreSQL pool operation telemetry, independent of transport rendering.
pub mod pg_pool_telemetry;
/// Shared execution durable principal and error value contract.
pub mod principal;
/// Shared values for relational execution adapters.
pub mod relational_contract;

pub use jobs::{Claimed, Error, JOB_STATE_QUEUED, JobResult, Lease, NewRun, QueueScope, Redrive, Rejection, Run, RunSummary, Store, ddl};

pub mod file_policy;
pub mod file_scan;
pub mod files;
pub mod user_oauth;

pub mod events;

pub mod effect_settlement;
pub mod egress;

pub mod model_usage;

pub mod stream_effects;

pub mod integrations;

pub mod object_ledger;

pub mod objects;
pub mod provider_probe;

pub mod messages;

pub mod workflow;
pub mod workflow_compensate;
pub mod workflow_when;

#[cfg(feature = "external-brokers")]
pub mod brokers;

pub mod gcs;
pub mod operator_audit;
pub mod rag;
pub mod rate_limit;
pub mod secret_provider;
pub mod trace_context;

/// Runtime storage is kept outside the application catalog managed by migrations.
pub fn infrastructure_schema(deployment_schema: &str) -> Result<String, &'static str> {
    use sha2::{Digest, Sha256};
    if !deployment_schema.starts_with("aip_")
        || deployment_schema.len() > 63
        || !deployment_schema.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
    {
        return Err("invalid deployment schema");
    }
    let hash = format!("{:x}", Sha256::digest(deployment_schema.as_bytes()));
    Ok(format!("aip_infra_{}", &hash[..52]))
}

pub mod blind_index;
pub mod encrypted_journal;
pub mod encryption;
pub mod encryption_boundary;
pub mod read_opener;
pub mod rekey;
pub mod write_sealer;

#[doc(hidden)]
pub mod workflow_plan;

/// Fixed-cardinality MySQL checkout telemetry shared by the driver and exporters.
pub mod mysql_pool_telemetry {
    use std::{
        future::Future,
        sync::{
            Mutex,
            atomic::{AtomicU64, Ordering},
        },
        time::{Duration, Instant},
    };

    #[derive(Clone, Copy)]
    pub enum Kind {
        Connection,
        Transaction,
    }

    const KINDS: [&str; 2] = ["connection", "transaction"];
    const RESULTS: [&str; 4] = ["ok", "timeout", "error", "cancelled"];
    static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

    // Same bounds as the transport histograms; no unbounded labels or samples.
    const BUCKETS: [f64; 12] = [0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0];

    struct Timing {
        in_flight: u64,
        buckets: [u64; BUCKETS.len()],
        count: u64,
        sum: f64,
    }

    impl Timing {
        const fn new() -> Self {
            Self { in_flight: 0, buckets: [0; BUCKETS.len()], count: 0, sum: 0.0 }
        }

        fn finish(&mut self, elapsed: Duration) {
            self.in_flight = self.in_flight.saturating_sub(1);
            let seconds = elapsed.as_secs_f64();
            for (slot, bound) in self.buckets.iter_mut().zip(BUCKETS) {
                if seconds <= bound {
                    *slot = slot.saturating_add(1);
                }
            }
            self.count = self.count.saturating_add(1);
            self.sum += seconds;
        }
    }

    static TIMINGS: Mutex<[Timing; 2]> = Mutex::new([Timing::new(), Timing::new()]);

    struct Attempt {
        kind: Kind,
        completed: bool,
        started: Instant,
    }

    impl Attempt {
        fn new(kind: Kind) -> Self {
            let mut timings = TIMINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let timing = &mut timings[kind as usize];
            timing.in_flight = timing.in_flight.saturating_add(1);
            Self { kind, completed: false, started: Instant::now() }
        }

        fn record_duration(&self) {
            TIMINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner)[self.kind as usize].finish(self.started.elapsed());
        }

        fn finish(mut self, result: usize) {
            self.completed = true;
            self.record_duration();
            COUNTS[self.kind as usize * RESULTS.len() + result].fetch_add(1, Ordering::Relaxed);
        }
    }

    impl Drop for Attempt {
        fn drop(&mut self) {
            if !self.completed {
                self.record_duration();
                COUNTS[self.kind as usize * RESULTS.len() + 3].fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Times an actual checkout/start future; a dropped, polled future is counted as cancelled.
    pub async fn bounded<T, E>(
        kind: Kind,
        timeout: Duration,
        future: impl Future<Output = Result<T, E>>,
    ) -> Result<Result<T, E>, tokio::time::error::Elapsed> {
        let attempt = Attempt::new(kind);
        let result = tokio::time::timeout(timeout, future).await;
        attempt.finish(match &result {
            Ok(Ok(_)) => 0,
            Err(_) => 1,
            Ok(Err(_)) => 2,
        });
        result
    }

    pub fn snapshot() -> Vec<((String, String), u64)> {
        KINDS
            .iter()
            .enumerate()
            .flat_map(|(k, kind)| {
                RESULTS
                    .iter()
                    .enumerate()
                    .map(move |(r, result)| (((*kind).to_owned(), (*result).to_owned()), COUNTS[k * RESULTS.len() + r].load(Ordering::Relaxed)))
            })
            .collect()
    }

    pub type AcquisitionHistogram = (String, Vec<(f64, u64)>, u64, f64);
    pub type TimingSnapshot = (Vec<(String, u64)>, Vec<AcquisitionHistogram>);

    /// Process-wide polled acquisition gauge and cumulative elapsed-time histograms.
    pub fn timing_snapshot() -> TimingSnapshot {
        let timings = TIMINGS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut in_flight = Vec::with_capacity(KINDS.len());
        let mut durations = Vec::with_capacity(KINDS.len());
        for (kind, timing) in KINDS.iter().zip(timings.iter()) {
            in_flight.push(((*kind).to_owned(), timing.in_flight));
            durations.push(((*kind).to_owned(), BUCKETS.iter().copied().zip(timing.buckets).collect(), timing.count, timing.sum));
        }
        (in_flight, durations)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn count(kind: &str, result: &str) -> u64 {
            snapshot().into_iter().find(|((k, r), _)| k == kind && r == result).unwrap().1
        }

        #[test]
        fn timing_counts_completed_samples_and_overflow_bucket() {
            let mut timing = Timing::new();
            timing.in_flight = 2;
            timing.finish(Duration::from_millis(5));
            timing.finish(Duration::from_secs(31));
            assert_eq!(timing.in_flight, 0);
            assert_eq!(timing.count, 2);
            assert_eq!(timing.buckets, [1; BUCKETS.len()]);
            assert!((timing.sum - 31.005).abs() < 1e-9);
        }

        #[tokio::test]
        async fn bounded_checkout_records_success_failure_timeout_and_cancellation() {
            let old = snapshot();
            let (_, old_durations) = timing_snapshot();
            let duration = Duration::from_secs(1);
            assert_eq!(bounded(Kind::Connection, duration, async { Ok::<_, ()>(42) }).await.unwrap(), Ok(42));
            assert_eq!(bounded(Kind::Connection, duration, async { Err::<(), _>("private error") }).await.unwrap(), Err("private error"));
            assert!(bounded(Kind::Transaction, Duration::from_millis(1), std::future::pending::<Result<(), ()>>()).await.is_err());
            let mut pending = Box::pin(bounded(Kind::Transaction, duration, std::future::pending::<Result<(), ()>>()));
            assert!(std::future::poll_fn(|cx| std::task::Poll::Ready(pending.as_mut().poll(cx).is_pending())).await);
            drop(pending);
            for (kind, result) in [("connection", "ok"), ("connection", "error"), ("transaction", "timeout"), ("transaction", "cancelled")] {
                let before = old.iter().find(|((k, r), _)| k == kind && r == result).unwrap().1;
                assert!(count(kind, result) > before);
            }
            let (in_flight, durations) = timing_snapshot();
            assert_eq!(in_flight.len(), 2);
            assert_eq!(durations.len(), 2);
            for ((kind, buckets, count, sum), (old_kind, _, old_count, old_sum)) in durations.iter().zip(old_durations.iter()) {
                assert_eq!(kind, old_kind);
                assert!(*count >= old_count + 2);
                assert!(sum >= old_sum);
                assert_eq!(buckets.len(), BUCKETS.len());
                assert!(buckets.windows(2).all(|pair| pair[0].1 <= pair[1].1));
                assert!(buckets.last().unwrap().1 <= *count);
            }
            assert_eq!(snapshot().len(), 8);
            assert!(snapshot().iter().all(|((kind, result), _)| KINDS.contains(&kind.as_str()) && RESULTS.contains(&result.as_str())));
        }
    }
}
