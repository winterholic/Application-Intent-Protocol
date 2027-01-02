//! Owned local Worker authoring type output; private, fresh and never a
//! caller binding or deployment artifact. No config/network/worker is opened.
use crate::{BindingLanguage, Wire, diagnostics::error, load, new_output_path};
use serde_json::{Value, json};
use std::{fs, io::Write, path::Path};

pub(crate) fn run(file: &Path, member: &str, out: &Path, wire: Wire, lang: BindingLanguage) -> Result<Value, Value> {
    use spike_v5_sdk::{
        aggregate_sidecar::Language,
        worker_author::{VERSION, generate},
    };
    let target = new_output_path(out)?;
    let source = file.canonicalize().map_err(|_| error("SOURCE_IO", "Definition path unavailable"))?;
    let parent = target.parent().ok_or_else(|| error("OUTPUT_IO", "Private output directory required"))?;
    if source.parent().is_some_and(|source_dir| parent.starts_with(source_dir)) {
        return Err(error("OUTPUT_CONFLICT", "Worker author types must be stored outside the definition directory"));
    }
    // A private subdirectory inside the checkout can still be accidentally packaged.
    if source.ancestors().skip(1).any(|ancestor| fs::symlink_metadata(ancestor.join(".git")).is_ok() && parent.starts_with(ancestor)) {
        return Err(error("OUTPUT_CONFLICT", "Worker author types must be stored outside the source checkout"));
    }
    let filename = target.file_name().and_then(|name| name.to_str()).ok_or_else(|| error("OUTPUT_IO", "Output filename unavailable"))?;
    let (language, suffix) = match lang {
        BindingLanguage::Ts => (Language::Ts, ".d.ts"),
        BindingLanguage::Python => (Language::Python, ".pyi"),
    };
    if !filename.ends_with(suffix) {
        return Err(error("OUTPUT_IO", "Worker author types require a declaration-only .d.ts or .pyi file"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(parent).map_err(|_| error("OUTPUT_IO", "Private output directory unavailable"))?.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(error("OUTPUT_IO", "Worker author output directory must be private (0700)"));
        }
    }
    // Compile only after owned fresh output has been validated. This never
    // executes extensions and does not expose facts in stdout.
    let facts = load(file, false)?.output.execution;
    let content = generate(&facts, member, wire.id_wire(), language).map_err(|reason| error("BINDING_SCOPE", reason))?;
    let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|_| error("OUTPUT_IO", "Clock unavailable"))?.as_nanos();
    let tmp = parent.join(format!(".aip-worker-author-{}-{nonce}.tmp", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut f = options.open(&tmp).map_err(|_| error("OUTPUT_IO", "Private staging file unavailable"))?;
    let written = f.write_all(content.as_bytes()).and_then(|_| f.sync_all());
    drop(f);
    // Same-filesystem no-clobber link, including concurrent destination
    // creation. Do not remove an existing target or fallback to rename.
    let result = written.and_then(|_| fs::hard_link(&tmp, &target));
    let _ = fs::remove_file(&tmp);
    result.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            error("OUTPUT_EXISTS", "Output already exists")
        } else {
            error("OUTPUT_IO", "Worker author types could not be published")
        }
    })?;
    Ok(json!({"ok":true,"workerAuthorVersion":VERSION,"scope":"private-local-worker-authoring","idWire":wire.id_wire().label()}))
}
