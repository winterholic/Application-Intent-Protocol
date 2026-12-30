// Native optional PoC-runtime test of independently authored laboratory rules.
// Isolated random database only; no app-specific source, credentials or data.
mod common;
use aip_runtime::engine::Engine;
use aip_runtime::objects::ObjectStore;
use common::{call, fails, ok, sql_one};
use futures_util::FutureExt;
use serde_json::{Value, json};
use std::{panic::AssertUnwindSafe, sync::Arc};

const DEFINITION: &str = include_str!("fixtures/preservation-laboratory.aipoc");

fn string(value: &Value) -> String {
    value.as_str().expect("fixture UUID/string").to_owned()
}
async fn identify(engine: &Engine, label: &str) -> String {
    string(&sql_one(engine, &format!("INSERT INTO conservator (display_name) VALUES ('{label}') RETURNING id")).await)
}
async fn create(engine: &Engine, actor: &str, label: &str, key: &str) -> String {
    string(&ok(engine, "EstablishLab", Some(actor), json!({"label":label}), Some(key)).await["id"])
}
async fn grant(engine: &Engine, lab: &str, person: &str, rank: &str, days: u32) -> String {
    string(&sql_one(engine,&format!("INSERT INTO lab_duty(laboratory_id,technician_id,rank,admitted_at) VALUES ('{lab}','{person}','{rank}',now()-interval '{days} days') RETURNING id")).await)
}
async fn task(engine: &Engine, lab: &str, owner: &str) -> String {
    string(&sql_one(engine, &format!("INSERT INTO instrument_task(laboratory_id,assigned_id) VALUES ('{lab}','{owner}') RETURNING id")).await)
}
async fn state(engine: &Engine, id: &str) -> Value {
    sql_one(engine, &format!("SELECT state FROM instrument_task WHERE id='{id}'")).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn independent_capacity_authority_and_erasure() {
    let checked = aip_sema::pipeline::check_source(DEFINITION);
    let (core, map) = checked.into_core().expect("neutral facility DSL valid");
    let compiled = aip_pg::compile(&core, &map);
    assert!(!compiled.diagnostics.iter().any(|d| d.is_error()), "{:?}", compiled.diagnostics);
    let name = format!("aip_e2e_lab_{}", uuid::Uuid::new_v4().simple());
    let admin = aip_runtime::pool(aip_test_support::admin_database_url(), 1).expect("guarded admin pool");
    let control = admin.get().await.expect("isolated worker");
    assert!(control.query_opt("SELECT 1 FROM pg_database WHERE datname=$1", &[&name]).await.unwrap().is_none());
    control.execute(format!("CREATE DATABASE {name}").as_str(), &[]).await.expect("create own fresh database");
    let objects = std::env::temp_dir().join(&name);
    let result = AssertUnwindSafe(async {
        let pool = aip_runtime::pool(&aip_test_support::admin_database_url_for(&name), 16).expect("fixture pool");
        aip_runtime::migrate(&pool, &compiled.program, false).await.expect("actual fixture migration");
        let engine = Arc::new(Engine {
            program: Arc::new(compiled.program),
            pool,
            objects: ObjectStore::new(objects.clone()),
            secret: common::TEST_SECRET.to_vec(),
            outbound: Default::default(),
            keys: None,
        });

        let lead = identify(&engine, "Mira").await;
        let deputy = identify(&engine, "Noel").await;
        let oldest = identify(&engine, "Inez").await;
        let apprentice = identify(&engine, "Ravi").await;
        let outsider = identify(&engine, "Zoe").await;
        let lab = create(&engine, &lead, "Archive wing", "lab-primary").await;
        assert_eq!(create(&engine, &lead, "Archive wing", "lab-primary").await, lab);
        assert_eq!(sql_one(&engine, "SELECT count(*) FROM laboratory").await, json!(1));
        assert_eq!(
            fails(&engine, "EstablishLab", Some(&lead), json!({"label":"Different"}), Some("lab-primary")).await.code,
            "POC.IDEMPOTENCY.KEY_REUSED"
        );
        assert_eq!(fails(&engine, "EstablishLab", Some(&lead), json!({"label":"No key"}), None).await.code, "POC.INPUT.IDEMPOTENCY_KEY_REQUIRED");
        assert_eq!(fails(&engine, "EstablishLab", None, json!({"label":"Guest"}), Some("guest")).await.code, "POC.AUTH.UNAUTHENTICATED");
        let invalid = fails(&engine, "EstablishLab", Some(&lead), json!({"label":""}), Some("invalid")).await;
        assert_eq!((invalid.code.as_str(), invalid.path.as_deref()), ("POC.INPUT.INVALID", Some("label")));

        let other = create(&engine, &outsider, "Glass workshop", "other-lab").await;
        let deputy_duty = grant(&engine, &lab, &deputy, "CURATOR", 1).await;
        let oldest_duty = grant(&engine, &lab, &oldest, "TRAINEE", 9).await;
        let apprentice_duty = grant(&engine, &lab, &apprentice, "TRAINEE", 2).await;
        let lead_duty = string(&sql_one(&engine, &format!("SELECT id FROM lab_duty WHERE technician_id='{lead}' AND laboratory_id='{lab}'")).await);
        let outsider_duty =
            string(&sql_one(&engine, &format!("SELECT id FROM lab_duty WHERE technician_id='{outsider}' AND laboratory_id='{other}'")).await);

        // Scope: positive same-facility batch; negatives cover mixed, missing, empty,
        // stale state and low rank. Every refusal leaves earlier rows unchanged.
        let a = task(&engine, &lab, &oldest).await;
        let b = task(&engine, &lab, &apprentice).await;
        let foreign = task(&engine, &other, &outsider).await;
        let run = |who: &str, ids: Vec<String>, previous: &str, desired: &str| {
            let e = engine.clone();
            let actor = who.to_owned();
            let input = json!({"tasks":ids,"previous":previous,"desired":desired});
            async move { call(&e, "ReconcileCalibration", Some(&actor), input, None).await }
        };
        assert_eq!(
            run(&lead, vec![a.clone(), foreign.clone()], "QUEUED", "CALIBRATED").await.unwrap_err().reason.as_deref(),
            Some("DIFFERENT_LABORATORIES")
        );
        assert_eq!(run(&lead, Vec::new(), "QUEUED", "CALIBRATED").await.unwrap_err().code, "POC.INPUT.INVALID");
        assert_eq!(run(&lead, vec![a.clone(), uuid::Uuid::new_v4().to_string()], "QUEUED", "CALIBRATED").await.unwrap_err().code, "POC.NOT_FOUND");
        assert_eq!(run(&apprentice, vec![a.clone()], "QUEUED", "CALIBRATED").await.unwrap_err().code, "POC.AUTH.FORBIDDEN");
        assert_eq!(state(&engine, &a).await, json!("QUEUED"));
        assert_eq!(state(&engine, &foreign).await, json!("QUEUED"));
        run(&lead, vec![a.clone(), b.clone()], "QUEUED", "CALIBRATED").await.expect("authorized batch");
        assert_eq!(state(&engine, &a).await, json!("CALIBRATED"));
        assert_eq!(state(&engine, &b).await, json!("CALIBRATED"));
        assert_eq!(run(&lead, vec![a.clone(), b.clone()], "QUEUED", "CALIBRATED").await.unwrap_err().code, "POC.AUTH.FORBIDDEN");

        // Real rank guards and exactly-one database invariant.
        assert_eq!(fails(&engine, "TransferCustody", Some(&lead), json!({"target":lead_duty}), None).await.reason.as_deref(), Some("SELF_TRANSFER"));
        assert_eq!(
            fails(&engine, "DelegateDuty", Some(&lead), json!({"target":lead_duty,"desired":"CURATOR"}), None).await.reason.as_deref(),
            Some("SELF_RANK_CHANGE")
        );
        assert_eq!(
            fails(&engine, "SetDutyShift", Some(&deputy), json!({"targets":[lead_duty],"desired":false}), None).await.code,
            "POC.AUTH.FORBIDDEN"
        );
        assert_eq!(fails(&engine, "TransferCustody", Some(&lead), json!({"target":outsider_duty}), None).await.code, "POC.AUTH.FORBIDDEN");
        ok(&engine, "DelegateDuty", Some(&lead), json!({"target":oldest_duty,"desired":"CURATOR"}), None).await;
        ok(&engine, "TransferCustody", Some(&lead), json!({"target":deputy_duty}), None).await;
        assert_eq!(sql_one(&engine, &format!("SELECT count(*) FROM lab_duty WHERE laboratory_id='{lab}' AND rank='CUSTODIAN'")).await, json!(1));
        let conn = engine.pool.get().await.unwrap();
        assert!(conn.execute(format!("UPDATE lab_duty SET rank='CUSTODIAN' WHERE id='{apprentice_duty}'").as_str(), &[]).await.is_err());
        drop(conn);
        assert_eq!(
            string(&sql_one(&engine, &format!("SELECT technician_id FROM lab_duty WHERE laboratory_id='{lab}' AND rank='CUSTODIAN'")).await),
            deputy
        );

        // A physical bench cap is enforced by the database under concurrency.
        let mut benches = Vec::new();
        for n in 0..5 {
            benches.push(string(
                &sql_one(
                    &engine,
                    &format!(
                        "INSERT INTO bench_reservation(laboratory_id,booked_by_id,label) VALUES ('{lab}','{lead}','Work surface {n}') RETURNING id"
                    ),
                )
                .await,
            ));
        }
        let mut pending = Vec::new();
        for id in &benches {
            let e = engine.clone();
            let actor = lead.clone();
            let id = id.clone();
            pending.push(tokio::spawn(async move { call(&e, "AllocateBench", Some(&actor), json!({"target":id}), None).await }));
        }
        let mut won = Vec::new();
        let mut refused = Vec::new();
        for (id, handle) in benches.into_iter().zip(pending) {
            match handle.await.expect("task joined") {
                Ok(_) => won.push(id),
                Err(err) => {
                    assert_eq!(err.reason.as_deref(), Some("ALL_BENCHES_RESERVED"));
                    refused.push(id);
                }
            }
        }
        assert_eq!((won.len(), refused.len()), (3, 2));
        let count = || async { sql_one(&engine, &format!("SELECT count(*) FROM bench_reservation WHERE laboratory_id='{lab}' AND active")).await };
        assert_eq!(count().await, json!(3));
        ok(&engine, "ReleaseBench", Some(&lead), json!({"target":won[0]}), None).await;
        ok(&engine, "AllocateBench", Some(&lead), json!({"target":refused[0]}), None).await;
        assert_eq!(count().await, json!(3));

        let lost = task(&engine, &lab, &deputy).await;
        ok(&engine, "Depart", Some(&deputy), json!({}), None).await;
        assert_eq!(sql_one(&engine, &format!("SELECT count(*) FROM conservator WHERE id='{deputy}'")).await, json!(0));
        assert_eq!(sql_one(&engine, &format!("SELECT count(*) FROM instrument_task WHERE id='{lost}'")).await, json!(0));
        assert_eq!(
            string(&sql_one(&engine, &format!("SELECT technician_id FROM lab_duty WHERE laboratory_id='{lab}' AND rank='CUSTODIAN'")).await),
            oldest
        );
        assert_eq!(
            string(&sql_one(&engine, &format!("SELECT technician_id FROM lab_duty WHERE laboratory_id='{other}' AND rank='CUSTODIAN'")).await),
            outsider
        );
    })
    .catch_unwind()
    .await;
    control.execute(format!("DROP DATABASE {name} WITH (FORCE)").as_str(), &[]).await.expect("cleanup exact own fixture database");
    if objects.exists() {
        std::fs::remove_dir_all(&objects).expect("cleanup exact own object directory");
    }
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}
