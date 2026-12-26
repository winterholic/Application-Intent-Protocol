//! OPS-11 rollout gates on MySQL 8.4: the same `aip-rollout/1` document, the same append-only generation history and the same
//! restrict-only, fail-closed runtime as PostgreSQL (`spike_v6_transport::rollout`). Only the storage differs:
//!
//! - two InnoDB tables in the deployment's meta schema (`aip_rollout_generation`, `aip_rollout_instances`);
//! - the history is made append-only by `BEFORE UPDATE` and `BEFORE DELETE` triggers that `SIGNAL`. MySQL has no `TRUNCATE`
//!   trigger: emptying the table needs the `DROP` privilege, which the runtime role never has, and an emptied table is read by a
//!   running server as a history that shrank, so it goes stale instead of trusting an older state;
//! - a generation number is `max + 1` computed under a named lock (`GET_LOCK`) so concurrent operators get contiguous numbers
//!   (the primary key is the backstop), and `--expect-generation` refuses a write over someone else's append.
use super::*;
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async};
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Row};
use spike_v6_transport::rollout as gates;
use std::time::Duration;

const MAX_ACTOR: usize = 128;
const MAX_NOTE: usize = 512;

fn generation_table(meta: &str) -> String {
    format!("`{meta}`.`aip_rollout_generation`")
}

fn instance_table(meta: &str) -> String {
    format!("`{meta}`.`aip_rollout_instances`")
}

/// DDL statements for the migration role. Idempotent.
fn ddl(meta: &str) -> Vec<String> {
    let (generation, instances) = (generation_table(meta), instance_table(meta));
    vec![
        format!(
            "CREATE TABLE IF NOT EXISTS {generation} (\
               generation BIGINT NOT NULL PRIMARY KEY, \
               created_at DATETIME(6) NOT NULL DEFAULT (UTC_TIMESTAMP(6)), \
               actor VARCHAR(128) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL, \
               note VARCHAR(512) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL DEFAULT '', \
               doc JSON NOT NULL, \
               digest CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
               parent BIGINT NULL, \
               CONSTRAINT aip_rollout_generation_positive CHECK (generation > 0), \
               CONSTRAINT aip_rollout_generation_actor CHECK (CHAR_LENGTH(actor) BETWEEN 1 AND {MAX_ACTOR})) ENGINE=InnoDB"
        ),
        format!(
            "CREATE TABLE IF NOT EXISTS {instances} (\
               instance VARCHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY, \
               generation BIGINT NOT NULL, seen_at DATETIME(6) NOT NULL) ENGINE=InnoDB"
        ),
        format!("DROP TRIGGER IF EXISTS `{meta}`.`aip_rollout_no_update`"),
        format!(
            "CREATE TRIGGER `{meta}`.`aip_rollout_no_update` BEFORE UPDATE ON {generation} FOR EACH ROW \
             SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'aip_rollout_generation is append-only'"
        ),
        format!("DROP TRIGGER IF EXISTS `{meta}`.`aip_rollout_no_delete`"),
        format!(
            "CREATE TRIGGER `{meta}`.`aip_rollout_no_delete` BEFORE DELETE ON {generation} FOR EACH ROW \
             SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'aip_rollout_generation is append-only'"
        ),
    ]
}

/// Runtime side: what a serving instance reads. The runtime role needs `SELECT` on the generation table and `INSERT, UPDATE` on the
/// instance table.
pub(crate) struct MysqlRolloutStore {
    driver: MysqlDriver,
    meta: String,
}

impl MysqlRolloutStore {
    pub(crate) fn new(driver: MysqlDriver, meta: &str) -> Self {
        Self { driver, meta: meta.to_owned() }
    }
}

impl gates::RolloutStore for MysqlRolloutStore {
    fn tables_present(&self) -> gates::StoreFuture<'_, Result<bool, ()>> {
        Box::pin(async move {
            let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| ())?;
            let present: Option<i64> = conn
                .exec_first(
                    "SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME IN ('aip_rollout_generation','aip_rollout_instances')",
                    (self.meta.as_str(),),
                )
                .await
                .map_err(|_| ())?;
            Ok(present == Some(2))
        })
    }

    fn newest(&self) -> gates::StoreFuture<'_, Result<Option<gates::StoredGeneration>, ()>> {
        Box::pin(async move {
            let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| ())?;
            let row: Option<Row> = conn
                .query_first(format!(
                    "SELECT generation, CAST(doc AS CHAR CHARACTER SET utf8mb4), CAST(digest AS CHAR CHARACTER SET ascii) FROM {} \
                     ORDER BY generation DESC LIMIT 1",
                    generation_table(&self.meta)
                ))
                .await
                .map_err(|_| ())?;
            let Some(row) = row else { return Ok(None) };
            let generation: i64 = row.get_opt(0).and_then(Result::ok).ok_or(())?;
            let doc: String = row.get_opt(1).and_then(Result::ok).ok_or(())?;
            let digest: String = row.get_opt(2).and_then(Result::ok).ok_or(())?;
            Ok(Some(gates::StoredGeneration { generation, doc, digest }))
        })
    }

    fn heartbeat<'a>(&'a self, instance: &'a str, generation: i64) -> gates::StoreFuture<'a, ()> {
        Box::pin(async move {
            let Ok(mut conn) = self.driver.get_conn_with_timeout().await else { return };
            let _ = conn
                .exec_drop(
                    format!(
                        "INSERT INTO {} (instance, generation, seen_at) VALUES (?, ?, UTC_TIMESTAMP(6)) AS new \
                         ON DUPLICATE KEY UPDATE generation = new.generation, seen_at = new.seen_at",
                        instance_table(&self.meta)
                    ),
                    (instance, generation),
                )
                .await;
        })
    }
}

fn valid_text(value: &str, max: usize) -> bool {
    value.chars().count() <= max && !value.chars().any(char::is_control)
}

fn lock_name(meta: &str) -> String {
    format!("aip_rollout_{}", &spike_v1_fixture::digest(&json!(meta))[..24])
}

async fn newest_generation(conn: &mut Conn, meta: &str) -> Result<i64, Value> {
    let newest: Option<i64> = conn
        .query_first(format!("SELECT COALESCE(MAX(generation), 0) FROM {}", generation_table(meta)))
        .await
        .map_err(|_| error("ROLLOUT_FAILED", "database error"))?;
    Ok(newest.unwrap_or(0))
}

/// Appends a generation under the named lock. A different newest generation than `expected` refuses the write.
async fn append(
    conn: &mut Conn,
    meta: &str,
    document: &gates::Document,
    expected: Option<i64>,
    actor: &str,
    note: &str,
    parent: Option<i64>,
) -> Result<i64, Value> {
    document.validate().map_err(|e| error("BAD_ROLLOUT", &e))?;
    if actor.is_empty() || !valid_text(actor, MAX_ACTOR) || !valid_text(note, MAX_NOTE) {
        return Err(error("BAD_ROLLOUT", "actor is 1-128 characters and note at most 512, without control characters"));
    }
    let name = lock_name(meta);
    let locked: Option<i64> = conn.exec_first("SELECT GET_LOCK(?, 5)", (name.as_str(),)).await.map_err(|_| error("ROLLOUT_FAILED", "lock failed"))?;
    if locked != Some(1) {
        return Err(error("BAD_ROLLOUT", "another operator is appending a generation; try again"));
    }
    let result = async {
        let newest = newest_generation(conn, meta).await?;
        if let Some(expected) = expected.filter(|expected| *expected != newest) {
            return Err(error("BAD_ROLLOUT", &format!("expected generation {expected} but the newest is {newest}")));
        }
        let next = newest + 1;
        let json = serde_json::to_string(document).map_err(|_| error("ROLLOUT_FAILED", "serialize failed"))?;
        conn.exec_drop(
            format!("INSERT INTO {}(generation, actor, note, doc, digest, parent) VALUES (?, ?, ?, ?, ?, ?)", generation_table(meta)),
            (next, actor, note, json, document.digest(), parent),
        )
        .await
        .map_err(|_| error("ROLLOUT_FAILED", "insert failed"))?;
        Ok(next)
    }
    .await;
    let _ = conn.exec_drop("SELECT RELEASE_LOCK(?)", (name.as_str(),)).await;
    result
}

async fn document_of(conn: &mut Conn, meta: &str, generation: i64) -> Result<gates::Document, Value> {
    let row: Option<(String, String)> = conn
        .exec_first(
            format!(
                "SELECT CAST(doc AS CHAR CHARACTER SET utf8mb4), CAST(digest AS CHAR CHARACTER SET ascii) FROM {} WHERE generation = ?",
                generation_table(meta)
            ),
            (generation,),
        )
        .await
        .map_err(|_| error("ROLLOUT_FAILED", "database error"))?;
    let (text, digest) = row.ok_or_else(|| error("BAD_ROLLOUT", "no such generation"))?;
    let document = gates::Document::parse(&text).map_err(|_| error("BAD_ROLLOUT", "stored generation is invalid"))?;
    if document.digest() != digest {
        return Err(error("BAD_ROLLOUT", "stored generation does not match its digest"));
    }
    Ok(document)
}

pub(crate) async fn run(config: Config, command: Rollout) -> Result<Value, Value> {
    let meta = config.schema.clone();
    if aip_execution::infrastructure_schema(&meta).is_err() {
        return Err(error("ROLLOUT_FAILED", "schema 이름 오류"));
    }
    // Operator commands run with the migration role, so the runtime role of a deployed server can read generations but cannot
    // write one, and no wire route can.
    let url = migrate_database_url(&config)?;
    let driver = super::mysql_service::driver_for(&config, &url)?;
    let work = async {
        let mut conn = driver.get_conn_with_timeout().await.map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
        if let Rollout::Enable = command {
            for statement in ddl(&meta) {
                conn.query_drop(statement)
                    .await
                    .map_err(|_| error("ROLLOUT_FAILED", "rollout 테이블 생성 실패(migration 역할의 CREATE·TRIGGER 권한 확인)"))?;
            }
            return Ok(json!({
                "ok": true, "metaSchema": meta,
                "note": "서버 설정에 rollout을 넣고 다시 시작해야 게이트가 적용됨. 런타임 역할에는 aip_rollout_generation SELECT, aip_rollout_instances INSERT/UPDATE를 부여",
            }));
        }
        let present: Option<i64> = conn
            .exec_first(
                "SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME='aip_rollout_generation'",
                (meta.as_str(),),
            )
            .await
            .map_err(|_| error("ROLLOUT_FAILED", "rollout 테이블 확인 실패"))?;
        if present != Some(1) {
            return Err(error("ROLLOUT_UNAVAILABLE", "rollout이 켜지지 않음: aip service rollout enable을 먼저 실행"));
        }
        match command {
            Rollout::Enable => unreachable!("handled above"),
            Rollout::Apply { file, expect_generation, actor, note } => {
                let metadata = std::fs::metadata(&file).map_err(|_| error("ROLLOUT_INPUT", "문서 파일을 읽을 수 없음"))?;
                if metadata.len() > 64 * 1024 {
                    return Err(error("BAD_ROLLOUT", "rollout document is larger than 64 KiB"));
                }
                let text = std::fs::read_to_string(&file).map_err(|_| error("ROLLOUT_INPUT", "문서 파일을 읽을 수 없음"))?;
                let document = gates::Document::parse(&text).map_err(|e| error("BAD_ROLLOUT", &e))?;
                let facts: Option<String> = conn
                    .query_first(format!("SELECT CAST(facts AS CHAR) FROM `{meta}`.`aip_migrate_meta` WHERE singleton = 1"))
                    .await
                    .map_err(|_| error("ROLLOUT_FAILED", "배포 facts 읽기 실패"))?;
                let facts: Value = serde_json::from_str(&facts.ok_or_else(|| error("ROLLOUT_FAILED", "배포 facts 읽기 실패"))?)
                    .map_err(|_| error("ROLLOUT_FAILED", "배포 facts 형식 오류"))?;
                document.check_targets(&facts).map_err(|e| error("BAD_ROLLOUT", &e))?;
                let generation = append(&mut conn, &meta, &document, expect_generation, &actor, &note, None).await?;
                Ok(json!({"ok":true,"generation":generation,"digest":document.digest()}))
            }
            Rollout::Rollback { to, expect_generation, actor, note } => {
                let document = document_of(&mut conn, &meta, to).await?;
                let note = if note.is_empty() { format!("rollback to {to}") } else { note };
                let generation = append(&mut conn, &meta, &document, expect_generation, &actor, &note, Some(to)).await?;
                Ok(json!({"ok":true,"generation":generation,"restoredFrom":to,"digest":document.digest()}))
            }
            Rollout::Show { generation } => {
                let generation = match generation {
                    Some(generation) => generation,
                    None => newest_generation(&mut conn, &meta).await?,
                };
                if generation == 0 {
                    return Ok(json!({"ok":true,"generation":0,"document":gates::Document::empty()}));
                }
                let document = document_of(&mut conn, &meta, generation).await?;
                Ok(json!({"ok":true,"generation":generation,"digest":document.digest(),"document":document}))
            }
            Rollout::History { limit } => {
                let rows: Vec<(i64, String, String, String, String, Option<i64>)> = conn
                    .exec(
                        format!(
                            "SELECT generation, DATE_FORMAT(created_at, '%Y-%m-%d %H:%i:%s.%f'), actor, note, CAST(digest AS CHAR CHARACTER SET ascii), parent \
                             FROM {} ORDER BY generation DESC LIMIT ?",
                            generation_table(&meta)
                        ),
                        (limit.clamp(1, 500),),
                    )
                    .await
                    .map_err(|_| error("ROLLOUT_FAILED", "database error"))?;
                let generations: Vec<Value> = rows
                    .into_iter()
                    .map(|(generation, created, actor, note, digest, parent)| {
                        json!({"generation":generation,"createdAt":created,"actor":actor,"note":note,"digest":digest,"parent":parent})
                    })
                    .collect();
                Ok(json!({"ok":true,"generations":generations}))
            }
            Rollout::Status { within_secs } => {
                let within = within_secs.clamp(1, 86_400);
                let newest = newest_generation(&mut conn, &meta).await?;
                let rows: Vec<(String, i64, i64)> = conn
                    .exec(
                        format!(
                            "SELECT instance, generation, TIMESTAMPDIFF(SECOND, seen_at, UTC_TIMESTAMP(6)) FROM {} \
                             WHERE seen_at > DATE_SUB(UTC_TIMESTAMP(6), INTERVAL ? SECOND) ORDER BY instance",
                            instance_table(&meta)
                        ),
                        (within,),
                    )
                    .await
                    .map_err(|_| error("ROLLOUT_FAILED", "database error"))?;
                let instances: Vec<Value> =
                    rows.into_iter().map(|(instance, generation, age)| json!({"instance":instance,"generation":generation,"ageSecs":age})).collect();
                let converged = !instances.is_empty() && instances.iter().all(|i| i["generation"] == newest);
                Ok(json!({"ok":true,"newestGeneration":newest,"instances":instances,"converged":converged}))
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), work).await.map_err(|_| error("ROLLOUT_FAILED", "rollout 작업 기한 초과"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_names_fit_mysql_and_differ_per_schema() {
        let (a, b) = (lock_name("aip_one"), lock_name("aip_two"));
        assert!(a.len() <= 64 && b.len() <= 64);
        assert_ne!(a, b);
    }

    #[test]
    fn ddl_makes_history_append_only() {
        let statements = ddl("aip_x").join("\n");
        assert!(statements.contains("BEFORE UPDATE") && statements.contains("BEFORE DELETE"));
        assert!(statements.contains("SQLSTATE '45000'"));
    }
}
