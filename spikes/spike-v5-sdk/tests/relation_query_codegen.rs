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
