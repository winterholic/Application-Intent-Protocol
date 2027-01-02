//! CL-AUTHNET A0: what the product does today when an external identity provider (IdP) and the built-in account provider
//! (`accounts`) run in one service, and whether every credential kind reaches the same authorization outcome.
//!
//! Two questions, both answered against a real `aip service serve` process and a real PostgreSQL database with locally generated keys
//! (no network):
//!
//! 1. Namespace: built-in tokens carry `iss = auth.issuer`, so built-in accounts and the configured IdP share one `(issuer, subject)`
//!    space. `external_key_tokens_never_resolve_to_a_built_in_account` and `built_in_key_tokens_cannot_claim_an_external_subject`
//!    pin the behaviour in both directions, in token mode, in cookie mode and through an API-key-bound principal.
//! 2. Equivalence: for the same actor and roles, an IdP JWT, a built-in access token, a server-session cookie and an API key give the
//!    same answer for a read, a transition and a job enqueue, and the same refusal after expiry, revocation (`min_iat`), a disabled
//!    principal and a role change. The matrix each test prints (`--nocapture`) is recorded in the CL-AUTHNET evidence file.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, pkcs8::EncodePrivateKey, pkcs8::LineEnding, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

const DB: &str = aip_test_support::test_database_url!();
const ORIGIN: &str = "https://app.example.com";
const ISSUER: &str = "https://issuer.example";
const AUDIENCE: &str = "aip-api";
const PASSWORD: &str = "correct horse battery";
const APP: &str = r#"
resource Member {
  fields { id: Id; email: Text; name: Text; role: Text? }
  rows read when true
  expose read { select id, name; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
actor Member
resource Note {
  fields { id: Id; owner: Member; body: Text; done: Bool }
  rows read when owner = actor
  transition close { from done = false; allow owner = actor; to done = true }
  expose apply close { target id; bulk maxRows 1 }
  expose read { select id, body, done; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Secret {
  fields { id: Id; body: Text }
  rows read when actor.role = "staff"
  expose read { select id, body; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
operation job gate {
  input {}
  output { length: Int }
  allow actor.role = "staff"
  effect none
  deadline 2s
  implementation "compute.length"
}
"#;
const COMPUTE: &str = "async def length(input, ctx):\n    return {\"length\": 1}\n";

struct Reply {
    status: u16,
    body: Value,
}

async fn http(address: &str, path: &str, headers: &[(&str, &str)], body: &Value) -> Reply {
    let text = body.to_string();
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    let mut socket = tokio::net::TcpStream::connect(address).await.expect("connect");
    socket
        .write_all(format!("POST {path} HTTP/1.1\r\nHost: {address}\r\n{extra}Content-Length: {}\r\n\r\n{text}", text.len()).as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(30), socket.read_to_string(&mut response)).await.expect("response deadline").expect("read response");
    let (head, body) = response.split_once("\r\n\r\n").expect("HTTP response");
    let status = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    Reply { status, body: serde_json::from_str(body).unwrap_or(Value::Null) }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn claims(token: &str) -> Value {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap()).unwrap()
}

/// How a credential reaches the service.
#[derive(Clone)]
enum Credential {
    /// `Authorization: Bearer <value>`: an IdP JWT, a built-in access token, an API key.
    Bearer(String),
    /// A server-session cookie with the marker header (cookie mode).
    Cookie(String),
    /// No credential at all.
    Anonymous,
}

struct Fixture {
    _dir: tempfile::TempDir,
    schema: String,
    infra: String,
    config: PathBuf,
    child: Option<tokio::process::Child>,
    address: String,
    fingerprint: String,
    db: spike_v2_read::OwnedConnection,
    external_key: RsaPrivateKey,
    signing_key: Option<RsaPrivateKey>,
    cookie_mode: bool,
    /// Every request sent so far, so an idempotency key is never reused across steps.
    counter: std::sync::atomic::AtomicU64,
}

impl Fixture {
    /// `accounts` is merged over a base declaration (token mode, open signup, API keys on).
    async fn start(accounts: Value) -> Self {
        let cookie_mode = accounts.get("session").and_then(|session| session.get("mode")) == Some(&json!("cookie"));
        let dir = tempfile::tempdir().unwrap();
        let schema = format!("aip_authnet_{}", uuid::Uuid::new_v4().simple());
        let infra = aip_execution::infrastructure_schema(&schema).unwrap();
        let file = dir.path().join("app.aip");
        std::fs::write(&file, APP).unwrap();
        let external_key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let signing = (!cookie_mode).then(|| RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap());
        let jwk = |kid: &str, key: &RsaPrivateKey| {
            let public = key.to_public_key();
            json!({"kty":"RSA","kid":kid,"alg":"RS256","use":"sig","n":URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())})
        };
        // The IdP's key and the service's own key are the two entries of the one JWKS the verifier trusts.
        let mut keys = vec![jwk("ext", &external_key)];
        if let Some(signing) = &signing {
            std::fs::write(dir.path().join("signing.pem"), signing.to_pkcs8_pem(LineEnding::LF).unwrap().as_bytes()).unwrap();
            keys.push(jwk("acct", signing));
        }
        std::fs::write(dir.path().join("jwks.json"), json!({"keys": keys}).to_string()).unwrap();
        std::fs::create_dir(dir.path().join("extensions")).unwrap();
        std::fs::write(dir.path().join("extensions").join("compute.py"), COMPUTE).unwrap();
        let mut declaration = json!({
            "actor": "Member", "signup": "open",
            "actor_fields": {"email": "email", "display_name": "name"},
            "api_keys": {"enabled": true},
            "rate_limit": {"per_email_per_minute": 1000},
        });
        if !cookie_mode {
            declaration["signing_key_file"] = json!("signing.pem");
            declaration["kid"] = json!("acct");
        }
        for (key, value) in accounts.as_object().unwrap() {
            declaration[key] = value.clone();
        }
        let config = dir.path().join("service.json");
        let service = json!({
            "schema": schema, "database_url_env": "AIP_TEST_DATABASE", "listen": "127.0.0.1:0", "wire": "decimal", "rate_limit": null,
            "allowed_origins": [ORIGIN],
            "auth": {"issuer": ISSUER, "audience": AUDIENCE, "jwks": {"kind": "file", "path": "jwks.json"}},
            "workers": {"directory": "extensions", "language": "python"},
            "accounts": declaration,
        });
        std::fs::write(&config, service.to_string()).unwrap();
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        let mut fixture = Self {
            _dir: dir,
            schema,
            infra,
            config,
            child: None,
            address: String::new(),
            fingerprint: String::new(),
            db,
            external_key,
            signing_key: signing,
            cookie_mode,
            counter: std::sync::atomic::AtomicU64::new(0),
        };
        fixture.cli(&["init", file.to_str().unwrap()]).await;
        fixture.cli(&["provision"]).await;
        fixture.restart(&file).await;
        fixture
    }

    async fn restart(&mut self, file: &Path) {
        if let Some(child) = self.child.take() {
            stop(child).await;
        }
        let mut child = Command::new(env!("CARGO_BIN_EXE_aip"))
            .args(["service", "serve"])
            .arg(file)
            .arg("--config")
            .arg(&self.config)
            .env("AIP_TEST_DATABASE", DB)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut line = String::new();
        let mut reader = BufReader::new(child.stdout.take().unwrap());
        let count = tokio::time::timeout(Duration::from_secs(30), reader.read_line(&mut line)).await.unwrap().unwrap();
        if count == 0 {
            let output = child.wait_with_output().await.unwrap();
            panic!("product startup failed: {}", String::from_utf8_lossy(&output.stderr));
        }
        let value: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(value["event"], "listening", "{value}");
        self.address = value["address"].as_str().unwrap().to_owned();
        self.fingerprint = value["fingerprint"].as_str().unwrap().to_owned();
        self.child = Some(child);
    }

    async fn run(&self, args: &[&str]) -> std::process::Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_aip"));
        command.arg("service");
        match args.first() {
            Some(&group) if ["principal", "accounts", "api-key"].contains(&group) => {
                command.arg(group).arg("--config").arg(&self.config).args(&args[1..]);
            }
            _ => {
                command.args(args).arg("--config").arg(&self.config);
            }
        }
        command.env("AIP_TEST_DATABASE", DB).output().await.unwrap()
    }

    async fn cli(&self, args: &[&str]) -> Value {
        let output = self.run(args).await;
        assert!(output.status.success(), "{args:?}: {} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice(&output.stdout).unwrap()
    }

    async fn sql(&self, statement: &str) {
        self.db.batch_execute(&statement.replace("{schema}", &self.schema).replace("{infra}", &self.infra)).await.unwrap();
    }

    async fn scalar(&self, statement: &str) -> String {
        let rows = self.db.query(&statement.replace("{schema}", &self.schema).replace("{infra}", &self.infra), &[]).await.unwrap();
        rows[0].try_get::<_, String>(0).unwrap()
    }

    async fn finish(mut self) {
        if let Some(child) = self.child.take() {
            stop(child).await;
        }
        let _ = self.db.batch_execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE; DROP SCHEMA IF EXISTS {} CASCADE", self.schema, self.infra)).await;
    }

    fn next_key(&self, what: &str) -> String {
        format!("{what}-{}", self.counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst))
    }

    // ---- credentials ------------------------------------------------------------------------------------------------------

    /// Sign up an account through the public route. Token mode: the access token; cookie mode: the session cookie value. Also returns the
    /// account id (the principal subject) and the actor row id.
    async fn signup(&self, email: &str) -> (Credential, String, i64) {
        let reply = http(
            &self.address,
            "/auth/signup",
            &[("Content-Type", "application/json"), ("Origin", ORIGIN)],
            &json!({"email": email, "password": PASSWORD, "name": "Test User"}),
        )
        .await;
        assert_eq!(reply.status, 201, "{}", reply.body);
        let subject = self.scalar(&format!("SELECT id::text FROM {{infra}}.aip_accounts WHERE email_key = '{}'", email.to_lowercase())).await;
        let actor = self.scalar(&format!("SELECT actor_id::text FROM {{schema}}.aip_principals WHERE subject = '{subject}'")).await.parse().unwrap();
        let credential = if self.cookie_mode {
            Credential::Cookie(self.login_cookie(email).await)
        } else {
            Credential::Bearer(reply.body["access_token"].as_str().unwrap().to_owned())
        };
        (credential, subject, actor)
    }

    async fn login_cookie(&self, email: &str) -> String {
        let mut socket = tokio::net::TcpStream::connect(&self.address).await.unwrap();
        let body = json!({"email": email, "password": PASSWORD}).to_string();
        socket
            .write_all(
                format!(
                    "POST /auth/login HTTP/1.1\r\nHost: x\r\nContent-Type: application/json\r\nOrigin: {ORIGIN}\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut response = String::new();
        socket.read_to_string(&mut response).await.unwrap();
        let line = response.lines().find(|line| line.to_ascii_lowercase().starts_with("set-cookie: __host-aip_session=")).expect("session cookie");
        line.split_once('=').unwrap().1.split(';').next().unwrap().to_owned()
    }

    /// A login as an existing account (a new login family, so a new token or cookie).
    async fn login(&self, email: &str) -> Credential {
        if self.cookie_mode {
            return Credential::Cookie(self.login_cookie(email).await);
        }
        let reply = http(
            &self.address,
            "/auth/login",
            &[("Content-Type", "application/json"), ("Origin", ORIGIN)],
            &json!({"email": email, "password": PASSWORD}),
        )
        .await;
        assert_eq!(reply.status, 200, "{}", reply.body);
        Credential::Bearer(reply.body["access_token"].as_str().unwrap().to_owned())
    }

    /// A token of the external IdP (its own key, `kid` `ext`, `iss = auth.issuer`).
    fn idp(&self, subject: &str) -> Credential {
        Credential::Bearer(self.token_signed(&self.external_key, "ext", json!({"sub": subject}), 0))
    }

    /// An IdP token that is already expired (`skew` seconds past `exp`).
    fn idp_expired(&self, subject: &str) -> Credential {
        Credential::Bearer(self.token_signed(&self.external_key, "ext", json!({"sub": subject}), 400))
    }

    /// `age` moves `iat`/`nbf`/`exp` into the past by that many seconds (the window stays 300 s).
    fn token_signed(&self, key: &RsaPrivateKey, kid: &str, extra: Value, age: u64) -> String {
        let at = now() - age;
        let mut header = Header::new(Algorithm::RS256);
        header.typ = Some("at+jwt".into());
        header.kid = Some(kid.into());
        let key = EncodingKey::from_rsa_der(key.to_pkcs1_der().unwrap().as_bytes());
        let mut body = json!({"iss": ISSUER, "aud": AUDIENCE, "iat": at, "nbf": at, "exp": at + 300});
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        encode(&header, &body, &key).unwrap()
    }

    async fn api_key(&self, subject: &str) -> Credential {
        Credential::Bearer(self.cli(&["api-key", "issue", "--subject", subject]).await["apiKey"].as_str().unwrap().to_owned())
    }

    async fn bind(&self, subject: &str, actor: i64) {
        self.cli(&["principal", "bind", "--subject", subject, "--actor", &actor.to_string()]).await;
    }

    // ---- requests ---------------------------------------------------------------------------------------------------------

    async fn post(&self, credential: &Credential, path: &str, body: Value) -> Reply {
        let mut headers: Vec<(String, String)> = vec![("x-aip-contract".into(), self.fingerprint.clone()), ("Origin".into(), ORIGIN.into())];
        match credential {
            Credential::Bearer(token) => headers.push(("Authorization".into(), format!("Bearer {token}"))),
            Credential::Cookie(value) => {
                headers.push(("Cookie".into(), format!("__Host-aip_session={value}")));
                headers.push(("X-AIP-Session".into(), "1".into()));
            }
            Credential::Anonymous => {}
        }
        let headers: Vec<(&str, &str)> = headers.iter().map(|(name, value)| (name.as_str(), value.as_str())).collect();
        http(&self.address, path, &headers, &body).await
    }

    async fn read(&self, credential: &Credential, resource: &str) -> String {
        let reply = self.post(credential, "/read", json!({"query": {"read": resource, "select": ["id", "body"]}})).await;
        shape_read(&reply)
    }

    /// Close `note` (must exist) as `credential`; the answer and whether the row really changed.
    async fn close(&self, credential: &Credential, note: i64) -> String {
        let key = self.next_key("close");
        let reply =
            self.post(credential, "/apply", json!({"key": key, "request": {"apply": "Note.close", "target": {"ids": [note.to_string()]}}})).await;
        let done = self.scalar(&format!("SELECT done::text FROM {{schema}}.note WHERE id = {note}")).await;
        format!("{} done={done}", shape(&reply))
    }

    async fn enqueue(&self, credential: &Credential) -> String {
        let key = self.next_key("job");
        let reply = self.post(credential, "/jobs/enqueue", json!({"operation": "gate", "input": {}, "key": key, "delayMs": 0})).await;
        shape(&reply)
    }

    /// `POST /session` (the route that also runs the auto-provisioning hook): the actor the credential is, or the refusal.
    async fn session_actor(&self, credential: &Credential) -> String {
        let reply = self.post(credential, "/session", json!({})).await;
        if reply.body["ok"] == json!(true) { format!("ok actor={}", reply.body["principal"]["actorId"]) } else { shape(&reply) }
    }

    async fn note_for(&self, owner: i64, body: &str) -> i64 {
        self.scalar(&format!("INSERT INTO {{schema}}.note(owner_id, body, done) VALUES ({owner}, '{body}', false) RETURNING id::text"))
            .await
            .parse()
            .unwrap()
    }

    /// One pass of the business operations as `credential`: a read, a role-gated read, a transition of the actor's own row, a
    /// transition of someone else's row, and a job enqueue. Every line is the product's answer reduced to what is meaningful.
    async fn probe(&self, credential: &Credential, actor: i64, tag: &str) -> Vec<(&'static str, String)> {
        // Rows of earlier probes would make the read answers differ by position in the matrix, not by credential.
        self.sql("DELETE FROM {schema}.note WHERE body LIKE 'own-%' OR body LIKE 'foreign-%'").await;
        let own = self.note_for(actor, &format!("own-{tag}")).await;
        let foreign = self.note_for(9001, &format!("foreign-{tag}")).await;
        vec![
            ("read Note", self.read(credential, "Note").await),
            ("read Secret (role=staff)", self.read(credential, "Secret").await),
            ("apply close own row", self.close(credential, own).await),
            ("apply close foreign row", self.close(credential, foreign).await),
            ("enqueue job gate (role=staff)", self.enqueue(credential).await),
        ]
    }
}

fn shape(reply: &Reply) -> String {
    if reply.body["ok"] == json!(true) { "ok".to_owned() } else { format!("{} {}", reply.status, reply.body["code"].as_str().unwrap_or("?")) }
}

fn shape_read(reply: &Reply) -> String {
    if reply.body["ok"] != json!(true) {
        return shape(reply);
    }
    let mut bodies: Vec<&str> = reply.body["rows"].as_array().unwrap().iter().map(|row| row["body"].as_str().unwrap()).collect();
    bodies.sort();
    // Rows are named `own-<tag>`: the tag is part of the run, not of the answer, so only the count and prefixes are compared.
    let kinds: Vec<&str> = bodies.iter().map(|body| body.split('-').next().unwrap()).collect();
    format!("ok rows={kinds:?}")
}

async fn stop(mut child: tokio::process::Child) {
    let id = child.id().unwrap();
    let status = std::process::Command::new("kill").args(["-TERM", &id.to_string()]).status().unwrap();
    assert!(status.success());
    assert!(tokio::time::timeout(Duration::from_secs(10), child.wait()).await.unwrap().unwrap().success());
}

/// A refused credential is refused the same way for every step.
fn assert_all_refused(label: &str, steps: &[(&'static str, String)]) {
    for (step, answer) in steps {
        assert!(answer.contains("WIRE.UNAUTHENTICATED") || answer.contains("WIRE.TOKEN_EXPIRED"), "{label}: {step} -> {answer}");
    }
}

/// The matrix: one row per (credential, step), printed for the evidence file.
fn print_matrix(title: &str, rows: &[(String, Vec<(&'static str, String)>)]) {
    println!("\n### {title}");
    for (label, steps) in rows {
        for (step, answer) in steps {
            println!("| {title} | {label} | {step} | {answer} |");
        }
    }
}

/// Every credential's answers must equal the first one's, step for step.
fn assert_equivalent(title: &str, rows: &[(String, Vec<(&'static str, String)>)]) {
    print_matrix(title, rows);
    let (reference_label, reference) = &rows[0];
    for (label, steps) in &rows[1..] {
        assert_eq!(steps, reference, "{title}: `{label}` differs from `{reference_label}`");
    }
}

// =====================================================================================================================================
// 1. Namespace: the shared `(issuer, subject)` space
// =====================================================================================================================================

/// An IdP token whose `sub` is a built-in account id must never act as that account. The IdP's `sub` is an IdP-side value: an IdP that
/// lets a user choose it (a username, a custom database connection, a misconfigured mapper) would otherwise hand out the account.
async fn assert_external_tokens_cannot_be_an_account(fx: &Fixture, victim_subject: &str, victim_actor: i64, label: &str) {
    let secret = format!("victim-secret-{}", label.len());
    fx.note_for(victim_actor, &secret).await;
    let forged = fx.idp(victim_subject);
    assert_all_refused(&format!("{label}: IdP key, sub = account id"), &fx.probe(&forged, victim_actor, "forged").await);
    // A `sid` claim changes nothing: an IdP may send one and it does not make the token a built-in session.
    let with_sid =
        Credential::Bearer(fx.token_signed(&fx.external_key, "ext", json!({"sub": victim_subject, "sid": uuid::Uuid::new_v4().to_string()}), 0));
    assert_all_refused(&format!("{label}: IdP key, sub = account id, sid claim"), &fx.probe(&with_sid, victim_actor, "forged-sid").await);
    // `/session` is its own authentication route; it must not name the victim's actor either.
    for credential in [&forged, &with_sid] {
        let answer = fx.session_actor(credential).await;
        assert!(answer.contains("WIRE.UNAUTHENTICATED"), "{label}: /session answered `{answer}`");
    }
    // The victim's own rows were never served and nothing of the victim changed.
    assert!(fx.read(&forged, "Note").await.contains("WIRE.UNAUTHENTICATED"), "{label}");
    let victim_rows = fx.scalar(&format!("SELECT count(*)::text FROM {{schema}}.note WHERE body = '{secret}' AND done = false")).await;
    assert_eq!(victim_rows, "1", "{label}: the victim's row is untouched");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn external_key_tokens_never_resolve_to_a_built_in_account() {
    // Token mode: the service has its own signing key (`kid` acct) beside the IdP key (`kid` ext) in the one JWKS.
    let fx = Fixture::start(json!({})).await;
    let (victim, subject, actor) = fx.signup("victim@example.com").await;
    fx.sql("INSERT INTO {schema}.member(id, email, name, role) VALUES (9001, 'other@example.com', 'Other', NULL)").await;
    // Sanity: the account's own token works, so the refusals below are about the forged token and not about a broken fixture.
    let own = fx.probe(&victim, actor, "own").await;
    assert_eq!(own[0].1, "ok rows=[\"own\"]", "{own:?}");
    assert_eq!(own[2].1, "ok done=true", "{own:?}");
    assert_eq!(fx.session_actor(&victim).await, format!("ok actor=\"{actor}\""), "the account's own token is its actor on /session");
    assert_external_tokens_cannot_be_an_account(&fx, &subject, actor, "token mode").await;

    // An API key bound to the account's principal is another credential of the same principal; the forged IdP token must not reach it
    // either, and a genuine operator-bound external principal still works by design (regression guard on the fix).
    let key = fx.api_key(&subject).await;
    assert!(fx.read(&key, "Note").await.starts_with("ok"), "the account's API key still works");
    fx.bind("idp-keyed", actor).await;
    let ext_key = fx.api_key("idp-keyed").await;
    let external = fx.idp("idp-keyed");
    assert_eq!(
        fx.read(&external, "Note").await,
        fx.read(&ext_key, "Note").await,
        "an operator-bound IdP principal and its API key are one principal"
    );
    assert!(fx.read(&external, "Note").await.starts_with("ok rows="), "operator-bound IdP principals are unchanged");
    assert_external_tokens_cannot_be_an_account(&fx, &subject, actor, "token mode, account also has an API key").await;

    // A token of the IdP for a subject nobody bound is still refused as unbound (unchanged).
    assert_all_refused("unbound IdP subject", &fx.probe(&fx.idp("nobody"), actor, "unbound").await);
    fx.finish().await;

    // Cookie mode: no signing key, no `accounts.kid`. Every JWT is external, so the same forged token is the only JWT shape there is.
    let fx = Fixture::start(json!({"session": {"mode": "cookie"}})).await;
    let (_cookie, subject, actor) = fx.signup("victim-cookie@example.com").await;
    fx.sql("INSERT INTO {schema}.member(id, email, name, role) VALUES (9001, 'other@example.com', 'Other', NULL)").await;
    assert_external_tokens_cannot_be_an_account(&fx, &subject, actor, "cookie mode").await;
    fx.bind("idp-keyed", actor).await;
    assert!(fx.read(&fx.idp("idp-keyed"), "Note").await.starts_with("ok rows="), "operator-bound IdP principals are unchanged in cookie mode");
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn built_in_key_tokens_cannot_claim_an_external_subject() {
    let fx = Fixture::start(json!({})).await;
    let (mine, my_subject, my_actor) = fx.signup("mine@example.com").await;
    let (_other, other_subject, other_actor) = fx.signup("other-account@example.com").await;
    fx.sql("INSERT INTO {schema}.member(id, email, name, role) VALUES (9001, 'other@example.com', 'Other', NULL)").await;
    fx.bind("idp-user", other_actor).await;
    fx.note_for(other_actor, "others").await;
    let signing = fx.signing_key.as_ref().unwrap();
    let Credential::Bearer(real) = &mine else { panic!("token mode") };
    let sid = claims(real)["sid"].as_str().unwrap().to_owned();

    // The provider's own key can only be a session of the subject the session belongs to. With a live `sid` of MY session:
    let cases = [
        ("own key, sub = external subject, my sid", json!({"sub": "idp-user", "sid": sid})),
        ("own key, sub = another account, my sid", json!({"sub": other_subject, "sid": sid})),
        ("own key, sub = external subject, no sid", json!({"sub": "idp-user"})),
        ("own key, sub = another account, no sid", json!({"sub": other_subject})),
    ];
    for (label, extra) in cases {
        let token = Credential::Bearer(fx.token_signed(signing, "acct", extra, 0));
        assert_all_refused(label, &fx.probe(&token, my_actor, "claim").await);
    }
    // The external key under the service's own `kid` does not verify (the JWKS entry `acct` is another key): it is not a way to be
    // treated as a built-in session either.
    let spoofed = Credential::Bearer(fx.token_signed(&fx.external_key, "acct", json!({"sub": my_subject, "sid": sid}), 0));
    assert_all_refused("external key under the built-in kid", &fx.probe(&spoofed, my_actor, "spoof").await);
    // The real session is unaffected, and the external principal answers only to its own key.
    assert!(fx.read(&mine, "Note").await.starts_with("ok"));
    assert_eq!(fx.read(&fx.idp("idp-user"), "Note").await, "ok rows=[\"others\"]", "the external principal still answers to its own key");
    fx.finish().await;
}

// =====================================================================================================================================
// 2. Equivalence matrix
// =====================================================================================================================================

/// Token-mode deployment: (a) IdP JWT, (b) built-in access token, (d) API key, two ways (the account's principal and an external one).
async fn token_credentials(fx: &Fixture, actor: i64, account: &(Credential, String, i64)) -> Vec<(String, Credential)> {
    fx.bind("idp-same-actor", actor).await;
    vec![
        ("(a) external IdP JWT".into(), fx.idp("idp-same-actor")),
        ("(b) built-in access token".into(), account.0.clone()),
        ("(d) API key of the built-in principal".into(), fx.api_key(&account.1).await),
        ("(d) API key of the external principal".into(), fx.api_key("idp-same-actor").await),
    ]
}

async fn matrix(fx: &Fixture, credentials: &[(String, Credential)], actor: i64, tag: &str) -> Vec<(String, Vec<(&'static str, String)>)> {
    let mut rows = vec![];
    for (label, credential) in credentials {
        rows.push((label.clone(), fx.probe(credential, actor, &format!("{tag}-{}", rows.len())).await));
    }
    rows
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn token_mode_credentials_reach_the_same_authorization_outcome() {
    let fx = Fixture::start(json!({})).await;
    let account = fx.signup("equiv@example.com").await;
    let actor = account.2;
    fx.sql("INSERT INTO {schema}.member(id, email, name, role) VALUES (9001, 'other@example.com', 'Other', NULL)").await;
    fx.sql("INSERT INTO {schema}.secret(body) VALUES ('s1')").await;
    let credentials = token_credentials(&fx, actor, &account).await;

    // Baseline: no role. Reads and the transition of the actor's own row succeed, the foreign row and the role-gated steps do not.
    let baseline = matrix(&fx, &credentials, actor, "base").await;
    assert_equivalent("token mode, baseline (no role)", &baseline);
    let reference = &baseline[0].1;
    assert!(reference[0].1.starts_with("ok rows="), "{reference:?}");
    assert_eq!(reference[2].1, "ok done=true", "{reference:?}");
    assert!(reference[3].1.contains("done=false") && !reference[3].1.starts_with("ok"), "a foreign row is refused and unchanged: {reference:?}");
    assert!(!reference[4].1.starts_with("ok"), "{reference:?}");

    // Anonymous is not the same as a refused credential: it reads nothing and cannot write, and it is a different answer from a bad token.
    let anonymous = fx.probe(&Credential::Anonymous, actor, "anon").await;
    print_matrix("token mode, anonymous reference", &[("anonymous (no credential)".into(), anonymous.clone())]);
    assert_eq!(anonymous[0].1, "ok rows=[]");
    assert!(!anonymous[2].1.starts_with("ok"), "{anonymous:?}");

    // Role change: takes effect at once for every credential kind, in both directions.
    fx.sql(&format!("UPDATE {{schema}}.member SET role = 'staff' WHERE id = {actor}")).await;
    let staff = matrix(&fx, &credentials, actor, "staff").await;
    assert_equivalent("token mode, role changed to staff", &staff);
    assert_eq!(staff[0].1[1].1, "ok rows=[\"s1\"]", "{:?}", staff[0]);
    assert_eq!(staff[0].1[4].1, "ok", "{:?}", staff[0]);
    fx.sql(&format!("UPDATE {{schema}}.member SET role = 'guest' WHERE id = {actor}")).await;
    let demoted = matrix(&fx, &credentials, actor, "guest").await;
    assert_equivalent("token mode, role changed away from staff", &demoted);
    assert!(!demoted[0].1[4].1.starts_with("ok") && demoted[0].1[1].1 == "ok rows=[]", "{:?}", demoted[0]);

    // Revocation by the `min_iat` floor, per principal: exactly the credentials of that principal stop, with one shared refusal.
    let floor = "extract(epoch FROM clock_timestamp())::bigint + 5";
    fx.sql(&format!("UPDATE {{schema}}.aip_principals SET min_iat = {floor} WHERE subject = 'idp-same-actor'")).await;
    let after_ext = matrix(&fx, &credentials, actor, "floor-ext").await;
    print_matrix("token mode, min_iat raised on the external principal", &after_ext);
    for index in [0usize, 3] {
        assert_all_refused(&after_ext[index].0, &after_ext[index].1);
    }
    assert_eq!(after_ext[0].1, after_ext[3].1, "IdP JWT and API key of the same principal are refused identically");
    assert_eq!(after_ext[1].1, demoted[1].1, "the built-in principal is untouched");
    assert_eq!(after_ext[2].1, demoted[2].1, "the built-in principal's API key is untouched");
    fx.sql("UPDATE {schema}.aip_principals SET min_iat = 0 WHERE subject = 'idp-same-actor'").await;
    fx.sql(&format!("UPDATE {{schema}}.aip_principals SET min_iat = {floor} WHERE subject = '{}'", account.1)).await;
    let after_account = matrix(&fx, &credentials, actor, "floor-acct").await;
    print_matrix("token mode, min_iat raised on the built-in principal", &after_account);
    for index in [1usize, 2] {
        assert_all_refused(&after_account[index].0, &after_account[index].1);
    }
    assert_eq!(after_account[1].1, after_account[2].1, "built-in token and its API key are refused identically");
    assert_eq!(after_account[1].1, after_ext[0].1, "and with the same refusal as an IdP JWT under the floor");
    assert_eq!(after_account[0].1, demoted[0].1, "the external principal is untouched");
    fx.sql(&format!("UPDATE {{schema}}.aip_principals SET min_iat = 0 WHERE subject = '{}'", account.1)).await;

    // A disabled principal (`enabled = false`, what `principal revoke` sets) stops all of its credentials the same way.
    fx.cli(&["principal", "revoke", "--subject", "idp-same-actor"]).await;
    let revoked = matrix(&fx, &credentials, actor, "revoked").await;
    print_matrix("token mode, external principal revoked (principal revoke)", &revoked);
    assert_eq!(revoked[0].1, after_ext[0].1);
    assert_eq!(revoked[3].1, after_ext[3].1);
    assert_eq!(revoked[1].1, demoted[1].1);
    fx.cli(&["accounts", "disable", "--email", "equiv@example.com"]).await;
    let disabled = matrix(&fx, &credentials, actor, "disabled").await;
    print_matrix("token mode, built-in account disabled (accounts disable)", &disabled);
    for row in &disabled {
        assert_all_refused(&row.0, &row.1);
    }
    let first = &disabled[0].1;
    for row in &disabled[1..] {
        assert_eq!(&row.1, first, "{}", row.0);
    }
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_credential_kind_is_refused_the_same_way_after_it_expires() {
    // Real expiry of a built-in access token (`access_ttl_secs` 2) beside an expired IdP token and an expired API key.
    let fx = Fixture::start(json!({"session": {"access_ttl_secs": 2}})).await;
    let account = fx.signup("expiry@example.com").await;
    let actor = account.2;
    fx.sql("INSERT INTO {schema}.member(id, email, name, role) VALUES (9001, 'other@example.com', 'Other', NULL)").await;
    fx.bind("idp-expiry", actor).await;
    let idp = fx.idp("idp-expiry");
    let key = fx.api_key(&account.1).await;
    let key_id = fx.scalar("SELECT key_id FROM {infra}.aip_api_keys LIMIT 1").await;
    let live = [("(a) external IdP JWT", idp.clone()), ("(b) built-in access token", account.0.clone()), ("(d) API key", key.clone())];
    let mut before = vec![];
    for (label, credential) in &live {
        before.push((label.to_string(), fx.probe(credential, actor, &format!("live-{}", before.len())).await));
    }
    assert_equivalent("expiry, before", &before);
    tokio::time::sleep(Duration::from_millis(3200)).await;
    fx.sql(&format!("UPDATE {{infra}}.aip_api_keys SET expires_at = clock_timestamp() - interval '1 second' WHERE key_id = '{key_id}'")).await;
    let expired = [
        ("(a) external IdP JWT (exp in the past)", fx.idp_expired("idp-expiry")),
        ("(b) built-in access token (ttl 2s elapsed)", account.0.clone()),
        ("(d) API key (expires_at passed)", key),
    ];
    let mut after = vec![];
    for (label, credential) in &expired {
        after.push((label.to_string(), fx.probe(credential, actor, &format!("dead-{}", after.len())).await));
    }
    print_matrix("expiry, after", &after);
    for row in &after {
        assert_all_refused(&row.0, &row.1);
    }
    // Both JWT kinds say `WIRE.TOKEN_EXPIRED` (a client may refresh); an API key has nothing to refresh and says `WIRE.UNAUTHENTICATED`
    // (cause `auth.api_key_expired`). The authorization outcome is the same: nothing is read, changed or queued.
    assert_eq!(after[0].1, after[1].1, "an expired IdP JWT and an expired built-in access token are refused identically");
    for (step, answer) in &after[2].1 {
        assert!(answer.contains("WIRE.UNAUTHENTICATED"), "{step}: {answer}");
    }
    let refused_shape = |steps: &[(&'static str, String)]| -> Vec<String> {
        steps.iter().map(|(step, answer)| format!("{step}: refused={} changed={}", !answer.starts_with("ok"), answer.contains("done=true"))).collect()
    };
    assert_eq!(
        refused_shape(&after[0].1),
        refused_shape(&after[2].1),
        "the same steps are refused and nothing changed, whichever credential expired"
    );
    // The live IdP token minted before is still inside its own 300 s window, so expiry is per credential and not a service state.
    assert!(fx.read(&idp, "Note").await.starts_with("ok"), "a credential that has not expired still works");
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cookie_mode_credentials_reach_the_same_authorization_outcome() {
    let fx = Fixture::start(json!({"session": {"mode": "cookie"}})).await;
    let account = fx.signup("cookie-equiv@example.com").await;
    let actor = account.2;
    fx.sql("INSERT INTO {schema}.member(id, email, name, role) VALUES (9001, 'other@example.com', 'Other', NULL)").await;
    fx.sql("INSERT INTO {schema}.secret(body) VALUES ('s1')").await;
    fx.bind("idp-same-actor", actor).await;
    let Credential::Cookie(cookie_value) = &account.0 else { panic!("cookie mode") };
    let credentials: Vec<(String, Credential)> = vec![
        ("(a) external IdP JWT".into(), fx.idp("idp-same-actor")),
        ("(c) built-in cookie session".into(), account.0.clone()),
        ("(c') cookie value as bearer (aips_)".into(), Credential::Bearer(format!("aips_{cookie_value}"))),
        ("(d) API key of the built-in principal".into(), fx.api_key(&account.1).await),
        ("(d) API key of the external principal".into(), fx.api_key("idp-same-actor").await),
    ];
    let baseline = matrix(&fx, &credentials, actor, "base").await;
    assert_equivalent("cookie mode, baseline (no role)", &baseline);
    assert_eq!(baseline[1].1[2].1, "ok done=true", "{:?}", baseline[1]);

    fx.sql(&format!("UPDATE {{schema}}.member SET role = 'staff' WHERE id = {actor}")).await;
    let staff = matrix(&fx, &credentials, actor, "staff").await;
    assert_equivalent("cookie mode, role changed to staff", &staff);
    assert_eq!(staff[1].1[4].1, "ok");
    fx.sql(&format!("UPDATE {{schema}}.member SET role = 'guest' WHERE id = {actor}")).await;
    let demoted = matrix(&fx, &credentials, actor, "guest").await;
    assert_equivalent("cookie mode, role changed away from staff", &demoted);

    // A cookie session alone does not authenticate without the marker header: an anonymous answer, never another principal's.
    let mut bare = tokio::net::TcpStream::connect(&fx.address).await.unwrap();
    let body = json!({"query": {"read": "Note", "select": ["id", "body"]}}).to_string();
    bare.write_all(
        format!(
            "POST /read HTTP/1.1\r\nHost: x\r\nx-aip-contract: {}\r\nOrigin: {ORIGIN}\r\nCookie: __Host-aip_session={cookie_value}\r\nContent-Length: {}\r\n\r\n{body}",
            fx.fingerprint,
            body.len()
        )
        .as_bytes(),
    )
    .await
    .unwrap();
    let mut raw = String::new();
    bare.read_to_string(&mut raw).await.unwrap();
    assert!(raw.contains("\"rows\":[]"), "a cookie without the marker header is the anonymous caller: {raw}");

    let floor = "extract(epoch FROM clock_timestamp())::bigint + 5";
    fx.sql(&format!("UPDATE {{schema}}.aip_principals SET min_iat = {floor} WHERE subject = '{}'", account.1)).await;
    let after_account = matrix(&fx, &credentials, actor, "floor-acct").await;
    print_matrix("cookie mode, min_iat raised on the built-in principal", &after_account);
    for index in [1usize, 2, 3] {
        assert_all_refused(&after_account[index].0, &after_account[index].1);
    }
    assert_eq!(after_account[1].1, after_account[3].1, "cookie session and API key of one principal are refused identically");
    assert_eq!(after_account[0].1, demoted[0].1, "the external principal is untouched");
    fx.sql(&format!("UPDATE {{schema}}.aip_principals SET min_iat = 0 WHERE subject = '{}'", account.1)).await;

    // Session expiry: idle horizon in the past.
    fx.sql("UPDATE {infra}.aip_auth_refresh_tokens SET expires_at = clock_timestamp() - interval '1 second'").await;
    let expired = matrix(&fx, &credentials, actor, "idle").await;
    print_matrix("cookie mode, session idle lifetime elapsed", &expired);
    for index in [1usize, 2] {
        assert_all_refused(&expired[index].0, &expired[index].1);
    }
    assert_eq!(expired[1].1, expired[2].1);
    assert_eq!(expired[0].1, demoted[0].1, "an IdP token is not a cookie session");
    // Log in again: a new session, and the same answers as before.
    let again = fx.login("cookie-equiv@example.com").await;
    assert_eq!(fx.probe(&again, actor, "again").await, demoted[0].1, "a new session answers as before");

    // Disabled principal.
    fx.cli(&["accounts", "disable", "--email", "cookie-equiv@example.com"]).await;
    let disabled = matrix(&fx, &credentials, actor, "disabled").await;
    print_matrix("cookie mode, built-in account disabled", &disabled);
    for index in [1usize, 2, 3] {
        assert_all_refused(&disabled[index].0, &disabled[index].1);
    }
    assert_eq!(disabled[1].1, disabled[3].1);
    assert_eq!(disabled[0].1, demoted[0].1);
    fx.cli(&["principal", "revoke", "--subject", "idp-same-actor"]).await;
    let revoked = matrix(&fx, &credentials, actor, "revoked").await;
    print_matrix("cookie mode, external principal revoked too", &revoked);
    for row in &revoked {
        assert_all_refused(&row.0, &row.1);
        assert_eq!(row.1, revoked[0].1, "{}", row.0);
    }
    fx.finish().await;
}
