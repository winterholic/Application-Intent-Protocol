//! Shared by the golden tests: every loadable `.aip` definition in the repository.
#![allow(dead_code)]
use serde_json::Value;
use spike_v1_fixture::{load_str, Form};
use std::path::{Path, PathBuf};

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

/// The same corpus with the SHA-256 of each source text, for pins that must hold only while the source is byte-identical.
pub fn corpus_with_source_hash() -> Vec<(String, String, Value)> {
    use sha2::{Digest, Sha256};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    walk(&root, &mut files);
    files
        .into_iter()
        .filter_map(|path| {
            let source = std::fs::read_to_string(&path).ok()?;
            let facts = load_str(&source, Form::A).ok()?.execution;
            let relative = path.strip_prefix(&root).ok()?.to_string_lossy().replace('\\', "/");
            let hash: String = Sha256::digest(source.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
            Some((relative.trim_start_matches("../").to_owned(), hash, facts))
        })
        .collect()
}
