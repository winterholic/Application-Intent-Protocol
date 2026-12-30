//! The formal worker owns the embedded runtime artifact and exact argument
//! contract. Launch policy, isolation, environment and process ownership stay
//! in the existing launcher. No runtime source file is loaded from a checkout.
use super::Lang;
use serde_json::json;
use std::ffi::OsString;

const NODE: &str = include_str!("../workers/worker.mjs");
const PYTHON: &str = include_str!("../workers/worker.py");

pub(crate) fn abi_digest() -> String {
    // Preserve the existing Node-then-Python digest order.
    spike_v1_fixture::digest(&json!([NODE, PYTHON]))
}

pub(crate) fn args(lang: Lang, extension_dir: &str) -> Vec<OsString> {
    match lang {
        Lang::Node => vec!["--input-type=module".into(), "-e".into(), NODE.into(), "--".into(), extension_dir.into()],
        Lang::Python => vec!["-P".into(), "-c".into(), PYTHON.into(), extension_dir.into()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_artifact_drives_ordered_embedded_arguments() {
        let directory = "/fixture/extension directory";
        assert_eq!(args(Lang::Node, directory), ["--input-type=module", "-e", NODE, "--", directory].map(OsString::from));
        assert_eq!(args(Lang::Python, directory), ["-P", "-c", PYTHON, directory].map(OsString::from));
        assert!(NODE.contains("process.argv[1]"));
        assert!(PYTHON.contains("sys.argv[1]"));
        // These bytes were measured from the original native product artifact
        // before promotion. A relocation must not change persisted job identity.
        assert_eq!(abi_digest(), "81fefa0fe70dbf02044e3e6cc592c9fdba5f745868041902b7144264adc8973e");
    }
}
