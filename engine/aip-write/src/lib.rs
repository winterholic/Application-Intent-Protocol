//! V3-1 단일 표준 전이 쓰기. 대상 판정과 변경을 한 트랜잭션에서 하고, 일부만 바꾼 성공 응답을 만들지 않는다.
use serde_json::{json, Map, Value};
use spike_v2_read::id_wire::{id_array_cast, id_kind, parse_entity_id, parse_typed_id, EntityId, IdWire};
use spike_v2_read::plan::{Caller, Reject};
use spike_v2_read::sqlgen::{self, table, Ctx, Env, Handle};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;
use tokio_postgres::{types::ToSql, Client, Transaction};

pub mod composite;
pub mod conflict;
pub mod consent_gate;
pub mod defaults;
pub mod delegation;
mod effect_guard;
pub mod lease;
pub mod refusal;
pub mod report;
mod sealed;
pub mod tenant_ctx;

/// Return a PostgreSQL-safe identifier for a mapped field. V2 read plans quote
/// identifiers at their SQL boundary; V3 builds write SQL directly, so it must
/// quote the mapped column before interpolating it.
fn column(facts: &Value, res: &str, field: &str) -> Option<String> {
    sqlgen::column(facts, res, field).map(|name| sqlgen::Dialect::Postgres.ident(&name))
}

pub use aip_execution::write_sealer::{SealCell, SealError, WriteCellSealer};
pub use sealed::SEALED_CELLS_MAX;

#[derive(Debug, PartialEq)]
pub struct Applied {
    pub changed: Vec<EntityId>,
    pub unchanged: Vec<EntityId>,
}

/// 테스트용 조절 손잡이. 잠금 뒤 멈춰서 동시 실행 순서를 재현한다.
#[derive(Default, Clone)]
pub struct Knobs {
    pub pause_after_lock_ms: u64,
    pub skip_row_lock: bool,
    pub skip_policy_lock: bool,
    pub pause_before_commit_ms: u64,
    /// After the row locks are held, read the database clock again; when more than 250ms passed since `caller.now` the
    /// decision is made again with the fresh time. Servers set it; tests with a fixed clock leave it off.
    pub fresh_now_after_lock: bool,
    /// 감사 행에 남길 쓰기 경로(`apply`, `extension`, `job`)와 요청 키. 감사 테이블이 설정된 때만 쓰인다.
    pub audit_via: Option<&'static str>,
    pub audit_key: Option<String>,
    /// SEC-07: the delegation the request carries (`x-aip-on-behalf-of`). `None` leaves every write exactly as before.
    pub delegation: Option<delegation::DelegationCtx>,
    /// The write comes from an extension or a job that listed the transition in its `access`: only then an `expose apply ... internal`
    /// transition may run. /apply and its atomic bundles leave this off.
    pub internal: bool,
    /// Product cell-sealing boundary. When set, validated plaintext for encrypted fields is
    /// sealed in the resource transaction after authorization; `None` keeps the prototype
    /// behavior (`v2:` frames pass through, product listeners stay fenced).
    pub seal: Option<std::sync::Arc<dyn WriteCellSealer>>,
    /// Blind-index tagger for `lookup: eq` fields. Only meaningful together with `seal`; without it a `lookup: eq` write is refused.
    pub blind: Option<std::sync::Arc<dyn aip_execution::blind_index::BlindTagger>>,
    /// Sealed mode only: the server, not the caller, chooses the id of a row created in a resource with encrypted fields (the cell's
    /// authenticated identity binds it), and a caller-supplied `id` or `*__bidx` value is refused unless the contract exposes it.
    pub generate_ids: bool,
    /// BIZ-02: the request may carry `report: "all"` (the full failure list of a refused bulk apply). Only the public `/apply` path sets it;
    /// an extension's or a job's `ctx.apply` leaves it off, so `report` stays an unknown key there.
    pub report_failures: bool,
}

static AUDIT_TABLE: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// 업무 감사 테이블(`<schema>.aip_audit`)을 지정한다. 지정하면 모든 전이 변경이 같은 문장에서 감사 행을 남긴다.
/// 이름은 서버가 배포 schema에서 만든 식별자만 받는다.
pub fn set_audit_table(table: Option<String>) -> Result<(), &'static str> {
    if let Some(name) = &table {
        let valid = name.split('.').count() == 2
            && name.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'));
        if !valid {
            return Err("invalid audit table");
        }
    }
    *AUDIT_TABLE.write().map_err(|_| "audit table lock poisoned")? = table;
    Ok(())
}

/// 감사 테이블 DDL. 전이가 쓰는 열과 같은 순서로 유지한다. 행은 추가만 하고 고치지 않는다.
/// 여러 instance가 동시에 시작해도 catalog 경합이 없도록 transaction advisory lock 뒤에서 만든다.
pub fn audit_ddl(schema: &str) -> String {
    format!(
        "BEGIN; SELECT pg_advisory_xact_lock(hashtext('{schema}.aip_audit')); \
         CREATE TABLE IF NOT EXISTS {schema}.aip_audit(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, recorded_at timestamptz NOT NULL DEFAULT now(), \
         actor_id bigint, via text NOT NULL, request_key text, resource text NOT NULL, transition text NOT NULL, target_id bigint, \
         before jsonb NOT NULL, after jsonb NOT NULL, subject_id text, delegation_id bigint, redacted_at timestamptz, redaction_request bigint, \
         trace_id text, operator text); \
         ALTER TABLE {schema}.aip_audit ADD COLUMN IF NOT EXISTS trace_id text; \
         ALTER TABLE {schema}.aip_audit ADD COLUMN IF NOT EXISTS operator text; \
         ALTER TABLE {schema}.aip_audit ALTER COLUMN target_id DROP NOT NULL; \
         CREATE INDEX IF NOT EXISTS aip_audit_target ON {schema}.aip_audit(resource, target_id, id); \
         CREATE OR REPLACE FUNCTION {schema}.aip_audit_append_only() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
         IF current_setting('aip.audit_redaction', true) = 'on' AND NEW.id = OLD.id AND NEW.recorded_at = OLD.recorded_at AND NEW.via = OLD.via \
         AND NEW.resource = OLD.resource AND NEW.transition = OLD.transition AND NEW.target_id IS NOT DISTINCT FROM OLD.target_id \
         AND NEW.request_key IS NOT DISTINCT FROM OLD.request_key AND NEW.trace_id IS NOT DISTINCT FROM OLD.trace_id AND NEW.operator IS NOT DISTINCT FROM OLD.operator AND OLD.redacted_at IS NULL AND NEW.redacted_at IS NOT NULL THEN RETURN NEW; END IF; \
         RAISE EXCEPTION 'aip_audit rows are append-only' USING ERRCODE='42501'; END $$; \
         CREATE OR REPLACE TRIGGER aip_audit_append_only BEFORE UPDATE ON {schema}.aip_audit FOR EACH ROW EXECUTE FUNCTION {schema}.aip_audit_append_only(); COMMIT"
    )
}

/// The trace id every audit row carries: the W3C trace of the request or job that made the change (the caller's `traceparent`
/// when it sent a valid one, otherwise the trace the server started for the request), so an audit row joins the OTLP spans of
/// the same trace. Outside a traced task (a library caller, an operator command) a fresh trace id is generated, never empty.
pub fn audit_trace_id() -> String {
    aip_execution::trace_context::current_trace_id().unwrap_or_else(|| aip_execution::trace_context::TraceContext::generate().trace_id().to_string())
}

/// Audit columns an insert adds beyond the fixed ones: the delegation columns when a subject is named, and always the trace id.
fn audit_columns(
    delegation: Option<&delegation::DelegationCtx>,
    resource: &str,
    operation: &str,
    mut bind: impl FnMut(Option<String>, &'static str) -> String,
) -> (String, String) {
    let (mut columns, mut values) = delegation::audit_columns(delegation, resource, operation, &mut bind);
    let trace = bind(Some(audit_trace_id()), "text");
    columns.push_str(", trace_id");
    values.push_str(&format!(", {trace}"));
    (columns, values)
}

/// 커밋 직전 남은 기한이 이보다 적으면 커밋하지 않고 rollback한다. 커밋을 보낸 뒤의 기한 초과와 구분하기 위해서다(R3-05).
pub const COMMIT_MARGIN_MS: u64 = 300;

/// 요청 하나의 기한 상태.
#[derive(Clone)]
pub struct Ctl {
    started: std::time::Instant,
    commit_sent: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// 쓰기 요청 전체 기한. 계획·잠금 대기·변경·커밋을 모두 포함한다(R2B-07).
pub const WRITE_DEADLINE_MS: u64 = 2000;

/// Remaining whole milliseconds, never zero: PostgreSQL interprets a zero
/// statement_timeout as unlimited. The caller still owns the absolute timeout.
pub fn remaining_write_ms(started: std::time::Instant) -> Result<u64, Reject> {
    let left = Duration::from_millis(WRITE_DEADLINE_MS).saturating_sub(started.elapsed());
    let ms = left.as_millis() as u64;
    if ms == 0 {
        return rej("WIRE.DEADLINE_EXCEEDED", "쓰기 실행 기한 부족");
    }
    Ok(ms)
}

pub async fn refresh_write_timeout(tx: &Transaction<'_>, started: std::time::Instant) -> Result<(), Reject> {
    let ms = remaining_write_ms(started)?;
    tx.batch_execute(&format!("SET LOCAL statement_timeout = '{ms}ms'")).await.map_err(|error| {
        if connection_failed(&error) {
            lost_before_commit()
        } else {
            classify_write_error("쓰기 기한 설정", error)
        }
    })
}

#[cfg(test)]
mod owned_write_budget_tests {
    use super::*;

    #[test]
    fn expired_budget_cannot_disable_postgres_timeout() {
        let now = std::time::Instant::now();
        assert!(remaining_write_ms(now).unwrap() <= WRITE_DEADLINE_MS);
        let expired = now - Duration::from_millis(WRITE_DEADLINE_MS + 1);
        assert_eq!(remaining_write_ms(expired).unwrap_err().code, "WIRE.DEADLINE_EXCEEDED");
    }
}

/// 직렬화 실패(40001)·교착(40P01)으로 전체 rollback된 요청의 메시지 꼬리말. 서버가 같은 요청을 다시 실행해도 되는지의 표지다.
const RETRY_MARK: &str = "다시 시도 가능";

/// SERIALIZABLE 쓰기(O-26)를 서버가 내부에서 다시 실행하는 최대 횟수. 첫 실행 뒤 재시도 횟수이며 같은 쓰기 기한 안에서 돈다.
pub const SERIALIZATION_RETRIES: usize = 3;

/// 이 거절이 직렬화 실패·교착으로 전체 rollback된 것인지. 다른 `WIRE.CONFLICT`(판정과 실제 변경 수 불일치)는 해당하지 않는다.
pub fn is_retryable(reject: &Reject) -> bool {
    reject.code == "WIRE.CONFLICT" && reject.msg.ends_with(RETRY_MARK)
}

/// Whether a transaction-owning caller may retry this fully rolled-back SQL failure within the existing bound.
/// Only use this for idempotent SQL operations; caller-owned transactions and callback effects cannot use this policy.
pub fn retry_owned_transaction(reject: &Reject, retries_so_far: usize) -> bool {
    is_retryable(reject) && retries_so_far < SERIALIZATION_RETRIES
}

/// 호출자가 정한 쓰기 단계에서 직렬화 충돌과 같게 다룰 거절(예: SERIALIZABLE에서 멱등 키 행 삽입 충돌). 재시도 대상이다.
pub fn serialization_conflict(stage: &str) -> Reject {
    Reject { code: "WIRE.CONFLICT", msg: format!("{stage}: 동시 쓰기와 충돌. {RETRY_MARK}") }
}

/// 재시도 사이 대기. 같은 두 요청이 같은 박자로 다시 부딪치지 않게 시도마다 늘리고 흩뜨린다.
pub async fn retry_backoff(attempt: usize) {
    let jitter = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| u64::from(d.subsec_nanos())) % 20;
    // 20, 40, 80ms 안팎: 충돌 상대 트랜잭션이 끝날 시간을 주되 3회가 한 번에 소진되지 않게 한다.
    tokio::time::sleep(Duration::from_millis(10 * (1u64 << attempt.min(6)) + jitter)).await;
}

/// 전이가 대상 행에 거는 행 잠금. 키 열 변경과 자식 행의 집합을 읽는 효과에는 `FOR UPDATE`가 필요하다.
/// `FOR UPDATE`는 같은 묶음 앞 연산이 FK로 그 행을 가리키며 잡은 `FOR KEY SHARE`와 충돌해서, `[줄 create(FK) → 같은 행 전이]` 순서의
/// 요청 N개가 서로 공유 잠금을 쥔 채 갱신 잠금을 기다리는 교착을 만든다. PostgreSQL은 이 교착의 희생자 한 명마다 `deadlock_timeout`(1초)을
/// 쓰고 N-1명이 필요해 쓰기 기한(2초) 안에 수렴하지 못했다. `FOR NO KEY UPDATE`는 `KEY SHARE`와 충돌하지 않으므로 FK 삽입이 전이를 막지 않고,
/// 전이끼리는 여전히 직렬화된다. 기존 자식을 갱신하거나 삭제하는 효과는 먼저 시작한 FK 삽입이 끝날 때까지 기다려야
/// 그 자식까지 포함한다. 이 효과에는 삭제나 키 열을 변경하는 전이와 같이 `FOR UPDATE`를 유지한다.
fn row_lock(facts: &Value, res: &str, transitions: &[&str]) -> &'static str {
    let rf = &facts["resources"][res];
    let mut key: std::collections::BTreeSet<&str> = std::collections::BTreeSet::from(["id"]);
    for unique in rf["unique"].as_array().into_iter().flatten() {
        key.extend(unique.as_array().into_iter().flatten().filter_map(Value::as_str));
    }
    for invariant in rf["invariants"].as_object().into_iter().flat_map(|o| o.values()) {
        key.extend(invariant["enforcement"]["columns"].as_array().into_iter().flatten().filter_map(Value::as_str));
    }
    let requires_full_lock = transitions.iter().any(|tr| {
        let t = &rf["transitions"][*tr];
        t["delete"] == true
            || t["to"].as_object().into_iter().flat_map(|to| to.keys()).any(|f| key.contains(f.as_str()))
            || t["patch"].as_array().into_iter().flatten().filter_map(Value::as_str).any(|f| key.contains(f))
            || t["effects"].as_array().into_iter().flatten().any(|effect| effect.get("update").is_some() || effect.get("delete").is_some())
    });
    if requires_full_lock {
        " FOR UPDATE OF t"
    } else {
        " FOR NO KEY UPDATE OF t"
    }
}

fn db_err(stage: &str, e: tokio_postgres::Error) -> Reject {
    // A lost connection before COMMIT rolled everything back (the COMMIT itself is classified by `send_commit`, which keeps the
    // outcome unknown). The long soak met a killed backend here: 57P01 answered `WIRE.INTERNAL` for an idempotent write.
    if stage != "커밋" && spike_v2_read::connection_lost(&e) {
        return Reject { code: "WIRE.DB_UNAVAILABLE", msg: format!("{stage}: DB 연결을 잃음. 커밋되지 않았음") };
    }
    match e.code().map(|c| c.code()) {
        Some("57014") => Reject { code: "WIRE.DEADLINE_EXCEEDED", msg: format!("{stage}: {WRITE_DEADLINE_MS}ms 안에 끝나지 않음") },
        // 교착·직렬화 실패는 전체 rollback된 상태라 다시 시도할 수 있다.
        Some("40P01") | Some("40001") => Reject { code: "WIRE.CONFLICT", msg: format!("{stage}: 동시 쓰기와 충돌. {RETRY_MARK}") },
        c => Reject { code: "WIRE.INTERNAL", msg: format!("{stage} 실패(sqlstate {})", c.unwrap_or("?")) },
    }
}

fn rej<T>(code: &'static str, msg: impl Into<String>) -> Result<T, Reject> {
    Err(Reject { code, msg: msg.into() })
}
fn internal(e: impl ToString) -> Reject {
    Reject { code: "WIRE.INTERNAL", msg: e.to_string() }
}

pub fn keys(o: &Map<String, Value>, allowed: &[&str], what: &str) -> Result<(), Reject> {
    match o.keys().find(|k| !allowed.contains(&k.as_str())) {
        Some(k) => rej("WIRE.UNKNOWN_KEY", format!("{what}에 알 수 없는 키 `{k}`")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod row_lock_tests {
    use super::row_lock;
    use serde_json::json;

    #[test]
    fn key_changes_and_effects_that_select_related_rows_keep_for_update() {
        let facts = json!({"resources": {"Item": {
        "unique": [["sku"]],
        "invariants": {"one": {"enforcement": {"kind": "partialUniqueIndex", "columns": ["slot"]}}},
        "transitions": {
            "take": {"to": {"stock": {"arith": {}}}},
            "rename": {"to": {"sku": {}}},
            "park": {"to": {"slot": {}}},
            "patchSku": {"to": {}, "patch": ["sku"]},
            "patchNote": {"to": {}, "patch": ["note"]},
                "drop": {"delete": true, "to": {}},
                "release": {"effects": [{"update": "Allocation", "maxRows": 3}]},
                "cleanup": {"effects": [{"delete": "Allocation"}]}
        }}}});
        let lock = |names: &[&str]| row_lock(&facts, "Item", names);
        assert_eq!(lock(&["take"]), " FOR NO KEY UPDATE OF t");
        assert_eq!(lock(&["patchNote"]), " FOR NO KEY UPDATE OF t");
        for transition in ["rename", "park", "patchSku", "drop", "release", "cleanup"] {
            assert_eq!(lock(&[transition]), " FOR UPDATE OF t", "{transition}");
        }
        assert_eq!(lock(&["take", "release"]), " FOR UPDATE OF t");
    }
}

#[cfg(test)]
mod scalar_literal_tests {
    use super::{literal, retry_owned_transaction, IdWire, Reject, Src, SERIALIZATION_RETRIES};
    use serde_json::json;

    #[test]
    fn owned_transaction_retries_only_retryable_conflicts_within_the_existing_bound() {
        let deadlock = Reject { code: "WIRE.CONFLICT", msg: "교착: 다시 시도 가능".into() };
        let business_refusal = Reject { code: "WIRE.INVALID_STATE", msg: "현재 상태에서 허용되지 않음".into() };

        assert!(retry_owned_transaction(&deadlock, 0), "READ COMMITTED deadlocks are safe after a full rollback");
        assert!(retry_owned_transaction(&deadlock, SERIALIZATION_RETRIES - 1));
        assert!(!retry_owned_transaction(&deadlock, SERIALIZATION_RETRIES));
        assert!(!retry_owned_transaction(&business_refusal, 0));
    }

    #[test]
    fn email_and_date_literals_are_validated_and_use_typed_sql_casts() {
        let facts = json!({"resources":{"Item":{"fields":{"email":{"ty":"Email"},"date":{"ty":"Date"}}}}});
        assert!(
            matches!(literal(&facts, "Item", "email", &json!("person@example.test"), IdWire::Legacy), Ok(Src::Lit(s, "text")) if s == "person@example.test")
        );
        assert!(literal(&facts, "Item", "email", &json!("not-an-email"), IdWire::Legacy).is_err());
        assert!(matches!(literal(&facts, "Item", "date", &json!("2024-02-29"), IdWire::Legacy), Ok(Src::Lit(s, "date")) if s == "2024-02-29"));
        assert!(literal(&facts, "Item", "date", &json!("2026-02-29"), IdWire::Legacy).is_err());
    }

    #[test]
    fn decimal_create_values_are_validated_and_use_numeric_bindings() {
        let facts = json!({"resources":{"Item":{"fields":{"amount":{"ty":"Decimal<5,2>"}}}}});
        assert!(matches!(literal(&facts, "Item", "amount", &json!("12.30"), IdWire::Legacy), Ok(Src::Lit(s, "numeric")) if s == "12.30"));
        for invalid in ["1234.56", "1.234", "NaN", "1e3", "+1", "01.00"] {
            assert!(literal(&facts, "Item", "amount", &json!(invalid), IdWire::Legacy).is_err(), "{invalid}");
        }
        assert!(literal(&facts, "Item", "amount", &json!(12.3), IdWire::Legacy).is_err());
    }

    #[test]
    fn create_literals_enforce_text_code_points_integer_bounds_and_nullable_ranges() {
        let facts = json!({"resources":{"Comment":{"fields":{
            "content":{"ty":"Text","range":[1,500]},
            "score":{"ty":"Int","range":[0,100]},
            "memo":{"ty":"Text?","range":[1,5]}
        }}}});
        for value in [json!(""), json!("😀".repeat(501))] {
            assert_eq!(literal(&facts, "Comment", "content", &value, IdWire::Legacy).err().unwrap().code, "WIRE.BAD_VALUE");
        }
        for value in [json!("a"), json!("😀".repeat(500))] {
            assert!(literal(&facts, "Comment", "content", &value, IdWire::Legacy).is_ok());
        }
        for value in [json!(-1), json!(101), json!(1.5)] {
            assert_eq!(literal(&facts, "Comment", "score", &value, IdWire::Legacy).err().unwrap().code, "WIRE.BAD_VALUE");
        }
        for value in [json!(0), json!(100)] {
            assert!(literal(&facts, "Comment", "score", &value, IdWire::Legacy).is_ok());
        }
        assert!(literal(&facts, "Comment", "memo", &json!(null), IdWire::Legacy).is_ok());
        assert_eq!(literal(&facts, "Comment", "memo", &json!(""), IdWire::Legacy).err().unwrap().code, "WIRE.BAD_VALUE");
    }

    #[test]
    fn signed_range_definitions_enforce_negative_create_value_boundaries() {
        let facts = spike_v1_fixture::load_str(
            "actor principal resource Score { fields { id: Id; points: Int(-1000..1000) } \
             expose create { fields points; allow actor != null } }",
            spike_v1_fixture::Form::A,
        )
        .expect("signed range definition")
        .execution;
        for value in [-1000, -1, 0, 1000] {
            assert!(matches!(literal(&facts, "Score", "points", &json!(value), IdWire::Legacy), Ok(Src::Lit(s, "bigint")) if s == value.to_string()));
        }
        for value in [json!(-1001), json!(1001), json!(-0.5), json!("-1"), json!(null)] {
            assert_eq!(literal(&facts, "Score", "points", &value, IdWire::Legacy).err().expect("invalid create value").code, "WIRE.BAD_VALUE");
        }
    }

    #[test]
    fn create_time_url_and_text_use_the_common_scalar_parser() {
        let facts = json!({"resources":{"Comment":{"fields":{
            "at":{"ty":"Time"},"url":{"ty":"Url"},"content":{"ty":"Text"}
        }}}});
        assert!(literal(&facts, "Comment", "at", &json!("2026-10-15T00:00:00Z"), IdWire::Legacy).is_ok());
        assert!(literal(&facts, "Comment", "url", &json!("https://example.test/video"), IdWire::Legacy).is_ok());
        for (field, value) in [("at", json!("invalid")), ("content", json!("text\u{0}tail")), ("url", json!("https://example.test/\u{0}"))] {
            assert_eq!(literal(&facts, "Comment", field, &value, IdWire::Legacy).err().unwrap().code, "WIRE.BAD_VALUE");
        }
    }
}

pub async fn apply(db: &mut Client, facts: &Value, req: &Value, caller: &Caller, knobs: &Knobs) -> Result<Applied, Reject> {
    let serializable = apply_needs_serializable(facts, req);
    with_deadline(|ctl| async move {
        let mut attempt = 0;
        let retry_knobs = Knobs { pause_after_lock_ms: 0, pause_before_commit_ms: 0, ..knobs.clone() };
        loop {
            match apply_inner(&mut *db, facts, req, caller, if attempt == 0 { knobs } else { &retry_knobs }, ctl.clone(), serializable).await {
                Err(e) if retry_owned_transaction(&e, attempt) => {
                    attempt += 1;
                    retry_backoff(attempt).await;
                }
                other => return other,
            }
        }
    })
    .await
}

async fn with_deadline<T, F, Fut>(f: F) -> Result<T, Reject>
where
    F: FnOnce(Ctl) -> Fut,
    Fut: std::future::Future<Output = Result<T, Reject>>,
{
    let ctl = Ctl { started: std::time::Instant::now(), commit_sent: Default::default() };
    let sent = ctl.commit_sent.clone();
    let expires = tokio::time::Instant::from_std(ctl.started + Duration::from_millis(WRITE_DEADLINE_MS));
    match tokio::time::timeout_at(expires, f(ctl)).await {
        Ok(r) => r,
        // 커밋을 보낸 뒤라면 커밋됐을 수도 있다. 실패로 단정하지 않고 결과 미확정으로 알린다(R3-05).
        Err(_) if sent.load(std::sync::atomic::Ordering::SeqCst) => rej("WIRE.COMMIT_UNKNOWN", "커밋 결과를 기한 안에 확인하지 못함. 상태 조회 필요"),
        // 커밋을 보내기 전이면 트랜잭션은 drop되며 rollback된다.
        Err(_) => rej("WIRE.DEADLINE_EXCEEDED", format!("쓰기 요청이 {WRITE_DEADLINE_MS}ms 안에 끝나지 않음")),
    }
}

async fn commit(tx: Transaction<'_>, ctl: &Ctl, knobs: &Knobs) -> Result<(), Reject> {
    if let Err(e) = delegation::recheck_before_commit(&tx, knobs.delegation.as_ref()).await {
        tx.rollback().await.ok();
        return Err(e);
    }
    // SEC-05: the request's principal row is locked FOR SHARE until this transaction ends.
    if let Err(e) = lease::recheck_before_commit(&tx).await {
        tx.rollback().await.ok();
        return Err(e);
    }
    if knobs.pause_before_commit_ms > 0 {
        tokio::time::sleep(Duration::from_millis(knobs.pause_before_commit_ms)).await;
    }
    let left = remaining_write_ms(ctl.started)?;
    if left < COMMIT_MARGIN_MS {
        tx.rollback().await.ok();
        return rej("WIRE.DEADLINE_EXCEEDED", format!("커밋 전 남은 기한 {left}ms. rollback함"));
    }
    refresh_write_timeout(&tx, ctl.started).await?;
    if remaining_write_ms(ctl.started)? < COMMIT_MARGIN_MS {
        return rej("WIRE.DEADLINE_EXCEEDED", "커밋 전 남은 기한 부족");
    }
    // A rejected COMMIT is known not to have committed. Clear the flag before
    // any serialization retry/backoff; an unacknowledged COMMIT stays unknown.
    match send_commit(tx, || ctl.commit_sent.store(true, std::sync::atomic::Ordering::SeqCst)).await {
        Ok(()) => Ok(()),
        Err(CommitFailure::Rejected(error)) => {
            ctl.commit_sent.store(false, std::sync::atomic::Ordering::SeqCst);
            Err(CommitFailure::Rejected(error).into_reject())
        }
        Err(error) => Err(error.into_reject()),
    }
}

fn bad(msg: impl Into<String>) -> Reject {
    Reject { code: "WIRE.BAD_REQUEST", msg: msg.into() }
}

fn id_array(ids: &[EntityId]) -> String {
    format!("{{{}}}", ids.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(","))
}

fn bind_all(params: &[Option<String>]) -> Vec<&(dyn ToSql + Sync)> {
    params.iter().map(|p| p as &(dyn ToSql + Sync)).collect()
}

// 매개변수는 모두 text로 보내고 SQL 안에서 캐스트한다. 타입을 명시해야 식에서 쓰이지 않은
// 매개변수(인자를 쓰지 않는 predicate 등)도 42P18 없이 실행된다.
async fn typed_query(tx: &Transaction<'_>, sql: &str, params: &[Option<String>]) -> Result<Vec<tokio_postgres::Row>, tokio_postgres::Error> {
    let statement = tx.prepare_typed(sql, &vec![tokio_postgres::types::Type::TEXT; params.len()]).await?;
    tx.query(&statement, &bind_all(params)).await
}

pub enum TargetSpec {
    Ids(Vec<EntityId>),
    Where(Vec<(String, String, &'static str)>),
}

fn parse_ids(facts: &Value, res: &str, raw: &Value, bulk: i64, wire: IdWire) -> Result<Vec<EntityId>, Reject> {
    let raw = raw.as_array().ok_or(bad("ids는 배열"))?;
    if raw.is_empty() {
        return Err(bad("ids가 비었음"));
    }
    // 상한을 먼저 본다. 큰 배열의 중복 검사가 기한 밖 CPU 시간을 쓰지 않게 한다.
    if raw.len() as i64 > bulk {
        return rej("WIRE.BULK_LIMIT", format!("대상 {}개 > 상한 {bulk}", raw.len()));
    }
    let mut v = Vec::with_capacity(raw.len());
    let mut seen = std::collections::BTreeSet::new();
    for x in raw {
        let n = parse_entity_id(facts, res, x, wire)?;
        if !seen.insert(n) {
            return rej("WIRE.DUPLICATE_TARGET", format!("id {n} 중복"));
        }
        v.push(n);
    }
    Ok(v)
}

pub fn parse_target(facts: &Value, res: &str, ex: &Value, tg: &Value, wire: IdWire) -> Result<TargetSpec, Reject> {
    let rf = &facts["resources"][res];
    let bulk = ex["bulkMaxRows"].as_i64().unwrap_or(1);
    let forms: Vec<&str> = ex["target"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    let tg = tg.as_object().ok_or(bad("target 객체 필요"))?;
    keys(tg, &["ids", "where"], "target")?;
    match (tg.get("ids"), tg.get("where")) {
        (Some(ids), None) => {
            if !forms.contains(&"id") {
                return rej("WIRE.TARGET_NOT_ALLOWED", "id 대상은 계약에 없음");
            }
            Ok(TargetSpec::Ids(parse_ids(facts, res, ids, bulk, wire)?))
        }
        (None, Some(w)) => {
            if !forms.contains(&"where") {
                return rej("WIRE.TARGET_NOT_ALLOWED", "where 대상은 계약에 없음");
            }
            let allow = rf["exposeRead"]["filter"].as_array().cloned().unwrap_or_default();
            let mut v = vec![];
            for f in w.as_array().ok_or(bad("where는 배열"))? {
                let fo = f.as_object().ok_or(bad("where 항목은 객체"))?;
                keys(fo, &["field", "op", "value"], "where")?;
                let (field, op) = (fo.get("field").and_then(Value::as_str).unwrap_or(""), fo.get("op").and_then(Value::as_str).unwrap_or(""));
                // 쓰기 대상 조건도 읽기 filter 허용 목록을 따른다. 아니면 변경 개수로 숨은 값을 추론할 수 있다.
                if !allow.iter().any(|x| x == &json!(format!("{field}.{op}"))) || op != "eq" {
                    return rej("WIRE.FILTER_NOT_ALLOWED", format!("`{field}.{op}` 조건은 계약에 없음"));
                }
                // 같은 필드 eq를 반복하면 의미 없이 SQL만 커진다. 조건 수는 허용 목록 크기로 제한된다.
                if v.iter().any(|(c, _, _): &(String, String, &str)| Some(c) == column(facts, res, field).as_ref()) {
                    return rej("WIRE.DUPLICATE_FILTER", format!("`{field}.{op}` 조건 중복"));
                }
                let ty = rf["fields"][field]["ty"].as_str().unwrap_or("").trim_end_matches('?');
                // 읽기는 Ref 필터에 대상 행 정책을 함께 건다. 쓰기 대상 조건은 그 검사가 없어
                // 변경 결과로 안 보이는 대상 id를 확인할 수 있으므로 Ref 조건을 받지 않는다.
                if ty.starts_with("Ref<") {
                    return rej("WIRE.FILTER_NOT_ALLOWED", format!("`{field}.{op}`: 쓰기 대상 조건에는 참조 필드를 쓸 수 없음. ids 대상을 사용"));
                }
                let value = fo.get("value");
                spike_v2_read::scalar::require_equality_filter_value(field, ty, value.is_some())?;
                let value = value.unwrap_or(&Value::Null);
                let (val, cast) = if ty.starts_with("Id<") || ty.starts_with("Ref<") {
                    parse_typed_id(facts, ty, value, wire)?
                } else {
                    spike_v2_read::scalar::parse(facts, ty, value).map_err(|error| error.in_field(field))?
                };
                v.push((column(facts, res, field).unwrap(), val, cast));
            }
            Ok(TargetSpec::Where(v))
        }
        _ => Err(bad("target은 ids 또는 where 중 하나")),
    }
}

struct Judged {
    /// The time the decision was made with; later statements of the same write use it too.
    now: String,
    change: Vec<EntityId>,
    unchanged: Vec<EntityId>,
    scopes: Vec<Option<String>>,
}

/// 판정 SQL 하나와 그 바인드 값. `now`는 이 문장이 보는 시각이고 `locked`가 참이면 대상 행을 잠근다.
#[allow(clippy::too_many_arguments)]
fn judge_query(
    facts: &Value,
    res: &str,
    tr: &str,
    target: &TargetSpec,
    bulk: i64,
    scope: &Value,
    actor_id: Option<i64>,
    now: &str,
    locked: bool,
    target_access_allow: bool,
    knobs: &Knobs,
    input: Option<&ApplyInput>,
) -> Result<(String, Vec<Option<String>>), Reject> {
    let rf = &facts["resources"][res];
    let t = &rf["transitions"][tr];
    let mut cx = Ctx::new(facts, actor_id, now);
    cx.lock_reads = !knobs.skip_policy_lock;
    let env = Env { this: Some(("t".into(), res.to_string())), input: input_handles(&mut cx, input), ..Default::default() };
    let allow = cx.cond(&t["allow"], &env).map_err(internal)?;
    // Explicit `targetAccess allow` (keyed one-row delete only) lets the transition's own allow decide target visibility.
    let vis = if target_access_allow { allow.clone() } else { cx.cond(&rf["rowRead"], &env).map_err(internal)? };
    let from = cx.cond(&t["from"], &env).map_err(internal)?;
    let requires = refusal::columns(&mut cx, t, &env)?;
    let mut done = vec![];
    for (f, v) in t["to"].as_object().unwrap() {
        let col = column(facts, res, f).unwrap();
        if v.get("increment").is_some() || v.get("arith").is_some() {
            // 증감은 "이미 목표 상태"가 없다. sema가 repeat unchanged와 함께 쓰지 못하게 막는다.
            done.push("FALSE".into());
            continue;
        }
        // 시계는 상태가 아니다: now로 정하는 필드(updated_at)는 절대 같을 수 없어 반복을 알아볼 수 없게 만든다.
        if v.get("now").is_some() {
            continue;
        }
        let val = cx.value(v, &env).map_err(internal)?;
        done.push(format!("(t.{col} IS NOT DISTINCT FROM {val})"));
    }
    // 호출자 patch는 매번 실제 쓰기다. 멱등 재시도는 같은 key의 저장 결과를 재생한다.
    let done = if t.get("patch").is_some() || t["delete"] == true || done.is_empty() { "FALSE".into() } else { format!("({})", done.join(" AND ")) };
    let scope_sql = if scope.is_null() { "NULL::text".to_string() } else { format!("({})::text", cx.value(scope, &env).map_err(internal)?) };
    let lock = if !locked || knobs.skip_row_lock { "" } else { row_lock(facts, res, &[tr]) };
    let sel = match target {
        TargetSpec::Ids(ids) => {
            let p = cx.params.bind(Some(id_array(ids)), id_array_cast(facts, res));
            // 행 정책을 WHERE에 둬서 안 보이는 행은 잠그지도 기다리지도 않는다(R2B-11).
            format!(
                "SELECT t.id, {allow}, {from}, {done}, {scope_sql}{requires} FROM {} t WHERE t.id = ANY({p}) AND {vis} ORDER BY t.id{lock}",
                table(res)
            )
        }
        TargetSpec::Where(conds) => {
            let lim = cx.params.bind(Some((bulk + 1).to_string()), "bigint");
            // where 대상은 지금 바꿀 행(from 충족)만이다(R2B-04). 상한+1개까지만 잠근다.
            let mut w = vec![vis.clone(), allow.clone(), from.clone()];
            for (col, val, cast) in conds {
                let p = cx.params.bind(Some(val.clone()), cast);
                w.push(format!("(t.{col} = {p})"));
            }
            format!(
                "SELECT t.id, TRUE, {from}, {done}, {scope_sql}{requires} FROM {} t WHERE {} ORDER BY t.id LIMIT {lim}{lock}",
                table(res),
                w.join(" AND ")
            )
        }
    };
    let params = cx.params.values.clone();
    Ok((sel, params))
}

/// A fresh-clock rejudgment may remove candidates, but it must never admit
/// a row that the first locking query did not select. This includes explicit
/// targets that became visible and dynamic where targets that became eligible.
/// Both adapters use this fence before applying any business writes.
pub fn ensure_rejudged_targets_locked(locked: &[EntityId], refreshed: &[EntityId]) -> Result<(), Reject> {
    let locked_set: BTreeSet<_> = locked.iter().copied().collect();
    let refreshed_set: BTreeSet<_> = refreshed.iter().copied().collect();
    if locked_set.len() != locked.len() || refreshed_set.len() != refreshed.len() {
        return rej("WIRE.CONFLICT", "fresh-clock target set contains duplicate identities");
    }
    if refreshed_set.iter().any(|id| !locked_set.contains(id)) {
        return rej("WIRE.CONFLICT", "fresh-clock target set contains an unlocked row");
    }
    Ok(())
}

/// A selected or returned row count does not prove identity. Reject duplicate
/// or foreign identities before interpreting the outcome of a business action.
pub fn require_target_subset(expected: &[EntityId], selected: &[EntityId]) -> Result<(), Reject> {
    let wanted: BTreeSet<_> = expected.iter().copied().collect();
    let actual: BTreeSet<_> = selected.iter().copied().collect();
    if expected.len() != wanted.len() || selected.len() != actual.len() || !actual.is_subset(&wanted) {
        return rej("WIRE.CONFLICT", "unexpected or duplicate target identity");
    }
    Ok(())
}

/// An incomplete visible selection is not distinguishable from a missing row.
pub fn require_visible_targets(expected: &[EntityId], selected: &[EntityId]) -> Result<(), Reject> {
    require_target_subset(expected, selected)?;
    if expected.len() != selected.len() {
        return rej("WIRE.MISSING_TARGET", format!("대상 {}개를 찾을 수 없음", expected.len() - selected.len()));
    }
    Ok(())
}

/// A mutation must return the exact judged identities, not just their count.
pub fn require_mutated_targets(expected: &[EntityId], selected: &[EntityId]) -> Result<(), Reject> {
    require_target_subset(expected, selected)?;
    if expected.len() != selected.len() {
        return rej("WIRE.CONFLICT", "mutation did not return every judged identity");
    }
    Ok(())
}

#[cfg(test)]
mod rejudgment_lock_tests {
    use super::{ensure_rejudged_targets_locked, is_retryable, require_mutated_targets, require_visible_targets, EntityId};

    #[test]
    fn exact_target_identity_distinguishes_invisible_from_changed_or_duplicate() {
        let a = EntityId::Number(10);
        let b = EntityId::Number(11);
        let c = EntityId::Number(12);
        assert!(require_visible_targets(&[a, b], &[b, a]).is_ok());
        assert!(require_mutated_targets(&[a, b], &[b, a]).is_ok());
        assert_eq!(require_visible_targets(&[a, b], &[a]).unwrap_err().code, "WIRE.MISSING_TARGET");
        assert_eq!(require_mutated_targets(&[a, b], &[a]).unwrap_err().code, "WIRE.CONFLICT");
        for selected in [vec![a, a], vec![a, c], vec![a, b, c]] {
            assert_eq!(require_visible_targets(&[a, b], &selected).unwrap_err().code, "WIRE.CONFLICT");
            assert_eq!(require_mutated_targets(&[a, b], &selected).unwrap_err().code, "WIRE.CONFLICT");
        }
        assert!(require_visible_targets(&[a, a], &[a]).is_err());
    }

    #[test]
    fn fresh_clock_may_only_keep_or_remove_locked_rows() {
        let a = EntityId::Number(10);
        let b = EntityId::Number(11);
        let c = EntityId::Number(12);
        for refreshed in [vec![], vec![a], vec![b, a]] {
            assert!(ensure_rejudged_targets_locked(&[a, b], &refreshed).is_ok());
        }
        for (locked, refreshed) in [(vec![], vec![c]), (vec![a, b], vec![a, c]), (vec![a], vec![a, b])] {
            let error = ensure_rejudged_targets_locked(&locked, &refreshed).unwrap_err();
            assert_eq!(error.code, "WIRE.CONFLICT");
            assert!(!is_retryable(&error));
        }
    }
}

/// 대상 행을 잠그고 행 정책·allow·from·이미 목표 상태 여부, sameScope 값을 판정한다.
#[allow(clippy::too_many_arguments)]
async fn judge(
    tx: &Transaction<'_>,
    facts: &Value,
    res: &str,
    tr: &str,
    target: &TargetSpec,
    bulk: i64,
    scope: &Value,
    caller: &Caller,
    target_access_allow: bool,
    knobs: &Knobs,
    input: Option<&ApplyInput>,
) -> Result<Judged, Reject> {
    let t = &facts["resources"][res]["transitions"][tr];
    let (sel, params) = judge_query(facts, res, tr, target, bulk, scope, caller.actor_id, &caller.now, true, target_access_allow, knobs, input)?;
    let mut rows = typed_query(tx, sel.as_str(), &params).await.map_err(|e| db_err("대상 조회", e))?;
    if knobs.pause_after_lock_ms > 0 {
        tokio::time::sleep(Duration::from_millis(knobs.pause_after_lock_ms)).await;
    }
    // The clock was read before the idempotency and row lock waits (up to 2s). The rows are locked now, so decide again
    // with the current time; a deadline that passed during the wait must not be honoured by a stale `now`.
    let mut now_used = caller.now.clone();
    if knobs.fresh_now_after_lock {
        let clock = tx
            .query_one("SELECT clock_timestamp()::text, (clock_timestamp() - $1::text::timestamptz) > interval '250 milliseconds'", &[&caller.now])
            .await
            .map_err(|e| db_err("판정 시각", e))?;
        if clock.get::<_, bool>(1) {
            now_used = clock.get::<_, String>(0);
            let locked: Vec<EntityId> = rows.iter().map(|row| row.get(0)).collect();
            let (again, again_params) =
                judge_query(facts, res, tr, target, bulk, scope, caller.actor_id, &now_used, false, target_access_allow, knobs, input)?;
            let refreshed = typed_query(tx, again.as_str(), &again_params).await.map_err(|e| db_err("대상 재판정", e))?;
            let refreshed_ids: Vec<EntityId> = refreshed.iter().map(|row| row.get(0)).collect();
            ensure_rejudged_targets_locked(&locked, &refreshed_ids)?;
            rows = refreshed;
        }
    }
    let mut j = Judged { now: now_used, change: vec![], unchanged: vec![], scopes: vec![] };
    let mut seen = vec![];
    // BIZ-02: without `report: "all"` the first refusal returns at once, as always.
    let mut failures = report::Failures::new(input.and_then(|i| i.report));
    for r in &rows {
        let (id, a, f, d, sc): (EntityId, Option<bool>, Option<bool>, Option<bool>, Option<String>) =
            (r.get(0), r.get(1), r.get(2), r.get(3), r.get(4));
        if seen.contains(&id) || matches!(target, TargetSpec::Ids(ids) if !ids.contains(&id)) {
            return rej("WIRE.CONFLICT", "target judgment returned unexpected or duplicate identity");
        }
        seen.push(id);
        if a != Some(true) {
            failures.refuse(id, Reject { code: "WIRE.FORBIDDEN", msg: format!("{id}에 `{tr}` 권한 없음") })?;
            continue;
        }
        // 이미 목표 상태면 from보다 먼저 본다(R2B-10).
        if d == Some(true) && t["repeat"] == "unchanged" {
            j.unchanged.push(id);
        } else if f == Some(true) {
            // BIZ-03: only a caller who passed allow and from may learn which declared requirement failed.
            if let Some(refused) = refusal::first_refusal(facts, t, |i| r.get::<_, Option<bool>>(refusal::FIRST_COLUMN + i)) {
                failures.refuse(id, refused)?;
                continue;
            }
            j.change.push(id);
        } else {
            failures.refuse(id, Reject { code: "WIRE.INVALID_STATE", msg: format!("{id}는 `{tr}` 이전 상태가 아님") })?;
            continue;
        }
        j.scopes.push(sc);
    }
    let unanswered: Vec<EntityId> = match target {
        TargetSpec::Ids(ids) => ids.iter().filter(|x| !seen.contains(x)).copied().collect(),
        TargetSpec::Where(_) => vec![],
    };
    failures.finish(&unanswered, bulk)?;
    match target {
        TargetSpec::Ids(_) => {
            let missing = unanswered.len();
            if missing > 0 {
                // 없는 행과 안 보이는 행을 구분하지 않는다.
                return rej("WIRE.MISSING_TARGET", format!("대상 {missing}개를 찾을 수 없음"));
            }
        }
        TargetSpec::Where(_) if seen.len() as i64 > bulk => return rej("WIRE.BULK_LIMIT", format!("대상이 상한 {bulk}을 넘음")),
        _ => {}
    }
    // 같은 범위(예: 같은 동아리) 검사는 가시성·권한 판정 뒤에 한다. 권한 없는 호출자는 범위 일치 여부를 알 수 없다.
    if !scope.is_null() {
        let first = j.scopes.first().cloned().flatten();
        if first.is_none() || j.scopes.iter().any(|x| *x != first) {
            return rej("WIRE.NOT_SAME_SCOPE", "대상들이 같은 범위가 아님");
        }
    }
    j.change.sort();
    j.unchanged.sort();
    Ok(j)
}

#[allow(clippy::too_many_arguments)]
async fn update(
    tx: &Transaction<'_>,
    facts: &Value,
    res: &str,
    tr: &str,
    change: &[EntityId],
    caller: &Caller,
    knobs: &Knobs,
    input: Option<&ApplyInput>,
) -> Result<(), Reject> {
    if change.is_empty() {
        return Ok(());
    }
    let t = &facts["resources"][res]["transitions"][tr];
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
    let env = Env { this: Some(("t".into(), res.to_string())), input: input_handles(&mut cx, input), ..Default::default() };
    let mut from = cx.cond(&t["from"], &env).map_err(internal)?;
    if let Some(input) = input {
        for (field, src) in &input.expected {
            let col = column(facts, res, field).unwrap();
            let value = input_sql(&mut cx, res, field, src)?;
            from = format!("({from}) AND (t.{col} IS NOT DISTINCT FROM {value})");
        }
    }
    // Plaintext was validated before the transaction and rows were authorized by the judge;
    // seal encrypted cells now so the same statement stores frames instead of plaintext.
    let sealed_update = match &knobs.seal {
        Some(sealer) => sealed::sealed_plan_for_update(tx, facts, res, change, input, sealer.as_ref(), knobs.blind.as_deref()).await?,
        None => {
            sealed::refuse_unsealed_plaintext(facts, res, input.map(|i| i.values.as_slice()).unwrap_or_default())?;
            None
        }
    };
    let mut sets = vec![];
    let mut term_guards = vec![];
    let mut source_text_ranges = vec![];
    let mut literal_width_fields = std::collections::BTreeSet::<String>::new();
    let mut literal_width_values = vec![];
    for (f, v) in t["to"].as_object().unwrap() {
        let col = column(facts, res, f).unwrap();
        if let Some(delta) = v.get("increment") {
            let delta = delta.as_i64().ok_or_else(|| internal("증감 값".to_string()))?;
            let p = cx.params.bind(Some(delta.to_string()), "bigint");
            // 잠근 행의 현재 값에서 계산하므로 동시 증감이 서로를 덮어쓰지 않는다.
            sets.push(format!("{col} = t.{col} + {p}"));
            continue;
        }
        if let Some(arith) = v.get("arith") {
            // 항도 잠근 행(`t`)의 값이거나 검증한 input이다. 계산은 같은 UPDATE 문에서 한다(덮어쓰기 없음).
            let ty = facts["resources"][res]["fields"][f]["ty"].as_str().unwrap_or("");
            let (expr, steps) = arith_chain(&mut cx, arith, &env, &format!("t.{col}"), ty)?;
            sets.push(format!("{col} = {expr}"));
            // `this.g` 항은 다른 쓰기 경로가 음수·0을 넣었을 수 있다. 항은 항상 양수여야 하므로 어기면 BAD_VALUE로 전체 롤백한다.
            // RETURNING의 `t.g`는 갱신 뒤 값이라 문장 시작 스냅숏을 읽는 하위 질의로 갱신 전 값을 본다.
            for (step, _) in steps {
                if let Some(seg) = step["term"]["path"]["segs"][0].as_str() {
                    let g = column(facts, res, seg).unwrap();
                    term_guards.push(format!("(SELECT o.{g} FROM {} o WHERE o.id = t.id) <= 0", table(res)));
                }
            }
            continue;
        }
        let value = cx.value(v, &env).map_err(internal)?;
        if let Some(check) = source_text_range_violation(facts, res, f, v, &value)? {
            source_text_ranges.push(check);
        }
        sets.push(format!("{col} = {value}"));
    }
    if let Some(input) = input {
        for (field, src) in &input.values {
            let col = column(facts, res, field).unwrap();
            if let Some(case) = sealed::sealed_set_expr(&mut cx, facts, res, change, &sealed_update, field) {
                sets.push(format!("{col} = {case}"));
            } else {
                let value = input_sql(&mut cx, res, field, src)?;
                if matches!(src, Src::Lit(_, "text")) {
                    if let Some(check) = external_literal_text_width_violation(&mut cx, facts, res, field, &value)? {
                        source_text_ranges.push(check);
                        literal_width_fields.insert(field.clone());
                        // Keep the raw assignment row-bound. A direct parameter
                        // assignment can be coerced to varchar before the guard.
                        let alias = format!("aip_literal_{}", literal_width_values.len());
                        literal_width_values.push(format!("{value} AS {alias}"));
                        sets.push(format!("{col} = aip_literal_values.{alias}"));
                        continue;
                    }
                }
                sets.push(format!("{col} = {value}"));
            }
        }
    }
    sets.extend(sealed::sealed_index_sets(&mut cx, &sealed_update));
    // Check bounded Int results and ordinary copied Text against their declared domain.
    // Already validated request literals, DB-owned defaults and sealed cells keep their existing paths.
    let mut ranged = vec![];
    // The statement returns one flag for all checks, so the refusal names the fields it checked rather than the one that failed.
    let mut ranged_fields = literal_width_fields;
    for (f, v) in t["to"].as_object().unwrap() {
        // 정의는 대상·항을 non-null로 고정하지만 물리 컬럼이 사후에 nullable이 되면(외부 DB 채택, 스키마 드리프트) `NULL ± n`이 NULL로
        // 남고 `NOT BETWEEN`도 NULL이라 조용히 통과한다. 계산 결과가 NULL이면 BAD_VALUE로 전체를 롤백한다.
        if v.get("increment").is_some() || v.get("arith").is_some() {
            ranged.push(format!("t.{} IS NULL", column(facts, res, f).unwrap()));
            ranged_fields.insert(f.clone());
        }
        if let Some(check) = assignment_range_violation(facts, res, f, "t", v)? {
            ranged.push(check);
            ranged_fields.insert(f.clone());
        }
    }
    let ip = cx.params.bind(Some(id_array(change)), id_array_cast(facts, res));
    // UPDATE에도 from 조건을 다시 건다. 잠금이 없거나 우회돼도 이미 바뀐 행을 두 번 바꾸지 않는다.
    // 검사식이 NULL(판정 불가)이면 거절 쪽으로 읽는다. 위의 `IS NULL` 항이 주된 방어이고 이것은 NULL이 행 읽기에서 터지지 않게 하는 안전망이다.
    ranged.extend(term_guards);
    let out_of_range = if ranged.is_empty() { "FALSE".to_string() } else { format!("COALESCE(({}), TRUE)", ranged.join(" OR ")) };
    // The source rows have already been judged and locked. Evaluate the
    // uncoerced Text values within this same statement and exact predicate;
    // all writes (including audit) are suppressed on any invalid source.
    let (literal_projection, literal_from, literal_join_from, literal_join) = if literal_width_values.is_empty() {
        (String::new(), "", "", "")
    } else {
        (
            format!(", {}", literal_width_values.join(", ")),
            " FROM aip_copy_check aip_literal_values",
            ", aip_copy_check aip_literal_values",
            " AND t.id = aip_literal_values.id",
        )
    };
    let (source_cte, source_gate, source_invalid) = if source_text_ranges.is_empty() {
        (String::new(), "", "")
    } else {
        (
            format!(
                "aip_copy_check AS MATERIALIZED (SELECT t.id, COALESCE(({}), TRUE) AS invalid{literal_projection} FROM {} t WHERE t.id = ANY({ip}) AND {from}), ",
                source_text_ranges.join(" OR "),
                table(res)
            ),
            " AND NOT EXISTS (SELECT 1 FROM aip_copy_check WHERE invalid)",
            " UNION ALL SELECT id, TRUE FROM aip_copy_check WHERE invalid",
        )
    };
    let audit_table = AUDIT_TABLE.read().map_err(|_| internal("감사 테이블 잠금"))?.clone();
    let up = match audit_table {
        None if source_text_ranges.is_empty() => {
            format!("UPDATE {} t SET {} WHERE t.id = ANY({ip}) AND {from} RETURNING t.id, {out_of_range}", table(res), sets.join(", "))
        }
        None => format!(
            "WITH {source_cte}changed AS (UPDATE {} t SET {}{literal_from} WHERE t.id = ANY({ip}) AND {from}{source_gate}{literal_join} RETURNING t.id, {out_of_range} AS out_of_range) SELECT id, out_of_range FROM changed{source_invalid}",
            table(res),
            sets.join(", ")
        ),
        Some(audit) => {
            // Keep both aliases in RETURNING scope. The self-join reads the
            // old tuple; t is the updated tuple. Project only redacted JSON
            // into the audit CTE, never a raw encrypted cell.
            let snapshot = |alias: &str| {
                let pairs: Vec<String> = t["to"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .chain(input.into_iter().flat_map(|i| i.values.iter().map(|(f, _)| f)))
                    .map(|f| {
                        let col = column(facts, res, f).unwrap();
                        if facts["resources"][res]["fields"][f].get("encrypted").is_some() {
                            format!(
                                "'{f}', CASE WHEN {alias}.{col} IS NULL THEN 'null'::jsonb \
                                 ELSE jsonb_build_object(\
                                     '$encrypted', true, \
                                     'changed', (aip_p.{col} IS DISTINCT FROM t.{col}), \
                                     'keyVersion', NULLIF(split_part({alias}.{col}, ':', 4), '')::int\
                                 ) END"
                            )
                        } else {
                            format!("'{f}', to_jsonb({alias}.{col})")
                        }
                    })
                    .collect();
                // jsonb_build_object takes at most 100 arguments, so wide transitions are built in parts.
                let parts: Vec<String> = pairs.chunks(50).map(|chunk| format!("jsonb_build_object({})", chunk.join(", "))).collect();
                if parts.is_empty() { "'{}'::jsonb".to_string() } else { parts.join(" || ") }
            };
            let actor = cx.params.bind(caller.actor_id.map(|id| id.to_string()), "bigint");
            let via = cx.params.bind(Some(knobs.audit_via.unwrap_or("apply").to_string()), "text");
            let key = cx.params.bind(knobs.audit_key.clone(), "text");
            let resource = cx.params.bind(Some(res.to_string()), "text");
            let transition = cx.params.bind(Some(tr.to_string()), "text");
            let (acols, avals) = audit_columns(knobs.delegation.as_ref(), res, tr, |v, ty| cx.params.bind(v, ty));
            format!(
                "WITH {source_cte}changed AS (UPDATE {table} t SET {sets} FROM {table} aip_p{literal_join_from} \
                 WHERE t.id = aip_p.id AND t.id = ANY({ip}) AND {from}{source_gate}{literal_join} RETURNING t.id, {out_of_range} AS out_of_range, {before} AS before, {after} AS after), \
                 recorded AS (INSERT INTO {audit}(actor_id, via, request_key, resource, transition, target_id, before, after{acols}) \
                 SELECT {actor}, {via}, {key}, {resource}, {transition}, id, before, after{avals} FROM changed) \
                 SELECT id, out_of_range FROM changed{source_invalid}",
                table = table(res),
                sets = sets.join(", "),
                before = snapshot("aip_p"),
                after = snapshot("t"),
            )
        }
    };
    let params = cx.params.values.clone();
    let rows = typed_query(tx, up.as_str(), &params).await.map_err(|e| write_err("변경", e))?;
    // RETURNING은 갱신 뒤 값을 본다. 하나라도 범위를 벗어나면 전체 트랜잭션이 롤백된다.
    if rows.iter().any(|r| r.get::<_, bool>(1)) {
        return rej("WIRE.BAD_VALUE", format!("변경 결과가 필드 범위를 벗어나거나 NULL임(검사한 필드: {})", field_list(&ranged_fields)));
    }
    let returned = rows.iter().map(|r| r.get::<_, EntityId>(0)).collect::<Vec<_>>();
    require_mutated_targets(change, &returned)
}

// The delete uses the same validated input and audit context as the judge.
#[allow(clippy::too_many_arguments)]
async fn delete_rows(
    tx: &Transaction<'_>,
    facts: &Value,
    res: &str,
    tr: &str,
    change: &[EntityId],
    caller: &Caller,
    knobs: &Knobs,
    input: Option<&ApplyInput>,
) -> Result<(), Reject> {
    if change.is_empty() {
        return Ok(());
    }
    let t = &facts["resources"][res]["transitions"][tr];
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
    let env = Env { this: Some(("t".into(), res.to_string())), input: input_handles(&mut cx, input), ..Default::default() };
    let from = cx.cond(&t["from"], &env).map_err(internal)?;
    let ip = cx.params.bind(Some(id_array(change)), id_array_cast(facts, res));
    let audit_table = AUDIT_TABLE.read().map_err(|_| internal("감사 테이블 잠금"))?.clone();
    let del = match audit_table {
        None => format!("DELETE FROM {} t WHERE t.id = ANY({ip}) AND {from} RETURNING t.id", table(res)),
        Some(audit) => {
            let pairs: Vec<String> = facts["resources"][res]["fields"]
                .as_object()
                .unwrap()
                .keys()
                .map(|f| {
                    let col = column(facts, res, f).unwrap();
                    if facts["resources"][res]["fields"][f].get("encrypted").is_some() {
                        format!(
                            "'{f}', CASE WHEN t.{col} IS NULL THEN 'null'::jsonb \
                             ELSE jsonb_build_object(\
                                 '$encrypted', true, \
                                 'changed', true, \
                                 'keyVersion', NULLIF(split_part(t.{col}, ':', 4), '')::int\
                             ) END"
                        )
                    } else {
                        format!("'{f}', to_jsonb(t.{col})")
                    }
                })
                .collect();
            let parts: Vec<String> = pairs.chunks(50).map(|chunk| format!("jsonb_build_object({})", chunk.join(", "))).collect();
            let snapshot = if parts.is_empty() { "'{}'::jsonb".to_string() } else { parts.join(" || ") };
            let actor = cx.params.bind(caller.actor_id.map(|id| id.to_string()), "bigint");
            let via = cx.params.bind(Some(knobs.audit_via.unwrap_or("apply").to_string()), "text");
            let key = cx.params.bind(knobs.audit_key.clone(), "text");
            let resource = cx.params.bind(Some(res.to_string()), "text");
            let transition = cx.params.bind(Some(tr.to_string()), "text");
            let (acols, avals) = audit_columns(knobs.delegation.as_ref(), res, tr, |v, ty| cx.params.bind(v, ty));
            format!(
                "WITH deleted AS (DELETE FROM {table} t WHERE t.id = ANY({ip}) AND {from} RETURNING t.id, {snapshot} AS before), \
                 recorded AS (INSERT INTO {audit}(actor_id, via, request_key, resource, transition, target_id, before, after{acols}) \
                 SELECT {actor}, {via}, {key}, {resource}, {transition}, id, before, 'null'::jsonb{avals} FROM deleted) \
                 SELECT id FROM deleted",
                table = table(res),
            )
        }
    };
    let params = cx.params.values.clone();
    let rows = typed_query(tx, del.as_str(), &params).await.map_err(|e| write_err("삭제", e))?;
    let returned = rows.iter().map(|r| r.get::<_, EntityId>(0)).collect::<Vec<_>>();
    require_mutated_targets(change, &returned)
}

/// 연결이 끊기거나 응답을 읽을 수 없어 서버가 문장을 끝냈는지 알 수 없는 오류인지 가른다.
/// SQLSTATE가 있는 서버 오류는 문장 결과가 확정이라(제약 위반·직렬화 실패 등) 여기에 넣지 않는다.
/// tokio-postgres는 오류 종류를 공개하지 않아 `is_closed`와 표시 문구(Io·UnexpectedMessage·Parse)로 가른다.
/// 문구가 바뀌면 `unexpected_message_*`·`unparseable_*` 테스트가 먼저 깨진다.
/// Io는 연결 task에서만 나서 호출자의 COMMIT 호출에는 Closed로 보인다(RST 테스트로 확인). Io 문구 판정은 접속 단계의 실제 Io 오류로
/// 고정한다(`io_error_during_startup_is_a_connection_failure`).
pub fn connection_failed(e: &tokio_postgres::Error) -> bool {
    e.code().is_none()
        && (e.is_closed()
            || ["error communicating with the server", "unexpected message from server", "error parsing response from server"]
                .iter()
                .any(|prefix| e.to_string().starts_with(prefix)))
}

/// COMMIT을 보내기 전에 연결을 잃은 실패. 서버는 끊긴 연결의 열린 트랜잭션을 rollback하므로 아무것도 커밋되지 않았다.
/// 같은 키로 다시 보내도 안전하다.
pub fn lost_before_commit() -> Reject {
    Reject { code: "WIRE.DB_UNAVAILABLE", msg: "DB 연결을 잃음. 커밋되지 않았음".into() }
}

/// COMMIT 전 단계에서 쓰기 엔진이 오류 원본을 지우고 돌려준 거절이, 연결이 이미 닫힌 뒤의 것이라면 내부 오류가 아니라 연결 끊김이다.
pub fn before_commit_rejection(tx: &Transaction<'_>, reject: Reject) -> Reject {
    if reject.code == "WIRE.INTERNAL" && tx.client().is_closed() {
        lost_before_commit()
    } else {
        reject
    }
}

/// COMMIT 한 번의 실패를 보낸 시점 기준으로 나눈 것. 모든 COMMIT 경로가 이 분류를 같이 쓴다.
#[derive(Debug)]
pub enum CommitFailure {
    /// COMMIT이 나가지 못했다(이미 닫힌 연결). 서버는 열린 트랜잭션을 rollback하므로 커밋되지 않았고 다시 보내도 안전하다.
    NotSent,
    /// COMMIT을 보낸 뒤 연결이 끊기거나 응답을 해석할 수 없다. 서버가 커밋했는지 이 연결로는 알 수 없다.
    Unknown,
    /// 서버가 확정적으로 거절했다(제약 위반·직렬화 실패·교착 등). 호출 경로의 기존 분류를 따른다.
    Rejected(tokio_postgres::Error),
}

impl CommitFailure {
    pub fn into_reject(self) -> Reject {
        match self {
            CommitFailure::NotSent => lost_before_commit(),
            CommitFailure::Unknown => Reject { code: "WIRE.COMMIT_UNKNOWN", msg: "커밋 응답을 받지 못함. 상태 조회 필요".into() },
            CommitFailure::Rejected(e) => write_err("커밋", e),
        }
    }
}

/// COMMIT을 한 번 보내고 결과를 분류한다. `on_send`는 COMMIT을 실제로 보내기 직전에 한 번 불린다(결과 불명 표지를 올리는 자리).
/// 연결이 이미 닫혔으면 `on_send`를 부르지 않는다. 보냈다고 표시하면 커밋되지 않은 쓰기가 결과 불명으로 보고된다.
pub async fn send_commit(tx: Transaction<'_>, on_send: impl FnOnce()) -> Result<(), CommitFailure> {
    if tx.client().is_closed() {
        return Err(CommitFailure::NotSent);
    }
    on_send();
    match tx.commit().await {
        Ok(()) => Ok(()),
        // A server can send an asynchronous termination error while COMMIT is in flight.
        // Such SQLSTATEs do not prove that the COMMIT was rejected (unlike constraint violations).
        Err(e) if connection_failed(&e) || e.code().is_some_and(|code| matches!(code.code(), "57P01" | "57P02" | "08007" | "40003")) => {
            Err(CommitFailure::Unknown)
        }
        Err(e) => Err(CommitFailure::Rejected(e)),
    }
}

fn field_list(fields: &std::collections::BTreeSet<String>) -> String {
    fields.iter().map(|field| format!("`{field}`")).collect::<Vec<_>>().join(", ")
}

fn write_err(stage: &str, e: tokio_postgres::Error) -> Reject {
    match e.code().map(|c| c.code()) {
        Some("23505") => Reject { code: "WIRE.ALREADY_EXISTS", msg: format!("{stage}: 유일 제약 위반") },
        Some("23503") => Reject { code: "WIRE.REFERENCE_CONFLICT", msg: format!("{stage}: 참조 무결성 제약 위반. 전체 취소") },
        Some("23P01") => Reject { code: "WIRE.INVARIANT_VIOLATED", msg: format!("{stage}: 불변식 위반") },
        // 정의의 값 제약(길이·범위·필수)은 호출자 값 오류다. 내부 오류로 보고하지 않는다.
        Some("23514") => Reject { code: "WIRE.BAD_VALUE", msg: format!("{stage}: 값 제약 위반") },
        Some("23502") => {
            // The column is a name the definition gave the field (`<field>`, or `<field>_id` for a reference).
            let column = e.as_db_error().and_then(|d| d.column()).filter(|c| c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
            let which = column.map_or(String::new(), |column| format!(" (열 `{column}`)"));
            Reject { code: "WIRE.BAD_VALUE", msg: format!("{stage}: 필수 값 누락{which}") }
        }
        Some("22003") => Reject { code: "WIRE.BAD_VALUE", msg: format!("{stage}: 숫자 범위 초과") },
        Some("22012") => Reject { code: "WIRE.BAD_VALUE", msg: format!("{stage}: 0으로 나눌 수 없음") },
        // SEC-02: the tenant fence refused a row (foreign owner, owner change, reference into another tenant).
        Some("42501") if e.as_db_error().is_some_and(|d| d.message().contains("row-level security") || d.message().contains("aip tenant owner")) => {
            Reject { code: "WIRE.TENANT_FORBIDDEN", msg: format!("{stage}: tenant 경계 위반") }
        }
        _ => db_err(stage, e),
    }
}

struct EffectStart {
    eligible: Vec<Vec<EntityId>>,
    pre_rows_json: Option<String>,
}

/// Validate actual effect join pairs before DML in either adapter.
#[doc(hidden)]
pub fn effect_child_parents(
    pairs: &[(EntityId, EntityId)],
    parents: &[EntityId],
    max_rows: Option<i64>,
) -> Result<BTreeMap<EntityId, EntityId>, Reject> {
    let expected: BTreeSet<_> = parents.iter().copied().collect();
    let cap = max_rows.unwrap_or(parents.len() as i64);
    if pairs.len() as i64 > cap || expected.len() != parents.len() {
        return rej("WIRE.EFFECT_TARGET_MISSING", "선언한 전이 효과 범위를 처리할 수 없음");
    }
    let mut children = BTreeMap::new();
    let mut hits = Vec::new();
    for &(parent, child) in pairs {
        if !expected.contains(&parent) || children.insert(child, parent).is_some() {
            return rej("WIRE.EFFECT_TARGET_MISSING", "전이 효과에 중복 또는 예상하지 않은 대상이 있음");
        }
        hits.push(parent);
    }
    if max_rows.is_none() {
        hits.sort();
        if hits != expected.into_iter().collect::<Vec<_>>() {
            return rej("WIRE.EFFECT_TARGET_MISSING", "전이 효과는 대상 행마다 정확히 하나여야 함");
        }
    }
    Ok(children)
}

#[cfg(test)]
mod effect_pair_tests {
    use super::{effect_child_parents, EntityId};

    #[test]
    fn exact_effect_pairs_reject_ambiguous_or_missing_children() {
        let a = EntityId::Number(1);
        let b = EntityId::Number(2);
        let x = EntityId::Number(11);
        let y = EntityId::Number(12);
        assert_eq!(effect_child_parents(&[(a, x), (b, y)], &[a, b], None).unwrap().len(), 2);
        assert_eq!(effect_child_parents(&[(a, x), (a, y)], &[a], Some(2)).unwrap().len(), 2);
        assert!(effect_child_parents(&[], &[a], Some(2)).unwrap().is_empty());
        for (pairs, parents, max) in [
            (vec![(a, x), (b, x)], vec![a, b], None),
            (vec![(a, x), (b, x)], vec![a, b], Some(2)),
            (vec![(a, x)], vec![a, b], None),
            (vec![(a, x), (a, y)], vec![a, b], None),
            (vec![(b, x)], vec![a], Some(2)),
            (vec![(a, x), (a, y)], vec![a], Some(1)),
        ] {
            assert_eq!(effect_child_parents(&pairs, &parents, max).unwrap_err().code, "WIRE.EFFECT_TARGET_MISSING");
        }
    }
}

/// 서버가 정의한 전이 효과. 값은 바뀐 대상 행에서 계산한다(W2).
// Keep the pre-state guard mask and row snapshot with the transaction and transition context.
#[allow(clippy::too_many_arguments)]
async fn effects(
    tx: &Transaction<'_>,
    facts: &Value,
    res: &str,
    tr: &str,
    change: &[EntityId],
    start: &EffectStart,
    caller: &Caller,
    knobs: &Knobs,
    input: Option<&ApplyInput>,
) -> Result<(), Reject> {
    if change.is_empty() {
        return Ok(());
    }
    for (index, e) in facts["resources"][res]["transitions"][tr]["effects"].as_array().into_iter().flatten().enumerate() {
        let effect_change = start.eligible.get(index).ok_or_else(|| internal("전이 효과 조건 대상 누락"))?;
        if effect_change.is_empty() {
            continue;
        }
        let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
        let env = Env { this: Some(("t".into(), res.to_string())), input: input_handles(&mut cx, input), ..Default::default() };
        if let Some(target) = e["update"].as_str() {
            if knobs.seal.is_some() {
                sealed::reject_sealed_effect(facts, target, e["values"].as_object().unwrap())?;
            }
            // 대상 행마다 조건에 맞는 다른 행을 정확히 하나 바꾼다. 못 찾거나 여럿이면 전체 취소.
            let mut conds = vec![];
            for (f, v) in e["match"].as_object().unwrap() {
                conds.push(format!("u.{} = {}", column(facts, target, f).unwrap(), cx.value(v, &env).map_err(internal)?));
            }
            let use_pre_row = e.get("when").is_some();
            let value_env = if use_pre_row {
                Env { this: Some(("pre_t".into(), res.to_string())), input: env.input.clone(), ..Default::default() }
            } else {
                env.clone()
            };
            let mut sets = vec![];
            // Check existing bounded Int results and ordinary copied Text in the same statement.
            let mut ranged = vec![];
            let mut source_text_ranges = vec![];
            let mut ranged_fields = std::collections::BTreeSet::<String>::new();
            for (f, v) in e["values"].as_object().unwrap() {
                let col = column(facts, target, f).unwrap();
                if let Some(check) = assignment_range_violation(facts, target, f, "u", v)? {
                    ranged.push(check);
                    ranged_fields.insert(f.clone());
                }
                if let Some(arith) = v.get("arith") {
                    ranged_fields.insert(f.clone());
                    // 앞의 열은 효과 대상 행(`u`)의 현재 값이고 항의 `this`는 전이 대상 행이다.
                    // 대상이나 항이 실행 시 NULL이면(사후 nullable 컬럼) 결과가 NULL이라 전이와 같이 BAD_VALUE로 거절한다.
                    ranged.push(format!("u.{col} IS NULL"));
                    let ty = facts["resources"][target]["fields"][f]["ty"].as_str().unwrap_or("");
                    let (expr, steps) = arith_chain(&mut cx, arith, &value_env, &format!("u.{col}"), ty)?;
                    sets.push(format!("{col} = {expr}"));
                    // `this.g` 항은 양수여야 한다. FROM의 전이 행(`t` 또는 `pre_t`)은 이 문장이 바꾸지 않으므로 RETURNING에서 같은 식으로 본다.
                    for (step, term) in steps {
                        if step["term"].get("path").is_some() {
                            ranged.push(format!("({term}) <= 0"));
                        }
                    }
                    continue;
                }
                let value = cx.value(v, &value_env).map_err(internal)?;
                if let Some(check) = source_text_range_violation(facts, target, f, v, &value)? {
                    source_text_ranges.push(check);
                }
                sets.push(format!("{col} = {value}"));
            }
            let out_of_range = if ranged.is_empty() { "FALSE".to_string() } else { format!("COALESCE(({}), TRUE)", ranged.join(" OR ")) };
            let ip = cx.params.bind(Some(id_array(effect_change)), id_array_cast(facts, res));
            let max_rows = e
                .get("maxRows")
                .map(|value| value.as_i64().filter(|n| (1..=1000).contains(n)).ok_or_else(|| internal("many update 상한 오류")))
                .transpose()?;
            let cap = max_rows.unwrap_or(effect_change.len() as i64);
            // Lock child rows in a deterministic order and reject an ambiguous
            // join before the UPDATE can choose a source row for the assignment.
            let select = format!(
                "SELECT t.id, u.id FROM {} u JOIN {} t ON {} WHERE t.id = ANY({ip}) ORDER BY u.id, t.id LIMIT {} FOR UPDATE OF u",
                table(target),
                table(res),
                conds.join(" AND "),
                cap + 1
            );
            let rows = typed_query(tx, &select, &cx.params.values).await.map_err(|err| write_err("전이 효과", err))?;
            let pairs: Vec<(EntityId, EntityId)> = rows.iter().map(|row| (row.get(0), row.get(1))).collect();
            let children = effect_child_parents(&pairs, effect_change, max_rows)?;
            if children.is_empty() {
                continue;
            }
            // Pin the parent as well as the child. A later snapshot must not
            // bind the same child to a different parent even if it still matches.
            let exact: Vec<String> = children
                .iter()
                .map(|(child, parent)| {
                    let p = cx.params.bind(Some(parent.to_string()), id_kind(facts, res));
                    let c = cx.params.bind(Some(child.to_string()), id_kind(facts, target));
                    format!("({p}, {c})")
                })
                .collect();
            conds.push(format!("(t.id, u.id) IN ({})", exact.join(", ")));
            let from_source = if use_pre_row {
                let pre_rows = start.pre_rows_json.as_deref().ok_or_else(|| internal("전이 효과 사전 스냅샷 누락"))?;
                let snap = cx.params.bind(Some(pre_rows.to_string()), "jsonb");
                format!("{} t JOIN jsonb_populate_recordset(NULL::{}, {snap}) pre_t ON pre_t.id = t.id", table(res), table(res))
            } else {
                format!("{} t", table(res))
            };
            let conds = conds.join(" AND ");
            let sql = if source_text_ranges.is_empty() {
                format!(
                    "UPDATE {} u SET {} FROM {from_source} WHERE t.id = ANY({ip}) AND {conds} RETURNING t.id, u.id, {out_of_range}",
                    table(target),
                    sets.join(", ")
                )
            } else {
                // The same exact authorized, locked parent/child pairs and
                // optional pre-transition snapshot feed both the guard and DML.
                format!(
                    "WITH aip_copy_check AS MATERIALIZED (SELECT t.id AS parent_id, u.id AS child_id, COALESCE(({}), TRUE) AS invalid FROM {} u CROSS JOIN {from_source} WHERE t.id = ANY({ip}) AND {conds}), \
                     changed AS (UPDATE {} u SET {} FROM {from_source} WHERE t.id = ANY({ip}) AND {conds} AND NOT EXISTS (SELECT 1 FROM aip_copy_check WHERE invalid) RETURNING t.id, u.id, {out_of_range}) \
                     SELECT * FROM changed UNION ALL SELECT parent_id, child_id, TRUE FROM aip_copy_check WHERE invalid",
                    source_text_ranges.join(" OR "),
                    table(target),
                    table(target),
                    sets.join(", ")
                )
            };
            let params = cx.params.values.clone();
            let updated = typed_query(tx, sql.as_str(), &params).await.map_err(|e| write_err("전이 효과", e))?;
            // 하나라도 범위를 벗어나면 전체 트랜잭션이 롤백된다.
            if updated.iter().any(|r| r.get::<_, bool>(2)) {
                return rej(
                    "WIRE.BAD_VALUE",
                    format!("갱신 효과 결과가 필드 범위를 벗어나거나 NULL임(`{target}`에서 검사한 필드: {})", field_list(&ranged_fields)),
                );
            }
            let returned: Vec<(EntityId, EntityId)> = updated.iter().map(|row| (row.get(0), row.get(1))).collect();
            if effect_child_parents(&returned, effect_change, max_rows)? != children {
                return rej("WIRE.EFFECT_TARGET_MISSING", format!("`{target}` 갱신 대상이 잠근 대상과 다름"));
            }
            continue;
        }
        if let Some(target) = e["delete"].as_str() {
            let mut conds = vec![];
            for (f, v) in e["match"].as_object().unwrap() {
                conds.push(format!("u.{} = {}", column(facts, target, f).unwrap(), cx.value(v, &env).map_err(internal)?));
            }
            let ip = cx.params.bind(Some(id_array(effect_change)), id_array_cast(facts, res));
            let max_rows = e
                .get("maxRows")
                .map(|value| value.as_i64().filter(|n| (1..=1000).contains(n)).ok_or_else(|| internal("many delete 상한 오류")))
                .transpose()?;
            let limit = max_rows.unwrap_or(effect_change.len() as i64) + 1;
            let select = format!(
                "SELECT t.id, u.id FROM {} u JOIN {} t ON {} WHERE t.id = ANY({ip}) ORDER BY u.id LIMIT {limit} FOR UPDATE OF u",
                table(target),
                table(res),
                conds.join(" AND ")
            );
            let pairs = typed_query(tx, &select, &cx.params.values).await.map_err(|err| write_err("전이 효과", err))?;
            let pairs: Vec<(EntityId, EntityId)> = pairs.iter().map(|row| (row.get(0), row.get(1))).collect();
            let children: Vec<EntityId> = effect_child_parents(&pairs, effect_change, max_rows)?.into_keys().collect();
            if children.is_empty() {
                continue;
            }

            // Delete the exact locked child IDs. RETURNING supplies the full before snapshot used by the audit row,
            // so the audited rows and affected-row check share one database statement and transaction.
            let mut del_cx = Ctx::new(facts, caller.actor_id, &caller.now);
            let child_ids = del_cx.params.bind(Some(id_array(&children)), id_array_cast(facts, target));
            let audit_table = AUDIT_TABLE.read().map_err(|_| internal("감사 테이블 잠금"))?.clone();
            let rows = if let Some(audit) = audit_table {
                let pairs: Vec<String> = facts["resources"][target]["fields"]
                    .as_object()
                    .ok_or_else(|| internal("효과 대상 필드 누락"))?
                    .keys()
                    .map(|field| {
                        let key = field.replace('\'', "''");
                        let col = column(facts, target, field).ok_or_else(|| internal("효과 대상 열 누락"))?;
                        if facts["resources"][target]["fields"][field].get("encrypted").is_some() {
                            Ok(format!(
                                "'{key}', CASE WHEN u.{col} IS NULL THEN 'null'::jsonb \
                                 ELSE jsonb_build_object(\
                                     '$encrypted', true, \
                                     'changed', true, \
                                     'keyVersion', NULLIF(split_part(u.{col}, ':', 4), '')::int\
                                 ) END"
                            ))
                        } else {
                            Ok(format!("'{key}', to_jsonb(u.{col})"))
                        }
                    })
                    .collect::<Result<_, Reject>>()?;
                let chunks: Vec<String> = pairs.chunks(50).map(|chunk| format!("jsonb_build_object({})", chunk.join(", "))).collect();
                let snapshot = if chunks.is_empty() { "'{}'::jsonb".to_string() } else { chunks.join(" || ") };
                let actor = del_cx.params.bind(caller.actor_id.map(|id| id.to_string()), "bigint");
                let via = del_cx.params.bind(Some(knobs.audit_via.unwrap_or("apply").to_string()), "text");
                let key = del_cx.params.bind(knobs.audit_key.clone(), "text");
                let resource = del_cx.params.bind(Some(target.to_string()), "text");
                let transition = del_cx.params.bind(Some(format!("{tr}:delete")), "text");
                let (acols, avals) = audit_columns(knobs.delegation.as_ref(), res, tr, |v, ty| del_cx.params.bind(v, ty));
                let params = del_cx.params.values.clone();
                let audit_id = if id_kind(facts, target) == "uuid" { "id::text" } else { "id" };
                let sql = format!(
                    "WITH deleted AS (DELETE FROM {} u WHERE u.id = ANY({child_ids}) RETURNING u.id AS id, {snapshot} AS before), \
                     recorded AS (INSERT INTO {audit}(actor_id, via, request_key, resource, transition, target_id, before, after{acols}) \
                     SELECT {actor}, {via}, {key}, {resource}, {transition}, {audit_id}, before, 'null'::jsonb{avals} FROM deleted RETURNING target_id::text AS id_text) \
                     SELECT id_text FROM recorded",
                    table(target)
                );
                typed_query(tx, &sql, &params).await.map_err(|e| write_err("전이 효과 감사", e))?
            } else {
                let params = del_cx.params.values.clone();
                let sql = format!("DELETE FROM {} u WHERE u.id = ANY({child_ids}) RETURNING u.id::text", table(target));
                typed_query(tx, &sql, &params).await.map_err(|e| write_err("전이 효과 삭제", e))?
            };
            let mut got = Vec::with_capacity(rows.len());
            for row in rows {
                let text: String = row.get(0);
                let id = if id_kind(facts, target) == "uuid" {
                    parse_entity_id(facts, target, &json!(text), IdWire::DecimalString)?
                } else {
                    EntityId::Number(text.parse().map_err(|_| internal("삭제된 효과 ID가 정수가 아님"))?)
                };
                got.push(id);
            }
            got.sort();
            if got != children {
                return rej("WIRE.EFFECT_TARGET_MISSING", format!("`{target}` 삭제 대상이 대상 행마다 하나가 아님"));
            }
            continue;
        }
        let mut check_created_ranges = false;
        let sql = if let Some(target) = e["create"].as_str() {
            if knobs.seal.is_some() {
                sealed::reject_sealed_effect(facts, target, e["values"].as_object().unwrap())?;
            }
            let (mut cols, mut vals) = (vec![], vec![]);
            let mut ranged = vec![];
            let mut source_text_ranges = vec![];
            for (f, v) in e["values"].as_object().unwrap() {
                cols.push(column(facts, target, f).unwrap());
                create_effect_numeric_input(facts, target, f, v, input)?;
                let value = cx.value(v, &env).map_err(internal)?;
                if let Some(check) = source_text_range_violation(facts, target, f, v, &value)? {
                    source_text_ranges.push(check);
                }
                vals.push(value);
                if let Some(check) = assignment_range_violation(facts, target, f, "u", v)? {
                    ranged.push(check);
                }
            }
            let ip = cx.params.bind(Some(id_array(effect_change)), id_array_cast(facts, res));
            // Like direct create, an empty supplied field set uses a
            // zero-column SELECT. Omit the column list, not the source rows:
            // PostgreSQL then assigns defaults once per changed parent.
            let insert_cols = if cols.is_empty() { String::new() } else { format!(" ({})", cols.join(", ")) };
            if !source_text_ranges.is_empty() {
                check_created_ranges = true;
                format!(
                    "WITH aip_copy_check AS MATERIALIZED (SELECT COALESCE(({}), TRUE) AS invalid FROM {} t WHERE t.id = ANY({ip})), \
                     inserted AS (INSERT INTO {} AS u{insert_cols} SELECT {} FROM {} t WHERE t.id = ANY({ip}) AND NOT EXISTS (SELECT 1 FROM aip_copy_check WHERE invalid) RETURNING COALESCE(({}), TRUE) AS out_of_range) \
                     SELECT out_of_range FROM inserted UNION ALL SELECT TRUE FROM aip_copy_check WHERE invalid",
                    source_text_ranges.join(" OR "),
                    table(res),
                    table(target),
                    vals.join(", "),
                    table(res),
                    ranged.join(" OR ")
                )
            } else if ranged.is_empty() {
                format!("INSERT INTO {}{insert_cols} SELECT {} FROM {} t WHERE t.id = ANY({ip})", table(target), vals.join(", "), table(res))
            } else {
                check_created_ranges = true;
                format!(
                    "INSERT INTO {} AS u{insert_cols} SELECT {} FROM {} t WHERE t.id = ANY({ip}) RETURNING COALESCE(({}), TRUE)",
                    table(target),
                    vals.join(", "),
                    table(res),
                    ranged.join(" OR ")
                )
            }
        } else {
            let n = &e["notify"];
            let to = cx.value(&n["to"], &env).map_err(internal)?;
            let mixed = facts["resources"].as_object().unwrap().values().any(|r| r["idKind"] == "uuid");
            let to = if mixed { format!("({to})::text") } else { to };
            let source_id = if mixed { "t.id::text" } else { "t.id" };
            let topic = cx.params.bind(Some(n["topic"].as_str().unwrap().to_string()), "text");
            let src = cx.params.bind(Some(res.to_string()), "text");
            let ip = cx.params.bind(Some(id_array(effect_change)), id_array_cast(facts, res));
            // 알림은 같은 트랜잭션의 outbox 행이다. 승인이 rollback되면 알림 기록도 없다.
            format!(
                "INSERT INTO {}.aip_outbox (topic, recipient_id, source, source_id) SELECT {topic}, {to}, {src}, {source_id} FROM {} t WHERE t.id = ANY({ip})",
                sqlgen::schema(),
                table(res)
            )
        };
        let params = cx.params.values.clone();
        let rows = typed_query(tx, sql.as_str(), &params).await.map_err(|e| write_err("전이 효과", e))?;
        if check_created_ranges && rows.iter().any(|row| row.get::<_, bool>(0)) {
            return rej("WIRE.BAD_VALUE", "생성 효과 결과가 필드 범위를 벗어남");
        }
    }
    Ok(())
}

/// Resolve optional effect guards against each transition row while it still has its pre-transition state.
/// The judge already holds these rows (`row_lock`); this query also makes the guard read part of the same transaction.
/// BIZ-01: every effect kind may carry a guard, and it may read the transition's declared `input` (see `effect_guard.rs`).
#[allow(clippy::too_many_arguments)]
async fn effect_targets_at_transition_start(
    tx: &Transaction<'_>,
    facts: &Value,
    res: &str,
    tr: &str,
    change: &[EntityId],
    caller: &Caller,
    knobs: &Knobs,
    input: Option<&ApplyInput>,
) -> Result<EffectStart, Reject> {
    let effects = facts["resources"][res]["transitions"][tr]["effects"].as_array().into_iter().flatten();
    let mut eligible = Vec::new();
    let mut pre_rows_json = None;
    for effect in effects {
        let Some(condition) = effect.get("when") else {
            eligible.push(change.to_vec());
            continue;
        };
        // Only an update's guarded values read the pre-transition row snapshot.
        let want_rows = pre_rows_json.is_none() && effect["update"].is_string();
        let guarded = effect_guard::resolve(tx, facts, res, tr, change, condition, caller, knobs, input, want_rows).await?;
        if want_rows && !change.is_empty() {
            pre_rows_json = Some(format!("[{}]", guarded.pre_rows.join(",")));
        }
        eligible.push(guarded.eligible);
    }
    Ok(EffectStart { eligible, pre_rows_json })
}

/// 생성할 행의 값 출처. 호출자 리터럴(W0) 또는 서버가 읽은 대상 행의 경로(W1).
#[derive(Clone)]
pub enum Src {
    Lit(String, &'static str),
    Null,
    Item { res: String, id: EntityId, path: Value },
}

/// 호출자가 준 Ref 값은 호출자가 읽을 수 있는 행이어야 한다(창시자 결정 2026-10-13, 테넌트 격리 T2-A).
/// 그렇지 않으면 `allow`가 참조 행을 보지 않는 한 다른 테넌트의 행에 자기 행을 끼워 넣을 수 있다.
/// 예외는 actor 자기 행이다. actor resource에는 `rows read`가 없는 정의가 흔하고 `author = actor`가 정상 사용이다.
/// 안 보이는 행은 없는 행과 같은 MISSING_TARGET이라 존재 여부도 새지 않는다.
async fn ensure_refs_readable(
    tx: &Transaction<'_>,
    facts: &Value,
    target: &str,
    values: &[(String, Src)],
    caller: &Caller,
    knobs: &Knobs,
    reference_lock: impl Fn(&str, EntityId) -> &'static str,
) -> Result<(), Reject> {
    for (field, src) in values {
        let Src::Lit(id, _) = src else { continue };
        let ty = facts["resources"][target]["fields"][field.as_str()]["ty"].as_str().unwrap_or("");
        let Some(referenced) = ty.trim_end_matches('?').strip_prefix("Ref<").and_then(|t| t.strip_suffix('>')) else { continue };
        let id = parse_entity_id(facts, referenced, &json!(id), IdWire::DecimalString)?;
        if facts["actor"].as_str() == Some(referenced) && caller.actor_id.map(EntityId::Number) == Some(id) {
            continue;
        }
        if facts["actor"].as_str() == Some(referenced) && id_kind(facts, referenced) == "uuid" {
            if let Some(handle) = caller.actor_id {
                let lock = if knobs.skip_policy_lock { "" } else { " FOR SHARE OF i,t" };
                let sql = format!(
                    "SELECT 1 FROM {}.aip_actor_identities i JOIN {} t ON t.id=i.resource_id WHERE i.id=$1 AND i.resource_id=$2::text::uuid{lock}",
                    sqlgen::schema(),
                    table(referenced)
                );
                if tx.query_opt(&sql, &[&handle, &id.to_string()]).await.map_err(|e| write_err("UUID actor 참조 확인", e))?.is_some() {
                    continue;
                }
            }
        }
        let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
        cx.lock_reads = !knobs.skip_policy_lock;
        let env = Env { this: Some(("t".into(), referenced.to_string())), ..Default::default() };
        let vis = cx.cond(&facts["resources"][referenced]["rowRead"], &env).map_err(internal)?;
        let p = cx.params.bind(Some(id.to_string()), id_kind(facts, referenced));
        let reserved = reference_lock(referenced, id);
        // FK KEY SHARE does not protect a non-key column used by rowRead.
        // Preserve a stronger bundle reservation; unconditional visibility
        // needs no extra policy lock (the FK still protects existence).
        let lock = if !reserved.is_empty() {
            reserved
        } else if !knobs.skip_policy_lock && vis != "TRUE" {
            " FOR SHARE OF t"
        } else {
            ""
        };
        let sql = format!("SELECT 1 FROM {} t WHERE t.id = {p} AND {vis}{lock}", table(referenced));
        let params = cx.params.values.clone();
        if typed_query(tx, sql.as_str(), &params).await.map_err(|e| write_err("참조 행 확인", e))?.is_empty() {
            return rej("WIRE.MISSING_TARGET", format!("`{target}.{field}`가 가리키는 `{referenced}` 행을 찾을 수 없음"));
        }
    }
    Ok(())
}

/// expose create의 allow를 새 행에 대해 평가하며 한 행씩 넣는다. allow 거짓이면 FORBIDDEN.
enum CreateAttempt {
    Created(Option<EntityId>),
    Conflict,
}

/// SQL pieces that make an `INSERT ... RETURNING` also write the business audit row of the new row.
/// Empty when auditing is off or the resource has no `id` to name the row by.
#[derive(Default)]
struct CreateAudit {
    /// Extra RETURNING items (`, <after snapshot> AS aip_after`), starting with a comma.
    returning: String,
    /// The data-modifying CTE that records the row (` , recorded AS (...)`), starting with a comma.
    recorded: String,
}

/// Transition label of the audit row a create leaves. It is not a valid identifier, so it never collides with a declared transition.
pub const AUDIT_CREATE_TRANSITION: &str = "$create";

fn create_audit_clause(facts: &Value, target: &str, caller: &Caller, knobs: &Knobs, cx: &mut Ctx) -> Result<CreateAudit, Reject> {
    let Some(audit) = AUDIT_TABLE.read().map_err(|_| internal("감사 테이블 잠금"))?.clone() else {
        return Ok(CreateAudit::default());
    };
    if facts["resources"][target]["fields"].get("id").is_none() {
        return Ok(CreateAudit::default());
    }
    let pairs: Vec<String> = facts["resources"][target]["fields"]
        .as_object()
        .ok_or_else(|| internal("생성 대상 필드 누락"))?
        .keys()
        .map(|field| {
            let key = field.replace('\'', "''");
            let col = column(facts, target, field).ok_or_else(|| internal("생성 대상 열 누락"))?;
            // Same rule as update/delete: an encrypted cell is never copied into the audit row, only that it exists and under which key version.
            Ok(if facts["resources"][target]["fields"][field].get("encrypted").is_some() {
                format!(
                    "'{key}', CASE WHEN u.{col} IS NULL THEN 'null'::jsonb \
                     ELSE jsonb_build_object('$encrypted', true, 'changed', true, 'keyVersion', NULLIF(split_part(u.{col}, ':', 4), '')::int) END"
                )
            } else {
                format!("'{key}', to_jsonb(u.{col})")
            })
        })
        .collect::<Result<_, Reject>>()?;
    // jsonb_build_object takes at most 100 arguments, so wide resources are built in parts.
    let parts: Vec<String> = pairs.chunks(50).map(|chunk| format!("jsonb_build_object({})", chunk.join(", "))).collect();
    let snapshot = if parts.is_empty() { "'{}'::jsonb".to_string() } else { parts.join(" || ") };
    let actor = cx.params.bind(caller.actor_id.map(|id| id.to_string()), "bigint");
    let via = cx.params.bind(Some(knobs.audit_via.unwrap_or("apply").to_string()), "text");
    let key = cx.params.bind(knobs.audit_key.clone(), "text");
    let resource = cx.params.bind(Some(target.to_string()), "text");
    let transition = cx.params.bind(Some(AUDIT_CREATE_TRANSITION.to_string()), "text");
    let (acols, avals) = audit_columns(knobs.delegation.as_ref(), target, delegation::CREATE_OPERATION, |v, ty| cx.params.bind(v, ty));
    Ok(CreateAudit {
        returning: format!(", {snapshot} AS aip_after"),
        recorded: format!(
            ", recorded AS (INSERT INTO {audit}(actor_id, via, request_key, resource, transition, target_id, before, after{acols}) \
             SELECT {actor}, {via}, {key}, {resource}, {transition}, id, 'null'::jsonb, aip_after{avals} FROM inserted)"
        ),
    })
}

fn has_encrypted_field(facts: &Value, res: &str) -> bool {
    facts["resources"][res]["fields"].as_object().is_some_and(|fields| fields.values().any(|field| field.get("encrypted").is_some()))
}

/// Does the existing create policy actually render the omitted candidate id?
/// The conservative facts walker also flags `predicate(this)` when the named
/// predicate only reads ordinary fields. Render once with a private, quoted
/// alias that cannot be a real schema, resource, column, generated alias or
/// bound literal. Only the final SQL token is tested: this accounts for
/// predicate forwarding and unused arguments without a second policy language.
/// This probe has no DB I/O, uses no caller values, and its parameters are
/// discarded. The real authorization SQL is still built in its original order.
fn create_allow_reads_generated_identity(facts: &Value, target: &str, allow: &Value) -> Result<bool, Reject> {
    if !allow_reads_omitted(allow, &["id"]) {
        return Ok(false);
    }
    const ALIAS: &str = "\"AIP create candidate identity probe\"";
    let mut probe = Ctx::new(facts, None, "");
    let env = Env { this: Some((ALIAS.into(), target.into())), ..Default::default() };
    let policy = probe.cond(allow, &env).map_err(internal)?;
    let token = probe.qualified(ALIAS, "id");
    Ok(policy.match_indices(&token).any(|(offset, _)| {
        // SQL identifiers may continue with letters, digits, '_' or '$'.
        // In particular, candidate.identity is not a read of candidate.id.
        policy.as_bytes().get(offset + token.len()).is_none_or(|b| !b.is_ascii_alphanumeric() && !matches!(*b, b'_' | b'$'))
    }))
}

/// A server-chosen id for an authenticated row identity: the next value of the
/// table's own sequence, or a random uuid for a uuid-keyed resource.
async fn generated_row_id(tx: &Transaction<'_>, facts: &Value, target: &str) -> Result<Src, Reject> {
    let cast = id_kind(facts, target);
    if facts["resources"][target]["idKind"] == "uuid" {
        return Ok(Src::Lit(aip_execution::encryption_boundary::new_row_uuid(), cast));
    }
    let sql = format!("SELECT nextval(pg_get_serial_sequence('{}', 'id'))::text", table(target));
    let row = tx.query_one(sql.as_str(), &[]).await.map_err(|e| write_err("행 id 할당", e))?;
    Ok(Src::Lit(row.get::<_, String>(0), cast))
}

#[allow(clippy::too_many_arguments)] // Preserve both source provenance and caller's lock policy.
async fn create_row(
    tx: &Transaction<'_>,
    facts: &Value,
    target: &str,
    values: &[(String, Src)],
    caller: &Caller,
    knobs: &Knobs,
    reference_lock: impl Fn(&str, EntityId) -> &'static str,
    is_request_literal: impl Fn(&str) -> bool,
) -> Result<Option<EntityId>, Reject> {
    match create_row_with_conflict(tx, facts, target, values, caller, knobs, None, reference_lock, is_request_literal).await? {
        CreateAttempt::Created(id) => Ok(id),
        CreateAttempt::Conflict => Err(internal("unexpected create conflict")),
    }
}

#[allow(clippy::too_many_arguments)] // Preserve the caller's existing reference-lock reservation.
async fn create_row_with_conflict(
    tx: &Transaction<'_>,
    facts: &Value,
    target: &str,
    values: &[(String, Src)],
    caller: &Caller,
    knobs: &Knobs,
    conflict_key: Option<&[&str]>,
    reference_lock: impl Fn(&str, EntityId) -> &'static str,
    is_request_literal: impl Fn(&str) -> bool,
) -> Result<CreateAttempt, Reject> {
    delegation::gate(tx, knobs.delegation.as_ref(), target, delegation::CREATE_OPERATION).await?;
    // A bound delegated create requires the already supplied literal owner.
    // Server defaults must not turn an omitted owner into that input.
    delegation::require_owned_values_from(tx, knobs.delegation.as_ref(), target, values, is_request_literal).await?;
    // Server-owned field defaults fill every omitted field before `allow` sees the candidate row (DEFAULT-01).
    let with_defaults = defaults::fill(tx, facts, target, values, caller).await?;
    consent_gate::gate(tx, caller.actor_id, knobs.delegation.is_some(), target, delegation::CREATE_OPERATION).await?;
    // The operation and its request-literal owner/consent gates must precede
    // observable reference authorization on every create ingress. Defaults
    // remain server-owned values, not caller-supplied reference literals.
    ensure_refs_readable(tx, facts, target, values, caller, knobs, reference_lock).await?;
    let values = with_defaults.as_deref().unwrap_or(values);
    let ec = &facts["resources"][target]["exposeCreate"];
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
    cx.lock_reads = !knobs.skip_policy_lock;
    // References were checked readable and values were validated before this insert; seal
    // encrypted cells now so the candidate row carries frames instead of plaintext.
    let id_omitted = !values.iter().any(|(f, _)| f == "id");
    let sealed_identity = id_omitted && knobs.seal.is_some() && knobs.generate_ids && has_encrypted_field(facts, target);
    let resource = &facts["resources"][target];
    let own_id = format!("Id<{target}>");
    // For a managed generated identity read by the existing new-row policy,
    // reserve the very id that will be inserted before evaluating that policy.
    // A refused numeric create may consume a sequence value, as ordinary
    // database rollback does; no row or authorization decision is committed.
    // Supplied/shared/external identities and the existing fenced encryption
    // generation path retain their previous behavior.
    let policy_identity = id_omitted
        && !sealed_identity
        && facts["externalStorage"].is_null()
        && resource["sharedPrimaryKey"].is_null()
        && resource["fields"]["id"]["ty"].as_str() == Some(own_id.as_str())
        && resource["fields"]["id"]["databaseDefault"] != true
        && create_allow_reads_generated_identity(facts, target, &ec["allow"])?
        && !has_encrypted_field(facts, target);
    let generated;
    let values = if sealed_identity || policy_identity {
        generated = [values, &[("id".to_string(), generated_row_id(tx, facts, target).await?)]].concat();
        generated.as_slice()
    } else {
        values
    };
    let sealed_create = match &knobs.seal {
        Some(sealer) => sealed::sealed_plan_for_create(tx, facts, target, values, sealer.as_ref(), knobs.blind.as_deref()).await?,
        None => {
            sealed::refuse_unsealed_plaintext(facts, target, values)?;
            None
        }
    };
    let (mut cols, mut exprs) = (vec![], vec![]);
    let mut from = String::new();
    if let Some(plan) = &sealed_create {
        for (col, tag) in &plan.index {
            exprs.push(format!("{} AS {col}", cx.params.bind(Some(tag.clone()), "text")));
            cols.push(col.clone());
        }
    }
    for (f, src) in values {
        let col = column(facts, target, f).unwrap();
        if let Some(frame) = sealed_create.as_ref().and_then(|plan| plan.frames.get(f)) {
            exprs.push(format!("{} AS {col}", cx.params.bind(Some(frame.clone()), "text")));
            cols.push(col);
            continue;
        }
        let e = match src {
            Src::Lit(v, cast) => cx.params.bind(Some(v.clone()), cast),
            Src::Null => format!("(NULL::{}).{col}", table(target)),
            Src::Item { res, id, path } => {
                if from.is_empty() {
                    let p = cx.params.bind(Some(id.to_string()), id_kind(facts, res));
                    from = format!(" FROM {} s WHERE s.id = {p}", table(res));
                }
                let env = Env { this: Some(("s".into(), res.clone())), ..Default::default() };
                cx.value(path, &env).map_err(internal)?
            }
        };
        exprs.push(format!("{e} AS {col}"));
        cols.push(col);
    }
    // 생략 필드도 allow가 볼 후보 행에 있어야 한다. 테이블 행 타입이 각 NULL의 SQL 타입을 결정한다.
    let mut omitted = Vec::new();
    for (field, _) in facts["resources"][target]["fields"].as_object().unwrap() {
        if field != "id" && !values.iter().any(|(provided, _)| provided == field) {
            let col = column(facts, target, field).unwrap();
            exprs.push(format!("(NULL::{}).{col} AS {col}", table(target)));
            omitted.push(field.as_str());
        }
    }
    if exprs.is_empty() {
        exprs.push("1".into());
    }
    let venv = Env { this: Some(("v".into(), target.to_string())), ..Default::default() };
    let external = !facts["externalStorage"].is_null();
    // 외부 저장소는 DB 기본값이 INSERT 뒤에 채워져서, allow가 생략한 기본값 필드를 읽으면 INSERT 뒤에야 판정할 수 있다. 그 필드를
    // 읽지 않는 allow는 후보 행으로 INSERT 전에 판정한다. 아니면 권한이 없는 호출자가 유일 제약 충돌(ALREADY_EXISTS)과 거절(FORBIDDEN)의
    // 차이로 호출자가 읽을 수 없는 행의 값을 확인할 수 있다. 읽는 경우에도 그 필드를 읽지 않는 최상위 AND 항은 INSERT 전에 판정하고
    // (그 항을 못 채우면 allow 전체가 거짓이다), 전체 allow는 INSERT 뒤에 다시 판정한다.
    let allow = if external && allow_reads_omitted(&ec["allow"], &omitted) {
        let pre = allow_terms_not_reading_omitted(&ec["allow"], &omitted);
        cx.cond(&pre, &venv).map_err(internal)?
    } else {
        cx.cond(&ec["allow"], &venv).map_err(internal)?
    };
    let insert_cols = if cols.is_empty() { String::new() } else { format!(" ({})", cols.join(", ")) };
    // 비공개 관계 테이블은 `id` 열이 없을 수 있다. 그런 행은 id를 돌려줄 수 없다.
    let has_id = facts["resources"][target]["fields"].get("id").is_some();
    let returning = if has_id { "id" } else { "1" };
    let overriding = if cols.contains(&"id".to_string()) { " OVERRIDING SYSTEM VALUE" } else { "" };
    if let Some(key) = conflict_key {
        if external || !has_id || key.is_empty() {
            return rej("WIRE.ADAPTER_UNSUPPORTED", "conflict insertion requires a managed resource with id");
        }
        let conflict_cols = key
            .iter()
            .map(|field| column(facts, target, field).ok_or_else(|| internal("conflict column missing")))
            .collect::<Result<Vec<_>, _>>()?
            .join(", ");
        let projection = cols.iter().map(|c| format!("v.{c}")).collect::<Vec<_>>().join(", ");
        // Preserve candidate authorization before unique-key arbitration. A missing
        // inserted row is a conflict only when the authorized candidate existed.
        let audit = create_audit_clause(facts, target, caller, knobs, &mut cx)?;
        let sql = format!(
            "WITH candidate AS MATERIALIZED (SELECT {projection} FROM (SELECT {}{from}) v WHERE {allow}), \
             inserted AS (INSERT INTO {} AS u{insert_cols}{overriding} SELECT {projection} FROM candidate v WHERE TRUE \
             ON CONFLICT ({conflict_cols}) DO NOTHING RETURNING u.id{}){} \
             SELECT (SELECT id FROM inserted), EXISTS (SELECT 1 FROM candidate)",
            exprs.join(", "),
            table(target),
            audit.returning,
            audit.recorded,
        );
        let rows = typed_query(tx, &sql, &cx.params.values).await.map_err(|e| write_err("conflict create", e))?;
        let row = rows.first().ok_or_else(|| internal("conflict create result missing"))?;
        if !row.get::<_, bool>(1) {
            return rej("WIRE.FORBIDDEN", format!("`{target}` 생성 권한 없음"));
        }
        return Ok(match row.get::<_, Option<EntityId>>(0) {
            Some(id) => CreateAttempt::Created(Some(id)),
            None => CreateAttempt::Conflict,
        });
    }
    let copy_ranges = values
        .iter()
        .filter_map(|(field, value)| match value {
            Src::Item { path, .. }
                if facts["resources"][target]["fields"][field].get("encrypted").is_none()
                    && facts["resources"][target]["fieldRead"][field].is_null() =>
            {
                Some(assignment_range_violation(facts, target, field, "u", path))
            }
            _ => None,
        })
        .collect::<Result<Vec<_>, Reject>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    // Check raw source text before coercion; keep all earlier dynamic checks.
    let mut source_text_ranges = values
        .iter()
        .filter_map(|(field, value)| match value {
            Src::Item { path, .. } => Some(
                column(facts, target, field)
                    .ok_or_else(|| internal("Text copy source column missing"))
                    .and_then(|column| source_text_range_violation(facts, target, field, path, &format!("v.{column}"))),
            ),
            _ => None,
        })
        .collect::<Result<Vec<_>, Reject>>()?
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    let mut literal_width_guard = false;
    for (field, value) in values {
        if matches!(value, Src::Lit(_, "text")) {
            let col = column(facts, target, field).ok_or_else(|| internal("Text literal source column missing"))?;
            if let Some(check) = external_literal_text_width_violation(&mut cx, facts, target, field, &format!("v.{col}"))? {
                source_text_ranges.push(check);
                literal_width_guard = true;
            }
        }
    }
    // The raw candidate flag is returned in the same shape as copied range
    // flags. Literal-only checks do not manufacture a false result-range
    // violation, and existing non-guarded inserts keep their original SQL.
    let (insert_alias, copy_returning, copy_projection) = if copy_ranges.is_empty() {
        if source_text_ranges.is_empty() {
            ("", String::new(), "")
        } else {
            (" AS u", ", FALSE AS aip_copy_range_violation".to_string(), ", aip_copy_range_violation")
        }
    } else {
        (" AS u", format!(", COALESCE(({}), TRUE) AS aip_copy_range_violation", copy_ranges.join(" OR ")), ", aip_copy_range_violation")
    };
    let audit = if has_id { create_audit_clause(facts, target, caller, knobs, &mut cx)? } else { CreateAudit::default() };
    let sql = if !source_text_ranges.is_empty() {
        // The materialized candidate retains the raw logical Text value
        // before PostgreSQL coerces it to a physical varchar column.
        // Managed allow is final. For external storage only a provably
        // row-independent allow is final before insertion; otherwise retain
        // the existing persisted-row authorization before judging this flag.
        let reject_early = !external || (has_id && row_independent_copy_allow(facts, &ec["allow"]));
        let gate = if reject_early { " WHERE NOT v.aip_source_invalid" } else { "" };
        let projection = cols.iter().map(|c| format!("v.{c}")).collect::<Vec<_>>().join(", ");
        let candidate = format!(
            "aip_copy_candidate AS MATERIALIZED (SELECT {projection}, COALESCE(({}), TRUE) AS aip_source_invalid FROM (SELECT {}{from}) v WHERE {allow})",
            source_text_ranges.join(" OR "),
            exprs.join(", ")
        );
        let inserted = if audit.recorded.is_empty() {
            format!(
                "INSERT INTO {}{insert_alias}{insert_cols}{overriding} SELECT {projection} FROM aip_copy_candidate v{gate} RETURNING {returning} AS id{copy_returning}",
                table(target)
            )
        } else {
            format!(
                "INSERT INTO {}{insert_alias}{insert_cols}{overriding} SELECT {projection} FROM aip_copy_candidate v{gate} RETURNING u.id{}{copy_returning}",
                table(target),
                audit.returning
            )
        };
        let rejected = if reject_early {
            let cast = if has_id { id_kind(facts, target) } else { "integer" };
            format!(" UNION ALL SELECT NULL::{cast}, TRUE, TRUE FROM aip_copy_candidate WHERE aip_source_invalid")
        } else {
            String::new()
        };
        format!(
            "WITH {candidate}, inserted AS ({inserted}){} SELECT id, (aip_copy_range_violation OR (SELECT aip_source_invalid FROM aip_copy_candidate)), FALSE FROM inserted{rejected}",
            audit.recorded
        )
    } else if audit.recorded.is_empty() {
        format!(
            "INSERT INTO {}{insert_alias}{insert_cols}{overriding} SELECT {} FROM (SELECT {}{from}) v WHERE {allow} RETURNING {returning}{copy_returning}",
            table(target),
            cols.iter().map(|c| format!("v.{c}")).collect::<Vec<_>>().join(", "),
            exprs.join(", ")
        )
    } else {
        // The audit row is written by the same statement as the new row: a rejected or rolled back create leaves neither.
        format!(
            "WITH inserted AS (INSERT INTO {} AS u{insert_cols}{overriding} SELECT {} FROM (SELECT {}{from}) v WHERE {allow} RETURNING u.id{}{copy_returning}){} \
             SELECT id{copy_projection} FROM inserted",
            table(target),
            cols.iter().map(|c| format!("v.{c}")).collect::<Vec<_>>().join(", "),
            exprs.join(", "),
            audit.returning,
            audit.recorded,
        )
    };
    let params = cx.params.values.clone();
    let rows = typed_query(tx, sql.as_str(), &params).await.map_err(|e| write_err("생성", e))?;
    if rows.len() != 1 {
        return rej("WIRE.FORBIDDEN", format!("`{target}` 생성 권한 없음"));
    }
    if !source_text_ranges.is_empty() && rows[0].get::<_, bool>(2) {
        // Only the final managed/row-independent allow can produce this
        // synthetic rejection row; no insert or audit took place.
        let message = if literal_width_guard {
            "생성 값이 저장 가능한 필드 범위를 벗어남"
        } else {
            "복사한 생성 값이 선언된 필드 범위를 벗어남"
        };
        return rej("WIRE.BAD_VALUE", message);
    }
    let id = has_id.then(|| rows[0].get::<_, EntityId>(0));
    if external {
        let id = id.ok_or_else(|| bad("외부 create에는 단일 기본키 필요"))?;
        let mut policy = Ctx::new(facts, caller.actor_id, &caller.now);
        policy.lock_reads = !knobs.skip_policy_lock;
        let env = Env { this: Some(("t".into(), target.into())), ..Default::default() };
        let allow = policy.cond(&ec["allow"], &env).map_err(internal)?;
        let p = policy.params.bind(Some(id.to_string()), id_kind(facts, target));
        let sql = format!("SELECT 1 FROM {} t WHERE t.id={p} AND {allow}", table(target));
        if typed_query(tx, &sql, &policy.params.values).await.map_err(|e| write_err("생성 후 인가", e))?.is_empty() {
            return rej("WIRE.FORBIDDEN", "DB 기본값 적용 후 생성 권한 없음");
        }
    }
    // Keep both existing create authorization decisions ahead of the result
    // range verdict; a failed domain check rolls back the row and any audit.
    if (!copy_ranges.is_empty() || !source_text_ranges.is_empty()) && rows[0].get::<_, bool>(1) {
        let message = if literal_width_guard {
            "생성 값이 저장 가능한 필드 범위를 벗어남"
        } else {
            "복사한 생성 값이 선언된 필드 범위를 벗어남"
        };
        return rej("WIRE.BAD_VALUE", message);
    }
    Ok(CreateAttempt::Created(id))
}

/// allow의 최상위 AND 항 가운데 `omitted` 필드를 읽지 않는 것만 모은 조건. 그런 항이 없으면 항상 참이다.
/// OR·NOT 안의 항은 쪼개지 않는다(한 항이 거짓이어도 전체가 거짓이라고 말할 수 있는 것은 AND 항뿐이다).
fn allow_terms_not_reading_omitted(allow: &Value, omitted: &[&str]) -> Value {
    fn collect<'a>(v: &'a Value, out: &mut Vec<&'a Value>) {
        match v.get("and").and_then(Value::as_array) {
            Some(items) => items.iter().for_each(|x| collect(x, out)),
            None => out.push(v),
        }
    }
    let mut terms = vec![];
    collect(allow, &mut terms);
    let mut kept: Vec<Value> = terms.into_iter().filter(|t| !allow_reads_omitted(t, omitted)).cloned().collect();
    match kept.len() {
        0 => json!({ "lit": true }),
        1 => kept.remove(0),
        _ => json!({ "and": kept }),
    }
}

/// allow(facts)가 `omitted` 필드(생략한 필드)를 읽는지. `this` 전체를 술어에 넘기면 본문을 보지 않고 읽는 것으로 본다.
/// exists 안쪽의 `this`는 안쪽 행이라 새 행의 필드가 아니다.
pub fn allow_reads_omitted(v: &Value, omitted: &[&str]) -> bool {
    if omitted.is_empty() {
        return false;
    }
    match v {
        Value::Object(o) => {
            if o.contains_key("exists") {
                return false;
            }
            if let Some(p) = o.get("path") {
                return p["root"] == "this"
                    && match p["segs"].as_array().and_then(|s| s.first()).and_then(Value::as_str) {
                        Some(first) => omitted.contains(&first),
                        None => true,
                    };
            }
            o.values().any(|x| allow_reads_omitted(x, omitted))
        }
        Value::Array(a) => a.iter().any(|x| allow_reads_omitted(x, omitted)),
        _ => false,
    }
}

/// 이 트랜잭션이 `res` 테이블을 바꿨는지 판정한다. `xmin = pg_current_xact_id()`는 인덱스가 없어 전체 스캔이므로(O-25),
/// 먼저 트랜잭션 로컬 통계(`pg_stat_xact_all_tables`)로 변경이 전혀 없는 테이블을 스캔 없이 걸러낸다.
/// 통계는 savepoint에서 롤백된 쓰기도 세므로 "변경 없음"을 단정할 때만 믿고, 변경이 있어 보이면 기존 xmin 검사로 확정한다.
/// `track_counts`가 꺼져 있으면 통계가 쌓이지 않으므로 걸러내지 않는다(검사 누락은 fail-open).
async fn changed_in_transaction(tx: &Transaction<'_>, res: &str) -> Result<bool, tokio_postgres::Error> {
    let table = table(res);
    let touched: bool = tx
        .query_one(
            format!(
                "SELECT current_setting('track_counts') <> 'on' OR coalesce((SELECT n_tup_ins + n_tup_upd + n_tup_del > 0 FROM pg_stat_xact_all_tables WHERE relid = '{table}'::regclass), true)"
            )
            .as_str(),
            &[],
        )
        .await?
        .get(0);
    if !touched {
        return Ok(false);
    }
    Ok(tx.query_one(format!("SELECT EXISTS (SELECT 1 FROM {table} WHERE xmin = pg_current_xact_id()::xid)").as_str(), &[]).await?.get(0))
}

/// `check`는 기존처럼 변경 행의 사후조건이고, locked count는 별도 잠금으로 직렬화한 그룹 제약이다.
/// 일반 `check`의 교차 트랜잭션 근거 행은 잠기지 않는다(R3-03). savepoint 안에서 쓴 행은 변경 검사에서 빠진다.
async fn run_checks(tx: &Transaction<'_>, facts: &Value, caller: &Caller, knobs: &Knobs) -> Result<(), Reject> {
    let limited: Vec<(&str, &Value)> = facts["resources"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(_, rf)| rf["invariants"].as_object().is_some_and(|invs| invs.values().any(|inv| inv["enforcement"]["kind"] == "lockedCountCheck")))
        .map(|(res, rf)| (res.as_str(), rf))
        .collect();

    if !limited.is_empty() {
        let isolation: String = tx.query_one("SELECT current_setting('transaction_isolation')", &[]).await.map_err(internal)?.get(0);
        // SERIALIZABLE도 직렬성을 보장하므로 허용한다(O-26). 충돌은 40001로 드러나고 서버가 재시도한다.
        if isolation != "read committed" && isolation != "serializable" {
            return rej("WIRE.UNSUPPORTED_ISOLATION", "정원 제약 쓰기는 READ COMMITTED 또는 SERIALIZABLE 트랜잭션이 필요함");
        }
    }

    // 모든 변경 resource를 먼저 잠가 bundle/extension 안에서도 잠금 순서를 고정한다.
    // 실제 정원 집계는 잠금 획득 뒤 별도 SQL에서 실행해 앞선 writer의 커밋을 관찰한다.
    let mut touched = Vec::new();
    for (res, _) in &limited {
        if changed_in_transaction(tx, res).await.map_err(|e| db_err("정원 변경 확인", e))? {
            let lock = format!("aip.capacity:{}:{res}", sqlgen::schema());
            tx.query_one("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", &[&lock]).await.map_err(|e| db_err("정원 잠금", e))?;
            touched.push(*res);
        }
    }

    for res in touched {
        let rf = &facts["resources"][res];
        for (name, inv) in rf["invariants"].as_object().unwrap() {
            let enf = &inv["enforcement"];
            if enf["kind"] != "lockedCountCheck" {
                continue;
            }
            let per = inv["per"].as_str().ok_or_else(|| internal("정원 그룹 필드 누락"))?;
            let per_col = column(facts, res, per).ok_or_else(|| internal("정원 그룹 열 누락"))?;
            let max = enf["max"].as_i64().filter(|n| *n >= 1).ok_or_else(|| internal("정원 상한 누락"))?;
            let mut cx = Ctx::new(facts, None, "");
            let env = Env { this: Some(("t".into(), res.to_string())), ..Default::default() };
            let cond = cx.cond(&enf["where"], &env).map_err(internal)?;
            let predicate_params = cx.params.values.clone();
            let touched_groups = format!(
                "SELECT DISTINCT t.{per_col}::text FROM {} t WHERE t.xmin = pg_current_xact_id()::xid AND ({cond}) IS TRUE AND t.{per_col} IS NOT NULL",
                table(res)
            );
            let touched_params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = predicate_params.iter().map(|value| value as _).collect();
            let groups: Vec<String> = tx
                .query(touched_groups.as_str(), &touched_params)
                .await
                .map_err(|e| db_err("정원 그룹 조회", e))?
                .iter()
                .map(|row| row.get(0))
                .collect();
            if groups.is_empty() {
                continue;
            }
            let groups_idx = predicate_params.len() + 1;
            let max_idx = groups_idx + 1;
            let sql = format!(
                "SELECT t.{per_col} FROM {} t WHERE t.{per_col} = ANY(${groups_idx}::text::{group_cast}[]) AND ({cond}) IS TRUE GROUP BY t.{per_col} HAVING count(*) > ${max_idx} LIMIT 1",
                table(res),
                group_cast = spike_v2_read::id_wire::id_cast(facts, rf["fields"][per]["ty"].as_str().unwrap()),
            );
            let groups = format!("{{{}}}", groups.join(","));
            let mut query_params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = predicate_params.iter().map(|value| value as _).collect();
            query_params.push(&groups);
            query_params.push(&max);
            if !tx.query(&sql, &query_params).await.map_err(|e| db_err("정원 집계", e))?.is_empty() {
                return rej("WIRE.INVARIANT_VIOLATED", format!("`{res}.{name}` 정원 제약 위반"));
            }
        }
    }

    for (res, rf) in facts["resources"].as_object().unwrap() {
        if rf["checks"].as_object().is_none_or(|checks| checks.is_empty()) {
            continue;
        }
        if !changed_in_transaction(tx, res).await.map_err(|e| db_err("커밋 검사 대상 확인", e))? {
            continue;
        }
        for (name, cond) in rf["checks"].as_object().into_iter().flatten() {
            let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
            // 검사 근거가 된 다른 행(예: 승인된 Apply)을 커밋까지 공유 잠금한다. 검사 뒤 커밋 전 철회를 막는다(R3-03).
            cx.lock_reads = !knobs.skip_policy_lock;
            let env = Env { this: Some(("c".into(), res.clone())), ..Default::default() };
            let c = cx.cond(cond, &env).map_err(internal)?;
            let sql = format!("SELECT count(*) FROM {} c WHERE c.xmin = pg_current_xact_id()::xid AND ({c}) IS NOT TRUE", table(res));
            let params = cx.params.values.clone();
            let n: i64 = typed_query(tx, sql.as_str(), &params).await.map_err(|e| db_err("커밋 검사", e))?[0].get(0);
            if n > 0 {
                return rej("WIRE.CHECK_FAILED", format!("`{res}.{name}`를 만족하지 않는 행 {n}개"));
            }
        }
    }
    Ok(())
}

/// 다른 행을 읽는 정책에 의존하는 쓰기는 SERIALIZABLE로 실행한다(O-26). 컴파일 단계가 facts에 `isolation`을 표시한다.
pub fn isolation_sql(serializable: bool) -> &'static str {
    if serializable {
        "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE"
    } else {
        "SET TRANSACTION ISOLATION LEVEL READ COMMITTED"
    }
}

fn is_serializable(marker: &Value) -> bool {
    marker == "serializable"
}

/// 전이 하나를 SERIALIZABLE로 실행해야 하는지. 요청 형식 오류는 여기서 판단하지 않고 false로 둔다(이후 검사가 거절한다).
pub fn apply_needs_serializable(facts: &Value, req: &Value) -> bool {
    let name = req["apply"].as_str().unwrap_or("");
    name.split_once('.').is_some_and(|(res, tr)| is_serializable(&facts["resources"][res]["transitions"][tr]["isolation"]))
}

/// 묶음의 연산 중 하나라도 SERIALIZABLE이 필요하면 묶음 전체가 그렇다(한 트랜잭션이다).
pub fn bundle_needs_serializable(facts: &Value, req: &Value) -> bool {
    req["atomic"].as_array().into_iter().flatten().any(|op| {
        if op.get("apply").is_some() {
            apply_needs_serializable(facts, op)
        } else if op.get("compose").is_some() {
            // compose 연산은 그 조합 계약의 격리 표지를 따른다(검토 D-2). 이 분기가 없으면 `create` 키가 없어 false로 떨어졌다.
            compose_needs_serializable(facts, op)
        } else {
            op["create"].as_str().is_some_and(|res| is_serializable(&facts["resources"][res]["exposeCreate"]["isolation"]))
        }
    })
}

/// `/apply` 요청 하나(전이, 묶음, 조합)가 SERIALIZABLE을 요구하는지.
pub fn write_needs_serializable(facts: &Value, req: &Value) -> bool {
    // The natural-key upsert arbitrates concurrent inserts with the unique key and then reads the winner: always serializable.
    if req.get("upsert").is_some() {
        true
    } else if req.get("atomic").is_some() {
        bundle_needs_serializable(facts, req)
    } else if req.get("compose").is_some() {
        compose_needs_serializable(facts, req)
    } else {
        apply_needs_serializable(facts, req)
    }
}

pub fn compose_needs_serializable(facts: &Value, req: &Value) -> bool {
    req["compose"].as_str().is_some_and(|res| is_serializable(&facts["resources"][res]["exposeCompose"]["isolation"]))
}

fn begin_failure(e: tokio_postgres::Error) -> Reject {
    if connection_failed(&e) {
        lost_before_commit()
    } else {
        internal(e)
    }
}

async fn begin<'a>(db: &'a mut Client, serializable: bool, started: std::time::Instant) -> Result<Transaction<'a>, Reject> {
    remaining_write_ms(started)?;
    let tx = db.transaction().await.map_err(begin_failure)?;
    let ms = remaining_write_ms(started)?;
    tx.batch_execute(&format!("{}; SET LOCAL statement_timeout = '{ms}ms'; SET LOCAL TimeZone = 'UTC'", isolation_sql(serializable)))
        .await
        .map_err(|error| if connection_failed(&error) { lost_before_commit() } else { classify_write_error("쓰기 세션 설정", error) })?;
    Ok(tx)
}

/// An `internal` transition is not a public call: the same refusal as a transition that is not exposed at all.
pub fn refuse_internal(ex: &Value, knobs: &Knobs, request: &serde_json::Map<String, Value>) -> Result<(), Reject> {
    if ex["internal"] == true && !knobs.internal {
        let name = request.get("apply").and_then(Value::as_str).unwrap_or("");
        return rej("WIRE.NOT_EXPOSED", format!("`{name}`는 공개된 쓰기 동작이 아님"));
    }
    Ok(())
}

pub fn exposed<'a>(facts: &'a Value, name: &str) -> Result<(&'a str, &'a str, &'a Value), Reject> {
    let (res, tr) = name.split_once('.').ok_or(bad("apply는 `Resource.transition`"))?;
    let ex = &facts["resources"][res]["exposeApply"][tr];
    if ex.is_null() {
        return rej("WIRE.NOT_EXPOSED", format!("`{name}`는 공개된 쓰기 동작이 아님"));
    }
    let res = facts["resources"].as_object().unwrap().keys().find(|k| *k == res).unwrap();
    let tr = facts["resources"][res.as_str()]["transitions"].as_object().unwrap().keys().find(|k| *k == tr).unwrap();
    Ok((res, tr, ex))
}

/// Opt-in target authorization is valid only for one explicitly keyed delete. Facts are
/// hand-built in some server deployments, so enforce the same narrow contract at execution.
fn validate_target_access_allow(ex: &Value, transition: &Value, request_target: &Value) -> Result<bool, Reject> {
    let Some(mode) = ex.as_object().and_then(|object| object.get("targetAccess")) else {
        return Ok(false);
    };
    let valid_facts = mode.as_str() == Some("allow")
        && transition["delete"] == true
        && ex["target"].as_array().is_some_and(|targets| targets.len() == 1 && targets[0] == "id")
        && ex["bulkMaxRows"].as_i64() == Some(1);
    if !valid_facts {
        return Err(internal("targetAccess facts must describe a keyed one-row delete using allow"));
    }
    let Some(target) = request_target.as_object() else {
        return rej("WIRE.TARGET_NOT_ALLOWED", "targetAccess allow accepts one id target");
    };
    if target.len() != 1 || !target.contains_key("ids") {
        return rej("WIRE.TARGET_NOT_ALLOWED", "targetAccess allow accepts one id target");
    }
    Ok(true)
}

#[derive(Clone, Default)]
pub struct ApplyInput {
    pub values: Vec<(String, Src)>,
    pub expected: Vec<(String, Src)>,
    /// 전이가 선언한 `input` 값(이름, 바인드 값, SQL 캐스트). 검증을 마친 값만 들어 있고 선언된 `from`·`allow`·증감 항 및 내부 create의 직접 값에서 쓴다.
    pub args: Vec<(String, String, &'static str)>,
    /// BIZ-02: set when the request asked `report: "all"`; the wire is the one the listed target ids are written in.
    pub report: Option<IdWire>,
}

/// `input` 값을 SQL 바인드 매개변수로 묶어 `input.<이름>` 경로가 가리킬 핸들을 만든다.
fn input_handles(cx: &mut Ctx<'_>, input: Option<&ApplyInput>) -> HashMap<String, Handle> {
    input
        .into_iter()
        .flat_map(|i| i.args.iter())
        .map(|(name, value, cast)| (name.clone(), Handle::Scalar(cx.params.bind(Some(value.clone()), cast))))
        .collect()
}

/// A direct internal create value from an already validated numeric transition
/// input. Both relational adapters check the target's own numeric domain and
/// range before insertion; all other effect expressions keep their old path.
pub fn create_effect_numeric_input(
    facts: &Value,
    target: &str,
    field: &str,
    expression: &Value,
    input: Option<&ApplyInput>,
) -> Result<Option<(String, &'static str)>, Reject> {
    let Some(name) = expression["path"]["root"].as_str().and_then(|root| root.strip_prefix("input.")) else {
        return Ok(None);
    };
    if !expression["path"]["segs"].as_array().is_some_and(|segs| segs.is_empty()) {
        return Err(internal("invalid create effect input path"));
    }
    let descriptor = &facts["resources"][target]["fields"][field];
    let ty = descriptor["ty"].as_str().ok_or_else(|| internal("create effect target type missing"))?;
    let (_, value, source_cast) = input
        .into_iter()
        .flat_map(|input| &input.args)
        .find(|(key, _, _)| key == name)
        .ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: format!("input `{name}` 누락") })?;
    let base = ty.trim_end_matches('?');
    let wire_value = if base == "Int" && *source_cast == "bigint" {
        json!(value.parse::<i64>().map_err(|_| internal("invalid validated integer input"))?)
    } else if spike_v2_read::scalar::decimal_type(base).is_some() && *source_cast == "numeric" {
        json!(value)
    } else {
        return Err(internal("create effect input target is not the declared numeric type"));
    };
    let (text, cast) = spike_v2_read::scalar::parse(facts, ty, &wire_value).map_err(|error| error.in_field(field))?;
    if text != *value || cast != *source_cast || !text.bytes().any(|b| (b'1'..=b'9').contains(&b)) || text.starts_with('-') {
        return rej("WIRE.BAD_VALUE", "create effect input is not a positive canonical numeric value");
    }
    spike_v2_read::scalar::validate_range(&json!([field, ty, descriptor["range"]]), &wire_value, "WIRE.BAD_VALUE")?;
    Ok(Some((text, cast)))
}

// The existing Int result guard also applies to ordinary dynamic Text copies:
// PostgreSQL char_length agrees with the Unicode scalar count of our validated
// Text literals. Scope Text to a declarative path and an unprotected target;
// literal/default/patch/opaque sealed storage keep their existing contracts.
fn ordinary_dynamic_text(facts: &Value, resource: &str, field: &str, expression: &Value) -> bool {
    let descriptor = &facts["resources"][resource]["fields"][field];
    matches!(descriptor["ty"].as_str(), Some("Text" | "Text?"))
        && expression.get("path").is_some()
        && descriptor.get("encrypted").is_none()
        && facts["resources"][resource]["fieldRead"][field].is_null()
}

fn assignment_range_violation(facts: &Value, resource: &str, field: &str, alias: &str, expression: &Value) -> Result<Option<String>, Reject> {
    let descriptor = &facts["resources"][resource]["fields"][field];
    let ty = descriptor["ty"].as_str().unwrap_or("");
    let text = ordinary_dynamic_text(facts, resource, field, expression);
    if !matches!(ty, "Int" | "Int?") && !text {
        return Ok(None);
    }
    let range = &descriptor["range"];
    if range.is_null() {
        return Ok(None);
    }
    let (Some(lo), Some(hi)) = (range[0].as_i64(), range[1].as_i64()) else {
        return Err(internal(if text { "텍스트 범위 형식 오류" } else { "정수 범위 형식 오류" }));
    };
    let column = column(facts, resource, field)
        .ok_or_else(|| internal(if text { "텍스트 범위 대상 열 누락" } else { "정수 범위 대상 열 누락" }))?;
    let value = format!("{alias}.{column}");
    let value = if text { format!("char_length({value})") } else { value };
    let null_is_invalid = matches!(ty, "Int" | "Text");
    Ok(Some(format!("COALESCE({value} NOT BETWEEN {lo} AND {hi}, {})", if null_is_invalid { "TRUE" } else { "FALSE" })))
}

// Check the same declared plain dynamic Text domain on the source expression,
// before physical assignment coercion can truncate or reject it.
fn source_text_range_violation(facts: &Value, resource: &str, field: &str, expression: &Value, value: &str) -> Result<Option<String>, Reject> {
    if !ordinary_dynamic_text(facts, resource, field, expression) {
        return Ok(None);
    }
    let descriptor = &facts["resources"][resource]["fields"][field];
    let range = &descriptor["range"];
    if range.is_null() {
        return Ok(None);
    }
    let (Some(lo), Some(hi)) = (range[0].as_i64(), range[1].as_i64()) else {
        return Err(internal("텍스트 범위 형식 오류"));
    };
    let null_is_invalid = descriptor["ty"] == "Text";
    Ok(Some(format!("COALESCE(char_length({value}) NOT BETWEEN {lo} AND {hi}, {})", if null_is_invalid { "TRUE" } else { "FALSE" })))
}

/// Legacy unbounded Text declarations may map to a physical varchar(n).
/// Check only an ordinary supplied literal, before its physical cast, using
/// the exact validated external mapping and current catalog. The boolean is
/// consumed by the already-authorized candidate/row guard; physical names
/// and capacity are never returned in the refusal. Fixed-width CHAR and all
/// bounded, protected, encrypted, dynamic, default and managed paths retain
/// their existing semantics.
fn external_literal_text_width_violation(
    cx: &mut Ctx<'_>,
    facts: &Value,
    resource: &str,
    field: &str,
    value: &str,
) -> Result<Option<String>, Reject> {
    let storage = &facts["externalStorage"];
    let rf = &facts["resources"][resource];
    let descriptor = &rf["fields"][field];
    if storage["mode"] != "external-v1"
        || !matches!(descriptor["ty"].as_str(), Some("Text" | "Text?"))
        || !descriptor["range"].is_null()
        || descriptor.get("encrypted").is_some()
        || !rf["fieldRead"][field].is_null()
    {
        return Ok(None);
    }
    let mapping = &storage["mapping"];
    let table = &mapping["tables"][resource];
    let mapped = |value: &Value| value.as_str().map(str::to_string).ok_or_else(|| internal("Text literal mapping missing"));
    let schema = cx.params.bind(Some(mapped(&mapping["schema"])?), "text");
    let name = cx.params.bind(Some(mapped(&table["table"])?), "text");
    let column = cx.params.bind(Some(mapped(&table["columns"][field])?), "text");
    // PostgreSQL stores varchar(n)'s character capacity as typmod n+4.
    // EXISTS is false for unconstrained varchar, other physical types, or a
    // nullable value. The adopted schema's ordinary drift check stays intact.
    Ok(Some(format!(
        "EXISTS (SELECT 1 FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid = a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname::text = {schema} AND c.relname::text = {name} AND a.attname::text = {column} AND a.attnum > 0 AND NOT a.attisdropped AND a.atttypid = 'pg_catalog.varchar'::regtype AND a.atttypmod >= 4 AND char_length({value}) > a.atttypmod - 4)"
    )))
}

// External insert authorization is re-evaluated on the stored row. Only a
// constant or bare numeric actor-null comparison is provably independent of
// row values, defaults, predicate/exists reads, and physical insert coercion.
fn row_independent_copy_allow(facts: &Value, allow: &Value) -> bool {
    if allow.get("lit").is_some_and(Value::is_boolean) {
        return true;
    }
    if !matches!(allow["cmp"].as_str(), Some("=" | "!=")) {
        return false;
    }
    let bare_actor = |value: &Value| value["path"]["root"] == "actor" && value["path"]["segs"].as_array().is_some_and(Vec::is_empty);
    let actor_null = (bare_actor(&allow["l"]) && allow["r"].get("lit") == Some(&Value::Null))
        || (bare_actor(&allow["r"]) && allow["l"].get("lit") == Some(&Value::Null));
    actor_null && facts["actor"].as_str().is_some_and(|actor| id_kind(facts, actor) == "bigint")
}

#[cfg(test)]
mod assignment_range_tests {
    use super::{assignment_range_violation, row_independent_copy_allow, source_text_range_violation};
    use serde_json::json;

    #[test]
    fn bounded_assignments_have_null_aware_result_guards_without_changing_literal_or_opaque_paths() {
        let facts = json!({"resources":{"Item":{"fields":{
            "amount":{"ty":"Int","range":[-10,20]},
            "optional":{"ty":"Int?","range":[0,5]},
            "unbounded":{"ty":"Int","range":null},
            "label":{"ty":"Text","range":[1,10]},
            "memo":{"ty":"Text?","range":[1,3]},
            "opaque":{"ty":"Text","range":[1,3],"encrypted":{}},
            "protected":{"ty":"Text","range":[1,3]}
        },"fieldRead":{"protected":{"literal":true}}}}});
        let path = json!({"path":{"root":"this","segs":["source"]}});
        let literal = json!({"literal":"ok"});
        assert_eq!(
            assignment_range_violation(&facts, "Item", "amount", "t", &literal).unwrap().as_deref(),
            Some("COALESCE(t.amount NOT BETWEEN -10 AND 20, TRUE)")
        );
        assert_eq!(
            assignment_range_violation(&facts, "Item", "optional", "u", &path).unwrap().as_deref(),
            Some("COALESCE(u.optional NOT BETWEEN 0 AND 5, FALSE)")
        );
        assert_eq!(assignment_range_violation(&facts, "Item", "unbounded", "t", &path).unwrap(), None);
        assert_eq!(
            assignment_range_violation(&facts, "Item", "label", "t", &path).unwrap().as_deref(),
            Some("COALESCE(char_length(t.label) NOT BETWEEN 1 AND 10, TRUE)")
        );
        assert_eq!(
            assignment_range_violation(&facts, "Item", "memo", "u", &path).unwrap().as_deref(),
            Some("COALESCE(char_length(u.memo) NOT BETWEEN 1 AND 3, FALSE)")
        );
        for field in ["label", "memo"] {
            assert_eq!(assignment_range_violation(&facts, "Item", field, "t", &literal).unwrap(), None);
        }
        for field in ["opaque", "protected"] {
            assert_eq!(assignment_range_violation(&facts, "Item", field, "t", &path).unwrap(), None);
        }
        assert_eq!(
            source_text_range_violation(&facts, "Item", "label", &path, "t.source").unwrap().as_deref(),
            Some("COALESCE(char_length(t.source) NOT BETWEEN 1 AND 10, TRUE)")
        );
        assert_eq!(
            source_text_range_violation(&facts, "Item", "memo", &path, "v.memo").unwrap().as_deref(),
            Some("COALESCE(char_length(v.memo) NOT BETWEEN 1 AND 3, FALSE)")
        );
        for field in ["amount", "unbounded", "opaque", "protected"] {
            assert_eq!(source_text_range_violation(&facts, "Item", field, &path, "t.source").unwrap(), None);
        }
        assert_eq!(source_text_range_violation(&facts, "Item", "label", &literal, "$1::text").unwrap(), None);
    }

    #[test]
    fn early_external_copy_guard_requires_provably_row_independent_allow() {
        let facts = json!({"actor":"Actor","resources":{"Actor":{"idKind":"bigint","fields":{"id":{"ty":"Id<Actor>"}}}}});
        let actor = json!({"path":{"root":"actor","segs":[]}});
        let null = json!({"lit":null});
        assert!(row_independent_copy_allow(&facts, &json!({"lit":true})));
        assert!(row_independent_copy_allow(&facts, &json!({"lit":false})));
        assert!(row_independent_copy_allow(&facts, &json!({"cmp":"!=","l":actor,"r":null})));
        assert!(row_independent_copy_allow(&facts, &json!({"cmp":"=","l":null,"r":actor})));
        for allow in [
            json!({"cmp":"!=","l":{"path":{"root":"this","segs":["title"]}},"r":{"lit":"abc"}}),
            json!({"cmp":"=","l":{"path":{"root":"this","segs":["priority"]}},"r":{"lit":1}}),
            json!({"exists":"Item","where":{"lit":true}}),
            json!({"call":"named","args":[]}),
            json!({"cmp":"!=","l":{"path":{"root":"actor","segs":["name"]}},"r":{"lit":null}}),
        ] {
            assert!(!row_independent_copy_allow(&facts, &allow));
        }
        let uuid = json!({"actor":"Actor","resources":{"Actor":{"idKind":"uuid","fields":{"id":{"ty":"Id<Actor>"}}}}});
        assert!(!row_independent_copy_allow(&uuid, &json!({"cmp":"!=","l":actor,"r":null})));
    }
}

/// 증감 대입 `f = f ± 항`의 항을 SQL 식으로 만든다. 항은 정수·Decimal 리터럴, 검증한 `input`, 같은 행 필드 중 하나다.
fn arith_term(cx: &mut Ctx<'_>, arith: &Value, env: &Env) -> Result<String, Reject> {
    let term = &arith["term"];
    if let Some(lit) = term.get("lit") {
        return match lit {
            Value::Number(n) if n.is_i64() => Ok(cx.params.bind(Some(n.to_string()), "bigint")),
            Value::String(text) => Ok(cx.params.bind(Some(text.clone()), "numeric")),
            _ => Err(internal("증감 항 리터럴".to_string())),
        };
    }
    if let Some(name) = term.get("input").and_then(Value::as_str) {
        return match env.input.get(name) {
            Some(Handle::Scalar(sql)) => Ok(sql.clone()),
            _ => Err(internal(format!("input `{name}` 없음"))),
        };
    }
    cx.value(term, env).map_err(internal)
}

type BoundArithmetic<'a> = (String, Vec<(&'a Value, String)>);

// Preserve the legacy single-step SQL and enforce physical numeric bounds at each compound step.
fn arith_chain<'a>(cx: &mut Ctx<'_>, arith: &'a Value, env: &Env, column: &str, ty: &str) -> Result<BoundArithmetic<'a>, Reject> {
    if let Some(steps) = arith.get("steps") {
        let steps = steps.as_array().ok_or_else(|| internal("arithmetic steps must be an array"))?;
        if !(2..=4).contains(&steps.len()) {
            return rej("WIRE.BAD_VALUE", "compound arithmetic requires 2 to 4 steps");
        }
        let cast = if ty == "Int" {
            "bigint".to_owned()
        } else if let Some((precision, scale)) = spike_v2_read::scalar::decimal_type(ty) {
            format!("numeric({precision},{scale})")
        } else {
            return rej("WIRE.BAD_VALUE", "unsupported compound arithmetic target");
        };
        let mut expr = column.to_owned();
        let mut bound = Vec::new();
        for step in steps {
            let op = arith_op(step)?;
            if !matches!(op, "+" | "-") {
                return rej("WIRE.BAD_VALUE", "unsupported compound arithmetic operator");
            }
            let term = arith_term(cx, step, env)?;
            expr = format!("(({expr}) {op} ({term}))::{cast}");
            bound.push((step, term));
        }
        return Ok((expr, bound));
    }
    let term = arith_term(cx, arith, env)?;
    Ok((arith_assignment(arith, column, &term, ty)?, vec![(arith, term)]))
}

// Divide in scaled integer units, never using numeric division's implicit rounding.
// NULL is rejected by the existing NOT NULL or post-update range guard, rolling back the whole transaction.
fn arith_assignment(arith: &Value, column: &str, term: &str, ty: &str) -> Result<String, Reject> {
    let op = arith_op(arith)?;
    if op == "/" {
        if let Some((_, scale)) = spike_v2_read::scalar::decimal_type(ty) {
            let units = format!("(({column})::numeric * 1e{scale}::numeric)");
            let divisor = format!("({term})::numeric");
            return Ok(format!(
                "CASE WHEN {divisor} > 0 THEN CASE WHEN mod({units}, {divisor}) = 0 THEN div({units}, {divisor}) * 1e-{scale}::numeric ELSE NULL END ELSE NULL END"
            ));
        }
    }
    Ok(format!("{column} {op} {term}"))
}

fn arith_op(arith: &Value) -> Result<&'static str, Reject> {
    match arith["op"].as_str() {
        Some("+") => Ok("+"),
        Some("-") => Ok("-"),
        Some("*") => Ok("*"),
        Some("/") => Ok("/"),
        _ => Err(internal("증감 연산자".to_string())),
    }
}

/// 요청의 `input`을 전이 선언에 맞춰 검사한다. 선언한 키는 모두 필요하고(`WIRE.BAD_VALUE`), 선언 밖 키는 `WIRE.FIELD_NOT_EXPOSED`다.
fn transition_args(facts: &Value, res: &str, tr: &str, request: &Map<String, Value>) -> Result<Vec<(String, String, &'static str)>, Reject> {
    let declared = facts["resources"][res]["transitions"][tr]["input"].as_array();
    let Some(declared) = declared else {
        if request.contains_key("input") {
            return rej("WIRE.UNKNOWN_KEY", format!("`{res}.{tr}`에는 input 선언이 없음"));
        }
        return Ok(vec![]);
    };
    let given =
        request.get("input").and_then(Value::as_object).ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: "input 객체 필요".into() })?;
    if let Some(unknown) = given.keys().find(|key| !declared.iter().any(|field| field[0] == **key)) {
        return rej("WIRE.FIELD_NOT_EXPOSED", format!("`{res}.{tr}`의 input `{unknown}`는 계약에 없음"));
    }
    let mut args = Vec::with_capacity(declared.len());
    for field in declared {
        let (name, ty) = (field[0].as_str().unwrap_or(""), field[1].as_str().unwrap_or(""));
        let value = given.get(name).ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: format!("input `{name}` 누락") })?;
        let (text, cast) = spike_v2_read::scalar::parse(facts, ty, value).map_err(|error| error.in_field(name))?;
        spike_v2_read::scalar::validate_range(field, value, "WIRE.BAD_VALUE")?;
        // 증감 항은 양수만 받는다. Int는 정의가 range 하한 1 이상을 요구하지만 Decimal에는 범위 문법이 없어 여기서 거른다.
        // 음수·0이면 `-`가 더하기가 되어 호출자가 잔액·재고를 늘릴 수 있다. DB를 만지기 전에 거절한다.
        if text.starts_with('-') || !text.bytes().any(|b| (b'1'..=b'9').contains(&b)) {
            return rej("WIRE.BAD_VALUE", format!("input `{name}`은 0보다 커야 함"));
        }
        args.push((name.to_string(), text, cast));
    }
    Ok(args)
}

/// 입력 값은 SQL 식이 아니다. 공통 scalar/Id wire 검증을 거친 바인드 값만 받는다.
pub fn apply_input(facts: &Value, res: &str, tr: &str, request: &Map<String, Value>, wire: IdWire) -> Result<ApplyInput, Reject> {
    let declaration = &facts["resources"][res]["transitions"][tr];
    let mut input = ApplyInput::default();
    for (key, declared, dest) in [("values", "patch", &mut input.values), ("expect", "expect", &mut input.expected)] {
        let allowed: Vec<&str> = declaration[declared].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        if allowed.is_empty() {
            if request.contains_key(key) {
                return rej("WIRE.UNKNOWN_KEY", format!("`{res}.{tr}`에는 {key} 선언이 없음"));
            }
            continue;
        }
        let values = request.get(key).and_then(Value::as_object).ok_or_else(|| bad(format!("{key} 객체 필요")))?;
        if values.is_empty() || (key == "expect" && values.len() != allowed.len()) {
            return rej("WIRE.BAD_VALUE", format!("{key}는 비어 있을 수 없고 expect의 선언 키는 모두 필요"));
        }
        for (field, value) in values {
            if !allowed.contains(&field.as_str()) {
                return rej("WIRE.FIELD_NOT_EXPOSED", format!("`{res}.{field}`는 {key} 계약에 없음"));
            }
            dest.push((field.clone(), literal(facts, res, field, value, wire)?));
        }
    }
    input.args = transition_args(facts, res, tr, request)?;
    input.report = report::requested(request, wire)?;
    // BIZ-02: a `where` target names no rows up front, so a full list would enumerate which rows fail. The option is for `ids` only.
    if input.report.is_some() && request.get("target").and_then(Value::as_object).is_some_and(|target| target.contains_key("where")) {
        return rej("WIRE.BAD_REQUEST", "report는 ids 대상에만 쓸 수 있음(where 대상은 첫 거절만 돌려줌)");
    }
    Ok(input)
}

fn input_sql(cx: &mut Ctx<'_>, res: &str, field: &str, src: &Src) -> Result<String, Reject> {
    match src {
        Src::Lit(value, cast) => Ok(cx.params.bind(Some(value.clone()), cast)),
        // 테이블 행 타입에서 NULL의 SQL 타입을 얻는다. nullable scalar·Ref 모두 같은 경로다.
        Src::Null => Ok(format!("(NULL::{}).{}", table(res), column(cx.facts, res, field).unwrap())),
        Src::Item { .. } => Err(internal("apply input must be a literal")),
    }
}

async fn apply_op(
    tx: &Transaction<'_>,
    facts: &Value,
    o: &serde_json::Map<String, Value>,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
    created_target: Option<EntityId>,
) -> Result<Applied, Reject> {
    keys(o, if knobs.report_failures { &report::APPLY_KEYS[..] } else { &report::PLAIN_APPLY_KEYS[..] }, "apply 요청")?;
    let (res, tr, ex) = exposed(facts, o.get("apply").and_then(Value::as_str).unwrap_or(""))?;
    refuse_internal(ex, knobs, o)?;
    let target_access_allow = validate_target_access_allow(ex, &facts["resources"][res]["transitions"][tr], o.get("target").unwrap_or(&Value::Null))?;
    let input = apply_input(facts, res, tr, o, wire)?;
    if knobs.seal.is_some() {
        // Validate the sealed-write contract before judge_query renders transition.to.
        // Hand-built facts can put an encrypted field there with a malformed literal;
        // evaluating that literal first would turn the intended refusal into WIRE.INTERNAL.
        sealed::reject_sealed_assignments(facts, res, tr, Some(&input))?;
    }
    // `target.created`(P0-A)는 묶음이 트랜잭션 전에 풀어 둔 앞 연산의 id다. 그 id를 `id` 대상 하나로 쓴다.
    let target = match created_target {
        Some(id) => TargetSpec::Ids(vec![id]),
        None => parse_target(facts, res, ex, o.get("target").unwrap_or(&Value::Null), wire)?,
    };
    let prepared = PreparedApply { res, tr, ex, input, target_access_allow };
    execute_prepared_apply(tx, facts, &prepared, &target, caller, knobs).await
}

struct PreparedApply<'a> {
    res: &'a str,
    tr: &'a str,
    ex: &'a Value,
    input: ApplyInput,
    target_access_allow: bool,
}

/// Shared operator authority for an admitted transition, including legacy
/// compose steps that do not have an ordinary exposeApply descriptor.
async fn authorize_transition(tx: &Transaction<'_>, caller: &Caller, knobs: &Knobs, res: &str, tr: &str) -> Result<(), Reject> {
    delegation::gate(tx, knobs.delegation.as_ref(), res, tr).await?;
    consent_gate::gate(tx, caller.actor_id, knobs.delegation.is_some(), res, tr).await
}

/// Check exactly the transition's named rows before judgement, and selected
/// (changed and unchanged) rows afterward. A compose self step checks its
/// resolved self row, not the unrelated root target list.
async fn authorize_transition_rows(
    tx: &Transaction<'_>,
    facts: &Value,
    knobs: &Knobs,
    res: &str,
    tr: &str,
    ids: impl Iterator<Item = EntityId>,
) -> Result<(), Reject> {
    if knobs.delegation.is_none() {
        return Ok(());
    }
    let named: Vec<String> = ids.map(|id| id.to_string()).collect();
    delegation::require_owned_rows(tx, facts, knobs.delegation.as_ref(), res, tr, &named).await
}

/// Reuse structurally validated inputs. Authorization, visibility, effects and
/// mutation are still evaluated inside the transaction at execution time.
async fn execute_prepared_apply(
    tx: &Transaction<'_>,
    facts: &Value,
    prepared: &PreparedApply<'_>,
    target: &TargetSpec,
    caller: &Caller,
    knobs: &Knobs,
) -> Result<Applied, Reject> {
    let PreparedApply { res, tr, ex, input, target_access_allow } = prepared;
    let (res, tr) = (*res, *tr);
    authorize_transition(tx, caller, knobs, res, tr).await?;
    if let TargetSpec::Ids(ids) = target {
        // Before judgement, including rows that would otherwise be unchanged.
        authorize_transition_rows(tx, facts, knobs, res, tr, ids.iter().copied()).await?;
    }
    let j = judge(
        tx,
        facts,
        res,
        tr,
        target,
        ex["bulkMaxRows"].as_i64().unwrap_or(1),
        &ex["sameScope"],
        caller,
        *target_access_allow,
        knobs,
        Some(input),
    )
    .await?;
    authorize_transition_rows(tx, facts, knobs, res, tr, j.change.iter().chain(j.unchanged.iter()).copied()).await?;
    let decided = Caller { actor_id: caller.actor_id, now: j.now.clone() };
    ensure_refs_readable(tx, facts, res, &input.values, &decided, knobs, |_, _| "").await?;
    let effect_targets = effect_targets_at_transition_start(tx, facts, res, tr, &j.change, &decided, knobs, Some(input)).await?;
    if facts["resources"][res]["transitions"][tr]["delete"] == true {
        effects(tx, facts, res, tr, &j.change, &effect_targets, &decided, knobs, Some(input)).await?;
        delete_rows(tx, facts, res, tr, &j.change, &decided, knobs, Some(input)).await?;
    } else {
        update(tx, facts, res, tr, &j.change, &decided, knobs, Some(input)).await?;
        effects(tx, facts, res, tr, &j.change, &effect_targets, &decided, knobs, Some(input)).await?;
    }
    Ok(Applied { changed: j.change, unchanged: j.unchanged })
}

async fn apply_inner(
    db: &mut Client,
    facts: &Value,
    req: &Value,
    caller: &Caller,
    knobs: &Knobs,
    ctl: Ctl,
    serializable: bool,
) -> Result<Applied, Reject> {
    let o = req.as_object().ok_or(bad("요청은 객체"))?;
    let tx = begin(db, serializable, ctl.started).await?;
    let a = apply_op(&tx, facts, o, caller, knobs, IdWire::Legacy, None).await.map_err(|e| before_commit_rejection(&tx, e))?;
    refresh_write_timeout(&tx, ctl.started).await?;
    run_checks(&tx, facts, caller, knobs).await.map_err(|e| before_commit_rejection(&tx, e))?;
    commit(tx, &ctl, knobs).await?;
    Ok(a)
}

pub fn literal(facts: &Value, res: &str, field: &str, v: &Value, wire: IdWire) -> Result<Src, Reject> {
    if field.ends_with("__bidx") {
        let base_field = field.strip_suffix("__bidx").unwrap();
        if facts["resources"][res]["fields"][base_field]["encrypted"]["lookup"] == "eq" {
            let s = v.as_str().ok_or_else(|| bad("blind index는 문자열"))?;
            return Ok(Src::Lit(s.to_string(), "text"));
        }
    }
    let ty = facts["resources"][res]["fields"][field]["ty"]
        .as_str()
        .ok_or(Reject { code: "WIRE.UNKNOWN_FIELD", msg: format!("`{res}.{field}` 없음") })?;
    let base = ty.trim_end_matches('?');
    if v.is_null() {
        return if ty.ends_with('?') { Ok(Src::Null) } else { rej("WIRE.BAD_VALUE", format!("`{field}`는 null일 수 없음")) };
    }
    if base.starts_with("Ref<") || base.starts_with("Id<") {
        // Id wire(숫자·십진 문자열)에 맞는 표기만 받는다. 전이 대상 id와 같은 규칙이다.
        let (id, cast) = parse_typed_id(facts, base, v, wire)?;
        return Ok(Src::Lit(id, cast));
    }
    if facts["resources"][res]["fields"][field].get("encrypted").is_some() {
        if let Some(s) = v.as_str() {
            if s.starts_with("v2:") {
                return Ok(Src::Lit(s.to_string(), "text"));
            }
        }
    }
    let (s, cast) = spike_v2_read::scalar::parse(facts, base, v).map_err(|error| error.in_field(field))?;
    let range = &facts["resources"][res]["fields"][field]["range"];
    spike_v2_read::scalar::validate_range(&json!([field, base, range]), v, "WIRE.BAD_VALUE")?;
    Ok(Src::Lit(s, cast))
}

#[derive(Debug, PartialEq)]
pub struct BundleResult {
    pub applied: Vec<Applied>,
    pub created: usize,
    /// 만든 행의 (resource, id). 호출자가 만든 행을 곧바로 가리킬 수 있게 한다. `id` 열이 없는 resource는 None이다.
    pub created_rows: Vec<(String, Option<EntityId>)>,
    /// 연산마다 `applied`·`created_rows`의 어느 구간이 그 연산의 것인지. compose 연산은 단계 수만큼 `applied`를,
    /// create 단계마다 대상 수만큼 `created_rows`를 만들어 연산 번호와 항목 번호가 어긋나므로 경계를 따로 남긴다(검토 D-4).
    pub ops: Vec<OpSpan>,
}

/// 묶음 연산 하나가 `BundleResult.applied`·`created_rows`에서 차지하는 구간.
#[derive(Debug, Clone, PartialEq)]
pub struct OpSpan {
    /// `apply`, `create`, `compose`.
    pub kind: &'static str,
    pub applied: std::ops::Range<usize>,
    pub created: std::ops::Range<usize>,
}

pub use spike_v2_read::write_limits::{BUNDLE_MAX_OPS, BUNDLE_MAX_ROWS, COMPOSE_MAX_STEPS};

/// W0: 이미 공개된 동작(전이 apply, expose create)을 한 트랜잭션으로 묶는다. 연산 사이 값 전달은 없다.
pub async fn bundle(db: &mut Client, facts: &Value, req: &Value, caller: &Caller, knobs: &Knobs) -> Result<BundleResult, Reject> {
    let serializable = bundle_needs_serializable(facts, req);
    with_deadline(|ctl| async move {
        let mut attempt = 0;
        let retry_knobs = Knobs { pause_after_lock_ms: 0, pause_before_commit_ms: 0, ..knobs.clone() };
        loop {
            match bundle_once(&mut *db, facts, req, caller, if attempt == 0 { knobs } else { &retry_knobs }, ctl.clone(), serializable).await {
                Err(e) if retry_owned_transaction(&e, attempt) => {
                    attempt += 1;
                    retry_backoff(attempt).await;
                }
                other => return other,
            }
        }
    })
    .await
}

async fn bundle_once(
    db: &mut Client,
    facts: &Value,
    req: &Value,
    caller: &Caller,
    knobs: &Knobs,
    ctl: Ctl,
    serializable: bool,
) -> Result<BundleResult, Reject> {
    let ops = bundle_ops(req)?;
    let plan = bundle_plan(facts, ops, knobs, IdWire::Legacy)?;
    let tx = begin(db, serializable, ctl.started).await?;
    let out = bundle_run(&tx, facts, plan, caller, knobs, IdWire::Legacy).await.map_err(|e| before_commit_rejection(&tx, e))?;
    refresh_write_timeout(&tx, ctl.started).await?;
    run_checks(&tx, facts, caller, knobs).await.map_err(|e| before_commit_rejection(&tx, e))?;
    commit(tx, &ctl, knobs).await?;
    Ok(out)
}

/// 요청 형식과 크기 상한을 트랜잭션 전에 검사한다.
pub fn bundle_ops(req: &Value) -> Result<&Vec<Value>, Reject> {
    let o = req.as_object().ok_or(bad("요청은 객체"))?;
    keys(o, &["atomic"], "묶음 요청")?;
    let ops = o.get("atomic").and_then(Value::as_array).ok_or(bad("atomic 배열 필요"))?;
    composite::validate_operation_count(ops.len())?;
    Ok(ops)
}

/// 쓰기 확장·HTTP 쓰기용: 호출자가 가진 트랜잭션 안에서 묶음을 실행한다. 커밋 시점 검사(`checks_in`)와 커밋은 호출자가 한다.
pub async fn bundle_in(
    tx: &Transaction<'_>,
    facts: &Value,
    req: &Value,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<BundleResult, Reject> {
    let ops = bundle_ops(req)?;
    let plan = bundle_plan(facts, ops, knobs, wire)?;
    bundle_run(tx, facts, plan, caller, knobs, wire).await
}

/// 묶음 연산 하나가 앞 연산의 결과를 어떻게 가리키는지(P0-A). 트랜잭션 전에 `bundle_plan`이 판정해 둔다.
pub struct OpPlan<'a> {
    apply: Option<PreparedApply<'a>>,
    /// The parsed explicit target, or the index of an earlier create.
    target: Option<TargetSpec>,
    target_created: Option<usize>,
    create: Option<PreparedCreate<'a>>,
    compose: Option<ComposePlan<'a>>,
}

struct PreparedCreate<'a> {
    res: &'a str,
    literals: Vec<(String, Src)>,
    /// Field, earlier operation index, and its verified resource.
    refs: Vec<(String, usize, &'a str)>,
}

/// `{"created": i}` 하나를 풀어 (연산 번호, 만든 resource)를 돌려준다. 앞 연산의 create여야 하고 `id` 열이 있어야 한다.
fn resolve_created<'a>(facts: &Value, ops: &'a [Value], at: usize, v: &Value, what: &str) -> Result<(usize, &'a str), Reject> {
    let obj = v.as_object().ok_or_else(|| bad("created 참조는 {\"created\": 연산번호} 객체"))?;
    keys(obj, &["created"], what)?;
    let i = obj
        .get("created")
        .and_then(Value::as_u64)
        .ok_or_else(|| Reject { code: "WIRE.BAD_VALUE", msg: format!("{what}의 created는 0 이상의 정수 연산 번호") })?;
    // 자기 자신과 뒤 연산은 아직 실행되지 않았다. 앞 연산만 가리킬 수 있다.
    if i >= at as u64 || i >= ops.len() as u64 {
        return rej("WIRE.BAD_VALUE", format!("{what}의 created {i}는 현재 연산 {at}보다 앞 연산이어야 함"));
    }
    let i = i as usize;
    let source = ops[i].as_object();
    let Some(res) = source.filter(|m| !m.contains_key("apply")).and_then(|m| m.get("create")).and_then(Value::as_str) else {
        return rej("WIRE.VALUE_SOURCE_NOT_ALLOWED", format!("{what}의 created {i}는 create 연산이어야 함(만든 행의 id만 가리킬 수 있음)"));
    };
    if facts["resources"][res]["exposeCreate"].is_null() {
        return rej("WIRE.NOT_EXPOSED", format!("`{res}` 생성은 공개되지 않음"));
    }
    if facts["resources"][res]["fields"].get("id").is_none() {
        return rej("WIRE.VALUE_SOURCE_NOT_ALLOWED", format!("`{res}`는 id 열이 없어 created로 가리킬 수 없음"));
    }
    Ok((i, res))
}

/// Resolve a created target without allowing the reference to bypass the public id target contract.
pub fn created_target_index(facts: &Value, ops: &[Value], at: usize, res: &str, ex: &Value, target: &Map<String, Value>) -> Result<usize, Reject> {
    if target.len() != 1 {
        return rej("WIRE.BAD_VALUE", "target.created는 ids·where와 함께 쓸 수 없음");
    }
    if !ex["target"].as_array().is_some_and(|forms| forms.iter().any(|f| f == "id")) {
        return rej("WIRE.TARGET_NOT_ALLOWED", format!("`{res}`는 id 대상을 열지 않았으므로 target.created를 쓸 수 없음"));
    }
    let (i, made) = resolve_created(facts, ops, at, &Value::Object(target.clone()), "target.created")?;
    if made != res {
        return rej("WIRE.TYPE_MISMATCH", format!("target.created는 `{made}` 행인데 대상은 `{res}`"));
    }
    Ok(i)
}

/// Resolve the typed, backward-only references shared by both bundle adapters.
pub fn created_ref_fields<'a>(
    facts: &Value,
    ops: &'a [Value],
    at: usize,
    res: &str,
    values: &Map<String, Value>,
    refs: &Value,
) -> Result<Vec<(String, usize, &'a str)>, Reject> {
    let refs = refs.as_object().ok_or(bad("refs 객체 필요"))?;
    let allowed = facts["resources"][res]["exposeCreate"]["fields"].as_array().ok_or_else(|| internal("생성 필드 누락"))?;
    let mut out = vec![];
    for (field, value) in refs {
        if !allowed.iter().any(|f| f == field) {
            return rej("WIRE.FIELD_NOT_EXPOSED", format!("`{res}.{field}`는 생성 계약에 없음"));
        }
        if values.contains_key(field) {
            return rej("WIRE.BAD_VALUE", format!("`{res}.{field}`가 values와 refs에 모두 있음"));
        }
        let (i, made) = resolve_created(facts, ops, at, value, &format!("refs.{field}"))?;
        let ty = facts["resources"][res]["fields"][field.as_str()]["ty"].as_str().unwrap_or("");
        let wants = ty.trim_end_matches('?').strip_prefix("Ref<").and_then(|t| t.strip_suffix('>'));
        if wants != Some(made) {
            return rej("WIRE.TYPE_MISMATCH", format!("`{res}.{field}`({ty})에 `{made}`를 만든 연산의 id를 넣을 수 없음"));
        }
        out.push((field.clone(), i, made));
    }
    Ok(out)
}

fn create_literals(facts: &Value, res: &str, vals: &Map<String, Value>, wire: IdWire, sealed: bool) -> Result<Vec<(String, Src)>, Reject> {
    let ec = &facts["resources"][res]["exposeCreate"];
    let allowed: Vec<&str> = ec["fields"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    // Preserve the existing fenced encryption prototype's internal payload convention. A sealing writer does not: the id of a row
    // with encrypted cells and every blind-index value are the server's to choose, never a request field the contract did not expose.
    let encrypted_prototype = !sealed && has_encrypted_field(facts, res);
    let mut row = vec![];
    for (f, v) in vals {
        let is_allowed = allowed.contains(&f.as_str())
            || (encrypted_prototype && f == "id" && facts["resources"][res]["fields"].get("id").is_some())
            || (!sealed
                && f.ends_with("__bidx")
                && facts["resources"][res]["fields"].get(f.strip_suffix("__bidx").unwrap()).and_then(|fd| fd.get("encrypted")).is_some());
        if !is_allowed {
            return rej("WIRE.FIELD_NOT_EXPOSED", format!("`{res}.{f}`는 생성 계약에 없음"));
        }
        row.push((f.clone(), literal(facts, res, f, v, wire)?));
    }
    Ok(row)
}

/// 묶음의 `refs`와 `target.created`를 DB에 닿기 전에 모두 판정한다(P0-A 규칙 ①~⑥, 검토 A-1).
/// 결과는 연산마다 하나이고 실행(`bundle_run`)은 이것을 그대로 따른다.
pub fn bundle_plan<'a>(facts: &'a Value, ops: &'a [Value], knobs: &Knobs, wire: IdWire) -> Result<Vec<OpPlan<'a>>, Reject> {
    bundle_plan_with_bound(facts, ops, knobs, wire).map(|(plan, _)| plan)
}

/// The same validated plan and conservative target-row budget used by execution.
/// The budget counts requested target slots, not actual changed rows or effects.
pub fn bundle_plan_with_bound<'a>(facts: &'a Value, ops: &'a [Value], knobs: &Knobs, wire: IdWire) -> Result<(Vec<OpPlan<'a>>, usize), Reject> {
    let (composes, rows) = composite::plan_admission_with_context(facts, ops, wire, bundle_compose_plan)?;
    let mut plan: Vec<OpPlan<'a>> = Vec::with_capacity(ops.len());
    let mut composes = composes.into_iter();
    for (at, op) in ops.iter().enumerate() {
        let m = op.as_object().ok_or(bad("연산은 객체"))?;
        let mut this = OpPlan { apply: None, target: None, target_created: None, create: None, compose: composes.next().flatten() };
        if m.contains_key("apply") {
            keys(m, &["apply", "target", "values", "expect", "input"], "apply 요청")?;
            let name = m.get("apply").and_then(Value::as_str).unwrap_or("");
            let (res, tr, ex) = exposed(facts, name)?;
            refuse_internal(ex, knobs, m)?;
            let target_access_allow =
                validate_target_access_allow(ex, &facts["resources"][res]["transitions"][tr], m.get("target").unwrap_or(&Value::Null))?;
            let created = m.get("target").and_then(|t| t.as_object()).filter(|t| t.contains_key("created"));
            if let Some(tg) = created {
                this.target_created = Some(created_target_index(facts, ops, at, res, ex, tg)?);
            } else {
                this.target = Some(parse_target(facts, res, ex, m.get("target").unwrap_or(&Value::Null), wire)?);
            }
            // This is only structural/type validation. All row authorization,
            // locking and execution-time checks still run inside the transaction.
            let input = apply_input(facts, res, tr, m, wire)?;
            this.apply = Some(PreparedApply { res, tr, ex, input, target_access_allow });
        } else if this.compose.is_none() {
            keys(m, &["create", "values", "refs"], "create 연산")?;
            let res = m.get("create").and_then(Value::as_str).unwrap_or("");
            let ec = &facts["resources"][res]["exposeCreate"];
            if ec.is_null() {
                return rej("WIRE.NOT_EXPOSED", format!("`{res}` 생성은 공개되지 않음"));
            }
            let vals = m.get("values").and_then(Value::as_object).ok_or(bad("values 객체 필요"))?;
            let literals = create_literals(facts, res, vals, wire, knobs.seal.is_some() && knobs.generate_ids)?;
            let mut create = PreparedCreate { res, literals, refs: vec![] };
            if let Some(refs) = m.get("refs") {
                create.refs = created_ref_fields(facts, ops, at, res, vals, refs)?;
            }
            this.create = Some(create);
        }
        plan.push(this);
    }
    Ok((plan, rows))
}

#[cfg(test)]
mod bundle_preflight_tests {
    use super::*;

    #[test]
    fn bulk_ids_preserve_request_order_and_detect_normalized_duplicates() {
        let facts = spike_v1_fixture::load_str("actor principal resource Item { fields { id: Id } }", spike_v1_fixture::Form::A).unwrap().execution;
        let expected = vec![EntityId::Number(9), EntityId::Number(2), EntityId::Number(5)];
        for (wire, values) in
            [(IdWire::Legacy, json!(["09", "2", "5"])), (IdWire::DecimalString, json!(["9", "2", "5"])), (IdWire::SafeNumber, json!([9, 2, 5]))]
        {
            assert_eq!(parse_ids(&facts, "Item", &values, 3, wire).unwrap(), expected);
            assert_eq!(parse_ids(&facts, "Item", &values, 2, wire).unwrap_err().code, "WIRE.BULK_LIMIT");
        }
        for (wire, values) in [(IdWire::Legacy, json!(["9", "09"])), (IdWire::DecimalString, json!(["9", "9"])), (IdWire::SafeNumber, json!([9, 9]))]
        {
            assert_eq!(parse_ids(&facts, "Item", &values, 2, wire).unwrap_err().code, "WIRE.DUPLICATE_TARGET");
        }
    }

    #[test]
    fn all_bundle_items_have_structural_and_target_validation_before_execution() {
        let source = "actor principal resource Item { fields { id: Id; n: Int(0..99) } rows read when true \
            expose create { fields n; allow actor != null } \
            transition inc { input { qty: Int(1..9) }; from true; allow actor != null; to n = n + input.qty } \
            expose apply inc { target id; bulk maxRows 3 } }";
        let facts = spike_v1_fixture::load_str(source, spike_v1_fixture::Form::A).unwrap().execution;
        let knobs = Knobs::default();
        let create = json!({"create":"Item","values":{"n":1}});
        let good = json!({"apply":"Item.inc","target":{"created":0},"input":{"qty":1}});
        let ops = [create.clone(), good, json!({"apply":"Item.inc","target":{"ids":["3","2"]},"input":{"qty":2}})];
        let plan = bundle_plan(&facts, &ops, &knobs, IdWire::DecimalString).unwrap();
        assert!(plan[0].create.is_some());
        assert_eq!(plan[1].target_created, Some(0));
        assert!(plan[1].target.is_none());
        assert!(matches!(&plan[2].target, Some(TargetSpec::Ids(ids)) if ids == &vec![EntityId::Number(3), EntityId::Number(2)]));
        let rows = bundle_target_rows(&facts, &plan);
        assert_eq!(rows.keys().copied().collect::<Vec<_>>(), vec![("Item", EntityId::Number(2)), ("Item", EntityId::Number(3))]);
        let locks = bundle_reference_locks(&facts, &plan, &knobs);
        assert!(!locks.for_create(0, "Item", EntityId::Number(2)).is_empty());
        assert!(locks.for_create(0, "Item", EntityId::Number(1)).is_empty());
        for (bad_op, code) in [
            (json!({"apply":"Item.inc","target":{"ids":["1","1"]},"input":{"qty":1}}), "WIRE.DUPLICATE_TARGET"),
            (json!({"apply":"Item.inc","target":{"ids":["1"]},"input":{"qty":0}}), "WIRE.BAD_VALUE"),
            (json!({"apply":"Item.inc","target":{"ids":["1"]}}), "WIRE.BAD_VALUE"),
            (json!({"apply":"Item.unknown","target":{"ids":["1"]}}), "WIRE.NOT_EXPOSED"),
            (json!({"create":"Item","values":[]}), "WIRE.BAD_REQUEST"),
            (json!({"create":"Item","values":{"n":100}}), "WIRE.BAD_VALUE"),
            (json!({"create":"Item","values":{"hidden":1}}), "WIRE.FIELD_NOT_EXPOSED"),
            (json!({"create":"Unknown","values":{}}), "WIRE.NOT_EXPOSED"),
            (json!({"apply":"Item.inc","create":"Item","target":{"ids":["1"]},"input":{"qty":1}}), "WIRE.UNKNOWN_KEY"),
        ] {
            let ops = [create.clone(), bad_op];
            assert_eq!(bundle_plan(&facts, &ops, &knobs, IdWire::DecimalString).err().unwrap().code, code);
        }
        assert!(bundle_plan(&facts, &[], &knobs, IdWire::DecimalString).is_err());
        let oversized = vec![create; BUNDLE_MAX_OPS + 1];
        assert_eq!(bundle_plan(&facts, &oversized, &knobs, IdWire::DecimalString).err().unwrap().code, "WIRE.BULK_LIMIT");
    }
}

/// Write locks a later operation will need on rows an earlier create references, keyed by the operation that needs them.
struct ReferenceLocks<'a> {
    /// Rows a later `target.ids` apply or `compose` names: (resource, id) → (last operation needing it, strongest lock).
    rows: BTreeMap<(&'a str, EntityId), (usize, &'static str)>,
    /// A later `target.where` apply finds its rows by query, so any row of the resource may be one: resource → same pair.
    resources: BTreeMap<&'a str, (usize, &'static str)>,
}

fn reserve<K: Ord>(locks: &mut BTreeMap<K, (usize, &'static str)>, key: K, index: usize, lock: &'static str) {
    locks
        .entry(key)
        .and_modify(|(last, strongest): &mut (usize, &str)| {
            *last = index;
            if lock == " FOR UPDATE OF t" {
                *strongest = lock;
            }
        })
        .or_insert((index, lock));
}

impl ReferenceLocks<'_> {
    /// The lock the create at `at` takes on the row it references, so the update that follows finds the row already locked.
    fn for_create(&self, at: usize, resource: &str, id: EntityId) -> &'static str {
        let rows = self.rows.get(&(resource, id)).filter(|(last, _)| at < *last);
        let resources = self.resources.get(resource).filter(|(last, _)| at < *last);
        match (rows, resources) {
            (None, None) => "",
            (Some((_, lock)), None) | (None, Some((_, lock))) => lock,
            (Some((_, row)), Some((_, resource))) => {
                if *row == " FOR UPDATE OF t" || *resource == " FOR UPDATE OF t" {
                    " FOR UPDATE OF t"
                } else {
                    row
                }
            }
        }
    }
}

/// A create policy can take FOR SHARE on a referenced row that a later apply or compose will update.
/// Reserve the write lock in the existing visibility query, before evaluating that create policy.
/// Keep each operation's checks and writes in the requested order.
fn bundle_reference_locks<'a>(facts: &Value, plan: &[OpPlan<'a>], knobs: &Knobs) -> ReferenceLocks<'a> {
    let mut locks = ReferenceLocks { rows: BTreeMap::new(), resources: BTreeMap::new() };
    if knobs.skip_row_lock || knobs.skip_policy_lock {
        return locks;
    }
    let Some(first_create) = plan.iter().position(|op| op.create.is_some()) else { return locks };
    for (index, op) in plan.iter().enumerate().skip(first_create + 1) {
        if let Some(composed) = &op.compose {
            let transitions: Vec<&str> = composed.steps.iter().filter_map(Step::transition_name).collect();
            let lock = row_lock(facts, composed.res, &transitions);
            for id in &composed.ids {
                reserve(&mut locks.rows, (composed.res, *id), index, lock);
            }
            continue;
        }
        let Some(apply) = &op.apply else { continue };
        let lock = row_lock(facts, apply.res, &[apply.tr]);
        match &op.target {
            Some(TargetSpec::Ids(ids)) => {
                for id in ids {
                    reserve(&mut locks.rows, (apply.res, *id), index, lock);
                }
            }
            Some(TargetSpec::Where(_)) => reserve(&mut locks.resources, apply.res, index, lock),
            None => {}
        }
    }
    locks
}

/// Explicit rows named by the validated bundle plan, with their strongest
/// required lock. Dynamic where and created targets are resolved during execution.
fn bundle_target_rows<'a>(facts: &Value, plan: &[OpPlan<'a>]) -> BTreeMap<(&'a str, EntityId), &'static str> {
    let mut rows: BTreeMap<(&str, EntityId), &'static str> = BTreeMap::new();
    let mut add = |key: (&'a str, EntityId), lock: &'static str| {
        let strongest = rows.entry(key).or_insert(lock);
        if lock == " FOR UPDATE OF t" {
            *strongest = lock;
        }
    };
    for op in plan {
        if let Some(composed) = &op.compose {
            let transitions: Vec<&str> = composed.steps.iter().filter_map(Step::transition_name).collect();
            let lock = row_lock(facts, composed.res, &transitions);
            for id in &composed.ids {
                add((composed.res, *id), lock);
            }
        } else if let (Some(apply), Some(TargetSpec::Ids(ids))) = (&op.apply, &op.target) {
            let lock = row_lock(facts, apply.res, &[apply.tr]);
            for id in ids {
                add((apply.res, *id), lock);
            }
        }
    }
    rows
}

/// E9: 묶음이 이름 붙인 행이 둘 이상이면 시작할 때 `(resource, id)` 순서로 미리 잠근다. 연산은 배열 순서로 실행한다.
/// 같은 행들을 서로 다른 순서로 건드리는 묶음이 동시에 와도 모두 같은 순서로 잠그므로 서로 기다리다 교착하지 않는다.
/// 바뀌는 것은 잠그는 시점뿐이다. 연산 실행·판정·거절 순서와 결과는 그대로다: 행 정책(`rows read`)을 걸어 안 보이는 행은 잠그지도
/// 기다리지도 않고(각 연산의 `judge`와 같은 규칙), 없거나 안 보이는 행은 건너뛰어 그 연산이 자기 차례에 `MISSING_TARGET`을 낸다.
/// 잠금 모드는 연산이 나중에 요구하는 것 중 가장 강한 것이라 더 강하게 잠그지 않는다.
async fn lock_bundle_targets(tx: &Transaction<'_>, facts: &Value, plan: &[OpPlan<'_>], caller: &Caller, knobs: &Knobs) -> Result<(), Reject> {
    if knobs.skip_row_lock {
        return Ok(());
    }
    let rows = bundle_target_rows(facts, plan);
    // 행이 하나뿐이면 순서가 없으니 기존 동작을 그대로 둔다(잠금 시점도 바꾸지 않는다).
    if rows.len() < 2 {
        return Ok(());
    }
    // 같은 resource에서 같은 잠금 모드가 이어지는 구간을 한 문장으로 잠근다. 구간 사이에서도 `(resource, id)` 순서를 지킨다.
    let mut groups: Vec<(&str, Vec<EntityId>, &'static str)> = vec![];
    for (&(res, id), &lock) in &rows {
        match groups.last_mut() {
            Some((last_res, ids, last_lock)) if *last_res == res && *last_lock == lock => ids.push(id),
            _ => groups.push((res, vec![id], lock)),
        }
    }
    drop(rows);
    for (res, ids, lock) in groups {
        let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
        let env = Env { this: Some(("t".into(), res.to_string())), ..Default::default() };
        let vis = cx.cond(&facts["resources"][res]["rowRead"], &env).map_err(internal)?;
        let p = cx.params.bind(Some(id_array(&ids)), id_array_cast(facts, res));
        let sql = format!("SELECT t.id FROM {} t WHERE t.id = ANY({p}) AND {vis} ORDER BY t.id{lock}", table(res));
        let params = cx.params.values.clone();
        typed_query(tx, sql.as_str(), &params).await.map_err(|e| db_err("묶음 대상 선잠금", e))?;
    }
    Ok(())
}

async fn bundle_run(
    tx: &Transaction<'_>,
    facts: &Value,
    plan: Vec<OpPlan<'_>>,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<BundleResult, Reject> {
    let mut out = BundleResult { applied: vec![], created: 0, created_rows: vec![], ops: vec![] };
    // A nested compose's operation grants must be checked before even
    // waiting on its business rows in this bundle's common pre-lock pass.
    for op in &plan {
        if let Some(composed) = &op.compose {
            gate_compose_delegation(tx, composed, knobs).await?;
        }
    }
    // Consent is an operator-declared operation precondition, independent
    // of target rows. Check it after the grant pass but before pre-locks.
    for op in &plan {
        if let Some(composed) = &op.compose {
            gate_compose_consent(tx, composed, caller, knobs).await?;
        }
    }
    let reference_locks = bundle_reference_locks(facts, &plan, knobs);
    lock_bundle_targets(tx, facts, &plan, caller, knobs).await?;
    let mut made: Vec<Option<EntityId>> = Vec::with_capacity(plan.len());
    for (at, op) in plan.into_iter().enumerate() {
        let (applied_at, created_at) = (out.applied.len(), out.created_rows.len());
        let kind = if let Some(apply) = op.apply {
            if knobs.seal.is_some() {
                sealed::reject_sealed_assignments(facts, apply.res, apply.tr, Some(&apply.input))?;
            }
            let target = match (op.target, op.target_created) {
                (Some(target), None) => target,
                (None, Some(i)) => TargetSpec::Ids(vec![made[i].ok_or_else(|| internal("created 참조가 가리키는 연산에 id가 없음"))?]),
                _ => return Err(internal("invalid prepared apply target")),
            };
            out.applied.push(execute_prepared_apply(tx, facts, &apply, &target, caller, knobs).await?);
            made.push(None);
            "apply"
        } else if let Some(mut composed) = op.compose {
            if let Some(index) = composed.target_created.take() {
                // The earlier direct INSERT returned the real typed identity,
                // and already owns the row lock. No placeholder ID was admitted.
                let id = made[index].ok_or_else(|| internal("created compose reference has no id"))?;
                if !composed.ids.is_empty() {
                    return Err(internal("created compose target also contains explicit ids"));
                }
                composed.ids.push(id);
            }
            let result = compose_exec(tx, facts, &composed, caller, knobs, wire).await?;
            out.applied.extend(result.applied);
            out.created += result.created;
            out.created_rows.extend(result.created_rows);
            made.push(None);
            "compose"
        } else if let Some(create) = op.create {
            let PreparedCreate { res, literals: mut row, refs } = create;
            let derived_fields: BTreeSet<String> = refs.iter().map(|(field, _, _)| field.clone()).collect();
            for (field, i, referenced) in refs {
                let id = made[i].ok_or_else(|| internal("created 참조가 가리키는 연산에 id가 없음"))?;
                row.push((field, Src::Lit(id.to_string(), id_kind(facts, referenced))));
            }
            let id = create_row(
                tx, facts, res, &row, caller, knobs,
                |referenced, id| reference_locks.for_create(at, referenced, id),
                |field| !derived_fields.contains(field),
            ).await?;
            out.created += 1;
            out.created_rows.push((res.to_string(), id));
            made.push(id);
            "create"
        } else {
            return Err(internal("invalid prepared bundle operation"));
        };
        out.ops.push(OpSpan { kind, applied: applied_at..out.applied.len(), created: created_at..out.created_rows.len() });
    }
    Ok(out)
}

fn path_text(p: &Value) -> Option<String> {
    // facts의 출처가 경로가 아니면(의미 검사가 막지만) 비교 대상에서 뺀다. panic하지 않는다(R3-06).
    Some(p["path"]["segs"].as_array()?.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("."))
}

/// W1: 호출자가 대상 목록과 항목별 단계를 조합한다. 허용 단계·값 출처는 서버의 expose compose가 정한다.
pub async fn compose(db: &mut Client, facts: &Value, req: &Value, caller: &Caller, knobs: &Knobs) -> Result<BundleResult, Reject> {
    let serializable = compose_needs_serializable(facts, req);
    with_deadline(|ctl| async move {
        let mut attempt = 0;
        let retry_knobs = Knobs { pause_after_lock_ms: 0, pause_before_commit_ms: 0, ..knobs.clone() };
        loop {
            match compose_once(&mut *db, facts, req, caller, if attempt == 0 { knobs } else { &retry_knobs }, ctl.clone(), serializable).await {
                Err(e) if retry_owned_transaction(&e, attempt) => {
                    attempt += 1;
                    retry_backoff(attempt).await;
                }
                other => return other,
            }
        }
    })
    .await
}

/// 조합 요청을 트랜잭션 전에 해석하고 허용 단계·값 출처·크기를 모두 검사한다.
pub fn compose_plan<'a>(facts: &'a Value, req: &'a Value, wire: IdWire) -> Result<ComposePlan<'a>, Reject> {
    compose_plan_with_created(facts, req, wire, None)
}

/// Only a nested bundle may resolve one earlier direct create as its target.
/// Reuse the ordinary created-slot resolver; never infer or synthesize an id.
fn bundle_compose_plan<'a>(facts: &'a Value, ops: &'a [Value], at: usize, req: &'a Value, wire: IdWire) -> Result<ComposePlan<'a>, Reject> {
    let Some(targets) = req.get("targets").and_then(Value::as_object).filter(|t| t.contains_key("created")) else {
        return compose_plan(facts, req, wire);
    };
    let res = req.get("compose").and_then(Value::as_str).unwrap_or("");
    if facts["resources"][res]["exposeCompose"].is_null() {
        return rej("WIRE.NOT_EXPOSED", format!("`{res}` compose is not exposed"));
    }
    if targets.len() != 1 {
        return rej("WIRE.BAD_VALUE", "targets.created cannot be combined with ids or other target forms");
    }
    let (index, made) = resolve_created(facts, ops, at, &Value::Object(targets.clone()), "targets.created")?;
    if made != res {
        return rej("WIRE.TYPE_MISMATCH", format!("targets.created resolves `{made}`, not `{res}`"));
    }
    compose_plan_with_created(facts, req, wire, Some(index))
}

fn compose_plan_with_created<'a>(facts: &'a Value, req: &'a Value, wire: IdWire, target_created: Option<usize>) -> Result<ComposePlan<'a>, Reject> {
    let o = req.as_object().ok_or(bad("요청은 객체"))?;
    keys(o, &["compose", "targets", "steps"], "조합 요청")?;
    let res = o.get("compose").and_then(Value::as_str).unwrap_or("");
    let cp = &facts["resources"][res]["exposeCompose"];
    if cp.is_null() {
        return rej("WIRE.NOT_EXPOSED", format!("`{res}` 조합은 공개되지 않음"));
    }
    let res = facts["resources"].as_object().unwrap().keys().find(|k| *k == res).unwrap().as_str();
    let bulk = cp["bulkMaxRows"].as_i64().unwrap_or(1);
    let tg = o.get("targets").and_then(Value::as_object).ok_or(bad("targets 객체 필요"))?;
    let ids = if target_created.is_some() {
        keys(tg, &["created"], "targets")?;
        if bulk < 1 {
            return rej("WIRE.BULK_LIMIT", "compose created target exceeds declared bound");
        }
        Vec::new()
    } else {
        keys(tg, &["ids"], "targets")?;
        parse_ids(facts, res, tg.get("ids").unwrap_or(&Value::Null), bulk, wire)?
    };
    let target_count = if target_created.is_some() { 1 } else { ids.len() };
    let steps = o.get("steps").and_then(Value::as_array).ok_or(bad("steps 배열 필요"))?;
    if steps.is_empty() {
        return Err(bad("steps에 단계가 하나는 있어야 함"));
    }
    if steps.len() > COMPOSE_MAX_STEPS {
        return rej("WIRE.BULK_LIMIT", format!("조합의 단계 {}개 > 상한 {COMPOSE_MAX_STEPS}", steps.len()));
    }
    // 단계마다 대상 행 전체를 건드리므로 행 수는 대상 수 × 단계 수다.
    composite::compose_row_bound(target_count, steps.len())?;
    let mut plan = vec![];
    for st in steps {
        let m = st.as_object().ok_or(bad("단계는 객체"))?;
        if let Some(t) = m.get("transition").and_then(Value::as_str) {
            let declared_patch = cp["patchTransitions"].get(t).is_some();
            if declared_patch {
                keys(m, &["transition", "on", "values"], "transition 단계")?;
            } else {
                keys(m, &["transition", "on"], "transition 단계")?;
            }
            let on_self = match m.get("on") {
                None => false,
                Some(Value::String(on)) if on == "targets" => false,
                Some(Value::String(on)) if on == "self" && !cp["selfRow"].is_null() => true,
                _ => return rej("WIRE.STEP_NOT_ALLOWED", "on은 targets 또는 계약에 selfRow가 있을 때 self"),
            };
            let allowed = cp["transitions"].as_array().unwrap();
            let Some(t) = allowed.iter().filter_map(Value::as_str).find(|x| *x == t) else {
                return rej("WIRE.STEP_NOT_ALLOWED", format!("전이 `{t}`는 조합 계약에 없음"));
            };
            // Defense in depth: sema already rejects an internal transition in a public compose.
            // Never let a stale or hand-built facts document turn that into public access.
            if facts["resources"][res]["exposeApply"][t]["internal"] == true {
                return rej("WIRE.NOT_EXPOSED", format!("`{res}.{t}`는 공개된 쓰기 동작이 아님"));
            }
            // Legacy parameterless steps keep exactly the old admission.
            // The new explicit patch declaration validates ordinary apply
            // values and its own target bound before any row is locked.
            if declared_patch {
                if on_self {
                    return rej("WIRE.STEP_NOT_ALLOWED", "compose patch steps apply only to explicit targets");
                }
                let exposure = composite::validate_patch_step(facts, res, t)?;
                let step_bulk =
                    exposure["bulkMaxRows"].as_i64().filter(|limit| *limit > 0).ok_or_else(|| bad("compose patch target bound missing"))?;
                if target_count as i64 > step_bulk {
                    return rej("WIRE.BULK_LIMIT", "compose patch target count exceeds exposed apply bound");
                }
                let input = apply_input(facts, res, t, m, wire)?;
                plan.push(Step::Patch(t, input));
            } else {
                composite::validate_transition_step(facts, res, t)?;
                plan.push(Step::Tr(t, on_self));
            }
        } else {
            keys(m, &["create", "values"], "create 단계")?;
            let target = m.get("create").and_then(Value::as_str).unwrap_or("");
            let decl = &cp["creates"][target];
            if decl.is_null() {
                return rej("WIRE.STEP_NOT_ALLOWED", format!("`{target}` 생성은 조합 계약에 없음"));
            }
            let target = cp["creates"].as_object().unwrap().keys().find(|k| *k == target).unwrap().as_str();
            let allowed_fields = &facts["resources"][target]["exposeCreate"]["fields"];
            let mut vals = vec![];
            for (f, v) in m.get("values").and_then(Value::as_object).ok_or(bad("values 객체 필요"))? {
                if !allowed_fields.as_array().unwrap().iter().any(|x| x == f) {
                    return rej("WIRE.FIELD_NOT_EXPOSED", format!("`{target}.{f}`는 생성 계약에 없음"));
                }
                let vo = v.as_object().ok_or(bad("값은 {item} 또는 {const}"))?;
                if vo.len() != 1 || !(vo.contains_key("item") || vo.contains_key("const")) {
                    return Err(bad("값은 {item} 또는 {const} 하나만 허용"));
                }
                let fty = facts["resources"][target]["fields"][f]["ty"].as_str().unwrap();
                if let Some(p) = vo.get("item").and_then(Value::as_str) {
                    // 값은 서버가 선언한 출처 경로에서만 온다. 호출자가 임의 경로로 숨은 값을 옮기지 못하게 한다.
                    let Some(src) = decl["sources"].as_array().unwrap().iter().find(|s| path_text(s).as_deref() == Some(p)) else {
                        return rej("WIRE.VALUE_SOURCE_NOT_ALLOWED", format!("출처 `{p}`는 조합 계약에 없음"));
                    };
                    let sty = src["ty"].as_str().unwrap();
                    if !spike_v1_fixture::contract_metadata::compose_source_assignable(sty, fty) {
                        return rej("WIRE.TYPE_MISMATCH", format!("`{p}`({sty})를 `{target}.{f}`({fty})에 넣을 수 없음"));
                    }
                    vals.push((f.clone(), Value::Null, Some(src.clone())));
                } else if let Some(c) = vo.get("const") {
                    // 참조 필드는 상수로 받지 않는다. 대상 행에서 온 값만 연결할 수 있다.
                    if fty.starts_with("Ref<") || fty.starts_with("Id<") {
                        return rej("WIRE.VALUE_SOURCE_NOT_ALLOWED", format!("참조 필드 `{f}`는 상수로 줄 수 없음"));
                    }
                    // Validate every constant before any target is locked or modified.
                    literal(facts, target, f, c, wire)?;
                    vals.push((f.clone(), c.clone(), None));
                } else {
                    return Err(bad("값은 {item} 또는 {const}"));
                }
            }
            plan.push(Step::Create(target, vals));
        }
    }
    Ok(ComposePlan { res, cp, bulk, ids, target_created, steps: plan })
}

/// 해석한 조합 요청.
pub struct ComposePlan<'a> {
    pub res: &'a str,
    pub cp: &'a Value,
    pub bulk: i64,
    pub ids: Vec<EntityId>,
    /// Only nested bundle admission may retain a validated earlier create slot.
    /// It is resolved to the real typed id before compose_exec can execute.
    pub target_created: Option<usize>,
    pub steps: Vec<Step<'a>>,
}

impl ComposePlan<'_> {
    pub fn target_count(&self) -> usize {
        if self.target_created.is_some() {
            1
        } else {
            self.ids.len()
        }
    }
}

pub enum Step<'a> {
    Tr(&'a str, bool),
    Patch(&'a str, ApplyInput),
    Create(&'a str, Vec<(String, Value, Option<Value>)>),
}

impl<'a> Step<'a> {
    pub fn transition_name(&self) -> Option<&'a str> {
        match self {
            Self::Tr(transition, _) | Self::Patch(transition, _) => Some(*transition),
            Self::Create(..) => None,
        }
    }
}

async fn compose_once(
    db: &mut Client,
    facts: &Value,
    req: &Value,
    caller: &Caller,
    knobs: &Knobs,
    ctl: Ctl,
    serializable: bool,
) -> Result<BundleResult, Reject> {
    let plan = compose_plan(facts, req, IdWire::Legacy)?;
    let tx = begin(&mut *db, serializable, ctl.started).await?;
    let out = compose_exec(&tx, facts, &plan, caller, knobs, IdWire::Legacy).await.map_err(|e| before_commit_rejection(&tx, e))?;
    refresh_write_timeout(&tx, ctl.started).await?;
    run_checks(&tx, facts, caller, knobs).await.map_err(|e| before_commit_rejection(&tx, e))?;
    commit(tx, &ctl, knobs).await?;
    Ok(out)
}

/// 쓰기 확장·HTTP 쓰기용: 호출자가 가진 트랜잭션 안에서 조합을 실행한다. 커밋 시점 검사와 커밋은 호출자가 한다.
pub async fn compose_in(
    tx: &Transaction<'_>,
    facts: &Value,
    req: &Value,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<BundleResult, Reject> {
    let plan = compose_plan(facts, req, wire)?;
    compose_exec(tx, facts, &plan, caller, knobs, wire).await
}

/// A compose source allowlist is not a perpetual row visibility grant.
/// Resolve copied references as validated literals under the current policy;
/// other declared projections keep their existing SQL expression semantics.
#[allow(clippy::too_many_arguments)] // Explicit authorization and execution context; do not reconstruct it at the callee.
async fn compose_create_row_values(
    tx: &Transaction<'_>,
    facts: &Value,
    res: &str,
    target: &str,
    id: EntityId,
    vals: &[(String, Value, Option<Value>)],
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<Vec<(String, Src)>, Reject> {
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
    cx.lock_reads = !knobs.skip_policy_lock;
    let env = Env { this: Some(("s".into(), res.to_string())), ..Default::default() };
    let vis = cx.cond(&facts["resources"][res]["rowRead"], &env).map_err(internal)?;
    let mut cols = vec!["1".to_owned()];
    let mut references = BTreeMap::new();
    for (field, _, source) in vals {
        let ty = facts["resources"][target]["fields"][field]["ty"].as_str().ok_or_else(|| internal("compose target field type missing"))?;
        if ty.trim_end_matches('?').starts_with("Ref<") {
            let path = source.as_ref().ok_or_else(|| internal("compose reference source missing"))?;
            references.insert(field.as_str(), cols.len());
            cols.push(format!("({})::text", cx.value(path, &env).map_err(internal)?));
        }
    }
    let key = cx.params.bind(Some(id.to_string()), id_kind(facts, res));
    let lock = if knobs.skip_policy_lock { "" } else { " FOR SHARE OF s" };
    let sql = format!("SELECT {} FROM {} s WHERE s.id = {key} AND {vis}{lock}", cols.join(", "), table(res));
    let rows = typed_query(tx, &sql, &cx.params.values).await.map_err(|e| write_err("compose source authorization", e))?;
    if rows.len() != 1 {
        return rej("WIRE.MISSING_TARGET", "compose source missing or invisible");
    }
    let mut result = Vec::with_capacity(vals.len());
    for (field, constant, source) in vals {
        let src = if let Some(index) = references.get(field.as_str()) {
            let value: Option<String> = rows[0].try_get(*index).map_err(|_| internal("compose reference result malformed"))?;
            literal(facts, target, field, &value.map_or(Value::Null, Value::String), IdWire::DecimalString)?
        } else if let Some(path) = source {
            Src::Item { res: res.to_string(), id, path: path.clone() }
        } else {
            literal(facts, target, field, constant, wire)?
        };
        result.push((field.clone(), src));
    }
    Ok(result)
}

/// Check the existing per-operation grant (or delegation-required marker)
/// before compose reads any root target. Do not infer a grant from the
/// compose declaration or from another step. Do not precheck any future
/// step's owner: ownership belongs to the actual row at that step.
async fn gate_compose_delegation(tx: &Transaction<'_>, plan: &ComposePlan<'_>, knobs: &Knobs) -> Result<(), Reject> {
    for step in &plan.steps {
        let (resource, operation) = match step {
            Step::Tr(t, _) | Step::Patch(t, _) => (plan.res, *t),
            Step::Create(target, _) => (*target, delegation::CREATE_OPERATION),
        };
        delegation::gate(tx, knobs.delegation.as_ref(), resource, operation).await?;
    }
    Ok(())
}

/// Consent, like operation-level delegation, is not a target-row predicate.
/// Apply every selected operation's current consent requirement after the
/// grant pass and before root-row visibility or a nested bundle pre-lock.
/// The existing per-step gate is still required: it re-evaluates the
/// current operation before judgement/creation rather than caching consent.
async fn gate_compose_consent(tx: &Transaction<'_>, plan: &ComposePlan<'_>, caller: &Caller, knobs: &Knobs) -> Result<(), Reject> {
    for step in &plan.steps {
        let (resource, operation) = match step {
            Step::Tr(t, _) | Step::Patch(t, _) => (plan.res, *t),
            Step::Create(target, _) => (*target, delegation::CREATE_OPERATION),
        };
        consent_gate::gate(tx, caller.actor_id, knobs.delegation.is_some(), resource, operation).await?;
    }
    Ok(())
}

async fn compose_exec(
    tx: &Transaction<'_>,
    facts: &Value,
    plan: &ComposePlan<'_>,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<BundleResult, Reject> {
    if plan.target_created.is_some() {
        return Err(internal("unresolved compose created target"));
    }
    let ComposePlan { res, cp, bulk, ids, .. } = plan;
    let ids: &Vec<EntityId> = ids;
    let (res, bulk) = (*res, *bulk);
    let cp: &Value = cp;
    gate_compose_delegation(tx, plan, knobs).await?;
    gate_compose_consent(tx, plan, caller, knobs).await?;
    if knobs.seal.is_some() {
        for step in &plan.steps {
            match step {
                Step::Tr(transition, _) => sealed::reject_sealed_assignments(facts, res, transition, None)?,
                Step::Patch(transition, input) => sealed::reject_sealed_assignments(facts, res, transition, Some(input))?,
                Step::Create(..) => {}
            }
        }
    }
    // 모든 대상을 먼저 잠그고 가시성을 확인한다. 같은 범위 검사는 단계별 권한 판정 뒤에 한다(R3-01).
    let scopes: Vec<Option<String>>;
    {
        let rf = &facts["resources"][res];
        let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
        cx.lock_reads = !knobs.skip_policy_lock;
        let env = Env { this: Some(("t".into(), res.to_string())), ..Default::default() };
        let vis = cx.cond(&rf["rowRead"], &env).map_err(internal)?;
        let scope =
            if cp["sameScope"].is_null() { "NULL::text".into() } else { format!("({})::text", cx.value(&cp["sameScope"], &env).map_err(internal)?) };
        let p = cx.params.bind(Some(id_array(ids)), id_array_cast(facts, res));
        let step_transitions: Vec<&str> = plan.steps.iter().filter_map(Step::transition_name).collect();
        let sql = format!(
            "SELECT t.id, {scope} FROM {} t WHERE t.id = ANY({p}) AND {vis} ORDER BY t.id{}",
            table(res),
            row_lock(facts, res, &step_transitions)
        );
        let params = cx.params.values.clone();
        let rows = typed_query(tx, sql.as_str(), &params).await.map_err(|e| db_err("대상 조회", e))?;
        let selected = rows.iter().map(|r| r.get::<_, EntityId>(0)).collect::<Vec<_>>();
        require_visible_targets(ids, &selected)?;
        scopes = rows.iter().map(|r| r.get(1)).collect();
    }
    let mut out = BundleResult { applied: vec![], created: 0, created_rows: vec![], ops: vec![] };
    for st in &plan.steps {
        match st {
            Step::Tr(t, on_self) => {
                authorize_transition(tx, caller, knobs, res, t).await?;
                let step_ids = if *on_self {
                    // 자기 행: actor를 가리키고 대상과 같은 범위의 행 하나. 없으면 대상 없음과 같게.
                    let sr = &cp["selfRow"];
                    let a_col = column(facts, res, sr["actorField"].as_str().unwrap()).unwrap();
                    let b_col = column(facts, res, sr["by"].as_str().unwrap()).unwrap();
                    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
                    // Resolve the actor through the same typed identity expression as ordinary policies:
                    // a UUID actor has an internal bigint handle but a UUID business reference.
                    let pa = cx.value(&json!({"path":{"root":"actor","segs":[]}}), &Env::default()).map_err(internal)?;
                    let pb = cx.params.bind(scopes[0].clone(), "text");
                    let sql = format!("SELECT t.id FROM {} t WHERE t.{a_col} = {pa} AND t.{b_col}::text = {pb}", table(res));
                    let params = cx.params.values.clone();
                    let rows = typed_query(tx, sql.as_str(), &params).await.map_err(|e| db_err("자기 행 조회", e))?;
                    if rows.len() != 1 {
                        return rej("WIRE.MISSING_TARGET", "같은 범위의 자기 행을 찾을 수 없음");
                    }
                    vec![rows[0].get::<_, EntityId>(0)]
                } else {
                    ids.clone()
                };
                composite::validate_transition_step(facts, res, t)?;
                authorize_transition_rows(tx, facts, knobs, res, t, step_ids.iter().copied()).await?;
                let j = judge(tx, facts, res, t, &TargetSpec::Ids(step_ids), bulk, &Value::Null, caller, false, knobs, None).await?;
                authorize_transition_rows(tx, facts, knobs, res, t, j.change.iter().chain(j.unchanged.iter()).copied()).await?;
                let decided = Caller { actor_id: caller.actor_id, now: j.now.clone() };
                let effect_targets = effect_targets_at_transition_start(tx, facts, res, t, &j.change, &decided, knobs, None).await?;
                if facts["resources"][res]["transitions"][t]["delete"] == true {
                    effects(tx, facts, res, t, &j.change, &effect_targets, &decided, knobs, None).await?;
                    delete_rows(tx, facts, res, t, &j.change, &decided, knobs, None).await?;
                } else {
                    update(tx, facts, res, t, &j.change, &decided, knobs, None).await?;
                    effects(tx, facts, res, t, &j.change, &effect_targets, &decided, knobs, None).await?;
                }
                out.applied.push(Applied { changed: j.change, unchanged: j.unchanged });
            }
            Step::Patch(transition, input) => {
                let exposure = composite::validate_patch_step(facts, res, transition)?;
                let prepared = PreparedApply { res, tr: transition, ex: exposure, input: input.clone(), target_access_allow: false };
                let target = TargetSpec::Ids(ids.clone());
                out.applied.push(execute_prepared_apply(tx, facts, &prepared, &target, caller, knobs).await?);
            }
            Step::Create(target, vals) => {
                for id in ids {
                    let row = compose_create_row_values(tx, facts, res, target, *id, vals, caller, knobs, wire).await?;
                    let created = create_row(
                        tx, facts, target, &row, caller, knobs, |_, _| "",
                        |field| vals.iter().any(|(name, _, source)| name == field && source.is_none()),
                    ).await?;
                    out.created += 1;
                    out.created_rows.push((target.to_string(), created));
                }
            }
        }
    }
    composite::validate_scope(cp, &scopes)?;
    Ok(out)
}

/// 쓰기 확장(V4)용: 호출자가 가진 트랜잭션 안에서 공개 전이 하나를 실행한다. 커밋은 호출자가 한다.
pub async fn apply_in(tx: &Transaction<'_>, facts: &Value, req: &Value, caller: &Caller, knobs: &Knobs) -> Result<Applied, Reject> {
    let o = req.as_object().ok_or(bad("요청은 객체"))?;
    apply_op(tx, facts, o, caller, knobs, IdWire::Legacy, None).await
}

pub async fn apply_in_with_wire(
    tx: &Transaction<'_>,
    facts: &Value,
    req: &Value,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<Applied, Reject> {
    let o = req.as_object().ok_or(bad("요청은 객체"))?;
    apply_op(tx, facts, o, caller, knobs, wire, None).await
}

/// 쓰기 확장(V4)용: 이 트랜잭션이 쓴 행의 사후조건 검사.
pub async fn checks_in(tx: &Transaction<'_>, facts: &Value, caller: &Caller, knobs: &Knobs) -> Result<(), Reject> {
    run_checks(tx, facts, caller, knobs).await
}

/// 커밋 오류 분류(지연 제약 위반 등)를 쓰기 확장에서도 같게 쓴다.
pub fn classify_write_error(stage: &str, e: tokio_postgres::Error) -> Reject {
    write_err(stage, e)
}

/// UUID-aware audit keeps numeric deployments unchanged; mixed identities are stored losslessly as text.
pub fn audit_ddl_with_uuid(schema: &str) -> String {
    audit_ddl(schema)
        .replace("target_id bigint NOT NULL", "target_id text NOT NULL")
        .replace(" COMMIT", &format!(" ALTER TABLE {schema}.aip_audit ALTER COLUMN target_id TYPE text USING target_id::text; COMMIT"))
}

#[cfg(test)]
mod reserved_column_tests {
    use super::column;
    use serde_json::json;

    #[test]
    fn write_column_quotes_postgres_reserved_field_names() {
        let words = ["grant", "order", "group", "limit", "check", "user", "table", "column", "default", "offset", "select", "desc", "from", "where"];
        let mut fields = serde_json::Map::new();
        for word in words {
            fields.insert(word.to_string(), json!({"ty": "Text"}));
        }
        fields.insert("name".to_string(), json!({"ty": "Text"}));
        fields.insert("owner".to_string(), json!({"ty": "Ref<Member>"}));
        let facts = json!({"resources": {"Item": {"fields": fields}}});

        for word in words {
            assert_eq!(column(&facts, "Item", word).as_deref(), Some(&format!("\"{word}\"")[..]), "{word}");
        }
        assert_eq!(column(&facts, "Item", "name").as_deref(), Some("name"));
        assert_eq!(column(&facts, "Item", "owner").as_deref(), Some("owner_id"));
        assert_eq!(column(&facts, "Item", "from").as_deref(), Some("\"from\""));
        assert_eq!(column(&facts, "Item", "where").as_deref(), Some("\"where\""));
    }
}

#[cfg(test)]
mod compose_policy_boundary_tests {
    use super::*;

    fn facts() -> Value {
        json!({"resources":{
            "Item":{
                "fields":{"id":{"ty":"Id<Item>"},"name":{"ty":"Text"}},
                "exposeApply":{"touch":{"internal":false},"secret":{"internal":true}},
                "exposeCompose":{"bulkMaxRows":2,"transitions":["touch","secret"],"creates":{"Note":{"sources":[]}}}
            },
            "Note":{"fields":{"name":{"ty":"Text"}},"exposeCreate":{"fields":["name"]}}
        }})
    }

    fn request(step: Value) -> Value {
        json!({"compose":"Item","targets":{"ids":["1"]},"steps":[step]})
    }

    #[test]
    fn compose_does_not_default_a_malformed_on_or_accept_an_internal_transition() {
        let facts = facts();
        for step in [json!({"transition":"touch","on":null}), json!({"transition":"touch","on":1}), json!({"transition":"touch","on":false})] {
            assert!(matches!(compose_plan(&facts, &request(step), IdWire::DecimalString), Err(e) if e.code == "WIRE.STEP_NOT_ALLOWED"));
        }
        assert!(
            matches!(compose_plan(&facts, &request(json!({"transition":"secret"})), IdWire::DecimalString), Err(e) if e.code == "WIRE.NOT_EXPOSED")
        );
        assert!(compose_plan(&facts, &request(json!({"transition":"touch","on":"targets"})), IdWire::DecimalString).is_ok());
        assert!(compose_plan(&facts, &request(json!({"transition":"touch"})), IdWire::DecimalString).is_ok());
    }

    #[test]
    fn compose_value_has_exactly_one_source() {
        let facts = facts();
        for value in [json!({"const":"hello","item":"this.name"}), json!({"const":"hello","extra":true}), json!({})] {
            assert!(
                matches!(compose_plan(&facts, &request(json!({"create":"Note","values":{"name":value}})), IdWire::DecimalString), Err(e) if e.code == "WIRE.BAD_REQUEST")
            );
        }
        assert!(compose_plan(&facts, &request(json!({"create":"Note","values":{"name":{"const":"hello"}}})), IdWire::DecimalString).is_ok());
    }
}

#[cfg(test)]
mod compose_reauthorization_boundary_tests {
    use super::*;

    #[test]
    fn duplicate_rejudgment_identities_do_not_pass_the_lock_fence() {
        let a = EntityId::Number(1);
        let b = EntityId::Number(2);
        assert!(ensure_rejudged_targets_locked(&[a, b], &[b]).is_ok());
        assert!(ensure_rejudged_targets_locked(&[a, a], &[a]).is_err());
        assert!(ensure_rejudged_targets_locked(&[a, b], &[a, a]).is_err());
        assert!(ensure_rejudged_targets_locked(&[a], &[b]).is_err());
    }
}

#[cfg(test)]
mod named_predicate_cross_path_tests {
    use super::*;
    use spike_v1_fixture::{load_str, Form};
    use spike_v2_read::{
        plan::{plan_operation_authorization_in, plan_read_in},
        sqlgen::Dialect,
    };

    const SOURCE: &str = r#"
resource Member { fields { id: Id; suspended: Bool? } }
actor Member
predicate suspended(m: Member) = m.suspended
predicate nested(m: Member) = suspended(m)
resource Note {
 fields { id: Id; body: Text; archived: Bool }
 rows read when __POLICY__
 transition archive { allow __POLICY__ from not archived to archived = true }
 expose read { select id, body; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
 expose apply archive { target id; bulk maxRows 1 }
}
operation job inspect {
 input { text: Text }
 output { length: Int }
 allow __POLICY__
 effect none
 deadline 10s
 implementation "jobs.inspect"
}
"#;
    fn check_path(which: &str) {
        for actor_id in [None, Some(1)] {
            let caller = Caller { actor_id, now: "2026-10-13T00:00:00Z".into() };
            let mut reads = vec![];
            let mut jobs = vec![];
            let mut writes = vec![];
            for policy in ["not actor.suspended", "not suspended(actor)", "not nested(actor)"] {
                let facts = load_str(&SOURCE.replace("__POLICY__", policy), Form::A).unwrap_or_else(|e| panic!("{policy}: {e:?}")).execution;
                for dialect in [Dialect::Postgres, Dialect::MySql] {
                    let read = plan_read_in(
                        dialect,
                        &facts,
                        &json!({"read":"Note","select":["id","body"],"sort":[{"field":"id"}]}),
                        &caller,
                        IdWire::Legacy,
                    )
                    .unwrap();
                    let job =
                        plan_operation_authorization_in(dialect, &facts, "inspect", &json!({"text":"fixture"}), &caller, IdWire::Legacy).unwrap();
                    reads.push((read.sql, read.params, read.deps));
                    jobs.push((job.sql, job.params, job.deps));
                }
                for locked in [false, true] {
                    let (sql, params) = judge_query(
                        &facts,
                        "Note",
                        "archive",
                        &TargetSpec::Ids(vec![EntityId::Number(10)]),
                        1,
                        &Value::Null,
                        actor_id,
                        &caller.now,
                        locked,
                        false,
                        &Knobs::default(),
                        None,
                    )
                    .unwrap();
                    writes.push((sql, params));
                }
            }
            for (path, modes) in [("read", &reads), ("job", &jobs)] {
                if which != path {
                    continue;
                }
                for offset in [0, 1] {
                    assert!(modes[offset].0.contains(" IS FALSE)"));
                    assert_eq!(modes[offset], modes[offset + 2]);
                    assert_eq!(modes[offset], modes[offset + 4]);
                }
            }
            if which != "write" {
                continue;
            }
            for offset in [0, 1] {
                assert_eq!(writes[offset].0.matches(" IS FALSE)").count(), 3);
                assert_eq!(writes[offset], writes[offset + 2]);
                assert_eq!(writes[offset], writes[offset + 4]);
            }
        }
    }
    #[test]
    fn read_plan_preserves_alias_policy() {
        check_path("read");
    }
    #[test]
    fn job_auth_plan_preserves_alias_policy() {
        check_path("job");
    }
    #[test]
    fn write_judgment_preserves_alias_policy() {
        check_path("write");
    }
}

#[cfg(test)]
mod keyed_target_access_tests {
    use super::*;
    use spike_v1_fixture::{load_str, Form};

    fn facts() -> Value {
        load_str(
            "resource Member { fields { id: Id } } actor Member resource Note { fields { id: Id; deleted: Bool } rows read when false transition remove { allow true; from deleted = false; delete } expose apply remove { target id; bulk maxRows 1; targetAccess allow } }",
            Form::A,
        )
        .unwrap_or_else(|errors| panic!("{errors:?}"))
        .execution
    }

    #[test]
    fn explicit_delete_allow_replaces_only_the_target_row_read_gate() {
        let facts = facts();
        let query = judge_query(
            &facts,
            "Note",
            "remove",
            &TargetSpec::Ids(vec![1.into()]),
            1,
            &Value::Null,
            None,
            "2026-11-07T00:00:00Z",
            true,
            true,
            &Knobs::default(),
            None,
        )
        .unwrap()
        .0;
        assert!(query.contains("WHERE t.id = ANY($2::text::bigint[]) AND TRUE ORDER BY t.id"), "{query}");
        assert!(!query.contains("AND FALSE"), "rowRead=false must not gate explicit allow deletes: {query}");
        assert!(query.contains("FOR UPDATE OF t"), "target locking remains: {query}");

        let legacy_query = judge_query(
            &facts,
            "Note",
            "remove",
            &TargetSpec::Ids(vec![EntityId::Number(1)]),
            1,
            &Value::Null,
            None,
            "2026-11-07T00:00:00Z",
            true,
            false,
            &Knobs::default(),
            None,
        )
        .unwrap()
        .0;
        assert!(
            legacy_query.contains("WHERE t.id = ANY($2::text::bigint[]) AND FALSE ORDER BY t.id"),
            "omitting the opt-in keeps rowRead semantics: {legacy_query}"
        );
    }

    #[test]
    fn runtime_requires_valid_facts_and_an_ids_only_request_for_explicit_allow() {
        let facts = facts();
        let exposure = &facts["resources"]["Note"]["exposeApply"]["remove"];
        let transition = &facts["resources"]["Note"]["transitions"]["remove"];
        assert!(validate_target_access_allow(exposure, transition, &json!({"ids": [1]})).unwrap());

        let error = validate_target_access_allow(exposure, transition, &json!({"where": []})).unwrap_err();
        assert_eq!(error.code, "WIRE.TARGET_NOT_ALLOWED");

        let mut legacy = (*exposure).clone();
        legacy.as_object_mut().unwrap().remove("targetAccess");
        assert!(!validate_target_access_allow(&legacy, transition, &json!({"ids": [1]})).unwrap());

        let error = parse_target(&facts, "Note", exposure, &json!({"ids": [1, 2]}), IdWire::Legacy).err().unwrap();
        assert_eq!(error.code, "WIRE.BULK_LIMIT");

        let mut bad_mode = (*exposure).clone();
        bad_mode["targetAccess"] = json!("rowRead");
        assert_eq!(validate_target_access_allow(&bad_mode, transition, &json!({"ids": [1]})).unwrap_err().code, "WIRE.INTERNAL");
        let mut bad_shape = (*exposure).clone();
        bad_shape["bulkMaxRows"] = json!(2);
        assert_eq!(validate_target_access_allow(&bad_shape, transition, &json!({"ids": [1]})).unwrap_err().code, "WIRE.INTERNAL");
        let mut not_delete = (*transition).clone();
        not_delete["delete"] = json!(false);
        assert_eq!(validate_target_access_allow(exposure, &not_delete, &json!({"ids": [1]})).unwrap_err().code, "WIRE.INTERNAL");
    }
}

#[cfg(test)]
mod compose_patch_admission_tests {
    use super::*;

    fn facts() -> Value {
        json!({"resources":{"Journal":{
            "fields":{"id":{"ty":"Id<Journal>"},"title":{"ty":"Text","range":[1,50]},"memo":{"ty":"Text?"},"closed":{"ty":"Bool"}},
            "fieldRead":{},
            "transitions":{"amend":{"patch":["memo","title"],"to":{},"effects":[]},"close":{"to":{},"effects":[]}},
            "exposeApply":{"amend":{"internal":false,"target":["id"],"bulkMaxRows":2}},
            "exposeCompose":{"bulkMaxRows":3,"transitions":["amend","close"],"patchTransitions":{"amend":["memo","title"]},"creates":{}}
        }}})
    }

    fn request(ids: Value, step: Value) -> Value {
        json!({"compose":"Journal","targets":{"ids":ids},"steps":[step]})
    }

    #[test]
    fn explicit_partial_patch_admits_same_declared_values_and_keeps_omission() {
        let facts = facts();
        let req = request(json!(["1", "2"]), json!({"transition":"amend","values":{"memo":null}}));
        let plan = compose_plan(&facts, &req, IdWire::DecimalString).expect("valid nullable partial patch");
        let Step::Patch(name, input) = &plan.steps[0] else { panic!("expected explicit patch") };
        assert_eq!(*name, "amend");
        assert_eq!(input.values.len(), 1);
        assert_eq!(input.values[0].0, "memo");
        assert!(matches!(&input.values[0].1, Src::Null));
        let req = request(json!(["1"]), json!({"transition":"close"}));
        assert!(matches!(&compose_plan(&facts, &req, IdWire::DecimalString).unwrap().steps[0], Step::Tr("close", false)));
    }

    #[test]
    fn invalid_patch_admission_refuses_before_any_execution() {
        let facts = facts();
        for (step, code) in [
            (json!({"transition":"amend"}), "WIRE.BAD_REQUEST"),
            (json!({"transition":"amend","values":{}}), "WIRE.BAD_VALUE"),
            (json!({"transition":"amend","values":{"title":null}}), "WIRE.BAD_VALUE"),
            (json!({"transition":"amend","values":{"closed":true}}), "WIRE.FIELD_NOT_EXPOSED"),
            (json!({"transition":"amend","values":{"title":""}}), "WIRE.BAD_VALUE"),
            (json!({"transition":"amend","values":{"title":{"item":"title"}}}), "WIRE.BAD_VALUE"),
            (json!({"transition":"amend","values":{"title":"ok"},"on":"self"}), "WIRE.STEP_NOT_ALLOWED"),
            (json!({"transition":"close","values":{"title":"ok"}}), "WIRE.UNKNOWN_KEY"),
        ] {
            let req = request(json!(["1"]), step);
            let rejected = compose_plan(&facts, &req, IdWire::DecimalString).err().expect("malformed patch");
            assert_eq!(rejected.code, code);
        }
        let req = request(json!(["1", "2", "3"]), json!({"transition":"amend","values":{"title":"ok"}}));
        assert!(matches!(compose_plan(&facts,&req,IdWire::DecimalString),Err(e) if e.code=="WIRE.BULK_LIMIT"));
    }

    #[test]
    fn mismatched_or_unsupported_patch_metadata_is_not_admitted() {
        let req = request(json!(["1"]), json!({"transition":"amend","values":{"title":"ok"}}));
        for (key, value) in [
            ("input", json!([["x", "Int"]])),
            ("expect", json!(["title"])),
            ("to", json!({"closed":true})),
            ("effects", json!([{}])),
            ("delete", json!(true)),
        ] {
            let mut bad_facts = facts();
            bad_facts["resources"]["Journal"]["transitions"]["amend"][key] = value;
            assert!(compose_plan(&bad_facts, &req, IdWire::DecimalString).is_err());
        }
        for ty in ["Ref<Journal>", "Json"] {
            let mut bad_facts = facts();
            bad_facts["resources"]["Journal"]["fields"]["title"]["ty"] = json!(ty);
            assert!(compose_plan(&bad_facts, &req, IdWire::DecimalString).is_err());
        }
        let mut bad_facts = facts();
        bad_facts["resources"]["Journal"]["fields"]["title"]["encrypted"] = json!({"mode":"sealed"});
        assert!(compose_plan(&bad_facts, &req, IdWire::DecimalString).is_err());
    }
}

#[cfg(test)]
mod compose_created_target_tests {
    use super::*;

    const SOURCE: &str = "
resource Registrar { fields { id: Id } }
actor Registrar
resource Tray {
 fields { id: Id; label: Text(1..30); published: Bool }
 rows read when true
 transition relabel { from true; allow true; patch label }
 transition publish { from published = false; allow true; to published = true }
 expose create { allow true; fields label,published }
 expose apply relabel { target id; bulk maxRows 2 }
 expose apply publish { target id; bulk maxRows 2 }
 expose compose { transitions relabel,publish; create Intake from id,label; bulk maxRows 2 }
}
resource Intake { fields { id: Id; tray: Tray; label: Text } rows read when true expose create { allow true; fields tray,label } }
resource Label { fields { id: Id; name: Text } rows read when true expose create { allow true; fields name } }
resource Mark { fields { name: Text } unique name expose create { allow true; fields name } }
";

    fn facts() -> Value {
        spike_v1_fixture::load_str(SOURCE, spike_v1_fixture::Form::A).unwrap().execution
    }

    fn steps() -> Value {
        json!([{"transition":"relabel","values":{"label":"ready"}},{"create":"Intake","values":{"tray":{"item":""},"label":{"item":"label"}}},{"transition":"publish"}])
    }

    #[test]
    fn nested_compose_reserves_exact_one_real_created_slot_and_counts_all_steps() {
        let facts = facts();
        for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
            let ops = vec![
                json!({"create":"Tray","values":{"label":"draft","published":false}}),
                json!({"compose":"Tray","targets":{"created":0},"steps":steps()}),
            ];
            let (plan, count) = bundle_plan_with_bound(&facts, &ops, &Knobs::default(), wire).expect("valid earlier direct create");
            assert_eq!(count, 4);
            let cp = plan[1].compose.as_ref().unwrap();
            assert_eq!(cp.target_created, Some(0));
            assert!(cp.ids.is_empty());
            assert_eq!(cp.target_count(), 1);
            assert_eq!(compose_plan(&facts, &ops[1], wire).err().unwrap().code, "WIRE.UNKNOWN_KEY");
            // Explicit older wire requests still use their real typed ids.
            let ids = if wire == IdWire::SafeNumber { json!([1, 2]) } else { json!(["1", "2"]) };
            let explicit = json!({"compose":"Tray","targets":{"ids":ids},"steps":steps()});
            let old = compose_plan(&facts, &explicit, wire).unwrap();
            assert!(old.target_created.is_none());
            assert_eq!(old.ids.len(), 2);
        }
    }

    #[test]
    fn nested_compose_refuses_non_backward_or_wrong_resource_created_slot_before_execution() {
        let facts = facts();
        let create = json!({"create":"Tray","values":{"label":"draft","published":false}});
        for (prior, targets, code) in [
            (create.clone(), json!({"created":1}), "WIRE.BAD_VALUE"),
            (create.clone(), json!({"created":9}), "WIRE.BAD_VALUE"),
            (create.clone(), json!({"created":0,"ids":["1"]}), "WIRE.BAD_VALUE"),
            (create.clone(), json!({"created":-1}), "WIRE.BAD_VALUE"),
            (json!({"create":"Label","values":{"name":"tag"}}), json!({"created":0}), "WIRE.TYPE_MISMATCH"),
            (json!({"create":"Mark","values":{"name":"tag"}}), json!({"created":0}), "WIRE.VALUE_SOURCE_NOT_ALLOWED"),
            (json!({"apply":"Tray.publish","target":{"ids":["1"]}}), json!({"created":0}), "WIRE.VALUE_SOURCE_NOT_ALLOWED"),
            (
                json!({"compose":"Tray","targets":{"ids":["1"]},"steps":[{"transition":"publish"}]}),
                json!({"created":0}),
                "WIRE.VALUE_SOURCE_NOT_ALLOWED",
            ),
        ] {
            let ops = vec![prior, json!({"compose":"Tray","targets":targets,"steps":steps()})];
            let error = bundle_plan_with_bound(&facts, &ops, &Knobs::default(), IdWire::DecimalString).err().expect("invalid created reference");
            assert_eq!(error.code, code);
        }
        let ops = vec![json!({"compose":"Tray","targets":{"created":0},"steps":steps()}), create];
        assert_eq!(bundle_plan(&facts, &ops, &Knobs::default(), IdWire::DecimalString).err().unwrap().code, "WIRE.BAD_VALUE");
    }
}
