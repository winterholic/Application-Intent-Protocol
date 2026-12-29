use aip_definition::value_domain::{extension_value_validity, list_type, record_key, record_type};
use serde_json::{json, Value};

fn record(fields: Value) -> String {
    format!("Record<{}>", fields)
}

fn valid(ty: &str, value: Value, expected: bool) {
    assert_eq!(extension_value_validity(ty, &value), Some(expected), "{ty}");
}

#[test]
fn extension_dispatch_does_not_capture_storage_scalars_or_nullable_policy() {
    for ty in ["Text", "Int", "Time", "Json", "Id<Item>", "Ref<Item>", "Int64?", "Float?", "List", "Record"] {
        assert_eq!(extension_value_validity(ty, &Value::Null), None, "{ty}");
    }
    for ty in ["List<Invalid,1>", "Record<[]>", "List<Text,1>?"] {
        valid(ty, json!(null), false);
    }
}

#[test]
fn int64_and_float_retain_distinct_exact_and_approximate_domains() {
    for s in ["0", "-1", "9223372036854775807", "-9223372036854775808"] {
        valid("Int64", json!(s), true);
        valid("Float", json!(s), false);
    }
    for s in ["", "-0", "+1", "01", "9223372036854775808", "-9223372036854775809", "1.0", "1e3", " 1"] {
        valid("Int64", json!(s), false);
    }
    for n in [json!(0), json!(9007199254740992i64), json!(1.5), json!(-1.2e300)] {
        valid("Float", n.clone(), true);
        valid("Int64", n, false);
    }
    for v in [json!(null), json!(true), json!([]), json!({})] {
        valid("Float", v.clone(), false);
        valid("Int64", v, false);
    }
}

#[test]
fn list_and_record_share_primitive_boundaries_without_rewriting_values() {
    let text_good = ["a".repeat(4096), "😀".repeat(1024), String::new()];
    let text_bad = ["a".repeat(4097), "😀".repeat(1025), "a\0b".to_string()];
    for (kind, values) in [
        ("Text", text_good.into_iter().map(|s| (json!(s), true)).chain(text_bad.into_iter().map(|s| (json!(s), false))).collect::<Vec<_>>()),
        ("Int", vec![(json!(-9007199254740991i64),true), (json!(9007199254740991i64),true), (json!(-9007199254740992i64),false), (json!(9007199254740992i64),false), (json!(1.5),false)]),
        ("Bool", vec![(json!(false),true), (json!(true),true), (json!(0),false), (json!("false"),false)]),
    ] {
        let list = format!("List<{kind},2>");
        let rec = record(json!([["value", false, kind]]));
        for (v, expected) in values.into_iter().chain([(json!(null),false),(json!({}),false),(json!([]),false)]) {
            let raw = json!([v.clone()]);
            let object = json!({"value": v});
            let before = (raw.clone(), object.clone());
            valid(&list, raw.clone(), expected);
            valid(&rec, object.clone(), expected);
            assert_eq!((raw,object),before);
        }
    }
}

#[test]
fn bounded_collection_descriptors_and_nested_presence_are_preserved() {
    for desc in ["List<Text,0>", "List<Int,65>", "List<Bool,01>", "List<Bool, 1>", "List<Date,1>"] {
        assert_eq!(list_type(desc), None, "{desc}");
        valid(desc, json!([]), false);
    }
    assert_eq!(list_type("List<Text,64>"), Some(("Text", 64)));
    valid("List<Bool,64>", json!(vec![true;64]), true);
    valid("List<Bool,64>", json!(vec![true;65]), false);
    valid("List<Bool,64>", json!([]), true);
    let nested = record(json!([["name", false, "Text?"]]));
    let descriptor = record(json!([["child", true, nested], ["items", false, "List<Bool,8>"], ["note", false, "Text?"]]));
    valid(&descriptor, json!({"items":[], "note":null}), true);
    valid(&descriptor, json!({"child":{"name":null}, "items":[false], "note":"x"}), true);
    for v in [
        json!({"items":[]}), json!({"child":null,"items":[],"note":null}), json!({"child":{},"items":[],"note":null}),
        json!({"items":[null],"note":null}), json!({"items":vec![true;9],"note":null}), json!({"extra":1,"items":[],"note":null}),
    ] {
        valid(&descriptor, v, false);
    }
    for key in ["", "0name", "bad-name", "__proto__", "constructor", "prototype"] {
        assert!(!record_key(key));
        assert!(record_type(&record(json!([[key,false,"Text"]]))).is_none());
    }
    for desc in [
        record(json!([])), record(json!([["b",false,"Text"],["a",false,"Text"]])),
        record(json!([["a",false,"Text"],["a",false,"Text"]])),
        record(json!([["values",false,"List<Bool,9>"]])),
        record(json!([["child",false,record(json!([["child",false,record(json!([["x",false,"Text"]]))]]))]])),
    ] {
        assert!(record_type(&desc).is_none(), "{desc}");
        valid(&desc, json!({}), false);
    }
}

#[test]
fn old_definition_descriptor_exports_are_identical_functions() {
    assert_eq!(aip_definition::sema::list_type("List<Text,1>"), list_type("List<Text,1>"));
    assert_eq!(aip_definition::sema::record_key("_name"), record_key("_name"));
    let ty = record(json!([["name",false,"Text"]]));
    let old: Vec<aip_definition::sema::RecordField> = aip_definition::sema::record_type(&ty).unwrap();
    assert_eq!(old, record_type(&ty).unwrap());
}
