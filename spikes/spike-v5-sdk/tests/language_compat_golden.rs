//! FINAL-02: a definition that is byte-identical must keep its execution digest (its normalized facts). COMPATIBILITY.md promises that a
//! definition which does not use new syntax keeps its facts, contract fingerprint and execution digest; the deployment fence
//! (`WIRE.DEPLOYMENT_CHANGED`) and migration plans compare exactly that digest, so a language change that moves it makes every
//! deployed instance of such a definition read as changed. SUPPORT.md records that no such guard existed ("no syntax version field, no
//! compatibility golden"); this is that guard.
//!
//! The pin is keyed by the SHA-256 of the source text, so editing or adding a fixture never fails it; only a change in how the same
//! text lowers does. If the change is intended (a new default key in the facts, say), it is a facts change for every deployed
//! definition and needs the owner's decision before `AIP_BLESS=1 cargo test --test language_compat_golden`.
use serde_json::{json, Map, Value};
use std::path::Path;

mod common;
use common::corpus_with_source_hash;

const GOLDEN: &str = include_str!("golden/language-facts-digests.json");

#[test]
fn identical_definition_text_keeps_its_execution_digest() {
    let mut actual = Map::new();
    for (name, source, facts) in corpus_with_source_hash() {
        actual.insert(name, json!({"sourceSha256": source, "executionDigest": spike_v1_fixture::digest(&facts)}));
    }
    if std::env::var_os("AIP_BLESS").is_some() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/language-facts-digests.json");
        std::fs::write(path, serde_json::to_string_pretty(&Value::Object(actual)).unwrap() + "\n").unwrap();
        return;
    }
    let expected: Value = serde_json::from_str(GOLDEN).unwrap();
    let mut compared = 0;
    for (name, entry) in expected.as_object().unwrap() {
        let Some(now) = actual.get(name) else { continue };
        if now["sourceSha256"] != entry["sourceSha256"] {
            continue;
        }
        compared += 1;
        assert_eq!(
            now["executionDigest"], entry["executionDigest"],
            "{name}: the same source text now lowers to different facts. That moves the deployment digest of every deployed copy of such a definition (COMPATIBILITY.md: unchanged definitions keep their execution digest). Needs an owner decision."
        );
    }
    assert!(compared >= 50, "only {compared} pinned definitions are still byte-identical; re-bless deliberately");
}
