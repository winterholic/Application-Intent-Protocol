//! The whole-request time budget (FINAL-07). A request gets `REQUEST_TIMEOUT` from accept; the steps inside it (SQL, a transaction, a
//! worker call, the connection reset on release) each have their own relative timeout. Run one after the other, those add up past the
//! budget on a slow database. Each step now takes the smaller of its own limit and what is left of the request, through `cap`.
//!
//! The budget lives in a task-local cell set once the request is known to be a bounded one (not an SSE/WebSocket/operation stream or
//! an object transfer, which run for as long as their own protocol says). Outside a server request there is no cell and every
//! step keeps its own limit, so library callers, jobs and tests behave as before.
use std::{cell::Cell, future::Future, time::Duration};
use tokio::time::Instant;

tokio::task_local! {
    static BUDGET: Cell<Option<Instant>>;
}

/// Runs `future` with an (initially unset) budget cell. One per connection task.
pub(crate) async fn with_cell<F: Future>(future: F) -> F::Output {
    BUDGET.scope(Cell::new(None), future).await
}

/// The request's end. Later calls only ever move it earlier.
pub(crate) fn set(deadline: Instant) {
    let _ = BUDGET.try_with(|cell| cell.set(Some(cell.get().map_or(deadline, |current| current.min(deadline)))));
}

/// Object routes answer only inside the ingress deadline (private data is never written to a connection past it), so a step that runs
/// to the deadline leaves no time for the typed error and the client sees a bare closed connection. These routes set their budget this
/// much earlier, so a slow database ends in `WIRE.DB_UNAVAILABLE` that can still be written.
pub(crate) const REPLY_MARGIN: Duration = Duration::from_millis(400);

/// The streaming route is not bounded by the request budget: forget it.
pub(crate) fn clear() {
    let _ = BUDGET.try_with(|cell| cell.set(None));
}

fn limit() -> Option<Instant> {
    BUDGET.try_with(Cell::get).ok().flatten()
}

/// `now + own`, but never later than the request's end.
pub(crate) fn cap(own: Duration) -> Instant {
    let own_end = Instant::now() + own;
    limit().map_or(own_end, |end| end.min(own_end))
}

/// `own`, cut down to what is left of the request.
#[cfg(test)]
pub(crate) fn cap_duration(own: Duration) -> Duration {
    cap(own).saturating_duration_since(Instant::now())
}

/// A limit the definition declares for the work itself (an operation, an extension, a read budget). One within the transport's own
/// `REQUEST_TIMEOUT` is cut to what is left of the request like any other step. One declared longer than that (a read operation may
/// declare up to 30s) is the contract and is honored from the moment the work starts.
pub(crate) fn declared(own: Duration) -> Instant {
    if own > crate::server::REQUEST_TIMEOUT {
        Instant::now() + own
    } else {
        cap(own)
    }
}

/// `tokio::time::timeout(declared limit, future)` under `declared`'s rule.
pub(crate) async fn timeout_declared<F: Future>(own: Duration, future: F) -> Result<F::Output, tokio::time::error::Elapsed> {
    tokio::time::timeout_at(declared(own), future).await
}

/// `tokio::time::timeout(own, future)` that also ends at the request's end.
pub(crate) async fn timeout<F: Future>(own: Duration, future: F) -> Result<F::Output, tokio::time::error::Elapsed> {
    tokio::time::timeout_at(cap(own), future).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_step_is_cut_to_what_is_left_of_the_request_and_unscoped_steps_keep_their_limit() {
        let long = Duration::from_secs(5);
        assert!(cap_duration(long) > Duration::from_millis(4900), "no cell: the step's own limit");
        with_cell(async {
            assert!(cap_duration(long) > Duration::from_millis(4900), "cell without a deadline");
            set(Instant::now() + Duration::from_millis(400));
            assert!(cap_duration(long) <= Duration::from_millis(400), "cut to the request");
            assert!(cap_duration(Duration::from_millis(50)) <= Duration::from_millis(50), "a shorter own limit wins");
            set(Instant::now() + Duration::from_secs(60));
            assert!(cap_duration(long) <= Duration::from_millis(400), "the budget only moves earlier");
            let started = std::time::Instant::now();
            assert!(timeout(long, std::future::pending::<()>()).await.is_err());
            assert!(started.elapsed() < Duration::from_secs(1), "the step ended with the request, not after its own 5s");
            clear();
            assert!(cap_duration(long) > Duration::from_millis(4900));
        })
        .await;
    }
}
