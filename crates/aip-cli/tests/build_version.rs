#![allow(clippy::unwrap_used)]

use std::process::Command;

#[test]
fn verbose_version_reports_build_commit_without_changing_plain_version() {
    let plain = Command::new(env!("CARGO_BIN_EXE_aip")).arg("--version").output().unwrap();
    assert!(plain.status.success());
    assert_eq!(String::from_utf8(plain.stdout).unwrap(), format!("aip {}\n", env!("CARGO_PKG_VERSION")));
    for args in [["--version", "--verbose"], ["--verbose", "--version"]] {
        let output = Command::new(env!("CARGO_BIN_EXE_aip")).args(args).output().unwrap();
        assert!(output.status.success());
        let sha = env!("AIP_BUILD_GIT_SHA");
        assert!(sha == "unknown" || (matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit())));
        assert_eq!(String::from_utf8(output.stdout).unwrap(), format!("aip {}\ncommit: {sha}\n", env!("CARGO_PKG_VERSION")));
    }
}
