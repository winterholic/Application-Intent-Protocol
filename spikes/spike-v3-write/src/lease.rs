//! SEC-05: the authenticated durable principal of a request holds a row lock for the length of its write transaction.
//!
//! A principal check made before the transaction (or after the commit) cannot be linearised with a revocation, a `min_iat`
//! bump or a disable that commits in between. The write transaction therefore reads the principal's own `aip_principals` row
//! `FOR SHARE` right before it commits: a revocation that committed earlier is seen and the write is refused with nothing
//! stored; a revocation that arrives later waits for this transaction's commit, so the write is ordered before the revocation.
//! READ COMMITTED sees the committed row after waiting. REPEATABLE READ and SERIALIZABLE raise a serialization failure that
//! the owned-transaction retry classifies; the next attempt takes a new snapshot and sees the revocation.
//!
//! The lease covers exactly the principal row. It does not claim to cover deletion of the actor's own resource row, a deployment
//! change or a policy-row change: those are fenced by their own locks (deployment advisory lock, row locks of the policy rows).
use crate::{rej, Reject};
use std::sync::{Arc, OnceLock};
use tokio_postgres::Transaction;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PrincipalLease {
    pub issuer: String,
    pub subject: String,
    pub actor_id: i64,
    pub issued_at: i64,
    pub min_iat: i64,
}

tokio::task_local! {
    static LEASE: Arc<OnceLock<PrincipalLease>>;
}

/// Runs one request with an empty lease cell. The transport binds the verified principal into it once.
pub async fn scope<F: std::future::Future>(future: F) -> F::Output {
    LEASE.scope(Arc::new(OnceLock::new()), future).await
}

/// Binds the request's principal. Only the first call counts; a second is refused so a later layer cannot swap the principal.
pub fn bind(lease: PrincipalLease) -> bool {
    LEASE.try_with(|cell| cell.set(lease).is_ok()).unwrap_or(false)
}

pub fn current() -> Option<PrincipalLease> {
    LEASE.try_with(|cell| cell.get().cloned()).ok().flatten()
}

/// Right before COMMIT of a write made for a durable principal. Without a bound principal (anonymous, development token,
/// internal jobs that carry their own lease) this is a no-op, so existing contracts are unchanged.
pub async fn recheck_before_commit(tx: &Transaction<'_>) -> Result<(), Reject> {
    let Some(lease) = current() else { return Ok(()) };
    let schema = spike_v2_read::sqlgen::schema();
    let row = tx
        .query_opt(
            &format!("SELECT actor_id, enabled, min_iat FROM {schema}.aip_principals WHERE issuer = $1 AND subject = $2 FOR SHARE"),
            &[&lease.issuer, &lease.subject],
        )
        .await
        .map_err(|e| crate::write_err("principal 확인", e))?;
    let Some(row) = row else { return rej("WIRE.UNAUTHENTICATED", "principal이 더 이상 유효하지 않음") };
    let (actor, enabled, min_iat): (i64, bool, i64) = (row.get(0), row.get(1), row.get(2));
    if actor != lease.actor_id || !enabled || min_iat != lease.min_iat || lease.issued_at < min_iat {
        return rej("WIRE.UNAUTHENTICATED", "principal이 더 이상 유효하지 않음");
    }
    Ok(())
}
