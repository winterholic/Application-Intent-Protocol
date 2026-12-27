//! Private transport 실험. Caller 인증·계약 지문·동시 호출 상한은 호출자가 책임진다.
use crate::server::ReadExtensions;
use serde_json::{json, Value};
use spike_v2_read::{id_wire::IdWire, plan::Caller};
use spike_v3_write::{before_commit_rejection, classify_write_error, connection_failed, send_commit, CommitFailure};
use spike_v4_worker::{
    write::{prepare_write_in_until, validate_write, write_needs_serializable},
    Worker,
};
use std::time::{Duration, Instant};
use tokio_postgres::Client;

fn failure(code: &str) -> Value {
    json!({"ok":false,"code":code})
}

/// COMMIT 전 단계의 DB 오류. 연결을 잃었다면 커밋된 것이 없어 같은 키로 다시 보내도 안전하다(DB_UNAVAILABLE).
/// 직렬화 실패·교착(40001·40P01)은 트랜잭션 전체가 rollback됐으므로 같은 키로 다시 보내도 되는 `WIRE.CONFLICT`다.
/// PostgreSQL은 SERIALIZABLE에서 읽기·쓰기 의존을 알아챈 첫 문장(결과 기록 UPDATE일 수도 있다)에서 이 오류를 낸다.
/// statement timeout(57014)은 직접 쓰기와 동일하게 기한 초과다. 그 밖의 오류는 기존대로 내부 오류다.
fn before_commit_failure(error: &tokio_postgres::Error) -> Value {
    if connection_failed(error) {
        failure(spike_v3_write::lost_before_commit().code)
    } else {
        before_commit_sqlstate(error.code().map(|code| code.code()))
    }
}

fn before_commit_sqlstate(code: Option<&str>) -> Value {
    match code {
        Some("40001" | "40P01") => super::err(spike_v3_write::serialization_conflict("확장 쓰기")),
        Some("57014") => failure("WIRE.DEADLINE_EXCEEDED"),
        _ => failure("WIRE.INTERNAL"),
    }
}

/// Read a committed result before taking a worker slot. An absent row (including an in-flight,
/// uncommitted claim) is a miss so the caller keeps the existing slot/backpressure path.
pub async fn replay_completed(db: &mut Client, facts: &Value, body: &Value, actor_id: Option<i64>, wire: IdWire) -> Result<Option<Value>, Value> {
    let exact_body = body.as_object().is_some_and(|object| object.len() == 2 && object.contains_key("key") && object.contains_key("request"));
    let request = &body["request"];
    let exact_request =
        request.as_object().is_some_and(|object| object.len() == 2 && object.contains_key("extension") && object.contains_key("input"));
    let Some(key) = body["key"].as_str().filter(|key| exact_body && super::valid_key(key)) else {
        return Ok(None);
    };
    let Some(name) = request["extension"].as_str().filter(|_| exact_request) else {
        return Ok(None);
    };
    if validate_write(facts, name, &request["input"], wire).is_err() {
        return Ok(None);
    }
    let principal = super::principal_key(actor_id, wire);
    let schema = spike_v2_read::sqlgen::schema();
    let stored =
        match db.query_opt(&format!("SELECT request,result::text FROM {schema}.aip_idem WHERE principal=$1 AND key=$2"), &[&principal, &key]).await {
            Ok(stored) => stored,
            Err(error) => return Err(before_commit_failure(&error)),
        };
    let Some(row) = stored else { return Ok(None) };
    let stored_request: String = row.get(0);
    let matches = match crate::encryption::stored_request_matches(facts, &stored_request, request, schema, &principal, key) {
        Ok(matches) => matches,
        Err(error) => return Err(failure(error.code)),
    };
    if !matches {
        return Ok(Some(failure("WIRE.IDEMPOTENCY_MISMATCH")));
    }
    let mut result: Value = match serde_json::from_str(&row.get::<_, String>(1)) {
        Ok(result) => result,
        Err(_) => return Err(failure("WIRE.INTERNAL")),
    };
    // A committed claim placeholder is not a completed response and must not bypass backpressure.
    if result["ok"] != true {
        return Ok(None);
    }
    result["replayed"] = json!(true);
    Ok(Some(result))
}

fn transaction_setup(facts: &Value, name: &str, deadline: Duration) -> String {
    let isolation = spike_v3_write::isolation_sql(write_needs_serializable(facts, name));
    format!("{isolation}; SET LOCAL statement_timeout='{}ms'; SET LOCAL TimeZone='UTC'", deadline.as_millis())
}

pub async fn apply(db: &mut Client, facts: &Value, body: &Value, caller: &Caller, wire: IdWire, config: &ReadExtensions) -> Value {
    apply_with_launch(db, facts, body, caller, wire, config, &spike_v4_worker::WorkerLaunchConfig::default()).await
}

#[allow(clippy::too_many_arguments)]
pub async fn apply_with_launch(
    db: &mut Client,
    facts: &Value,
    body: &Value,
    caller: &Caller,
    wire: IdWire,
    config: &ReadExtensions,
    launch: &spike_v4_worker::WorkerLaunchConfig,
) -> Value {
    // Trusted caller-owned entry point: HTTP transport uses the authorized
    // variant below with its live principal verifier.
    apply_with_launch_authorized(db, facts, body, caller, wire, config, launch, None, || async { Ok(()) }).await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn apply_with_launch_authorized<F, Fut>(
    db: &mut Client,
    facts: &Value,
    body: &Value,
    caller: &Caller,
    wire: IdWire,
    config: &ReadExtensions,
    launch: &spike_v4_worker::WorkerLaunchConfig,
    actor_public_id: Option<&str>,
    authorize: F,
) -> Value
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Result<(), &'static str>>,
{
    let exact_body = body.as_object().is_some_and(|object| object.len() == 2 && object.contains_key("key") && object.contains_key("request"));
    let request = &body["request"];
    let exact_request =
        request.as_object().is_some_and(|object| object.len() == 2 && object.contains_key("extension") && object.contains_key("input"));
    let Some(key) = body["key"].as_str().filter(|key| exact_body && super::valid_key(key)) else {
        return failure("WIRE.BAD_REQUEST");
    };
    let Some(name) = request["extension"].as_str().filter(|_| exact_request) else {
        return failure("WIRE.BAD_REQUEST");
    };
    let deadline = match validate_write(facts, name, &request["input"], wire) {
        Ok(deadline) => deadline,
        Err(error) => return super::err(error),
    };
    // The declared limit, cut to the request's remaining budget when it is within the request limit (see `budget::declared`).
    let expires = crate::budget::declared(deadline).into_std();
    let principal = super::principal_key(caller.actor_id, wire);
    let schema = spike_v2_read::sqlgen::schema();
    let req_to_store = match crate::encryption::journal_request(facts, request, schema, &principal, key) {
        Ok(request) => request,
        Err(e) => return failure(e.code),
    };
    let mut commit_sent = false;
    let operation = async {
        let mut claim_retries = 0;
        let tx = loop {
            let tx = match db.transaction().await {
                Ok(tx) => tx,
                Err(error) => return before_commit_failure(&error),
            };
            let remaining = expires.saturating_duration_since(Instant::now());
            if remaining.as_millis() == 0 {
                return failure("WIRE.DEADLINE_EXCEEDED");
            }
            let setup = transaction_setup(facts, name, remaining);
            if let Err(error) = tx.batch_execute(&setup).await {
                return before_commit_failure(&error);
            }
            // The unique index arbitrates same-key ownership before the worker runs. Unlike a
            // transaction advisory-lock SELECT, a conflicting SERIALIZABLE insert can be
            // retried with a fresh snapshot without ever replaying external worker effects.
            let claim = tx
                .query_opt(
                    &format!("INSERT INTO {schema}.aip_idem(principal,key,request,result) VALUES($1,$2,$3,'{{}}'::jsonb) ON CONFLICT (principal,key) DO NOTHING RETURNING 1"),
                    &[&principal, &key, &req_to_store],
                )
                .await;
            match claim {
                Ok(Some(_)) => break tx,
                Ok(None) => {
                    match tx
                        .query_opt(&format!("SELECT request,result::text FROM {schema}.aip_idem WHERE principal=$1 AND key=$2"), &[&principal, &key])
                        .await
                    {
                        Ok(Some(row)) => {
                            let stored: String = row.get(0);
                            let matches = match crate::encryption::stored_request_matches(facts, &stored, request, schema, &principal, key) {
                                Ok(matches) => matches,
                                Err(e) => return failure(e.code),
                            };
                            if !matches {
                                return failure("WIRE.IDEMPOTENCY_MISMATCH");
                            }
                            let mut result: Value = match serde_json::from_str(&row.get::<_, String>(1)) {
                                Ok(result) => result,
                                Err(_) => return failure("WIRE.INTERNAL"),
                            };
                            if result["ok"] != true {
                                return failure("WIRE.INTERNAL");
                            }
                            // This is a stored result, not a new commit. It may
                            // only be delivered to the still-authorized principal.
                            drop(tx);
                            if let Err(code) = authorize().await {
                                return failure(code);
                            }
                            result["replayed"] = json!(true);
                            return result;
                        }
                        Ok(None) if Instant::now() < expires && claim_retries < spike_v3_write::SERIALIZATION_RETRIES => {
                            drop(tx);
                            claim_retries += 1;
                            spike_v3_write::retry_backoff(claim_retries).await;
                            continue;
                        }
                        Ok(None) => return failure("WIRE.CONFLICT"),
                        Err(error) if error.code().is_some_and(|code| matches!(code.code(), "40001" | "40P01")) => {
                            drop(tx);
                            if Instant::now() >= expires || claim_retries >= spike_v3_write::SERIALIZATION_RETRIES {
                                return failure("WIRE.CONFLICT");
                            }
                            claim_retries += 1;
                            spike_v3_write::retry_backoff(claim_retries).await;
                            continue;
                        }
                        Err(error) => return before_commit_failure(&error),
                    }
                }
                Err(error) if error.code().is_some_and(|code| matches!(code.code(), "40001" | "40P01")) => {
                    drop(tx);
                    if Instant::now() >= expires || claim_retries >= spike_v3_write::SERIALIZATION_RETRIES {
                        return failure("WIRE.CONFLICT");
                    }
                    claim_retries += 1;
                    spike_v3_write::retry_backoff(claim_retries).await;
                }
                Err(error) => return before_commit_failure(&error),
            }
        };
        if Instant::now() >= expires {
            return failure("WIRE.DEADLINE_EXCEEDED");
        }
        let config = match config.validate_with_writes(facts, wire) {
            Ok(config) => config,
            Err(_) => return failure("WIRE.WORKER_CONFIG"),
        };
        let mut worker = match Worker::try_start_configured(config.lang, config.dir.to_str().unwrap(), launch.clone()).await {
            Ok(worker) => worker,
            Err(_) => return failure("WIRE.WORKER_FAILED"),
        };
        if let Err(error) = worker.set_actor(caller.actor_id, actor_public_id, wire) {
            worker.stop().await;
            return failure(error.code);
        }
        // lock 대기·spawn 시간을 남은 실행 budget에서 빼고 commit을 보내기 전에만 취소한다.
        let prepared = tokio::time::timeout(
            expires.saturating_duration_since(Instant::now()),
            prepare_write_in_until(&tx, &mut worker, facts, name, &request["input"], caller, wire, expires, Some(key)),
        )
        .await;
        // A valid output is insufficient if the worker has not been observed
        // exiting. No COMMIT is sent on this path.
        if worker.stop_checked().await.is_err() {
            return failure("WIRE.WORKER_FAILED");
        }
        let prepared = match prepared {
            Ok(Ok(prepared)) => prepared,
            Ok(Err(error)) => return super::err(before_commit_rejection(&tx, error)),
            Err(_) => return failure("WIRE.DEADLINE_EXCEEDED"),
        };
        let expires = expires.min(prepared.expires);
        let (resource, extension) = name.split_once('.').unwrap();
        let mut tags: Vec<String> = facts["resources"][resource]["extensions"][extension]["access"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(name, marker)| spike_v2_read::backend::write_grant_enabled(name, marker))
            .flat_map(|(name, _)| super::grant_write_tags(facts, name))
            .collect();
        tags.sort();
        tags.dedup();
        let result = json!({"ok":true,"output":prepared.output,"tags":tags});
        let left = expires.saturating_duration_since(Instant::now());
        if left < Duration::from_millis(300) {
            return failure("WIRE.DEADLINE_EXCEEDED");
        }
        // The final checks may have used a tighter statement timeout; budget the journal
        // update from the same absolute deadline, not the original declaration.
        if let Err(error) = tx.batch_execute(&format!("SET LOCAL statement_timeout='{}ms'", left.as_millis())).await {
            return before_commit_failure(&error);
        }
        let left = expires.saturating_duration_since(Instant::now());
        if left.as_millis() == 0 {
            return failure("WIRE.DEADLINE_EXCEEDED");
        }
        let insert = tokio::time::timeout(
            left,
            tx.execute(
                &format!("UPDATE {schema}.aip_idem SET result=$3::text::jsonb WHERE principal=$1 AND key=$2"),
                &[&principal, &key, &result.to_string()],
            ),
        )
        .await;
        match insert {
            Ok(Ok(1)) => {}
            Ok(Ok(_)) => return failure("WIRE.INTERNAL"),
            Ok(Err(error)) => return before_commit_failure(&error),
            Err(_) => return failure("WIRE.DEADLINE_EXCEEDED"),
        }
        let left = expires.saturating_duration_since(Instant::now());
        if left.as_millis() == 0 {
            return failure("WIRE.DEADLINE_EXCEEDED");
        }
        // Bound deferred constraints as well; failure here is still before COMMIT.
        if let Err(error) = tx.batch_execute(&format!("SET LOCAL statement_timeout='{}ms'", left.as_millis())).await {
            return before_commit_failure(&error);
        }
        // Final authorization happens before COMMIT, while business writes
        // and the success receipt can still be rolled back together.
        if let Err(code) = authorize().await {
            return failure(code);
        }
        let left = expires.saturating_duration_since(Instant::now());
        if left.as_millis() < u128::from(spike_v3_write::COMMIT_MARGIN_MS) {
            return failure("WIRE.DEADLINE_EXCEEDED");
        }
        match tokio::time::timeout(left, send_commit(tx, || commit_sent = true)).await {
            Ok(Ok(())) => result,
            Ok(Err(CommitFailure::Rejected(error))) => super::err(classify_write_error("커밋", error)),
            Ok(Err(CommitFailure::NotSent)) => failure(spike_v3_write::lost_before_commit().code),
            Ok(Err(CommitFailure::Unknown)) | Err(_) => failure("WIRE.COMMIT_UNKNOWN"),
        }
    };
    match tokio::time::timeout_at(tokio::time::Instant::from_std(expires), operation).await {
        Ok(result) => result,
        Err(_) if commit_sent => failure("WIRE.COMMIT_UNKNOWN"),
        Err(_) => failure("WIRE.DEADLINE_EXCEEDED"),
    }
}

#[cfg(test)]
mod before_commit_classification_tests {
    use super::before_commit_sqlstate;

    #[test]
    fn statement_timeout_is_not_an_internal_error() {
        assert_eq!(before_commit_sqlstate(Some("57014"))["code"], "WIRE.DEADLINE_EXCEEDED");
        assert_eq!(before_commit_sqlstate(Some("40001"))["code"], "WIRE.CONFLICT");
        assert_eq!(before_commit_sqlstate(Some("40P01"))["code"], "WIRE.CONFLICT");
        assert_eq!(before_commit_sqlstate(Some("23505"))["code"], "WIRE.INTERNAL");
        assert_eq!(before_commit_sqlstate(None)["code"], "WIRE.INTERNAL");
    }
}

#[cfg(test)]
mod isolation_selection_tests {
    use super::transaction_setup;
    use serde_json::json;
    use std::time::Duration;

    #[test]
    fn write_extension_owner_selects_strictest_allowed_transition_before_queries() {
        let facts = json!({"resources":{"Event":{
            "transitions":{
                "plain":{"isolation":null},
                "guarded":{"isolation":"serializable"}
            },
            "extensions":{
                "plain":{"access":{"Event.plain":{}}},
                "mixed":{"access":{"Event.plain":{},"Event.guarded":{}}}
            }
        }}});
        let plain = transaction_setup(&facts, "Event.plain", Duration::from_millis(1000));
        let mixed = transaction_setup(&facts, "Event.mixed", Duration::from_millis(1000));
        assert!(plain.starts_with("SET TRANSACTION ISOLATION LEVEL READ COMMITTED;"));
        assert!(mixed.starts_with("SET TRANSACTION ISOLATION LEVEL SERIALIZABLE;"));
    }
}
