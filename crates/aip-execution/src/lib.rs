mod jobs;

pub use jobs::{Error, JOB_STATE_QUEUED, JobResult, Lease, NewRun, Redrive, Run, RunSummary, Store, ddl};

pub mod files;

pub mod events;

pub mod integrations;

pub mod object_ledger;

pub mod objects;

pub mod messages;

#[cfg(feature = "external-brokers")]
pub mod brokers;

pub mod gcs;
pub mod rag;
pub mod rate_limit;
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

pub mod encrypted_journal;
pub mod encryption;
pub mod read_opener;
pub mod rekey;
pub mod write_sealer;

#[doc(hidden)]
pub mod workflow_plan;

/// Fixed-cardinality MySQL checkout telemetry shared by the driver and exporters.
pub mod mysql_pool_telemetry {
    use std::{future::Future, sync::atomic::{AtomicU64, Ordering}, time::Duration};

    #[derive(Clone, Copy)]
    pub enum Kind {
        Connection,
        Transaction,
    }

    const KINDS: [&str; 2] = ["connection", "transaction"];
    const RESULTS: [&str; 4] = ["ok", "timeout", "error", "cancelled"];
    static COUNTS: [AtomicU64; 8] = [const { AtomicU64::new(0) }; 8];

    struct Attempt {
        kind: Kind,
        completed: bool,
    }

    impl Attempt {
        fn finish(mut self, result: usize) {
            self.completed = true;
            COUNTS[self.kind as usize * RESULTS.len() + result].fetch_add(1, Ordering::Relaxed);
        }
    }

    impl Drop for Attempt {
        fn drop(&mut self) {
            if !self.completed {
                COUNTS[self.kind as usize * RESULTS.len() + 3].fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    /// Times an actual checkout/start future; a dropped, polled future is counted as cancelled.
    pub async fn bounded<T, E>(kind: Kind, timeout: Duration, future: impl Future<Output = Result<T, E>>) -> Result<Result<T, E>, tokio::time::error::Elapsed> {
        let attempt = Attempt { kind, completed: false };
        let result = tokio::time::timeout(timeout, future).await;
        attempt.finish(match &result {
            Ok(Ok(_)) => 0,
            Err(_) => 1,
            Ok(Err(_)) => 2,
        });
        result
    }

    pub fn snapshot() -> Vec<((String, String), u64)> {
        KINDS.iter().enumerate().flat_map(|(k, kind)| {
            RESULTS.iter().enumerate().map(move |(r, result)| {
                (((*kind).to_owned(), (*result).to_owned()), COUNTS[k * RESULTS.len() + r].load(Ordering::Relaxed))
            })
        }).collect()
    }
}
