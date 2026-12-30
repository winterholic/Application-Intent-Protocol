//! DATA-22: a definition cannot ask the server to cache query results. Caching is a client opt-in driven by the /read
//! reply (`deps`, `maxAgeMs`), so a `cache` declaration is an unknown block key in every authoring form.
use spike_v1_fixture::{load_str, Form};

const BASE: &str = "resource Member { fields { id: Id } } actor Member\nresource Doc { fields { id: Id; title: Text(1..20) } rows read when true\n  expose read { select id, title; sort id; budget { rows 10; depth 1; deadline 1s; cost 10 } } }";

#[test]
fn cache_declarations_are_refused_instead_of_ignored() {
    if let Err(errors) = load_str(BASE, Form::A) {
        panic!("{errors:?}");
    }
    for variant in [
        BASE.replace("sort id;", "sort id; cache 60s;"),
        BASE.replace("rows read when true", "rows read when true\n  cache { ttl 60s }"),
        BASE.replace("budget {", "cache 60; budget {"),
    ] {
        match load_str(&variant, Form::A) {
            Ok(_) => panic!("accepted a cache declaration: {variant}"),
            Err(errors) => assert!(!errors.is_empty(), "{variant}"),
        }
    }
}
