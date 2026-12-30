//! The registry of wire codes against the sources that can emit them: no code without an entry, no entry that
//! nothing emits, no code without the `WIRE.` area, and the generated document equals the registry.
use spike_v6_transport::wire_codes::{self, Retry};
use std::collections::BTreeSet;
use std::path::PathBuf;

/// Uppercase string literals of the read, write, worker and transport layers that are not wire codes.
const NOT_CODES: &[&str] = &[
    // Quarantine states of managed files (RT-05), not wire codes.
    "ACCEPTED",
    "REJECTED",
    "DESC",
    "HOME",
    "PATH",
    "PLAIN",
    "PRIVATE_VALUE",
    "PYTHONPATH",
    "ROLLBACK",
    "CARGO_MANIFEST_DIR",
    // Fixture values of the unit tests in src/job_spans.rs (a redaction canary and a span status name), not codes.
    "KEY_CANARY",
    "UNSETTLED",
    // The value `JSON` is the name of a MySQL column type that spike-v2-read/src/mysql_rows.rs puts into a
    // `WIRE.INTERNAL` message (`malformed("JSON")`). It is never a code.
    "JSON",
    // `EVAL_RO`, `EXISTS` and `PING` are Redis commands that spike-v4-worker/src/capability.rs sends to the store with
    // `redis::cmd(..)`. Only these three are listed: every other bare uppercase literal, including other Redis
    // commands, is still reported by `no_code_is_written_without_its_area`.
    "EVAL_RO",
    "EXISTS",
    "PING",
];
/// Job status values: a state of a job, not an error code, so they keep their bare names. `RETRY`, `PENDING` and
/// `RUNNING` are the attempt states that the job metrics and the OTLP span status mapping name.
const JOB_STATUSES: &[&str] = &["CANCELLED", "CANCEL_REQUESTED", "FAILED", "PENDING", "RETRY", "RUNNING", "SUCCEEDED"];

/// Formal Rust source owners of the product wire, including the durable
/// execution and service/adapter layers to which implementation was promoted.
// The third column retains the original broad bare-uppercase heuristic
// for the four wire-engine owners. The additional crates use both wire
// codes and intentionally unprefixed operator/SQL/domain codes; they enter
// the prefixed-code completeness/dead-entry scan, not that broad heuristic.
const WIRE_SOURCE_OWNERS: &[(&str, &str, bool)] = &[
    ("spike-v2-read", "engine/aip-read/src", true),
    ("spike-v3-write", "engine/aip-write/src", true),
    ("spike-v4-worker", "engine/aip-worker/src", true),
    ("spike-v6-transport", "engine/aip-transport/src", true),
    ("aip-execution", "crates/aip-execution/src", false),
    ("aip-migrate", "crates/aip-migrate/src", false),
    ("aip-service", "crates/aip-service/src", false),
    ("aip-auth", "crates/aip-auth/src", false),
];

fn rust_sources(dir: &std::path::Path, paths: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|error| panic!("source dir {}: {error}", dir.display())) {
        let entry = entry.expect("source entry");
        let path = entry.path();
        let kind = entry.file_type().expect("source type");
        if kind.is_dir() {
            rust_sources(&path, paths);
        } else if kind.is_file() {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            // Separate test modules name codes as data.
            if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
                paths.push(path);
            }
        }
    }
}

/// `(codes with the WIRE area, uppercase literals without an area)` from
/// the actual recursively scanned formal source paths, not compatibility wrappers.
fn scan() -> (BTreeSet<String>, BTreeSet<String>) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut found = BTreeSet::new();
    let mut bare = BTreeSet::new();
    for (layer, relative, check_bare) in WIRE_SOURCE_OWNERS {
        let owner = root.join(relative);
        let mut files = Vec::new();
        rust_sources(&owner, &mut files);
        assert!(!files.is_empty(), "no formal source files in {relative}");
        for path in files {
            let name = path.strip_prefix(&owner).expect("owner-relative source path").to_string_lossy().replace('\\', "/");
            // Do not count the registry's own explanatory strings as proof
            // that its codes appear in implementation source.
            if *layer == "spike-v6-transport" && matches!(name.as_str(), "wire_codes.rs" | "client_codes.rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).expect("source");
            let mut local_bare = BTreeSet::new();
            scan_source_literals(layer, &name, &text, &mut found, &mut local_bare);
            if *check_bare {
                bare.extend(local_bare);
            }
        }
    }
    (found, strays(bare))
}

/// Exempt only known non-code expressions in their actual source file, not the same literal elsewhere.
fn scan_source_literals(layer: &str, name: &str, text: &str, found: &mut BTreeSet<String>, bare: &mut BTreeSet<String>) {
    let text = match (layer, name) {
        ("spike-v2-read", "mysql_rows.rs") => {
            text.replace("malformed(\"UUID\")", "malformed(\"uuid\")").replace("json!(\"OPEN\")", "json!(\"open\")")
        }
        ("spike-v6-transport", "durable.rs") => text.replace(
            "matches!(state.as_str(), \"FAILED\" | \"PENDING\" | \"UNKNOWN\")",
            "matches!(state.as_str(), \"FAILED\" | \"PENDING\" | \"unknown\")",
        ),
        // Redis command names in the actual nested write-capability module,
        // not bare error codes (the same literal in reject() still fails).
        ("spike-v4-worker", "capability/write.rs") => {
            text.replace(r#"redis::cmd("EVAL")"#, r#"redis::cmd("eval")"#).replace(r#"redis::cmd("EXPIRE")"#, r#"redis::cmd("expire")"#)
        }
        // Exact application-code and redaction fixtures, never WIRE codes.
        ("spike-v6-transport", "lib.rs") => text
            .replace(r#"spike_v4_worker::write::tagged("NOT_READY""#, r#"spike_v4_worker::write::tagged("not_ready""#)
            .replace(r#"expected["appCode"] = json!("NOT_READY")"#, r#"expected["appCode"] = json!("not_ready")"#),
        ("spike-v2-read", "result_rows.rs") => text
            .replace(
                r#"["PRIVATE_MARKER", "{\"secret\":\"PRIVATE_MARKER\"", "[1,2,]"]"#,
                r#"["private_marker", "{\"secret\":\"private_marker\"", "[1,2,]"]"#,
            )
            .replace(r#"assert!(!error.msg.contains("PRIVATE_MARKER"))"#, r#"assert!(!error.msg.contains("private_marker"))"#),
        // These are exact test fixture expressions, not production error codes.
        ("spike-v6-transport", "trace.rs") => text
            .replace(r#""code":"PRIVATE_CANARY""#, r#""code":"private_canary""#)
            .replace(r#"t.line().contains("PRIVATE_CANARY")"#, r#"t.line().contains("private_canary")"#),
        ("spike-v6-transport", "relational_jobs.rs") => text
            .replace(r#"matches!(state, "PENDING" | "UNKNOWN")"#, r#"matches!(state, "PENDING" | "unknown")"#)
            .replace(r#"["PENDING", "UNKNOWN"]"#, r#"["PENDING", "unknown"]"#)
            .replace(r#"["UNKNOWN", "PENDING", "INVALID", "succeeded", "FAILED "]"#, r#"["unknown", "PENDING", "invalid", "succeeded", "FAILED "]"#)
            .replace(r#"["UNKNOWN", "PENDING", "INVALID"]"#, r#"["unknown", "PENDING", "invalid"]"#)
            .replace(r#"("UNKNOWN", None, true, true)"#, r#"("unknown", None, true, true)"#)
            .replace(r#"("INVALID", Some(json!({})), false, true)"#, r#"("invalid", Some(json!({})), false, true)"#)
            .replace(r#"("INVALID", None, true, true)"#, r#"("invalid", None, true, true)"#)
            .replace(
                r#"["WIRE.EFFECT_UNKNOWN", "WIRE.COMMIT_UNKNOWN", "WIRE.ADAPTER_UNAVAILABLE", "WIRE.OUTPUT_INVALID", "WIRE.FUTURE_ERROR"]"#,
                r#"["WIRE.EFFECT_UNKNOWN", "WIRE.COMMIT_UNKNOWN", "WIRE.ADAPTER_UNAVAILABLE", "WIRE.OUTPUT_INVALID", "future_error"]"#,
            ),
        // Account, consent and delivery states of the privacy tables are stored data, not error codes.
        ("spike-v6-transport", "privacy.rs") => {
            ["ACTIVE", "CLOSED", "DONE", "GIVE", "REFUSED", "RETAINED", "SENT", "SUSPENDED", "UNKNOWN", "WITHDRAW"]
                .iter()
                .fold(text.to_owned(), |t, state| t.replace(&format!("\"{state}\""), &format!("\"{}\"", state.to_lowercase())))
        }
        _ => text.to_owned(),
    };
    scan_literals(&text, found, bare);
}

/// Sorts the string literals of one source text into `WIRE.` codes and uppercase literals without an area.
fn scan_literals(text: &str, found: &mut BTreeSet<String>, bare: &mut BTreeSet<String>) {
    for literal in text.split('"').skip(1).step_by(2) {
        let code_like = |l: &str| {
            l.len() >= 4
                && l.starts_with(|c: char| c.is_ascii_uppercase())
                && l.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        };
        if literal.strip_prefix("WIRE.").is_some_and(code_like) {
            found.insert(literal.to_string());
        // methods and environment variables are not codes
        } else if code_like(literal)
            && !literal.starts_with("AIP_")
            && !["GET", "POST", "HEAD", "PUT", "PATCH", "DELETE", "NULL", "TRUE", "FALSE", "NONE", "OPTIONS"].contains(&literal)
        {
            bare.insert(literal.to_string());
        }
    }
}

/// The bare literals that are neither listed non-codes nor job statuses.
fn strays(mut bare: BTreeSet<String>) -> BTreeSet<String> {
    bare.retain(|c| !NOT_CODES.contains(&c.as_str()) && !JOB_STATUSES.contains(&c.as_str()));
    bare
}

fn emitted() -> BTreeSet<String> {
    scan().0
}

/// A code without its area would be the old scheme again (`WIRE.BAD_VALUE` instead of `WIRE.BAD_VALUE`).
#[test]
fn no_code_is_written_without_its_area() {
    let (_, bare) = scan();
    assert!(bare.is_empty(), "uppercase literals without the WIRE. area in the wire layers: {bare:?}");
}

#[test]
fn every_emitted_code_has_an_entry() {
    let found = emitted();
    assert!(found.len() > 60, "the scan found only {} codes; is it looking at the right files?", found.len());
    let registered: BTreeSet<String> = wire_codes::all().iter().map(|c| c.code.to_string()).collect();
    let missing: Vec<&String> = found.iter().filter(|c| !registered.contains(*c)).collect();
    assert!(missing.is_empty(), "codes in the sources without an entry in src/wire_codes.rs: {missing:?}");
}

#[test]
fn removing_an_entry_is_detected() {
    // negative control: the completeness check must fail when an entry is missing
    let found = emitted();
    let reduced: BTreeSet<String> = wire_codes::all().iter().filter(|c| c.code != "WIRE.COMMIT_UNKNOWN").map(|c| c.code.to_string()).collect();
    let missing: Vec<&String> = found.iter().filter(|c| !reduced.contains(*c)).collect();
    assert_eq!(missing, vec!["WIRE.COMMIT_UNKNOWN"]);
}

#[test]
fn no_entry_is_dead_and_every_entry_is_complete() {
    let found = emitted();
    let mut seen = BTreeSet::new();
    for c in wire_codes::all() {
        assert!(seen.insert(c.code), "{} is registered twice", c.code);
        assert!(found.contains(c.code), "{} is registered but nothing emits it", c.code);
        assert!(!c.explain.is_empty() && !c.fix.is_empty(), "{} needs an explanation and a fix", c.code);
        assert!(c.code.starts_with("WIRE."), "{} is not in the WIRE area", c.code);
    }
}

#[test]
fn the_retry_of_the_codes_that_decide_a_write_is_the_documented_one() {
    let retry = |code: &str| wire_codes::lookup(code).expect("registered").retry;
    // an unknown outcome is never retried blind; a refused request is not retried unchanged
    assert_eq!(retry("WIRE.COMMIT_UNKNOWN"), Retry::Check);
    assert_eq!(retry("WIRE.EFFECT_UNKNOWN"), Retry::Check);
    assert_eq!(retry("WIRE.IDEMPOTENCY_MISMATCH"), Retry::Never);
    assert_eq!(retry("WIRE.DB_UNAVAILABLE"), Retry::Later);
    assert_eq!(retry("WIRE.TOKEN_EXPIRED"), Retry::Reauthenticate);
    assert_eq!(retry("WIRE.BAD_VALUE"), Retry::Never);
    assert_eq!(retry("WIRE.REFERENCE_CONFLICT"), Retry::Never);
    assert_eq!(retry("WIRE.CONFLICT"), Retry::Later);
}

/// The managed Mongo/Redis codes carry a class and a retry that keep the operator in charge of configuration faults.
#[test]
fn the_managed_capability_codes_keep_their_class_and_retry() {
    use wire_codes::Class;
    let entry = |code: &str| wire_codes::lookup(code).unwrap_or_else(|| panic!("{code} is registered"));
    // refused although declared: the same call fails the same way
    assert_eq!((entry("WIRE.CAPABILITY_DENIED").class, entry("WIRE.CAPABILITY_DENIED").retry), (Class::Server, Retry::Never));
    // not declared at all stays a separate code from the one above
    assert_eq!((entry("WIRE.ACCESS_NOT_DECLARED").class, entry("WIRE.ACCESS_NOT_DECLARED").retry), (Class::Server, Retry::Never));
    assert!(entry("WIRE.CAPABILITY_DENIED").explain.contains("WIRE.ACCESS_NOT_DECLARED"));
    // an out-of-range setting is never cured by sending the request again, and it is not BAD_CONFIGURATION
    assert_eq!((entry("WIRE.BAD_CONFIG").class, entry("WIRE.BAD_CONFIG").retry), (Class::Server, Retry::Never));
    assert!(entry("WIRE.BAD_CONFIG").explain.contains("WIRE.BAD_CONFIGURATION"));
    assert_eq!((entry("WIRE.BAD_CONFIGURATION").class, entry("WIRE.BAD_CONFIGURATION").retry), (Class::Server, Retry::Never));
    // an adapter fault mixes outages with missing settings: retry is `later`, but the fix text must not promise success
    let unavailable = entry("WIRE.ADAPTER_UNAVAILABLE");
    assert_eq!((unavailable.class, unavailable.retry), (Class::Availability, Retry::Later));
    assert!(unavailable.explain.contains("not configured") && unavailable.explain.contains("timed out"), "every cause group is named");
    assert!(unavailable.fix.contains("only when the cause was an outage or a timeout"), "the retry condition is conservative");
    assert!(unavailable.fix.contains("fails the same way until the operator fixes it"), "a configuration fault is not auto-retried");
}

/// The scan must keep catching what it exists for: a code that is not registered and a code without its area.
#[test]
fn an_injected_code_or_bare_literal_is_detected() {
    let (mut found, mut bare) = (BTreeSet::new(), BTreeSet::new());
    scan_literals(
        r#"reject("WIRE.GHOST_CODE"); reject("GHOST_CODE"); redis::cmd("HGETALL"); redis::cmd("EXISTS"); malformed("JSON");"#,
        &mut found,
        &mut bare,
    );
    let registered: BTreeSet<String> = wire_codes::all().iter().map(|c| c.code.to_string()).collect();
    assert!(found.iter().any(|c| c == "WIRE.GHOST_CODE") && !registered.contains("WIRE.GHOST_CODE"), "an unregistered WIRE code is reported");
    let stray = strays(bare);
    // only the four listed literals are exempt: an unlisted Redis command and a made-up bare code are still reported
    assert_eq!(stray, ["GHOST_CODE", "HGETALL"].map(String::from).into_iter().collect::<BTreeSet<_>>());
    for exempt in ["EVAL_RO", "EXISTS", "PING", "JSON"] {
        assert!(NOT_CODES.contains(&exempt), "{exempt} is listed");
    }
}

#[test]
fn known_non_code_expressions_do_not_hide_bare_errors() {
    let (mut found, mut bare) = (BTreeSet::new(), BTreeSet::new());
    scan_source_literals("spike-v2-read", "mysql_rows.rs", r#"malformed("UUID"); json!("OPEN"); reject("WIRE.INTERNAL");"#, &mut found, &mut bare);
    scan_source_literals(
        "spike-v6-transport",
        "durable.rs",
        r#"matches!(state.as_str(), "FAILED" | "PENDING" | "UNKNOWN"); reject("WIRE.EFFECT_UNKNOWN");"#,
        &mut found,
        &mut bare,
    );
    assert!(strays(bare).is_empty());
    assert_eq!(found, ["WIRE.EFFECT_UNKNOWN", "WIRE.INTERNAL"].map(String::from).into_iter().collect());
    for (layer, name) in [("spike-v2-read", "mysql_rows.rs"), ("spike-v6-transport", "durable.rs"), ("spike-v3-write", "lib.rs")] {
        let (mut found, mut bare) = (BTreeSet::new(), BTreeSet::new());
        scan_source_literals(layer, name, r#"reject("UUID"); reject("OPEN"); reject("UNKNOWN");"#, &mut found, &mut bare);
        assert_eq!(strays(bare), ["OPEN", "UNKNOWN", "UUID"].map(String::from).into_iter().collect());
    }
}

#[test]
fn observability_and_effect_fixtures_do_not_hide_bare_errors() {
    let (mut found, mut bare) = (BTreeSet::new(), BTreeSet::new());
    scan_source_literals(
        "spike-v6-transport",
        "trace.rs",
        r#"{"ok":false,"code":"PRIVATE_CANARY"}; t.line().contains("PRIVATE_CANARY");"#,
        &mut found,
        &mut bare,
    );
    scan_source_literals(
        "spike-v6-transport",
        "relational_jobs.rs",
        r#"["UNKNOWN", "PENDING", "INVALID"]; ("UNKNOWN", None, true, true);"#,
        &mut found,
        &mut bare,
    );
    assert!(strays(bare).is_empty());
    // An unregistered future code is exempt only in the exact negative-control array.
    let (mut future, mut future_bare) = (BTreeSet::new(), BTreeSet::new());
    scan_source_literals("spike-v6-transport", "relational_jobs.rs", r#"reject("WIRE.FUTURE_ERROR");"#, &mut future, &mut future_bare);
    assert!(future.contains("WIRE.FUTURE_ERROR"));
    for name in ["trace.rs", "relational_jobs.rs", "lib.rs"] {
        let (mut found, mut bare) = (BTreeSet::new(), BTreeSet::new());
        scan_source_literals("spike-v6-transport", name, r#"reject("PRIVATE_CANARY"); reject("INVALID"); reject("UNKNOWN");"#, &mut found, &mut bare);
        assert_eq!(strays(bare), ["INVALID", "PRIVATE_CANARY", "UNKNOWN"].map(String::from).into_iter().collect());
    }
}

#[test]
fn value_too_long_documents_every_read_filter_operator_that_emits_it() {
    let code = wire_codes::lookup("WIRE.VALUE_TOO_LONG").expect("registered");
    assert!(code.explain.contains("`like`"), "like emits WIRE.VALUE_TOO_LONG and belongs in its explanation");
}

#[test]
fn spec_wire_errors_is_generated_from_the_registry() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec/wire-errors.md");
    let generated = wire_codes::render_markdown();
    if std::env::var("AIP_UPDATE_GOLDEN").is_ok_and(|v| v == "1") {
        std::fs::write(&path, &generated).expect("write spec/wire-errors.md");
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(on_disk == generated, "spec/wire-errors.md differs from the registry (AIP_UPDATE_GOLDEN=1 regenerates it)");
}

#[test]
fn formal_owner_inventory_includes_nested_runtime_modules() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut all = Vec::new();
    for (_, relative, _) in WIRE_SOURCE_OWNERS {
        rust_sources(&root.join(relative), &mut all);
    }
    for expected in [
        "engine/aip-worker/src/capability/write.rs",
        "engine/aip-transport/src/durable/workflows.rs",
        "crates/aip-execution/src/jobs.rs",
        "crates/aip-service/src/mysql_jobs/workflows.rs",
    ] {
        assert!(all.contains(&root.join(expected)), "missing actual formal source: {expected}");
    }
    assert!(all.iter().all(|path| {
        let name = path.file_name().unwrap().to_string_lossy();
        name != "tests.rs" && !name.ends_with("_tests.rs")
    }));
}

#[test]
fn newly_seen_non_code_expressions_do_not_hide_bare_errors() {
    for (layer, path, sample, bare_code) in [
        ("spike-v4-worker", "capability/write.rs", r#"redis::cmd("EVAL");"#, "EVAL"),
        ("spike-v4-worker", "capability/write.rs", r#"redis::cmd("EXPIRE");"#, "EXPIRE"),
        (
            "spike-v6-transport",
            "lib.rs",
            r#"spike_v4_worker::write::tagged("NOT_READY", "example"); expected["appCode"] = json!("NOT_READY");"#,
            "NOT_READY",
        ),
        ("spike-v2-read", "result_rows.rs", r#"assert!(!error.msg.contains("PRIVATE_MARKER"));"#, "PRIVATE_MARKER"),
    ] {
        let (mut found, mut bare) = (BTreeSet::new(), BTreeSet::new());
        scan_source_literals(layer, path, sample, &mut found, &mut bare);
        assert!(strays(bare).is_empty(), "{layer}/{path}: {sample}");
        let (mut found, mut bare) = (BTreeSet::new(), BTreeSet::new());
        scan_source_literals(layer, path, &format!(r#"reject("{bare_code}");"#), &mut found, &mut bare);
        assert!(strays(bare).contains(bare_code), "{layer}/{path} must not exempt a bare code");
        let (mut found, mut bare) = (BTreeSet::new(), BTreeSet::new());
        scan_source_literals(layer, "other.rs", sample, &mut found, &mut bare);
        assert!(strays(bare).contains(bare_code), "{layer}/other.rs must not inherit an unrelated source exception");
    }
}

#[test]
fn recursive_formal_wire_inventory_detects_nested_real_source_not_test_only_fixture() {
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("aip-wire-source-negative-{}-{nonce}", std::process::id()));
    let deep = dir.join("deep");
    std::fs::create_dir_all(&deep).unwrap();
    let actual = deep.join("operation.rs");
    std::fs::write(&actual, r#"reject("WIRE.GHOST_NESTED"); reject("GHOST_NESTED");"#).unwrap();
    std::fs::write(deep.join("operation_tests.rs"), r#"reject("WIRE.TEST_ONLY");"#).unwrap();
    let (mut found, mut bare) = (BTreeSet::new(), BTreeSet::new());
    let mut files = Vec::new();
    rust_sources(&dir, &mut files);
    for path in &files {
        let text = std::fs::read_to_string(path).unwrap();
        scan_source_literals("spike-v6-transport", "deep/operation.rs", &text, &mut found, &mut bare);
    }
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(files, [actual]);
    assert!(found.contains("WIRE.GHOST_NESTED"));
    assert!(wire_codes::lookup("WIRE.GHOST_NESTED").is_none());
    assert_eq!(strays(bare), ["GHOST_NESTED"].map(String::from).into_iter().collect());
}
