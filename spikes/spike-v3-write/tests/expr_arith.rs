//! P0-B 제한 산술의 PostgreSQL 실행: `input` 바인딩, 잠근 행에서의 계산, 오버플로 롤백, 동시 차감(test-plan B-S1~S4, B-F9~F12, K-1, K-2).
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect, connect_with_url, plan::Caller, sqlgen};
use spike_v3_write::{apply, bundle, Knobs};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::OnceCell;

const DB: &str = aip_test_support::test_database_url!();

const SPEC: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Wallet {
  fields { id: Id; owner: Member; credits: Int(0..100); balance: Decimal(12,2) }
  rows read when true
}
resource Product {
  fields {
    id: Id; owner: Member; stock: Int(0..1000); reserved: Int; big: Int; cash: Decimal(12,2); tight: Decimal(5,2)
  }
  rows read when true
  transition take {
    input { qty: Int(1..100) }
    from stock >= input.qty
    allow actor != null
    to stock = stock - input.qty
  }
  transition restock {
    input { qty: Int(1..100) }
    from true
    allow actor != null
    to stock = stock + input.qty
  }
  transition pay {
    input { amount: Decimal(12,2) }
    from cash >= input.amount
    allow actor != null
    to cash = cash - input.amount
  }
  transition topup {
    input { points: Int(1..100) }
    from true
    allow actor != null
    to cash = cash + input.points
  }
  transition grow {
    input { n: Int(1..100) }
    from true
    allow actor != null
    to big = big + input.n
  }
  transition fill {
    input { amount: Decimal(5,2) }
    from true
    allow actor != null
    to tight = tight + input.amount
  }
  transition multiply { input { factor: Int(1..100) }; from true; allow actor != null; to stock = stock * input.factor }
  transition divide { from true; allow actor != null; to big = big / this.reserved }
  transition scaleCash { from true; allow actor != null; to tight = tight * 2 }
  transition divideCash { from true; allow actor != null; to tight = tight / this.reserved }
  transition compound { from true; allow actor != null; to big = big + this.reserved - 1, tight = tight + "1.50" - "0.25" }
  expose apply compound { target id; bulk maxRows 5 }
  expose apply divideCash { target id; bulk maxRows 5 }
  transition multiplyBig { from true; allow actor != null; to big = big * 2 }
  expose apply multiply { target id; bulk maxRows 5 }
  expose apply divide { target id; bulk maxRows 5 }
  expose apply scaleCash { target id; bulk maxRows 5 }
  expose apply multiplyBig { target id; bulk maxRows 5 }
  transition reserve {
    from true
    allow actor != null
    to stock = stock - this.reserved
  }
  transition bump {
    from true
    allow actor != null
    to stock = stock + 1
  }
  transition purge {
    input { min: Int(1..1000) }
    from stock >= input.min
    allow actor != null
    delete
  }
  transition limited {
    input { qty: Int(1..100) }
    from true
    allow actor != null and input.qty <= 5
    to stock = stock - input.qty
  }
  transition tip {
    from true
    allow actor != null
    to cash = cash + "1.50"
  }
  transition tip2 {
    from true
    allow actor != null
    to cash = cash + 2
  }
  transition both {
    input { qty: Int(1..100) }
    from stock >= input.qty
    allow actor != null
    to stock = stock - input.qty
    update Wallet where owner = this.owner { credits = credits - input.qty }
  }
  expose read { select id, stock; filter stock.eq; budget { rows 10; depth 1; deadline 1s; cost 100 } }
  expose apply take { target id, where; bulk maxRows 5 }
  expose apply restock { target id; bulk maxRows 5 }
  expose apply pay { target id; bulk maxRows 5 }
  expose apply topup { target id; bulk maxRows 5 }
  expose apply grow { target id; bulk maxRows 5 }
  expose apply fill { target id; bulk maxRows 5 }
  expose apply reserve { target id; bulk maxRows 5 }
  expose apply bump { target id; bulk maxRows 5 }
  expose apply purge { target id; bulk maxRows 5 }
  expose apply both { target id; bulk maxRows 5 }
  expose apply limited { target id; bulk maxRows 5 }
  expose apply tip { target id; bulk maxRows 5 }
  expose apply tip2 { target id; bulk maxRows 5 }
}
resource Vault {
  fields { id: Id; owner: Member; cash: Decimal(12,2) }
  rows read when true
}
resource Drift {
  fields { id: Id; owner: Member; score: Int(0..1000); bonus: Int; marked: Bool }
  rows read when true
  transition bump { from true; allow actor != null; to score = score + 1 }
  transition addScore { input { n: Int(1..100) }; from true; allow actor != null; to score = score + input.n }
  transition addBonus { from true; allow actor != null; to score = score + this.bonus }
  transition credit {
    from true
    allow actor != null
    to marked = true
    update Vault where owner = this.owner { cash = cash + this.bonus }
  }
  expose apply bump { target id; bulk maxRows 5 }
  expose apply addScore { target id; bulk maxRows 5 }
  expose apply addBonus { target id; bulk maxRows 5 }
  expose apply credit { target id; bulk maxRows 5 }
}
resource Purchase {
  fields { id: Id; owner: Member; cost: Int(0..100); total: Decimal(12,2); paid: Bool }
  rows read when true
  transition pay {
    from paid = false
    allow actor != null
    to paid = true
    update Wallet where owner = this.owner { credits = credits - this.cost; balance = balance - this.total }
  }
  expose apply pay { target id; bulk maxRows 5 }
}
resource Safe {
  fields { id: Id; owner: Member; balance: Decimal(12,2) }
  rows read when true
  check balanceNotNegative when balance >= "0.00"
}
resource Bill {
  fields { id: Id; owner: Member; total: Decimal(12,2); paid: Bool }
  rows read when true
  transition payPlain {
    from paid = false
    allow actor != null
    to paid = true
    update Wallet where owner = this.owner { balance = balance - this.total }
  }
  transition paySafe {
    from paid = false
    allow actor != null
    to paid = true
    update Safe where owner = this.owner { balance = balance - this.total }
  }
  expose apply payPlain { target id; bulk maxRows 5 }
  expose apply paySafe { target id; bulk maxRows 5 }
}
"#;

static SETUP: OnceCell<Arc<Value>> = OnceCell::const_new();

async fn facts() -> Arc<Value> {
    SETUP
        .get_or_init(|| async {
            let facts = load_str(SPEC, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
            sqlgen::set_schema(&format!("aip_v3_expr_arith_{}", std::process::id()));
            let db = connect().await;
            for ddl in sqlgen::ddl(&facts).unwrap() {
                db.batch_execute(&ddl).await.unwrap_or_else(|e| panic!("DDL {ddl}: {e}"));
            }
            let s = sqlgen::schema();
            db.batch_execute(&format!("INSERT INTO {s}.member (id) VALUES (1), (2)")).await.unwrap();
            Arc::new(facts)
        })
        .await
        .clone()
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-11-21T00:00:00Z".into() }
}

async fn db() -> tokio_postgres::Client {
    // 스키마 이름은 프로세스에서 한 번 정한다. 어느 시험이든 DB를 만지기 전에 설정을 끝낸다.
    facts().await;
    connect_with_url(DB).await.unwrap()
}

async fn text(db: &tokio_postgres::Client, sql: String) -> String {
    db.query_one(&sql, &[]).await.unwrap().get::<_, String>(0)
}

async fn insert_product(db: &tokio_postgres::Client, id: i64, stock: i64) {
    let s = sqlgen::schema();
    db.batch_execute(&format!(
        "INSERT INTO {s}.product (id, owner_id, stock, reserved, big, cash, tight) VALUES ({id}, 1, {stock}, 0, 0, 100.00, 0.00)"
    ))
    .await
    .unwrap();
}

async fn stock(db: &tokio_postgres::Client, id: i64) -> String {
    text(db, format!("SELECT stock::text FROM {}.product WHERE id = {id}", sqlgen::schema())).await
}

fn take(ids: &[i64], qty: Value) -> Value {
    json!({"apply": "Product.take", "target": {"ids": ids.iter().map(i64::to_string).collect::<Vec<_>>()}, "input": {"qty": qty}})
}

async fn run(req: &Value) -> Result<spike_v3_write::Applied, (String, String)> {
    let facts = facts().await;
    let mut db = db().await;
    apply(&mut db, &facts, req, &caller(), &Knobs::default()).await.map_err(|e| (e.code.to_string(), e.msg))
}

fn code(result: Result<spike_v3_write::Applied, (String, String)>) -> String {
    result.map(|_| "OK".to_string()).unwrap_or_else(|e| e.0)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b_s1_s2_s4_int_decimal_and_int_term_on_decimal_are_exact() {
    let facts = facts().await;
    let (db, s) = (db().await, sqlgen::schema());
    insert_product(&db, 101, 10).await;
    // B-S1: stock 10 - 3 = 7.
    assert_eq!(run(&take(&[101], json!(3))).await.unwrap().changed.len(), 1);
    assert_eq!(stock(&db, 101).await, "7");
    // B-S2: Decimal(12,2) 100.00 - "12.50" = 87.50(부동소수점 오차 없음).
    let pay = json!({"apply": "Product.pay", "target": {"ids": ["101"]}, "input": {"amount": "12.50"}});
    run(&pay).await.unwrap();
    assert_eq!(text(&db, format!("SELECT cash::text FROM {s}.product WHERE id = 101")).await, "87.50");
    // 같은 값을 열 번 빼도 0.1 계열 오차가 쌓이지 않는다.
    let dime = json!({"apply": "Product.pay", "target": {"ids": ["101"]}, "input": {"amount": "0.10"}});
    for _ in 0..10 {
        run(&dime).await.unwrap();
    }
    assert_eq!(text(&db, format!("SELECT cash::text FROM {s}.product WHERE id = 101")).await, "86.50");
    // B-S4: Int 항을 Decimal 필드에.
    run(&json!({"apply": "Product.topup", "target": {"ids": ["101"]}, "input": {"points": 5}})).await.unwrap();
    assert_eq!(text(&db, format!("SELECT cash::text FROM {s}.product WHERE id = 101")).await, "91.50");
    // 항이 같은 행의 필드인 형태.
    db.batch_execute(&format!("UPDATE {s}.product SET reserved = 4 WHERE id = 101")).await.unwrap();
    run(&json!({"apply": "Product.reserve", "target": {"ids": ["101"]}})).await.unwrap();
    assert_eq!(stock(&db, 101).await, "3");
    // 기존 리터럴 증감은 그대로 동작한다.
    run(&json!({"apply": "Product.bump", "target": {"ids": ["101"]}})).await.unwrap();
    assert_eq!(stock(&db, 101).await, "4");
    assert_eq!(facts["resources"]["Product"]["transitions"]["bump"]["to"]["stock"], json!({"increment": 1}));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b_s3_effect_update_arith_runs_in_the_transition_transaction() {
    let (db, s) = (db().await, sqlgen::schema());
    db.batch_execute(&format!(
        "INSERT INTO {s}.member (id) VALUES (3) ON CONFLICT DO NOTHING; \
         INSERT INTO {s}.wallet (id, owner_id, credits, balance) VALUES (301, 3, 50, 100.00); \
         INSERT INTO {s}.purchase (id, owner_id, cost, total, paid) VALUES (301, 3, 20, 12.50, false)"
    ))
    .await
    .unwrap();
    let facts = facts().await;
    let mut conn = connect_with_url(DB).await.unwrap();
    let caller = Caller { actor_id: Some(3), now: "2026-11-21T00:00:00Z".into() };
    let req = json!({"apply": "Purchase.pay", "target": {"ids": ["301"]}});
    apply(&mut conn, &facts, &req, &caller, &Knobs::default()).await.unwrap();
    let wallet = db.query_one(&format!("SELECT credits::text, balance::text FROM {s}.wallet WHERE id = 301"), &[]).await.unwrap();
    assert_eq!((wallet.get::<_, String>(0), wallet.get::<_, String>(1)), ("30".into(), "87.50".into()));
    assert_eq!(text(&db, format!("SELECT paid::text FROM {s}.purchase WHERE id = 301")).await, "true");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn effect_arith_may_use_a_validated_input_and_rolls_back_with_the_transition() {
    let (db, s) = (db().await, sqlgen::schema());
    db.batch_execute(&format!(
        "INSERT INTO {s}.member (id) VALUES (4) ON CONFLICT DO NOTHING; \
         INSERT INTO {s}.wallet (id, owner_id, credits, balance) VALUES (401, 4, 10, 0.00); \
         INSERT INTO {s}.product (id, owner_id, stock, reserved, big, cash, tight) VALUES (401, 4, 50, 0, 0, 0.00, 0.00)"
    ))
    .await
    .unwrap();
    let facts = facts().await;
    let mut conn = connect_with_url(DB).await.unwrap();
    let caller = Caller { actor_id: Some(4), now: "2026-11-21T00:00:00Z".into() };
    let both = |qty: i64| json!({"apply": "Product.both", "target": {"ids": ["401"]}, "input": {"qty": qty}});
    apply(&mut conn, &facts, &both(4), &caller, &Knobs::default()).await.unwrap();
    assert_eq!(
        (stock(&db, 401).await.as_str(), text(&db, format!("SELECT credits::text FROM {s}.wallet WHERE id = 401")).await.as_str()),
        ("46", "6")
    );
    // 효과의 결과(6 - 7 < 0)가 범위를 벗어나면 전이도 함께 롤백된다.
    let rejected = apply(&mut conn, &facts, &both(7), &caller, &Knobs::default()).await.unwrap_err();
    assert_eq!(rejected.code, "WIRE.BAD_VALUE", "{}", rejected.msg);
    assert_eq!(
        (stock(&db, 401).await.as_str(), text(&db, format!("SELECT credits::text FROM {s}.wallet WHERE id = 401")).await.as_str()),
        ("46", "6")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b_f9_input_shape_errors_are_refused_before_any_write() {
    let db = db().await;
    insert_product(&db, 201, 10).await;
    let cases = [
        (json!({"apply": "Product.take", "target": {"ids": ["201"]}}), "WIRE.BAD_VALUE"),
        (json!({"apply": "Product.take", "target": {"ids": ["201"]}, "input": {}}), "WIRE.BAD_VALUE"),
        (json!({"apply": "Product.take", "target": {"ids": ["201"]}, "input": {"qty": 1, "extra": 1}}), "WIRE.FIELD_NOT_EXPOSED"),
        (json!({"apply": "Product.take", "target": {"ids": ["201"]}, "input": {"other": 1}}), "WIRE.FIELD_NOT_EXPOSED"),
        (json!({"apply": "Product.take", "target": {"ids": ["201"]}, "input": [1]}), "WIRE.BAD_VALUE"),
        (json!({"apply": "Product.bump", "target": {"ids": ["201"]}, "input": {"qty": 1}}), "WIRE.UNKNOWN_KEY"),
        (json!({"apply": "Product.take", "target": {"ids": ["201"]}, "input": {"qty": 1}, "inputs": {}}), "WIRE.UNKNOWN_KEY"),
    ];
    for (req, want) in cases {
        assert_eq!(code(run(&req).await), want, "{req}");
    }
    assert_eq!(stock(&db, 201).await, "10");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b_f10_input_range_type_and_decimal_digits_are_checked_before_the_database() {
    let db = db().await;
    insert_product(&db, 202, 10).await;
    for bad in [json!(0), json!(101), json!(-1), json!("3"), json!(1.5), json!(null), json!(true), json!(9223372036854775808u64)] {
        assert_eq!(code(run(&take(&[202], bad.clone())).await), "WIRE.BAD_VALUE", "{bad}");
    }
    // B-1: 음수·0 Decimal 항(`-`가 더하기가 되는 경로)도 DB 전에 거절한다.
    for amount in [
        json!("1.234"),
        json!("abc"),
        json!(1.25),
        json!(12),
        json!(null),
        json!("1e2"),
        json!("12345678901.00"),
        json!("-12.50"),
        json!("-0.01"),
        json!("0.00"),
        json!("0"),
    ] {
        let req = json!({"apply": "Product.pay", "target": {"ids": ["202"]}, "input": {"amount": amount}});
        assert_eq!(code(run(&req).await), "WIRE.BAD_VALUE", "{amount}");
    }
    assert_eq!(stock(&db, 202).await, "10");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b_f11_overflow_is_bad_value_and_rolls_back_every_target() {
    let (db, s) = (db().await, sqlgen::schema());
    insert_product(&db, 211, 990).await;
    insert_product(&db, 212, 5).await;
    // Int range(0..1000) 밖. 같은 요청의 다른 대상(212)도 함께 롤백된다.
    let restock = |ids: &[i64], qty: i64| json!({"apply": "Product.restock", "target": {"ids": ids.iter().map(i64::to_string).collect::<Vec<_>>()}, "input": {"qty": qty}});
    assert_eq!(code(run(&restock(&[212, 211], 20)).await), "WIRE.BAD_VALUE");
    assert_eq!((stock(&db, 211).await.as_str(), stock(&db, 212).await.as_str()), ("990", "5"));
    // 범위 안 경계값은 성공한다.
    assert_eq!(code(run(&restock(&[211], 10)).await), "OK");
    assert_eq!(stock(&db, 211).await, "1000");
    // bigint 초과(22003).
    db.batch_execute(&format!("UPDATE {s}.product SET big = 9223372036854775807 WHERE id = 211")).await.unwrap();
    let grow = json!({"apply": "Product.grow", "target": {"ids": ["211"]}, "input": {"n": 1}});
    assert_eq!(code(run(&grow).await), "WIRE.BAD_VALUE");
    assert_eq!(text(&db, format!("SELECT big::text FROM {s}.product WHERE id = 211")).await, "9223372036854775807");
    // numeric(5,2) 초과.
    db.batch_execute(&format!("UPDATE {s}.product SET tight = 999.99 WHERE id = 211")).await.unwrap();
    let fill = json!({"apply": "Product.fill", "target": {"ids": ["211"]}, "input": {"amount": "0.01"}});
    assert_eq!(code(run(&fill).await), "WIRE.BAD_VALUE");
    assert_eq!(text(&db, format!("SELECT tight::text FROM {s}.product WHERE id = 211")).await, "999.99");
    // 범위 아래로 내려가는 차감도 같다(재고 5에서 같은 행의 reserved 9를 빼면 0 아래).
    db.batch_execute(&format!("UPDATE {s}.product SET reserved = 9 WHERE id = 212")).await.unwrap();
    assert_eq!(code(run(&json!({"apply": "Product.reserve", "target": {"ids": ["212"]}})).await), "WIRE.BAD_VALUE");
    assert_eq!(stock(&db, 212).await, "5");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b_f12_a_false_from_is_invalid_state_and_changes_nothing() {
    let db = db().await;
    insert_product(&db, 221, 2).await;
    insert_product(&db, 222, 50).await;
    // 한 대상만 from을 만족하지 못해도 전체가 거절된다.
    assert_eq!(code(run(&take(&[222, 221], json!(5))).await), "WIRE.INVALID_STATE");
    assert_eq!((stock(&db, 221).await.as_str(), stock(&db, 222).await.as_str()), ("2", "50"));
    // 경계: stock == qty는 통과해 0이 된다.
    assert_eq!(code(run(&take(&[221], json!(2))).await), "OK");
    assert_eq!(stock(&db, 221).await, "0");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn from_with_input_also_filters_where_targets_and_delete_transitions() {
    let (db, s) = (db().await, sqlgen::schema());
    insert_product(&db, 231, 777).await;
    insert_product(&db, 232, 3).await;
    // where 대상: from(stock >= qty)을 만족하는 행만 대상이 되고, stock.eq 필터로 하나를 고른다.
    // 같은 표를 쓰는 다른 시험의 행이 걸리지 않도록 겹치지 않는 값(777)을 쓴다.
    let by_where = json!({"apply": "Product.take", "target": {"where": [{"field": "stock", "op": "eq", "value": 777}]}, "input": {"qty": 5}});
    assert_eq!(code(run(&by_where).await), "OK");
    assert_eq!((stock(&db, 231).await.as_str(), stock(&db, 232).await.as_str()), ("772", "3"));
    // delete 전이도 input을 from에 쓴다.
    let purge = |id: &str, min: i64| json!({"apply": "Product.purge", "target": {"ids": [id]}, "input": {"min": min}});
    assert_eq!(code(run(&purge("232", 4)).await), "WIRE.INVALID_STATE");
    assert_eq!(code(run(&purge("232", 3)).await), "OK");
    assert_eq!(text(&db, format!("SELECT count(*)::text FROM {s}.product WHERE id = 232")).await, "0");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bundle_applies_input_per_operation_and_rolls_back_as_a_whole() {
    let facts = facts().await;
    let (db, mut conn) = (db().await, db().await);
    insert_product(&db, 241, 10).await;
    insert_product(&db, 242, 1).await;
    let ok = json!({"atomic": [take(&[241], json!(4)), take(&[242], json!(1))]});
    bundle(&mut conn, &facts, &ok, &caller(), &Knobs::default()).await.unwrap();
    assert_eq!((stock(&db, 241).await.as_str(), stock(&db, 242).await.as_str()), ("6", "0"));
    // 둘째 연산이 거절되면 첫 연산도 되돌린다.
    let bad = json!({"atomic": [take(&[241], json!(4)), take(&[242], json!(1))]});
    let err = bundle(&mut conn, &facts, &bad, &caller(), &Knobs::default()).await.unwrap_err();
    assert_eq!(err.code, "WIRE.INVALID_STATE", "{}", err.msg);
    assert_eq!((stock(&db, 241).await.as_str(), stock(&db, 242).await.as_str()), ("6", "0"));
}

/// 한 요청씩 자기 연결로 동시에 출발시킨다.
async fn race(requests: Vec<Value>, actor: i64) -> Vec<String> {
    let facts = facts().await;
    let gate = Arc::new(tokio::sync::Barrier::new(requests.len()));
    let mut tasks = vec![];
    for req in requests {
        let (facts, gate) = (facts.clone(), gate.clone());
        tasks.push(tokio::spawn(async move {
            let mut conn = connect_with_url(DB).await.unwrap();
            gate.wait().await;
            let caller = Caller { actor_id: Some(actor), now: "2026-11-21T00:00:00Z".into() };
            tokio::time::timeout(Duration::from_secs(20), apply(&mut conn, &facts, &req, &caller, &Knobs::default()))
                .await
                .expect("동시 요청은 끝나야 한다")
                .map(|_| "OK".to_string())
                .unwrap_or_else(|e| e.code.to_string())
        }));
    }
    let mut out = vec![];
    for task in tasks {
        out.push(task.await.unwrap());
    }
    out
}

fn tally(outcomes: &[String]) -> BTreeMap<&str, usize> {
    let mut map = BTreeMap::new();
    for outcome in outcomes {
        *map.entry(outcome.as_str()).or_default() += 1;
    }
    map
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn k1_twenty_concurrent_takes_of_one_unit_commit_exactly_ten_and_never_go_negative() {
    let db = db().await;
    insert_product(&db, 251, 10).await;
    insert_product(&db, 252, 10).await;
    let outcomes = race((0..20).map(|_| take(&[251], json!(1))).collect(), 1).await;
    assert_eq!(tally(&outcomes), BTreeMap::from([("OK", 10), ("WIRE.INVALID_STATE", 10)]), "{outcomes:?}");
    assert_eq!(stock(&db, 251).await, "0");
    // 서로 다른 수량이 섞여도 합이 재고를 넘지 않는다: 10 = 3+3+3 이고 남은 1에는 3이 못 들어간다.
    let outcomes = race((0..6).map(|_| take(&[252], json!(3))).collect(), 1).await;
    assert_eq!(tally(&outcomes), BTreeMap::from([("OK", 3), ("WIRE.INVALID_STATE", 3)]), "{outcomes:?}");
    assert_eq!(stock(&db, 252).await, "1");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn k2_two_orders_paying_from_one_wallet_commit_only_the_one_the_balance_covers() {
    let (db, s) = (db().await, sqlgen::schema());
    db.batch_execute(&format!(
        "INSERT INTO {s}.member (id) VALUES (5) ON CONFLICT DO NOTHING; \
         INSERT INTO {s}.wallet (id, owner_id, credits, balance) VALUES (501, 5, 50, 100.00); \
         INSERT INTO {s}.purchase (id, owner_id, cost, total, paid) VALUES (501, 5, 40, 10.00, false), (502, 5, 40, 10.00, false)"
    ))
    .await
    .unwrap();
    let pay = |id: i64| json!({"apply": "Purchase.pay", "target": {"ids": [id.to_string()]}});
    let outcomes = race(vec![pay(501), pay(502)], 5).await;
    assert_eq!(tally(&outcomes), BTreeMap::from([("OK", 1), ("WIRE.BAD_VALUE", 1)]), "{outcomes:?}");
    let wallet = db.query_one(&format!("SELECT credits::text, balance::text FROM {s}.wallet WHERE id = 501"), &[]).await.unwrap();
    assert_eq!((wallet.get::<_, String>(0), wallet.get::<_, String>(1)), ("10".into(), "90.00".into()));
    assert_eq!(text(&db, format!("SELECT count(*)::text FROM {s}.purchase WHERE owner_id = 5 AND paid")).await, "1");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn allow_may_compare_input_and_decimal_fields_take_literal_terms() {
    let (db, s) = (db().await, sqlgen::schema());
    insert_product(&db, 261, 50).await;
    let limited = |qty: i64| json!({"apply": "Product.limited", "target": {"ids": ["261"]}, "input": {"qty": qty}});
    assert_eq!(code(run(&limited(5)).await), "OK");
    assert_eq!(code(run(&limited(6)).await), "WIRE.FORBIDDEN");
    assert_eq!(stock(&db, 261).await, "45");
    // Decimal 필드에 Decimal 리터럴과 정수 리터럴.
    run(&json!({"apply": "Product.tip", "target": {"ids": ["261"]}})).await.unwrap();
    run(&json!({"apply": "Product.tip2", "target": {"ids": ["261"]}})).await.unwrap();
    assert_eq!(text(&db, format!("SELECT cash::text FROM {s}.product WHERE id = 261")).await, "103.50");
}

/// B-1(차단): 음수 Decimal 입력으로 잔액을 늘리는 반례(`cash - "-100.00"`)와 0 입력은 DB를 만지기 전에 거절된다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b1_negative_or_zero_amounts_never_turn_a_subtraction_into_an_addition() {
    let (db, s) = (db().await, sqlgen::schema());
    insert_product(&db, 941, 10).await;
    for amount in ["-100.00", "0.00"] {
        let req = json!({"apply": "Product.pay", "target": {"ids": ["941"]}, "input": {"amount": amount}});
        let rejected = run(&req).await.unwrap_err();
        assert_eq!(rejected.0, "WIRE.BAD_VALUE", "{amount}: {}", rejected.1);
    }
    assert_eq!(text(&db, format!("SELECT cash::text FROM {s}.product WHERE id = 941")).await, "100.00");
    // Int은 정의가 range 하한 1을 고정한다(0, 음수는 BAD_VALUE). `+` 방향의 음수도 같다.
    for qty in [0, -5] {
        assert_eq!(code(run(&json!({"apply": "Product.restock", "target": {"ids": ["941"]}, "input": {"qty": qty}})).await), "WIRE.BAD_VALUE");
    }
    assert_eq!(stock(&db, 941).await, "10");
    // 양수는 그대로 통한다.
    let ok = json!({"apply": "Product.pay", "target": {"ids": ["941"]}, "input": {"amount": "0.01"}});
    assert_eq!(code(run(&ok).await), "OK");
    assert_eq!(text(&db, format!("SELECT cash::text FROM {s}.product WHERE id = 941")).await, "99.99");
}

/// B-1(2): `this.g` 항은 다른 쓰기 경로가 음수·0을 넣었을 수 있으므로 서버가 실행 중 양수를 확인하고, 어기면 전체를 롤백한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b1_this_field_terms_must_be_positive_at_run_time_in_to_and_in_effects() {
    let (db, s) = (db().await, sqlgen::schema());
    insert_product(&db, 951, 50).await;
    for reserved in [-3, 0] {
        db.batch_execute(&format!("UPDATE {s}.product SET reserved = {reserved} WHERE id = 951")).await.unwrap();
        let rejected = run(&json!({"apply": "Product.reserve", "target": {"ids": ["951"]}})).await.unwrap_err();
        assert_eq!(rejected.0, "WIRE.BAD_VALUE", "reserved={reserved}: {}", rejected.1);
        assert_eq!(stock(&db, 951).await, "50");
    }
    db.batch_execute(&format!("UPDATE {s}.product SET reserved = 4 WHERE id = 951")).await.unwrap();
    assert_eq!(code(run(&json!({"apply": "Product.reserve", "target": {"ids": ["951"]}})).await), "OK");
    assert_eq!(stock(&db, 951).await, "46");
    // 효과: 주문 합계가 음수이면 지갑을 늘리게 되므로 거절하고 주문도 `paid`로 바뀌지 않는다.
    db.batch_execute(&format!(
        "INSERT INTO {s}.member (id) VALUES (6) ON CONFLICT DO NOTHING; \
         INSERT INTO {s}.wallet (id, owner_id, credits, balance) VALUES (601, 6, 50, 100.00); \
         INSERT INTO {s}.purchase (id, owner_id, cost, total, paid) VALUES (601, 6, 5, -25.00, false)"
    ))
    .await
    .unwrap();
    let caller6 = Caller { actor_id: Some(6), now: "2026-11-21T00:00:00Z".into() };
    let mut conn = connect_with_url(DB).await.unwrap();
    let rejected = apply(&mut conn, &*facts().await, &json!({"apply": "Purchase.pay", "target": {"ids": ["601"]}}), &caller6, &Knobs::default())
        .await
        .unwrap_err();
    assert_eq!(rejected.code, "WIRE.BAD_VALUE", "{}", rejected.msg);
    assert_eq!(text(&db, format!("SELECT balance::text FROM {s}.wallet WHERE id = 601")).await, "100.00");
    assert_eq!(text(&db, format!("SELECT paid::text FROM {s}.purchase WHERE id = 601")).await, "false");
}

/// B-4: Decimal에는 range가 없다. 대상에 `check balance >= 0`이 있으면 동시 두 주문 중 하나가 `WIRE.CHECK_FAILED`로 롤백되고,
/// 없으면(음성 시험) 두 주문이 모두 커밋되어 음수가 된다. 그래서 정의 검사는 하한 `check`가 없으면 개발 조언을 낸다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn b4_decimal_lower_bound_comes_from_a_check_not_from_the_arithmetic() {
    let (db, s) = (db().await, sqlgen::schema());
    db.batch_execute(&format!(
        "INSERT INTO {s}.member (id) VALUES (7), (8) ON CONFLICT DO NOTHING; \
         INSERT INTO {s}.safe (id, owner_id, balance) VALUES (701, 7, 15.00); \
         INSERT INTO {s}.wallet (id, owner_id, credits, balance) VALUES (801, 8, 0, 15.00); \
         INSERT INTO {s}.bill (id, owner_id, total, paid) VALUES (701, 7, 10.00, false), (702, 7, 10.00, false), (801, 8, 10.00, false), (802, 8, 10.00, false)"
    ))
    .await
    .unwrap();
    let pay = |apply: &str, id: i64| json!({"apply": format!("Bill.{apply}"), "target": {"ids": [id.to_string()]}});
    let guarded = race(vec![pay("paySafe", 701), pay("paySafe", 702)], 7).await;
    assert_eq!(tally(&guarded), BTreeMap::from([("OK", 1), ("WIRE.CHECK_FAILED", 1)]), "{guarded:?}");
    assert_eq!(text(&db, format!("SELECT balance::text FROM {s}.safe WHERE id = 701")).await, "5.00");
    // 음성: check가 없는 Wallet.balance는 두 주문이 모두 통과해 음수가 된다.
    let plain = race(vec![pay("payPlain", 801), pay("payPlain", 802)], 8).await;
    assert_eq!(tally(&plain), BTreeMap::from([("OK", 2)]), "{plain:?}");
    assert_eq!(text(&db, format!("SELECT balance::text FROM {s}.wallet WHERE id = 801")).await, "-5.00");
}

/// B-6 / K-5: 같은 지갑을 가리키는 두 주문을 한 번에 결제하면 효과 대상이 하나뿐이라 갱신 유실이 생기므로 전체를 취소한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn k5_bulk_transition_with_two_rows_for_one_effect_target_is_refused_not_lost() {
    let (db, s) = (db().await, sqlgen::schema());
    db.batch_execute(&format!(
        "INSERT INTO {s}.member (id) VALUES (9) ON CONFLICT DO NOTHING; \
         INSERT INTO {s}.wallet (id, owner_id, credits, balance) VALUES (901, 9, 90, 100.00); \
         INSERT INTO {s}.purchase (id, owner_id, cost, total, paid) VALUES (901, 9, 10, 30.00, false), (902, 9, 10, 20.00, false)"
    ))
    .await
    .unwrap();
    let facts = facts().await;
    let mut conn = connect_with_url(DB).await.unwrap();
    let caller9 = Caller { actor_id: Some(9), now: "2026-11-21T00:00:00Z".into() };
    let both = json!({"apply": "Purchase.pay", "target": {"ids": ["901", "902"]}});
    let rejected = apply(&mut conn, &facts, &both, &caller9, &Knobs::default()).await.unwrap_err();
    assert_eq!(rejected.code, "WIRE.EFFECT_TARGET_MISSING", "{}", rejected.msg);
    let wallet = db.query_one(&format!("SELECT credits::text, balance::text FROM {s}.wallet WHERE id = 901"), &[]).await.unwrap();
    assert_eq!((wallet.get::<_, String>(0), wallet.get::<_, String>(1)), ("90".into(), "100.00".into()));
    assert_eq!(text(&db, format!("SELECT count(*)::text FROM {s}.purchase WHERE owner_id = 9 AND paid")).await, "0");
}

/// 정의는 대상·항을 non-null로 고정하지만 물리 컬럼이 사후에 nullable이 되면(외부 DB 채택, 스키마 드리프트) `NULL + n`이 NULL로 남는다.
/// `NOT BETWEEN`도 NULL이라 범위 검사를 조용히 통과했다. 이제 계산 결과가 NULL이면 `WIRE.BAD_VALUE`로 전체를 롤백한다.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_null_target_or_term_at_run_time_is_bad_value_and_rolls_back() {
    let (db, s) = (db().await, sqlgen::schema());
    db.batch_execute(&format!(
        "INSERT INTO {s}.member (id) VALUES (11) ON CONFLICT DO NOTHING; \
         ALTER TABLE {s}.drift ALTER COLUMN score DROP NOT NULL, ALTER COLUMN bonus DROP NOT NULL; \
         ALTER TABLE {s}.vault ALTER COLUMN cash DROP NOT NULL; \
         INSERT INTO {s}.drift (id, owner_id, score, bonus, marked) VALUES (9101, 11, NULL, 3, false), (9102, 11, 5, NULL, false), (9103, 11, 5, 3, false); \
         INSERT INTO {s}.vault (id, owner_id, cash) VALUES (9101, 11, NULL)"
    ))
    .await
    .unwrap();
    let go = |req: Value| async move { code(run(&req).await) };
    let row = |id: i64| json!({"ids": [id.to_string()]});
    let score = |id: i64| text(&db, format!("SELECT coalesce(score::text, 'NULL') FROM {s}.drift WHERE id = {id}"));
    // 대상이 NULL: 고정 증감과 input 항 둘 다.
    assert_eq!(go(json!({"apply": "Drift.bump", "target": row(9101)})).await, "WIRE.BAD_VALUE");
    assert_eq!(go(json!({"apply": "Drift.addScore", "target": row(9101), "input": {"n": 4}})).await, "WIRE.BAD_VALUE");
    assert_eq!(score(9101).await, "NULL");
    // 항이 NULL: 대상은 5이고 `this.bonus`가 NULL이다. 결과 NULL을 남기지 않는다.
    assert_eq!(go(json!({"apply": "Drift.addBonus", "target": row(9102)})).await, "WIRE.BAD_VALUE");
    assert_eq!(score(9102).await, "5");
    // 효과 대상(Vault.cash)이 NULL이면 전이(`marked`)도 함께 롤백된다.
    assert_eq!(go(json!({"apply": "Drift.credit", "target": row(9101)})).await, "WIRE.BAD_VALUE");
    assert_eq!(text(&db, format!("SELECT marked::text FROM {s}.drift WHERE id = 9101")).await, "false");
    assert_eq!(text(&db, format!("SELECT coalesce(cash::text, 'NULL') FROM {s}.vault WHERE id = 9101")).await, "NULL");
    // 효과의 항이 NULL이어도 같다.
    db.batch_execute(&format!("UPDATE {s}.vault SET cash = 1.00 WHERE id = 9101")).await.unwrap();
    assert_eq!(go(json!({"apply": "Drift.credit", "target": row(9102)})).await, "WIRE.BAD_VALUE");
    assert_eq!(text(&db, format!("SELECT cash::text FROM {s}.vault WHERE id = 9101")).await, "1.00");
    // 대조: 값이 모두 있으면 같은 전이가 그대로 통한다.
    assert_eq!(go(json!({"apply": "Drift.addBonus", "target": row(9103)})).await, "OK");
    assert_eq!(score(9103).await, "8");
    assert_eq!(go(json!({"apply": "Drift.credit", "target": row(9103)})).await, "OK");
    assert_eq!(text(&db, format!("SELECT cash::text FROM {s}.vault WHERE id = 9101")).await, "4.00");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn multiplicative_assignments_keep_precision_and_roll_back_on_invalid_results() {
    let (db, s) = (db().await, sqlgen::schema());
    insert_product(&db, 9101, 9).await;
    insert_product(&db, 9102, 900).await;
    let multiply = |ids: &[&str], factor: i64| json!({"apply":"Product.multiply","target":{"ids":ids},"input":{"factor":factor}});
    assert_eq!(code(run(&multiply(&["9101"], 3)).await), "OK");
    assert_eq!(stock(&db, 9101).await, "27");
    assert_eq!(code(run(&multiply(&["9101", "9102"], 2)).await), "WIRE.BAD_VALUE");
    assert_eq!((stock(&db, 9101).await.as_str(), stock(&db, 9102).await.as_str()), ("27", "900"));
    assert_eq!(code(run(&multiply(&["9101"], 0)).await), "WIRE.BAD_VALUE");
    db.batch_execute(&format!("UPDATE {s}.product SET big=-9, reserved=2, tight=1.25 WHERE id=9101")).await.unwrap();
    let operation = |name: &str| json!({"apply":format!("Product.{name}"),"target":{"ids":["9101"]}});
    assert_eq!(code(run(&operation("divide")).await), "OK");
    assert_eq!(text(&db, format!("SELECT big::text FROM {s}.product WHERE id=9101")).await, "-4");
    assert_eq!(code(run(&operation("scaleCash")).await), "OK");
    assert_eq!(text(&db, format!("SELECT tight::text FROM {s}.product WHERE id=9101")).await, "2.50");
    assert_eq!(code(run(&operation("divideCash")).await), "OK");
    assert_eq!(text(&db, format!("SELECT tight::text FROM {s}.product WHERE id=9101")).await, "1.25");
    assert_eq!(code(run(&operation("divideCash")).await), "WIRE.BAD_VALUE");
    assert_eq!(text(&db, format!("SELECT tight::text FROM {s}.product WHERE id=9101")).await, "1.25");
    db.batch_execute(&format!("UPDATE {s}.product SET tight=-2.50 WHERE id=9101")).await.unwrap();
    assert_eq!(code(run(&operation("divideCash")).await), "OK");
    assert_eq!(text(&db, format!("SELECT tight::text FROM {s}.product WHERE id=9101")).await, "-1.25");
    db.batch_execute(&format!("UPDATE {s}.product SET reserved=0, tight=999.99, big=9223372036854775807 WHERE id=9101")).await.unwrap();
    for name in ["divide", "divideCash", "scaleCash", "multiplyBig"] {
        assert_eq!(code(run(&operation(name)).await), "WIRE.BAD_VALUE", "{name}");
    }
    assert_eq!(text(&db, format!("SELECT big::text FROM {s}.product WHERE id=9101")).await, "9223372036854775807");
    assert_eq!(text(&db, format!("SELECT tight::text FROM {s}.product WHERE id=9101")).await, "999.99");
    db.batch_execute(&format!("UPDATE {s}.product SET big=8, reserved=2, tight=1.25 WHERE id=9101")).await.unwrap();
    assert_eq!(code(run(&operation("compound")).await), "OK");
    assert_eq!(text(&db, format!("SELECT big::text FROM {s}.product WHERE id=9101")).await, "9");
    assert_eq!(text(&db, format!("SELECT tight::text FROM {s}.product WHERE id=9101")).await, "2.50");
    db.batch_execute(&format!("UPDATE {s}.product SET big=9223372036854775806 WHERE id=9101")).await.unwrap();
    assert_eq!(code(run(&operation("compound")).await), "WIRE.BAD_VALUE");
    assert_eq!(text(&db, format!("SELECT big::text FROM {s}.product WHERE id=9101")).await, "9223372036854775806");
    assert_eq!(text(&db, format!("SELECT tight::text FROM {s}.product WHERE id=9101")).await, "2.50");
}
