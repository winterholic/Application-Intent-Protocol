//! PostgreSQL storage for user OAuth flows and links (HTTP-06). The protocol is `aip_execution::user_oauth`; this file only
//! provides the atomic statements it relies on: a flow is consumed by one `DELETE ... RETURNING` that also checks the owner
//! and the clock, and a refresh runs under a row lock so concurrent callers on any instance cost one provider request.
use crate::pool::ConnectionPool;
use aip_execution::user_oauth::{Error, Flow, LinkRow, NewFlow, RefreshFn, RefreshOutcome, RefreshStep, Store, StoreFuture, MAX_PENDING_FLOWS};
use std::{sync::Arc, time::Duration};
use tokio::time::Instant;

/// Whole-statement budget. The refresh additionally waits for the provider (bounded by the provider timeout), so it gets more.
const BUDGET: Duration = Duration::from_secs(8);
const REFRESH_BUDGET: Duration = Duration::from_secs(90);

pub struct PgUserOAuthStore {
    pool: Arc<ConnectionPool>,
    flows: String,
    links: String,
}

pub fn ddl(infra: &str) -> String {
    format!(
        "CREATE SCHEMA IF NOT EXISTS {infra}; \
         CREATE TABLE IF NOT EXISTS {infra}.aip_oauth_flows (\
            state_hash text PRIMARY KEY, owner text NOT NULL, provider text NOT NULL, verifier text NOT NULL, expires_at bigint NOT NULL); \
         CREATE INDEX IF NOT EXISTS aip_oauth_flows_owner ON {infra}.aip_oauth_flows (owner, expires_at); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_oauth_links (\
            owner text NOT NULL, provider text NOT NULL, access text, refresh text, expires_at bigint NOT NULL, scopes text NOT NULL, \
            needs_reauth boolean NOT NULL DEFAULT false, updated_at bigint NOT NULL, PRIMARY KEY (owner, provider))"
    )
}

impl PgUserOAuthStore {
    pub fn new(pool: Arc<ConnectionPool>, infra: &str) -> Result<Self, &'static str> {
        if !infra.starts_with("aip_infra_") || !infra.bytes().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_') {
            return Err("invalid infrastructure schema");
        }
        Ok(Self { pool, flows: format!("{infra}.aip_oauth_flows"), links: format!("{infra}.aip_oauth_links") })
    }

    async fn with_connection<T, F, Fut>(&self, budget: Duration, work: F) -> Result<T, Error>
    where
        F: FnOnce(crate::pool::PooledConnection) -> Fut,
        Fut: std::future::Future<Output = Result<T, Error>>,
    {
        let deadline = Instant::now() + budget;
        tokio::time::timeout_at(deadline, async {
            let db = self.pool.acquire_until(deadline).await.map_err(|_| Error::Storage)?;
            work(db).await
        })
        .await
        .map_err(|_| Error::Storage)?
    }
}

fn row_to_link(row: &tokio_postgres::Row) -> Result<LinkRow, Error> {
    Ok(LinkRow {
        owner: row.try_get("owner").map_err(|_| Error::Storage)?,
        provider: row.try_get("provider").map_err(|_| Error::Storage)?,
        access_sealed: row.try_get("access").map_err(|_| Error::Storage)?,
        refresh_sealed: row.try_get("refresh").map_err(|_| Error::Storage)?,
        expires_at: row.try_get("expires_at").map_err(|_| Error::Storage)?,
        scopes: row.try_get("scopes").map_err(|_| Error::Storage)?,
        needs_reauthorization: row.try_get("needs_reauth").map_err(|_| Error::Storage)?,
    })
}

impl Store for PgUserOAuthStore {
    fn put_flow(&self, flow: NewFlow, now: i64) -> StoreFuture<'_, ()> {
        Box::pin(self.with_connection(BUDGET, move |mut db| async move {
            let tx = db.transaction().await.map_err(|_| Error::Storage)?;
            // Serialises one owner's begins so the pending cap is exact.
            tx.execute("SELECT pg_advisory_xact_lock(hashtext($1))", &[&format!("aip-oauth-flows:{}", flow.owner)])
                .await
                .map_err(|_| Error::Storage)?;
            tx.execute(&format!("DELETE FROM {} WHERE owner=$1 AND expires_at<=$2", self.flows), &[&flow.owner, &now])
                .await
                .map_err(|_| Error::Storage)?;
            let pending: i64 = tx
                .query_one(&format!("SELECT count(*) FROM {} WHERE owner=$1", self.flows), &[&flow.owner])
                .await
                .map_err(|_| Error::Storage)?
                .get(0);
            if pending >= MAX_PENDING_FLOWS as i64 {
                return Err(Error::TooManyFlows);
            }
            tx.execute(
                &format!("INSERT INTO {} (state_hash,owner,provider,verifier,expires_at) VALUES ($1,$2,$3,$4,$5)", self.flows),
                &[&flow.state_hash, &flow.owner, &flow.provider, &flow.verifier_sealed, &flow.expires_at],
            )
            .await
            .map_err(|_| Error::Storage)?;
            tx.commit().await.map_err(|_| Error::Storage)?;
            db.release().await.map_err(|_| Error::Storage)
        }))
    }

    fn take_flow<'a>(&'a self, state_hash: &'a str, owner: &'a str, now: i64) -> StoreFuture<'a, Option<Flow>> {
        Box::pin(self.with_connection(BUDGET, move |db| async move {
            let row = db
                .query_opt(
                    &format!("DELETE FROM {} WHERE state_hash=$1 AND owner=$2 AND expires_at>$3 RETURNING provider, verifier", self.flows),
                    &[&state_hash, &owner, &now],
                )
                .await
                .map_err(|_| Error::Storage)?;
            let flow = match row {
                Some(row) => {
                    Some(Flow { provider: row.try_get(0).map_err(|_| Error::Storage)?, verifier_sealed: row.try_get(1).map_err(|_| Error::Storage)? })
                }
                None => None,
            };
            db.release().await.map_err(|_| Error::Storage)?;
            Ok(flow)
        }))
    }

    fn save_link(&self, link: LinkRow, now: i64) -> StoreFuture<'_, ()> {
        Box::pin(self.with_connection(BUDGET, move |db| async move {
            db.execute(
                &format!(
                    "INSERT INTO {} (owner,provider,access,refresh,expires_at,scopes,needs_reauth,updated_at) VALUES ($1,$2,$3,$4,$5,$6,$7,$8) \
                     ON CONFLICT (owner,provider) DO UPDATE SET access=EXCLUDED.access, refresh=EXCLUDED.refresh, expires_at=EXCLUDED.expires_at, \
                     scopes=EXCLUDED.scopes, needs_reauth=EXCLUDED.needs_reauth, updated_at=EXCLUDED.updated_at",
                    self.links
                ),
                &[
                    &link.owner,
                    &link.provider,
                    &link.access_sealed,
                    &link.refresh_sealed,
                    &link.expires_at,
                    &link.scopes,
                    &link.needs_reauthorization,
                    &now,
                ],
            )
            .await
            .map_err(|_| Error::Storage)?;
            db.release().await.map_err(|_| Error::Storage)
        }))
    }

    fn load_link<'a>(&'a self, owner: &'a str, provider: &'a str) -> StoreFuture<'a, Option<LinkRow>> {
        Box::pin(self.with_connection(BUDGET, move |db| async move {
            let row = db
                .query_opt(&format!("SELECT * FROM {} WHERE owner=$1 AND provider=$2", self.links), &[&owner, &provider])
                .await
                .map_err(|_| Error::Storage)?;
            let link = row.as_ref().map(row_to_link).transpose()?;
            db.release().await.map_err(|_| Error::Storage)?;
            Ok(link)
        }))
    }

    fn delete_link<'a>(&'a self, owner: &'a str, provider: &'a str) -> StoreFuture<'a, Option<LinkRow>> {
        Box::pin(self.with_connection(BUDGET, move |db| async move {
            let row = db
                .query_opt(&format!("DELETE FROM {} WHERE owner=$1 AND provider=$2 RETURNING *", self.links), &[&owner, &provider])
                .await
                .map_err(|_| Error::Storage)?;
            let link = row.as_ref().map(row_to_link).transpose()?;
            db.release().await.map_err(|_| Error::Storage)?;
            Ok(link)
        }))
    }

    fn list_links<'a>(
        &'a self,
        provider: Option<&'a str>,
        owner: Option<&'a str>,
        after: Option<(&'a str, &'a str)>,
        limit: usize,
    ) -> StoreFuture<'a, Vec<LinkRow>> {
        Box::pin(self.with_connection(BUDGET, move |db| async move {
            use tokio_postgres::types::ToSql;
            let mut sql = format!("SELECT * FROM {} WHERE true", self.links);
            let mut owned: Vec<Box<dyn ToSql + Sync + Send>> = Vec::new();
            let mut bind = |value: Box<dyn ToSql + Sync + Send>| {
                owned.push(value);
                format!("${}", owned.len())
            };
            if let Some(provider) = provider {
                sql.push_str(&format!(" AND provider={}", bind(Box::new(provider.to_owned()))));
            }
            if let Some(owner) = owner {
                sql.push_str(&format!(" AND owner={}", bind(Box::new(owner.to_owned()))));
            }
            if let Some((after_owner, after_provider)) = after {
                let (a, b) = (bind(Box::new(after_owner.to_owned())), bind(Box::new(after_provider.to_owned())));
                sql.push_str(&format!(" AND (owner>{a} OR (owner={a} AND provider>{b}))"));
            }
            sql.push_str(&format!(" ORDER BY owner,provider LIMIT {}", bind(Box::new(limit as i64))));
            let params: Vec<&(dyn ToSql + Sync)> = owned.iter().map(|value| value.as_ref() as &(dyn ToSql + Sync)).collect();
            let rows = db.query(&sql, &params).await.map_err(|_| Error::Storage)?;
            let links = rows.iter().map(row_to_link).collect::<Result<Vec<_>, _>>()?;
            db.release().await.map_err(|_| Error::Storage)?;
            Ok(links)
        }))
    }

    fn replace_frames<'a>(&'a self, old: &'a LinkRow, access: Option<String>, refresh: Option<String>, now: i64) -> StoreFuture<'a, bool> {
        Box::pin(self.with_connection(BUDGET, move |db| async move {
            let changed = db
                .execute(
                    &format!(
                        "UPDATE {} SET access=$3, refresh=$4, updated_at=$5 WHERE owner=$1 AND provider=$2 \
                         AND access IS NOT DISTINCT FROM $6 AND refresh IS NOT DISTINCT FROM $7",
                        self.links
                    ),
                    &[&old.owner, &old.provider, &access, &refresh, &now, &old.access_sealed, &old.refresh_sealed],
                )
                .await
                .map_err(|_| Error::Storage)?;
            db.release().await.map_err(|_| Error::Storage)?;
            Ok(changed == 1)
        }))
    }

    fn refresh_locked<'a>(
        &'a self,
        owner: &'a str,
        provider: &'a str,
        now: i64,
        margin: i64,
        step: &'a RefreshFn<'a>,
    ) -> StoreFuture<'a, RefreshOutcome> {
        Box::pin(self.with_connection(REFRESH_BUDGET, move |mut db| async move {
            let tx = db.transaction().await.map_err(|_| Error::Storage)?;
            // Callers that arrive while another instance refreshes wait here, then see the fresh row and do not call the provider.
            tx.batch_execute("SET LOCAL lock_timeout = '60s'").await.map_err(|_| Error::Storage)?;
            // `commit` says whether the statements below changed the row; anything else rolls back, so an outage leaves the
            // stored tokens exactly as they were.
            let (outcome, commit) = async {
                let row = match tx
                    .query_opt(&format!("SELECT * FROM {} WHERE owner=$1 AND provider=$2 FOR UPDATE", self.links), &[&owner, &provider])
                    .await
                {
                    Ok(row) => row,
                    Err(_) => return Ok((RefreshOutcome::Unavailable, false)),
                };
                let Some(row) = row else { return Ok((RefreshOutcome::NotLinked, false)) };
                let link = row_to_link(&row)?;
                if link.needs_reauthorization {
                    return Ok((RefreshOutcome::ReauthRequired, false));
                }
                if link.expires_at - now > margin && link.access_sealed.is_some() {
                    return Ok((RefreshOutcome::Current(link), false));
                }
                match step(link.clone()).await {
                    RefreshStep::Refreshed(new) => {
                        tx.execute(
                            &format!(
                                "UPDATE {} SET access=$3, refresh=$4, expires_at=$5, scopes=$6, needs_reauth=false, updated_at=$7 WHERE owner=$1 AND provider=$2",
                                self.links
                            ),
                            &[&owner, &provider, &new.access_sealed, &new.refresh_sealed, &new.expires_at, &new.scopes, &now],
                        )
                        .await
                        .map_err(|_| Error::Storage)?;
                        Ok::<_, Error>((RefreshOutcome::Current(new), true))
                    }
                    RefreshStep::Rejected => {
                        tx.execute(
                            &format!("UPDATE {} SET access=NULL, refresh=NULL, needs_reauth=true, updated_at=$3 WHERE owner=$1 AND provider=$2", self.links),
                            &[&owner, &provider, &now],
                        )
                        .await
                        .map_err(|_| Error::Storage)?;
                        Ok((RefreshOutcome::ReauthRequired, true))
                    }
                    RefreshStep::Unavailable => Ok((RefreshOutcome::Unavailable, false)),
                }
            }
            .await?;
            if commit {
                tx.commit().await.map_err(|_| Error::Storage)?;
            } else {
                tx.rollback().await.map_err(|_| Error::Storage)?;
            }
            db.release().await.map_err(|_| Error::Storage)?;
            Ok(outcome)
        }))
    }
}
