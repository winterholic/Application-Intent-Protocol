//! Present nullable aggregate parameters share the existing scalar input
//! binding semantics of operation authorization. Omission is not a default.
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::{
    connect_with_url, execute,
    id_wire::IdWire,
    plan::{plan_operation_authorization_in, plan_read_in, Caller, Plan},
    sqlgen::{self, Dialect},
};
use serde_json::{json, Value};

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = r#"
resource Technician { fields { id: Id } }
actor Technician
resource Depot { fields { id: Id } rows read when true }
access catalogRead(who: Technician) = true
resource Batch {
  fields { id: Id; owner: Technician; depot: Depot; category: Text; units: Int; price: Decimal(8,2); observed: Time }
  rows read when owner = actor
  aggregate selectedCount: Int {
    input { ceiling: Int(2..8)?; category: Text(3..6)?; site: Depot?; siteId: Depot.Id?; afterTime: Time?; maxPrice: Decimal(8,2)? }
    source Batch
    sourceAccess catalogRead(actor)
    where owner = actor
      and (input.ceiling = null or units <= input.ceiling)
      and (input.category = null or category = input.category)
      and (input.site = null or depot = input.site)
      and (input.siteId = null or depot.id = input.siteId)
      and (input.afterTime = null or observed >= input.afterTime)
      and (input.maxPrice = null or price <= input.maxPrice)
    callerFilter none
    rowOutput none
    release count
  }
  aggregate selectedValue: Decimal(12,2) {
    input { ceiling: Int(2..8)?; category: Text(3..6)?; site: Depot?; siteId: Depot.Id?; afterTime: Time?; maxPrice: Decimal(8,2)? }
    source Batch
    sourceAccess catalogRead(actor)
    where owner = actor
      and (input.ceiling = null or units <= input.ceiling)
      and (input.category = null or category = input.category)
      and (input.site = null or depot = input.site)
      and (input.siteId = null or depot.id = input.siteId)
      and (input.afterTime = null or observed >= input.afterTime)
      and (input.maxPrice = null or price <= input.maxPrice)
    callerFilter none
    rowOutput none
    release sum(price)
  }
  aggregate requiredCount: Int {
    input { ceiling: Int(2..8) }
    source Batch
    sourceAccess catalogRead(actor)
    where owner = actor and units <= input.ceiling
    callerFilter none
    rowOutput none
    release count
  }
  expose aggregate selectedCount
  expose aggregate selectedValue
  expose aggregate requiredCount
}
operation read preview {
  input { ceiling: Int(2..8)?; category: Text(3..6)?; site: Depot?; siteId: Depot.Id?; afterTime: Time?; maxPrice: Decimal(8,2)? }
  output { accepted: Bool }
  allow actor != null and (input.ceiling = null or input.ceiling >= 2)
  effect none
  deadline 2s
  implementation "preview.allowed"
}
"#;

fn schema() -> String {
    let schema = format!("aip_nullable_aggregate_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    schema
}

fn facts() -> Value {
    schema();
    let facts = load_str(SOURCE,Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    assert_eq!(facts["resources"]["Batch"]["aggregates"]["selectedCount"]["input"], json!([
        ["ceiling","Int?",[2,8]],["category","Text?",[3,6]],["site","Ref<Depot>?",null],
        ["siteId","Id<Depot>?",null],["afterTime","Time?",null],["maxPrice","Decimal<8,2>?",null]
    ]));
    facts
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-28T00:00:00Z".into() }
}

fn request(aggregate: &str, input: Value) -> Value {
    json!({"aggregate":format!("Batch.{aggregate}"),"input":input})
}

fn nulls() -> Value {
    json!({"ceiling":null,"category":null,"site":null,"siteId":null,"afterTime":null,"maxPrice":null})
}

fn id(n: i64, wire: IdWire) -> Value {
    if wire == IdWire::DecimalString { json!(n.to_string()) } else { json!(n) }
}

fn explicit(wire: IdWire) -> Value {
    json!({"ceiling":8,"category":"steel","site":id(10,wire),"siteId":id(10,wire),
           "afterTime":"2026-12-27T00:00:00Z","maxPrice":"2.50"})
}

fn cases(wire: IdWire) -> Vec<Value> {
    let mut cases = vec![nulls(),explicit(wire)];
    for (field,value) in [
        ("ceiling",json!(5)),("category",json!("차량A")),("site",id(20,wire)),("siteId",id(10,wire)),
        ("afterTime",json!("2026-12-29T00:00:00Z")),("maxPrice",json!("2.50")),
    ] {
        let mut input = nulls();
        input[field] = value;
        cases.push(input);
        let mut mixed = explicit(wire);
        mixed[field] = Value::Null;
        cases.push(mixed);
    }
    let mut no_match = nulls();
    no_match["category"] = json!("glass");
    cases.push(no_match);
    cases
}

#[test]
fn declared_null_is_present_and_other_input_refusals_are_unchanged() {
    let facts = facts();
    for dialect in [Dialect::Postgres,Dialect::MySql] {
        for wire in [IdWire::SafeNumber,IdWire::DecimalString] {
            for aggregate in ["selectedCount","selectedValue"] {
                if dialect == Dialect::MySql && aggregate == "selectedValue" {
                    assert_eq!(plan_read_in(dialect,&facts,&request(aggregate,explicit(wire)),&caller(),wire).err().unwrap().code,"WIRE.UNSUPPORTED");
                    continue;
                }
                for input in cases(wire) {
                    assert!(plan_read_in(dialect,&facts,&request(aggregate,input.clone()),&caller(),wire).is_ok(),"{dialect:?}/{wire:?}/{input}");
                }
                let mut missing = nulls();
                missing.as_object_mut().unwrap().remove("category");
                assert_eq!(plan_read_in(dialect,&facts,&request(aggregate,missing),&caller(),wire).err().unwrap().code,"WIRE.BAD_REQUEST");
                let mut unknown = nulls();
                unknown["unsupported"] = json!(1);
                assert_eq!(plan_read_in(dialect,&facts,&request(aggregate,unknown),&caller(),wire).err().unwrap().code,"WIRE.UNKNOWN_KEY");
                for (field,value) in [
                    ("ceiling",json!(1)),("ceiling",json!(9)),("category",json!("ab")),("category",json!("copperx")),
                    ("site",json!({})),("siteId",json!(false)),("afterTime",json!("not-time")),("maxPrice",json!("1.234")),
                ] {
                    let mut malformed = nulls();
                    malformed[field] = value;
                    assert_eq!(plan_read_in(dialect,&facts,&request(aggregate,malformed),&caller(),wire).err().unwrap().code,"WIRE.BAD_VALUE",
                               "{dialect:?}/{wire:?}/{field}");
                }
            }
            assert_eq!(plan_read_in(dialect,&facts,&request("requiredCount",json!({"ceiling":null})),&caller(),wire).err().unwrap().code,"WIRE.BAD_VALUE");
            assert!(plan_read_in(dialect,&facts,&request("requiredCount",json!({"ceiling":5})),&caller(),wire).is_ok());
        }
    }
}

/// Baseline/candidate differential: existing non-null aggregate semantics and
/// the existing operation authorization (including its null handling) must
/// produce exactly the same plans and compiler facts.
#[test]
fn existing_scalar_input_plan_compatibility_receipt() {
    let facts = facts();
    let schema = schema();
    let mut plans = Vec::new();
    let normalized = |p: Plan| json!({"sql":p.sql.replace(&schema,"aip_nullable_aggregate_fixture"),
        "params":p.params,"output":p.output_type,"deadline":p.deadline_ms,"cost":p.cost,"deps":p.deps,"nullDenied":p.null_is_denied});
    for dialect in [Dialect::Postgres,Dialect::MySql] {
        for wire in [IdWire::SafeNumber,IdWire::DecimalString] {
            for aggregate in ["selectedCount","selectedValue"] {
                let result = plan_read_in(dialect,&facts,&request(aggregate,explicit(wire)),&caller(),wire);
                if dialect == Dialect::MySql && aggregate == "selectedValue" {
                    let error = result.err().unwrap();
                    assert_eq!(error.code, "WIRE.UNSUPPORTED");
                    plans.push(json!({"unsupported":error.code,"message":error.msg}));
                } else {
                    plans.push(normalized(result.unwrap()));
                }
            }
            for input in [nulls(),explicit(wire)] {
                plans.push(normalized(plan_operation_authorization_in(dialect,&facts,"preview",&input,&caller(),wire).unwrap()));
            }
        }
    }
    assert_eq!(plans.len(),16);
    println!("NULLABLE_AGGREGATE_COMPATIBILITY_SHA256={}",digest(&json!({"facts":digest(&facts),"plans":plans})));
}

#[derive(Clone,Copy)]
struct Batch {
    owner: i64,
    depot: i64,
    category: &'static str,
    units: i64,
    cents: i64,
    observed: &'static str,
}

const ROWS: [Batch;6] = [
    Batch {owner:1,depot:10,category:"steel",units:2,cents:125,observed:"2026-12-27T00:00:00Z"},
    Batch {owner:1,depot:10,category:"steel",units:5,cents:250,observed:"2026-12-28T00:00:00Z"},
    Batch {owner:1,depot:20,category:"copper",units:8,cents:375,observed:"2026-12-29T00:00:00Z"},
    Batch {owner:1,depot:20,category:"차량A",units:3,cents:50,observed:"2026-12-29T00:00:00Z"},
    Batch {owner:1,depot:10,category:"copper",units:7,cents:400,observed:"2026-12-30T00:00:00Z"},
    Batch {owner:2,depot:10,category:"steel",units:2,cents:900,observed:"2026-12-28T00:00:00Z"},
];

fn decimal_cents(text: &str) -> i64 {
    let (whole,fraction) = text.split_once('.').unwrap();
    whole.parse::<i64>().unwrap()*100 + fraction.parse::<i64>().unwrap()
}

fn expected(input: &Value, wire: IdWire) -> (usize,String) {
    let rows: Vec<&Batch> = ROWS.iter().filter(|row| {
        row.owner == 1
        && (input["ceiling"].is_null() || row.units <= input["ceiling"].as_i64().unwrap())
        && (input["category"].is_null() || input["category"] == row.category)
        && (input["site"].is_null() || input["site"] == id(row.depot,wire))
        && (input["siteId"].is_null() || input["siteId"] == id(row.depot,wire))
        && (input["afterTime"].is_null() || row.observed >= input["afterTime"].as_str().unwrap())
        && (input["maxPrice"].is_null() || row.cents <= decimal_cents(input["maxPrice"].as_str().unwrap()))
    }).collect();
    let cents: i64 = rows.iter().map(|row| row.cents).sum();
    (rows.len(),format!("{}.{:02}",cents/100,cents%100))
}

#[tokio::test]
async fn pg_nullable_aggregate_inputs_execute_declared_optional_filters_without_omission() {
    let facts = facts();
    let schema = schema();
    let mut db = connect_with_url(DB).await.unwrap();
    for stmt in sqlgen::create_ddl_in(&schema,&facts).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|error| panic!("{stmt}: {error}"));
    }
    db.batch_execute(&format!(
        "INSERT INTO {schema}.technician(id) VALUES (1),(2);
         INSERT INTO {schema}.depot(id) VALUES (10),(20);
         INSERT INTO {schema}.batch(id,owner_id,depot_id,category,units,price,observed) VALUES
         (1,1,10,'steel',2,1.25,'2026-12-27T00:00:00Z'),(2,1,10,'steel',5,2.50,'2026-12-28T00:00:00Z'),
         (3,1,20,'copper',8,3.75,'2026-12-29T00:00:00Z'),(4,1,20,'차량A',3,0.50,'2026-12-29T00:00:00Z'),
         (5,1,10,'copper',7,4.00,'2026-12-30T00:00:00Z'),(6,2,10,'steel',2,9.00,'2026-12-28T00:00:00Z')"
    )).await.unwrap();
    let mut failures = Vec::new();
    for wire in [IdWire::SafeNumber,IdWire::DecimalString] {
        for input in cases(wire) {
            let (count,sum) = expected(&input,wire);
            for (aggregate,expected) in [("selectedCount",json!(count)),("selectedValue",json!(sum))] {
                let plan = match plan_read_in(Dialect::Postgres,&facts,&request(aggregate,input.clone()),&caller(),wire) {
                    Ok(plan) => plan,
                    Err(error) => {
                        failures.push(format!("{wire:?}/{aggregate}/{input}: {} {}",error.code,error.msg));
                        continue;
                    }
                };
                match execute(&mut db,&plan).await {
                    Ok(rows) => assert_eq!(rows,vec![expected],"{wire:?}/{aggregate}/{input}"),
                    Err(error) => failures.push(format!("{wire:?}/{aggregate}/{input}: {} {}",error.code,error.msg)),
                }
            }
        }
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    assert!(failures.is_empty(),"declared nullable aggregate inputs failed:\n{}",failures.join("\n"));
}

/// The old product layout also omitted the shared declared aggregate range check.
/// With every other input non-null, null handling cannot obscure this refusal.
#[test]
fn old_main_explicit_nonnull_aggregate_ranges_are_enforced() {
    let facts = facts();
    for dialect in [Dialect::Postgres, Dialect::MySql] {
        for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
            for (field, value) in [("ceiling", json!(1)), ("ceiling", json!(9)),
                                    ("category", json!("ab")), ("category", json!("copperx"))] {
                let mut input = explicit(wire);
                input[field] = value;
                let verdict = plan_read_in(dialect, &facts, &request("selectedCount", input), &caller(), wire);
                assert_eq!(verdict.err().map(|r| r.code), Some("WIRE.BAD_VALUE"), "{dialect:?}/{wire:?}/{field}");
            }
        }
    }
}
