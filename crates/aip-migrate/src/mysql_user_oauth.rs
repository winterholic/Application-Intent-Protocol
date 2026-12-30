//! MySQL 8.4 storage for user OAuth flows and links (HTTP-06): the PostgreSQL `aip_oauth_flows` / `aip_oauth_links` contract
//! over two InnoDB tables. A flow is consumed by one `DELETE` whose affected-row count decides who won, and a refresh runs
//! inside a transaction that holds the link's row lock (`SELECT ... FOR UPDATE`) while the provider is asked, so concurrent
//! callers on any instance cost one provider request and see the refreshed row afterwards.
use crate::mysql_driver::MysqlDriver;
use aip_execution::user_oauth::{Error, Flow, LinkRow, MAX_PENDING_FLOWS, NewFlow, RefreshFn, RefreshOutcome, RefreshStep, Store, StoreFuture};
use mysql_async::prelude::Queryable;
use mysql_async::{Row, TxOpts};
use std::time::Duration;

const BUDGET: Duration = Duration::from_secs(8);
const REFRESH_BUDGET: Duration = Duration::from_secs(90);

pub fn user_oauth_ddl(meta_schema: &str) -> Vec<String> {
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`aip_oauth_flows` (\
               state_hash CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY, \
               owner VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, provider VARCHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
               verifier TEXT CHARACTER SET ascii COLLATE ascii_bin NOT NULL, expires_at BIGINT NOT NULL, \
               KEY aip_oauth_flows_owner (owner, expires_at)) ENGINE=InnoDB"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS `{meta_schema}`.`aip_oauth_links` (\
               owner VARCHAR(128) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, provider VARCHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
               access_token TEXT CHARACTER SET ascii COLLATE ascii_bin NULL, refresh_token TEXT CHARACTER SET ascii COLLATE ascii_bin NULL, \
               expires_at BIGINT NOT NULL, scopes TEXT CHARACTER SET ascii COLLATE ascii_bin NOT NULL, needs_reauth BOOLEAN NOT NULL DEFAULT FALSE, \
               updated_at BIGINT NOT NULL, PRIMARY KEY (owner, provider)) ENGINE=InnoDB"
        ),
    ]
}

#[derive(Clone)]
pub struct MysqlUserOAuthStore {
    driver: MysqlDriver,
    flows: String,
    links: String,
}

impl MysqlUserOAuthStore {
    pub fn new(driver: MysqlDriver, meta_schema: &str) -> Result<Self, &'static str> {
        let bytes = meta_schema.as_bytes();
        if bytes.len() > 63
            || !bytes.starts_with(b"aip_")
            || !bytes.get(4).is_some_and(u8::is_ascii_lowercase)
            || !bytes[5..].iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_')
        {
            return Err("invalid user oauth schema");
        }
        Ok(Self { driver, flows: format!("`{meta_schema}`.`aip_oauth_flows`"), links: format!("`{meta_schema}`.`aip_oauth_links`") })
    }

    /// Startup check: both tables exist with the expected columns.
    pub async fn check_storage(&self) -> Result<(), &'static str> {
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| "user oauth storage unavailable")?;
        let _: Vec<Row> = conn
            .query(format!("SELECT state_hash,owner,provider,verifier,expires_at FROM {} WHERE 1=0", self.flows))
            .await
            .map_err(|_| "user oauth flows table missing")?;
        let _: Vec<Row> = conn
            .query(format!(
                "SELECT owner,provider,access_token,refresh_token,expires_at,scopes,needs_reauth,updated_at FROM {} WHERE 1=0",
                self.links
            ))
            .await
            .map_err(|_| "user oauth links table missing")?;
        Ok(())
    }

    async fn conn(&self) -> Result<mysql_async::Conn, Error> {
        let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| Error::Storage)?;
        conn.query_drop("SET SESSION time_zone='+00:00', SESSION innodb_lock_wait_timeout=5, SESSION max_execution_time=6000")
            .await
            .map_err(|_| Error::Storage)?;
        Ok(conn)
    }
}

/// READ COMMITTED: the statements here need the row lock of one flow or link, not the gap locks of REPEATABLE READ, which let two
/// principals that begin at the same moment deadlock on neighbouring index gaps.
fn read_committed() -> TxOpts {
    TxOpts::default().with_isolation_level(Some(mysql_async::IsolationLevel::ReadCommitted)).clone()
}

type LinkTuple = (String, String, Option<String>, Option<String>, i64, String, bool);

fn link_from(tuple: LinkTuple) -> LinkRow {
    LinkRow {
        owner: tuple.0,
        provider: tuple.1,
        access_sealed: tuple.2,
        refresh_sealed: tuple.3,
        expires_at: tuple.4,
        scopes: tuple.5,
        needs_reauthorization: tuple.6,
    }
}

const LINK_COLUMNS: &str = "owner,provider,access_token,refresh_token,expires_at,scopes,CAST(needs_reauth AS SIGNED)<>0";

async fn within<T>(budget: Duration, work: impl std::future::Future<Output = Result<T, Error>>) -> Result<T, Error> {
    tokio::time::timeout(budget, work).await.map_err(|_| Error::Storage)?
}

impl Store for MysqlUserOAuthStore {
    fn put_flow(&self, flow: NewFlow, now: i64) -> StoreFuture<'_, ()> {
        Box::pin(within(BUDGET, async move {
            let mut conn = self.conn().await?;
            let mut tx = conn.start_transaction(read_committed()).await.map_err(|_| Error::Storage)?;
            // Serialises one owner's begins so the pending cap is exact (the lock is released by the commit).
            let lock = format!("aip-oauth-flows:{}", flow.owner);
            let got: Option<i64> = tx.exec_first("SELECT GET_LOCK(SHA2(?,256),5)", (&lock,)).await.map_err(|_| Error::Storage)?;
            if got != Some(1) {
                return Err(Error::Storage);
            }
            let outcome = async {
                tx.exec_drop(format!("DELETE FROM {} WHERE owner=? AND expires_at<=?", self.flows), (&flow.owner, now))
                    .await
                    .map_err(|_| Error::Storage)?;
                let pending: Option<i64> =
                    tx.exec_first(format!("SELECT COUNT(*) FROM {} WHERE owner=?", self.flows), (&flow.owner,)).await.map_err(|_| Error::Storage)?;
                if pending.unwrap_or(0) >= MAX_PENDING_FLOWS as i64 {
                    return Err(Error::TooManyFlows);
                }
                tx.exec_drop(
                    format!("INSERT INTO {} (state_hash,owner,provider,verifier,expires_at) VALUES (?,?,?,?,?)", self.flows),
                    (&flow.state_hash, &flow.owner, &flow.provider, &flow.verifier_sealed, flow.expires_at),
                )
                .await
                .map_err(|_| Error::Storage)
            }
            .await;
            let _ = tx.exec_drop("SELECT RELEASE_LOCK(SHA2(?,256))", (&lock,)).await;
            match outcome {
                Ok(()) => tx.commit().await.map_err(|_| Error::Storage),
                Err(error) => {
                    let _ = tx.rollback().await;
                    Err(error)
                }
            }
        }))
    }

    fn take_flow<'a>(&'a self, state_hash: &'a str, owner: &'a str, now: i64) -> StoreFuture<'a, Option<Flow>> {
        Box::pin(within(BUDGET, async move {
            let mut conn = self.conn().await?;
            let mut tx = conn.start_transaction(read_committed()).await.map_err(|_| Error::Storage)?;
            // The row lock makes the read and the delete one decision: two callers with the same state cannot both see it.
            let row: Option<(String, String)> = tx
                .exec_first(
                    format!("SELECT provider, verifier FROM {} WHERE state_hash=? AND owner=? AND expires_at>? FOR UPDATE", self.flows),
                    (state_hash, owner, now),
                )
                .await
                .map_err(|_| Error::Storage)?;
            let Some((provider, verifier_sealed)) = row else {
                tx.rollback().await.map_err(|_| Error::Storage)?;
                return Ok(None);
            };
            tx.exec_drop(format!("DELETE FROM {} WHERE state_hash=?", self.flows), (state_hash,)).await.map_err(|_| Error::Storage)?;
            tx.commit().await.map_err(|_| Error::Storage)?;
            Ok(Some(Flow { provider, verifier_sealed }))
        }))
    }

    fn save_link(&self, link: LinkRow, now: i64) -> StoreFuture<'_, ()> {
        Box::pin(within(BUDGET, async move {
            let mut conn = self.conn().await?;
            conn.exec_drop(
                format!(
                    "INSERT INTO {} (owner,provider,access_token,refresh_token,expires_at,scopes,needs_reauth,updated_at) VALUES (?,?,?,?,?,?,?,?) \
                     ON DUPLICATE KEY UPDATE access_token=VALUES(access_token), refresh_token=VALUES(refresh_token), expires_at=VALUES(expires_at), \
                     scopes=VALUES(scopes), needs_reauth=VALUES(needs_reauth), updated_at=VALUES(updated_at)",
                    self.links
                ),
                (
                    &link.owner,
                    &link.provider,
                    &link.access_sealed,
                    &link.refresh_sealed,
                    link.expires_at,
                    &link.scopes,
                    link.needs_reauthorization,
                    now,
                ),
            )
            .await
            .map_err(|_| Error::Storage)
        }))
    }

    fn load_link<'a>(&'a self, owner: &'a str, provider: &'a str) -> StoreFuture<'a, Option<LinkRow>> {
        Box::pin(within(BUDGET, async move {
            let mut conn = self.conn().await?;
            let row: Option<LinkTuple> = conn
                .exec_first(format!("SELECT {LINK_COLUMNS} FROM {} WHERE owner=? AND provider=?", self.links), (owner, provider))
                .await
                .map_err(|_| Error::Storage)?;
            Ok(row.map(link_from))
        }))
    }

    fn delete_link<'a>(&'a self, owner: &'a str, provider: &'a str) -> StoreFuture<'a, Option<LinkRow>> {
        Box::pin(within(BUDGET, async move {
            let mut conn = self.conn().await?;
            let mut tx = conn.start_transaction(read_committed()).await.map_err(|_| Error::Storage)?;
            let row: Option<LinkTuple> = tx
                .exec_first(format!("SELECT {LINK_COLUMNS} FROM {} WHERE owner=? AND provider=? FOR UPDATE", self.links), (owner, provider))
                .await
                .map_err(|_| Error::Storage)?;
            if row.is_some() {
                tx.exec_drop(format!("DELETE FROM {} WHERE owner=? AND provider=?", self.links), (owner, provider))
                    .await
                    .map_err(|_| Error::Storage)?;
            }
            tx.commit().await.map_err(|_| Error::Storage)?;
            Ok(row.map(link_from))
        }))
    }

    fn list_links<'a>(
        &'a self,
        provider: Option<&'a str>,
        owner: Option<&'a str>,
        after: Option<(&'a str, &'a str)>,
        limit: usize,
    ) -> StoreFuture<'a, Vec<LinkRow>> {
        Box::pin(within(BUDGET, async move {
            let mut conn = self.conn().await?;
            let mut sql = format!("SELECT {LINK_COLUMNS} FROM {} WHERE 1=1", self.links);
            let mut params: Vec<mysql_async::Value> = Vec::new();
            if let Some(provider) = provider {
                sql.push_str(" AND provider=?");
                params.push(provider.into());
            }
            if let Some(owner) = owner {
                sql.push_str(" AND owner=?");
                params.push(owner.into());
            }
            if let Some((after_owner, after_provider)) = after {
                sql.push_str(" AND (owner>? OR (owner=? AND provider>?))");
                params.extend([after_owner.into(), after_owner.into(), after_provider.into()]);
            }
            sql.push_str(" ORDER BY owner,provider LIMIT ?");
            params.push((limit as u64).into());
            let rows: Vec<LinkTuple> = conn.exec(sql, params).await.map_err(|_| Error::Storage)?;
            Ok(rows.into_iter().map(link_from).collect())
        }))
    }

    fn replace_frames<'a>(&'a self, old: &'a LinkRow, access: Option<String>, refresh: Option<String>, now: i64) -> StoreFuture<'a, bool> {
        Box::pin(within(BUDGET, async move {
            let mut conn = self.conn().await?;
            conn.exec_drop(
                format!(
                    "UPDATE {} SET access_token=?, refresh_token=?, updated_at=? WHERE owner=? AND provider=? AND access_token <=> ? AND refresh_token <=> ?",
                    self.links
                ),
                (&access, &refresh, now, &old.owner, &old.provider, &old.access_sealed, &old.refresh_sealed),
            )
            .await
            .map_err(|_| Error::Storage)?;
            Ok(conn.affected_rows() == 1)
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
        Box::pin(within(REFRESH_BUDGET, async move {
            let mut conn = self.conn().await?;
            // Callers that arrive while another instance refreshes wait here, then see the fresh row and do not call the provider.
            conn.query_drop("SET SESSION innodb_lock_wait_timeout=60, SESSION max_execution_time=0").await.map_err(|_| Error::Storage)?;
            let mut tx = conn.start_transaction(read_committed()).await.map_err(|_| Error::Storage)?;
            let row: Option<LinkTuple> = match tx
                .exec_first(format!("SELECT {LINK_COLUMNS} FROM {} WHERE owner=? AND provider=? FOR UPDATE", self.links), (owner, provider))
                .await
            {
                Ok(row) => row,
                Err(_) => return Ok(RefreshOutcome::Unavailable),
            };
            let Some(link) = row.map(link_from) else {
                tx.rollback().await.map_err(|_| Error::Storage)?;
                return Ok(RefreshOutcome::NotLinked);
            };
            if link.needs_reauthorization {
                tx.rollback().await.map_err(|_| Error::Storage)?;
                return Ok(RefreshOutcome::ReauthRequired);
            }
            if link.expires_at - now > margin && link.access_sealed.is_some() {
                tx.rollback().await.map_err(|_| Error::Storage)?;
                return Ok(RefreshOutcome::Current(link));
            }
            match step(link).await {
                RefreshStep::Refreshed(new) => {
                    tx.exec_drop(
                        format!("UPDATE {} SET access_token=?, refresh_token=?, expires_at=?, scopes=?, needs_reauth=FALSE, updated_at=? WHERE owner=? AND provider=?", self.links),
                        (&new.access_sealed, &new.refresh_sealed, new.expires_at, &new.scopes, now, owner, provider),
                    )
                    .await
                    .map_err(|_| Error::Storage)?;
                    tx.commit().await.map_err(|_| Error::Storage)?;
                    Ok(RefreshOutcome::Current(new))
                }
                RefreshStep::Rejected => {
                    tx.exec_drop(
                        format!(
                            "UPDATE {} SET access_token=NULL, refresh_token=NULL, needs_reauth=TRUE, updated_at=? WHERE owner=? AND provider=?",
                            self.links
                        ),
                        (now, owner, provider),
                    )
                    .await
                    .map_err(|_| Error::Storage)?;
                    tx.commit().await.map_err(|_| Error::Storage)?;
                    Ok(RefreshOutcome::ReauthRequired)
                }
                // Nothing is written: the transaction is rolled back and the stored tokens stay as they were.
                RefreshStep::Unavailable => {
                    tx.rollback().await.map_err(|_| Error::Storage)?;
                    Ok(RefreshOutcome::Unavailable)
                }
            }
        }))
    }
}
