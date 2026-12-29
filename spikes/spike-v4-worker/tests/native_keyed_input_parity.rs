//! The declared-operation dry run and actual native keyed binding must agree.
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, plan::{plan_native_keyed_operation, Caller}};
use spike_v4_worker::validate_operation;
use serde_json::{json, Value};

const SPEC: &str = r#"
actor principal
resource Instrument { fields { id: Id; ready: Bool } }
resource Sensor { fields { id: Uuid; ready: Bool } }
predicate instrumentReady(target: Instrument) = target.ready
predicate sensorReady(target: Sensor) = target.ready
operation read inspectInstrument {
  input { instrumentId: Instrument.Id }
  output { available: Bool }
  allow instrumentReady(this)
  effect none
  deadline 2s
  native keyed Instrument {
    key instrumentId = id
    predicate available = instrumentReady
  }
}
operation read inspectSensor {
  input { sensorId: Sensor.Id }
  output { available: Bool }
  allow sensorReady(this)
  effect none
  deadline 2s
  native keyed Sensor {
    key sensorId = id
    predicate available = sensorReady
  }
}
operation read workerInstrument {
  input { instrumentId: Instrument.Id }
  output { available: Bool }
  allow actor != null
  effect none
  deadline 2s
  implementation "inspection.instrument"
}
"#;

fn facts() -> Value {
    load_str(SPEC, Form::A).expect("neutral keyed operation definition").execution
}

fn caller() -> Caller {
    Caller { actor_id: Some(7), now: "2026-12-29T00:00:00Z".into() }
}

#[test]
fn native_numeric_id_input_matches_actual_binding_without_narrowing_ordinary_legacy_worker() {
    let facts = facts();
    let caller = caller();
    let cases = [
        (IdWire::Legacy, json!("41"), Some("41"), None, None),
        (IdWire::Legacy, json!("000000000000000001"), Some("000000000000000001"), None, None),
        (IdWire::Legacy, json!("0000000000000000001"), None, Some("WIRE.BAD_VALUE"), None),
        (IdWire::Legacy, json!("9223372036854775807"), None, Some("WIRE.BAD_VALUE"), None),
        (IdWire::Legacy, json!("9999999999999999999999"), None, Some("WIRE.BAD_VALUE"), None),
        (IdWire::Legacy, json!(""), None, Some("WIRE.BAD_VALUE"), Some("WIRE.BAD_VALUE")),
        (IdWire::Legacy, json!("-1"), None, Some("WIRE.BAD_VALUE"), Some("WIRE.BAD_VALUE")),
        (IdWire::SafeNumber, json!(0), Some("0"), None, None),
        (IdWire::SafeNumber, json!(9007199254740991i64), Some("9007199254740991"), None, None),
        (IdWire::SafeNumber, json!(9007199254740992i64), None, Some("WIRE.ID_OUT_OF_RANGE"), Some("WIRE.ID_OUT_OF_RANGE")),
        (IdWire::SafeNumber, json!("41"), None, Some("WIRE.BAD_VALUE"), Some("WIRE.BAD_VALUE")),
        (IdWire::DecimalString, json!("0"), Some("0"), None, None),
        (IdWire::DecimalString, json!("9223372036854775807"), Some("9223372036854775807"), None, None),
        (IdWire::DecimalString, json!("9223372036854775808"), None, Some("WIRE.BAD_VALUE"), Some("WIRE.BAD_VALUE")),
        (IdWire::DecimalString, json!("01"), None, Some("WIRE.BAD_VALUE"), Some("WIRE.BAD_VALUE")),
        (IdWire::DecimalString, json!(41), None, Some("WIRE.BAD_VALUE"), Some("WIRE.BAD_VALUE")),
    ];
    let mut mismatches = Vec::new();
    for (wire, raw, bound, expected_native, expected_worker) in cases {
        let input = json!({"instrumentId":raw});
        let plan = plan_native_keyed_operation(&facts, "inspectInstrument", &input, &caller, wire);
        if let Some(bound) = bound {
            assert_eq!(plan.as_ref().unwrap().params, vec![Some(bound.to_string())], "{wire:?}");
        }
        assert_eq!(plan.err().map(|e| e.code), expected_native, "existing actual planner {wire:?}: {input}");
        let checked = validate_operation(&facts, "inspectInstrument", &input, wire).err().map(|e| e.code);
        if checked != expected_native {
            mismatches.push((wire, input.clone(), expected_native, checked));
        }
        assert_eq!(validate_operation(&facts, "workerInstrument", &input, wire).err().map(|e| e.code),
            expected_worker, "ordinary worker wire domain must remain unchanged {wire:?}: {input}");
    }
    // The underlying legacy read binder historically accepts a numeric key,
    // but the native operation route has always required the worker record
    // gate first. Keep this existing distinction, not a new acceptance.
    let input = json!({"instrumentId":41});
    assert!(plan_native_keyed_operation(&facts, "inspectInstrument", &input, &caller, IdWire::Legacy).is_ok());
    for name in ["inspectInstrument", "workerInstrument"] {
        assert_eq!(validate_operation(&facts, name, &input, IdWire::Legacy).unwrap_err().code, "WIRE.BAD_VALUE");
    }
    assert!(mismatches.is_empty(), "native input false greens: {mismatches:?}");
}

#[test]
fn native_uuid_and_record_shape_controls_preserve_existing_wire_rules() {
    let facts = facts();
    let caller = caller();
    let uuid = "01234567-89ab-cdef-0123-456789abcdef";
    for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
        let valid = json!({"sensorId":uuid});
        let plan = plan_native_keyed_operation(&facts, "inspectSensor", &valid, &caller, wire).unwrap();
        assert_eq!(plan.params, vec![Some(uuid.into())]);
        assert!(validate_operation(&facts, "inspectSensor", &valid, wire).is_ok());
        for input in [
            json!({"sensorId":uuid.to_uppercase()}),
            json!({"sensorId":"0123456789abcdef0123456789abcdef"}),
            json!({"sensorId":1}),
            json!({"sensorId":null}),
            json!({}),
            json!({"sensorId":uuid,"extra":true}),
            json!([uuid]),
        ] {
            let planner = plan_native_keyed_operation(&facts, "inspectSensor", &input, &caller, wire).err().expect("invalid native input").code;
            let validator = validate_operation(&facts, "inspectSensor", &input, wire).unwrap_err().code;
            assert_eq!(planner, "WIRE.BAD_VALUE", "{wire:?}: {input}");
            assert_eq!(validator, planner, "{wire:?}: {input}");
        }
    }
}
