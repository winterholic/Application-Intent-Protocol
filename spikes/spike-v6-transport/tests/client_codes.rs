//! The registry of SDK-raised codes against the SDK sources: every `CLIENT.*` code the TypeScript client and the
//! Python SDK use is registered, every entry is used, no code is written without its area, and the generated
//! document equals the registry.
use spike_v6_transport::client_codes;
use std::collections::BTreeSet;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Sources of the SDKs that raise codes (tests are read separately).
fn sdk_sources() -> Vec<(String, String)> {
    let mut out = Vec::new();
    let client = root().join("spikes/spike-v6-transport/client");
    for e in std::fs::read_dir(&client).expect("client dir") {
        let p = e.expect("entry").path();
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        if name.ends_with(".ts") && !name.contains(".test.") && !name.starts_with("generated-") && !name.contains("type-") {
            out.push((name, std::fs::read_to_string(&p).expect("source")));
        }
    }
    // Every module of the Python package raises codes, not only `__init__.py` (`_read_sse.py`, `_operation_stream.py`, ...).
    let package = root().join("product/python/aip_sdk");
    let mut modules: Vec<_> = std::fs::read_dir(&package).expect("python sdk dir").filter_map(|e| e.ok()).map(|e| e.path()).collect();
    modules.sort();
    for py in modules.into_iter().filter(|p| p.extension().is_some_and(|x| x == "py")) {
        let name = py.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        out.push((format!("aip_sdk/{name}"), std::fs::read_to_string(&py).expect("python sdk")));
    }
    out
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

/// `PROTOCOL_ERROR` without its area would be the old scheme and would read like a server code.
#[test]
fn no_sdk_code_is_written_without_its_area() {
    let bare: Vec<&str> = client_codes::all().iter().map(|c| c.code.trim_start_matches("CLIENT.")).collect();
    for (name, text) in sdk_sources() {
        for b in &bare {
            for quote in ['"', '\'', '`'] {
                assert!(!text.contains(&format!("{quote}{b}{quote}")), "{name} uses the old bare code {b}");
            }
        }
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
    let typescript = literals("transport.ts");
    let python = literals("aip_sdk/__init__.py");
    for code in ["CLIENT.INVALID_TOKEN", "CLIENT.PROTOCOL_ERROR", "CLIENT.WRITE_UNSETTLED", "CLIENT.SCOPE_CONFLICT"] {
        assert!(typescript.contains(code), "{code} is not raised by the TypeScript client");
        assert!(python.contains(code), "{code} is not raised by the Python SDK");
    }
    assert!(literals("jobs.ts").contains("CLIENT.NOT_DURABLE"));
    assert!(python.contains("CLIENT.NOT_DURABLE"));
    assert!(literals("websocket.ts").contains("CLIENT.CONSUMER_ERROR"));
    assert!(!python.contains("CLIENT.CONSUMER_ERROR"));
    assert!(python.contains("CLIENT.SCOPE_CHANGED"));
    assert!(!sources.iter().any(|(name, text)| name.ends_with(".ts") && client_literals(text).contains("CLIENT.SCOPE_CHANGED")));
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
    let ts = source("transport.ts");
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
