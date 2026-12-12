use serde_json::{json, Value};
use spike_v2_read::{
    id_wire::IdWire,
    plan::{Caller, Reject},
};
use tokio_postgres::{types::ToSql, Client};

async fn authorize(db: &Client, facts: &Value, name: &str, input: &Value, caller: &Caller, wire: IdWire) -> Result<(), Reject> {
    let plan = spike_v2_read::plan::plan_operation_authorization(facts, name, input, caller, wire)?;
    let params: Vec<&(dyn ToSql + Sync)> = plan.params.iter().map(|value| value as _).collect();
    let result = tokio::time::timeout(super::server::DB_PREFLIGHT_TIMEOUT, db.query_one(&plan.sql, &params)).await;
    match result {
        Ok(Ok(row)) if row.get::<_, bool>(0) => Ok(()),
        Ok(Ok(_)) => Err(Reject { code: "WIRE.ACCESS_DENIED", msg: "operation 실행 정책 거부".into() }),
        _ => Err(Reject { code: "WIRE.DB_UNAVAILABLE", msg: "operation 정책 평가 실패".into() }),
    }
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
    let result =
        match tokio::time::timeout(std::time::Duration::from_millis(deadline), invoke_inner(db, facts, body, caller, wire, config, launch)).await {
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
    let mut worker = match spike_v4_worker::Worker::try_start_configured(config.lang, config.dir.to_str().unwrap(), launch.clone()).await {
        Ok(worker) => worker,
        Err(_) => return json!({"ok":false,"code":"WIRE.WORKER_FAILED"}),
    };
    let deadline = facts["operations"][name]["deadlineMs"].as_u64().unwrap();
    let result = tokio::time::timeout(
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
