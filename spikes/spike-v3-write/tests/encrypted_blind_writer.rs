//! The served sealing writer: server-chosen ids, blind-index columns kept in step with the cell on create and update, no
//! plaintext into an encrypted column without a sealer, and no caller control over ids, index values or sealed-looking text.
use aip_crypto::fingerprint::Keys;
use aip_crypto::provider::LocalProvider;
use aip_execution::blind_index::{BlindIndexer, BlindTagger};
use aip_execution::encryption::DekStore;
use aip_execution::write_sealer::StoreSealer;
use serde_json::json;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect, plan::Caller, sqlgen};
use spike_v3_write::{apply, bundle, Knobs};
use std::sync::Arc;

const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Label {
  fields { id: Id; title: Text(1..20); tag: Text(1..40)? encrypted(scope: service, lookup: eq); body: Text(1..80)? encrypted(scope: service) }
  rows read when true
  unique tag
  transition retag { from true; allow true; patch tag, body }
  expose apply retag { target id; bulk maxRows 5 }
  expose create { allow actor != null; fields title, tag, body }
}
"#;

fn provider() -> LocalProvider {
    LocalProvider::from_spec("k1:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=", "k1").unwrap()
}

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-27T00:00:00Z".into() }
}

fn indexer(next: bool) -> Arc<BlindIndexer> {
    let keys = Keys::new("i1", if next { vec![("i1", [1u8; 32]), ("i2", [2u8; 32])] } else { vec![("i1", [1u8; 32])] }).unwrap();
    BlindIndexer::new("aip_blindw", keys, next.then(|| "i2".to_owned())).unwrap()
}

#[tokio::test]
async fn the_sealing_writer_owns_ids_and_index_columns_and_never_stores_plaintext() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let deployment = format!("aip_blindw_{}", std::process::id());
    sqlgen::set_schema(&deployment);
    let store = DekStore::new(&deployment).unwrap();
    let mut setup = connect().await;
    for statement in sqlgen::ddl(&facts).unwrap() {
        setup.batch_execute(&statement).await.unwrap();
    }
    setup.batch_execute(&store.ddl()).await.unwrap();
    setup.batch_execute(&format!("INSERT INTO {deployment}.member(id) VALUES(1)")).await.unwrap();
    let mut resource = connect().await;
    let sealer = Arc::new(StoreSealer::new(store.clone(), provider(), connect().await));
    let served = |blind: Arc<BlindIndexer>| Knobs {
        seal: Some(sealer.clone()),
        blind: Some(blind as Arc<dyn BlindTagger>),
        generate_ids: true,
        ..Knobs::default()
    };
    let one = served(indexer(false));
    let create = |tag: serde_json::Value, extra: serde_json::Value| {
        let mut values = json!({"title": "t", "tag": tag});
        for (key, value) in extra.as_object().cloned().unwrap_or_default() {
            values[key] = value;
        }
        json!({"atomic":[{"create":"Label","values":values}]})
    };
    fn code<T>(reply: Result<T, spike_v2_read::plan::Reject>) -> &'static str {
        match reply {
            Ok(_) => "OK",
            Err(reject) => reject.code,
        }
    }

    // No id in the request: the server chooses it, the cell is sealed to it, and the tag is stored beside the cell.
    for tag in ["alpha-tag", "beta-tag"] {
        bundle(&mut resource, &facts, &create(json!(tag), json!({})), &caller(), &one).await.unwrap();
    }
    let rows = setup.query(&format!("SELECT id, tag, tag__bidx, tag__bidx_next FROM {deployment}.label ORDER BY id"), &[]).await.unwrap();
    assert_eq!(rows.len(), 2);
    for row in &rows {
        let (tag, bidx, next): (String, String, Option<String>) = (row.get(1), row.get(2), row.get(3));
        assert!(tag.starts_with("v2:") && !tag.contains("-tag"));
        assert!(bidx.starts_with("bidx_v1:i1:") && !bidx.contains("tag"));
        assert!(next.is_none(), "no rotation configured");
    }
    assert_ne!(rows[0].get::<_, String>(2), rows[1].get::<_, String>(2));

    // Uniqueness is on the tag, so the same value is refused although its frame would differ.
    assert_eq!(code(bundle(&mut resource, &facts, &create(json!("alpha-tag"), json!({})), &caller(), &one).await), "WIRE.ALREADY_EXISTS");

    // The caller does not choose ids or index values; frame-looking text is just text.
    assert_eq!(code(bundle(&mut resource, &facts, &create(json!("x1"), json!({"id": "900"})), &caller(), &one).await), "WIRE.FIELD_NOT_EXPOSED");
    assert_eq!(
        code(bundle(&mut resource, &facts, &create(json!("x2"), json!({"tag__bidx": "bidx_v1:i1:AAAA"})), &caller(), &one).await),
        "WIRE.FIELD_NOT_EXPOSED"
    );
    let framed = "v2:s:fake-dek:1:AAAAAAAAAAAAAAAA:AAAAAAAAAAAAAAAAAAAAAAAA";
    bundle(&mut resource, &facts, &create(json!("x3"), json!({"body": framed})), &caller(), &one).await.unwrap();
    let stored: String = setup
        .query_one(&format!("SELECT body FROM {deployment}.label WHERE tag__bidx IS NOT NULL ORDER BY id DESC LIMIT 1"), &[])
        .await
        .unwrap()
        .get(0);
    assert_ne!(stored, framed, "a caller-supplied frame is sealed as a value, not stored as a frame");

    // A patch moves the index; null clears it (and the staged one).
    let id: i64 = setup.query_one(&format!("SELECT id FROM {deployment}.label ORDER BY id LIMIT 1"), &[]).await.unwrap().get(0);
    let before: String = setup.query_one(&format!("SELECT tag__bidx FROM {deployment}.label WHERE id={id}"), &[]).await.unwrap().get(0);
    apply(&mut resource, &facts, &json!({"apply":"Label.retag","target":{"ids":[id.to_string()]},"values":{"tag":"gamma-tag"}}), &caller(), &one)
        .await
        .unwrap();
    let after: String = setup.query_one(&format!("SELECT tag__bidx FROM {deployment}.label WHERE id={id}"), &[]).await.unwrap().get(0);
    assert_ne!(before, after);
    assert_eq!(after, indexer(false).tags("Label", "tag", "Text", "gamma-tag").unwrap().active);
    apply(&mut resource, &facts, &json!({"apply":"Label.retag","target":{"ids":[id.to_string()]},"values":{"tag":null}}), &caller(), &one)
        .await
        .unwrap();
    let cleared = setup.query_one(&format!("SELECT tag, tag__bidx, tag__bidx_next FROM {deployment}.label WHERE id={id}"), &[]).await.unwrap();
    assert_eq!((cleared.get::<_, Option<String>>(0), cleared.get::<_, Option<String>>(1), cleared.get::<_, Option<String>>(2)), (None, None, None));

    // While an index key rotation is configured, both tags are written.
    let rotating = served(indexer(true));
    bundle(&mut resource, &facts, &create(json!("delta-tag"), json!({})), &caller(), &rotating).await.unwrap();
    let staged =
        setup.query_one(&format!("SELECT tag__bidx, tag__bidx_next FROM {deployment}.label WHERE tag__bidx_next IS NOT NULL"), &[]).await.unwrap();
    assert!(staged.get::<_, String>(0).starts_with("bidx_v1:i1:") && staged.get::<_, String>(1).starts_with("bidx_v1:i2:"));

    // Defence in depth: a writer without a sealer refuses plaintext for an encrypted column.
    let unsealed = Knobs::default();
    assert_eq!(
        code(bundle(&mut resource, &facts, &create(json!("plain"), json!({"id": "700"})), &caller(), &unsealed).await),
        "WIRE.ENCRYPTION_UNAVAILABLE"
    );
    let leaked: i64 = setup.query_one(&format!("SELECT count(*) FROM {deployment}.label WHERE id=700 OR tag='plain'"), &[]).await.unwrap().get(0);
    assert_eq!(leaked, 0);
    setup.batch_execute(&format!("DROP SCHEMA {deployment} CASCADE")).await.unwrap();
}
