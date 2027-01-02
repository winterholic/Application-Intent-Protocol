//! Actual PG managed file lifecycle with explicit trusted synthetic fixture
//! profile. This does not establish product Auto isolation support.
mod multipart_managed_common;
#[tokio::test]
async fn multipart_managed_file_lifecycle() {
    multipart_managed_common::run(true).await;
}
