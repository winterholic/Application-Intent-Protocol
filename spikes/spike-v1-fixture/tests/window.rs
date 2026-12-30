//! DATA-14: declared window projections. Facts are identical in all five authoring forms and the checker fails closed.
use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};

const TEXT: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Trade {
  fields { id: Id; owner: Member; market: Text; symbol: Text; day: Date; volume: Int; price: Decimal(10,2)?; secret: Text }
  rows read when owner = actor
  field secret read when actor != null
  expose read {
    select id, market, symbol, day, volume, price, secret
    sort id
    window top = rank partition market order volume desc
    window dense = denseRank partition market order volume desc
    window pos = rowNumber partition market order volume desc, day
    window run = sum volume partition symbol order day rows unbounded preceding
    window avg3 = avg price partition symbol order day rows 2 preceding
    budget { rows 50; depth 1; deadline 2s; cost 5000; windowRows 1000 }
  }
}
"#;

fn definition() -> Value {
    json!({
        "actor": "Member",
        "resources": {
            "Member": {"fields": {"id": "Id"}},
            "Trade": {
                "fields": {"id": "Id", "owner": "Member", "market": "Text", "symbol": "Text", "day": "Date", "volume": "Int", "price": "Decimal(10,2)?", "secret": "Text"},
                "rows": "owner = actor",
                "fieldRead": {"secret": "actor != null"},
                "read": {
                    "select": ["id", "market", "symbol", "day", "volume", "price", "secret"],
                    "sort": ["id"],
                    "window": {
                        "top": "rank partition market order volume desc",
                        "dense": "denseRank partition market order volume desc",
                        "pos": "rowNumber partition market order volume desc, day",
                        "run": "sum volume partition symbol order day rows unbounded preceding",
                        "avg3": "avg price partition symbol order day rows 2 preceding"
                    },
                    "budget": {"rows": 50, "depth": 1, "deadline": "2s", "cost": 5000, "windowRows": 1000}
                }
            }
        }
    })
}

fn object_source(form: Form) -> String {
    let data = serde_json::to_string(&definition()).expect("JSON definition");
    match form {
        Form::HTs => format!("import {{ define }} from '@aip/define';\nexport const spec = define({data});"),
        _ => format!("from aip.define import define\nSPEC = define({})", data.replace(":true", ":True").replace(":false", ":False")),
    }
}

fn errors(text: &str) -> Vec<String> {
    match load_str(text, Form::A) {
        Ok(_) => vec![],
        Err(errors) => errors.iter().map(|e| format!("{}: {}", e.code, e.msg)).collect(),
    }
}

fn with_window(line: &str) -> String {
    TEXT.replace("    window top = rank partition market order volume desc\n", &format!("    {line}\n"))
}

#[test]
fn window_declarations_produce_identical_facts_in_all_five_forms() {
    let expected = load_str(TEXT, Form::A).expect("text definition").execution;
    let windows = &expected["resources"]["Trade"]["exposeRead"]["windows"];
    assert_eq!(windows["top"], json!({"fn":"rank","field":null,"partition":["market"],"order":[{"field":"volume","desc":true}],"frame":null}));
    assert_eq!(windows["pos"]["order"], json!([{"field":"volume","desc":true},{"field":"day","desc":false}]));
    assert_eq!(windows["run"]["frame"], json!({"kind":"rows","preceding":null}));
    assert_eq!(windows["avg3"]["frame"], json!({"kind":"rows","preceding":2}));
    assert_eq!(windows["avg3"]["field"], "price");
    assert_eq!(expected["resources"]["Trade"]["exposeRead"]["budget"]["windowRows"], 1000);
    for form in [Form::ETs, Form::EPy, Form::HTs, Form::HPy] {
        let actual = match form {
            Form::ETs => load_str(&format!("import {{ aip }} from '@aip/define';\nexport default aip`{TEXT}`;"), form).expect("TS block").execution,
            Form::EPy => load_str(&format!("from aip.define import aip\nSPEC = aip('''{TEXT}''')"), form).expect("Python block").execution,
            _ => load_str(&object_source(form), form).unwrap_or_else(|e| panic!("{form:?}: {e:?}")).execution,
        };
        assert_eq!(actual, expected, "{form:?}");
        assert_eq!(digest(&actual), digest(&expected));
    }
}

#[test]
fn definitions_without_windows_keep_their_facts() {
    let plain = TEXT.lines().filter(|line| !line.trim_start().starts_with("window ")).collect::<Vec<_>>().join("\n").replace("; windowRows 1000", "");
    let facts = load_str(&plain, Form::A).expect("plain definition").execution;
    assert!(facts["resources"]["Trade"]["exposeRead"].get("windows").is_none());
    assert!(facts["resources"]["Trade"]["exposeRead"]["budget"].get("windowRows").is_none());
}

#[test]
fn the_checker_refuses_unbounded_or_leaking_windows() {
    let cases: Vec<(String, &str)> = vec![
        (TEXT.replace("; windowRows 1000", ""), "windowRows"),
        (TEXT.replace("windowRows 1000", "windowRows 5000"), "cost"),
        (TEXT.replace("windowRows 1000", "windowRows 100001").replace("cost 5000", "cost 900000"), "100000"),
        (TEXT.replace("windowRows 1000", "windowRows 0"), "windowRows"),
        (with_window("window top = rank partition market"), "order"),
        (with_window("window top = rank partition market order secret"), "secret"),
        (with_window("window top = rank partition secret order volume"), "secret"),
        (with_window("window top = sum secret partition market order day rows 1 preceding"), "secret"),
        (with_window("window top = rank partition owner order volume"), "owner"),
        (with_window("window top = rank partition market order volume rows 2 preceding"), "frame"),
        (with_window("window top = sum volume partition market order day"), "frame"),
        (with_window("window top = sum volume partition market order day rows 0 preceding"), "frame"),
        (with_window("window top = sum volume partition market order day rows 1001 preceding"), "frame"),
        (with_window("window top = sum market partition market order day rows 1 preceding"), "market"),
        (with_window("window top = median volume partition market order day"), "median"),
        (with_window("window top = rank partition missing order volume"), "missing"),
        (with_window("window top = rank partition market order volume\n    window top = rank partition market order volume"), "중복"),
        (with_window("window id = rank partition market order volume"), "id"),
        (with_window("window top = rank partition market, market order volume"), "중복"),
        (TEXT.replace("budget { rows 50; depth 1; deadline 2s; cost 5000; windowRows 1000 }", ""), "budget"),
    ];
    for (text, needle) in cases {
        let found = errors(&text);
        assert!(!found.is_empty() && found.iter().any(|e| e.contains(needle)), "expected a refusal mentioning `{needle}`: {found:?}\n{text}");
    }
    assert!(errors(TEXT).is_empty(), "{:?}", errors(TEXT));
    assert!(errors(&TEXT.replace("windowRows 1000", "windowRows 4999")).is_empty());
}

#[test]
fn windowrows_without_window_is_refused() {
    let plain = TEXT.lines().filter(|line| !line.trim_start().starts_with("window ")).collect::<Vec<_>>().join("\n");
    assert!(errors(&plain).iter().any(|e| e.contains("windowRows")), "{:?}", errors(&plain));
}
