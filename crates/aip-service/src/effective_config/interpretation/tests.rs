use super::*;
use crate::{Config, parse_configuration};
use std::collections::BTreeSet;

// ----------------------------------------------------------------------------------------------------------------
// Discovery: the set of every key serde accepts, found from `deny_unknown_fields` errors alone.

#[derive(Clone)]
enum Step {
    Key(String),
    Elem,
    Tag(String),
}

fn base() -> Value {
    json!({"schema":"aip_interpretation","auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}})
}

/// `leaf` placed at `steps` inside the smallest valid document: a tag becomes the `kind` of the object it closes.
fn document(steps: &[Step], leaf: Value) -> Value {
    let mut value = leaf;
    for step in steps.iter().rev() {
        value = match step {
            Step::Key(key) => {
                let mut map = Map::new();
                map.insert(key.clone(), value);
                Value::Object(map)
            }
            Step::Elem => Value::Array(vec![value]),
            Step::Tag(kind) => {
                let mut map = value.as_object().cloned().unwrap_or_default();
                map.insert("kind".into(), json!(kind));
                Value::Object(map)
            }
        };
    }
    let mut document = base();
    if let Value::Object(map) = value {
        document.as_object_mut().unwrap().extend(map);
    }
    document
}

fn error_of(document: &Value) -> Option<String> {
    serde_json::from_str::<Config>(&document.to_string()).err().map(|error| error.to_string())
}

/// The backticked names after "expected" in a serde message.
fn expected(message: &str) -> Vec<String> {
    let tail = message.split("expected").nth(1).unwrap_or("");
    tail.split(" at line").next().unwrap_or("").split('`').skip(1).step_by(2).map(str::to_owned).collect()
}

fn path_of(steps: &[Step]) -> String {
    let mut path = String::new();
    for step in steps {
        match step {
            Step::Key(key) => {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(key);
            }
            Step::Elem => path.push_str("[]"),
            Step::Tag(kind) => path.push_str(&format!("<{kind}>")),
        }
    }
    path
}

fn with(steps: &[Step], more: Step) -> Vec<Step> {
    let mut next = steps.to_vec();
    next.push(more);
    next
}

fn unknown_field(message: &str) -> bool {
    message.starts_with("unknown field")
}

/// Keys, list elements and variants below `steps`. Returns `(paths, undiscoverable)`: containers that serde cannot open
/// (an untagged enum) are reported so the registry may pin them by hand, and so the pin is checked for rot.
fn discover(steps: &[Step], found: &mut BTreeSet<String>, undiscoverable: &mut BTreeSet<String>) {
    let bogus = json!({"zz":1});
    let message = error_of(&document(steps, bogus.clone())).unwrap_or_default();
    if unknown_field(&message) {
        for key in expected(&message) {
            let child = with(steps, Step::Key(key));
            found.insert(path_of(&child));
            descend(&child, found, undiscoverable);
        }
    } else if message.contains("missing field `kind`") {
        let probe = with(steps, Step::Tag("zz".into()));
        let variants = expected(&error_of(&document(&probe, json!({}))).unwrap_or_default());
        assert!(!variants.is_empty(), "tagged object without listed variants at {}", path_of(steps));
        for variant in variants {
            let tagged = with(steps, Step::Tag(variant));
            found.insert(path_of(&tagged));
            let message = error_of(&document(&tagged, bogus.clone())).unwrap_or_default();
            for key in expected(&message).into_iter().filter(|key| key != "kind") {
                let child = with(&tagged, Step::Key(key));
                found.insert(path_of(&child));
                descend(&child, found, undiscoverable);
            }
        }
    }
}

fn descend(steps: &[Step], found: &mut BTreeSet<String>, undiscoverable: &mut BTreeSet<String>) {
    assert!(steps.len() < 16, "configuration nests deeper than expected");
    let message = error_of(&document(steps, json!({"zz":1}))).unwrap_or_default();
    if unknown_field(&message) || message.contains("missing field `kind`") {
        discover(steps, found, undiscoverable);
    } else if message.contains("expected a sequence") {
        let element = with(steps, Step::Elem);
        let message = error_of(&document(&element, json!({"zz":1}))).unwrap_or_default();
        if unknown_field(&message) || message.contains("missing field `kind`") {
            found.insert(path_of(&element));
            discover(&element, found, undiscoverable);
        } else if message.contains("untagged") {
            undiscoverable.insert(path_of(&element));
        }
    }
}

fn discovered() -> (BTreeSet<String>, BTreeSet<String>) {
    let (mut found, mut undiscoverable) = (BTreeSet::new(), BTreeSet::new());
    discover(&[], &mut found, &mut undiscoverable);
    (found, undiscoverable)
}

fn steps_of(key: &str) -> Vec<Step> {
    segments(key)
        .into_iter()
        .map(|segment| match segment {
            Seg::Key(name) => Step::Key(name.to_owned()),
            Seg::Elem => Step::Elem,
            Seg::Tag(kind) => Step::Tag(kind.to_owned()),
        })
        .collect()
}

// ----------------------------------------------------------------------------------------------------------------
// Completeness

#[test]
fn registry_entries_are_well_formed() {
    let mut seen = BTreeSet::new();
    for entry in ENTRIES {
        assert!(seen.insert(entry.key), "duplicate entry {}", entry.key);
        if let Some(container) = parent(entry.key) {
            assert!(super::entry(container).is_some(), "{} has no entry for its container {container}", entry.key);
        }
        let mut names = BTreeSet::new();
        for name in entry.keys {
            assert!(names.insert(bare(name)), "{}: {name} repeated", entry.key);
            assert!(!seen.contains(format!("{}.{}", entry.key, bare(name)).as_str()), "{}: {name} has its own entry too", entry.key);
        }
        if let Floor::SafeDefault(relax, _) = entry.floor {
            // Only a key that can be set to the relaxing value carries a relaxing floor.
            assert!(
                relax != Relax::Null || entry.null == NullRule::DisablesDefault,
                "{}: a null relaxation needs NullRule::DisablesDefault",
                entry.key
            );
        }
        if entry.null == NullRule::DisablesDefault {
            assert!(matches!(entry.floor, Floor::SafeDefault(Relax::Null, _)), "{}: a null that disables must be reported as a floor", entry.key);
        }
    }
}

/// The registry has an entry (or a frozen name) for every key the serde structs accept, and nothing else: a new config
/// field fails here until it is given its interpretation.
#[test]
fn completeness() {
    let (found, undiscoverable) = discovered();
    assert!(found.len() > 400, "discovery found only {} keys; the probe broke", found.len());
    for path in &found {
        if super::entry(path).is_some() {
            continue;
        }
        let container = parent(path).unwrap_or_else(|| panic!("top-level key `{path}` is not in the interpretation registry"));
        let name = path.strip_prefix(container).and_then(|rest| rest.strip_prefix('.')).unwrap_or("");
        let listed = super::entry(container).is_some_and(|entry| entry.keys.iter().any(|key| bare(key) == name));
        assert!(listed, "config key `{path}` is not in the interpretation registry (add an Entry, or its name to `keys` of `{container}`)");
    }
    for entry in ENTRIES {
        if undiscoverable.contains(entry.key) || undiscoverable.iter().any(|pinned| entry.key.starts_with(pinned.as_str())) {
            continue;
        }
        assert!(found.contains(entry.key), "registry entry `{}` matches no config key (removed or renamed?)", entry.key);
        let actual: BTreeSet<&str> = found
            .iter()
            .filter(|path| parent(path) == Some(entry.key) && path.starts_with(&format!("{}.", entry.key)))
            .map(|path| &path[entry.key.len() + 1..])
            .filter(|name| super::entry(&format!("{}.{name}", entry.key)).is_none())
            .collect();
        let frozen: BTreeSet<&str> = entry.keys.iter().map(|name| bare(name)).collect();
        assert_eq!(frozen, actual, "frozen key names of `{}` differ from the keys serde accepts", entry.key);
    }
    // Pinned-by-hand containers must still be opaque to serde; otherwise the pin should become real entries.
    assert_eq!(undiscoverable, BTreeSet::from(["job_policies[]".to_owned()]));
}

// ----------------------------------------------------------------------------------------------------------------
// The registry says what serde does

/// A `null` the parser took fails immediately at the key; a null it accepts leaves at most missing-field errors of the
/// minimal document. Enum-valued keys refuse it with "expected value", so the text of the refusal is not matched.
fn null_refused(message: &Option<String>) -> bool {
    message.as_deref().is_some_and(|text| !text.starts_with("missing field"))
}

#[test]
fn documented_behaviour_matches_serde() {
    assert!(parse_configuration(&base().to_string()).is_ok(), "the minimal document must parse");
    let mut checked = 0;
    for entry in ENTRIES {
        if entry.omitted == Omitted::NotApplicable {
            // A list element is never null; a `<variant>` row has no value of its own.
            if entry.key.ends_with("[]") {
                let message = error_of(&document(&steps_of(entry.key), Value::Null));
                assert!(null_refused(&message), "{}: {message:?}", entry.key);
                assert_eq!(entry.null, NullRule::Refused);
                checked += 1;
            }
            continue;
        }
        if entry.omitted == Omitted::Required && !entry.key.contains('.') {
            let mut without = base();
            without.as_object_mut().unwrap().remove(entry.key);
            assert!(
                error_of(&without).is_some_and(|m| m.contains(&format!("missing field `{}`", entry.key))),
                "{} is documented as required",
                entry.key
            );
            continue;
        }
        let steps = steps_of(entry.key);
        let message = error_of(&document(&steps, Value::Null));
        assert_eq!(null_refused(&message), entry.null == NullRule::Refused, "null of `{}` ({message:?})", entry.key);
        checked += 1;
        if entry.kind == Kind::Scalar && entry.omitted != Omitted::Required && !entry.key.contains(['[', '<']) {
            // An explicitly given value of the right kind is not refused as a type error: spot-check via the default text.
            if let Omitted::Default(text) = entry.omitted
                && let Ok(value) = serde_json::from_str::<Value>(text)
            {
                let message = error_of(&document(&steps, value));
                assert!(
                    message.as_deref().is_none_or(|text| !text.starts_with("invalid type")),
                    "default of `{}` does not parse: {message:?}",
                    entry.key
                );
            }
        }
    }
    assert!(checked > 150, "only {checked} entries were behaviour-checked");
}

fn required_keys(entry: &Entry) -> BTreeSet<&'static str> {
    let prefix = format!("{}.", entry.key);
    let named = entry.keys.iter().filter(|name| name.contains('!')).map(|name| bare(name));
    let own = ENTRIES
        .iter()
        .filter(|child| parent(child.key) == Some(entry.key) && child.omitted == Omitted::Required)
        .filter_map(|child| child.key.strip_prefix(prefix.as_str()));
    named.chain(own).collect()
}

/// Frozen names carry `?` (null accepted) and `!` (required); both are checked against the parser.
#[test]
fn frozen_names_match_serde() {
    let mut checked = 0;
    let mut problems = Vec::new();
    for entry in ENTRIES.iter().filter(|entry| !entry.keys.is_empty()) {
        if entry.key == "job_policies[]" {
            continue;
        }
        let container = steps_of(entry.key);
        for name in entry.keys {
            let mut steps = container.clone();
            steps.push(Step::Key(bare(name).to_owned()));
            let message = error_of(&document(&steps, Value::Null));
            if null_refused(&message) == name.ends_with('?') {
                problems.push(format!("null of `{}.{name}` ({message:?})", entry.key));
            }
            checked += 1;
        }
        // The first missing field of an empty object must be a key the registry calls required, for this object or for
        // one of the objects around it (serde reports the outer object's missing keys once the inner one parsed).
        let required = required_keys(entry);
        let mut allowed = required.clone();
        let mut outer = parent(entry.key);
        while let Some(key) = outer {
            allowed.extend(super::entry(key).map(required_keys).unwrap_or_default());
            outer = parent(key);
        }
        let message = error_of(&document(&container, json!({})));
        let missing = message.as_deref().and_then(|text| text.strip_prefix("missing field `")).and_then(|rest| rest.split('`').next());
        match missing {
            Some(field) if !allowed.contains(field) => {
                problems.push(format!("`{}` is missing `{field}` when empty, which the registry does not mark required", entry.key))
            }
            Some(_) => {}
            None if !required.is_empty() && message.is_none() => {
                problems.push(format!("`{}` has required keys {required:?} yet an empty object parsed", entry.key))
            }
            None => {}
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
    assert!(checked > 200, "only {checked} frozen names checked");
}

/// The bounds column is what the runtime builder enforces, for the keys whose builder this crate can run.
#[test]
fn bounds_match_the_runtime() {
    let build = |section: &str, key: &str, value: u64, companions: Value| {
        let mut document = base();
        let mut object = companions.as_object().cloned().unwrap_or_default();
        let mut inner = object.remove(section).and_then(|value| value.as_object().cloned()).unwrap_or_default();
        inner.insert(key.to_owned(), json!(value));
        object.insert(section.to_owned(), Value::Object(inner));
        document.as_object_mut().unwrap().extend(object);
        let config = parse_configuration(&document.to_string()).ok()?;
        crate::infrastructure::build(&config).ok().map(|_| ())
    };
    let mut verified = 0;
    for entry in ENTRIES {
        let Bounds::Range(min, max) = entry.bounds else { continue };
        let Some((section, key)) = entry.key.split_once('.') else { continue };
        if !["db_pool", "limits", "realtime", "retention", "rate_limit"].contains(&section) {
            continue;
        }
        // Companion values the runtime relates to the key under test.
        let companions = match entry.key {
            "realtime.max_connections" => json!({"limits":{"connections":1024}}),
            "limits.connections" => json!({"realtime":{"max_connections":1}}),
            "limits.jobs" => json!({}),
            _ => json!({}),
        };
        assert!(build(section, key, min, companions.clone()).is_some(), "{} = {min} must be accepted", entry.key);
        assert!(build(section, key, max, companions.clone()).is_some(), "{} = {max} must be accepted", entry.key);
        assert!(build(section, key, max + 1, companions.clone()).is_none(), "{} = {} must be refused", entry.key, max + 1);
        if min > 0 {
            assert!(build(section, key, min - 1, companions).is_none(), "{} = {} must be refused", entry.key, min - 1);
        }
        verified += 1;
    }
    assert!(verified >= 15, "only {verified} bounds were verified against the runtime");
}

// ----------------------------------------------------------------------------------------------------------------
// The report

fn interpretation(extra: Value) -> Value {
    let mut document = base();
    document.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    report(&document.to_string())
}

#[test]
fn rate_limit_null_is_allowed_and_reported_as_a_disabled_safe_default() {
    let off = interpretation(json!({"rate_limit":null}));
    assert_eq!(off["keys"]["rate_limit"]["given"], "null");
    assert_eq!(off["keys"]["rate_limit"]["valueSource"], "override");
    assert_eq!(off["keys"]["rate_limit"]["null"], "disables-default");
    assert_eq!(off["keys"]["rate_limit"]["safetyDefaultDisabled"], true);
    assert_eq!(
        off["safetyDefaultsDisabled"],
        json!([{"key":"rate_limit","at":"rate_limit","how":"explicit-null","status":"safe default disabled","meaning":"요청 속도 제한(limiter)이 꺼짐"}])
    );
    // The runtime still turns the limiter off: the law documents behaviour, it does not change it.
    let mut document = base();
    document["rate_limit"] = Value::Null;
    assert!(parse_configuration(&document.to_string()).unwrap().rate_limit.is_none());

    for extra in [json!({}), json!({"rate_limit":{}}), json!({"rate_limit":{"limit":1200}})] {
        let on = interpretation(extra);
        assert_eq!(on["safetyDefaultsDisabled"], json!([]));
        assert!(on["keys"]["rate_limit"].get("safetyDefaultDisabled").is_none());
    }
    assert_eq!(interpretation(json!({}))["keys"]["rate_limit"]["valueSource"], "default");
    assert_eq!(interpretation(json!({}))["keys"]["rate_limit"]["default"], "{\"limit\":600,\"window_ms\":60000}");
}

#[test]
fn inconsistent_null_semantics_are_documented_as_they_behave() {
    let report = interpretation(json!({"rate_limit":null,"socketio":null,"limits":null,"job_pools":null,"retention":{"events_days":null}}));
    let keys = &report["keys"];
    assert_eq!(keys["rate_limit"]["null"], "disables-default");
    for key in ["socketio", "limits", "job_pools", "retention.events_days"] {
        assert_eq!(keys[key]["null"], "same-as-omitted", "{key}");
        assert_eq!(keys[key]["given"], "null", "{key}");
    }
    assert_eq!(keys["db_pool"]["null"], "refused");
    assert_eq!(keys["developer_diagnostics"]["null"], "refused");
    // No other key switches a protection off by null or by omission of the protection.
    let only: Vec<&str> = ENTRIES.iter().filter(|entry| entry.null == NullRule::DisablesDefault).map(|entry| entry.key).collect();
    assert_eq!(only, ["rate_limit"]);
    assert_eq!(report["safetyDefaultsDisabled"].as_array().unwrap().len(), 1);
}

#[test]
fn explicit_values_that_switch_off_a_safe_default_are_reported_with_their_location() {
    let report = interpretation(json!({
        "developer_diagnostics": true,
        "auth": {"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"},
                 "provisioning":{"require_email_verified":false}},
        "credentials": {"cookie_secure": false},
        "workers": {"directory":"x","language":"node","integrations":[{"name":"a"},{"name":"b","allow_loopback":true,"allow_private_networks":true}],
                    "outbound_webhooks":[{"name":"c","allow_loopback":true}]},
        "broker": {"providers":[{"kind":"kafka","name":"k","bootstrap_servers":[],"security":{"kind":"plaintext","allow_insecure_transport":true}},
                                {"kind":"rabbit_mq","name":"r","uri_env":"E","allow_private_networks":true}]},
    }));
    let at: BTreeSet<&str> = report["safetyDefaultsDisabled"].as_array().unwrap().iter().map(|item| item["at"].as_str().unwrap()).collect();
    assert_eq!(
        at,
        BTreeSet::from([
            "developer_diagnostics",
            "auth.provisioning.require_email_verified",
            "credentials.cookie_secure",
            "workers.integrations[1].allow_loopback",
            "workers.integrations[1].allow_private_networks",
            "workers.outbound_webhooks[0].allow_loopback",
            "broker.providers[0].security.allow_insecure_transport",
            "broker.providers[1].allow_private_networks",
        ])
    );
    assert_eq!(report["keys"]["developer_diagnostics"]["safetyDefaultDisabled"], true);
    assert_eq!(report["keys"]["credentials.cookie_secure"]["safetyDefaultDisabled"], true);
}

#[test]
fn accounts_section_is_interpreted_and_its_safety_flags_are_reported() {
    let relaxed = interpretation(json!({"accounts":{
        "actor":"User","signing_key_file":"k.pem","kid":"k","signup":"open",
        "session":{"cookie":{"secure":false,"insecure_loopback_test":true,"same_site":"None"}},
        "api_keys":{"enabled":true},
    }}));
    let at: BTreeSet<&str> = relaxed["safetyDefaultsDisabled"].as_array().unwrap().iter().map(|item| item["at"].as_str().unwrap()).collect();
    assert_eq!(
        at,
        BTreeSet::from([
            "accounts.session.cookie.secure",
            "accounts.session.cookie.insecure_loopback_test",
            "accounts.session.cookie.same_site",
            "accounts.api_keys.enabled",
        ])
    );
    // Open signup is a product choice, not a downgrade.
    assert_eq!(relaxed["keys"]["accounts.signup"]["given"], "value");
    assert!(relaxed["keys"]["accounts.signup"].get("safetyDefaultDisabled").is_none());
    assert_eq!(relaxed["keys"]["accounts"]["null"], "same-as-omitted");
    let safe = interpretation(json!({"accounts":{"actor":"User","signing_key_file":"k.pem","kid":"k","session":{"cookie":{"same_site":"Strict"}}}}));
    assert_eq!(safe["safetyDefaultsDisabled"], json!([]));
    assert!(!safe.to_string().contains("k.pem"));
    // Server-session cookie mode is an explicit choice of one key, not a downgrade: nothing is reported as a disabled safe default.
    let cookie = interpretation(json!({"accounts":{"actor":"User","session":{"mode":"cookie"}}}));
    assert_eq!(cookie["keys"]["accounts.session.mode"]["given"], "value");
    assert_eq!(cookie["keys"]["accounts.session.mode"]["valueSource"], "override");
    assert_eq!(cookie["safetyDefaultsDisabled"], json!([]));
}

#[test]
fn keys_report_value_source_and_only_written_nested_keys() {
    let report = interpretation(json!({"db_pool":{"max_size":8},"limits":{"workers":7}}));
    let keys = report["keys"].as_object().unwrap();
    assert_eq!(keys["db_pool.max_size"]["valueSource"], "override");
    assert_eq!(keys["db_pool.max_size"]["given"], "value");
    assert_eq!(keys["limits.workers"]["given"], "value");
    assert!(!keys.contains_key("db_pool.idle_timeout_ms"), "an omitted nested key is already in `fields` with source default");
    assert_eq!(keys["db_pool"]["merge"], "per-key");
    assert_eq!(keys["allowed_origins"]["merge"], "replace");
    assert_eq!(keys["schema"]["omitted"], "required");
    assert_eq!(keys["socketio"]["given"], "omitted");
    assert_eq!(keys["socketio"]["valueSource"], "default");
    assert_eq!(report["derived"]["job_slots"], json!({"valueSource":"derived","inputs":["limits.jobs","job_pools"]}));
    for (name, _) in DERIVED {
        assert!(["realtime_slots", "job_slots", "job_pool_count", "job_pool_mode"].contains(name));
    }
}

#[test]
fn report_copies_key_names_and_fixed_labels_only() {
    let marker = "private-sentinel";
    let report = interpretation(json!({
        "database_url_env": "PRIVATE_DSN",
        "allowed_origins": ["https://private-sentinel.example"],
        "job_pools": {"private_sentinel": 1},
        "workers": {"directory": marker, "language": "node", "environment": {"PRIVATE_ENV": marker},
                    "integrations": [{"name": marker, "url": "https://private-sentinel.example", "allow_loopback": true}]},
        "credentials": {"kid": marker, "signing_key_file": marker},
    }));
    let shown = report.to_string();
    for forbidden in [marker, "PRIVATE_DSN", "PRIVATE_ENV", "private_sentinel", "private-sentinel.example"] {
        assert!(!shown.contains(forbidden), "{forbidden}");
    }
    assert_eq!(report["keys"]["database_url_env"]["given"], "value");
    assert!(report["keys"]["database_url_env"].get("value").is_none());
    assert_eq!(report["safetyDefaultsDisabled"][0]["at"], "workers.integrations[0].allow_loopback");
}

#[test]
fn unreadable_documents_report_unavailable_instead_of_failing() {
    assert_eq!(report("{"), json!({"schema":"aip-config-interpretation/1","status":"unavailable"}));
}

// ----------------------------------------------------------------------------------------------------------------
// Wiring and documentation

#[test]
fn effective_config_load_adds_interpretation_without_touching_existing_output() {
    struct Temp(std::path::PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = Temp(std::env::temp_dir().join(format!("aip-interpretation-{}", uuid::Uuid::new_v4())));
    std::fs::create_dir(&dir.0).unwrap();
    let path = dir.0.join("service.json");
    let mut document = base();
    document["rate_limit"] = Value::Null;
    std::fs::write(&path, document.to_string()).unwrap();
    let (_, effective) = super::super::load(&path).unwrap();
    assert_eq!(effective["schema"], "aip-effective-config/1");
    assert_eq!(effective["fields"]["rate_limit.enabled"], json!({"value":false,"source":"explicit-null"}));
    assert_eq!(effective["sections"]["rate_limit"], json!({"source":"explicit-null"}));
    assert_eq!(effective["interpretation"]["schema"], "aip-config-interpretation/1");
    assert_eq!(effective["interpretation"]["safetyDefaultsDisabled"][0]["key"], "rate_limit");
    // `config-diff` reads only its own sections, so the new object never changes a diff.
    let second = dir.0.join("second.json");
    let mut next = base();
    next["rate_limit"] = json!({"limit": 1200});
    std::fs::write(&second, next.to_string()).unwrap();
    let diff = super::super::diff(&path, &second).unwrap();
    assert!(!diff.to_string().contains("interpretation"));
}

const DOC: &str = include_str!("../../../../../product/CONFIG-INTERPRETATION.md");
const BEGIN: &str = "<!-- BEGIN GENERATED: config-interpretation-table -->";
const END: &str = "<!-- END GENERATED: config-interpretation-table -->";

/// `AIP_BLESS_CONFIG_LAW=1 cargo test -p aip-service --lib documentation_matches_registry` rewrites the generated block.
#[test]
fn documentation_matches_registry() {
    let start = DOC.find(BEGIN).expect("begin marker") + BEGIN.len();
    let end = DOC.find(END).expect("end marker");
    let wanted = format!("\n{}", markdown_table());
    if std::env::var("AIP_BLESS_CONFIG_LAW").is_ok_and(|value| value == "1") && DOC[start..end] != wanted {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../product/CONFIG-INTERPRETATION.md");
        std::fs::write(path, format!("{}{wanted}{}", &DOC[..start], &DOC[end..])).unwrap();
        return;
    }
    assert_eq!(&DOC[start..end], wanted, "product/CONFIG-INTERPRETATION.md is stale; regenerate with AIP_BLESS_CONFIG_LAW=1");
}
