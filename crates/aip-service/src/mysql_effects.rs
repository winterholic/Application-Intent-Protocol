//! `aip service jobs effects list|history|settle` and `jobs retry` for a MySQL 8.4 deployment (JOB-07).
//!
//! Same contract as the PostgreSQL path (`effect_settlement`): an operator holding provider evidence marks an UNKNOWN (or
//! crash-stranded PENDING) HTTP effect applied (with the receipt the job will replay) or not applied (the redrive resends it
//! under the same provider idempotency key). The journal change and the append-only ledger row commit in one transaction,
//! and nothing here resends anything.
//!
//! MySQL differs in one way that shapes the operator interface. Its journal key is the SHA-256 of the effect path, not the
//! path, so the journal alone cannot say which endpoint an effect called or whether it was an HTTP effect at all (a Mongo or
//! Redis write is journaled the same way). `settle` therefore needs `--endpoint` and `--effect-name` (the key the extension
//! gave `ctx.http.call`, plus `--prefix` for a nested job); the command recomputes the hash and refuses unless it equals
//! `--key`. That proves the kind and the endpoint without storing anything new in the journal, and an effect of another kind
//! can never be settled with an HTTP receipt.
use super::*;
use aip_execution::effect_settlement as settlement;
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async};
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Row, TxOpts};

const DB_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
const LEDGER: &str = "aip_effect_settlements";

fn ledger_table_sql(schema: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS `{schema}`.`{LEDGER}` (\
           id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY, settled_at DATETIME(6) NOT NULL DEFAULT (UTC_TIMESTAMP(6)), \
           operator VARCHAR(128) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL, \
           run_id CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, effect_key CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
           endpoint VARCHAR(100) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NOT NULL, \
           request_digest CHAR(64) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, outcome VARCHAR(16) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, \
           prior_state VARCHAR(16) CHARACTER SET ascii COLLATE ascii_bin NOT NULL, reason TEXT CHARACTER SET utf8mb4 NOT NULL, \
           receipt JSON NULL, evidence JSON NULL, KEY aip_effect_settlements_run (run_id, effect_key, id), \
           CONSTRAINT aip_effect_settlements_outcome CHECK (outcome IN ('APPLIED','NOT_APPLIED'))) ENGINE=InnoDB"
    )
}

/// Installs the ledger and its append-only triggers under a role that may create them. A role that cannot gets a refusal that
/// says to use the migration role, never a silently unaudited settlement.
async fn install_ledger(conn: &mut Conn, schema: &str) -> Result<(), Value> {
    let unavailable =
        || error("EFFECTS_UNAVAILABLE", "정산 기록 테이블 또는 변경 금지 trigger가 없고 이 DB 역할은 만들 수 없음; migration 역할로 실행해야 함");
    let table: Option<i64> = conn
        .exec_first("SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME=?", (schema, LEDGER))
        .await
        .map_err(|_| error("EFFECTS_FAILED", "정산 기록 테이블 확인 실패"))?;
    if table != Some(1) {
        conn.query_drop(ledger_table_sql(schema)).await.map_err(|_| unavailable())?;
    }
    for (name, event) in [("aip_effect_settlements_no_update", "UPDATE"), ("aip_effect_settlements_no_delete", "DELETE")] {
        let present: Option<i64> = conn
            .exec_first("SELECT COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA=? AND TRIGGER_NAME=?", (schema, name))
            .await
            .map_err(|_| error("EFFECTS_FAILED", "정산 기록 trigger 확인 실패"))?;
        if present != Some(1) {
            conn.query_drop(format!(
                "CREATE TRIGGER `{schema}`.`{name}` BEFORE {event} ON `{schema}`.`{LEDGER}` FOR EACH ROW \
                 SIGNAL SQLSTATE '45000' SET MESSAGE_TEXT = 'aip_effect_settlements rows are append-only'"
            ))
            .await
            .map_err(|_| unavailable())?;
        }
    }
    Ok(())
}

fn text(row: &Row, index: usize) -> Option<String> {
    row.get_opt::<Option<String>, _>(index)?.ok()?
}

fn db_failure<T>(_: T) -> Value {
    error("EFFECTS_FAILED", "effect 정산 DB 작업 실패")
}

fn settle_failure(code: settlement::SettleError) -> Value {
    use settlement::SettleError as E;
    match code {
        E::Invalid(field) => error("BAD_EFFECT_SETTLEMENT", &format!("정산 입력 오류: {field}")),
        E::JobNotFound => error("JOB_NOT_FOUND", "job이 없음"),
        E::JobNotFailed => error("JOB_NOT_FAILED", "FAILED 상태의 job의 effect만 정산할 수 있음"),
        E::EffectNotFound => error("EFFECT_NOT_FOUND", "그 job에 해당 effect key가 없음"),
        E::EffectNotUnresolved => error("EFFECT_NOT_UNRESOLVED", "결과가 불명확한(PENDING 또는 UNKNOWN, 결과 없음) effect만 정산할 수 있음"),
        E::NotHttpEffect => error("EFFECT_NOT_SETTLEABLE", "운영자 정산은 외부 HTTP effect에만 쓸 수 있음"),
        E::Database => db_failure(()),
    }
}

/// The journal key of `ctx.http.call(endpoint, ..., effect_name)`, computed exactly as the MySQL runtime computes it.
fn effect_key_of(prefix: &str, endpoint: &str, effect_name: &str) -> String {
    let path = format!("{prefix}http.{endpoint}:{}", spike_v1_fixture::digest(&json!(effect_name)));
    spike_v1_fixture::digest(&json!(path))
}

async fn connect(config: &Config) -> Result<(MysqlDriver, Conn), Value> {
    let url = migrate_database_url(config)?;
    let driver = MysqlDriver::from_url_with_ca(&url, config.database_ca_file.as_deref())
        .map_err(|e| error("DB_CONNECT", &format!("DB 설정 오류: {}", e.message)))?;
    let conn = driver.get_conn_with_timeout().await.map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
    Ok((driver, conn))
}

async fn jobs_present(conn: &mut Conn, schema: &str) -> Result<(), Value> {
    let present: Option<i64> = conn
        .exec_first("SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA=? AND TABLE_NAME IN ('aip_jobs','aip_effects')", (schema,))
        .await
        .map_err(|_| error("EFFECTS_FAILED", "job 테이블 확인 실패"))?;
    if present != Some(2) {
        return Err(error("JOBS_UNAVAILABLE", "이 배포에는 durable job이 없음"));
    }
    Ok(())
}

pub(crate) async fn jobs(config: Config, command: Jobs) -> Result<Value, Value> {
    match command {
        Jobs::Effects { command } => effects(config, command).await,
        // The MySQL journal has no read-only waiting-row view yet; refuse instead of reporting something unverified.
        Jobs::Outbox { .. } => {
            Err(error("OUTBOX_UNSUPPORTED", "MySQL 배포에서는 jobs outbox를 아직 지원하지 않음; 지표 aip_outbox_route_failures_total을 쓴다"))
        }
        Jobs::Retry { id } => retry(config, id).await,
        Jobs::List { state, operation, limit } => list(config, state, operation, limit).await,
        // Saga compensation has no MySQL twin yet (the catalog refuses the declaration there).
        Jobs::Compensation { .. } => Err(error("COMPENSATION_UNAVAILABLE", "MySQL 배포에는 saga 보상이 없음")),
    }
}

/// Operator-only bounded observation, with the same summary contract as PostgreSQL.
async fn list(config: Config, state: Option<String>, operation: Option<String>, limit: i64) -> Result<Value, Value> {
    use mysql_async::{IsolationLevel, Params, Value as MyValue};
    let failed = |message: &str| error("JOBS_FAILED", message);
    if !(1..=500).contains(&limit) || state.as_deref().is_some_and(|state| !aip_execution::durable_lifecycle::JOB_STATES.contains(&state)) {
        return Err(error("BAD_JOBS_QUERY", "state는 QUEUED·RUNNING·CANCEL_REQUESTED·SUCCEEDED·FAILED·CANCELLED, limit은 1에서 500"));
    }
    let schema = config.schema.clone();
    let work = async {
        let (_driver, mut conn) = connect(&config).await?;
        jobs_present(&mut conn, &schema)
            .await
            .map_err(|failure| if failure["code"] == "JOBS_UNAVAILABLE" { failure } else { failed("job 테이블 확인 실패") })?;
        let store = aip_migrate::mysql_jobs::MysqlJobStore::new(&schema).map_err(|_| failed("schema 이름 오류"))?;
        let mut opts = TxOpts::default();
        opts.with_isolation_level(IsolationLevel::RepeatableRead).with_readonly(true);
        let mut tx = conn.start_transaction(opts).await.map_err(|_| failed("트랜잭션 시작 실패"))?;
        let result = async {
            let deployment: Option<String> = tx
                .query_first(format!("SELECT facts_digest FROM `{schema}`.`aip_migrate_meta` WHERE singleton=1 AND status='READY'"))
                .await.map_err(|_| failed("배포 정의 조회 실패"))?;
            let deployment = deployment.filter(|value| !value.is_empty()).ok_or_else(|| failed("배포 정의 조회 실패"))?;
            let runs = store.list(&mut tx, state.as_deref(), operation.as_deref(), limit).await.map_err(|e| match e {
                aip_execution::Error::InvalidRun => error("BAD_JOBS_QUERY", "state 또는 limit 형식 오류"),
                _ => failed("job 목록 조회 실패"),
            })?;
            if runs.is_empty() {
                return Ok(json!({"ok":true,"jobs":[]}));
            }
            // One bounded indexed lookup for the whole page, not one query per run.
            let placeholders = vec!["?"; runs.len()].join(",");
            let mut params = Vec::with_capacity(runs.len() + 1);
            params.push(MyValue::from(deployment));
            params.extend(runs.iter().map(|run| MyValue::from(run.id.as_str())));
            let rows: Vec<Row> = tx.exec(
                format!("SELECT j.id,COUNT(e.run_id),CAST(j.deployment_digest AS BINARY)=CAST(? AS BINARY) FROM `{schema}`.`aip_jobs` j LEFT JOIN `{schema}`.`aip_effects` e ON e.run_id=j.id AND {} WHERE j.id IN ({placeholders}) GROUP BY j.id,j.deployment_digest",
                    spike_v6_transport::relational_jobs::MYSQL_UNSETTLED_EFFECT),
                Params::Positional(params),
            ).await.map_err(|_| failed("effect 조회 실패"))?;
            let mut evidence = std::collections::HashMap::with_capacity(rows.len());
            for row in rows {
                let invalid = || failed("effect 조회 결과 형식 오류");
                let id = text(&row, 0).ok_or_else(invalid)?;
                let pending = row.get_opt::<i64, _>(1).and_then(Result::ok).filter(|count| *count >= 0).ok_or_else(invalid)?;
                let same = row.get_opt::<bool, _>(2).and_then(Result::ok).ok_or_else(invalid)?;
                if evidence.insert(id, (pending, same)).is_some() {
                    return Err(failed("effect 집계 결과 오류"));
                }
            }
            if evidence.len() != runs.len() {
                return Err(failed("job 목록 조회 중 기록이 변경됨"));
            }
            let mut out = Vec::with_capacity(runs.len());
            for run in runs {
                let (pending, same_deployment) = evidence.get(&run.id).copied().ok_or_else(|| failed("job 목록 조회 중 기록이 변경됨"))?;
                out.push(operator_job_summary(&run, pending, same_deployment)?);
            }
            Ok(json!({"ok":true,"jobs":out}))
        }.await;
        match result {
            Ok(value) => {
                tx.commit().await.map_err(|_| failed("job 목록 조회 완료 확인 실패"))?;
                Ok(value)
            }
            Err(failure) => {
                let _ = tx.rollback().await;
                Err(failure)
            }
        }
    };
    tokio::time::timeout(DB_TIMEOUT, work).await.map_err(|_| failed("job 목록 조회 기한 초과"))?
}

async fn retry(config: Config, id: String) -> Result<Value, Value> {
    let canonical = uuid::Uuid::parse_str(&id).map_err(|_| error("BAD_JOB_ID", "job id는 UUID여야 함"))?.to_string();
    let schema = config.schema.clone();
    let work = async {
        let (_driver, mut conn) = connect(&config).await?;
        jobs_present(&mut conn, &schema).await?;
        let store = aip_migrate::mysql_jobs::MysqlJobStore::new(&schema).map_err(|_| error("JOBS_FAILED", "schema 이름 오류"))?;
        let failed = |message: &str| error("JOBS_FAILED", message);
        let mut opts = TxOpts::default();
        opts.with_isolation_level(mysql_async::IsolationLevel::RepeatableRead);
        let mut tx = conn.start_transaction(opts).await.map_err(|_| failed("트랜잭션 시작 실패"))?;
        let result = async {
            // Keep the READY marker stable through the mutation. Take the
            // job lock before consulting the journal, matching settlement
            // and worker lock ordering. Locking reads see the current rows,
            // not an earlier consistent-read snapshot.
            let deployment: Option<String> = tx
                .query_first(format!("SELECT facts_digest FROM `{schema}`.`aip_migrate_meta` WHERE singleton=1 AND status='READY' FOR SHARE"))
                .await
                .map_err(|_| failed("배포 정의 조회 실패"))?;
            let deployment = deployment.filter(|value| !value.is_empty()).ok_or_else(|| failed("배포 정의 조회 실패"))?;
            let operation: Option<String> = tx.exec_first(
                format!("SELECT operation FROM `{schema}`.`aip_jobs` WHERE id=? FOR UPDATE"), (canonical.as_str(),)
            ).await.map_err(|_| failed("job 잠금 실패"))?;
            let Some(operation) = operation else { return Err(error("JOB_NOT_FOUND", "job이 없음")); };
            let unsettled: Option<String> = tx.exec_first(
                format!("SELECT e.effect_key FROM `{schema}`.`aip_effects` e JOIN `{schema}`.`aip_jobs` j ON j.id=e.run_id WHERE e.run_id=? AND {} LIMIT 1 FOR UPDATE",
                    spike_v6_transport::relational_jobs::MYSQL_UNSETTLED_EFFECT),
                (canonical.as_str(),)
            ).await.map_err(|_| failed("effect 조회 실패"))?;
            if unsettled.is_some() {
                return Err(error("WIRE.EFFECT_UNKNOWN", "결과를 모르는 외부 효과가 있어 재처리하지 않음; provider에서 결과를 확인해야 함"));
            }
            let policies = crate::triggers::build_job_backoffs(&config.job_policies).map_err(|message| error("JOB_POLICY_CONFIG", message))?;
            let policy = policies.get(&operation).copied().unwrap_or_default();
            match store.redrive_in_transaction_with_backoff(&mut tx, &canonical, &deployment, policy).await.map_err(|_| failed("job 재처리 실패"))? {
                aip_execution::Redrive::Queued => Ok(json!({"ok":true,"id":id,"state":"QUEUED"})),
                aip_execution::Redrive::NotFound => Err(error("JOB_NOT_FOUND", "job이 없음")),
                aip_execution::Redrive::NotFailed => Err(error("JOB_NOT_FAILED", "FAILED 상태의 job만 재처리할 수 있음")),
                aip_execution::Redrive::Expired => Err(error("JOB_EXPIRED", "입력 보존 기간이 지나 재처리할 수 없음; 새 job으로 제출해야 함")),
                aip_execution::Redrive::DeploymentChanged => Err(error("WIRE.DEPLOYMENT_CHANGED", "다른 배포에서 수락한 job이라 재처리할 수 없음; 새 job으로 제출해야 함")),
                aip_execution::Redrive::UnresolvedEffect => Err(error("WIRE.EFFECT_UNKNOWN", "결과를 모르는 외부 효과가 있어 재처리하지 않음; provider에서 결과를 확인해야 함")),
            }
        }.await;
        match result {
            Ok(value) => {
                // Do not report a retryable failure when COMMIT may have
                // succeeded. Match the PostgreSQL operator command.
                tx.commit().await.map_err(|_| error("JOBS_UNSETTLED", "커밋 결과 불명; 상태 확인 필요"))?;
                Ok(value)
            }
            Err(failure) => {
                tx.rollback().await.map_err(|_| failed("job 트랜잭션 롤백 실패"))?;
                Err(failure)
            }
        }
    };
    tokio::time::timeout(DB_TIMEOUT, work).await.map_err(|_| error("JOBS_UNSETTLED", "job 명령 결과 불명; 상태 확인 필요"))?
}

async fn effects(config: Config, command: Effects) -> Result<Value, Value> {
    let schema = config.schema.clone();
    let canonical = |run: &Option<String>| -> Result<Option<String>, Value> {
        run.as_ref().map(|id| uuid::Uuid::parse_str(id).map(|id| id.to_string()).map_err(|_| error("BAD_JOB_ID", "job id는 UUID여야 함"))).transpose()
    };
    let mutating = matches!(command, Effects::Settle(_));
    let bulk_lookup = matches!(&command, Effects::List { lookup: true, .. });
    // Validation, the proof of the effect's kind and the provider lookup all precede the transaction, so no row lock is held
    // across a network call.
    let mut proven: Option<(String, String)> = None;
    let mut lookup_decision = None;
    if let Effects::Settle(args) = &command {
        let (Some(endpoint), Some(effect_name)) = (args.endpoint.as_deref(), args.effect_name.as_deref()) else {
            return Err(error(
                "BAD_EFFECT_SETTLEMENT",
                "MySQL journal은 effect path의 해시만 저장하므로 --endpoint와 --effect-name(extension이 ctx.http.call에 준 key)이 필요함",
            ));
        };
        if effect_key_of(args.prefix.as_deref().unwrap_or(""), endpoint, effect_name) != args.key {
            return Err(error("EFFECT_NOT_SETTLEABLE", "--endpoint·--effect-name·--prefix가 가리키는 HTTP effect가 --key와 다름"));
        }
        refuse_webhook_endpoint(&config, endpoint)?;
        if args.lookup == args.outcome.is_some() {
            return Err(error("BAD_EFFECT_SETTLEMENT", "--outcome 또는 --lookup 중 정확히 하나를 지정해야 함"));
        }
        if args.lookup && (args.status.is_some() || args.body.is_some()) {
            return Err(error("BAD_EFFECT_SETTLEMENT", "--lookup은 제공자 응답을 영수증으로 쓰므로 --status·--body와 함께 쓸 수 없음"));
        }
        let run = canonical(&Some(args.run.clone()))?.unwrap_or_default();
        if args.lookup {
            lookup_decision = Some(effect_status_lookup_for(&config, endpoint, &run, &args.key).await?);
        }
        proven = Some((endpoint.to_owned(), run));
    } else if let Effects::List { limit, .. } | Effects::History { limit, .. } = &command
        && !(1..=500).contains(limit)
    {
        return Err(error("BAD_EFFECT_SETTLEMENT", "정산 입력 오류: limit"));
    }
    let work = async {
        let (_driver, mut conn) = connect(&config).await?;
        jobs_present(&mut conn, &schema).await?;
        if !bulk_lookup {
            install_ledger(&mut conn, &schema).await?;
        }
        match command {
            Effects::List { run, limit, lookup } => {
                let run = canonical(&run)?;
                let rows: Vec<Row> = conn
                    .exec(
                        format!(
                            "SELECT e.run_id,e.effect_key,e.state,j.operation,j.state FROM `{schema}`.`aip_effects` e JOIN `{schema}`.`aip_jobs` j ON j.id=e.run_id \
                             WHERE CAST(e.state AS BINARY) IN ('PENDING','UNKNOWN') AND e.result IS NULL AND (? IS NULL OR e.run_id=?) \
                             ORDER BY j.created_at DESC, e.effect_key LIMIT {limit}"
                        ),
                        (run.as_deref(), run.as_deref()),
                    )
                    .await
                    .map_err(db_failure)?;
                let effects: Vec<Value> = rows
                    .iter()
                    .map(|row| {
                        let job_state = text(row, 4).unwrap_or_default();
                        let mut entry = json!({"runId":text(row,0),"effectKey":text(row,1),"state":text(row,2),"operation":text(row,3),"jobState":job_state,
                               "endpoint":Value::Null,"settleable":job_state=="FAILED",
                               "note":"MySQL records a hash of the effect path: settle with --endpoint and --effect-name to prove it is an HTTP effect"});
                        // No endpoint can be inferred from this opaque hash. Never
                        // guess or fan out to configured integrations for a lookup.
                        if lookup {
                            entry["lookup"] = lookup_inconclusive(if entry["jobState"] == "FAILED" { "LOOKUP_UNAVAILABLE" } else { "EFFECT_NOT_SETTLEABLE" });
                        }
                        entry
                    })
                    .collect();
                Ok(json!({"ok":true,"effects":effects}))
            }
            Effects::History { run, limit } => {
                let run = canonical(&run)?;
                let rows: Vec<Row> = conn
                    .exec(
                        format!(
                            "SELECT id,DATE_FORMAT(settled_at,'%Y-%m-%dT%H:%i:%s.%fZ'),operator,run_id,effect_key,endpoint,outcome,prior_state,reason,CAST(receipt AS CHAR),CAST(evidence AS CHAR) \
                             FROM `{schema}`.`{LEDGER}` WHERE (? IS NULL OR run_id=?) ORDER BY id DESC LIMIT {limit}"
                        ),
                        (run.as_deref(), run.as_deref()),
                    )
                    .await
                    .map_err(db_failure)?;
                let json_of = |row: &Row, index| text(row, index).and_then(|raw| serde_json::from_str::<Value>(&raw).ok());
                let settlements: Vec<Value> = rows
                    .iter()
                    .map(|row| {
                        json!({"id":row.get::<i64,_>(0),"settledAt":text(row,1),"operator":text(row,2),"runId":text(row,3),"effectKey":text(row,4),
                               "endpoint":text(row,5),"outcome":text(row,6),"priorState":text(row,7),"reason":text(row,8),
                               "receipt":json_of(row,9),"evidence":json_of(row,10)})
                    })
                    .collect();
                Ok(json!({"ok":true,"settlements":settlements}))
            }
            Effects::Settle(args) => {
                let (endpoint, run) = proven.take().ok_or_else(|| error("EFFECTS_FAILED", "정산 입력 확인 누락"))?;
                let body = args
                    .body
                    .as_deref()
                    .map(|raw| serde_json::from_str::<Value>(raw).map_err(|_| error("BAD_EFFECT_SETTLEMENT", "--body는 JSON이어야 함")))
                    .transpose()?;
                let (outcome, status, body, evidence, reason) = match lookup_decision.take() {
                    Some((outcome, status, body, evidence)) => {
                        let reason = format!(
                            "provider status lookup: {}{}",
                            outcome.label(),
                            args.reason.as_deref().map(|r| format!("; {r}")).unwrap_or_default()
                        );
                        let applied = outcome == settlement::Outcome::Applied;
                        (outcome, applied.then_some(status), applied.then_some(body), Some(evidence), reason)
                    }
                    None => {
                        let outcome = match args.outcome.as_deref() {
                            Some("applied") => settlement::Outcome::Applied,
                            Some("not-applied") => settlement::Outcome::NotApplied,
                            _ => return Err(error("BAD_EFFECT_SETTLEMENT", "--outcome은 applied 또는 not-applied여야 함")),
                        };
                        let Some(reason) = args.reason.clone() else {
                            return Err(error("BAD_EFFECT_SETTLEMENT", "수동 정산에는 --reason(근거)이 필요함"));
                        };
                        (outcome, args.status, body, None, reason)
                    }
                };
                let request = settlement::Settlement {
                    run_id: &run,
                    effect_key: &args.key,
                    outcome,
                    operator: &args.operator,
                    reason: &reason,
                    status,
                    body,
                    evidence,
                };
                settlement::validate(&request).map_err(settle_failure)?;
                let mut tx = conn.start_transaction(TxOpts::default()).await.map_err(db_failure)?;
                let settled = settle_in(&mut tx, &schema, &endpoint, &request).await;
                match settled {
                    Ok((id, prior)) => {
                        tx.commit().await.map_err(|_| error("EFFECTS_UNSETTLED", "커밋 결과 불명; `effects history`로 확인 필요"))?;
                        Ok(json!({"ok":true,"settlementId":id,"runId":run,"effectKey":args.key,"outcome":outcome.label(),"priorState":prior,
                                  "next":format!("aip service jobs retry --id {run} (nothing was resent)")}))
                    }
                    Err(failure) => {
                        let _ = tx.rollback().await;
                        Err(failure)
                    }
                }
            }
        }
    };
    tokio::time::timeout(DB_TIMEOUT, work).await.map_err(|_| {
        if mutating {
            error("EFFECTS_UNSETTLED", "정산 결과 불명; `effects history`로 확인 필요")
        } else {
            error("EFFECTS_FAILED", "조회 기한 초과")
        }
    })?
}

/// The journal change and the ledger row in the caller's transaction; the job row and the effect row stay locked meanwhile.
async fn settle_in(
    tx: &mut mysql_async::Transaction<'_>,
    schema: &str,
    endpoint: &str,
    request: &settlement::Settlement<'_>,
) -> Result<(u64, String), Value> {
    let (state, receipt) = settlement::prepare_receipt(request).map_err(settle_failure)?;
    let job: Option<String> =
        tx.exec_first(format!("SELECT state FROM `{schema}`.`aip_jobs` WHERE id=? FOR UPDATE"), (request.run_id,)).await.map_err(db_failure)?;
    match job {
        None => return Err(settle_failure(settlement::SettleError::JobNotFound)),
        Some(state) if state != "FAILED" => return Err(settle_failure(settlement::SettleError::JobNotFailed)),
        Some(_) => {}
    }
    let effect: Option<(String, String, Option<String>)> = tx
        .exec_first(
            format!("SELECT request_digest, state, CAST(result AS CHAR) FROM `{schema}`.`aip_effects` WHERE run_id=? AND effect_key=? FOR UPDATE"),
            (request.run_id, request.effect_key),
        )
        .await
        .map_err(db_failure)?;
    let (digest, prior_state, prior_result) = effect.ok_or_else(|| settle_failure(settlement::SettleError::EffectNotFound))?;
    if !settlement::is_unresolved(&prior_state, prior_result.is_some()) {
        return Err(settle_failure(settlement::SettleError::EffectNotUnresolved));
    }
    tx.exec_drop(
        format!(
            "UPDATE `{schema}`.`aip_effects` SET state=?,result=CAST(? AS JSON) WHERE run_id=? AND effect_key=? AND request_digest=? AND state=? AND result IS NULL"
        ),
        (state, receipt.to_string(), request.run_id, request.effect_key, digest.as_str(), prior_state.as_str()),
    )
    .await
    .map_err(db_failure)?;
    if tx.query_first::<i64, _>("SELECT ROW_COUNT()").await.map_err(db_failure)? != Some(1) {
        return Err(settle_failure(settlement::SettleError::EffectNotUnresolved));
    }
    let stored_receipt = (request.outcome == settlement::Outcome::Applied).then(|| receipt.to_string());
    tx.exec_drop(
        format!(
            "INSERT INTO `{schema}`.`{LEDGER}`(operator,run_id,effect_key,endpoint,request_digest,outcome,prior_state,reason,receipt,evidence) \
             VALUES(?,?,?,?,?,?,?,?,CAST(? AS JSON),CAST(? AS JSON))"
        ),
        (
            request.operator,
            request.run_id,
            request.effect_key,
            endpoint,
            digest.as_str(),
            request.outcome.label(),
            prior_state.as_str(),
            request.reason,
            stored_receipt,
            request.evidence.as_ref().map(Value::to_string),
        ),
    )
    .await
    .map_err(db_failure)?;
    let id = tx.last_insert_id().ok_or_else(|| db_failure(()))?;
    Ok((id, prior_state))
}
