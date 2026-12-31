#![cfg(feature = "mysql")]
//! JOB-07 on MySQL 8.4: `aip service jobs effects` and `jobs retry` against a real MySQL. The journal row is made the way the
//! runtime makes it (an UNKNOWN receipt keyed by the hash of the effect path); the command line then settles it. Run with
//! `-- --ignored` against a run-owned container (`scripts/mysql-live-fixture.sh`) with `AIP_TEST_MYSQL_URL` set.
use aip_execution::NewRun;
use aip_migrate::mysql_driver::MysqlDriver;
use aip_migrate::mysql_driver::mysql_async::prelude::Queryable;
use aip_migrate::mysql_jobs::MysqlJobStore;
use aip_service::{Command, Effects, Jobs, SettleEffect};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[path = "support/mysql_commit_fault.rs"]
mod commit_fault;

const META: &str = "aip_t_effects_cli";
const SOURCE: &str = "aip_t_effects_cli_src";
const FACTS: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const ADMIN_ENV: &str = "AIP_T_EFFECTS_CLI_ADMIN_URL";
const OPERATOR_ENV: &str = "AIP_T_EFFECTS_CLI_OPERATOR_URL";

fn effect_hash(endpoint: &str, name: &str) -> String {
    let path = format!("http.{endpoint}:{}", spike_v1_fixture::digest(&json!(name)));
    spike_v1_fixture::digest(&json!(path))
}

fn args(run: &str, key: &str, outcome: Option<&str>, reason: Option<&str>) -> SettleEffect {
    SettleEffect {
        run: run.into(),
        key: key.into(),
        outcome: outcome.map(Into::into),
        lookup: false,
        operator: "ops-alice".into(),
        reason: reason.map(Into::into),
        status: None,
        body: None,
        endpoint: Some("crm".into()),
        effect_name: Some("charge-1".into()),
        prefix: None,
    }
}

async fn effects(config: &std::path::Path, command: Effects) -> Result<Value, Value> {
    aip_service::run(Command::Jobs { config: config.to_path_buf(), command: Jobs::Effects { command } }).await
}

/// A provider status endpoint: answers `GET /status` with whatever `reply` holds.
async fn status_provider(reply: std::sync::Arc<std::sync::Mutex<(u16, Value)>>) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let reply = reply.clone();
            tokio::spawn(async move {
                let mut buffer = [0_u8; 2048];
                let _ = stream.read(&mut buffer).await;
                let (status, body) = reply.lock().unwrap().clone();
                let body = body.to_string();
                let _ = stream
                    .write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    )
                    .await;
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn an_operator_settles_an_unknown_effect_on_mysql_and_the_redrive_replays_it() {
    let admin_url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
    aip_test_support::validate_mysql_admin_url(&admin_url).unwrap();
    let driver = MysqlDriver::connect(&admin_url).await.unwrap();
    let mut db = driver.pool().get_conn().await.unwrap();
    for schema in [META, SOURCE] {
        db.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
    }
    db.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
    db.query_drop(format!("CREATE TABLE `{SOURCE}`.`t` (id INT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
    driver.ensure_meta_schema_bootstrap(META, SOURCE, FACTS).await.unwrap();
    let store = MysqlJobStore::new(META).unwrap();
    let new_run = |key: &str| NewRun {
        owner: "owner-1".into(),
        actor: 7,
        grant: json!({"issuer": "https://issuer.example", "subject": "s"}),
        operation: "callout".into(),
        contract: "c".repeat(64),
        deployment: FACTS.into(),
        implementation: "i".repeat(64),
        input: json!({}),
        key: key.into(),
        timeout_ms: 5_000,
        max_attempts: 3,
        ttl_ms: 600_000,
        delay_ms: 0,
        trace_id: None,
    };
    // A job that failed with an unknown effect, journaled the way the runtime journals it.
    let run = store.enqueue(&mut db, new_run("settle-1")).await.unwrap();
    let id = run.id.clone();
    let key = effect_hash("crm", "charge-1");
    let digest = "d".repeat(64);
    db.query_drop(format!("UPDATE `{META}`.`aip_jobs` SET state='FAILED', error='WIRE.EFFECT_UNKNOWN', result_expires_at=DATE_ADD(UTC_TIMESTAMP(6), INTERVAL 1 HOUR) WHERE id='{id}'")).await.unwrap();
    db.query_drop(format!(
        "INSERT INTO `{META}`.`aip_effects`(run_id,effect_key,request_digest,state,result) VALUES('{id}','{key}','{digest}','UNKNOWN',NULL)"
    ))
    .await
    .unwrap();
    // A data effect of the same run, keyed like any other effect: it can never be settled with an HTTP receipt.
    let data_key = spike_v1_fixture::digest(&json!("apply.Order:something"));
    db.query_drop(format!(
        "INSERT INTO `{META}`.`aip_effects`(run_id,effect_key,request_digest,state,result) VALUES('{id}','{data_key}','{digest}','UNKNOWN',NULL)"
    ))
    .await
    .unwrap();

    let directory = std::env::temp_dir().join(format!("aip-t-effects-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    struct Remove(std::path::PathBuf);
    impl Drop for Remove {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _remove = Remove(directory.clone());
    std::fs::write(directory.join("mapping.json"), json!({"schema":SOURCE,"tables":{}}).to_string()).unwrap();
    std::fs::write(directory.join("jwks.json"), json!({"keys":[]}).to_string()).unwrap();
    let reply = std::sync::Arc::new(std::sync::Mutex::new((404_u16, json!({}))));
    let port = status_provider(reply.clone()).await;
    let config = directory.join("service.json");
    std::fs::write(
        &config,
        json!({"schema":META,"external_mapping":"mapping.json","database_adapter":"mysql","database_url_env":ADMIN_ENV,"migrate_database_url_env":OPERATOR_ENV,
            "listen":"127.0.0.1:0","wire":"decimal","rate_limit":null,
            "auth":{"issuer":"https://issuer.example","audience":"aip-api","jwks":{"kind":"file","path":"jwks.json"}},
            "workers":{"directory":directory,"language":"node","integrations":[
                {"name":"crm","url":format!("http://127.0.0.1:{port}/crm"),"method":"POST","timeout_ms":1000,"max_request_bytes":4096,"max_response_bytes":4096,
                 "allow_loopback":true,"dns_refresh_seconds":0,
                 "status_lookup":{"endpoint":"crm.status","key_param":"key","applied_statuses":[200],"applied_json_pointer":"/state","applied_values":["captured"],"not_applied_statuses":[404]}},
                {"name":"crm.status","url":format!("http://127.0.0.1:{port}/status"),"method":"GET","timeout_ms":1000,"max_request_bytes":4096,"max_response_bytes":4096,
                 "allow_loopback":true,"dns_refresh_seconds":0,"query_params":["key"]}]}})
        .to_string(),
    )
    .unwrap();
    // SAFETY: this binary has one live test; the packet-recognition test never reads these variables.
    unsafe {
        std::env::set_var(ADMIN_ENV, &admin_url);
        std::env::set_var(OPERATOR_ENV, &admin_url);
    }
    let ledger = || async {
        let mut conn = driver.pool().get_conn().await.unwrap();
        conn.query_first::<i64, _>(format!("SELECT COUNT(*) FROM `{META}`.`aip_effect_settlements`")).await.ok().flatten().unwrap_or(0)
    };
    let cell = |sql: String| async {
        let mut conn = driver.pool().get_conn().await.unwrap();
        conn.query_first::<Option<String>, _>(sql).await.unwrap().flatten()
    };
    let unresolved =
        || cell(format!("SELECT COUNT(*) FROM `{META}`.`aip_effects` WHERE run_id='{id}' AND state IN ('UNKNOWN','PENDING') AND result IS NULL"));

    // A. The unresolved effects of the failed run are listed, payload-free.
    let listed = effects(&config, Effects::List { run: Some(id.clone()), limit: 50 }).await.unwrap();
    assert_eq!(listed["effects"].as_array().unwrap().len(), 2, "{listed}");
    assert!(listed["effects"].as_array().unwrap().iter().all(|e| e["settleable"] == true && e["state"] == "UNKNOWN"), "{listed}");
    assert!(listed["effects"].as_array().unwrap().iter().any(|e| e["effectKey"] == key.as_str()), "{listed}");

    // The ordinary operator listing uses the same eligibility contract as PostgreSQL.
    let list = |state: Option<String>, operation: Option<String>, limit: i64| {
        aip_service::run(Command::Jobs { config: config.clone(), command: Jobs::List { state, operation, limit } })
    };
    let page = list(Some("FAILED".into()), Some("callout".into()), 1).await.unwrap();
    let jobs = page["jobs"].as_array().unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0]["id"], id);
    assert_eq!(jobs[0]["unsettledEffects"], 2);
    assert_eq!(jobs[0]["redrivable"], false);
    for field in ["input", "output", "grant", "grantData", "result"] {
        assert!(jobs[0].get(field).is_none(), "{field}");
    }
    assert_eq!(list(Some("QUEUED".into()), None, 50).await.unwrap()["jobs"], json!([]));
    assert_eq!(list(None, Some("callout ".into()), 50).await.unwrap()["jobs"], json!([]));
    assert_eq!(list(Some("unknown".into()), None, 50).await.unwrap_err()["code"], "BAD_JOBS_QUERY");
    assert_eq!(list(None, None, 0).await.unwrap_err()["code"], "BAD_JOBS_QUERY");

    // B. A redrive is refused while an effect is unresolved.
    let retry = aip_service::run(Command::Jobs { config: config.clone(), command: Jobs::Retry { id: id.clone() } }).await.unwrap_err();
    assert_eq!(retry["code"], "WIRE.EFFECT_UNKNOWN", "{retry}");

    // C. Refusals change nothing.
    let before = ledger().await;
    let cases: Vec<(&str, SettleEffect, &str)> = vec![
        (
            "no proof of the effect kind",
            SettleEffect { endpoint: None, effect_name: None, status: Some(200), ..args(&id, &key, Some("applied"), Some("x")) },
            "BAD_EFFECT_SETTLEMENT",
        ),
        (
            "wrong effect name",
            SettleEffect { effect_name: Some("charge-2".into()), status: Some(200), ..args(&id, &key, Some("applied"), Some("x")) },
            "EFFECT_NOT_SETTLEABLE",
        ),
        (
            "wrong endpoint",
            SettleEffect { endpoint: Some("other".into()), status: Some(200), ..args(&id, &key, Some("applied"), Some("x")) },
            "EFFECT_NOT_SETTLEABLE",
        ),
        (
            "a data effect passed off as an HTTP effect",
            SettleEffect { status: Some(200), ..args(&id, &data_key, Some("applied"), Some("x")) },
            "EFFECT_NOT_SETTLEABLE",
        ),
        ("no reason", SettleEffect { status: Some(200), ..args(&id, &key, Some("applied"), None) }, "BAD_EFFECT_SETTLEMENT"),
        (
            "blank operator",
            SettleEffect { operator: " ".into(), status: Some(200), ..args(&id, &key, Some("applied"), Some("x")) },
            "BAD_EFFECT_SETTLEMENT",
        ),
        ("applied without a status", args(&id, &key, Some("applied"), Some("x")), "BAD_EFFECT_SETTLEMENT"),
        (
            "nonportable receipt",
            SettleEffect {
                status: Some(200),
                body: Some(json!({"nested":["bad\0value"]}).to_string()),
                ..args(&id, &key, Some("applied"), Some("x"))
            },
            "BAD_EFFECT_SETTLEMENT",
        ),
        (
            "not applied with a receipt",
            SettleEffect { status: Some(200), ..args(&id, &key, Some("not-applied"), Some("x")) },
            "BAD_EFFECT_SETTLEMENT",
        ),
        (
            "unknown run",
            SettleEffect { status: Some(200), ..args("00000000-0000-4000-8000-000000000000", &key, Some("applied"), Some("x")) },
            "JOB_NOT_FOUND",
        ),
    ];
    for (label, case, code) in cases {
        let refused = effects(&config, Effects::Settle(case)).await.unwrap_err();
        assert_eq!(refused["code"], code, "{label}: {refused}");
        assert_eq!(ledger().await, before, "{label} left a ledger row");
    }
    assert_eq!(unresolved().await.as_deref(), Some("2"));

    // D. Authority: a role that cannot write the ledger cannot settle.
    let endpoint = admin_url.split_once('@').unwrap().1.split('/').next().unwrap().to_owned();
    db.query_drop("DROP USER IF EXISTS 'aip_t_eff_ro'@'%'").await.unwrap();
    db.query_drop("CREATE USER 'aip_t_eff_ro'@'%' IDENTIFIED BY 'eff_test_only'").await.unwrap();
    db.query_drop(format!("GRANT SELECT,UPDATE ON `{META}`.* TO 'aip_t_eff_ro'@'%'")).await.unwrap();
    unsafe {
        std::env::set_var(OPERATOR_ENV, format!("mysql://aip_t_eff_ro:eff_test_only@{endpoint}/{META}"));
    }
    let denied = effects(&config, Effects::Settle(SettleEffect { status: Some(200), ..args(&id, &key, Some("applied"), Some("seen in dashboard")) }))
        .await
        .unwrap_err();
    assert!(["EFFECTS_FAILED", "EFFECTS_UNAVAILABLE"].contains(&denied["code"].as_str().unwrap()), "{denied}");
    assert_eq!(unresolved().await.as_deref(), Some("2"), "a role without ledger privileges leaves the effect unresolved");
    unsafe {
        std::env::set_var(OPERATOR_ENV, &admin_url);
    }
    db.query_drop("DROP USER 'aip_t_eff_ro'@'%'").await.unwrap();

    // E. Applied: the operator supplies the receipt the job will replay.
    let applied = effects(
        &config,
        Effects::Settle(SettleEffect {
            status: Some(200),
            body: Some("{\"id\":\"ch_dashboard\"}".into()),
            ..args(&id, &key, Some("applied"), Some("charge ch_dashboard visible in the provider dashboard"))
        }),
    )
    .await
    .unwrap();
    assert_eq!((applied["outcome"].as_str(), applied["priorState"].as_str()), (Some("APPLIED"), Some("UNKNOWN")), "{applied}");
    let row = cell(format!("SELECT CONCAT(state,' ',CAST(result AS CHAR)) FROM `{META}`.`aip_effects` WHERE run_id='{id}' AND effect_key='{key}'"))
        .await
        .unwrap();
    assert!(row.starts_with("SUCCEEDED ") && row.contains("ch_dashboard") && row.contains("\"status\": 200"), "{row}");
    let again =
        effects(&config, Effects::Settle(SettleEffect { status: Some(200), ..args(&id, &key, Some("applied"), Some("again")) })).await.unwrap_err();
    assert_eq!(again["code"], "EFFECT_NOT_UNRESOLVED", "{again}");
    let history = effects(&config, Effects::History { run: Some(id.clone()), limit: 10 }).await.unwrap();
    let entry = &history["settlements"][0];
    assert_eq!(
        (entry["operator"].as_str(), entry["endpoint"].as_str(), entry["outcome"].as_str()),
        (Some("ops-alice"), Some("crm"), Some("APPLIED"))
    );
    assert_eq!(entry["receipt"]["body"]["id"], "ch_dashboard");
    assert_eq!(history["settlements"].as_array().unwrap().len(), 1);
    let update = db.query_drop(format!("UPDATE `{META}`.`aip_effect_settlements` SET reason='x'")).await;
    let delete = db.query_drop(format!("DELETE FROM `{META}`.`aip_effect_settlements`")).await;
    assert!(update.is_err() && delete.is_err(), "the ledger is append-only");

    // F. The data effect is still unresolved, so the redrive stays refused; resolve it by hand as the runtime would not.
    let still = aip_service::run(Command::Jobs { config: config.clone(), command: Jobs::Retry { id: id.clone() } }).await.unwrap_err();
    assert_eq!(still["code"], "WIRE.EFFECT_UNKNOWN", "{still}");
    db.query_drop(format!(
        "UPDATE `{META}`.`aip_effects` SET state='SUCCEEDED', result=CAST('{{\"ok\":true}}' AS JSON) WHERE run_id='{id}' AND effect_key='{data_key}'"
    ))
    .await
    .unwrap();
    let page = list(Some("FAILED".into()), None, 50).await.unwrap();
    assert_eq!(page["jobs"][0]["unsettledEffects"], 0);
    assert_eq!(page["jobs"][0]["redrivable"], true);
    db.exec_drop(format!("UPDATE `{META}`.`aip_jobs` SET deployment_digest=? WHERE id=?"), ("x".repeat(64), &id)).await.unwrap();
    let foreign = list(Some("FAILED".into()), None, 50).await.unwrap();
    assert_eq!(foreign["jobs"][0]["unsettledEffects"], 0);
    assert_eq!(foreign["jobs"][0]["redrivable"], false);
    db.exec_drop(format!("UPDATE `{META}`.`aip_jobs` SET deployment_digest=? WHERE id=?"), (FACTS, &id)).await.unwrap();
    let queued = aip_service::run(Command::Jobs { config: config.clone(), command: Jobs::Retry { id: id.clone() } }).await.unwrap();
    assert_eq!((queued["state"].as_str(), queued["id"].as_str()), (Some("QUEUED"), Some(id.as_str())), "{queued}");

    // A concurrent job/effect transition holds the same job lock as the
    // runtime. The operator must wait, then see the newly committed journal
    // row before deciding whether redrive is permitted.
    let concurrent = store.enqueue(&mut db, new_run("concurrent-redrive")).await.unwrap().id;
    db.exec_drop(
        format!("UPDATE `{META}`.`aip_jobs` SET state='FAILED',error='WIRE.EFFECT_UNKNOWN',result_expires_at=DATE_ADD(UTC_TIMESTAMP(6),INTERVAL 1 HOUR) WHERE id=?"),
        (&concurrent,),
    ).await.unwrap();
    let mut writer = db.start_transaction(Default::default()).await.unwrap();
    let locked: Option<String> =
        writer.exec_first(format!("SELECT id FROM `{META}`.`aip_jobs` WHERE id=? FOR UPDATE"), (&concurrent,)).await.unwrap();
    assert_eq!(locked.as_deref(), Some(concurrent.as_str()));
    writer
        .exec_drop(
            format!("INSERT INTO `{META}`.`aip_effects`(run_id,effect_key,request_digest,state,result) VALUES(?,?,?,'PENDING',NULL)"),
            (&concurrent, &key, &digest),
        )
        .await
        .unwrap();

    let mut observer = driver.pool().get_conn().await.unwrap();
    let request = aip_service::run(Command::Jobs { config: config.clone(), command: Jobs::Retry { id: concurrent.clone() } });
    let release = async {
        // Wait for the actual row lock wait, not a timing-dependent sleep.
        let observed = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let waiting: Option<u64> = observer.exec_first(
                    "SELECT COUNT(*) FROM performance_schema.data_lock_waits w JOIN performance_schema.data_locks l ON w.REQUESTING_ENGINE_LOCK_ID=l.ENGINE_LOCK_ID WHERE l.OBJECT_SCHEMA=? AND l.OBJECT_NAME='aip_jobs'",
                    (META,)
                ).await.unwrap();
                if waiting.is_some_and(|n| n>0) { break; }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        }).await;
        writer.commit().await.unwrap();
        assert!(observed.is_ok(), "operator must reach the job row lock before the journal is committed");
    };
    let (outcome, ()) = tokio::join!(request, release);
    let refused = outcome.unwrap_err();
    assert_eq!(refused["code"], "WIRE.EFFECT_UNKNOWN", "{refused}");
    assert_eq!(cell(format!("SELECT state FROM `{META}`.`aip_jobs` WHERE id='{concurrent}'")).await.as_deref(), Some("FAILED"));
    assert_eq!(cell(format!("SELECT state FROM `{META}`.`aip_effects` WHERE run_id='{concurrent}'")).await.as_deref(), Some("PENDING"));

    // With the effect settled, two operator commands racing for the same
    // retained run can queue it exactly once.
    db.exec_drop(
        format!("UPDATE `{META}`.`aip_effects` SET state='SUCCEEDED',result=CAST(? AS JSON) WHERE run_id=? AND effect_key=?"),
        (json!({"ok":true}).to_string(), &concurrent, &key),
    )
    .await
    .unwrap();
    let retry_same = || aip_service::run(Command::Jobs { config: config.clone(), command: Jobs::Retry { id: concurrent.clone() } });
    let (a, b) = tokio::join!(retry_same(), retry_same());
    let (accepted, rejected) = match (a, b) {
        (Ok(value), Err(failure)) | (Err(failure), Ok(value)) => (value, failure),
        other => panic!("expected one queued result and one refusal: {other:?}"),
    };
    assert_eq!(accepted["state"], "QUEUED");
    assert_eq!(rejected["code"], "JOB_NOT_FAILED");
    assert_eq!(cell(format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE id='{concurrent}'")).await.as_deref(), Some("1"));
    drop(observer);

    // G. Not applied: the redrive reopens the entry as a certain-not-sent failure and resends under the same provider key.
    let second = store.enqueue(&mut db, new_run("settle-2")).await.unwrap().id;
    let key2 = effect_hash("crm", "charge-1");
    db.query_drop(format!("UPDATE `{META}`.`aip_jobs` SET state='FAILED', error='WIRE.EFFECT_UNKNOWN', result_expires_at=DATE_ADD(UTC_TIMESTAMP(6), INTERVAL 1 HOUR) WHERE id='{second}'")).await.unwrap();
    db.query_drop(format!(
        "INSERT INTO `{META}`.`aip_effects`(run_id,effect_key,request_digest,state,result) VALUES('{second}','{key2}','{digest}','PENDING',NULL)"
    ))
    .await
    .unwrap();
    let not_applied =
        effects(&config, Effects::Settle(args(&second, &key2, Some("not-applied"), Some("provider confirms no record of the request"))))
            .await
            .unwrap();
    assert_eq!((not_applied["outcome"].as_str(), not_applied["priorState"].as_str()), (Some("NOT_APPLIED"), Some("PENDING")), "{not_applied}");
    let row = cell(format!("SELECT CONCAT(state,' ',CAST(result AS CHAR)) FROM `{META}`.`aip_effects` WHERE run_id='{second}'")).await.unwrap();
    assert!(row.starts_with("FAILED ") && row.contains("WIRE.DELIVERY_FAILED") && row.contains("retryableHttp"), "{row}");

    // H. Provider status lookup: inconclusive answers change nothing, a conclusive one settles with its evidence.
    let third = store.enqueue(&mut db, new_run("settle-3")).await.unwrap().id;
    db.query_drop(format!("UPDATE `{META}`.`aip_jobs` SET state='FAILED', error='WIRE.EFFECT_UNKNOWN', result_expires_at=DATE_ADD(UTC_TIMESTAMP(6), INTERVAL 1 HOUR) WHERE id='{third}'")).await.unwrap();
    db.query_drop(format!(
        "INSERT INTO `{META}`.`aip_effects`(run_id,effect_key,request_digest,state,result) VALUES('{third}','{key2}','{digest}','UNKNOWN',NULL)"
    ))
    .await
    .unwrap();
    let lookup = SettleEffect { lookup: true, ..args(&third, &key2, None, None) };
    *reply.lock().unwrap() = (200, json!({"state":"pending"}));
    assert_eq!(effects(&config, Effects::Settle(lookup.clone())).await.unwrap_err()["code"], "LOOKUP_INCONCLUSIVE");
    *reply.lock().unwrap() = (500, json!({}));
    assert_eq!(effects(&config, Effects::Settle(lookup.clone())).await.unwrap_err()["code"], "LOOKUP_INCONCLUSIVE");
    assert_eq!(cell(format!("SELECT COUNT(*) FROM `{META}`.`aip_effects` WHERE run_id='{third}' AND state='UNKNOWN'")).await.as_deref(), Some("1"));
    *reply.lock().unwrap() = (200, json!({"state":"captured","id":"ch_found"}));
    let found = effects(&config, Effects::Settle(lookup)).await.unwrap();
    assert_eq!(found["outcome"], "APPLIED", "{found}");
    let entry = &effects(&config, Effects::History { run: Some(third.clone()), limit: 5 }).await.unwrap()["settlements"][0];
    assert_eq!((entry["evidence"]["lookup"]["endpoint"].as_str(), entry["evidence"]["lookup"]["status"].as_i64()), (Some("crm.status"), Some(200)));
    assert_eq!(entry["receipt"]["body"]["id"], "ch_found");

    // I. A job that is not FAILED has no settleable effect.
    let live = store.enqueue(&mut db, new_run("settle-live")).await.unwrap().id;
    db.query_drop(format!(
        "INSERT INTO `{META}`.`aip_effects`(run_id,effect_key,request_digest,state,result) VALUES('{live}','{key2}','{digest}','UNKNOWN',NULL)"
    ))
    .await
    .unwrap();
    let refused =
        effects(&config, Effects::Settle(SettleEffect { status: Some(200), ..args(&live, &key2, Some("applied"), Some("x")) })).await.unwrap_err();
    assert_eq!(refused["code"], "JOB_NOT_FAILED", "{refused}");

    // J. Both uncertain COMMIT outcomes must be observable through the
    // normal operator interface. The direct fixture connection is the
    // independent truth source; the command uses the one-shot proxy only.
    for fault in [commit_fault::Fault::BeforeCommit, commit_fault::Fault::AfterCommitOk] {
        let label = if fault.committed() { "ack-lost" } else { "not-sent" };
        let retry_id = store.enqueue(&mut db, new_run(&format!("retry-{label}"))).await.unwrap().id;
        db.exec_drop(
            format!("UPDATE `{META}`.`aip_jobs` SET state='FAILED',error='WIRE.EFFECT_UNKNOWN',result_expires_at=DATE_ADD(UTC_TIMESTAMP(6),INTERVAL 1 HOUR) WHERE id=?"),
            (&retry_id,),
        ).await.unwrap();
        let (proxy, fired) = commit_fault::start(&admin_url, fault).await;
        // This binary has one live test; the other test is pure packet
        // recognition and does not read environment variables.
        unsafe { std::env::set_var(OPERATOR_ENV, &proxy.url); }
        let uncertain = aip_service::run(Command::Jobs { config: config.clone(), command: Jobs::Retry { id: retry_id.clone() } }).await;
        unsafe { std::env::set_var(OPERATOR_ENV, &admin_url); }
        tokio::time::timeout(std::time::Duration::from_secs(2), fired).await.expect("retry COMMIT fault must fire").unwrap();
        drop(proxy);
        assert_eq!(uncertain.unwrap_err()["code"], "JOBS_UNSETTLED", "{fault:?}");
        let actual = cell(format!("SELECT state FROM `{META}`.`aip_jobs` WHERE id='{retry_id}'")).await;
        assert_eq!(actual.as_deref(), Some(if fault.committed() { "QUEUED" } else { "FAILED" }), "{fault:?}");
        let listing = list(None, Some("callout".into()), 500).await.unwrap();
        let entry = listing["jobs"].as_array().unwrap().iter().find(|entry| entry["id"] == retry_id.as_str()).expect("retained run is visible to operators");
        assert_eq!(entry["state"], if fault.committed() { "QUEUED" } else { "FAILED" });
        assert_eq!(entry["redrivable"], !fault.committed());
        let repeated = aip_service::run(Command::Jobs { config: config.clone(), command: Jobs::Retry { id: retry_id.clone() } }).await;
        if fault.committed() {
            assert_eq!(repeated.unwrap_err()["code"], "JOB_NOT_FAILED", "{fault:?}");
        } else {
            assert_eq!(repeated.unwrap()["state"], "QUEUED", "{fault:?}");
        }
        assert_eq!(cell(format!("SELECT COUNT(*) FROM `{META}`.`aip_jobs` WHERE id='{retry_id}'")).await.as_deref(), Some("1"));
        assert_eq!(cell(format!("SELECT state FROM `{META}`.`aip_jobs` WHERE id='{retry_id}'")).await.as_deref(), Some("QUEUED"));

        let replay = store.enqueue(&mut db, new_run(&format!("retry-{label}"))).await.unwrap();
        assert_eq!(replay.id, retry_id, "same admission key retains the original run");
        assert!(replay.replayed);

        let settle_id = store.enqueue(&mut db, new_run(&format!("settlement-{label}"))).await.unwrap().id;
        db.exec_drop(
            format!("UPDATE `{META}`.`aip_jobs` SET state='FAILED',error='WIRE.EFFECT_UNKNOWN',result_expires_at=DATE_ADD(UTC_TIMESTAMP(6),INTERVAL 1 HOUR) WHERE id=?"),
            (&settle_id,),
        ).await.unwrap();
        db.exec_drop(
            format!("INSERT INTO `{META}`.`aip_effects`(run_id,effect_key,request_digest,state,result) VALUES(?,?,?,'UNKNOWN',NULL)"),
            (&settle_id, &key, &digest),
        ).await.unwrap();
        let request = SettleEffect {
            status: Some(200),
            body: Some(json!({"receipt":label}).to_string()),
            ..args(&settle_id, &key, Some("applied"), Some("fixture provider receipt"))
        };
        let (proxy, fired) = commit_fault::start(&admin_url, fault).await;
        unsafe { std::env::set_var(OPERATOR_ENV, &proxy.url); }
        let uncertain = effects(&config, Effects::Settle(request.clone())).await;
        unsafe { std::env::set_var(OPERATOR_ENV, &admin_url); }
        tokio::time::timeout(std::time::Duration::from_secs(2), fired).await.expect("settlement COMMIT fault must fire").unwrap();
        drop(proxy);
        assert_eq!(uncertain.unwrap_err()["code"], "EFFECTS_UNSETTLED", "{fault:?}");
        let history = effects(&config, Effects::History { run: Some(settle_id.clone()), limit: 10 }).await.unwrap();
        assert_eq!(history["settlements"].as_array().unwrap().len(), if fault.committed() { 1 } else { 0 }, "{fault:?}");
        let actual = cell(format!("SELECT state FROM `{META}`.`aip_effects` WHERE run_id='{settle_id}' AND effect_key='{key}'")).await;
        assert_eq!(actual.as_deref(), Some(if fault.committed() { "SUCCEEDED" } else { "UNKNOWN" }), "{fault:?}");
        let repeated = effects(&config, Effects::Settle(request)).await;
        if fault.committed() {
            assert_eq!(repeated.unwrap_err()["code"], "EFFECT_NOT_UNRESOLVED", "{fault:?}");
        } else {
            assert_eq!(repeated.unwrap()["outcome"], "APPLIED", "{fault:?}");
        }
        let history = effects(&config, Effects::History { run: Some(settle_id.clone()), limit: 10 }).await.unwrap();
        let entries = history["settlements"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{fault:?}: duplicate settlement");
        assert_eq!(entries[0]["receipt"]["body"]["receipt"], label);
        assert_eq!(entries[0]["runId"], settle_id.as_str());
        assert_eq!(entries[0]["effectKey"], key.as_str());
        assert_eq!(entries[0]["priorState"], "UNKNOWN");
        assert_eq!(entries[0]["outcome"], "APPLIED");
        assert_eq!(cell(format!("SELECT state FROM `{META}`.`aip_effects` WHERE run_id='{settle_id}' AND effect_key='{key}'")).await.as_deref(), Some("SUCCEEDED"));
        assert_eq!(cell(format!("SELECT state FROM `{META}`.`aip_jobs` WHERE id='{settle_id}'")).await.as_deref(), Some("FAILED"));
    }

    drop(db);
    driver.pool().clone().disconnect().await.unwrap();
}
