use serde_json::{json, Value};
use spike_v2_read::{
    id_wire::IdWire,
    plan::{Caller, Reject},
};
use tokio_postgres::{types::ToSql, Client};

pub(crate) async fn authorize(db: &Client, facts: &Value, name: &str, input: &Value, caller: &Caller, wire: IdWire) -> Result<(), Reject> {
    let plan = spike_v2_read::plan::plan_operation_authorization(facts, name, input, caller, wire)?;
    let params: Vec<&(dyn ToSql + Sync)> = plan.params.iter().map(|value| value as _).collect();
    let result = crate::budget::timeout(super::server::DB_PREFLIGHT_TIMEOUT, db.query_one(&plan.sql, &params)).await;
    match result {
        Ok(Ok(row)) if row.get::<_, bool>(0) => Ok(()),
        Ok(Ok(_)) => Err(Reject { code: "WIRE.ACCESS_DENIED", msg: "operation 실행 정책 거부".into() }),
        _ => Err(Reject { code: "WIRE.DB_UNAVAILABLE", msg: "operation 정책 평가 실패".into() }),
    }
}

/// Execute the compiler-checked native keyed projection without starting a worker.
/// Authorization and projection share one parameterized SQL statement and a miss is deliberately opaque.
pub async fn invoke_native_keyed(db: &mut Client, facts: &Value, body: &Value, caller: &Caller, wire: IdWire) -> Value {
    let Some(name) = body["operation"].as_str() else { return json!({"ok":false,"code":"WIRE.BAD_REQUEST"}) };
    let input = &body["input"];
    if let Err(error) = spike_v4_worker::validate_operation(facts, name, input, wire) {
        return json!({"ok":false,"code":error.code});
    }
    let plan = match spike_v2_read::plan::plan_native_keyed_operation(facts, name, input, caller, wire) {
        Ok(plan) => plan,
        Err(error) => return json!({"ok":false,"code":error.code}),
    };
    let params: Vec<&(dyn ToSql + Sync)> = plan.params.iter().map(|value| value as _).collect();
    let row = match crate::budget::timeout_declared(std::time::Duration::from_millis(plan.deadline_ms), db.query_opt(&plan.sql, &params)).await {
        Ok(Ok(Some(row))) => row,
        Ok(Ok(None)) => return json!({"ok":false,"code":"WIRE.ACCESS_DENIED"}),
        _ => return json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE"}),
    };
    let mut output: Value = match row.try_get(0) {
        Ok(value) => value,
        Err(_) => return json!({"ok":false,"code":"WIRE.OUTPUT_INVALID"}),
    };
    if let Err(error) = check_native_output(facts, &facts["operations"][name]["output"], &output) {
        return json!({"ok":false,"code":error.code});
    }
    match spike_v2_read::id_wire::encode_rows(vec![output], &plan.output_type, wire) {
        Ok(mut rows) if rows.len() == 1 => {
            output = rows.remove(0);
            json!({"ok":true,"output":output})
        }
        Ok(_) => json!({"ok":false,"code":"WIRE.OUTPUT_INVALID"}),
        Err(error) => json!({"ok":false,"code":error.code}),
    }
}

fn check_native_output(facts: &Value, declared: &Value, output: &Value) -> Result<(), Reject> {
    let invalid = || Reject { code: "WIRE.OUTPUT_INVALID", msg: "native operation 출력 계약 불일치".into() };
    let object = output.as_object().ok_or_else(invalid)?;
    let fields = declared.as_array().ok_or_else(invalid)?;
    if object.len() != fields.len() || fields.iter().any(|field| !object.contains_key(field[0].as_str().unwrap_or(""))) {
        return Err(invalid());
    }
    for field in fields {
        let name = field[0].as_str().ok_or_else(invalid)?;
        let ty = field[1].as_str().ok_or_else(invalid)?;
        let value = object.get(name).ok_or_else(invalid)?;
        if value.is_null() {
            if ty.ends_with('?') {
                continue;
            }
            return Err(invalid());
        }
        let base = ty.trim_end_matches('?');
        let valid = match spike_v2_read::sqlgen::ref_target(base) {
            Some(resource) if spike_v2_read::id_wire::id_kind(facts, resource) == "uuid" => {
                value.as_str().is_some_and(|text| spike_v2_read::id_wire::parse_uuid(text).is_ok())
            }
            Some(_) => value.as_i64().is_some_and(|id| id >= 0),
            None if base == "Bool" => value.is_boolean(),
            _ => false,
        };
        if !valid {
            return Err(invalid());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub async fn invoke_with_launch(
    db: &mut Client,
    facts: &Value,
    body: &Value,
    caller: &Caller,
    wire: IdWire,
    config: &super::server::ReadExtensions,
    launch: &spike_v4_worker::WorkerLaunchConfig,
) -> Value {
    let started = std::time::Instant::now();
    let op_name = body["operation"].as_str().unwrap_or("unknown");
    let deadline = facts["operations"][op_name]["deadlineMs"].as_u64().unwrap_or(30_000);
    let result = match crate::budget::timeout_declared(
        std::time::Duration::from_millis(deadline),
        invoke_inner(db, facts, body, caller, wire, config, launch),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => json!({"ok":false,"code":"WIRE.DEADLINE_EXCEEDED"}),
    };
    let (status, code) = if result["ok"] == true { (200, None) } else { (400, result["code"].as_str()) };
    crate::metrics::observe_operation(op_name, status, code, started.elapsed());
    result
}

#[allow(clippy::too_many_arguments)]
async fn invoke_inner(
    db: &mut Client,
    facts: &Value,
    body: &Value,
    caller: &Caller,
    wire: IdWire,
    config: &super::server::ReadExtensions,
    launch: &spike_v4_worker::WorkerLaunchConfig,
) -> Value {
    let name = body["operation"].as_str().unwrap();
    let input = &body["input"];
    if let Err(error) = authorize(db, facts, name, input, caller, wire).await {
        return json!({"ok":false,"code":error.code});
    }
    // BIZ-03: declared requirements, only for a caller that passed `allow`.
    if let Err(error) = crate::rule_refusal::check(&*db, facts, name, input, caller, wire).await {
        return crate::rule_refusal::failure(&error);
    }
    let mut worker = match spike_v4_worker::Worker::try_start_configured(config.lang, config.dir.to_str().unwrap(), launch.clone()).await {
        Ok(worker) => worker,
        Err(_) => return json!({"ok":false,"code":"WIRE.WORKER_FAILED"}),
    };
    let deadline = facts["operations"][name]["deadlineMs"].as_u64().unwrap();
    let result = crate::budget::timeout_declared(
        std::time::Duration::from_millis(deadline),
        spike_v4_worker::invoke_operation(&mut worker, facts, name, input, caller, wire),
    )
    .await;
    if worker.stop_checked().await.is_err() {
        return json!({"ok":false,"code":"WIRE.WORKER_FAILED"});
    }
    match result {
        Ok(Ok(output)) => {
            let now = match db.query_one("SELECT clock_timestamp()::text", &[]).await {
                Ok(row) => row.get::<_, String>(0),
                Err(_) => return json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE"}),
            };
            let current = Caller { actor_id: caller.actor_id, now };
            match authorize(db, facts, name, input, &current, wire).await {
                Ok(()) => json!({"ok":true,"output":output}),
                Err(error) => json!({"ok":false,"code":error.code}),
            }
        }
        Ok(Err(error)) if error.code == "WIRE.EXTENSION_REJECTED" => {
            let now = match db.query_one("SELECT clock_timestamp()::text", &[]).await {
                Ok(row) => row.get::<_, String>(0),
                Err(_) => return json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE"}),
            };
            let current = Caller { actor_id: caller.actor_id, now };
            match authorize(db, facts, name, input, &current, wire).await {
                Ok(()) => crate::read_extension_failure(error, "operation 실행 거부"),
                Err(error) => json!({"ok":false,"code":error.code}),
            }
        }
        Ok(Err(error)) => json!({"ok":false,"code":error.code}),
        Err(_) => json!({"ok":false,"code":"WIRE.DEADLINE_EXCEEDED"}),
    }
}

#[cfg(test)]
mod native_output_tests {
    use super::*;

    #[test]
    fn native_output_requires_exact_typed_record_including_nullable_key() {
        let facts = json!({"resources":{"Topic":{"idKind":"integer"},"Forum":{"idKind":"integer"}}});
        let declared = json!([["topicId", "Id<Topic>", null], ["firstPost", "Bool", null], ["forumId", "Id<Forum>?", null]]);
        assert!(check_native_output(&facts, &declared, &json!({"topicId":3,"firstPost":false,"forumId":null})).is_ok());
        assert_eq!(
            check_native_output(&facts, &declared, &json!({"topicId":3,"firstPost":false,"forumId":null,"postId":4})).unwrap_err().code,
            "WIRE.OUTPUT_INVALID"
        );
        assert_eq!(
            check_native_output(&facts, &declared, &json!({"topicId":3,"firstPost":"false","forumId":null})).unwrap_err().code,
            "WIRE.OUTPUT_INVALID"
        );
        assert_eq!(check_native_output(&facts, &declared, &json!({"topicId":3,"firstPost":false})).unwrap_err().code, "WIRE.OUTPUT_INVALID");
    }
}
