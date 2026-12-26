//! Shared fixed-window admission. PostgreSQL time and row locks arbitrate all instances.
use sha2::{Digest, Sha256};
use std::time::Duration;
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

// The scope lock is acquired before this statement. All decisions and the
// renewed deadline must use the same PostgreSQL statement time, even if the
// wall clock crosses the window boundary while evaluating the UPSERT.
fn admission_sql(table: &str) -> String {
    format!(
        "INSERT INTO {table} AS current(scope,used,reset_at) VALUES($1,$4::bigint,statement_timestamp()+$2::bigint*interval '1 millisecond') ON CONFLICT(scope) DO UPDATE SET used=CASE WHEN current.reset_at<=statement_timestamp() THEN $4::bigint ELSE current.used+$4::bigint END, reset_at=CASE WHEN current.reset_at<=statement_timestamp() THEN statement_timestamp()+$2::bigint*interval '1 millisecond' ELSE current.reset_at END WHERE current.reset_at<=statement_timestamp() OR current.used+$4::bigint<=$3 RETURNING used"
    )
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
            "CREATE TABLE IF NOT EXISTS {0}.aip_rate_limits (scope text PRIMARY KEY, used bigint NOT NULL, reset_at timestamptz NOT NULL); CREATE INDEX IF NOT EXISTS aip_rate_limits_expiry ON {0}.aip_rate_limits(reset_at)",
            limiter.schema
        ))
    }
    pub async fn install(&self, db: &impl GenericClient) -> Result<(), tokio_postgres::Error> {
        db.batch_execute(&Self::ddl(&self.schema).expect("schema was validated by new")).await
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
        if scopes.is_empty() || scopes.len() > 8 {
            return Err("invalid server admission scope".into());
        }
        let mut keyed = Vec::with_capacity(scopes.len());
        for (principal, route, policy, weight) in scopes {
            policy.validate().map_err(str::to_owned)?;
            if principal.is_empty() || principal.len() > 1024 || route.is_empty() || route.len() > 128 {
                return Err("invalid server admission scope".into());
            }
            let scope = format!("{:x}", Sha256::digest(serde_json::to_vec(&(principal, route)).map_err(|_| "invalid scope")?));
            if *weight == 0 {
                return Err("invalid server admission scope".into());
            }
            keyed.push((scope, *policy, *weight));
        }
        keyed.sort_by(|left, right| left.0.cmp(&right.0));
        if keyed.windows(2).any(|pair| pair[0].0 == pair[1].0) {
            return Err("invalid server admission scope".into());
        }
        let table = format!("{}.aip_rate_limits", self.schema);
        let tx = db.transaction().await.map_err(|_| "rate storage unavailable")?;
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
        let window = policy.window.as_millis() as i64;
        let limit = i64::from(policy.limit);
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
        let weight = i64::from(weight);
        let admitted =
            tx.query_opt(&admission_sql(table), &[&scope, &window, &limit, &weight]).await.map_err(|_| "rate storage unavailable")?.is_some();
        if admitted {
            return Ok(Decision::Allowed);
        }
        let retry: i64 = tx
            .query_one(
                &format!("SELECT GREATEST(1,ceil(extract(epoch FROM(reset_at-clock_timestamp()))*1000))::bigint FROM {table} WHERE scope=$1"),
                &[&scope],
            )
            .await
            .map_err(|_| "rate storage unavailable")?
            .get(0);
        Ok(Decision::Limited { retry_after_ms: retry.max(1) as u64 })
    }
}

#[cfg(test)]
mod tests {
    use super::admission_sql;

    #[test]
    fn admission_upsert_uses_one_stable_statement_clock() {
        let sql = admission_sql("aip_test.aip_rate_limits");
        assert!(!sql.contains("clock_timestamp()"));
        assert_eq!(sql.matches("statement_timestamp()").count(), 5);
        assert!(sql.contains("current.used+$4::bigint<=$3"));
        assert_eq!(sql.matches("current.reset_at<=statement_timestamp()").count(), 3);
        assert_eq!(sql.matches("statement_timestamp()+$2::bigint*interval '1 millisecond'").count(), 2);
    }
}
