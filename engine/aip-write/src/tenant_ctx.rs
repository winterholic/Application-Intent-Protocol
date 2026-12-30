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

/// SEC-02: durable objects (jobs, managed files, event streams, messages) belong to an *owner* string, which is already part of every
/// key and filter those stores use. While a tenant is active the owner carries it (`<owner>|tenant=<id>|actor=<id>`), so a row made
/// under one tenant can never be named, listed, read or cancelled under another, with no schema change and no per-store filter.
/// The suffix also lets a background run recover the tenant and actor it was queued under.
pub fn bind_owner(base: String) -> String {
    match current() {
        Some(context) => owner_in(&base, &context.tenant, &context.actor),
        None => base,
    }
}

/// The owner string of `base` under a given tenant and actor, for a step that reaches into a tenant it is not itself running in (an
/// erase of every tenant an account belongs to).
pub fn owner_in(base: &str, tenant: &str, actor: &str) -> String {
    format!("{base}|tenant={tenant}|actor={actor}")
}

/// The owner of a principal outside any tenant: the part before the tenant suffix.
pub fn base_of_owner(owner: &str) -> &str {
    owner.split_once("|tenant=").map_or(owner, |(base, _)| base)
}

/// The tenant and actor an owner string was made under, `None` for an owner made without a tenant.
pub fn context_of_owner(owner: &str) -> Option<TenantContext> {
    let (_, rest) = owner.split_once("|tenant=")?;
    let (tenant, actor) = rest.split_once("|actor=")?;
    (!tenant.is_empty() && !actor.is_empty()).then(|| TenantContext { actor: actor.to_owned(), tenant: tenant.to_owned() })
}

/// Runs a background step (a job run) under the tenant its owner was queued with, so every database connection it takes carries the
/// same fence a request of that tenant has. An owner without a tenant runs with none (and sees no scoped row where a fence exists).
pub async fn run_as_owner<F: std::future::Future>(owner: &str, future: F) -> F::Output {
    run_in(context_of_owner(owner), future).await
}

/// Runs a step under exactly this context (or none), in a cell of its own: a trigger firing, whose tenant is its configuration and not
/// a request header. The caller has already checked the membership. An enclosing context is shadowed, never extended.
pub async fn run_in<F: std::future::Future>(context: Option<TenantContext>, future: F) -> F::Output {
    with_request_cell(async move {
        if let Some(context) = context {
            bind(context);
        }
        future.await
    })
    .await
}

#[cfg(test)]
mod owner_tests {
    use super::*;

    #[tokio::test]
    async fn an_owner_carries_the_active_tenant_and_a_background_run_recovers_it() {
        assert_eq!(bind_owner("o".into()), "o");
        with_request_cell(async {
            assert!(bind(TenantContext { actor: "3".into(), tenant: "7".into() }));
            let owner = bind_owner("o".into());
            assert_eq!(owner, "o|tenant=7|actor=3");
            assert_eq!(context_of_owner(&owner), Some(TenantContext { actor: "3".into(), tenant: "7".into() }));
        })
        .await;
        assert_eq!(context_of_owner("o"), None);
        assert_eq!(context_of_owner("o|tenant=|actor=1"), None);
        run_as_owner("o|tenant=7|actor=3", async {
            assert_eq!(current(), Some(TenantContext { actor: "3".into(), tenant: "7".into() }));
            assert_eq!(bind_owner("o".into()), "o|tenant=7|actor=3");
        })
        .await;
        run_as_owner("o", async { assert_eq!(current(), None) }).await;
    }
}
