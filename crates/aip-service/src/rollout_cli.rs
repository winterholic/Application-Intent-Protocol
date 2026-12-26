//! `aip service rollout`: operator administration of OPS-11 rollout gates. Runs with the migration role, so the runtime role of a
//! deployed server can read generations but cannot write one, and no wire route can.
use crate::diagnostics::error;
use crate::{Config, Rollout, migrate_database_url};
use serde_json::{Value, json};
use spike_v6_transport::rollout as gates;
use std::time::Duration;

pub(crate) async fn run(config: Config, command: Rollout) -> Result<Value, Value> {
    let infra = aip_execution::infrastructure_schema(&config.schema).map_err(|_| error("ROLLOUT_FAILED", "schema 이름 오류"))?;
    let db = tokio::time::timeout(Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&migrate_database_url(&config)?))
        .await
        .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
        .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    if let Rollout::Enable = command {
        db.batch_execute(&gates::ddl(&infra))
            .await
            .map_err(|_| error("ROLLOUT_FAILED", "rollout 테이블 생성 실패(migration 역할의 CREATE 권한 확인)"))?;
        return Ok(
            json!({"ok":true,"infrastructureSchema":infra,"note":"서버 설정에 rollout을 넣고 다시 시작해야 게이트가 적용됨. 런타임 역할에는 aip_rollout_generation SELECT, aip_rollout_instances INSERT/UPDATE를 부여"}),
        );
    }
    let present: bool = db
        .query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{infra}.aip_rollout_generation")])
        .await
        .map_err(|_| error("ROLLOUT_FAILED", "rollout 테이블 확인 실패"))?
        .get(0);
    if !present {
        return Err(error("ROLLOUT_UNAVAILABLE", "rollout이 켜지지 않음: aip service rollout enable을 먼저 실행"));
    }
    let failed = |message: String| error("ROLLOUT_FAILED", &message);
    match command {
        Rollout::Enable => unreachable!("handled above"),
        Rollout::Apply { file, expect_generation, actor, note } => {
            let metadata = std::fs::metadata(&file).map_err(|_| error("ROLLOUT_INPUT", "문서 파일을 읽을 수 없음"))?;
            if metadata.len() > 64 * 1024 {
                return Err(error("BAD_ROLLOUT", "rollout document is larger than 64 KiB"));
            }
            let text = std::fs::read_to_string(&file).map_err(|_| error("ROLLOUT_INPUT", "문서 파일을 읽을 수 없음"))?;
            let document = gates::Document::parse(&text).map_err(|e| error("BAD_ROLLOUT", &e))?;
            let facts: Value = db
                .query_one(&format!("SELECT facts FROM {}.aip_migrate_meta WHERE singleton", config.schema), &[])
                .await
                .map_err(|_| error("ROLLOUT_FAILED", "배포 facts 읽기 실패"))?
                .get(0);
            document.check_targets(&facts).map_err(|e| error("BAD_ROLLOUT", &e))?;
            let generation =
                gates::append(&db, &infra, &document, expect_generation, &actor, &note, None).await.map_err(|e| error("BAD_ROLLOUT", &e))?;
            Ok(json!({"ok":true,"generation":generation,"digest":document.digest()}))
        }
        Rollout::Rollback { to, expect_generation, actor, note } => {
            let document = gates::document_of(&db, &infra, to).await.map_err(|e| error("BAD_ROLLOUT", &e))?;
            let note = if note.is_empty() { format!("rollback to {to}") } else { note };
            let generation =
                gates::append(&db, &infra, &document, expect_generation, &actor, &note, Some(to)).await.map_err(|e| error("BAD_ROLLOUT", &e))?;
            Ok(json!({"ok":true,"generation":generation,"restoredFrom":to,"digest":document.digest()}))
        }
        Rollout::Show { generation } => {
            let generation = match generation {
                Some(generation) => generation,
                None => db
                    .query_one(&format!("SELECT COALESCE(max(generation), 0) FROM {infra}.aip_rollout_generation"), &[])
                    .await
                    .map_err(|_| error("ROLLOUT_FAILED", "database error"))?
                    .get(0),
            };
            if generation == 0 {
                return Ok(json!({"ok":true,"generation":0,"document":gates::Document::empty()}));
            }
            let document = gates::document_of(&db, &infra, generation).await.map_err(failed)?;
            Ok(json!({"ok":true,"generation":generation,"digest":document.digest(),"document":document}))
        }
        Rollout::History { limit } => Ok(json!({"ok":true,"generations":gates::history(&db, &infra, limit).await.map_err(failed)?})),
        Rollout::Status { within_secs } => {
            let mut status = gates::status(&db, &infra, within_secs.clamp(1, 86_400)).await.map_err(failed)?;
            status["ok"] = json!(true);
            Ok(status)
        }
    }
}
