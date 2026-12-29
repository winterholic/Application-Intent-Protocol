//! Ordinary mapped profile lifecycle using the real product verifier with a
//! dedicated local issuer key/JWKS fixture. Token renewal is issuer-side, not
//! password login, refresh-cookie, logout, external OIDC or account provisioning.
use aip_auth::{AuthenticatorImpl, Config, JwksSource};
use aip_definition::{digest, load_str, Form};
use aip_read::{connect_owned_with_url, id_wire::IdWire, sqlgen};
use aip_transport::server::{listen_with_authenticator_and_deployment, DeploymentFence, Server, ServerOptions};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use jsonwebtoken::{encode, Algorithm, EncodingKey, Header};
use rand::thread_rng;
use rsa::{pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts, RsaPrivateKey};
use serde_json::{json, Value};
use std::{sync::Arc, time::{Duration, SystemTime, UNIX_EPOCH}};

const DB: &str = aip_test_support::test_database_url!();
const ISSUER: &str = "https://profile-fixture.example";
const AUDIENCE: &str = "aip-profile-fixture";
const SUBJECT: &str = "ordinary-resident";
const SOURCE: &str = r#"
resource Resident {
  fields { id: Id; displayName: Text(1..40); locale: Text(2..12) }
  rows read when id = actor
  transition revise { allow id = actor; from true; patch displayName, locale }
  expose apply revise { target id; bulk maxRows 1 }
  expose read { select id, displayName, locale; sort id; budget { rows 4; depth 1; deadline 2s; cost 100 } }
}
actor Resident
"#;

struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        if let Ok(thread) = std::thread::Builder::new().name("mapped-profile-cleanup".into()).spawn(move || {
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

fn issuer_fixture() -> (tempfile::TempDir, Config, EncodingKey) {
    let dir = tempfile::tempdir().unwrap();
    let private = RsaPrivateKey::new(&mut thread_rng(), 2048).unwrap();
    let public = private.to_public_key();
    let path = dir.path().join("profile-fixture-jwks.json");
    let jwks = json!({"keys":[{"kty":"RSA","kid":"profile-fixture","alg":"RS256","use":"sig",
        "n":URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]});
    std::fs::write(&path, jwks.to_string()).unwrap();
    let key = EncodingKey::from_rsa_der(private.to_pkcs1_der().unwrap().as_bytes());
    let config = Config { issuer: ISSUER.into(), audience: AUDIENCE.into(), jwks: JwksSource::File { path }, provisioning: Default::default() };
    (dir, config, key)
}

fn issue(key: &EncodingKey, lifetime: i64) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some("profile-fixture".into());
    encode(&header, &json!({"iss":ISSUER,"aud":AUDIENCE,"sub":SUBJECT,"iat":now,"nbf":now,"exp":now+lifetime}), key).unwrap()
}

async fn start(config: Config, facts: &Value, schema: &str) -> Server {
    let auth = AuthenticatorImpl::new(config, DB.into(), schema.into()).await.expect("actual fixture verifier");
    listen_with_authenticator_and_deployment(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        DB.into(),
        None,
        ServerOptions::default(),
        false,
        Arc::new(auth),
        Some(DeploymentFence::new(schema.to_owned(), digest(facts)).unwrap()),
    )
    .await.unwrap()
}

async fn post(http: &reqwest::Client, server: &Server, fp: &str, token: &str, path: &str, body: Value) -> Value {
    let mut request = http.post(format!("http://{}{path}", server.address)).bearer_auth(token)
        .header("content-type","application/json").body(body.to_string());
    if path != "/session" {
        request = request.header("x-aip-contract",fp);
    }
    let response = request.send().await.expect("ordinary fixture HTTP request");
    let answer: Value = serde_json::from_str(&response.text().await.expect("ordinary fixture HTTP reply")).unwrap();
    assert_eq!(answer["ok"],true,"{path}: {answer}");
    answer
}

async fn session(http: &reqwest::Client, server: &Server, fp: &str, token: &str) {
    let session = post(http,server,fp,token,"/session",json!({})).await;
    assert_eq!(session["principal"]["actorId"],"42");
    assert!(session["remainingMs"].as_u64().is_some_and(|ms| ms > 0));
}

async fn profile(http: &reqwest::Client, server: &Server, fp: &str, token: &str) -> Value {
    post(http,server,fp,token,"/read",json!({"query":{"read":"Resident","select":["id","displayName","locale"],"sort":[{"field":"id"}]}}))
        .await["rows"].clone()
}

async fn stored(db: &tokio_postgres::Client, schema: &str) -> Vec<(i64,String,String)> {
    db.query(&format!("SELECT id,display_name,locale FROM {schema}.resident ORDER BY id"), &[]).await.unwrap()
        .iter().map(|row| (row.get(0),row.get(1),row.get(2))).collect()
}

#[tokio::test]
async fn ordinary_mapped_profile_edit_and_issuer_renewal_survive_listener_restart() {
    let facts = load_str(SOURCE,Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_mapped_profile_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = Cleanup(schema.clone());
    let (_keys, config, key) = issuer_fixture();
    aip_migrate::init_with_wire(DB,&schema,&facts,"safe").await.unwrap();
    let db = connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.resident(id,display_name,locale) VALUES (42,'Ceramic reader','ko-KR'),(43,'Paper reader','en-GB');
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES ('{ISSUER}','{SUBJECT}',42)"
    )).await.unwrap();
    let fp = aip_sdk_gen::contract_fingerprint_with_all_extensions(&facts,IdWire::SafeNumber);
    let server = start(config.clone(),&facts,&schema).await;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let token = issue(&key,120);

    // Actual product JWT verification and durable mapping; no injected token
    // decoder/identity provider. The normal profile read follows declared policy.
    session(&http,&server,&fp,&token).await;
    assert_eq!(profile(&http,&server,&fp,&token).await,json!([{"id":42,"displayName":"Ceramic reader","locale":"ko-KR"}]));
    let request = json!({"apply":"Resident.revise","target":{"ids":[42]},"values":{"displayName":"Ceramic and paper"}});
    let edited = post(&http,&server,&fp,&token,"/apply",json!({"key":"profile-revision","request":request})).await;
    assert_eq!(edited["changed"],json!([42]),"{edited}");
    let expected = json!([{"id":42,"displayName":"Ceramic and paper","locale":"ko-KR"}]);
    assert_eq!(profile(&http,&server,&fp,&token).await,expected);
    assert_eq!(stored(&db,&schema).await,vec![(42,"Ceramic and paper".into(),"ko-KR".into()),(43,"Paper reader".into(),"en-GB".into())]);
    server.shutdown().await.unwrap();
    drop(http);
    drop(db);

    // A new actual verifier/listener and freshly signed issuer token for the
    // same approved subject. This is not a service password/refresh endpoint.
    let server = start(config,&facts,&schema).await;
    let http = reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap();
    let renewed = issue(&key,240);
    assert!(renewed != token, "fixture issuer must produce a distinct token");
    session(&http,&server,&fp,&renewed).await;
    assert_eq!(profile(&http,&server,&fp,&renewed).await,expected);
    let replay = post(&http,&server,&fp,&renewed,"/apply",json!({"key":"profile-revision","request":request})).await;
    assert_eq!(replay["replayed"],true,"{replay}");
    assert_eq!(replay["changed"],edited["changed"]);

    let db = connect_owned_with_url(DB).await.unwrap();
    assert_eq!(stored(&db,&schema).await,vec![(42,"Ceramic and paper".into(),"ko-KR".into()),(43,"Paper reader".into(),"en-GB".into())]);
    let principal = db.query_one(&format!("SELECT issuer,subject,actor_id,enabled,min_iat FROM {schema}.aip_principals"), &[]).await.unwrap();
    assert_eq!((principal.get::<_,String>(0),principal.get::<_,String>(1),principal.get::<_,i64>(2),principal.get::<_,bool>(3),principal.get::<_,i64>(4)),
               (ISSUER.to_owned(),SUBJECT.to_owned(),42,true,0));
    server.shutdown().await.unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
}
