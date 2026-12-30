//! The registry of SDK-raised codes against the SDK sources: every `CLIENT.*` code the TypeScript client and the
//! Python SDK use is registered, every entry is used, no code is written without its area, and the generated
//! document equals the registry.
use spike_v6_transport::client_codes;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn typescript_sources(dir: &std::path::Path, relative: &str, out: &mut Vec<(String, String)>, historical: bool) {
    for entry in std::fs::read_dir(dir).unwrap_or_else(|error| panic!("SDK source dir {}: {error}", dir.display())) {
        let entry = entry.expect("SDK source entry");
        let path = entry.path();
        let kind = entry.file_type().expect("source type");
        let name = entry.file_name().into_string().expect("UTF-8 SDK source name");
        let key = if relative.is_empty() { name.clone() } else { format!("{relative}/{name}") };
        if kind.is_dir() {
            typescript_sources(&path, &key, out, historical);
        } else if kind.is_file()
            && name.ends_with(".ts")
            && !name.contains(".test.")
            && if historical { !name.starts_with("generated-") && !name.starts_with("type-") } else { !name.ends_with(".d.ts") }
        {
            out.push((key, std::fs::read_to_string(path).expect("TypeScript SDK source")));
        }
    }
}

/// Actual shipped SDK implementations, recursively including formal engine,
/// transport and entry point, plus every Python SDK package module.
fn sdk_sources() -> Vec<(String, String)> {
    let mut out = Vec::new();
    typescript_sources(&root().join("product/sdk"), "", &mut out, false);
    assert!(!out.is_empty(), "formal TypeScript SDK source inventory is empty");
    python_sources(&root().join("product/python/aip_sdk"), "aip_sdk", &mut out);
    out
}

fn python_sources(dir: &std::path::Path, relative: &str, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).expect("Python SDK source directory") {
        let entry = entry.expect("Python SDK source entry");
        let kind = entry.file_type().expect("Python SDK source type");
        let name = entry.file_name().into_string().expect("UTF-8 Python SDK source name");
        let key = format!("{relative}/{name}");
        if kind.is_dir() && name != "__pycache__" {
            python_sources(&entry.path(), &key, out);
        } else if kind.is_file() && name.ends_with(".py") {
            out.push((key, std::fs::read_to_string(entry.path()).expect("Python SDK source")));
        }
    }
}

fn client_literals(text: &str) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let bytes = text.as_bytes();
    let mut at = 0;
    while let Some(i) = text[at..].find("CLIENT.") {
        let start = at + i;
        let mut end = start + "CLIENT.".len();
        while end < bytes.len() && (bytes[end].is_ascii_uppercase() || bytes[end] == b'_') {
            end += 1;
        }
        found.insert(text[start..end].to_string());
        at = end;
    }
    found
}

#[test]
fn every_client_code_the_sdks_use_is_registered_and_every_entry_is_used() {
    let mut used = BTreeSet::new();
    for (_, text) in sdk_sources() {
        used.extend(client_literals(&text));
    }
    let registered: BTreeSet<String> = client_codes::all().iter().map(|c| c.code.to_string()).collect();
    assert_eq!(registered.len(), client_codes::all().len(), "a code is registered twice");
    let missing: Vec<&String> = used.iter().filter(|c| !registered.contains(*c)).collect();
    assert!(missing.is_empty(), "SDK codes without an entry in src/client_codes.rs: {missing:?}");
    let dead: Vec<&String> = registered.iter().filter(|c| !used.contains(*c)).collect();
    assert!(dead.is_empty(), "registered but no SDK uses them: {dead:?}");
    for c in client_codes::all() {
        assert!(c.code.starts_with("CLIENT.") && !c.explain.is_empty() && !c.fix.is_empty(), "{}", c.code);
    }
}

fn bare_client_codes(text: &str) -> BTreeSet<&'static str> {
    client_codes::all()
        .iter()
        .map(|code| code.code.trim_start_matches("CLIENT."))
        .filter(|bare| ['"', '\'', '`'].iter().any(|quote| text.contains(&format!("{quote}{bare}{quote}"))))
        .collect()
}

/// `PROTOCOL_ERROR` without its area would be the old scheme and would read like a server code.
#[test]
fn no_sdk_code_is_written_without_its_area() {
    for (name, text) in sdk_sources() {
        let bare = bare_client_codes(&text);
        assert!(bare.is_empty(), "{name} uses old bare codes {bare:?}");
    }
}

#[test]
fn spec_client_errors_is_generated_from_the_registry() {
    let path = root().join("spec/client-errors.md");
    let generated = client_codes::render_markdown();
    if std::env::var("AIP_UPDATE_GOLDEN").is_ok_and(|v| v == "1") {
        std::fs::write(&path, &generated).expect("write spec/client-errors.md");
    }
    let on_disk = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(on_disk == generated, "spec/client-errors.md differs from the registry (AIP_UPDATE_GOLDEN=1 regenerates it)");
}

/// The document says which SDK raises which code. Shared transport codes must be in both sources (a registry entry used by
/// only one SDK would pass the union check above, which is how the TypeScript classes lost `code`).
#[test]
fn the_shared_codes_are_raised_by_both_sdks() {
    let sources = sdk_sources();
    let literals =
        |file: &str| -> BTreeSet<String> { sources.iter().filter(|(name, _)| name == file).flat_map(|(_, text)| client_literals(text)).collect() };
    let typescript = literals("transport/transport.ts");
    let python = literals("aip_sdk/__init__.py");
    for code in ["CLIENT.INVALID_TOKEN", "CLIENT.PROTOCOL_ERROR", "CLIENT.WRITE_UNSETTLED", "CLIENT.SCOPE_CONFLICT"] {
        assert!(typescript.contains(code), "{code} is not raised by the TypeScript client");
        assert!(python.contains(code), "{code} is not raised by the Python SDK");
    }
    assert!(literals("transport/jobs.ts").contains("CLIENT.NOT_DURABLE"));
    assert!(python.contains("CLIENT.NOT_DURABLE"));
    assert!(literals("transport/websocket.ts").contains("CLIENT.CONSUMER_ERROR"));
    assert!(!python.contains("CLIENT.CONSUMER_ERROR"));
    // The formal TypeScript cache owns the shared ScopeChanged class;
    // the transport imports and throws it. Session lifecycle runtime tests
    // in both languages check the actual typed rejection.
    assert!(python.contains("CLIENT.SCOPE_CHANGED"));
    assert!(literals("engine/cache.ts").contains("CLIENT.SCOPE_CHANGED"));
    let transport = sources.iter().find(|(name, _)| name == "transport/transport.ts").expect("formal transport source").1.as_str();
    assert!(transport.contains("throw new ScopeChanged("));
    assert!(sources.iter().any(|(name, text)| name.starts_with("aip_sdk/") && client_literals(text).contains("CLIENT.STREAM_UNFINISHED")));
    assert!(!sources.iter().any(|(name, text)| name.ends_with(".ts") && client_literals(text).contains("CLIENT.STREAM_UNFINISHED")));
    // Python watch recognizes transport-adapter errors as well as its own network error.
    // Exclude only that exact classification set when checking which codes the SDK raises.
    let source = sources.iter().find(|(name, _)| name == "aip_sdk/__init__.py").unwrap().1.as_str();
    let (prefix, tail) = source.split_once("retryable = {\"WIRE.DB_UNAVAILABLE\",").expect("watch retry set");
    let (retry_set, suffix) = tail.split_once('}').expect("watch retry set end");
    let recognized = client_literals(retry_set);
    let outside = client_literals(&format!("{prefix}{suffix}"));
    assert_eq!(recognized, ["CLIENT.NETWORK_ERROR", "CLIENT.OFFLINE", "CLIENT.SERVICE_UNAVAILABLE"].into_iter().map(str::to_owned).collect());
    assert!(typescript.contains("CLIENT.NETWORK_ERROR"), "the TypeScript transport does not raise CLIENT.NETWORK_ERROR");
    assert!(outside.contains("CLIENT.NETWORK_ERROR"), "the Python SDK does not raise CLIENT.NETWORK_ERROR outside the watch retry classification");
    for code in ["CLIENT.AUTH_TIMEOUT", "CLIENT.OFFLINE", "CLIENT.SERVICE_UNAVAILABLE"] {
        assert!(!outside.contains(code), "{code} is documented as TypeScript only but appears outside Python's retry classification");
    }
}

/// These sets control whether a response is sufficient to discard a pending
/// write. The registry's generic retry hints cannot substitute for this
/// distinction: an earlier attempt may have committed.
#[test]
fn write_uncertainty_sets_match_between_sdks() {
    let sources = sdk_sources();
    let source = |file: &str| sources.iter().find(|(name, _)| name == file).expect("SDK source").1.as_str();
    fn quoted_codes(text: &str, start: &str, end: &str) -> BTreeSet<String> {
        let body = text.split_once(start).expect("set declaration").1.split_once(end).expect("set terminator").0;
        body.split('"').skip(1).step_by(2).map(str::to_owned).collect()
    }
    let ts = source("transport/transport.ts");
    let py = source("aip_sdk/__init__.py");
    let uncertain = quoted_codes(ts, "const UNSETTLED = new Set([", "]);");
    let refused = quoted_codes(ts, "const NOT_EXECUTED = new Set([", "]);");
    assert_eq!(uncertain, quoted_codes(py, "_UNSETTLED = {", "}"));
    assert_eq!(refused, quoted_codes(py, "_NOT_EXECUTED = {", "}"));
    assert!(uncertain.contains("WIRE.COMMIT_UNKNOWN"));
    assert!(uncertain.contains("WIRE.ENCRYPTION_CORRUPTED"));
    assert!(refused.contains("WIRE.ENCRYPTION_UNAVAILABLE"));
    assert!(uncertain.is_disjoint(&refused));
    // A failed compensation is a known failure with possibly remaining
    // effects: surface it, never automatically resend the extension.
    assert!(!uncertain.contains("WIRE.COMPENSATION_FAILED"));
    assert!(!refused.contains("WIRE.COMPENSATION_FAILED"));
    for code in uncertain.iter().chain(refused.iter()) {
        assert!(spike_v6_transport::wire_codes::lookup(code).is_some(), "{code}");
    }
}

#[test]
fn historical_client_sources_and_facades_remain_independent_compatibility_checks() {
    // Keep the historical client literal scan as a subset check, while the
    // formal implementation and Python own registry completeness.
    let mut historic = Vec::new();
    typescript_sources(&root().join("spikes/spike-v6-transport/client"), "", &mut historic, true);
    assert!(!historic.is_empty());
    let registered: BTreeSet<String> = client_codes::all().iter().map(|c| c.code.to_string()).collect();
    for (name, text) in historic {
        assert!(client_literals(&text).is_subset(&registered), "unregistered historical client code: {name}");
        let bare = bare_client_codes(&text);
        assert!(bare.is_empty(), "historical {name} uses old bare codes {bare:?}");
    }
    for (legacy, formal, names) in [
        (
            "spikes/spike-v6-transport/client",
            "transport",
            &[
                "declarations",
                "infrastructure",
                "jobs",
                "json-validation",
                "privacy",
                "query-websocket",
                "rag",
                "request-id",
                "transport",
                "typed",
                "websocket",
            ][..],
        ),
        ("spikes/spike-v5-sdk/sdk", "engine", &["cache", "generic"][..]),
    ] {
        for name in names {
            let file = format!("{name}.ts");
            let source = std::fs::read_to_string(root().join(legacy).join(&file)).expect("historical facade");
            let statements: Vec<_> = source.lines().filter(|line| !line.trim().is_empty() && !line.trim().starts_with("//")).collect();
            assert_eq!(
                statements,
                [format!(r#"export * from "../../../product/sdk/{formal}/{file}";"#)],
                "historical {legacy}/{file} no longer reexports its one formal owner"
            );
            assert!(root().join("product/sdk").join(formal).join(file).is_file());
        }
    }
}

#[test]
fn formal_sdk_inventory_includes_all_actual_public_subtrees() {
    let names: BTreeSet<_> = sdk_sources().into_iter().map(|(name, _)| name).collect();
    for name in [
        "index.ts",
        "compatibility.ts",
        "engine/cache.ts",
        "transport/transport.ts",
        "transport/jobs.ts",
        "transport/websocket.ts",
        "aip_sdk/__init__.py",
    ] {
        assert!(names.contains(name), "formal source missing: {name}");
    }
}

#[test]
fn client_literal_negative_control_rejects_unknown_code_and_bare_registered_code() {
    let registered: BTreeSet<String> = client_codes::all().iter().map(|c| c.code.to_string()).collect();
    let text = r#"throw failure("CLIENT.GHOST_CODE"); throw failure("PROTOCOL_ERROR");"#;
    assert!(!client_literals(text).is_subset(&registered));
    assert_eq!(bare_client_codes(text), ["PROTOCOL_ERROR"].into_iter().collect());
    assert!(registered.contains("CLIENT.PROTOCOL_ERROR"));
}

#[test]
fn recursive_formal_sdk_scan_sees_new_nested_source_even_with_historical_fixture_prefix() {
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("aip-client-source-negative-{}-{nonce}", std::process::id()));
    let nested = dir.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("generated-real.ts"), r#"throw failure("CLIENT.GHOST_CODE"); throw failure("PROTOCOL_ERROR");"#).unwrap();
    std::fs::write(nested.join("control.test.ts"), r#"throw failure("CLIENT.TEST_ONLY");"#).unwrap();
    let mut sources = Vec::new();
    typescript_sources(&dir, "", &mut sources, false);
    let mut historical = Vec::new();
    typescript_sources(&dir, "", &mut historical, true);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(sources.len(), 1);
    assert_eq!(sources[0].0, "nested/generated-real.ts");
    assert!(client_literals(&sources[0].1).contains("CLIENT.GHOST_CODE"));
    assert!(client_codes::lookup("CLIENT.GHOST_CODE").is_none());
    assert_eq!(bare_client_codes(&sources[0].1), ["PROTOCOL_ERROR"].into_iter().collect());
    assert!(historical.is_empty(), "the historical filter is preserved separately, not applied to formal source");
}
