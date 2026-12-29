//! Ordinary application-data closure with a declared bounded delete effect.
//! This is not authentication account deletion, moderation UI, or a security
//! behavior test. Only approved fixture owners invoke native standard actions.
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
resource Maker { fields { id: Id } rows read when true }
actor Maker
resource StudioProfile {
  fields { id: Id; owner: Maker; label: Text(1..40); closing: Bool }
  rows read when owner = actor
  transition requestClosure { allow owner = actor; from closing = false; to closing = true }
  transition finishClosure {
    allow owner = actor
    from closing = true
    delete
    delete many WorkDraft maxRows 4 where profile = this.id
  }
  expose apply requestClosure { target id; bulk maxRows 2 }
  expose apply finishClosure { target id; bulk maxRows 2 }
  expose read { select id, label, closing; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
resource WorkDraft {
  fields { id: Id; owner: Maker; profile: StudioProfile?; caption: Text(1..40) }
  rows read when owner = actor
  expose read { select id, profile, caption; sort id; budget { rows 10; depth 2; deadline 2s; cost 1000 } }
}
"#;

struct FixtureIdentity;
impl Authenticator for FixtureIdentity {
    fn verify_session<'a>(&'a self, token: &'a str) -> Pin<Box<dyn Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let actor = match token {
                "maker-one" => 1,
                "maker-two" => 2,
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
        if let Ok(thread) = std::thread::Builder::new().name("studio-test-cleanup".into()).spawn(move || {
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

async fn apply(http: &reqwest::Client, server: &Server, fp: &str, key: &str, request: Value) -> Value {
    post(http, server, fp, "maker-one", "/apply", json!({"key":key,"request":request})).await
}

async fn profiles(http: &reqwest::Client, server: &Server, fp: &str, actor: &str) -> Value {
    post(http, server, fp, actor, "/read", json!({"query":{"read":"StudioProfile","select":["id","label","closing"],"sort":[{"field":"id"}]}}))
        .await["rows"].clone()
}

async fn drafts(http: &reqwest::Client, server: &Server, fp: &str, actor: &str) -> Value {
    post(http, server, fp, actor, "/read", json!({"query":{"read":"WorkDraft","select":["id","profile","caption"],"sort":[{"field":"id"}]}}))
        .await["rows"].clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn approved_bulk_profile_closure_removes_only_declared_drafts_and_replays_after_restart() {
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_studio_closure_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = Cleanup(schema.clone());
    aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
    let db = connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.maker(id) VALUES (1),(2);
         INSERT INTO {schema}.studio_profile(id,owner_id,label,closing) VALUES
           (11,1,'ceramics',false),(12,1,'woodwork',false),(13,1,'ink',false),(21,2,'paper',false);
         INSERT INTO {schema}.work_draft(id,owner_id,profile_id,caption) VALUES
           (101,1,11,'bowl'),(102,1,11,'vase'),(103,1,12,'stool'),(104,1,12,'shelf'),
           (105,1,13,'sketch'),(106,1,NULL,'unassigned'),(201,2,21,'fold')"
    ))
    .await
    .unwrap();
    let fp = aip_sdk_gen::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let server = start(&facts, &schema).await;

    assert_eq!(profiles(&http,&server,&fp,"maker-one").await, json!([
        {"id":11,"label":"ceramics","closing":false},{"id":12,"label":"woodwork","closing":false},{"id":13,"label":"ink","closing":false}
    ]));
    assert_eq!(drafts(&http,&server,&fp,"maker-one").await, json!([
        {"id":101,"profile":11,"caption":"bowl"},{"id":102,"profile":11,"caption":"vase"},
        {"id":103,"profile":12,"caption":"stool"},{"id":104,"profile":12,"caption":"shelf"},
        {"id":105,"profile":13,"caption":"sketch"},{"id":106,"profile":null,"caption":"unassigned"}
    ]));
    // Two profile closures are requested together, but the third profile
    // and all draft rows are untouched until an explicit finish action.
    let requested = apply(&http,&server,&fp,"request-closure",
                          json!({"apply":"StudioProfile.requestClosure","target":{"ids":[11,12]}})).await;
    assert_eq!(requested["changed"], json!([11,12]), "{requested}");
    assert_eq!(profiles(&http,&server,&fp,"maker-one").await, json!([
        {"id":11,"label":"ceramics","closing":true},{"id":12,"label":"woodwork","closing":true},{"id":13,"label":"ink","closing":false}
    ]));
    let draft_count: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.work_draft"), &[]).await.unwrap().get(0);
    assert_eq!(draft_count, 7);

    // Exactly four dependent rows across the two selected profiles: the
    // declared effect's total bound, not a bound per parent.
    let finish = json!({"apply":"StudioProfile.finishClosure","target":{"ids":[11,12]}});
    let receipt = apply(&http,&server,&fp,"finish-closure",finish.clone()).await;
    assert_eq!(receipt["changed"], json!([11,12]), "{receipt}");
    assert_eq!(receipt["unchanged"], json!([]), "{receipt}");
    assert_eq!(receipt["tags"], json!(["StudioProfile","WorkDraft"]), "{receipt}");
    let own_profiles = json!([{"id":13,"label":"ink","closing":false}]);
    let own_drafts = json!([{"id":105,"profile":13,"caption":"sketch"},{"id":106,"profile":null,"caption":"unassigned"}]);
    let other_profiles = json!([{"id":21,"label":"paper","closing":false}]);
    let other_drafts = json!([{"id":201,"profile":21,"caption":"fold"}]);
    assert_eq!(profiles(&http,&server,&fp,"maker-one").await, own_profiles);
    assert_eq!(drafts(&http,&server,&fp,"maker-one").await, own_drafts);
    assert_eq!(profiles(&http,&server,&fp,"maker-two").await, other_profiles);
    assert_eq!(drafts(&http,&server,&fp,"maker-two").await, other_drafts);

    server.shutdown().await.unwrap();
    drop(http);
    drop(db);
    let server = start(&facts,&schema).await;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let replay = apply(&http,&server,&fp,"finish-closure",finish).await;
    assert_eq!(replay["replayed"], true, "{replay}");
    for field in ["changed","unchanged","tags"] {
        assert_eq!(replay[field], receipt[field], "{replay}");
    }
    assert_eq!(profiles(&http,&server,&fp,"maker-one").await, own_profiles);
    assert_eq!(drafts(&http,&server,&fp,"maker-one").await, own_drafts);
    assert_eq!(profiles(&http,&server,&fp,"maker-two").await, other_profiles);
    assert_eq!(drafts(&http,&server,&fp,"maker-two").await, other_drafts);

    let db = connect_owned_with_url(DB).await.unwrap();
    let physical_profiles: Vec<(i64,i64,String,bool)> = db.query(
        &format!("SELECT id,owner_id,label,closing FROM {schema}.studio_profile ORDER BY id"), &[]).await.unwrap()
        .iter().map(|r| (r.get(0),r.get(1),r.get(2),r.get(3))).collect();
    assert_eq!(physical_profiles, vec![(13,1,"ink".into(),false),(21,2,"paper".into(),false)]);
    let physical_drafts: Vec<(i64,i64,Option<i64>,String)> = db.query(
        &format!("SELECT id,owner_id,profile_id,caption FROM {schema}.work_draft ORDER BY id"), &[]).await.unwrap()
        .iter().map(|r| (r.get(0),r.get(1),r.get(2),r.get(3))).collect();
    assert_eq!(physical_drafts, vec![(105,1,Some(13),"sketch".into()),(106,1,None,"unassigned".into()),(201,2,Some(21),"fold".into())]);
    let identities: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.maker"), &[]).await.unwrap().get(0);
    assert_eq!(identities, 2, "closing domain profiles does not delete actor identities");
    server.shutdown().await.unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
