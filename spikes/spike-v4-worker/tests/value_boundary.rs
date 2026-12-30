use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::connect_with_url;
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::plan::Caller;
use spike_v4_worker::{invoke, invoke_with_wire, Isolation, Lang, Worker};

const A: &str = include_str!("../../spike-v1-fixture/fixture/recruitment.aip");
const NOW: &str = "2026-10-04T00:00:00Z";
const OLD_STATS: &str = "  extension read stats {\n    input { clubId: Club.Id }\n    output { approvedApplicants: Int }\n    access Apply.approvedCount\n    effect none\n    deadline 2s\n    implementation \"recruitment.stats\"\n  }";

fn facts(input_ty: &str, output_ty: &str, implementation: &str) -> Value {
    let replacement = format!(
        "  extension read stats {{\n    input {{ clubId: Club.Id; value: {input_ty} }}\n    output {{ value: {output_ty} }}\n    access Apply.approvedCount\n    effect none\n    deadline 2s\n    implementation \"{implementation}\"\n  }}"
    );
    assert_eq!(A.matches(OLD_STATS).count(), 1, "fixture stats extension changed");
    load_str(&A.replacen(OLD_STATS, &replacement, 1), Form::A).unwrap_or_else(|e| panic!("invalid generated V1 fixture: {e:?}")).execution
}

#[derive(Clone)]
enum Expected {
    Value(Value),
    Code(&'static str),
}

struct Case {
    name: &'static str,
    facts: Value,
    value: Value,
    expected: Expected,
}

fn case(name: &'static str, input_ty: &str, output_ty: &str, implementation: &str, value: Value, expected: Expected) -> Case {
    Case { name, facts: facts(input_ty, output_ty, implementation), value, expected }
}

fn cases() -> Vec<Case> {
    let mut cases = vec![
        case("Text 입력 NUL 거부", "Text", "Text", "values.echo", json!("left\u{0000}right"), Expected::Code("WIRE.BAD_VALUE")),
        case("Url 입력 NUL 거부", "Url", "Url", "values.echo", json!("left\u{0000}right"), Expected::Code("WIRE.BAD_VALUE")),
        case("Text를 잘못된 Time 출력으로 반환", "Text", "Time", "values.echo", json!("2026-02-29T12:34:56Z"), Expected::Code("WIRE.OUTPUT_INVALID")),
        case("Text 출력 NUL 거부", "Text", "Text", "values.nul", json!("ordinary"), Expected::Code("WIRE.OUTPUT_INVALID")),
        case("Url 출력 NUL 거부", "Url", "Url", "values.nul", json!("https://example.test/path"), Expected::Code("WIRE.OUTPUT_INVALID")),
        case("nullable null 왕복", "Text?", "Text?", "values.echo", Value::Null, Expected::Value(json!({"value": null}))),
    ];

    for invalid in ["2026-02-29T12:34:56Z", "2024-02-29T25:00:00Z", "2024-02-29T12:34:56+25:00", "2024-02-29T12:34:56"] {
        cases.push(case("불가능한 Time 입력 거부", "Time", "Time", "values.echo", json!(invalid), Expected::Code("WIRE.BAD_VALUE")));
    }

    for valid in ["2024-02-29T12:34:56Z", "2024-02-29t12:34:56.123456+05:30", "2024-02-29T12:34:56z"] {
        cases.push(case("유효 Time 원문 보존", "Time", "Time", "values.echo", json!(valid), Expected::Value(json!({"value": valid}))));
    }
    cases
}

fn isolation() -> Isolation {
    #[cfg(target_os = "macos")]
    {
        Isolation::MacNetDeny
    }
    #[cfg(not(target_os = "macos"))]
    {
        Isolation::None
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn official_invoke_enforces_scalar_value_boundaries_for_node_and_python() {
    let cases = cases();
    // No schema or data is needed: echo implementations never call ctx. The client is only
    // required by the public invoke API and uses the local test database explicitly.
    let mut db = connect_with_url(aip_test_support::test_database_url!()).await.expect("local PostgreSQL connection");
    let ext_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/extensions");
    let caller = Caller { actor_id: None, now: NOW.into() };
    let mut failures = Vec::new();
    let mut table = Vec::new();

    for lang in [Lang::Node, Lang::Python] {
        let mut worker = Worker::start_with(lang, ext_dir, isolation()).await;
        for c in &cases {
            let input = json!({ "clubId": "10", "value": c.value });
            let result = invoke(&mut db, &mut worker, &c.facts, "Recruitment.stats", &input, &caller).await;
            let (actual, passed) = match (&c.expected, result) {
                (Expected::Value(want), Ok(got)) => (format!("OK {got}"), got == *want),
                (Expected::Code(want), Err(got)) => (got.code.to_string(), got.code == *want),
                (Expected::Value(_), Err(got)) => (got.code.to_string(), false),
                (Expected::Code(_), Ok(got)) => (format!("OK {got}"), false),
            };
            table.push(format!("{lang:?} | {} | {actual}", c.name));
            if !passed {
                failures.push(format!(
                    "{lang:?} {}: 기대 {:?}, 실제 {actual}",
                    c.name,
                    match &c.expected {
                        Expected::Value(v) => format!("OK {v}"),
                        Expected::Code(code) => (*code).to_string(),
                    }
                ));
            }
        }
        worker.stop().await;
    }

    eprintln!("{}", table.join("\n"));
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn official_invoke_round_trips_structured_values_on_every_id_wire() {
    const RECORD: &str = "Record(detail:Record(active:Bool,scores:List(Int,2)),name:Text?,note?:Text)";
    const RECORD_EXTRA: &str = "Record(detail:Record(active:Bool,scores:List(Int,2)),name:Text?,note?:Text,extra:Bool)";
    let record = json!({"detail":{"active":true,"scores":[-9007199254740991i64,9007199254740991i64]},"name":null});
    let list = json!([format!("{}a", "가".repeat(1365)), "😀"]);
    let cases = [
        case("list boundary", "List(Text,2)", "List(Text,2)", "values.echo", list.clone(), Expected::Value(json!({"value":list}))),
        case("nullable list", "List(Text,2)?", "List(Text,2)?", "values.echo", Value::Null, Expected::Value(json!({"value":null}))),
        case("oversize list input", "List(Int,2)", "List(Int,2)", "values.echo", json!([1, 2, 3]), Expected::Code("WIRE.BAD_VALUE")),
        case("oversize list output", "List(Int,3)", "List(Int,2)", "values.echo", json!([1, 2, 3]), Expected::Code("WIRE.OUTPUT_INVALID")),
        case("record boundary", RECORD, RECORD, "values.echo", record.clone(), Expected::Value(json!({"value":record}))),
        case("missing nullable key", RECORD, RECORD, "values.echo", json!({"detail":{"active":true,"scores":[]}}), Expected::Code("WIRE.BAD_VALUE")),
        case(
            "unexpected output key",
            RECORD_EXTRA,
            RECORD,
            "values.echo",
            json!({"detail":{"active":true,"scores":[]},"name":null,"extra":true}),
            Expected::Code("WIRE.OUTPUT_INVALID"),
        ),
        case("exact i64 max", "Int64", "Int64", "values.echo", json!("9223372036854775807"), Expected::Value(json!({"value":"9223372036854775807"}))),
        case(
            "exact i64 min",
            "Int64",
            "Int64",
            "values.echo",
            json!("-9223372036854775808"),
            Expected::Value(json!({"value":"-9223372036854775808"})),
        ),
        case("i64 overflow", "Int64", "Int64", "values.echo", json!("9223372036854775808"), Expected::Code("WIRE.BAD_VALUE")),
        case("noncanonical output", "Text", "Int64", "values.echo", json!("01"), Expected::Code("WIRE.OUTPUT_INVALID")),
        case("float round trip", "Float", "Float", "values.echo", json!(0.125), Expected::Value(json!({"value":0.125}))),
        case("invalid float output", "Text", "Float", "values.echo", json!("NaN"), Expected::Code("WIRE.OUTPUT_INVALID")),
    ];
    let mut db = connect_with_url(aip_test_support::test_database_url!()).await.expect("local PostgreSQL connection");
    let ext_dir = concat!(env!("CARGO_MANIFEST_DIR"), "/extensions");
    let caller = Caller { actor_id: None, now: NOW.into() };
    let mut failures = Vec::new();
    for lang in [Lang::Node, Lang::Python] {
        let mut worker = Worker::start_with(lang, ext_dir, isolation()).await;
        for (wire, club_id) in [(IdWire::Legacy, json!("10")), (IdWire::DecimalString, json!("10")), (IdWire::SafeNumber, json!(10))] {
            for c in &cases {
                let input = json!({"clubId":club_id,"value":c.value});
                let result = invoke_with_wire(&mut db, &mut worker, &c.facts, "Recruitment.stats", &input, &caller, wire).await;
                let passed = match (&c.expected, &result) {
                    (Expected::Value(want), Ok(got)) => want == got,
                    (Expected::Code(want), Err(got)) => *want == got.code,
                    _ => false,
                };
                if !passed {
                    failures.push(format!("{lang:?} {wire:?} {}: {result:?}", c.name));
                }
            }
        }
        worker.stop().await;
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
