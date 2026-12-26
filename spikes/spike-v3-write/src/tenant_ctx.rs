//! SEC-02: the verified actor and the active tenant a request runs under, in a request-scoped cell.
//!
//! The transport binds the context once per request after it checked the actor's active membership. Every database adapter reads it
//! when it hands a connection to the request: PostgreSQL sets two session settings the row-level-security fence reads, MySQL sets two
//! session variables the tenant views read. Kept in this low crate so both adapters see the same cell without depending on the
//! transport.
use std::sync::{Arc, OnceLock};

/// The verified actor and the active tenant a request runs under. Set once per request, never changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantContext {
    pub actor: String,
    pub tenant: String,
}

tokio::task_local! {
    static REQUEST_TENANT: Arc<OnceLock<TenantContext>>;
}

/// Runs a connection's request with an (initially empty) tenant cell. The first `bind` wins; later ones are refused.
pub async fn with_request_cell<F: std::future::Future>(future: F) -> F::Output {
    REQUEST_TENANT.scope(Arc::new(OnceLock::new()), future).await
}

/// Fixes the request's context. `false` when one was already fixed.
pub fn bind(context: TenantContext) -> bool {
    REQUEST_TENANT.try_with(|cell| cell.set(context).is_ok()).unwrap_or(false)
}

pub fn current() -> Option<TenantContext> {
    REQUEST_TENANT.try_with(|cell| cell.get().cloned()).ok().flatten()
}

/// What a replay journal key must also name, so a receipt cannot cross tenants.
pub fn namespace() -> String {
    current().map(|c| format!(":tenant:{}", c.tenant)).unwrap_or_default()
}
