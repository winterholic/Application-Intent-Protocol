//! Explicit separate production-default Auto isolation integration gate.
mod multipart_managed_common;
#[tokio::test]
#[ignore = "explicit platform Auto isolation gate: run this test with --ignored; never fall back"]
async fn multipart_managed_file_production_auto() {
    multipart_managed_common::run(false).await;
}
