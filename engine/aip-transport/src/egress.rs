//! PostgreSQL counters for the outbound rate limits of named HTTP integrations (HTTP-11). The scopes are the ones
//! `aip_execution::egress::scopes` names; the counting is the inbound limiter's fixed window, so a limit holds across
//! every instance that shares the database. All scopes of one call are admitted in one transaction or none is.
use crate::pool::ConnectionPool;
use aip_execution::egress::{EgressDecision, EgressFuture, EgressLimiter, EgressScope, EgressUnavailable};
use aip_execution::rate_limit::{Decision, Policy, RateLimiter};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

/// The whole decision (connection, locks, statements) must fit in this; storage that is slower is treated as unavailable.
const DECISION_BUDGET: Duration = Duration::from_secs(6);
/// Not a principal of the inbound limiter (those are `actor:`, `durable:` or `anonymous`), so the two never share a counter.
const EGRESS_PRINCIPAL: &str = "aip-egress";

pub struct PgEgressLimiter {
    pool: Arc<ConnectionPool>,
    limiter: RateLimiter,
}

impl PgEgressLimiter {
    pub fn new(pool: Arc<ConnectionPool>, storage_schema: &str) -> Result<Self, &'static str> {
        Ok(Self { pool, limiter: RateLimiter::new(storage_schema)? })
    }
}

impl EgressLimiter for PgEgressLimiter {
    fn admit<'a>(&'a self, scopes: &'a [EgressScope]) -> EgressFuture<'a> {
        Box::pin(async move {
            let deadline = Instant::now() + DECISION_BUDGET;
            tokio::time::timeout_at(deadline, async {
                let mut db = self.pool.acquire_until(deadline).await.map_err(|_| EgressUnavailable)?;
                let items: Vec<(&str, &str, Policy)> = scopes
                    .iter()
                    .map(|scope| (EGRESS_PRINCIPAL, scope.key.as_str(), Policy { limit: scope.window.limit, window: scope.window.window }))
                    .collect();
                let decision = self.limiter.check_all(&mut db, &items).await.map_err(|_| EgressUnavailable)?;
                db.release().await.map_err(|_| EgressUnavailable)?;
                Ok(match decision {
                    Decision::Allowed => EgressDecision::Allowed,
                    Decision::Limited { retry_after_ms } => EgressDecision::Limited { retry_after_ms },
                })
            })
            .await
            .map_err(|_| EgressUnavailable)?
        })
    }
}
