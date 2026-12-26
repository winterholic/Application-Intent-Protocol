//! sum/min/max와 기본 count는 원본 행 정책을 따른다(fail-closed). `release count public`만 sourceAccess 선언대로 전체를 센다.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::plan::{plan_read, Caller};
use spike_v2_read::{connect, execute, sqlgen};

const DEF: &str = "
resource Member { fields { id: Id } }
actor Member
access totalOfVisibleOrder = totalOfVisible(Order)
access countAll(a: Member) = true
resource Order {
  fields { id: Id }
  rows read when true
  expose read { select id, itemTotal, cheapest, itemCount, publicItemCount; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
  aggregate itemTotal: Int { source Item; sourceAccess totalOfVisibleOrder; groupKey order; callerFilter none; rowOutput none; release sum(price) }
  aggregate cheapest: Int? { source Item; sourceAccess totalOfVisibleOrder; groupKey order; callerFilter none; rowOutput none; release min(price) }
  aggregate itemCount: Int { source Item; sourceAccess totalOfVisibleOrder; groupKey order; callerFilter none; rowOutput none; release count }
  aggregate publicItemCount: Int { source Item; sourceAccess totalOfVisibleOrder; groupKey order; callerFilter none; rowOutput none; release count public }
  aggregate allItemCount: Int { source Item; sourceAccess countAll(actor); callerFilter none; rowOutput none; release count public }
  aggregate visibleItemCount: Int { source Item; sourceAccess countAll(actor); callerFilter none; rowOutput none; release count }
  aggregate visibleCheapCount: Int { input { max: Int }; source Item; sourceAccess countAll(actor); where price <= input.max; callerFilter none; rowOutput none; release count }
  expose aggregate allItemCount
  expose aggregate visibleItemCount
  expose aggregate visibleCheapCount
}
resource Item {
  fields { id: Id; order: Order; seller: Member; price: Int }
  rows read when seller = actor
}
";

async fn row(db: &mut tokio_postgres::Client, f: &Value, actor: Option<i64>) -> Value {
    let req = json!({ "read": "Order", "select": ["id", "itemTotal", "cheapest", "itemCount", "publicItemCount"], "sort": [{ "field": "id" }] });
    let plan = plan_read(f, &req, &Caller { actor_id: actor, now: "2026-10-07T00:00:00Z".into() }).unwrap();
    execute(db, &plan).await.unwrap().remove(0)
}

#[tokio::test]
async fn value_aggregates_skip_rows_the_caller_cannot_read_and_standalone_none_keeps_base() {
    sqlgen::set_schema(&format!("aip_v2_aggpol_{}", std::process::id()));
    let f = load_str(DEF, Form::A).unwrap().execution;
    let mut db = connect().await;
    for stmt in sqlgen::ddl(&f).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|e| panic!("DDL {stmt}: {e}"));
    }
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.member (id) VALUES (1), (2); INSERT INTO {s}.order (id) VALUES (1);
         INSERT INTO {s}.item (id, order_id, seller_id, price) VALUES (1, 1, 1, 100), (2, 1, 2, 3), (3, 1, 2, 7777), (4, 1, 2, 5), (5, 1, 2, 6)"
    ))
    .await
    .unwrap();
    let mine = row(&mut db, &f, Some(1)).await;
    assert_eq!((mine["itemTotal"].clone(), mine["cheapest"].clone()), (json!(100), json!(100)), "{mine}");
    let anonymous = row(&mut db, &f, None).await;
    assert_eq!((anonymous["itemTotal"].clone(), anonymous["cheapest"].clone()), (json!(0), Value::Null), "{anonymous}");
    // 기본 count는 원본 행 정책을 건다: 익명은 읽을 수 있는 행이 없고, 작성자 1은 자기 행 하나만 센다.
    assert_eq!(anonymous["itemCount"], json!(0), "{anonymous}");
    assert_eq!(mine["itemCount"], json!(1), "{mine}");
    // 명시한 공개 count는 선언(totalOfVisible)대로 원본 행 정책 없이 센다.
    assert_eq!(anonymous["publicItemCount"], json!(5));
    for (actor_id, visible) in [(Some(1), 1), (Some(2), 4), (None, 0)] {
        let call = |name: &str, input: Value| {
            let request = json!({"aggregate": format!("Order.{name}"), "input": input});
            plan_read(&f, &request, &Caller { actor_id, now: "2026-10-18T00:00:00Z".into() }).unwrap()
        };
        let plan = call("allItemCount", json!({}));
        let result = execute(&mut db, &plan).await.unwrap();
        assert_eq!(result[0], json!(5), "public count keeps the base population for actor {actor_id:?}: {}", plan.sql);
        let plan = call("visibleItemCount", json!({}));
        let result = execute(&mut db, &plan).await.unwrap();
        assert_eq!(result[0], json!(visible), "default count only counts readable rows for actor {actor_id:?}: {}", plan.sql);
        // 호출자가 고르는 input where도 숨은 행을 세지 못한다. 숨은 행의 price(예: 작성자 2의 5)를 이분 탐색해도 보이는 행만 센다.
        let prices: &[i64] = match actor_id {
            Some(1) => &[100],
            Some(2) => &[3, 7777, 5, 6],
            _ => &[],
        };
        for max in [4, 5, 100] {
            let plan = call("visibleCheapCount", json!({"max": max}));
            let result = execute(&mut db, &plan).await.unwrap();
            let expected = prices.iter().filter(|p| **p <= max).count();
            assert_eq!(result[0], json!(expected), "input probe max={max} actor {actor_id:?}: {}", plan.sql);
        }
    }
    db.batch_execute(&format!("DROP SCHEMA {s} CASCADE")).await.unwrap();
}
