use aip_execution::files::Store;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::{Client, NoTls};

const DB: &str = aip_test_support::test_database_url!();
static NEXT: AtomicU64 = AtomicU64::new(0);

struct Db {
    client: Client,
    schema: String,
}

impl Db {
    async fn new() -> Self {
        let schema = format!("aip_files_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(DB, NoTls).await.expect("connect to local test PostgreSQL");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        let store = Store::new(&schema).unwrap();
        client.batch_execute(&store.ddl()).await.unwrap();
        Self { client, schema }
    }

    fn store(&self) -> Store {
        Store::new(&self.schema).unwrap()
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        let schema = self.schema.clone();
        std::thread::spawn(move || {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        })
        .join()
        .unwrap();
    }
}

#[tokio::test]
async fn managed_file_round_trip_uses_opaque_handle_and_owner_scope() {
    let db = Db::new().await;
    let store = db.store();
    let owner = "issuer-a|subject-1";
    let file = store.put(&db.client, owner, "reports", "monthly.csv", "text/csv", b"a,b\n1,2\n", None).await.unwrap();
    let retry = store.put(&db.client, owner, "reports", "monthly.csv", "text/csv", b"a,b\n1,2\n", None).await.unwrap();

    assert_eq!(retry.handle, file.handle);
    assert_eq!(store.get(&db.client, owner, &file.handle).await.unwrap(), Some(file.clone()));
    assert_eq!(store.get_in_bucket(&db.client, owner, &file.handle, "reports").await.unwrap(), Some(file.clone()));
    assert_eq!(store.get_in_bucket(&db.client, owner, &file.handle, "other").await.unwrap(), None);
    assert_eq!(store.get_in_bucket(&db.client, "issuer-a|subject-2", &file.handle, "reports").await.unwrap(), None);
    assert!(store.put(&db.client, owner, "reports", "monthly.csv", "text/csv", b"different", None).await.is_err());
    assert_eq!(store.get(&db.client, "issuer-a|subject-2", &file.handle).await.unwrap(), None);
    assert!(!store.delete(&db.client, "issuer-a|subject-2", &file.handle).await.unwrap());
    assert_eq!(store.get(&db.client, owner, &file.handle).await.unwrap(), Some(file.clone()));
    assert!(store.delete(&db.client, owner, &file.handle).await.unwrap());
    assert_eq!(store.get(&db.client, owner, &file.handle).await.unwrap(), None);
}

#[tokio::test]
async fn managed_file_rejects_oversize_and_invalid_metadata() {
    let db = Db::new().await;
    let store = db.store();

    assert!(store.put(&db.client, "owner", "reports", "large.bin", "application/octet-stream", &vec![0; 1_048_577], None).await.is_err());
    assert!(store.put(&db.client, "owner", "../outside", "x.csv", "text/csv", b"x", None).await.is_err());
    assert!(store.put(&db.client, "owner", "reports", "x.csv", "text/csv\r\nX-Evil: yes", b"x", None).await.is_err());
    assert!(store.put(&db.client, "owner", "reports", "x.csv", "text/csv/extra", b"x", None).await.is_err());
}

#[tokio::test]
async fn expired_managed_file_is_not_returned_or_downloadable() {
    let db = Db::new().await;
    let store = db.store();
    let expires_at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 + 1;
    let file = store.put(&db.client, "owner", "reports", "expired.csv", "text/csv", b"secret", Some(expires_at)).await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1200)).await;

    assert_eq!(store.get(&db.client, "owner", &file.handle).await.unwrap(), None);
    assert!(store.delete(&db.client, "owner", &file.handle).await.unwrap());
}

#[tokio::test]
async fn managed_file_writes_can_share_the_caller_transaction() {
    let mut db = Db::new().await;
    let store = db.store();
    let tx = db.client.transaction().await.unwrap();
    let file = store.put(&tx, "owner", "reports", "atomic.csv", "text/csv", b"x", None).await.unwrap();
    tx.rollback().await.unwrap();

    assert_eq!(store.get(&db.client, "owner", &file.handle).await.unwrap(), None);
}

#[tokio::test]
async fn separate_runs_keep_the_same_display_name_without_conflict() {
    let db = Db::new().await;
    let store = db.store();
    let first = store.put_scoped(&db.client, "owner", "reports", "report.txt", "text/plain", b"first", None, "run-a").await.unwrap();
    let second = store.put_scoped(&db.client, "owner", "reports", "report.txt", "text/plain", b"second", None, "run-b").await.unwrap();
    assert_ne!(first.handle, second.handle);
    assert_eq!(first.name, second.name);
    let replay = store.put_scoped(&db.client, "owner", "reports", "report.txt", "text/plain", b"first", None, "run-a").await.unwrap();
    assert_eq!(replay.handle, first.handle);
    assert!(store.put_scoped(&db.client, "owner", "reports", "report.txt", "text/plain", b"changed", None, "run-a").await.is_err());
}

#[tokio::test]
async fn corrupted_file_metadata_is_not_returned() {
    let db = Db::new().await;
    let store = db.store();
    let file = store.put(&db.client, "owner", "reports", "safe.csv", "text/csv", b"x", None).await.unwrap();
    db.client
        .execute(&format!("UPDATE {}.aip_files SET media_type=$1 WHERE handle=$2", db.schema), &[&"text/plain\r\nX-Invalid: yes", &file.handle])
        .await
        .unwrap();
    assert!(matches!(store.get(&db.client, "owner", &file.handle).await, Err(aip_execution::files::Error::Database(_))));
    assert!(matches!(store.get_in_bucket(&db.client, "owner", &file.handle, "reports").await, Err(aip_execution::files::Error::Database(_))));
    assert_eq!(store.get(&db.client, "other", &file.handle).await.unwrap(), None);
}

#[test]
fn strict_managed_storage_constructors_preserve_previous_schema_gate() {
    let old = |value: &str| {
        value.len() <= 63
            && value.starts_with("aip_")
            && value.as_bytes().get(4).is_some_and(u8::is_ascii_lowercase)
            && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    let mut values = ["", "foo", "aip_", "aip_0", "aip_A", "aip_a", "aip_a_0", "aip_aé", "aip_a;", "aip_a\n"].map(str::to_owned).to_vec();
    for n in [58, 59, 60, 61] {
        values.push(format!("aip_{}", "a".repeat(n)));
    }
    for schema in values {
        let expected = old(&schema);
        assert_eq!(aip_execution::Store::new(&schema).is_ok(), expected, "jobs: {schema:?}");
        assert_eq!(aip_execution::events::Store::new(&schema).is_ok(), expected, "events: {schema:?}");
        assert_eq!(Store::new(&schema).is_ok(), expected, "files: {schema:?}");
        assert_eq!(aip_execution::messages::MessageStore::new(&schema).is_ok(), expected, "messages: {schema:?}");
        assert_eq!(aip_execution::object_ledger::ObjectLedger::new(&schema, 1, 1).is_ok(), expected, "objects: {schema:?}");
    }
}

#[tokio::test]
async fn managed_file_keeps_backend_specific_owner_and_object_key_bounds() {
    use aip_execution::files::Error;
    let db = Db::new().await;
    let store = db.store();
    let owner = "a".repeat(512);
    let bucket = "b".repeat(128);
    let name = "n".repeat(128);
    let object_key = "한".repeat(33); // PG has historically admitted non-ASCII UTF-8 up to 100 bytes.
    let good = store.put_scoped(&db.client, &owner, &bucket, &name, "text/plain", b"x", None, &object_key).await.unwrap();
    assert_eq!(store.get_in_bucket(&db.client, &owner, &good.handle, &bucket).await.unwrap(), Some(good.clone()));
    assert_eq!(store.put_scoped(&db.client, &owner, &bucket, &name, "text/plain", b"x", None, &object_key).await.unwrap().handle, good.handle);
    for (invalid_owner, invalid_bucket, invalid_name, invalid_key) in [
        ("a".repeat(513), bucket.clone(), name.clone(), object_key.clone()),
        (owner.clone(), "b".repeat(129), name.clone(), object_key.clone()),
        (owner.clone(), bucket.clone(), "n".repeat(129), object_key.clone()),
        (owner.clone(), bucket.clone(), name.clone(), "한".repeat(34)),
    ] {
        assert_eq!(
            store.put_scoped(&db.client, &invalid_owner, &invalid_bucket, &invalid_name, "text/plain", b"x", None, &invalid_key).await.unwrap_err(),
            Error::InvalidFile
        );
    }
    assert_eq!(store.get(&db.client, &"a".repeat(513), &good.handle).await.unwrap(), None);
    assert!(!store.delete(&db.client, &"a".repeat(513), &good.handle).await.unwrap());
}
