//! `aip service jobs outbox` (D-9 B): makes an outbox topic that stopped advancing visible, without changing delivery.
//!
//! The relay turns the committed rows of a configured topic into jobs, oldest first. A row whose job cannot be accepted keeps its
//! topic from advancing until the operator fixes the cause. This read-only command lists, for every configured outbox handler, the
//! rows still waiting (no dispatch record) and how old the oldest one is; a topic whose oldest waiting row is older than the
//! threshold is `stalled`. It changes nothing: no row is moved, marked or deleted, and the relay behaves exactly as before.
use crate::{Config, database_url, diagnostics::error};
use serde_json::{Value, json};

/// A healthy relay accepts a row within a second or two, so a row still waiting after this long is not a scheduling delay.
pub(crate) const DEFAULT_STALLED_AFTER_SECONDS: i64 = 300;
const MAX_STALLED_AFTER_SECONDS: i64 = 30 * 86_400;

pub(crate) async fn run(config: Config, stalled_after_seconds: i64) -> Result<Value, Value> {
    if !(1..=MAX_STALLED_AFTER_SECONDS).contains(&stalled_after_seconds) {
        return Err(error("BAD_OUTBOX_QUERY", "--stalled-after-seconds는 1에서 2592000(30일)"));
    }
    let schema = config.schema.clone();
    let infra = aip_execution::infrastructure_schema(&schema).map_err(|_| error("OUTBOX_STATUS_FAILED", "schema 이름 오류"))?;
    let url = database_url(&config)?;
    let operation = async {
        let mut db = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(&url))
            .await
            .map_err(|_| error("DB_CONNECT", "DB 연결 기한 초과"))?
            .map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
        let tx = db.build_transaction().read_only(true).start().await.map_err(|_| error("OUTBOX_STATUS_FAILED", "트랜잭션 시작 실패"))?;
        if config.outbox_handlers.is_empty() {
            return Ok(json!({"ok": true, "stalledAfterSeconds": stalled_after_seconds, "topics": [], "stalledTopics": 0,
                "note": "outbox_handlers가 설정되지 않음"}));
        }
        let present: bool = tx
            .query_one(
                "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL",
                &[&format!("{schema}.aip_outbox"), &format!("{infra}.aip_outbox_dispatch")],
            )
            .await
            .and_then(|row| row.try_get(0))
            .map_err(|_| error("OUTBOX_STATUS_FAILED", "outbox 테이블 확인 실패"))?;
        if !present {
            return Err(error("OUTBOX_UNAVAILABLE", "outbox 또는 dispatch 표시 테이블이 없음; `aip service provision`으로 만들어야 함"));
        }
        let mut topics = Vec::with_capacity(config.outbox_handlers.len());
        let mut stalled = 0_i64;
        for handler in &config.outbox_handlers {
            // The relay's own predicate: a row is waiting until a dispatch record names it.
            let row = tx
                .query_one(
                    &format!(
                        "SELECT count(*), COALESCE(floor(extract(epoch FROM clock_timestamp()-min(o.created_at)))::bigint, 0) FROM {schema}.aip_outbox o \
                         WHERE o.topic=$1 AND NOT EXISTS (SELECT 1 FROM {infra}.aip_outbox_dispatch d WHERE d.outbox_id=o.id AND d.outbox_created_at=o.created_at)"
                    ),
                    &[&handler.topic],
                )
                .await
                .map_err(|_| error("OUTBOX_STATUS_FAILED", "대기 행 조회 실패"))?;
            let (waiting, oldest): (i64, i64) = (
                row.try_get(0).map_err(|_| error("OUTBOX_STATUS_FAILED", "대기 행 집계 결과 오류"))?,
                row.try_get(1).map_err(|_| error("OUTBOX_STATUS_FAILED", "대기 행 집계 결과 오류"))?,
            );
            let is_stalled = waiting > 0 && oldest >= stalled_after_seconds;
            stalled += i64::from(is_stalled);
            topics.push(json!({
                "topic": handler.topic,
                "operation": handler.operation,
                "principal": handler.principal,
                "waitingRows": waiting,
                "oldestWaitingAgeSeconds": if waiting > 0 { json!(oldest) } else { Value::Null },
                "stalled": is_stalled,
            }));
        }
        tx.commit().await.map_err(|_| error("OUTBOX_STATUS_FAILED", "조회 완료 확인 실패"))?;
        Ok(json!({
            "ok": true,
            "stalledAfterSeconds": stalled_after_seconds,
            "topics": topics,
            "stalledTopics": stalled,
            "note": "읽기 전용: 전달 방식은 바뀌지 않는다. 멈춘 topic은 로그의 outbox_dispatch_failed code(주체 비활성, 입력 계약 불일치 등)를 고친 뒤 스스로 다시 진행한다.",
        }))
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), operation).await.map_err(|_| error("OUTBOX_STATUS_FAILED", "조회 기한 초과"))?
}
