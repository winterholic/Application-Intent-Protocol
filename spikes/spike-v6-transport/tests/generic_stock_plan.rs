//! Independently authored ordinary managed stock planning scenario. The expected
//! selection is calculated from the seed, outside either worker, and checked
//! against durable relational state and the event stream.
mod exec_support;
use exec_support::{post, Env};
use serde_json::{json, Value};
use spike_v6_transport::{
    infrastructure::Infrastructure,
    schedule::Cron,
    server::{Server, WorkerLang},
    triggers::{Schedule, ServicePrincipal, Triggers},
};
use std::{path::PathBuf, sync::Arc, time::Duration};

const SEED: &[(i64, i64, i64)] = &[(11, 4, 10), (12, 2, 10), (13, 9, 10), (14, 3, 11), (15, 12, 10)];

fn oracle(limit: usize) -> (Vec<i64>, i64) {
    let mut ranked: Vec<(i64, i64)> =
        SEED.iter().filter(|(_, actual, target)| actual < target).map(|(id, actual, target)| (*id, target - actual)).collect();
    ranked.sort_by_key(|(id, shortage)| (std::cmp::Reverse(*shortage), *id));
    ranked.truncate(limit);
    (ranked.iter().map(|(id, _)| *id).collect(), ranked.iter().map(|(_, deficit)| *deficit).sum())
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/generic-stock-plan"))
}

async fn event_page(env: &Env, server: &Server, after: &Value) -> Value {
    let page = post(server.address, "a1", "/events/read", &env.fp, json!({"stream":"stockPlan","after":after,"limit":100})).await;
    assert_eq!(page["ok"], true, "{page}");
    page
}

async fn assert_plan(env: &Env, server: &Server, id: &str, after: &Value, limit: usize) {
    let (expected, shortage) = oracle(limit);
    let output = env.output(server.address, "a1", id).await;
    let payload = json!({"selected":expected,"shortage":shortage,"changed":limit});
    assert_eq!(output["selected"], payload["selected"]);
    assert_eq!(output["shortage"], payload["shortage"]);
    assert_eq!(output["changed"], payload["changed"]);

    let rows: Vec<(i64, bool)> = env
        .db
        .query(&format!("SELECT id,planned FROM {}.stock_bin ORDER BY id", env.schema), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect();
    let expected_rows: Vec<_> = SEED.iter().map(|(id, _, _)| (*id, expected.contains(id))).collect();
    assert_eq!(rows, expected_rows, "persisted selection must match independent rank and budget");
    let page = event_page(env, server, after).await;
    let events = page["events"].as_array().unwrap();
    assert_eq!(events.len(), 1, "{page}");
    assert_eq!(events[0]["payload"], payload);
    assert_eq!(page["cursor"], output["cursor"]);
    assert_eq!(event_page(env, server, &page["cursor"]).await["events"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn managed_and_scheduled_planning_correlate_bounded_selection_with_live_rows_and_event() {
    let mut setup = String::from("INSERT INTO {schema}.member(id) VALUES(1);");
    for (id, actual, target) in SEED {
        setup.push_str(&format!("INSERT INTO {{schema}}.stock_bin(id,owner_id,on_hand,target,planned) VALUES({id},1,{actual},{target},false);"));
    }
    let env = Env::new("stock_plan", include_str!("fixtures/generic-stock-plan.aip"), &setup, 1).await;
    // Independently check the tie-break and shortage budget on ordinary manual execution.
    let server = env.start(WorkerLang::Node, fixture_dir(), false, Infrastructure::default()).await;
    let before = event_page(&env, &server, &json!("0")).await["cursor"].clone();
    let (id, status) = env.run(server.address, "a1", "planStock", json!({"limit":2}), "manual").await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    assert_plan(&env, &server, &id, &before, 2).await;
    let same_id = env.enqueue(server.address, "a1", "planStock", json!({"limit":2}), "manual").await;
    assert_eq!(same_id, id);
    assert_eq!(event_page(&env, &server, &before).await["events"].as_array().unwrap().len(), 1);
    let next = event_page(&env, &server, &before).await["cursor"].clone();
    server.shutdown().await.unwrap();

    env.db.batch_execute(&format!("UPDATE {}.stock_bin SET planned=false", env.schema)).await.unwrap();
    // Pin the current UTC minute within the hour so the next minute cannot
    // introduce a second scheduled run while the assertions are in flight.
    let minute: i32 = env.db.query_one("SELECT EXTRACT(MINUTE FROM clock_timestamp() AT TIME ZONE 'UTC')::int", &[]).await.unwrap().get(0);
    let cron = format!("{minute} * * * *");
    let triggers = Arc::new(Triggers {
        schedules: vec![Schedule {
            name: "stockplan".into(),
            operation: "planStock".into(),
            cron: Cron::parse(&cron, "UTC").unwrap(),
            input: json!({"limit":1}),
            principal: ServicePrincipal { issuer: "test".into(), subject: "a1".into(), tenant: None },
            misfire_grace: Duration::from_secs(120),
        }],
        webhooks: vec![],
        outbox: vec![],
        messages: vec![],
    });
    let scheduled = env.start(WorkerLang::Python, fixture_dir(), false, Infrastructure { triggers, ..Default::default() }).await;
    // The schedule runs through the genuine service, not direct worker invocation.
    let mut run = None;
    for _ in 0..200 {
        let row = env
            .db
            .query_opt(
                &format!(
                    "SELECT id::text,state FROM {}.aip_jobs WHERE idempotency_key LIKE 'schedule:stockplan:%' ORDER BY created_at LIMIT 1",
                    env.schema
                ),
                &[],
            )
            .await
            .unwrap();
        if let Some(row) = row.filter(|row| row.get::<_, String>(1) == "SUCCEEDED") {
            run = Some(row.get::<_, String>(0));
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let run = run.expect("ordinary scheduled stock plan must finish");
    assert_plan(&env, &scheduled, &run, &next, 1).await;
    scheduled.shutdown().await.unwrap();
}
