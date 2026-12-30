//! Outbound rate limits for named HTTP integrations (HTTP-11).
//!
//! The operator declares, per integration, how many calls the server may send in a window: one bucket shared by every
//! caller of that endpoint and, optionally, one bucket per principal. Each bucket may also carry a short burst window.
//! All windows of one call are admitted together or not at all, so a refused call spends no quota anywhere.
//!
//! The counting itself lives in the database (PostgreSQL `rate_limit::RateLimiter`, the MySQL `aip_egress_limits` table),
//! which is what makes the limit hold across server instances. This module owns only the policy types and the scope
//! names, so both adapters count exactly the same buckets.
use sha2::{Digest, Sha256};
use std::{future::Future, pin::Pin, time::Duration};

pub const MAX_EGRESS_LIMIT: u32 = 1_000_000;
pub const MIN_EGRESS_WINDOW: Duration = Duration::from_millis(100);
pub const MAX_EGRESS_WINDOW: Duration = Duration::from_secs(86_400);
/// Principal used for the principal bucket of a call that has none (mail, operator tooling): they share one bucket.
pub const SYSTEM_PRINCIPAL: &str = "(system)";

/// A fixed window: at most `limit` calls from its first call until `window` has passed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EgressWindow {
    pub limit: u32,
    pub window: Duration,
}

impl EgressWindow {
    pub fn is_valid(self) -> bool {
        (1..=MAX_EGRESS_LIMIT).contains(&self.limit) && (MIN_EGRESS_WINDOW..=MAX_EGRESS_WINDOW).contains(&self.window)
    }
}

/// A sustained window and an optional shorter burst window. The burst can only be tighter than the sustained rate:
/// at most `burst.limit` calls per `burst.window`, so an idle bucket cannot be drained in one instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EgressRate {
    pub sustained: EgressWindow,
    pub burst: Option<EgressWindow>,
}

impl EgressRate {
    pub fn is_valid(self) -> bool {
        self.sustained.is_valid()
            && self.burst.is_none_or(|burst| burst.is_valid() && burst.limit <= self.sustained.limit && burst.window <= self.sustained.window)
    }
}

/// What one integration declares.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EgressLimits {
    /// Shared by every caller of the endpoint, across server instances.
    pub endpoint: Option<EgressRate>,
    /// A separate bucket for each principal that triggers calls (the job's owner).
    pub principal: Option<EgressRate>,
}

impl EgressLimits {
    pub fn is_valid(self) -> bool {
        (self.endpoint.is_some() || self.principal.is_some())
            && self.endpoint.is_none_or(EgressRate::is_valid)
            && self.principal.is_none_or(EgressRate::is_valid)
    }
}

/// One counter a call must fit into. `key` is the opaque, fixed-size name both adapters store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EgressScope {
    pub key: String,
    pub window: EgressWindow,
}

/// The counters for one call. The endpoint and principal names only enter a one-way digest, so the stored scope names
/// carry neither the integration name nor the principal.
pub fn scopes(endpoint: &str, principal: &str, limits: &EgressLimits) -> Vec<EgressScope> {
    let key = |kind: &str, tier: &str| {
        let subject = if kind == "principal" { serde_json::json!([endpoint, principal]) } else { serde_json::json!([endpoint]) };
        let bytes = serde_json::to_vec(&serde_json::json!(["aip-egress/1", kind, tier, subject])).expect("a JSON value always serializes");
        format!("{:x}", Sha256::digest(bytes))
    };
    let mut out = Vec::new();
    for (kind, rate) in [("endpoint", limits.endpoint), ("principal", limits.principal)] {
        let Some(rate) = rate else { continue };
        out.push(EgressScope { key: key(kind, "sustained"), window: rate.sustained });
        if let Some(burst) = rate.burst {
            out.push(EgressScope { key: key(kind, "burst"), window: burst });
        }
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EgressDecision {
    Allowed,
    /// At least one bucket is full; the call must not be sent. `retry_after_ms` is when the fullest one resets.
    Limited {
        retry_after_ms: u64,
    },
}

/// The limiter could not decide (storage unreachable, invalid scope). The call is not sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EgressUnavailable;

pub type EgressFuture<'a> = Pin<Box<dyn Future<Output = Result<EgressDecision, EgressUnavailable>> + Send + 'a>>;

/// Admission shared by every server instance. An implementation must count all scopes of a call atomically and leave no
/// count behind when it refuses.
pub trait EgressLimiter: Send + Sync {
    fn admit<'a>(&'a self, scopes: &'a [EgressScope]) -> EgressFuture<'a>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(limit: u32, millis: u64) -> EgressWindow {
        EgressWindow { limit, window: Duration::from_millis(millis) }
    }

    #[test]
    fn scope_names_are_distinct_per_endpoint_principal_and_tier_and_hide_their_inputs() {
        let rate = EgressRate { sustained: window(10, 60_000), burst: Some(window(2, 1_000)) };
        let limits = EgressLimits { endpoint: Some(rate), principal: Some(rate) };
        let a = scopes("crm", "alice", &limits);
        let b = scopes("crm", "bob", &limits);
        let other = scopes("billing", "alice", &limits);
        assert_eq!(a.len(), 4);
        let keys: std::collections::BTreeSet<_> = a.iter().map(|scope| scope.key.clone()).collect();
        assert_eq!(keys.len(), 4, "four distinct counters");
        // The endpoint buckets do not depend on the principal; the principal buckets do.
        assert_eq!(a[0].key, b[0].key);
        assert_eq!(a[1].key, b[1].key);
        assert_ne!(a[2].key, b[2].key);
        assert_ne!(a[3].key, b[3].key);
        assert!(a.iter().zip(&other).all(|(left, right)| left.key != right.key));
        assert!(a.iter().all(|scope| scope.key.len() == 64 && !scope.key.contains("crm") && !scope.key.contains("alice")));
    }

    #[test]
    fn invalid_policies_are_rejected() {
        let ok = EgressRate { sustained: window(10, 60_000), burst: Some(window(10, 1_000)) };
        assert!(EgressLimits { endpoint: Some(ok), principal: None }.is_valid());
        assert!(!EgressLimits::default().is_valid(), "no bucket at all is not a policy");
        for bad in [
            EgressRate { sustained: window(0, 1_000), burst: None },
            EgressRate { sustained: window(1, 99), burst: None },
            EgressRate { sustained: window(MAX_EGRESS_LIMIT + 1, 1_000), burst: None },
            EgressRate { sustained: window(1, 86_400_001), burst: None },
            EgressRate { sustained: window(10, 1_000), burst: Some(window(11, 500)) },
            EgressRate { sustained: window(10, 1_000), burst: Some(window(5, 2_000)) },
        ] {
            assert!(!EgressLimits { endpoint: Some(bad), principal: None }.is_valid(), "{bad:?}");
        }
    }
}
