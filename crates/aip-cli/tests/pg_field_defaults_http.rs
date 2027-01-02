//! DEFAULT-01 on PostgreSQL through the real `aip service serve` server: a resource field that declares `default <literal>`,
//! `default now` or `default actor` is filled by the server when a create omits it, before `allow` is judged; a caller cannot
//! supply a field the create does not list; an explicit `null` is never read as "omitted"; and a transition `create` effect gets
//! its omitted defaults too. Every create path that reaches the writer (single create, bundle) is exercised.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

const DB: &str = aip_test_support::test_database_url!();
const ORIGIN: &str = "https://app.example.com";

const APP: &str = r#"
actor Member
enum Phase { DRAFT, LIVE }
resource Member { fields { id: Id; name: Text } rows read when true }

resource Post {
  fields {
    id: Id
    author: Member default actor
    status: Phase default DRAFT
    createdAt: Time default now
    views: Int(0..100) default 0
    tag: Text? default "plain"
    title: Text(1..80)
  }
  rows read when true
  transition publish { from status = DRAFT; to status = LIVE; allow author = actor; create Receipt { post = this.id } }
  expose apply publish { target id; bulk maxRows 1 }
  expose create { allow status = DRAFT and author = actor; fields title, tag }
  expose read { select id, title, tag, status, views; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}

resource Receipt {
  fields { id: Id; post: Post; by: Member default actor; at: Time default now; kind: Text default "published" }
  rows read when true
}

resource Locked {
  fields { id: Id; level: Int default 1; title: Text }
  rows read when true
  expose create { allow level = 2; fields title }
}

resource Choice {
  fields { id: Id; status: Phase default DRAFT; title: Text }
  rows read when true
  expose create { allow status = LIVE; fields title, status }
}

resource Anon {
  fields { id: Id; owner: Member default actor; title: Text }
  rows read when true
  expose create { allow true; fields title }
}
"#;

async fn service(config: &Path, args: &[&str]) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_aip"));
    child.arg("service");
    if args.first() == Some(&"principal") {
        child.arg("principal").arg("--config").arg(config).args(&args[1..]);
    } else {
        child.args(args).arg("--config").arg(config);
    }
    let output = child.env("AIP_TEST_DATABASE", DB).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

async fn post(address: &str, path: &str, headers: &[(&str, &str)], body: &Value) -> Value {
    let text = body.to_string();
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    let mut socket = tokio::net::TcpStream::connect(address).await.expect("connect");
    socket
        .write_all(format!("POST {path} HTTP/1.1\r\nHost: {address}\r\n{extra}Content-Length: {}\r\n\r\n{text}", text.len()).as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(30), socket.read_to_string(&mut response)).await.expect("response deadline").expect("read response");
    let (_, body) = response.split_once("\r\n\r\n").expect("HTTP response");
    serde_json::from_str(body).unwrap_or_else(|_| json!({"raw": body}))
}

struct Server {
    address: String,
    fingerprint: String,
    tokens: Vec<(&'static str, String)>,
    _child: tokio::process::Child,
}

impl Server {
    fn token(&self, subject: &str) -> String {
        self.tokens.iter().find(|(name, _)| *name == subject).map(|(_, token)| token.clone()).unwrap()
    }

    /// `as_subject` None is the anonymous caller.
    async fn apply(&self, as_subject: Option<&str>, key: &str, request: Value) -> Value {
        let bearer = as_subject.map(|subject| format!("Bearer {}", self.token(subject)));
        let mut headers = vec![("x-aip-contract", self.fingerprint.as_str()), ("Origin", ORIGIN)];
        if let Some(bearer) = &bearer {
            headers.push(("Authorization", bearer.as_str()));
        }
        post(&self.address, "/apply", &headers, &json!({"key": key, "request": request})).await
    }

    async fn create(&self, as_subject: Option<&str>, key: &str, resource: &str, values: Value) -> Value {
        self.apply(as_subject, key, json!({"atomic": [{"create": resource, "values": values}]})).await
    }
}

fn code(reply: &Value) -> String {
    reply["error"]["code"].as_str().or_else(|| reply["code"].as_str()).unwrap_or("").to_owned()
}

fn created(reply: &Value) -> bool {
    reply["ok"] == true || (reply.get("error").is_none() && reply.get("code").is_none() && reply.get("raw").is_none())
}

async fn rows(db: &spike_v2_read::OwnedConnection, schema: &str, table: &str) -> Vec<Value> {
    db.query(&format!("SELECT row_to_json(t)::text FROM {schema}.{table} t ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|row| serde_json::from_str(row.get::<_, &str>(0)).unwrap())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn server_owned_field_defaults_are_filled_before_allow_on_every_create_path() {
    let dir = tempfile::tempdir().unwrap();
    let schema = format!("aip_fd_{}", uuid::Uuid::new_v4().simple());
    let config = dir.path().join("service.json");
    let file = dir.path().join("app.aip");
    std::fs::write(&file, APP).unwrap();
    let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let public = private.to_public_key();
    let n = URL_SAFE_NO_PAD.encode(public.n().to_bytes_be());
    let e = URL_SAFE_NO_PAD.encode(public.e().to_bytes_be());
    std::fs::write(dir.path().join("jwks.json"), json!({"keys":[{"kty":"RSA","kid":"current","alg":"RS256","use":"sig","n":n,"e":e}]}).to_string())
        .unwrap();
    std::fs::write(
        &config,
        json!({"schema":schema,"database_url_env":"AIP_TEST_DATABASE","listen":"127.0.0.1:0","wire":"decimal","allowed_origins":[ORIGIN],
            "auth":{"issuer":"https://issuer.example","audience":"aip-api","jwks":{"kind":"file","path":"jwks.json"}}})
        .to_string(),
    )
    .unwrap();
    service(&config, &["init", file.to_str().unwrap()]).await;
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!("INSERT INTO {schema}.member(id,name) VALUES (42,'a'),(99,'b')")).await.unwrap();
    service(&config, &["principal", "bind", "--subject", "user-42", "--actor", "42"]).await;
    service(&config, &["principal", "bind", "--subject", "user-99", "--actor", "99"]).await;

    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some("current".into());
    let der = private.to_pkcs1_der().unwrap();
    let key = EncodingKey::from_rsa_der(der.as_bytes());
    let token_for = |subject: &str| {
        let claims = json!({"iss":"https://issuer.example","aud":"aip-api","sub":subject,"iat":now,"nbf":now,"exp":now+300});
        encode(&header, &claims, &key).unwrap()
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_aip"))
        .args(["service", "serve"])
        .arg(&file)
        .arg("--config")
        .arg(&config)
        .env("AIP_TEST_DATABASE", DB)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    tokio::time::timeout(Duration::from_secs(20), reader.read_line(&mut line)).await.unwrap().unwrap();
    let listening: Value = serde_json::from_str(&line).expect("server started");
    let server = Server {
        address: listening["address"].as_str().unwrap().to_owned(),
        fingerprint: listening["fingerprint"].as_str().unwrap().to_owned(),
        tokens: vec![("user-42", token_for("user-42")), ("user-99", token_for("user-99"))],
        _child: child,
    };

    let outcome = {
        use futures_util::FutureExt;
        std::panic::AssertUnwindSafe(scenario(&server, &db, &schema)).catch_unwind().await
    };
    let _ = db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

async fn scenario(server: &Server, db: &spike_v2_read::OwnedConnection, schema: &str) {
    // 1. Omitted fields are filled: author and createdAt are not in the create's `fields`, status and views are not either.
    let before: String = db.query_one("SELECT clock_timestamp()::text", &[]).await.unwrap().get(0);
    let first = server.create(Some("user-42"), "k1", "Post", json!({"title": "first"})).await;
    assert!(created(&first), "{first}");
    let after: String = db.query_one("SELECT clock_timestamp()::text", &[]).await.unwrap().get(0);
    let posts = rows(db, schema, "post").await;
    assert_eq!(posts.len(), 1, "{posts:?}");
    let post = &posts[0];
    assert_eq!(post["author_id"], 42, "`default actor` is the authenticated caller: {post}");
    assert_eq!(post["status"], "DRAFT", "{post}");
    assert_eq!(post["views"], 0, "{post}");
    assert_eq!(post["tag"], "plain", "a nullable field with a default is filled when omitted: {post}");
    let created_at = post["created_at"].as_str().expect("created_at").to_owned();
    let inside: bool = db
        .query_one("SELECT ($1::text)::timestamptz BETWEEN ($2::text)::timestamptz AND ($3::text)::timestamptz", &[&created_at, &before, &after])
        .await
        .unwrap()
        .get(0);
    assert!(inside, "`default now` is the server's clock at the create: {created_at} not in {before}..{after}");

    // A different caller gets their own identity, never the first caller's.
    let second = server.create(Some("user-99"), "k2", "Post", json!({"title": "second"})).await;
    assert!(created(&second), "{second}");
    assert_eq!(rows(db, schema, "post").await[1]["author_id"], 99);

    // 2. `allow` sees the defaulted row. Post.allow reads status and author and passes; Locked.allow reads level and refuses.
    let locked = server.create(Some("user-42"), "k3", "Locked", json!({"title": "no"})).await;
    assert_eq!(code(&locked), "WIRE.FORBIDDEN", "allow judges the defaulted level = 1 and refuses: {locked}");
    assert!(rows(db, schema, "locked").await.is_empty(), "a refused create leaves no row");

    // 3. A caller cannot supply a field the create does not list.
    for (field, value) in [("author", json!("99")), ("createdAt", json!("2020-01-01T00:00:00Z")), ("status", json!("LIVE")), ("views", json!(50))] {
        let forged = server.create(Some("user-42"), &format!("forge-{field}"), "Post", json!({"title": "forged", field: value})).await;
        assert_eq!(code(&forged), "WIRE.FIELD_NOT_EXPOSED", "{field}: {forged}");
    }
    assert_eq!(rows(db, schema, "post").await.len(), 2, "no forged create stored a row");

    // 4. A listed defaulted field is a choice: omitted it takes the default, supplied it replaces it, and allow sees the result.
    let omitted = server.create(Some("user-42"), "k4", "Choice", json!({"title": "c"})).await;
    assert_eq!(code(&omitted), "WIRE.FORBIDDEN", "omitted status = DRAFT and allow wants LIVE: {omitted}");
    let chosen = server.create(Some("user-42"), "k5", "Choice", json!({"title": "c", "status": "LIVE"})).await;
    assert!(created(&chosen), "{chosen}");
    assert_eq!(rows(db, schema, "choice").await[0]["status"], "LIVE");

    // 5. An explicit null is never read as omitted. A non-nullable defaulted field refuses it; a nullable one stores it.
    let null_status = server.create(Some("user-42"), "k6", "Choice", json!({"title": "c", "status": null})).await;
    assert_eq!(code(&null_status), "WIRE.BAD_VALUE", "{null_status}");
    assert_eq!(rows(db, schema, "choice").await.len(), 1, "the refused null stored nothing");
    let null_tag = server.create(Some("user-42"), "k7", "Post", json!({"title": "no tag", "tag": null})).await;
    assert!(created(&null_tag), "{null_tag}");
    let posts = rows(db, schema, "post").await;
    assert_eq!(posts[2]["tag"], Value::Null, "an explicit null is stored as null, not replaced by the default: {}", posts[2]);
    let given_tag = server.create(Some("user-42"), "k8", "Post", json!({"title": "tagged", "tag": "mine"})).await;
    assert!(created(&given_tag), "{given_tag}");
    assert_eq!(rows(db, schema, "post").await[3]["tag"], "mine");

    // 6. The bundle create path fills the same way, for every create in the request, atomically.
    let bundle = server
        .apply(
            Some("user-99"),
            "k9",
            json!({"atomic": [{"create": "Post", "values": {"title": "b1"}}, {"create": "Post", "values": {"title": "b2"}}]}),
        )
        .await;
    assert!(created(&bundle), "{bundle}");
    let posts = rows(db, schema, "post").await;
    assert_eq!(posts.len(), 6);
    assert!(posts[4..].iter().all(|p| p["author_id"] == 99 && p["status"] == "DRAFT" && p["views"] == 0), "{posts:?}");

    // 7. A create with no authenticated actor is refused when it needs `default actor`; it never stores a null author.
    let anonymous = server.create(None, "k10", "Anon", json!({"title": "who"})).await;
    assert!(!created(&anonymous), "{anonymous}");
    assert!(rows(db, schema, "anon").await.is_empty(), "no row without an actor");
    let signed = server.create(Some("user-42"), "k11", "Anon", json!({"title": "me"})).await;
    assert!(created(&signed), "{signed}");
    assert_eq!(rows(db, schema, "anon").await[0]["owner_id"], 42);

    // 8. A transition `create` effect that omits `by`, `at` and `kind` gets the defaults.
    let target = posts[0]["id"].as_i64().unwrap().to_string();
    let before: String = db.query_one("SELECT clock_timestamp()::text", &[]).await.unwrap().get(0);
    let published = server.apply(Some("user-42"), "k12", json!({"apply": "Post.publish", "target": {"ids": [target]}})).await;
    assert!(created(&published), "{published}");
    let after: String = db.query_one("SELECT clock_timestamp()::text", &[]).await.unwrap().get(0);
    let receipts = rows(db, schema, "receipt").await;
    assert_eq!(receipts.len(), 1, "{receipts:?}");
    assert_eq!(receipts[0]["by_id"], 42, "the effect's `default actor` is the transition's caller: {}", receipts[0]);
    assert_eq!(receipts[0]["kind"], "published");
    let at = receipts[0]["at"].as_str().unwrap().to_owned();
    let inside: bool = db
        .query_one("SELECT ($1::text)::timestamptz BETWEEN ($2::text)::timestamptz AND ($3::text)::timestamptz", &[&at, &before, &after])
        .await
        .unwrap()
        .get(0);
    assert!(inside, "{at} not in {before}..{after}");
}
