//! SEC-05: the authenticated durable principal of a request holds a row lock for the length of its write transaction.
//!
//! A principal check made before the transaction (or after the commit) cannot be linearised with a revocation, a `min_iat`
//! bump or a disable that commits in between. The write transaction therefore reads the principal's own `aip_principals` row
//! `FOR SHARE` right before it commits: a revocation that committed earlier is seen and the write is refused with nothing
//! stored; a revocation that arrives later waits for this transaction's commit, so the write is ordered before the revocation.
//! READ COMMITTED sees the committed row after waiting. REPEATABLE READ and SERIALIZABLE raise a serialization failure that
//! the owned-transaction retry classifies; the next attempt takes a new snapshot and sees the revocation.
//!
//! When the actor is a resource of the application (a `uuid` actor or an adopted external actor table), the actor's own resource
//! row is leased the same way: it is read `FOR SHARE` in the same transaction, so a deletion of the actor row that committed
//! earlier refuses the write and a deletion that arrives later waits for the commit. A deployment change or a policy-row change is
//! fenced by its own lock (deployment advisory lock, row locks of the policy rows).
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
    /// The actor's own resource row when the actor is a resource of the application. `None` when the principal row is the actor.
    pub actor_resource: Option<ActorResource>,
}

/// An actor that is a resource: `table` is its (snake case) table or view name and `uuid` says its row is reached through
/// `aip_actor_identities` (the principal's `actor_id` is the identity handle) instead of being the principal's `actor_id` itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActorResource {
    pub table: String,
    pub uuid: bool,
}

/// The resource actor of a deployment, or `None` when the actor is the principal itself. Mirrors how the authenticator maps a
/// principal to its actor row, so the row that was observed at login is the row that is leased at commit.
pub fn actor_resource(facts: &serde_json::Value) -> Option<ActorResource> {
    let actor = facts["actor"].as_str().unwrap_or("principal");
    let uuid = spike_v2_read::id_wire::id_kind(facts, actor) == "uuid";
    (uuid || (!facts["externalStorage"].is_null() && facts["actorMode"] != "principal"))
        .then(|| ActorResource { table: spike_v2_read::sqlgen::snake(actor), uuid })
}

/// The PostgreSQL statement that locks the actor's row `FOR SHARE`; `$1` is the principal's `actor_id`.
pub fn actor_row_sql(actor: &ActorResource) -> String {
    let schema = spike_v2_read::sqlgen::schema();
    let handle = if actor.uuid { format!("(SELECT i.resource_id FROM {schema}.aip_actor_identities i WHERE i.id = $1)") } else { "$1".to_owned() };
    format!("SELECT a.id::text FROM {schema}.{} a WHERE a.id = {handle} FOR SHARE", actor.table)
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
    if let Some(actor) = &lease.actor_resource {
        // A deleted (or never mapped) actor row means nobody is acting any more, whatever the principal row still says.
        let found = tx.query_opt(actor_row_sql(actor).as_str(), &[&lease.actor_id]).await.map_err(|e| crate::write_err("actor 확인", e))?;
        if found.is_none() {
            return rej("WIRE.UNAUTHENTICATED", "principal이 더 이상 유효하지 않음");
        }
    }
    Ok(())
}
