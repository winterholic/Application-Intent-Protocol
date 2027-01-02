//! Shared sliding-window admission (SEC-12). The database clock and a row lock per scope arbitrate every instance.
//!
//! Each scope keeps `SUB_BUCKETS + 1` counters of `bucket_ms = ceil(window / SUB_BUCKETS)` milliseconds. A hit is admitted when the
//! counters of every bucket that overlaps the last `window` milliseconds, plus its weight, stay within the limit. A bucket that
//! overlaps the window is counted whole, so the count is never lower than what truly happened in any interval of `window`
//! milliseconds: no interval, whatever its alignment to a clock boundary, admits more than `limit` units. The price is that a
//! hit may be refused up to one bucket (a tenth of the window) before the oldest traffic has fully aged out. A fixed window
//! admitted up to twice the limit across its boundary; this one does not. The arithmetic is [`SlidingWindow`], shared by the
//! PostgreSQL and MySQL stores.
use sha2::{Digest, Sha256};
use std::{future::Future, pin::Pin, time::Duration};
use tokio_postgres::{Client, GenericClient};

#[derive(Clone, Copy, Debug)]
pub struct Policy {
    pub limit: u32,
    pub window: Duration,
}
impl Policy {
    pub fn validate(self) -> Result<Self, &'static str> {
        if self.limit == 0 || self.limit > 1_000_000 || self.window < Duration::from_millis(100) || self.window > Duration::from_secs(86400) {
            return Err("invalid rate limit policy");
        }
        Ok(self)
    }
}
#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    Allowed,
    Limited { retry_after_ms: u64 },
}
/// Rows kept in `aip_rate_limits`; beyond it the oldest scopes are evicted.
const MAX_SCOPES: i64 = 100_000;

/// Sub-buckets per window. More buckets refuse closer to the true sliding window but store more counters per scope.
pub const SUB_BUCKETS: usize = 10;

/// The counters of one scope at one moment: `counts[i]` is the weight admitted in bucket `head - i`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SlidingWindow {
    pub bucket_ms: i64,
    pub head: i64,
    pub counts: Vec<u64>,
}

/// What one admission attempt decided.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Admitted; store this state.
    Allowed(SlidingWindow),
    /// Refused; store nothing. The delay is when enough counted traffic has aged out, never more than the window.
    Limited { retry_after_ms: u64 },
}

impl SlidingWindow {
    pub fn bucket_ms_for(window: Duration) -> i64 {
        (window.as_millis() as i64 + SUB_BUCKETS as i64 - 1) / SUB_BUCKETS as i64
    }

    pub fn empty(bucket_ms: i64, head: i64) -> Self {
        Self { bucket_ms, head, counts: vec![0; SUB_BUCKETS + 1] }
    }

    /// `head,c0,c1,...` text, which both databases store in one column. `None` for a value this module did not write.
    pub fn parse(bucket_ms: i64, head: i64, text: &str) -> Option<Self> {
        let counts: Vec<u64> = text.split(',').map(|part| part.parse().ok()).collect::<Option<_>>()?;
        (counts.len() == SUB_BUCKETS + 1 && bucket_ms > 0).then_some(Self { bucket_ms, head, counts })
    }

    pub fn encode(&self) -> String {
        self.counts.iter().map(u64::to_string).collect::<Vec<_>>().join(",")
    }

    pub fn total(&self) -> u64 {
        self.counts.iter().sum()
    }

    /// Milliseconds since the epoch at which every counter of this state has aged out.
    pub fn expires_at_ms(&self) -> i64 {
        (self.head + SUB_BUCKETS as i64 + 1) * self.bucket_ms
    }

    fn advance(&mut self, now_bucket: i64) {
        let shift = now_bucket - self.head;
        if shift <= 0 {
            // The clock never moves a counter backwards: a database failover to a slower clock keeps counting in the newer bucket.
            return;
        }
        let shift = usize::try_from(shift).unwrap_or(usize::MAX).min(SUB_BUCKETS + 1);
        self.counts.rotate_right(shift);
        for count in self.counts.iter_mut().take(shift) {
            *count = 0;
        }
        self.head = now_bucket;
    }

    /// Admits `weight` units at `now_ms` (the database clock) under `policy`. `stored` is the scope's row, if any; a row written for
    /// a different window length or one that is unreadable is not carried over (the limit is still enforced from empty).
    pub fn admit(stored: Option<Self>, now_ms: i64, policy: Policy, weight: u32) -> Verdict {
        let bucket_ms = Self::bucket_ms_for(policy.window);
        let now_bucket = now_ms.div_euclid(bucket_ms);
        let mut state = stored.filter(|state| state.bucket_ms == bucket_ms).unwrap_or_else(|| Self::empty(bucket_ms, now_bucket));
        state.advance(now_bucket);
        let limit = u64::from(policy.limit);
        let weight = u64::from(weight);
        let total = state.total();
        if total + weight <= limit {
            state.counts[0] += weight;
            return Verdict::Allowed(state);
        }
        // The oldest bucket leaves the counted range first. Walk from it until enough has left.
        let mut remaining = total;
        let mut retry_after_ms = policy.window.as_millis() as i64;
        for age in (0..=SUB_BUCKETS).rev() {
            remaining -= state.counts[age];
            if remaining + weight <= limit {
                // The bucket `head - age` is counted while `head' - SUB_BUCKETS <= head - age`.
                let leaves_at = (state.head - age as i64 + SUB_BUCKETS as i64 + 1) * bucket_ms;
                retry_after_ms = retry_after_ms.min((leaves_at - now_ms).max(1));
                break;
            }
        }
        Verdict::Limited { retry_after_ms: retry_after_ms.max(1) as u64 }
    }
}

/// One spend of a call: the scope's owner and route, its policy and how many units it costs.
pub type Spend<'a> = (&'a str, &'a str, Policy, u32);

/// The scope's storage key and the checks every store makes before it touches its table: a non-empty bounded name, a valid policy and
/// a non-zero weight, no scope twice, at most eight scopes. Sorted by key, which is the lock order of every store.
pub fn keyed_scopes(scopes: &[Spend<'_>]) -> Result<Vec<(String, Policy, u32)>, String> {
    if scopes.is_empty() || scopes.len() > 8 {
        return Err("invalid server admission scope".into());
    }
    let mut keyed = Vec::with_capacity(scopes.len());
    for (principal, route, policy, weight) in scopes {
        policy.validate().map_err(str::to_owned)?;
        if principal.is_empty() || principal.len() > 1024 || route.is_empty() || route.len() > 128 || *weight == 0 {
            return Err("invalid server admission scope".into());
        }
        let scope = format!("{:x}", Sha256::digest(serde_json::to_vec(&(principal, route)).map_err(|_| "invalid scope")?));
        keyed.push((scope, *policy, *weight));
    }
    keyed.sort_by(|left, right| left.0.cmp(&right.0));
    if keyed.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err("invalid server admission scope".into());
    }
    Ok(keyed)
}

/// Where a server instance counts its inbound limits. Every instance of a deployment shares one store, so the limit is
/// deployment-wide. A store that cannot answer returns `Err`, which the server turns into a refusal (fail closed).
pub trait RateStore: Send + Sync {
    /// All scopes of one call are admitted together or none is; see [`RateLimiter::check_weighted`].
    fn check_weighted<'a>(
        &'a self,
        scopes: &'a [Spend<'a>],
        deadline: tokio::time::Instant,
    ) -> Pin<Box<dyn Future<Output = Result<Decision, String>> + Send + 'a>>;
}

#[derive(Clone)]
pub struct RateLimiter {
    schema: String,
}
impl RateLimiter {
    pub fn new(schema: &str) -> Result<Self, &'static str> {
        if !schema.starts_with("aip_") || schema.len() > 63 || !schema.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') {
            return Err("invalid limiter schema");
        }
        Ok(Self { schema: schema.into() })
    }
    /// The statements `install` runs, for callers that provision the table under a different database role.
    pub fn ddl(schema: &str) -> Result<String, &'static str> {
        let limiter = Self::new(schema)?;
        Ok(format!(
            "CREATE TABLE IF NOT EXISTS {0}.aip_rate_limits (scope text PRIMARY KEY, used bigint NOT NULL, reset_at timestamptz NOT NULL, head bigint, bucket_ms bigint, counts text); \
             ALTER TABLE {0}.aip_rate_limits ADD COLUMN IF NOT EXISTS head bigint, ADD COLUMN IF NOT EXISTS bucket_ms bigint, ADD COLUMN IF NOT EXISTS counts text; \
             CREATE INDEX IF NOT EXISTS aip_rate_limits_expiry ON {0}.aip_rate_limits(reset_at)",
            limiter.schema
        ))
    }
    pub async fn install(&self, db: &impl GenericClient) -> Result<(), tokio_postgres::Error> {
        db.batch_execute(&Self::ddl(&self.schema).expect("schema was validated by new")).await
    }
    /// Whether the table has the sliding-window columns. A table provisioned by an older version lacks them until
    /// `aip service provision` runs again with the migration role.
    pub async fn storage_is_current(&self, db: &impl GenericClient) -> bool {
        db.query_opt(&format!("SELECT head, bucket_ms, counts FROM {}.aip_rate_limits WHERE false", self.schema), &[]).await.is_ok()
    }
    pub async fn check(&self, db: &mut Client, principal: &str, route: &str, policy: Policy) -> Result<Decision, String> {
        self.check_all(db, &[(principal, route, policy)]).await
    }
    /// Like [`Self::check_all`], one unit per scope.
    pub async fn check_all(&self, db: &mut Client, scopes: &[(&str, &str, Policy)]) -> Result<Decision, String> {
        let weighted: Vec<_> = scopes.iter().map(|(principal, route, policy)| (*principal, *route, *policy, 1_u32)).collect();
        self.check_weighted(db, &weighted).await
    }
    /// Admits several scopes in one transaction: every scope counts the hit or none does. A refused scope rolls the
    /// transaction back, so the scopes that would have admitted do not spend quota on a call that is not made. Scopes
    /// are locked in sorted order, which keeps two instances that check the same set from deadlocking.
    ///
    /// Every scope spends `weight` units of its window (an estimated query cost, a bundle's step count). A weight above the whole
    /// limit can never be admitted and is refused without touching the window, so one oversized request cannot lock a scope out.
    pub async fn check_weighted(&self, db: &mut Client, scopes: &[(&str, &str, Policy, u32)]) -> Result<Decision, String> {
        let keyed = keyed_scopes(scopes)?;
        let table = format!("{}.aip_rate_limits", self.schema);
        // Existing row locks and the new-scope advisory lock require the
        // current committed window, never a DSN's pre-wait RR snapshot.
        let tx = db
            .build_transaction()
            .isolation_level(tokio_postgres::IsolationLevel::ReadCommitted)
            .start()
            .await
            .map_err(|_| "rate storage unavailable")?;
        tx.batch_execute("SET LOCAL statement_timeout='5s'; SET LOCAL lock_timeout='1s'").await.map_err(|_| "rate storage unavailable")?;
        // A window that already ended carries no state (the next hit starts a new one), so reclaim a bounded batch of
        // them on every check; never accumulate one row per time window.
        tx.execute(&format!("DELETE FROM {table} WHERE scope IN (SELECT scope FROM {table} WHERE reset_at<clock_timestamp() ORDER BY reset_at LIMIT 128 FOR UPDATE SKIP LOCKED)"), &[]).await.map_err(|_| "rate storage unavailable")?;
        let mut limited: Option<u64> = None;
        for (scope, policy, weight) in &keyed {
            if *weight > policy.limit {
                limited = Some(limited.map_or(policy.window.as_millis() as u64, |current| current.max(policy.window.as_millis() as u64)));
                continue;
            }
            match self.admit_scope(&tx, &table, scope, *policy, *weight).await? {
                Decision::Allowed => {}
                Decision::Limited { retry_after_ms } => limited = Some(limited.map_or(retry_after_ms, |current| current.max(retry_after_ms))),
            }
        }
        match limited {
            Some(retry_after_ms) => {
                // Nothing may stay counted for a refused call; the refusal itself changed no row.
                tx.rollback().await.map_err(|_| "rate storage unavailable")?;
                Ok(Decision::Limited { retry_after_ms })
            }
            None => {
                tx.commit().await.map_err(|_| "rate storage unavailable")?;
                Ok(Decision::Allowed)
            }
        }
    }
    async fn admit_scope(
        &self,
        tx: &tokio_postgres::Transaction<'_>,
        table: &str,
        scope: &str,
        policy: Policy,
        weight: u32,
    ) -> Result<Decision, String> {
        // Protect an existing scope from concurrent eviction until the quota
        // update finishes; otherwise an existing hit can become an uncounted insert.
        let lock_scope = format!("SELECT 1 FROM {table} WHERE scope=$1 FOR UPDATE");
        if tx.query_opt(&lock_scope, &[&scope]).await.map_err(|_| "rate storage unavailable")?.is_none() {
            // Serialize only new keys, so authenticated users cannot grow the table without bound.
            tx.query_one("SELECT pg_advisory_xact_lock(1095323726,hashtext($1))", &[&self.schema]).await.map_err(|_| "rate storage unavailable")?;
            // Another instance may have created the same scope while we waited.
            let exists = tx.query_opt(&lock_scope, &[&scope]).await.map_err(|_| "rate storage unavailable")?.is_some();
            let count: i64 = if exists {
                0
            } else {
                tx.query_one(&format!("SELECT count(*) FROM {table}"), &[]).await.map_err(|_| "rate storage unavailable")?.get(0)
            };
            if !exists && count >= MAX_SCOPES {
                // Every scope still has a live window. Make room by evicting the ones that reset soonest: they hold the least
                // quota history, and refusing a new principal outright would lock out real users behind a flood of others.
                let evicted = tx
                    .execute(
                        &format!("DELETE FROM {table} WHERE scope IN (SELECT scope FROM {table} ORDER BY reset_at LIMIT 128 FOR UPDATE SKIP LOCKED)"),
                        &[],
                    )
                    .await
                    .map_err(|_| "rate storage unavailable")?;
                if evicted == 0 {
                    return Err("rate scope quota exceeded".into());
                }
            }
        }
        // The row (when there is one) is locked by now, so what is read here is what this transaction replaces. A state whose
        // expiry passed carries nothing, whichever instance or test ended it.
        let now_ms: i64 =
            tx.query_one("SELECT (extract(epoch FROM clock_timestamp())*1000)::bigint", &[]).await.map_err(|_| "rate storage unavailable")?.get(0);
        let stored = tx
            .query_opt(
                &format!("SELECT head, bucket_ms, counts, (extract(epoch FROM reset_at)*1000)::bigint FROM {table} WHERE scope=$1 FOR UPDATE"),
                &[&scope],
            )
            .await
            .map_err(|_| "rate storage unavailable")?
            .and_then(|row| {
                let (head, bucket_ms, counts, expires): (Option<i64>, Option<i64>, Option<String>, i64) =
                    (row.get(0), row.get(1), row.get(2), row.get(3));
                if expires <= now_ms {
                    return None;
                }
                SlidingWindow::parse(bucket_ms?, head?, &counts?)
            });
        match SlidingWindow::admit(stored, now_ms, policy, weight) {
            Verdict::Allowed(state) => {
                tx.execute(
                    &format!(
                        "INSERT INTO {table} AS current(scope,used,reset_at,head,bucket_ms,counts) VALUES($1,$2,to_timestamp($3::double precision/1000),$4,$5,$6) \
                         ON CONFLICT(scope) DO UPDATE SET used=EXCLUDED.used, reset_at=EXCLUDED.reset_at, head=EXCLUDED.head, bucket_ms=EXCLUDED.bucket_ms, counts=EXCLUDED.counts"
                    ),
                    &[&scope, &(state.total() as i64), &(state.expires_at_ms() as f64), &state.head, &state.bucket_ms, &state.encode()],
                )
                .await
                .map_err(|_| "rate storage unavailable")?;
                Ok(Decision::Allowed)
            }
            Verdict::Limited { retry_after_ms } => Ok(Decision::Limited { retry_after_ms }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(limit: u32, window_ms: u64) -> Policy {
        Policy { limit, window: Duration::from_millis(window_ms) }
    }

    /// Replays hits against the window like a store would: state is replaced only when a hit is admitted.
    struct Replay {
        state: Option<SlidingWindow>,
        admitted: Vec<(i64, u32)>,
        policy: Policy,
    }

    impl Replay {
        fn new(policy: Policy) -> Self {
            Self { state: None, admitted: Vec::new(), policy }
        }

        fn hit(&mut self, now_ms: i64, weight: u32) -> Verdict {
            let verdict = SlidingWindow::admit(self.state.clone(), now_ms, self.policy, weight);
            if let Verdict::Allowed(state) = &verdict {
                self.state = Some(state.clone());
                self.admitted.push((now_ms, weight));
            }
            verdict
        }

        /// The most any interval of `window` milliseconds admitted: the quantity the limit is about.
        fn worst_interval(&self) -> u64 {
            let window = self.policy.window.as_millis() as i64;
            self.admitted
                .iter()
                .map(|(start, _)| self.admitted.iter().filter(|(t, _)| *t >= *start && *t < *start + window).map(|(_, w)| u64::from(*w)).sum::<u64>())
                .max()
                .unwrap_or(0)
        }
    }

    /// The case a fixed window gets wrong: all of the limit just before a boundary and all of it again just after.
    #[test]
    fn a_burst_on_each_side_of_a_window_boundary_is_not_admitted_twice() {
        let policy = policy(10, 1000);
        let mut fixed_boundary = Replay::new(policy);
        for _ in 0..10 {
            assert!(matches!(fixed_boundary.hit(999, 1), Verdict::Allowed(_)));
        }
        // A fixed window that ends at 1000 would admit ten more here, twenty in 2ms.
        for _ in 0..10 {
            assert!(matches!(fixed_boundary.hit(1001, 1), Verdict::Limited { .. }), "the burst before the boundary still counts");
        }
        assert_eq!(fixed_boundary.worst_interval(), 10);
        // It frees up once the traffic is older than the window (plus at most one bucket of conservatism).
        assert!(matches!(fixed_boundary.hit(999 + 1000 + 100, 1), Verdict::Allowed(_)));
    }

    #[test]
    fn no_interval_of_one_window_ever_admits_more_than_the_limit() {
        // A deterministic generator: bursts, silences and weights of every size, over several window lengths and limits.
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut next = move |bound: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % bound
        };
        for (limit, window_ms) in [(1, 100), (3, 250), (10, 1000), (50, 100), (100, 60_000), (7, 999)] {
            for _ in 0..40 {
                let mut replay = Replay::new(policy(limit, window_ms));
                let mut now = 1_700_000_000_000_i64 + next(1000) as i64;
                for _ in 0..400 {
                    now += match next(4) {
                        0 => 0,
                        1 => next(window_ms / 20 + 1),
                        2 => next(window_ms / 2 + 1),
                        _ => next(window_ms * 2 + 1),
                    } as i64;
                    let weight = if next(5) == 0 { next(u64::from(limit)) as u32 + 1 } else { 1 };
                    replay.hit(now, weight);
                }
                assert!(replay.worst_interval() <= u64::from(limit), "limit {limit} per {window_ms}ms admitted {}", replay.worst_interval());
            }
        }
    }

    /// The limit is not met by refusing early: steady traffic at the allowed rate keeps being admitted.
    #[test]
    fn traffic_at_the_allowed_rate_is_admitted_after_the_first_window() {
        let policy = policy(100, 1000);
        let mut replay = Replay::new(policy);
        let (mut admitted, mut refused) = (0, 0);
        for step in 0..3000 {
            // 90 hits per second, evenly spaced.
            match replay.hit(1_000_000 + step * 1000 / 90, 1) {
                Verdict::Allowed(_) => admitted += 1,
                Verdict::Limited { .. } => refused += 1,
            }
        }
        assert_eq!(refused, 0, "90 per second is within 100 per second ({admitted} admitted)");
    }

    #[test]
    fn the_retry_delay_is_when_a_retry_is_admitted() {
        let policy = policy(5, 1000);
        let mut replay = Replay::new(policy);
        for t in 0..5 {
            assert!(matches!(replay.hit(10_000 + t * 40, 1), Verdict::Allowed(_)));
        }
        let Verdict::Limited { retry_after_ms } = replay.hit(10_300, 1) else { panic!("limited") };
        assert!((1..=1000).contains(&retry_after_ms), "{retry_after_ms}");
        assert!(matches!(replay.hit(10_300 + retry_after_ms as i64 - 1, 1), Verdict::Limited { .. }), "one millisecond early is still refused");
        assert!(matches!(replay.hit(10_300 + retry_after_ms as i64, 1), Verdict::Allowed(_)), "at the stated delay it is admitted");
    }

    #[test]
    fn a_weight_spends_that_many_units_and_a_refusal_changes_nothing() {
        let policy = policy(100, 1000);
        let mut replay = Replay::new(policy);
        assert!(matches!(replay.hit(5_000, 60), Verdict::Allowed(_)));
        assert!(matches!(replay.hit(5_001, 30), Verdict::Allowed(_)));
        let before = replay.state.clone();
        assert!(matches!(replay.hit(5_002, 11), Verdict::Limited { .. }));
        assert_eq!(replay.state, before);
        assert!(matches!(replay.hit(5_003, 10), Verdict::Allowed(_)));
        assert_eq!(replay.state.as_ref().unwrap().total(), 100);
    }

    #[test]
    fn a_state_for_another_window_or_a_clock_that_runs_backwards_never_raises_the_limit() {
        let policy = policy(3, 1000);
        let mut replay = Replay::new(policy);
        for _ in 0..3 {
            replay.hit(50_000, 1);
        }
        // A clock that stepped back (failover to another host) keeps counting in the newest bucket.
        assert!(matches!(replay.hit(49_000, 1), Verdict::Limited { .. }));
        // Another window length restarts from empty (the operator changed the policy), then enforces the new limit.
        let other = Policy { limit: 2, window: Duration::from_millis(500) };
        let state = replay.state.clone();
        assert!(matches!(SlidingWindow::admit(state.clone(), 50_001, other, 1), Verdict::Allowed(_)));
        assert!(SlidingWindow::parse(100, 1, "1,2,3").is_none(), "wrong counter count");
        assert!(SlidingWindow::parse(100, 1, "a,b,c,d,e,f,g,h,i,j,k").is_none(), "not numbers");
        let parsed = SlidingWindow::parse(state.as_ref().unwrap().bucket_ms, state.as_ref().unwrap().head, &state.as_ref().unwrap().encode());
        assert_eq!(parsed, state);
    }

    #[test]
    fn scope_checks_are_shared_by_every_store() {
        let wide = policy(100, 60_000);
        assert!(keyed_scopes(&[]).is_err());
        assert!(keyed_scopes(&[("p", "r", wide, 0)]).is_err());
        assert!(keyed_scopes(&[("p", "r", wide, 1), ("p", "r", wide, 1)]).is_err());
        assert!(keyed_scopes(&[("", "r", wide, 1)]).is_err());
        assert!(keyed_scopes(&[("p", "r", policy(0, 1000), 1)]).is_err());
        let keyed = keyed_scopes(&[("b", "r", wide, 1), ("a", "r", wide, 1)]).unwrap();
        assert!(keyed[0].0 < keyed[1].0, "locked in key order");
        assert_eq!(keyed[0].0.len(), 64);
    }
}
