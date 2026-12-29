//! Managed workflow admission must agree with the compiler's existing structural domain.
use spike_v1_fixture::{Form, digest, load_str};
use aip_execution::workflow::{Kind, Spec};
use serde_json::{Value, json};

const TEXT: &str = r#"
actor principal
operation job sample {
  input { sensor: Text }
  output { reading: Int }
  allow actor != null
  effect none
  deadline 30s
  implementation "calibration.sample"
}
operation job summarize {
  input { readings: List(Int,8) }
  output { total: Int }
  allow actor != null
  effect none
  deadline 30s
  implementation "calibration.summarize"
}
operation job calibration {
  input { sensors: List(Text,8) }
  output { total: Int; approved: Bool }
  allow actor != null
  effect none
  workflow {
    expire 1 hours
    failure collect
    step sample {
      each input.sensors as sensor max 2
      operation sample
      with { sensor: sensor }
    }
    step summarize {
      after sample
      operation summarize
      with { readings: sample.reading }
    }
    step verify {
      after summarize
      wait confirm timeout 1 hours
      payload { approved: Bool }
      allow actor != null
    }
    result { total: summarize.total; approved: verify.approved }
  }
}
"#;

const HOST: &str = r#"{"actor":"principal","resources":{},"operations":{
  "sample":{"kind":"job","input":{"sensor":"Text"},"output":{"reading":"Int"},"allow":"actor != null","effect":"none","deadline":"30s","implementation":"calibration.sample"},
  "summarize":{"kind":"job","input":{"readings":"List(Int,8)"},"output":{"total":"Int"},"allow":"actor != null","effect":"none","deadline":"30s","implementation":"calibration.summarize"},
  "calibration":{"kind":"job","input":{"sensors":"List(Text,8)"},"output":{"total":"Int","approved":"Bool"},"allow":"actor != null","effect":"none","workflow":{
    "expire":"1 hours","failure":"collect","steps":{
      "sample":{"each":{"over":"input.sensors","as":"sensor","max":2},"operation":"sample","with":{"sensor":"sensor"}},
      "summarize":{"after":["sample"],"operation":"summarize","with":{"readings":"sample.reading"}},
      "verify":{"after":["summarize"],"wait":{"signal":"confirm","timeout":"1 hours"},"payload":{"approved":"Bool"},"allow":"actor != null"}
    },"result":{"total":"summarize.total","approved":"verify.approved"}
  }}
}}"#;

fn compile(source: &str, form: Form) -> Value {
    load_str(source, form)
        .unwrap_or_else(|errors| panic!("{form:?}: {errors:?}"))
        .execution
}

fn calibration() -> Value {
    compile(TEXT, Form::A)["operations"]["calibration"].clone()
}

#[test]
fn every_authoring_surface_accepts_the_same_managed_workflow() {
    let sources = [
        (Form::A, TEXT.to_string()),
        (
            Form::ETs,
            format!("import {{ aip }} from '@aip/define'; export default aip`{TEXT}`;"),
        ),
        (
            Form::EPy,
            format!("from aip.define import aip\nSPEC = aip(\"\"\"{TEXT}\"\"\")"),
        ),
        (
            Form::HTs,
            format!("import {{ define }} from '@aip/define'; export const spec = define({HOST});"),
        ),
        (
            Form::HPy,
            format!("from aip.define import define\nSPEC = define({HOST})"),
        ),
    ];
    let facts = compile(TEXT, Form::A);
    let expected =
        Spec::from_facts(&facts["operations"]["calibration"]).expect("valid compiled facts");
    assert_eq!(expected.steps.len(), 3);
    assert!(!expected.fail_fast);
    assert!(
        matches!(&expected.steps[0].kind, Kind::Job { each: Some(each), .. } if each.bound == 8 && each.max == 2)
    );
    assert!(
        matches!(&expected.steps[2].kind, Kind::Wait { signal, timeout_ms } if signal == "confirm" && *timeout_ms == expected.expire_ms)
    );
    for (form, source) in sources {
        let actual = compile(&source, form);
        assert_eq!(digest(&actual), digest(&facts), "{form:?}");
        assert_eq!(
            Spec::from_facts(&actual["operations"]["calibration"]).as_ref(),
            Some(&expected),
            "{form:?}"
        );
    }
}

#[test]
fn optional_null_and_legacy_wait_shape_remain_compatible() {
    let mut operation = calibration();
    let expected = Spec::from_facts(&operation).unwrap();
    operation["workflow"]["futureMetadata"] = json!({"ignored":true});
    let steps = operation["workflow"]["steps"].as_array_mut().unwrap();
    steps[0]["wait"] = Value::Null;
    steps[1]["each"] = Value::Null;
    steps[1]["ignoredMetadata"] = json!("ignored");
    steps[2]["operation"] = Value::Null;
    steps[2]["each"] = Value::Null;
    // Historical manually assembled/store fixtures may omit signer/payload
    // metadata not read by this runtime Spec parser.
    steps[2].as_object_mut().unwrap().remove("signal");
    steps[2].as_object_mut().unwrap().remove("payload");
    assert_eq!(Spec::from_facts(&operation), Some(expected));
}

#[test]
fn malformed_graphs_and_step_kinds_are_refused_before_planning() {
    let original = calibration();
    let patch = |index: usize, key: &str, value: Value| {
        let mut operation = original.clone();
        operation["workflow"]["steps"][index][key] = value;
        operation
    };
    let mut missing = original.clone();
    missing["workflow"]["steps"][0]
        .as_object_mut()
        .unwrap()
        .remove("operation");
    let mut repeated_wait = original.clone();
    let mut later = repeated_wait["workflow"]["steps"][2].clone();
    later["name"] = json!("anotherVerification");
    repeated_wait["workflow"]["steps"]
        .as_array_mut()
        .unwrap()
        .push(later);
    let cases = [
        ("duplicate step", patch(1, "name", json!("sample"))),
        ("empty step", patch(1, "name", json!(""))),
        ("reserved step", patch(1, "name", json!("input"))),
        ("oversized name", patch(1, "name", json!("x".repeat(65)))),
        (
            "forward dependency",
            patch(0, "after", json!(["summarize"])),
        ),
        ("self dependency", patch(1, "after", json!(["summarize"]))),
        ("unknown dependency", patch(1, "after", json!(["missing"]))),
        (
            "repeated dependency",
            patch(1, "after", json!(["sample", "sample"])),
        ),
        (
            "both kinds",
            patch(0, "wait", json!({"signal":"other","timeoutMs":1000})),
        ),
        ("empty operation", patch(0, "operation", json!(""))),
        ("missing kind", missing),
        (
            "invalid operation plus wait",
            patch(2, "operation", json!(1)),
        ),
        (
            "wait each",
            patch(2, "each", original["workflow"]["steps"][0]["each"].clone()),
        ),
        (
            "empty signal",
            patch(2, "wait", json!({"signal":"","timeoutMs":1000})),
        ),
        (
            "excessive wait",
            patch(2, "wait", json!({"signal":"confirm","timeoutMs":3600001})),
        ),
        ("repeated signal", repeated_wait),
    ];
    let accepted: Vec<_> = cases
        .iter()
        .filter_map(|(label, operation)| Spec::from_facts(operation).is_some().then_some(label))
        .collect();
    assert!(
        accepted.is_empty(),
        "malformed compiled facts unexpectedly admitted: {accepted:?}"
    );
}

fn bounded_source(count: usize, fanout: bool) -> String {
    let (input, output, result) = if fanout {
        (
            "sensors: List(Text,64)",
            "readings: List(Int,64)",
            "readings: s0.reading",
        )
    } else {
        ("sensor: Text", "reading: Int", "reading: s0.reading")
    };
    let mut source = format!(
        "actor principal\noperation job sample {{ input {{ sensor: Text }} output {{ reading: Int }} allow actor != null effect none deadline 30s implementation \"calibration.sample\" }}\n\
         operation job batch {{ input {{ {input} }} output {{ {output} }} allow actor != null effect none workflow {{\n"
    );
    for i in 0..count {
        let each = if fanout {
            format!("each input.sensors as item{i} max 16;")
        } else {
            String::new()
        };
        let argument = if fanout {
            format!("item{i}")
        } else {
            "input.sensor".into()
        };
        source.push_str(&format!(
            "step s{i} {{ {each} operation sample; with {{ sensor: {argument} }} }}\n"
        ));
    }
    source.push_str(&format!("result {{ {result} }} }} }}"));
    source
}

#[test]
fn runtime_admits_exact_compiler_step_and_instance_boundaries() {
    let static_facts = compile(&bounded_source(32, false), Form::A);
    let fan_facts = compile(&bounded_source(4, true), Form::A);
    assert_eq!(
        Spec::from_facts(&static_facts["operations"]["batch"])
            .unwrap()
            .steps
            .len(),
        32
    );
    let fan = Spec::from_facts(&fan_facts["operations"]["batch"]).unwrap();
    assert_eq!(fan.steps.len(), 4);
    assert_eq!(
        fan.steps
            .iter()
            .map(|step| match &step.kind {
                Kind::Job {
                    each: Some(each), ..
                } => each.bound,
                _ => 1,
            })
            .sum::<usize>(),
        256
    );

    for invalid in [bounded_source(33, false), bounded_source(5, true)] {
        let errors = load_str(&invalid, Form::A)
            .err()
            .expect("compiler rejects excessive graph");
        assert!(
            errors.iter().any(|d| d.code == "DEF.BAD_BUDGET"),
            "{errors:?}"
        );
    }
    let mut too_many_steps = static_facts["operations"]["batch"].clone();
    let mut extra = too_many_steps["workflow"]["steps"][0].clone();
    extra["name"] = json!("s32");
    too_many_steps["workflow"]["steps"]
        .as_array_mut()
        .unwrap()
        .push(extra);
    let mut too_many_instances = fan_facts["operations"]["batch"].clone();
    let mut extra = too_many_instances["workflow"]["steps"][0].clone();
    extra["name"] = json!("extra");
    extra.as_object_mut().unwrap().remove("each");
    extra["with"] = json!({"sensor":{"literal":"x"}});
    too_many_instances["workflow"]["steps"]
        .as_array_mut()
        .unwrap()
        .push(extra);
    let accepted = [
        ("33 steps", too_many_steps),
        ("257 instances", too_many_instances),
    ]
    .into_iter()
    .filter_map(|(label, operation)| Spec::from_facts(&operation).is_some().then_some(label))
    .collect::<Vec<_>>();
    assert!(
        accepted.is_empty(),
        "runtime accepted compiler-impossible graph sizes: {accepted:?}"
    );
}
