//! Local sidecars are separate from the normal generated binding. Prevent
//! an accidental self-import or replacing a recognizable normal binding,
//! without changing ordinary binding publication or other module resolution.
use crate::{BindingLanguage, diagnostics::error};
use serde_json::Value;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

// Resolve existing directory aliases even when the output has not yet been
// created. Do not pretend to resolve package specifiers or custom import maps.
fn local_path(path: &Path) -> Option<PathBuf> {
    if let Ok(existing) = path.canonicalize() {
        return Some(existing);
    }
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    Some(parent.canonicalize().ok()?.join(path.file_name()?))
}

fn same_output(out: &Path, target: &Path) -> bool {
    match (local_path(out), local_path(target)) {
        (Some(out), Some(target)) => out == target,
        _ => false,
    }
}

fn direct_self_import(out: &Path, module: &str, language: BindingLanguage) -> bool {
    match language {
        BindingLanguage::Ts
            if module.starts_with("./")
                || module.starts_with("../")
                || Path::new(module).is_absolute() =>
        {
            let parent = out
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let target = parent.join(module);
            // NodeNext's generated .ts source is imported through its .js
            // output name; that conventional mapping is a direct self-import.
            same_output(out, &target)
                || (out.extension().is_some_and(|e| e == "ts")
                    && target.extension().is_some_and(|e| e == "js")
                    && same_output(out, &target.with_extension("ts")))
        }
        BindingLanguage::Python if out.extension().is_some_and(|e| e == "py") => {
            // The documented Python recipe uses a dotted absolute import from
            // the client working directory. Avoid guessing sys.path or treating
            // an identically named file in a different package as self-import.
            let mut target = PathBuf::new();
            for component in module.split('.') {
                target.push(component);
            }
            same_output(out, &target.with_extension("py"))
        }
        _ => false,
    }
}

fn is_existing_normal_binding(out: &Path) -> bool {
    // Only inspect the caller-selected, existing regular output path and just
    // enough bytes for a recognized header. A missing/unreadable/unrecognized
    // file keeps the existing publication behavior; never follow symlinks or
    // wait for a special-file writer just to identify a generated binding.
    if !fs::symlink_metadata(out).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
    }
    let Ok(file) = options.open(out) else {
        return false;
    };
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut bytes = Vec::new();
    file.take(spike_v5_sdk::normal_binding_header_len() as u64)
        .read_to_end(&mut bytes)
        .is_ok()
        && spike_v5_sdk::matches_normal_binding_header(&bytes)
}

pub(crate) fn ensure_sidecar_output(
    out: &Path,
    module: &str,
    language: BindingLanguage,
) -> Result<(), Value> {
    if direct_self_import(out, module, language) || is_existing_normal_binding(out) {
        return Err(error(
            "OUTPUT_CONFLICT",
            "sidecar는 일반 binding과 다른 출력 경로가 필요함",
        ));
    }
    Ok(())
}
