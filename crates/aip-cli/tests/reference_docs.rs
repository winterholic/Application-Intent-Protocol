//! Canonical product reference documents, using only formal owner APIs.
//! The historical compatibility suites still verify these generated files.

use std::path::PathBuf;

#[test]
fn formal_reference_documents_match() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../spec");
    let rendered = [
        (
            "definition-diagnostics.md",
            spike_v1_fixture::codes::render_markdown(),
        ),
        (
            "definition-syntax.md",
            spike_v1_fixture::syntax_card::render_markdown(),
        ),
        (
            "definition-limits.md",
            spike_v1_fixture::render_limits_markdown(),
        ),
        (
            "wire-errors.md",
            spike_v6_transport::wire_codes::render_markdown(),
        ),
        (
            "client-errors.md",
            spike_v6_transport::client_codes::render_markdown(),
        ),
    ];
    let update = std::env::var("AIP_UPDATE_GOLDEN").is_ok_and(|value| value == "1");
    for (name, generated) in rendered {
        let path = root.join(name);
        if update {
            std::fs::write(&path, &generated)
                .unwrap_or_else(|error| panic!("write {}: {error}", path.display()));
        }
        let on_disk = std::fs::read_to_string(&path)
            .unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        assert!(
            on_disk == generated,
            "{name} differs from the formal specification; regenerate all five with AIP_UPDATE_GOLDEN=1 cargo test --locked -p aip-cli --test reference_docs"
        );
    }
}
