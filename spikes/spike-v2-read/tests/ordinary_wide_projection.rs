//! Ordinary declared wide records must not fail at PostgreSQL's JSON
//! constructor argument limit. Distinct fields only; the same typed
//! projections are supported on narrow records, relations and windows.
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::{
    connect_with_url, execute,
    id_wire::{encode_rows, IdWire},
    plan::{plan_read_in, plan_read_with_wire, Caller, Plan},
    sqlgen::{self, Dialect},
};
use serde_json::{json, Map, Value};
use tokio_postgres::types::{ToSql, Type};

const DB: &str = aip_test_support::test_database_url!();

fn fields() -> Vec<String> {
    ["id", "label", "details", "amount", "memo", "enabled"]
        .into_iter().map(str::to_owned)
        .chain((0..54).map(|i| format!("metric{i:02}"))).collect()
}

fn definition() -> Value {
    let selection = fields().join(", ");
    let metrics = (0..54).map(|i| format!("metric{i:02}: Int")).collect::<Vec<_>>().join("; ");
    let source = format!(r#"
actor principal
resource Cabinet {{
  fields {{ id: Id }}
  rows read when true
  expose read {{
    select id
    sort id
    traverse instruments via Instrument.cabinet {{ select {selection}; sort id; limit 2 }}
    budget {{ rows 4; depth 2; deadline 2s; cost 1000 }}
  }}
}}
resource Instrument {{
  fields {{ id: Id; cabinet: Cabinet; label: Text; details: Json; amount: Decimal(10,2)?; memo: Text?; enabled: Bool; {metrics} }}
  rows read when true
  expose read {{
    select {selection}
    sort id
    window position = rowNumber partition enabled order metric00
    budget {{ rows 4; depth 1; deadline 2s; cost 1000; windowRows 4 }}
  }}
}}
resource Snapshot {{
  fields {{ id: Id; instrument: Instrument? }}
  rows read when true
  expose read {{
    select id
    sort id
    traverse instrument {{ select {selection} }}
    budget {{ rows 4; depth 2; deadline 2s; cost 1000 }}
  }}
}}
"#);
    load_str(&source,Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution
}

fn schema() -> String {
    let name = format!("aip_wide_projection_{}", std::process::id());
    sqlgen::try_set_schema(&name).unwrap();
    name
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-28T00:00:00Z".into() }
}

fn request(shape: &str, selection: &[String]) -> Value {
    match shape {
        "root" => json!({"read":"Instrument","select":selection,"sort":[{"field":"id"}]}),
        "one" => json!({"read":"Snapshot","select":["id",{"instrument":{"select":selection}}],"sort":[{"field":"id"}]}),
        "many" => json!({"read":"Cabinet","select":["id",{"instruments":{"select":selection}}],"sort":[{"field":"id"}]}),
        "window" => json!({"read":"Instrument","window":["position"],"select":selection}),
        _ => unreachable!(),
    }
}

fn id(n: i64, wire: IdWire) -> Value {
    if wire == IdWire::DecimalString { json!(n.to_string()) } else { json!(n) }
}

fn full_instrument(row: i64, wire: IdWire) -> Value {
    let (label, details, amount, memo) = if row == 1 {
        ("도자기 {유리}",json!({"z":[1.2300,{"inside":null}],"a":"눈"}),json!("7.50"),Value::Null)
    } else {
        ("wood {grain}",json!({"list":[true,false,{}],"empty":{}}),Value::Null,json!("line\nend"))
    };
    let mut values = json!({"id":id(10+row,wire),"label":label,"details":details,"amount":amount,"memo":memo,"enabled":true});
    for i in 0..54 {
        values[format!("metric{i:02}")] = json!(row * 100 + i);
    }
    values
}

fn subset(value: &Value, selection: &[String]) -> Value {
    Value::Object(selection.iter().map(|field| (field.clone(),value[field].clone())).collect::<Map<String,Value>>())
}

fn expected(shape: &str, selected: &[String], wire: IdWire) -> Vec<Value> {
    let one = subset(&full_instrument(1,wire),selected);
    let two = subset(&full_instrument(2,wire),selected);
    match shape {
        "root" => vec![one,two],
        "one" => vec![json!({"id":id(21,wire),"instrument":one}),json!({"id":id(22,wire),"instrument":null})],
        "many" => vec![json!({"id":id(1,wire),"instruments":[one,two]}),json!({"id":id(2,wire),"instruments":[]})],
        "window" => {
            let (mut one,mut two) = (one,two);
            one["position"] = json!(1);
            two["position"] = json!(2);
            vec![one,two]
        }
        _ => unreachable!(),
    }
}

async fn raw_rows(db: &tokio_postgres::Client, plan: &Plan) -> Vec<String> {
    let params: Vec<&(dyn ToSql+Sync)> = plan.params.iter().map(|v| v as _).collect();
    let statement = db.prepare_typed(&plan.sql,&vec![Type::TEXT;params.len()]).await.unwrap();
    db.query(&statement,&params).await.unwrap().iter().map(|r| r.get(0)).collect()
}

#[test]
fn ordinary_wide_shapes_keep_narrow_postgres_and_mysql_constructor_paths() {
    schema();
    let facts = definition();
    for shape in ["root","one","many","window"] {
        for count in [49,50,51,60] {
            let fields = fields();
            let selected = &fields[..count - usize::from(shape == "window")];
            let request = request(shape,selected);
            for wire in [IdWire::SafeNumber,IdWire::DecimalString] {
                let pg = plan_read_in(Dialect::Postgres,&facts,&request,&caller(),wire).unwrap();
                let mysql = plan_read_in(Dialect::MySql,&facts,&request,&caller(),wire).unwrap();
                if count <= 50 {
                    assert!(!pg.sql.contains("right(left(json_build_object"), "{shape}/{count}: {}", pg.sql);
                } else {
                    assert!(pg.sql.contains("right(left(json_build_object"), "{shape}/{count}: {}", pg.sql);
                }
                assert!(!mysql.sql.contains("right(left(json_build_object"), "{shape}/{count}: {}", mysql.sql);
                assert!(mysql.sql.contains("JSON_OBJECT("), "{shape}/{count}: {}", mysql.sql);
            }
        }
    }
}

/// Independent baseline/candidate receipt: every previously valid narrow PG
/// plan and every MySQL plan must remain byte-identical after normalizing
/// the disposable schema name, including parameter and output metadata.
#[test]
fn existing_narrow_and_mysql_plan_compatibility_receipt() {
    let schema = schema();
    let facts = definition();
    let fields = fields();
    let mut plans = Vec::new();
    for shape in ["root","one","many","window"] {
        for count in [49,50,51,60] {
            for wire in [IdWire::SafeNumber,IdWire::DecimalString] {
                for dialect in [Dialect::Postgres,Dialect::MySql] {
                    if dialect == Dialect::Postgres && count > 50 {
                        continue;
                    }
                    let request = request(shape,&fields[..count - usize::from(shape == "window")]);
                    let plan = plan_read_in(dialect,&facts,&request,&caller(),wire).unwrap();
                    plans.push(json!({"shape":shape,"count":count,"wire":format!("{wire:?}"),"dialect":format!("{dialect:?}"),
                        "sql":plan.sql.replace(&schema,"aip_wide_projection_fixture"),"params":plan.params,
                        "type":plan.output_type,"cost":plan.cost,"deadline":plan.deadline_ms,"deps":plan.deps,"nullDenied":plan.null_is_denied}));
                }
            }
        }
    }
    assert_eq!(plans.len(),48);
    println!("WIDE_PROJECTION_COMPATIBILITY_SHA256={}",digest(&json!(plans)));
}

#[tokio::test]
async fn pg_ordinary_wide_projections_keep_typed_values_and_exact_ordered_json_text() {
    let facts = definition();
    let schema = schema();
    let mut db = connect_with_url(DB).await.unwrap();
    for stmt in sqlgen::create_ddl_in(&schema,&facts).unwrap() {
        db.batch_execute(&stmt).await.unwrap_or_else(|error| panic!("{stmt}: {error}"));
    }
    let metric_columns = (0..54).map(|i|format!("metric{i:02}")).collect::<Vec<_>>().join(",");
    let metrics = |row: i64| (0..54).map(|i|(row*100+i).to_string()).collect::<Vec<_>>().join(",");
    let first = metrics(1);
    let second = metrics(2);
    db.batch_execute(&format!(r#"
        INSERT INTO {schema}.cabinet(id) VALUES (1),(2);
        INSERT INTO {schema}.instrument(id,cabinet_id,label,details,amount,memo,enabled,{metric_columns}) VALUES
        (11,1,'도자기 {{유리}}','{{"z":[1.2300,{{"inside":null}}],"a":"눈"}}',7.50,NULL,true,{first}),
        (12,1,'wood {{grain}}','{{"list":[true,false,{{}}],"empty":{{}}}}',NULL,E'line\nend',true,{second});
        INSERT INTO {schema}.snapshot(id,instrument_id) VALUES (21,11),(22,NULL)
    "#)).await.unwrap();

    let fields = fields();
    let mut failures = Vec::new();
    for wire in [IdWire::SafeNumber,IdWire::DecimalString] {
        for shape in ["root","one","many","window"] {
            for count in [49,50,51,60] {
                let selected = &fields[..count - usize::from(shape == "window")];
                let plan = plan_read_with_wire(&facts,&request(shape,selected),&caller(),wire).unwrap();
                let raw = match execute(&mut db,&plan).await {
                    Ok(rows) => rows,
                    Err(error) => {
                        failures.push(format!("{wire:?}/{shape}/{count}: {} {}",error.code,error.msg));
                        continue;
                    }
                };
                let values = encode_rows(raw,&plan.output_type,wire).unwrap();
                assert_eq!(values,expected(shape,selected,wire),"{wire:?}/{shape}/{count}");
                if shape == "root" && count > 50 {
                    // Compare the exact native JSON text against two independently
                    // executed narrow projections. This catches order, nested JSON
                    // normalization and numeric spelling changes, not merely Value equality.
                    let left = plan_read_with_wire(&facts,&request(shape,&fields[..50]),&caller(),wire).unwrap();
                    let right = plan_read_with_wire(&facts,&request(shape,&fields[50..count]),&caller(),wire).unwrap();
                    let left = raw_rows(&db,&left).await;
                    let right = raw_rows(&db,&right).await;
                    let whole = raw_rows(&db,&plan).await;
                    for ((a,b),actual) in left.iter().zip(&right).zip(&whole) {
                        let expected = format!("{{{}, {}}}",&a[1..a.len()-1],&b[1..b.len()-1]);
                        assert_eq!(actual,&expected,"{wire:?}/{count}: JSON text differs from narrow constructors");
                    }
                }
            }
        }
    }
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    assert!(failures.is_empty(),"ordinary wide native projections failed:\n{}",failures.join("\n"));
}
