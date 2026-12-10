use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::{contract_fingerprint_with_all_extensions, contract_ts_with_all_extensions};

const SOURCE: &str = "
actor principal
resource Category {
  fields { id: Id; title: Text; rank: Int }
  rows read when true
  expose read { select title, rank }
}
resource Sale {
  fields { id: Id; category: Category? }
  rows read when true
  expose read {
    select id
    traverse category { select title, rank }
    sort id
    budget { rows 20; depth 2; deadline 2s; cost 200 }
  }
}
";

#[test]
fn relation_filters_and_sorts_are_read_only_generated_contracts() {
    let source = SOURCE.replace("sort id", "relationFilter category.title.eq, category.rank.gte; relationSort category.rank; sort id");
    let old = load_str(SOURCE, Form::A).unwrap().execution;
    let facts = load_str(&source, Form::A).unwrap().execution;
    let wire = IdWire::DecimalString;
    let ts = contract_ts_with_all_extensions(&facts, wire);
    assert!(ts.contains(r#""category.title": string;"#), "{ts}");
    assert!(ts.contains(r#""category.rank": number;"#), "{ts}");
    assert!(ts.contains(r#"filter: "category.rank.gte" | "category.title.eq";"#), "{ts}");
    assert!(ts.contains(r#"sort: "id" | "category.rank";"#), "{ts}");
    assert_eq!(facts["resources"]["Sale"]["exposeRead"]["filter"], serde_json::json!([]));
    assert_ne!(contract_fingerprint_with_all_extensions(&old, wire), contract_fingerprint_with_all_extensions(&facts, wire));
}

#[test]
fn nested_depth_is_advertised_only_for_eligible_roots() {
    let definition = "
actor principal
resource Region {
  fields { id: Id; name: Text }
  rows read when true
  expose read { select id, name }
}
resource Category {
  fields { id: Id; region: Region }
  rows read when true
  expose read { select id, region; traverse region { select id, name } }
}
resource Sale {
  fields { id: Id; category: Category }
  rows read when true
  expose read {
    select id
    traverse category { select id, region }
    sort id
    budget { rows 10; depth 4; deadline 2s; cost 200 }
  }
}
";
    let facts = load_str(definition, Form::A).unwrap().execution;
    let wire = IdWire::DecimalString;
    let ts = contract_ts_with_all_extensions(&facts, wire);
    assert!(ts.contains("traverseDepth: 4;"), "{ts}");
    assert!(ts.contains(r#""traverseDepth":4"#), "{ts}");

    let shallow = load_str(&definition.replace("depth 4", "depth 2"), Form::A).unwrap().execution;
    assert!(!contract_ts_with_all_extensions(&shallow, wire).contains("traverseDepth"));
    let excluded = definition.replace("traverse category { select id, region }", "traverse category { select id }");
    let excluded = load_str(&excluded, Form::A).unwrap().execution;
    assert!(!contract_ts_with_all_extensions(&excluded, wire).contains("traverseDepth"));
    assert_ne!(contract_fingerprint_with_all_extensions(&facts, wire), contract_fingerprint_with_all_extensions(&shallow, wire));
}

#[test]
fn full_text_is_an_explicit_generated_read_filter() {
    let source = SOURCE
        .replace("fields { id: Id; category: Category? }", "fields { id: Id; category: Category?; body: Text }")
        .replace("select id\n    traverse", "select id, body\n    filter body.fullText\n    traverse");
    let facts = load_str(&source, Form::A).unwrap().execution;
    let wire = IdWire::DecimalString;
    let ts = contract_ts_with_all_extensions(&facts, wire);
    assert!(ts.contains(r#"filter: "body.fullText";"#), "{ts}");
    assert!(ts.contains("body: string;"), "{ts}");
    let old = load_str(&source.replace("body.fullText", "body.eq"), Form::A).unwrap().execution;
    assert_ne!(contract_fingerprint_with_all_extensions(&facts, wire), contract_fingerprint_with_all_extensions(&old, wire));
}

#[test]
fn relation_cursor_fields_are_separate_nullable_input_contracts() {
    let source = SOURCE
        .replace("sort id", "relationSort category.rank; sort id")
        .replace("cost 200", "cost 200; cursor; nullableCursor");
    let facts = load_str(&source, Form::A).unwrap().execution;
    let ts = contract_ts_with_all_extensions(&facts, IdWire::DecimalString);
    assert!(ts.contains("relationCursorFields: {"), "{ts}");
    assert!(ts.contains(r#""category.rank": number | null;"#), "{ts}");
    assert!(load_str(&source.replace("; nullableCursor", ""), Form::A).is_err());
}
