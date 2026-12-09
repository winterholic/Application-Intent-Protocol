//! Internal and opt-in grouped report planner regression.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::grouped_report::{plan, Bucket, Dimension, Order, Report, Sum};
use spike_v2_read::plan::Caller;
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
resource Sale {
  fields { id: Id; owner: Member; category: Text?; occurred: Time; calendar: Date?; amount: Decimal(8,2); secret: Text }
  rows read when owner = actor
  field secret read when actor != null
  expose read { select id, category, occurred, calendar, amount, secret; sort id; budget { rows 20; depth 1; deadline 2s; cost 200 } }
}
";

fn facts() -> Value {
    load_str(DEF, Form::A).unwrap().execution
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-06T00:00:00Z".into() }
}

fn report<'a>(dimensions: &'a [Dimension<'a>]) -> Report<'a> {
    Report {
        resource: "Sale",
        dimensions,
        sum: Some(Sum { field: "amount", precision: 12 }),
        min_count: None,
        order: Order::SumDescending,
        limit: 10,
    }
}

#[test]
fn report_planning_validates_fields_and_bounds() {
    sqlgen::set_schema(&format!("aip_v2_group_report_{}", std::process::id()));
    let f = facts();
    let dims = [Dimension { field: "category", bucket: Bucket::Value }, Dimension { field: "occurred", bucket: Bucket::Month }];
    let p = plan(&f, &report(&dims), &caller()).unwrap();
    assert!(p.sql.contains("GROUP BY 1, 2"));
    assert!(p.sql.contains("AT TIME ZONE 'UTC'"));
    assert!(p.sql.contains("ORDER BY total DESC, group0 ASC NULLS LAST, group1 ASC NULLS LAST"));
    assert_eq!(p.output_type["rows"]["group1"]["ty"], "Date");
    assert_eq!(p.output_type["rows"]["sum"]["ty"], "Decimal<12,2>");
    for field in ["secret", "owner", "missing"] {
        let bad = [Dimension { field, bucket: Bucket::Value }];
        assert!(plan(&f, &report(&bad), &caller()).is_err());
    }
    let bad = [Dimension { field: "category", bucket: Bucket::Day }];
    assert!(plan(&f, &report(&bad), &caller()).is_err());
    let duplicated = [dims[0], dims[0]];
    assert!(plan(&f, &report(&duplicated), &caller()).is_err());
    let mut r = report(&dims);
    r.limit = 21;
    assert_eq!(plan(&f, &r, &caller()).err().unwrap().code, "WIRE.ROWS_EXCEEDED");
    r.limit = 10;
    r.min_count = Some(0);
    assert!(plan(&f, &r, &caller()).is_err());
}

#[tokio::test]
async fn grouped_monthly_sales_apply_policy_nulls_having_and_numeric_sort() {
    sqlgen::set_schema(&format!("aip_v2_group_report_{}", std::process::id()));
    let f = facts();
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.member(id) VALUES (1),(2);
         INSERT INTO {s}.sale(id,owner_id,category,occurred,amount,secret) VALUES
         (1,1,'books','2026-11-30 23:59:59+00',2.00,'a'),
         (2,1,'books','2026-12-01 09:00:00+09',10.00,'a'),
         (3,1,'books','2026-12-03 00:00:00+00',1.00,'a'),
         (4,1,NULL,'2026-12-04 00:00:00+00',3.00,'a'),
         (5,2,'hidden','2026-12-04 00:00:00+00',999.00,'a')"
    ))
    .await
    .unwrap();
    let dims = [Dimension { field: "category", bucket: Bucket::Value }, Dimension { field: "occurred", bucket: Bucket::Month }];
    let mut r = report(&dims);
    let rows = execute(&mut db, &plan(&f, &r, &caller()).unwrap()).await.unwrap();
    assert_eq!(
        rows,
        vec![
            json!({"group0":"books","group1":"2026-12-01","count":2,"sum":"11.00"}),
            json!({"group0":null,"group1":"2026-12-01","count":1,"sum":"3.00"}),
            json!({"group0":"books","group1":"2026-11-01","count":1,"sum":"2.00"}),
        ]
    );
    r.min_count = Some(2);
    assert_eq!(execute(&mut db, &plan(&f, &r, &caller()).unwrap()).await.unwrap(), vec![rows[0].clone()]);
    r.min_count = None;
    r.limit = 1;
    assert_eq!(execute(&mut db, &plan(&f, &r, &caller()).unwrap()).await.unwrap(), vec![rows[0].clone()]);
    let anonymous = Caller { actor_id: None, now: "2026-12-06T00:00:00Z".into() };
    assert!(execute(&mut db, &plan(&f, &r, &anonymous).unwrap()).await.unwrap().is_empty());
    let definition = DEF.replace("sort id;", "sort id; report category.value, occurred.month; reportSum amount;");
    let declared = load_str(&definition, Form::A).unwrap().execution;
    let q = json!({"read":"Sale","report":true,"order":"sumDesc"});
    let wire_plan = spike_v2_read::plan::plan_read(&declared, &q, &caller()).unwrap();
    assert_eq!(execute(&mut db, &wire_plan).await.unwrap(), rows);
    // Test UTC day/week/month bucketing under different session timezones, including
    // both occurrences of the repeated local DST hour, and a nullable calendar Date.
    db.batch_execute(&format!(
        "INSERT INTO {s}.sale(id,owner_id,category,occurred,calendar,amount,secret) VALUES
         (6,1,'a','2026-11-01 01:30:00-04','2026-11-01',1000.00,'a'),
         (7,1,'b','2026-11-01 01:30:00-05','2026-11-01',1000.00,'a'),
         (8,1,'c','2026-11-01 23:30:00-05','2026-11-01',1.00,'a'),
         (9,2,'hidden','2026-11-01 01:30:00-04','2026-11-01',99999.00,'a')"
    ))
    .await
    .unwrap();
    for (field, expression) in [("occurred", "occurred AT TIME ZONE 'UTC'"), ("calendar", "calendar::timestamp")] {
        for (bucket, unit) in [(Bucket::Day, "day"), (Bucket::Week, "week"), (Bucket::Month, "month")] {
            let dims = [Dimension { field, bucket }];
            let mut r = report(&dims);
            r.sum = None;
            r.order = Order::Dimensions;
            let p = plan(&f, &r, &caller()).unwrap();
            for zone in ["UTC", "America/New_York", "Asia/Seoul"] {
                db.batch_execute(&format!("SET TIME ZONE '{zone}'")).await.unwrap();
                let oracle = db
                    .query(
                        &format!(
                            "SELECT date_trunc('{unit}', {expression})::date::text AS bucket, count(*)
                             FROM {s}.sale WHERE owner_id=1 GROUP BY 1 ORDER BY 1 ASC NULLS LAST"
                        ),
                        &[],
                    )
                    .await
                    .unwrap()
                    .iter()
                    .map(|row| json!({"group0":row.get::<_, Option<String>>(0),"count":row.get::<_, i64>(1)}))
                    .collect::<Vec<_>>();
                assert_eq!(execute(&mut db, &p).await.unwrap(), oracle, "{field}/{unit}/{zone}");
            }
        }
    }
    let dims = [Dimension { field: "category", bucket: Bucket::Value }];
    let mut r = report(&dims);
    r.limit = 2;
    let rows = execute(&mut db, &plan(&f, &r, &caller()).unwrap()).await.unwrap();
    assert_eq!(rows, vec![json!({"group0":"a","count":1,"sum":"1000.00"}), json!({"group0":"b","count":1,"sum":"1000.00"})]);
    db.batch_execute("SET TIME ZONE 'UTC'").await.unwrap();
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}

#[test]
fn wire_report_requires_explicit_server_owned_dimensions() {
    sqlgen::set_schema(&format!("aip_v2_group_report_{}", std::process::id()));
    let req = json!({"read":"Sale","report":true,"limit":3,"minCount":2,"order":"sumDesc"});
    let base = facts();
    assert_eq!(spike_v2_read::plan::plan_read(&base, &req, &caller()).err().unwrap().code, "WIRE.NOT_EXPOSED");
    let definition = DEF.replace("sort id;", "sort id; report category.value, occurred.month; reportSum amount;");
    let f = load_str(&definition, Form::A).unwrap().execution;
    let p = spike_v2_read::plan::plan_read(&f, &req, &caller()).unwrap();
    assert_eq!(p.output_type["rows"]["sum"]["ty"], "Decimal<38,2>");
    assert!(p.sql.contains("GROUP BY 1, 2"));
    for extra in [json!({"dimensions":["secret"]}), json!({"select":["secret"]}), json!({"filter":[]})] {
        let mut bad = req.clone();
        bad.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        assert_eq!(spike_v2_read::plan::plan_read(&f, &bad, &caller()).err().unwrap().code, "WIRE.UNKNOWN_KEY");
    }
    let hidden = definition.replace("category.value", "secret.value");
    assert!(load_str(&hidden, Form::A).is_err());
    let duplicate = definition.replace("occurred.month", "category.value");
    assert!(load_str(&duplicate, Form::A).is_err());
}
