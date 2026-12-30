use aip_execution::rag::{PgAcquireFuture, PgConnectionFactory, PgConnectionLease, PgJsonVectorStore, RagError, RagFuture, RagStore, StoredChunk};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio_postgres::Client;

struct TestFactory(String);

struct TestLease {
    client: Client,
    _driver: tokio::task::JoinHandle<()>,
}

impl PgConnectionLease for TestLease {
    fn client(&mut self) -> &mut Client {
        &mut self.client
    }

    fn release(self: Box<Self>) -> RagFuture<'static, ()> {
        Box::pin(async move {
            drop(self);
            Ok(())
        })
    }
}

impl PgConnectionFactory for TestFactory {
    fn acquire<'a>(&'a self) -> PgAcquireFuture<'a> {
        Box::pin(async move {
            let (client, connection) = tokio_postgres::connect(&self.0, tokio_postgres::NoTls).await.map_err(|_| RagError::Storage)?;
            let driver = tokio::spawn(async move {
                let _ = connection.await;
            });
            Ok(Box::new(TestLease { client, _driver: driver }) as Box<dyn PgConnectionLease>)
        })
    }
}

fn database_url() -> String {
    aip_test_support::database_url().to_owned()
}

fn schema() -> String {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    format!("aip_rag_test_{}_{}", std::process::id(), stamp)
}

fn chunk(owner: &str, document: &str, text: &str) -> StoredChunk {
    StoredChunk {
        corpus: "handbook".into(),
        owner_id: owner.into(),
        document_id: document.into(),
        chunk_index: 0,
        embedding_profile: "test-v1".into(),
        source: format!("https://docs.example/{document}"),
        text: text.into(),
        vector: vec![1.0, 0.0],
    }
}

#[tokio::test]
async fn postgres_store_replaces_atomically_scopes_owner_and_serializes_capacity() {
    let schema = schema();
    let store = PgJsonVectorStore::with_factory(std::sync::Arc::new(TestFactory(database_url())), &schema).unwrap();
    store.initialize().await.unwrap();

    store.replace_document(vec![chunk("alice", "doc-a", "old")], 1, 1).await.unwrap();
    store.replace_document(vec![chunk("alice", "doc-a", "new")], 1, 1).await.unwrap();
    let alice = store.scan_owner("handbook", "alice", 1).await.unwrap();
    assert_eq!(alice.len(), 1);
    assert_eq!(alice[0].text, "new", "same document replacement is idempotent");
    assert!(store.scan_owner("handbook", "bob", 1).await.unwrap().is_empty(), "SQL scan must include owner scope");
    let hit = |text: &str| aip_execution::rag::SearchHit {
        text: text.to_owned(),
        score: 1.0,
        citation: aip_execution::rag::Citation {
            source_id: "S1".into(),
            document_id: "doc-a".into(),
            chunk_index: 0,
            source: "https://docs.example/doc-a".into(),
        },
    };
    store.verify_hits("handbook", "alice", "test-v1", &[hit("new")], 1).await.unwrap();
    assert_eq!(store.verify_hits("handbook", "alice", "test-v1", &[hit("old")], 1).await, Err(RagError::Storage));
    assert_eq!(store.verify_hits("handbook", "bob", "test-v1", &[hit("new")], 1).await, Err(RagError::Storage));
    assert_eq!(store.verify_hits("handbook", "alice", "test-v2", &[hit("new")], 1).await, Err(RagError::Storage));

    let too_large = vec![chunk("alice", "doc-a", "replacement-1"), {
        let mut second = chunk("alice", "doc-a", "replacement-2");
        second.chunk_index = 1;
        second
    }];
    assert!(matches!(store.replace_document(too_large, 1, 1).await, Err(RagError::LimitExceeded)));
    let duplicate = vec![chunk("alice", "doc-a", "replacement-1"), chunk("alice", "doc-a", "replacement-2")];
    assert_eq!(store.replace_document(duplicate, 10, 10).await, Err(RagError::InvalidInput));
    let after_reject = store.scan_owner("handbook", "alice", 1).await.unwrap();
    assert_eq!(after_reject.len(), 1);
    assert_eq!(after_reject[0].text, "new", "failed replacement leaves prior document intact");

    assert_eq!(store.delete_document("handbook", "alice", "doc-a").await.unwrap(), 1);
    assert_eq!(store.verify_hits("handbook", "alice", "test-v1", &[hit("new")], 1).await, Err(RagError::Storage));
    assert_eq!(store.delete_document("handbook", "alice", "doc-a").await.unwrap(), 0);
    let (left, right) = tokio::join!(
        store.replace_document(vec![chunk("alice", "doc-left", "left")], 1, 1),
        store.replace_document(vec![chunk("alice", "doc-right", "right")], 1, 1),
    );
    assert_ne!(left.is_ok(), right.is_ok(), "corpus advisory lock must prevent concurrent capacity oversubscription");
    let alice = store.scan_owner("handbook", "alice", 1).await.unwrap();
    assert_eq!(alice.len(), 1);
    assert!(store.scan_owner("handbook", "bob", 1).await.unwrap().is_empty());

    let (client, connection) = tokio_postgres::connect(&database_url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client.batch_execute(&format!("DROP SCHEMA \"{schema}\" CASCADE")).await.unwrap();
}

#[tokio::test]
async fn memory_duplicate_replacement_chunk_indexes_are_rejected_before_mutation() {
    let store = aip_execution::rag::MemoryVectorStore::default();
    store.replace_document(vec![chunk("alice", "doc", "old")], 10, 10).await.unwrap();
    let duplicate = vec![chunk("alice", "doc", "new"), chunk("alice", "doc", "duplicate")];
    assert_eq!(store.replace_document(duplicate, 10, 10).await, Err(RagError::InvalidInput));
    let rows = store.scan_owner("handbook", "alice", 10).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].text, "old");
}

#[tokio::test]
async fn postgres_store_reports_incompatible_chunk_metadata_without_panicking() {
    let schema = schema();
    let store = PgJsonVectorStore::with_factory(std::sync::Arc::new(TestFactory(database_url())), &schema).unwrap();
    store.initialize().await.unwrap();
    store.replace_document(vec![chunk("alice", "doc", "content")], 10, 10).await.unwrap();
    let (client, connection) = tokio_postgres::connect(&database_url(), tokio_postgres::NoTls).await.unwrap();
    tokio::spawn(async move {
        let _ = connection.await;
    });
    client.batch_execute(&format!("ALTER TABLE \"{schema}\".aip_rag_chunks ALTER COLUMN embedding TYPE text USING embedding::text")).await.unwrap();
    assert!(matches!(store.scan_owner("handbook", "alice", 10).await, Err(RagError::Storage)));
    assert!(store.scan_owner("handbook", "bob", 10).await.unwrap().is_empty());
    client.batch_execute(&format!("DROP SCHEMA \"{schema}\" CASCADE")).await.unwrap();
}
