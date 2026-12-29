//! Independent ordinary gallery contribution lifecycle, real PostgreSQL and
//! product HTTP listener. Injected fixture identity is not an account/login test;
//! no worker, UI, external provider or SDK evidence is implied.
use aip_definition::{digest, load_str, Form};
use aip_read::{connect_owned_with_url, id_wire::IdWire, sqlgen};
use aip_transport::{
    auth::{AuthError, Authenticator, Session},
    server::{listen_with_authenticator_and_deployment, DeploymentFence, Server, ServerOptions},
};
use serde_json::{json, Value};
use std::{future::Future, pin::Pin, sync::Arc, time::Duration};

const DB: &str = aip_test_support::test_database_url!();
const SOURCE: &str = r#"
resource Staff { fields { id: Id } rows read when true }
actor Staff
resource Gallery {
  fields { id: Id; curator: Staff }
  rows read when true
}
resource Enrollment {
  fields { id: Id; gallery: Gallery; member: Staff; active: Bool }
  rows read when gallery.curator = actor or member = actor
  unique gallery, member
  expose create { allow gallery.curator = actor and active = false; fields gallery, member, active }
  transition approve { allow gallery.curator = actor; from active = false; to active = true }
  expose apply approve { target id; bulk maxRows 1 }
}
predicate contributes(g: Gallery, m: Staff) = exists Enrollment where gallery = g and member = m and active = true
resource ExhibitNote {
  fields { id: Id; gallery: Gallery; author: Staff; title: Text(1..60); phase: Text(1..12) }
  rows read when author = actor or gallery.curator = actor or (phase = "published" and contributes(gallery, actor))
  expose create { allow author = actor and phase = "draft" and contributes(this.gallery, this.author); fields gallery, author, title, phase }
  transition revise { allow author = actor and contributes(this.gallery, this.author); from phase = "draft"; patch title }
  transition submit { allow author = actor and contributes(this.gallery, this.author); from phase = "draft"; to phase = "ready" }
  transition publish { allow gallery.curator = actor and contributes(this.gallery, this.author); from phase = "ready"; to phase = "published" }
  expose apply revise { target id; bulk maxRows 1 }
  expose apply submit { target id; bulk maxRows 1 }
  expose compose { bulk maxRows 1; transitions publish; create DisplayCard from gallery, author, title }
  expose read { select id, gallery, author, title, phase; sort id; budget { rows 10; depth 2; deadline 2s; cost 1000 } }
}
resource DisplayCard {
  fields { id: Id; gallery: Gallery; author: Staff; title: Text(1..60) }
  rows read when gallery.curator = actor or contributes(gallery, actor)
  expose create { allow gallery.curator = actor; fields gallery, author, title }
  expose read { select id, gallery, author, title; sort id; budget { rows 10; depth 2; deadline 2s; cost 1000 } }
}
"#;

struct FixtureIdentity;
impl Authenticator for FixtureIdentity {
    fn verify_session<'a>(&'a self, token: &'a str) -> Pin<Box<dyn Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let actor = match token {
                "curator" => 1,
                "writer" => 2,
                "visitor" => 3,
                _ => return Err(AuthError::BadSignature),
            };
            Session::new(actor, i64::MAX)
        })
    }
}

struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        if let Ok(thread) = std::thread::Builder::new().name("gallery-test-cleanup".into()).spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = connect_owned_with_url(DB).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        }) {
            let _ = thread.join();
        }
    }
}

async fn start(facts: &Value, schema: &str) -> Server {
    listen_with_authenticator_and_deployment(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        DB.into(),
        None,
        ServerOptions::default(),
        false,
        Arc::new(FixtureIdentity),
        Some(DeploymentFence::new(schema.to_owned(), digest(facts)).unwrap()),
    )
    .await
    .unwrap()
}

async fn post(http: &reqwest::Client, server: &Server, fp: &str, actor: &str, path: &str, body: Value) -> Value {
    let response = http
        .post(format!("http://{}{path}", server.address))
        .bearer_auth(actor)
        .header("x-aip-contract", fp)
        .json(&body)
        .send()
        .await
        .unwrap();
    let answer: Value = response.json().await.unwrap();
    assert_eq!(answer["ok"], true, "{actor} {path}: {answer}");
    answer
}

async fn apply(http: &reqwest::Client, server: &Server, fp: &str, actor: &str, key: &str, request: Value) -> Value {
    post(http, server, fp, actor, "/apply", json!({"key":key,"request":request})).await
}

async fn notes(http: &reqwest::Client, server: &Server, fp: &str, actor: &str) -> Value {
    post(http, server, fp, actor, "/read", json!({"query":{"read":"ExhibitNote","select":["id","gallery","author","title","phase"],"sort":[{"field":"id"}]}}))
        .await["rows"].clone()
}

async fn cards(http: &reqwest::Client, server: &Server, fp: &str, actor: &str) -> Value {
    post(http, server, fp, actor, "/read", json!({"query":{"read":"DisplayCard","select":["id","gallery","author","title"],"sort":[{"field":"id"}]}}))
        .await["rows"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn approved_contribution_and_atomic_publication_survive_listener_restart() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_gallery_publication_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = Cleanup(schema.clone());
    aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
    let db = connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.staff(id) VALUES (1),(2),(3);
         INSERT INTO {schema}.gallery(id,curator_id) VALUES (10,1)"
    ))
    .await
    .unwrap();
    let fp = aip_sdk_gen::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let server = start(&facts, &schema).await;

    // The curator records two ordinary approved contributions through the
    // actual API; the seed contains only staff and gallery, no membership.
    for (member, key) in [(2, "writer"), (3, "visitor")] {
        let created = apply(&http, &server, &fp, "curator", &format!("enroll-{key}"),
                            json!({"atomic":[{"create":"Enrollment","values":{"gallery":10,"member":member,"active":false}}]})).await;
        let enrollment = created["created"][0]["id"].clone();
        assert!(enrollment.is_i64(), "{created}");
        apply(&http, &server, &fp, "curator", &format!("approve-{key}"),
              json!({"apply":"Enrollment.approve","target":{"ids":[enrollment]}})).await;
    }
    let members: Vec<(i64, bool)> = db.query(&format!("SELECT member_id,active FROM {schema}.enrollment ORDER BY member_id"), &[])
        .await.unwrap().iter().map(|r| (r.get(0),r.get(1))).collect();
    assert_eq!(members, vec![(2,true),(3,true)]);

    let created = apply(&http, &server, &fp, "writer", "draft",
                        json!({"atomic":[{"create":"ExhibitNote","values":{"gallery":10,"author":2,"title":"Glass study","phase":"draft"}}]})).await;
    let note = created["created"][0]["id"].clone();
    assert!(note.is_i64(), "{created}");
    assert_eq!(notes(&http, &server, &fp, "writer").await,
               json!([{"id":note,"gallery":10,"author":2,"title":"Glass study","phase":"draft"}]));
    apply(&http, &server, &fp, "writer", "revise",
          json!({"apply":"ExhibitNote.revise","target":{"ids":[note]},"values":{"title":"Glass and light"}})).await;
    apply(&http, &server, &fp, "writer", "submit",
          json!({"apply":"ExhibitNote.submit","target":{"ids":[note]}})).await;
    assert_eq!(notes(&http, &server, &fp, "curator").await,
               json!([{"id":note,"gallery":10,"author":2,"title":"Glass and light","phase":"ready"}]));
    assert_eq!(cards(&http, &server, &fp, "visitor").await, json!([]));

    // Standard compose creates a display snapshot with the exact revised
    // values and advances the original note in one transaction.
    let publish = json!({"compose":"ExhibitNote","targets":{"ids":[note]},"steps":[
        {"transition":"publish"},
        {"create":"DisplayCard","values":{"gallery":{"item":"gallery"},"author":{"item":"author"},"title":{"item":"title"}}}
    ]});
    let published = apply(&http, &server, &fp, "curator", "publish", publish.clone()).await;
    assert_eq!(published["applied"][0]["changed"], json!([note]), "{published}");
    let card = published["created"][0]["id"].clone();
    assert!(card.is_i64(), "{published}");
    let expected_notes = json!([{"id":note,"gallery":10,"author":2,"title":"Glass and light","phase":"published"}]);
    let expected_cards = json!([{"id":card,"gallery":10,"author":2,"title":"Glass and light"}]);
    assert_eq!(notes(&http, &server, &fp, "visitor").await, expected_notes);
    assert_eq!(cards(&http, &server, &fp, "visitor").await, expected_cards);
    server.shutdown().await.unwrap();
    drop(http);
    drop(db);

    // A fresh server and HTTP connection have no previous in-memory result.
    // Replaying the same committed publish key returns the same card ID.
    let server = start(&facts, &schema).await;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let replay = apply(&http, &server, &fp, "curator", "publish", publish).await;
    assert_eq!(replay["replayed"], true, "{replay}");
    assert_eq!(replay["created"], published["created"]);
    assert_eq!(notes(&http, &server, &fp, "visitor").await, expected_notes);
    assert_eq!(cards(&http, &server, &fp, "visitor").await, expected_cards);

    // Compare fresh served results with physical committed SQL rows, not
    // the HTTP write receipt alone.
    let db = connect_owned_with_url(DB).await.unwrap();
    let stored_notes: Vec<Value> = db.query(&format!("SELECT id,gallery_id,author_id,title,phase FROM {schema}.exhibit_note ORDER BY id"), &[])
        .await.unwrap().iter().map(|r| json!({"id":r.get::<_,i64>(0),"gallery":r.get::<_,i64>(1),"author":r.get::<_,i64>(2),
            "title":r.get::<_,String>(3),"phase":r.get::<_,String>(4)})).collect();
    let stored_cards: Vec<Value> = db.query(&format!("SELECT id,gallery_id,author_id,title FROM {schema}.display_card ORDER BY id"), &[])
        .await.unwrap().iter().map(|r| json!({"id":r.get::<_,i64>(0),"gallery":r.get::<_,i64>(1),"author":r.get::<_,i64>(2),
            "title":r.get::<_,String>(3)})).collect();
    assert_eq!(json!(stored_notes), expected_notes);
    assert_eq!(json!(stored_cards), expected_cards);
    server.shutdown().await.unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
