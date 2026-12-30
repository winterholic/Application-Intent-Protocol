// Product-only query-plan diagnostic using the independently authored ecological
// survey contract. A separate direct relational oracle controls visibility.
use futures_util::FutureExt;
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::plan::{Caller, Plan, plan_read};
use std::panic::AssertUnwindSafe;
use tokio_postgres::types::{ToSql, Type};

const DB: &str = aip_test_support::test_database_url!();
const SURVEY: &str = include_str!("../../../product/tests/fixtures/independent-survey-priority/app.aip");
// Independent monitoring report: six distinct reservoir summary dimensions.
const REPORT: &str = r#"
access totals = totalOfVisible(Reservoir)
resource Reservoir {
  fields { id: Id; label: Text(1..60); commissioned: Bool }
  rows read when commissioned = true
  aggregate passCount: Int { source Measurement; sourceAccess totals; groupKey reservoir; where passed = true and published = true; callerFilter none; rowOutput none; release count }
  aggregate failCount: Int { source Measurement; sourceAccess totals; groupKey reservoir; where passed = false and published = true; callerFilter none; rowOutput none; release count }
  aggregate iceCount: Int { source Measurement; sourceAccess totals; groupKey reservoir; where ice = true and published = true; callerFilter none; rowOutput none; release count }
  aggregate driftCount: Int { source Measurement; sourceAccess totals; groupKey reservoir; where drift = true and published = true; callerFilter none; rowOutput none; release count }
  aggregate validatedCount: Int { source Measurement; sourceAccess totals; groupKey reservoir; where reviewed = true and published = true; callerFilter none; rowOutput none; release count }
  aggregate collectedCount: Int { source Measurement; sourceAccess totals; groupKey reservoir; where published = true; callerFilter none; rowOutput none; release count }
  expose read { select id,label,passCount,failCount,iceCount,driftCount,validatedCount,collectedCount; sort id; budget { rows 240; depth 1; cost 20000; deadline 2s } }
}
resource Measurement {
  fields { id: Id; reservoir: Reservoir; passed: Bool; published: Bool; ice: Bool; drift: Bool; reviewed: Bool }
  rows read when published = true and reservoir.commissioned = true
}
"#;
fn definitions() -> String {
    format!("{SURVEY}\n{REPORT}")
}

#[test]
fn neutral_definition_checks_against_current_grammar() {
    load_str(&definitions(), Form::A).expect("independent survey definition must check");
}

#[tokio::test]
async fn visible_count_plan_matches_relational_oracle_with_jit_controls() {
    let schema = format!("aip_visibility_plan_{}", std::process::id());
    let facts = load_str(&definitions(), Form::A).unwrap().execution;
    let mut connection = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    let result = AssertUnwindSafe(async {
        aip_migrate::init(DB, &schema, &facts).await.unwrap();
        connection.batch_execute(&format!(
            "INSERT INTO {schema}.surveyor(id) VALUES(1);
             INSERT INTO {schema}.survey(id,label,released) VALUES(1,'Marsh survey',true),(2,'Unreleased',false);
             INSERT INTO {schema}.station(id,survey_id,name,risk,observed_day,published) VALUES
                (10,1,'North bank',40,100,true),(11,1,'Dry meadow',25,110,true),
                (12,1,'Not yet released',70,120,false),(13,2,'Private area',50,130,true);
             INSERT INTO {schema}.finding(id,station_id,verified,disclosed) VALUES
                (101,10,true,true),(102,10,true,true),(103,10,true,false),(104,10,false,true),
                (105,12,true,true),(106,13,true,true);
"
        )).await.unwrap();
        let oracle = connection.query(&format!(
            "SELECT s.name, count(f.id)::bigint
             FROM {schema}.station s
             JOIN {schema}.survey v ON v.id=s.survey_id
             LEFT JOIN {schema}.finding f ON f.station_id=s.id AND f.verified AND f.disclosed
             WHERE s.published AND v.released
             GROUP BY s.id,s.name ORDER BY s.id"
        ),&[]).await.unwrap().into_iter().map(|r|json!([r.get::<_,String>(0),r.get::<_,i64>(1)])).collect::<Vec<_>>();
        assert_eq!(oracle,vec![json!(["North bank",2]),json!(["Dry meadow",0])]);
        spike_v2_read::sqlgen::set_schema(&schema);
        let planned = plan_read(&facts,&json!({"read":"Station","select":["id","name","findings"],"sort":[{"field":"id","dir":"asc"}]}), &Caller{actor_id:Some(1),now:"2026-12-30T00:00:00Z".into()}).unwrap();
        assert_eq!(planned.deadline_ms,2000);
        let actual = spike_v2_read::execute(&mut connection,&planned).await.unwrap();
        let compact = actual.iter().map(|r| json!([r["name"],r["findings"]])).collect::<Vec<_>>();
        assert_eq!(compact,oracle);
        let available: bool = connection.query_one("SELECT pg_jit_available()",&[]).await.unwrap().get(0);
        // Explicitly lower the diagnostic activation threshold, not the
        // product's read budget. This makes the on/off control deterministic
        // even on a very small neutral fixture. Keep the original default
        // threshold EXPLAIN record too, without guessing a cost baseline.
        let params: Vec<&(dyn ToSql+Sync)> = planned.params.iter().map(|value| value as &(dyn ToSql+Sync)).collect();
        let types = vec![Type::TEXT;params.len()];
        for (mode, settings) in [
            ("operator-default", "SET jit=on; RESET jit_above_cost"),
            ("controlled-on", "SET jit=on; SET jit_above_cost=0"),
            ("negative-off","SET jit=off; SET jit_above_cost=0"),
        ] {
            connection.batch_execute(&format!("{settings}; SET statement_timeout='30s'")).await.unwrap();
            let diagnostic = connection.prepare_typed(&format!("EXPLAIN (ANALYZE, FORMAT JSON) {}",planned.sql),&types).await.unwrap();
            let report: Value = connection.query_one(&diagnostic,&params).await.unwrap().get(0);
            let observation=&report[0];
            assert!(observation["Plan"]["Total Cost"].as_f64().is_some_and(|value| value>0.0));
            assert!(observation["Execution Time"].as_f64().is_some());
            println!("{}",json!({"mode":mode,"jitAvailable":available,"estimatedCost":observation["Plan"]["Total Cost"],"JIT":observation["JIT"],"executionMs":observation["Execution Time"],"planningMs":observation["Planning Time"]}));
            if mode=="controlled-on" && available { assert!(observation["JIT"].is_object(),"controlled on must actually invoke JIT"); }
            if mode=="negative-off" { assert!(observation.get("JIT").is_none(),"off must omit JIT"); }
        }
        if !available { println!("JIT runtime positive control NOT_RUN: PostgreSQL provider unavailable"); }
        connection.batch_execute("SET jit=on; RESET jit_above_cost; RESET statement_timeout").await.unwrap();
        let actual_again = spike_v2_read::execute(&mut connection,&planned).await.unwrap();
        assert_eq!(actual_again,actual);

        // A realistic, bounded batch-report workload preserves the historical
        // diagnostic's *default* threshold behavior, not just a forced JIT
        // control. 240 independent reservoirs with ten readings per reservoir,
        // six separate publication-aware dimensions, and no cost/threshold
        // modifications. No source-specific installer or application code.
        connection.batch_execute(&format!(
          "INSERT INTO {schema}.reservoir(id,label,commissioned)
             SELECT g,'Basin '||g,g%8<>0 FROM generate_series(1,240) g;
           INSERT INTO {schema}.measurement(id,reservoir_id,passed,published,ice,drift,reviewed)
             SELECT g,(g%240)+1,g%7<>0,g%11<>0,g%3=0,g%13=0,g%2=0 FROM generate_series(1,2400) g;"
        )).await.unwrap();
        let report_plan=plan_read(&facts,&json!({
            "read":"Reservoir","select":["id","label","passCount","failCount","iceCount","driftCount","validatedCount","collectedCount"],
            "sort":[{"field":"id","dir":"asc"}],"limit":240
        }), &Caller{actor_id:Some(1),now:"2026-12-30T00:00:00Z".into()}).unwrap();
        assert_eq!(report_plan.deadline_ms,2000);
        let expected=connection.query(&format!(
            "SELECT r.label, count(m.id) FILTER (WHERE m.passed), count(m.id) FILTER (WHERE NOT m.passed),
                count(m.id) FILTER (WHERE m.ice), count(m.id) FILTER (WHERE m.drift),
                count(m.id) FILTER (WHERE m.reviewed), count(m.id)
             FROM {schema}.reservoir r LEFT JOIN {schema}.measurement m ON m.reservoir_id=r.id AND m.published
             WHERE r.commissioned GROUP BY r.id,r.label ORDER BY r.id"
        ),&[]).await.unwrap().into_iter().map(|r|json!([
            r.get::<_,String>(0),r.get::<_,i64>(1),r.get::<_,i64>(2),r.get::<_,i64>(3),
            r.get::<_,i64>(4),r.get::<_,i64>(5),r.get::<_,i64>(6)
        ])).collect::<Vec<_>>();
        assert_eq!(expected.len(),210);
        let observed=spike_v2_read::execute(&mut connection,&report_plan).await.unwrap();
        let observed=observed.iter().map(|r|json!([r["label"],r["passCount"],r["failCount"],r["iceCount"],r["driftCount"],r["validatedCount"],r["collectedCount"]])).collect::<Vec<_>>();
        assert_eq!(observed,expected);
        let params:Vec<&(dyn ToSql+Sync)>=report_plan.params.iter().map(|value|value as &(dyn ToSql+Sync)).collect();
        let types=vec![Type::TEXT;params.len()];
        // Reset only to the real operator defaults, then compare JIT setting
        // without changing planner costs, stats, or either JIT cost threshold.
        connection.batch_execute("RESET jit_above_cost; RESET jit_inline_above_cost; RESET jit_optimize_above_cost; SET statement_timeout='30s'").await.unwrap();
        let threshold:f64=connection.query_one("SELECT current_setting('jit_above_cost')::float8",&[]).await.unwrap().get(0);
        assert!(threshold>0.0,"expected normal positive default threshold");
        for enabled in ["on","off"] {
          connection.batch_execute(&format!("SET jit={enabled}")).await.unwrap();
          let statement=connection.prepare_typed(&format!("EXPLAIN (ANALYZE, FORMAT JSON) {}",report_plan.sql),&types).await.unwrap();
          let report:Value=connection.query_one(&statement,&params).await.unwrap().get(0);
          let record=&report[0];
          let estimate=record["Plan"]["Total Cost"].as_f64().expect("numerical measured plan estimate");
          assert!(estimate>threshold,"neutral report must exceed the actual untouched default JIT threshold {threshold}: {estimate}");
          println!("{}",json!({"report":"reservoir-monitoring","jit":enabled,"jitAvailable":available,"threshold":threshold,
             "estimatedCost":estimate,"JIT":record["JIT"],"executionMs":record["Execution Time"],"planningMs":record["Planning Time"]}));
          if enabled=="on" && available { assert!(record["JIT"].is_object(),"default-threshold report must actually invoke JIT"); }
          if enabled=="off" { assert!(record.get("JIT").is_none(),"default-threshold negative control must omit JIT"); }
        }
        connection.batch_execute("SET jit=on; RESET statement_timeout").await.unwrap();
        let after=spike_v2_read::execute(&mut connection,&report_plan).await.unwrap();
        let after=after.iter().map(|r|json!([r["label"],r["passCount"],r["failCount"],r["iceCount"],r["driftCount"],r["validatedCount"],r["collectedCount"]])).collect::<Vec<_>>();
        assert_eq!(after,expected);
    }).catch_unwind().await;
    connection.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await.unwrap();
    if let Err(error) = result {
        std::panic::resume_unwind(error);
    }
}

#[tokio::test]
async fn local_read_budget_does_not_mutate_operator_jit_after_success_or_timeout() {
    let mut connection = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    connection.batch_execute("SET jit=on; SET statement_timeout='5s'").await.unwrap();
    let mut probe = Plan {
        sql: "SELECT json_build_object('setting',current_setting('jit'))::text".into(),
        params: vec![],
        deadline_ms: 2000,
        output_type: json!({}),
        cost: 1,
        null_is_denied: false,
        deps: vec![],
    };
    for (budget, expected) in [(2000, "off"), (2001, "on")] {
        probe.deadline_ms = budget;
        assert_eq!(spike_v2_read::execute(&mut connection, &probe).await.unwrap(), vec![json!({"setting":expected})]);
        let values = connection.query_one("SELECT current_setting('jit'),current_setting('statement_timeout')", &[]).await.unwrap();
        assert_eq!(values.get::<_, String>(0), "on");
        assert_eq!(values.get::<_, String>(1), "5s");
    }
    probe.sql = "SELECT json_build_object('setting',pg_sleep(0.15))::text".into();
    probe.deadline_ms = 50;
    let error = spike_v2_read::execute(&mut connection, &probe).await.unwrap_err();
    assert_eq!(error.code, "WIRE.DEADLINE_EXCEEDED");
    let values = connection.query_one("SELECT current_setting('jit'),current_setting('statement_timeout')", &[]).await.unwrap();
    assert_eq!(values.get::<_, String>(0), "on");
    assert_eq!(values.get::<_, String>(1), "5s");
}
