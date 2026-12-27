//! FINAL-01: the public contract fingerprint values must not change while the canonical model is introduced.
//! This pins, for every loadable `.aip` definition in the repository, the three generated-scope fingerprints per id wire plus a
//! hash of the generated TypeScript and Python modules. Any drift is a change of the public fingerprint, which is a design
//! decision, not a refactor. Re-bless only with an approved change: `AIP_BLESS=1 cargo test --test legacy_fingerprint_golden`.
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::compatibility::Scope;
use std::path::{Path, PathBuf};

const GOLDEN: &str = include_str!("golden/legacy-fingerprints.json");

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.is_dir() {
            if !matches!(name.as_str(), ".git" | "node_modules" | "target" | "dist" | ".venv") {
                walk(&path, out);
            }
        } else if name.ends_with(".aip") {
            out.push(path);
        }
    }
}

fn sha(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

pub fn corpus() -> Vec<(String, Value)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    walk(&root, &mut files);
    files
        .into_iter()
        .filter_map(|path| {
            let source = std::fs::read_to_string(&path).ok()?;
            let facts = load_str(&source, Form::A).ok()?.execution;
            let relative = path.strip_prefix(&root).ok()?.to_string_lossy().replace('\\', "/");
            Some((relative.trim_start_matches("../").to_owned(), facts))
        })
        .collect()
}

fn snapshot() -> Value {
    let mut all = Map::new();
    for (name, facts) in corpus() {
        let mut entry = Map::new();
        for wire in [IdWire::DecimalString, IdWire::SafeNumber, IdWire::Legacy] {
            let mut scopes = Map::new();
            for scope in [Scope::Apply, Scope::Extensions, Scope::AllExtensions] {
                scopes.insert(scope.label().into(), json!(scope.fingerprint(&facts, wire)));
            }
            let typescript = std::panic::catch_unwind(|| spike_v5_sdk::contract_module_with_all_extensions(&facts, "./generic.ts", wire));
            let python = std::panic::catch_unwind(|| spike_v5_sdk::contract_module_python(&facts, wire));
            scopes.insert("tsModule".into(), json!(typescript.map(|text| sha(&text)).unwrap_or_else(|_| "panic".into())));
            scopes.insert("pyModule".into(), json!(python.map(|text| sha(&text)).unwrap_or_else(|_| "panic".into())));
            entry.insert(wire.label().into(), Value::Object(scopes));
        }
        all.insert(name, Value::Object(entry));
    }
    Value::Object(all)
}

#[test]
fn public_fingerprints_and_generated_modules_are_unchanged() {
    let actual = snapshot();
    if std::env::var_os("AIP_BLESS").is_some() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/legacy-fingerprints.json");
        std::fs::write(path, serde_json::to_string_pretty(&actual).unwrap() + "\n").unwrap();
        return;
    }
    let expected: Value = serde_json::from_str(GOLDEN).unwrap();
    assert!(expected.as_object().unwrap().len() >= 50, "golden corpus unexpectedly small");
    assert_eq!(actual.as_object().unwrap().len(), expected.as_object().unwrap().len(), "the set of loadable definitions changed; re-bless deliberately");
    for (name, entry) in expected.as_object().unwrap() {
        assert_eq!(&actual[name.as_str()], entry, "public fingerprint or generated module of {name} changed");
    }
}
