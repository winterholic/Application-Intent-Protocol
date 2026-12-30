//! Graceful shutdown (FINAL-06): one drain signal per server.
//!
//! Beginning a drain does four things at once: `/ready` answers not-ready, the listener stops accepting, the job supervisors stop
//! claiming, and long-lived streams (SSE, WebSocket, Socket.IO) close with a reconnectable close so the client can resume on another
//! instance. Requests already being served keep running until they finish or the grace period ends; whatever is still running then is
//! aborted. An aborted job is not lost: its lease expires and another instance (or this one after a restart) takes it over under the
//! lease and effect-journal rules, the same as after a crash. Nothing here makes an external effect exactly-once.
use std::{future::Future, sync::Arc, time::Duration};
use tokio::sync::watch;

/// How long a stopping server waits for in-flight requests and running jobs before it aborts them. Kubernetes' default termination grace
/// is 30 s; this leaves room for the orchestrator's own delay before SIGKILL.
pub const DEFAULT_GRACE: Duration = Duration::from_secs(15);
/// The longest grace an operator may configure.
pub const MAX_GRACE: Duration = Duration::from_secs(300);

#[derive(Clone)]
pub struct Drain(Arc<watch::Sender<bool>>);

impl Default for Drain {
    fn default() -> Self {
        Self(Arc::new(watch::channel(false).0))
    }
}

impl Drain {
    pub fn begin(&self) {
        self.0.send_replace(true);
    }

    pub fn is_draining(&self) -> bool {
        *self.0.borrow()
    }

    /// Resolves once the drain has begun.
    pub async fn begun(&self) {
        let mut receiver = self.0.subscribe();
        let _ = receiver.wait_for(|draining| *draining).await;
    }
}

tokio::task_local! {
    static CURRENT: Drain;
}

/// Runs a connection's task with the server's drain signal reachable from [`closing`].
pub(crate) fn scope<F: Future>(drain: Drain, future: F) -> impl Future<Output = F::Output> {
    CURRENT.scope(drain, future)
}

/// Resolves when the server that owns the current request starts draining; never resolves outside a server task.
pub(crate) async fn closing() {
    match CURRENT.try_with(Clone::clone) {
        Ok(drain) => drain.begun().await,
        Err(_) => std::future::pending::<()>().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn closing_follows_the_scoped_drain_only() {
        // Outside a server task nothing closes.
        assert!(tokio::time::timeout(Duration::from_millis(20), closing()).await.is_err());
        let drain = Drain::default();
        let inside = drain.clone();
        let waiting = tokio::spawn(scope(drain.clone(), async {
            closing().await;
            true
        }));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!waiting.is_finished());
        inside.begin();
        assert!(waiting.await.unwrap());
        // A second server has its own signal.
        let other = Drain::default();
        assert!(!other.is_draining());
    }
}
