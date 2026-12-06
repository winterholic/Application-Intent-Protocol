use std::path::{Path, PathBuf};
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8(out.stdout).ok()?.trim().to_owned())
}

fn watch_git_path(name: &str, watch_missing_parent: bool) {
    if let Some(path) = git(&["rev-parse", "--path-format=absolute", "--git-path", name]) {
        let path = PathBuf::from(path);
        // Cargo otherwise rebuilds on every invocation for a missing file.
        // Watch the parent when a loose ref may be created from a packed ref.
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
        } else if let Some(parent) = path.parent().filter(|p| watch_missing_parent && p.exists()) {
            println!("cargo:rerun-if-changed={}", parent.display());
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Do not accidentally identify the enclosing repository of a source archive.
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().ok();
    let top = git(&["rev-parse", "--show-toplevel"]).and_then(|p| PathBuf::from(p).canonicalize().ok());
    let sha = if workspace.is_some() && workspace == top {
        watch_git_path("HEAD", false);
        watch_git_path("packed-refs", false);
        if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"]) {
            watch_git_path(&reference, true);
        }
        git(&["rev-parse", "--verify", "HEAD"]).filter(|s| matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit()))
    } else {
        None
    };
    println!("cargo:rustc-env=AIP_BUILD_GIT_SHA={}", sha.as_deref().unwrap_or("unknown"));
}
