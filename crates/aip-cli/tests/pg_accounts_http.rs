//! The built-in account provider on PostgreSQL (`accounts` in service.json), exercised through the real `aip service serve` HTTP
//! server and a real PostgreSQL database: signup, login, a read as the account's own actor through the normal service path,
//! refresh rotation and replay detection, logout, password recovery with an attempt limit, session expiry, disabled and revoked
//! principals, and API keys bound to a principal. Mail goes to a stand-in provider that records what it is sent.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, pkcs8::EncodePrivateKey, pkcs8::LineEnding, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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
  fields { id: Id; email: Text; name: Text }
  rows read when true
  expose read { select id, name; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
actor Member
resource Note {
  fields { id: Id; owner: Member; body: Text }
  rows read when owner = actor
  expose read { select id, body; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
"#;

struct Reply {
    status: u16,
    headers: std::collections::HashMap<String, String>,
    /// Every header line as received, lowercase names, in order: a map hides a header that was sent twice.
    lines: Vec<(String, String)>,
    body: Value,
}

impl Reply {
    fn count(&self, name: &str) -> usize {
        self.lines.iter().filter(|(line, _)| line == name).count()
    }
}

async fn http(address: &str, path: &str, headers: &[(&str, &str)], body: &Value) -> Reply {
    http_as(address, "POST", path, headers, body).await
}

async fn http_as(address: &str, method: &str, path: &str, headers: &[(&str, &str)], body: &Value) -> Reply {
    let text = if method == "POST" { body.to_string() } else { String::new() };
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    let mut socket = tokio::net::TcpStream::connect(address).await.expect("connect");
    socket
        .write_all(format!("{method} {path} HTTP/1.1\r\nHost: {address}\r\n{extra}Content-Length: {}\r\n\r\n{text}", text.len()).as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(30), socket.read_to_string(&mut response)).await.expect("response deadline").expect("read response");
    let (head, body) = response.split_once("\r\n\r\n").expect("HTTP response");
    let mut lines = head.lines();
    let status = lines.next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    let lines: Vec<(String, String)> =
        lines.filter_map(|line| line.split_once(": ")).map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned())).collect();
    let headers = lines.iter().cloned().collect();
    Reply { status, headers, lines, body: serde_json::from_str(body).unwrap_or(Value::Null) }
}

/// A recording stand-in for the mail provider: every JSON body it is sent is kept, and it answers 200.
struct Mailer {
    port: u16,
    sent: Arc<Mutex<Vec<Value>>>,
    /// While set, the provider answers 500 (the mail is still recorded as attempted).
    fail: Arc<std::sync::atomic::AtomicBool>,
}

impl Mailer {
    async fn start() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let sent = Arc::new(Mutex::new(Vec::<Value>::new()));
        let log = sent.clone();
        let fail = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let failing = fail.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else { return };
                let log = log.clone();
                let failing = failing.clone();
                tokio::spawn(async move {
                    let mut raw = Vec::new();
                    let mut buffer = [0u8; 4096];
                    loop {
                        let read = socket.read(&mut buffer).await.unwrap_or(0);
                        if read == 0 {
                            return;
                        }
                        raw.extend_from_slice(&buffer[..read]);
                        let text = String::from_utf8_lossy(&raw).to_string();
                        let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                        let length = head
                            .lines()
                            .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v| v.trim().parse::<usize>().ok()))
                            .unwrap_or(0);
                        if body.len() < length {
                            continue;
                        }
                        if let Ok(value) = serde_json::from_str::<Value>(body) {
                            log.lock().unwrap().push(value);
                        }
                        let status = if failing.load(std::sync::atomic::Ordering::SeqCst) { "500 Internal Server Error" } else { "200 OK" };
                        let _ = socket
                            .write_all(
                                format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}")
                                    .as_bytes(),
                            )
                            .await;
                        return;
                    }
                });
            }
        });
        Self { port, sent, fail }
    }

    /// Mail to a recovery request leaves after the answer, so tests wait for it.
    async fn wait_for(&self, to: &str, count: usize) {
        for _ in 0..100 {
            if self.count_for(to) >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("{count} mails to {to} did not arrive: {:?}", self.sent.lock().unwrap());
    }

    /// The newest code mailed to `to`.
    fn code_for(&self, to: &str) -> String {
        let sent = self.sent.lock().unwrap();
        let mail = sent.iter().rev().find(|mail| mail["to"] == to).unwrap_or_else(|| panic!("no mail was sent to {to}: {sent:?}"));
        mail["code"].as_str().unwrap().to_owned()
    }

    fn count_for(&self, to: &str) -> usize {
        self.sent.lock().unwrap().iter().filter(|mail| mail["to"] == to).count()
    }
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
    mailer: Mailer,
    external_key: RsaPrivateKey,
    signing_key: RsaPrivateKey,
}

impl Fixture {
    /// `accounts` is merged over a base declaration that opens signup and names the mail provider.
    async fn start(accounts: Value) -> Self {
        Self::start_with(accounts, APP, json!({})).await
    }

    /// `app` replaces the declaration; `top` is merged into the top level of `service.json` (for example `rest_routes`).
    async fn start_with(accounts: Value, app: &str, top: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let schema = format!("aip_pgacct_{}", uuid::Uuid::new_v4().simple());
        let infra = aip_execution::infrastructure_schema(&schema).unwrap();
        let mailer = Mailer::start().await;
        let file = dir.path().join("app.aip");
        std::fs::write(&file, app).unwrap();
        let signing = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let external_key = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        std::fs::write(dir.path().join("signing.pem"), signing.to_pkcs8_pem(LineEnding::LF).unwrap().as_bytes()).unwrap();
        let jwk = |kid: &str, key: &RsaPrivateKey| {
            let public = key.to_public_key();
            json!({"kty":"RSA","kid":kid,"alg":"RS256","use":"sig","n":URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())})
        };
        std::fs::write(dir.path().join("jwks.json"), json!({"keys":[jwk("acct", &signing), jwk("ext", &external_key)]}).to_string()).unwrap();
        std::fs::create_dir(dir.path().join("extensions")).unwrap();
        let mut declaration = json!({
            "actor": "Member", "signing_key_file": "signing.pem", "kid": "acct", "signup": "open",
            "actor_fields": {"email": "email", "display_name": "name"},
            "mail": {"integration": "mail_send", "max_attempts": 3, "resend_interval_secs": 1},
            "rate_limit": {"per_email_per_minute": 1000},
        });
        for (key, value) in accounts.as_object().unwrap() {
            // A `null` removes a key of the base declaration (the signing key, which cookie mode does not have).
            if value.is_null() {
                declaration.as_object_mut().unwrap().remove(key);
            } else {
                declaration[key] = value.clone();
            }
        }
        let config = dir.path().join("service.json");
        let mut service = json!({
                "schema": schema, "database_url_env": "AIP_TEST_DATABASE", "listen": "127.0.0.1:0", "wire": "decimal", "rate_limit": null,
                "allowed_origins": [ORIGIN],
                "auth": {"issuer": ISSUER, "audience": AUDIENCE, "jwks": {"kind": "file", "path": "jwks.json"}},
                "workers": {"directory": "extensions", "language": "python", "integrations": [
                    {"name": "mail_send", "url": format!("http://127.0.0.1:{}/send", mailer.port), "method": "POST", "timeout_ms": 3000,
                     "max_request_bytes": 4096, "max_response_bytes": 4096, "allow_loopback": true}]},
                "accounts": declaration,
        });
        service.as_object_mut().unwrap().extend(top.as_object().unwrap().clone());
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
            mailer,
            external_key,
            signing_key: signing,
        };
        fixture.cli(&["init", file.to_str().unwrap()]).await;
        // `provision` installs the account tables with the migration role; the server then only uses them.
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
        let count = tokio::time::timeout(Duration::from_secs(20), reader.read_line(&mut line)).await.unwrap().unwrap();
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

    /// `aip service <args> --config <config>`, or with the command group first for `principal`, `accounts` and `api-key`.
    async fn run(&self, args: &[&str], env: &[(&str, &str)]) -> std::process::Output {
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
        command.env("AIP_TEST_DATABASE", DB).envs(env.iter().copied()).output().await.unwrap()
    }

    async fn cli(&self, args: &[&str]) -> Value {
        let output = self.run(args, &[]).await;
        assert!(output.status.success(), "{args:?}: {} {}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice(&output.stdout).unwrap()
    }

    async fn cli_refused(&self, args: &[&str]) -> Value {
        let output = self.run(args, &[]).await;
        assert!(!output.status.success(), "{args:?} was accepted");
        serde_json::from_slice(&output.stderr).or_else(|_| serde_json::from_slice(&output.stdout)).unwrap_or(Value::Null)
    }

    async fn auth(&self, path: &str, body: Value, cookie: Option<&str>, bearer: Option<&str>) -> Reply {
        let cookie = cookie.map(|value| format!("refresh_token={value}"));
        let bearer = bearer.map(|value| format!("Bearer {value}"));
        let mut headers = vec![("Content-Type", "application/json"), ("Origin", ORIGIN)];
        if let Some(cookie) = cookie.as_deref() {
            headers.push(("Cookie", cookie));
        }
        if let Some(bearer) = bearer.as_deref() {
            headers.push(("Authorization", bearer));
        }
        http(&self.address, path, &headers, &body).await
    }

    async fn signup(&self, email: &str) -> Reply {
        self.auth("/auth/signup", json!({"email": email, "password": PASSWORD, "name": "Test User"}), None, None).await
    }

    async fn login(&self, email: &str, password: &str) -> Reply {
        self.auth("/auth/login", json!({"email": email, "password": password}), None, None).await
    }

    /// A read through the normal service path, as whoever the bearer is.
    async fn notes(&self, bearer: &str) -> Reply {
        let headers = [("Authorization", format!("Bearer {bearer}")), ("x-aip-contract", self.fingerprint.clone()), ("Origin", ORIGIN.to_owned())];
        let headers: Vec<(&str, &str)> = headers.iter().map(|(name, value)| (*name, value.as_str())).collect();
        http(&self.address, "/read", &headers, &json!({"query": {"read": "Note", "select": ["id", "body"]}})).await
    }

    async fn sql(&self, statement: &str) {
        self.db.batch_execute(&statement.replace("{schema}", &self.schema).replace("{infra}", &self.infra)).await.unwrap();
    }

    async fn scalar(&self, statement: &str) -> String {
        let rows = self.db.query(&statement.replace("{schema}", &self.schema).replace("{infra}", &self.infra), &[]).await.unwrap();
        rows[0].try_get::<_, String>(0).unwrap()
    }

    /// The actor row id of the account behind an access token.
    async fn actor_of(&self, access: &str) -> i64 {
        let subject = claims(access)["sub"].as_str().unwrap().to_owned();
        self.scalar(&format!("SELECT actor_id::text FROM {{schema}}.aip_principals WHERE subject = '{subject}'")).await.parse().unwrap()
    }

    async fn note_for(&self, actor: i64, body: &str) {
        self.sql(&format!("INSERT INTO {{schema}}.note(owner_id, body) VALUES ({actor}, '{body}')")).await;
    }

    async fn finish(mut self) {
        if let Some(child) = self.child.take() {
            stop(child).await;
        }
        let _ = self.db.batch_execute(&format!("DROP SCHEMA IF EXISTS {} CASCADE; DROP SCHEMA IF EXISTS {} CASCADE", self.schema, self.infra)).await;
    }

    fn external_token(&self, subject: &str) -> String {
        self.token_signed(&self.external_key, "ext", json!({"sub": subject}))
    }

    /// A token for `extra["sub"]` signed with `key` under `kid`; `extra` adds claims (for example `sid`).
    fn token_signed(&self, key: &RsaPrivateKey, kid: &str, extra: Value) -> String {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let mut header = Header::new(Algorithm::RS256);
        header.typ = Some("at+jwt".into());
        header.kid = Some(kid.into());
        let key = EncodingKey::from_rsa_der(key.to_pkcs1_der().unwrap().as_bytes());
        let mut claims = json!({"iss": ISSUER, "aud": AUDIENCE, "iat": now, "nbf": now, "exp": now + 300});
        claims.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        encode(&header, &claims, &key).unwrap()
    }
}

async fn stop(mut child: tokio::process::Child) {
    let id = child.id().unwrap();
    let status = std::process::Command::new("kill").args(["-TERM", &id.to_string()]).status().unwrap();
    assert!(status.success());
    assert!(tokio::time::timeout(Duration::from_secs(10), child.wait()).await.unwrap().unwrap().success());
}

fn claims(token: &str) -> Value {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap()).unwrap()
}

fn header(token: &str) -> Value {
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').next().unwrap()).unwrap()).unwrap()
}

fn set_cookie(reply: &Reply) -> String {
    reply.headers.get("set-cookie").unwrap_or_else(|| panic!("a Set-Cookie header: {:?} {}", reply.headers, reply.body)).clone()
}

fn refresh_of(reply: &Reply) -> String {
    set_cookie(reply).strip_prefix("refresh_token=").unwrap().split(';').next().unwrap().to_owned()
}

fn access_of(reply: &Reply) -> String {
    reply.body["access_token"].as_str().unwrap_or_else(|| panic!("an access token: {} {}", reply.status, reply.body)).to_owned()
}

fn bodies(reply: &Reply) -> Vec<String> {
    reply.body["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("rows: {} {}", reply.status, reply.body))
        .iter()
        .map(|row| row["body"].as_str().unwrap().to_owned())
        .collect()
}

/// The wire answer of a refused credential. `/auth/*` routes carry it on HTTP 401; the data routes carry the same code in their
/// usual in-body answer.
fn assert_refused(reply: &Reply, why: &str) {
    assert_eq!(reply.body["code"], "WIRE.UNAUTHENTICATED", "{why}: {} {}", reply.status, reply.body);
    if reply.body.get("reason").is_some() {
        assert_eq!(reply.status, 401, "{why}");
    }
}

/// A service read that was answered as the anonymous caller: it succeeded and saw none of the account's rows.
fn assert_anonymous(reply: &Reply, why: &str) {
    assert_eq!((reply.status, &reply.body["ok"]), (200, &json!(true)), "{why}: {}", reply.body);
    assert_eq!(reply.body["rows"], json!([]), "{why}: the request was not authenticated as the account");
}

fn without_request_id(reply: &Reply) -> Value {
    let mut body = reply.body.clone();
    body.as_object_mut().unwrap().remove("requestId");
    body
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signup_login_own_read_rotation_replay_and_logout() {
    let fx = Fixture::start(json!({})).await;
    let email = "Ada@Example.com";

    let free = fx.auth("/auth/check-email", json!({"email": email}), None, None).await;
    assert_eq!((free.status, &free.body["ok"], &free.body["is_duplicate"]), (200, &json!(true), &json!(false)), "{}", free.body);

    let signup = fx.signup(email).await;
    assert_eq!(signup.status, 201, "{}", signup.body);
    assert_eq!(signup.body["ok"], true);
    assert_eq!(signup.body["token_type"], "Bearer");
    assert!(signup.body["expires_at"].is_number(), "{}", signup.body);
    let keys: Vec<&String> = signup.body.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["access_token", "expires_at", "ok", "token_type"], "the reply shape is the MySQL credential service's");
    let cookie = set_cookie(&signup);
    assert!(cookie.contains("HttpOnly") && cookie.contains("Path=/auth") && cookie.contains("SameSite=Lax") && cookie.contains("Secure"), "{cookie}");
    assert!(!signup.body.to_string().contains(&refresh_of(&signup)), "the refresh token is only in the cookie");

    let first = access_of(&signup);
    let (head, body) = (header(&first), claims(&first));
    assert_eq!((head["alg"].as_str(), head["typ"].as_str(), head["kid"].as_str()), (Some("RS256"), Some("at+jwt"), Some("acct")));
    assert_eq!((body["iss"].as_str(), body["aud"].as_str()), (Some(ISSUER), Some(AUDIENCE)));
    assert!(body["exp"].as_u64().unwrap() - body["iat"].as_u64().unwrap() <= 900, "{body}");
    assert!(body["sid"].is_string() && body["sub"].is_string(), "{body}");

    let duplicate = fx.signup("ada@example.com").await;
    assert_eq!(
        (duplicate.status, &duplicate.body["code"], &duplicate.body["reason"]),
        (409, &json!("WIRE.ALREADY_EXISTS"), &json!("duplicate_email"))
    );
    let taken = fx.auth("/auth/check-email", json!({"email": "ADA@example.com"}), None, None).await;
    assert_eq!(taken.body["is_duplicate"], true, "{}", taken.body);

    // The access token is an ordinary session of the account's own actor: the service reads only that actor's rows.
    let me = fx.actor_of(&first).await;
    fx.sql("INSERT INTO {schema}.member(id, email, name) VALUES (9001, 'other@example.com', 'Other')").await;
    fx.note_for(me, "mine").await;
    fx.note_for(9001, "theirs").await;
    assert_eq!(bodies(&fx.notes(&first).await), ["mine"]);
    assert_eq!(
        fx.scalar("SELECT email FROM {schema}.member WHERE id = (SELECT actor_id FROM {schema}.aip_principals LIMIT 1)").await,
        "Ada@Example.com",
        "the actor row keeps the address as typed; accounts are matched on the normalised form"
    );

    // A second login is its own family. Its refresh token rotates on use, and the old one is then a replay.
    let login = fx.login(email, PASSWORD).await;
    assert_eq!(login.status, 200, "{}", login.body);
    let (second_access, second_cookie) = (access_of(&login), refresh_of(&login));
    assert_ne!(claims(&second_access)["sid"], body["sid"]);
    let rotated = fx.auth("/auth/reissue", json!({}), Some(&second_cookie), None).await;
    assert_eq!(rotated.status, 200, "{}", rotated.body);
    let newest = refresh_of(&rotated);
    assert_ne!(newest, second_cookie, "every use issues the next refresh token");
    assert_eq!(claims(&access_of(&rotated))["sid"], claims(&second_access)["sid"], "a reissue stays in its login family");
    assert_eq!(bodies(&fx.notes(&access_of(&rotated)).await), ["mine"]);

    let replay = fx.auth("/auth/reissue", json!({}), Some(&second_cookie), None).await;
    assert_refused(&replay, "a used refresh token is a replay");
    assert_eq!(replay.body["reason"], "refresh_token_reused", "the same reason string as the MySQL credential service");
    assert_refused(&fx.auth("/auth/reissue", json!({}), Some(&newest), None).await, "the replay revoked the whole family");
    assert_refused(&fx.notes(&access_of(&rotated)).await, "and the family's access tokens stop working");
    assert_eq!(bodies(&fx.notes(&first).await), ["mine"], "another login family is untouched");

    // Logout ends the session: the cookie is cleared and neither the refresh token nor the access token works afterwards.
    let third = fx.login(email, PASSWORD).await;
    let (third_access, third_cookie) = (access_of(&third), refresh_of(&third));
    let out = fx.auth("/auth/logout", json!({}), Some(&third_cookie), None).await;
    assert_eq!((out.status, &out.body["ok"]), (200, &json!(true)), "{}", out.body);
    assert!(set_cookie(&out).contains("Max-Age=0"), "{}", set_cookie(&out));
    assert_refused(&fx.auth("/auth/reissue", json!({}), Some(&third_cookie), None).await, "logged out");
    assert_refused(&fx.notes(&third_access).await, "logged out");
    assert_eq!(bodies(&fx.notes(&first).await), ["mine"]);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failures_are_generic_and_the_caller_never_chooses_an_actor_or_role() {
    let fx = Fixture::start(json!({})).await;
    assert_eq!(fx.signup("real@example.com").await.status, 201);

    let wrong = fx.login("real@example.com", "not the password").await;
    let unknown = fx.login("nobody@example.com", "not the password").await;
    assert_eq!((wrong.status, unknown.status), (401, 401));
    assert_eq!(without_request_id(&wrong), without_request_id(&unknown), "a wrong password and an unknown address answer the same");
    assert_eq!((&wrong.body["code"], &wrong.body["reason"]), (&json!("WIRE.UNAUTHENTICATED"), &json!("invalid_credentials")));
    assert!(!wrong.headers.contains_key("set-cookie"));

    let accounts_before = fx.scalar("SELECT count(*)::text FROM {infra}.aip_accounts").await;
    for smuggled in [
        json!({"role": "ADMIN"}),
        json!({"actor": 1}),
        json!({"actor_id": 1}),
        json!({"user_id": 1}),
        json!({"subject": "x"}),
        json!({"tenant": "t"}),
    ] {
        let mut body = json!({"email": "x@example.com", "password": PASSWORD, "name": "Test User"});
        body.as_object_mut().unwrap().extend(smuggled.as_object().unwrap().clone());
        let reply = fx.auth("/auth/signup", body, None, None).await;
        assert_eq!((reply.status, &reply.body["code"]), (422, &json!("WIRE.BAD_VALUE")), "{smuggled}: {}", reply.body);
    }
    assert_eq!(fx.scalar("SELECT count(*)::text FROM {infra}.aip_accounts").await, accounts_before, "nothing was created");
    let obo = http(
        &fx.address,
        "/auth/login",
        &[("Content-Type", "application/json"), ("Origin", ORIGIN), ("x-aip-on-behalf-of", "1")],
        &json!({"email": "real@example.com", "password": PASSWORD}),
    )
    .await;
    assert_ne!(obo.status, 200, "{}", obo.body);

    for (body, reason) in [
        (json!({"email": "x@example.com", "password": "short", "name": "Test User"}), "password_length"),
        (json!({"email": "not-an-email", "password": PASSWORD, "name": "Test User"}), "email_invalid"),
        (json!({"email": "a<b@example.com", "password": PASSWORD, "name": "Test User"}), "email_invalid"),
        (json!({"email": "a,b@example.com", "password": PASSWORD, "name": "Test User"}), "email_invalid"),
        (json!({"email": "a\"b@example.com", "password": PASSWORD, "name": "Test User"}), "email_invalid"),
        (json!({"email": "a@exa_mple.com", "password": PASSWORD, "name": "Test User"}), "email_invalid"),
        (json!({"email": "a@例え.jp", "password": PASSWORD, "name": "Test User"}), "email_invalid"),
        (json!({"email": "x@example.com", "password": PASSWORD, "name": "T"}), "name_length"),
        (json!({"email": "x@example.com", "password": PASSWORD}), "name_required"),
    ] {
        let reply = fx.auth("/auth/signup", body.clone(), None, None).await;
        assert_eq!((reply.status, reply.body["reason"].as_str()), (422, Some(reason)), "{body}: {}", reply.body);
    }
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signup_is_closed_unless_the_operator_opens_it_and_the_cli_creates_accounts() {
    let fx = Fixture::start(json!({"signup": "closed"})).await;
    let refused = fx.signup("new@example.com").await;
    assert_eq!((refused.status, &refused.body["code"], &refused.body["reason"]), (403, &json!("WIRE.ACCESS_DENIED"), &json!("signup_closed")));
    let created = fx
        .run(
            &["accounts", "create", "--email", "Op@Example.com", "--name", "Operator", "--password-env", "PG_ACCT_PASSWORD"],
            &[("PG_ACCT_PASSWORD", PASSWORD)],
        )
        .await;
    assert!(created.status.success(), "{}", String::from_utf8_lossy(&created.stderr));
    let shown = fx.cli(&["accounts", "show", "--email", "op@example.com"]).await;
    assert_eq!((&shown["found"], &shown["disabled"]), (&json!(true), &json!(false)), "{shown}");
    let login = fx.login("op@example.com", PASSWORD).await;
    assert_eq!(login.status, 200, "{}", login.body);
    let actor = fx.actor_of(&access_of(&login)).await;
    fx.note_for(actor, "operator note").await;
    assert_eq!(bodies(&fx.notes(&access_of(&login)).await), ["operator note"]);
    assert!(!String::from_utf8_lossy(&created.stdout).contains(PASSWORD));
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recovery_by_mailed_code_is_attempt_limited_and_ends_every_older_session() {
    let fx = Fixture::start(json!({})).await;
    let email = "reset@example.com";
    let first = fx.signup(email).await;
    let (stale_access, stale_cookie) = (access_of(&first), refresh_of(&first));
    let other = fx.login(email, PASSWORD).await;
    let other_access = access_of(&other);
    let me = fx.actor_of(&stale_access).await;
    fx.note_for(me, "kept").await;
    assert_eq!(bodies(&fx.notes(&stale_access).await), ["kept"]);

    // The same 200 whether or not the address has an account, and a mail only for one that has.
    let ask = fx.auth("/auth/email/verification", json!({"email": email}), None, None).await;
    let ghost = fx.auth("/auth/email/verification", json!({"email": "ghost@example.com"}), None, None).await;
    assert_eq!((ask.status, ghost.status), (200, 200));
    assert_eq!(ask.body, ghost.body);
    fx.mailer.wait_for(email, 1).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((fx.mailer.count_for(email), fx.mailer.count_for("ghost@example.com")), (1, 0));
    let code = fx.mailer.code_for(email);
    assert_eq!(code.len(), 8, "a code asked for without a session has eight digits");
    let wrong = if code == "00000000" { "11111111" } else { "00000000" };

    // Three wrong answers lock the code; the right one no longer works.
    for _ in 0..3 {
        let reply = fx.auth("/auth/password/verification", json!({"email": email, "code": wrong}), None, None).await;
        assert_eq!((reply.status, &reply.body["code"]), (400, &json!("WIRE.BAD_VALUE")), "{}", reply.body);
    }
    let locked = fx.auth("/auth/password/verification", json!({"email": email, "code": code}), None, None).await;
    assert_ne!(locked.status, 200, "{}", locked.body);
    assert!(locked.body.get("reset_token").is_none());

    // A new code is refused until the resend interval has passed, then replaces the locked one.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    fx.auth("/auth/email/verification", json!({"email": email}), None, None).await;
    fx.mailer.wait_for(email, 2).await;
    let fresh = fx.mailer.code_for(email);
    let exchanged = fx.auth("/auth/password/verification", json!({"email": email, "code": fresh}), None, None).await;
    assert_eq!(exchanged.status, 200, "{}", exchanged.body);
    let token = exchanged.body["reset_token"].as_str().unwrap().to_owned();
    let replayed_code = fx.auth("/auth/password/verification", json!({"email": email, "code": fresh}), None, None).await;
    assert_ne!(replayed_code.status, 200, "a code is used once");

    let weak = fx.auth("/auth/password", json!({"email": email, "reset_token": token, "new_password": "short"}), None, None).await;
    assert_eq!(weak.status, 422, "{}", weak.body);
    let badtoken =
        fx.auth("/auth/password", json!({"email": email, "reset_token": "not-it", "new_password": "a brand new password"}), None, None).await;
    assert_eq!(badtoken.status, 400, "{}", badtoken.body);
    let changed = fx.auth("/auth/password", json!({"email": email, "reset_token": token, "new_password": "a brand new password"}), None, None).await;
    assert_eq!(changed.status, 200, "{}", changed.body);
    assert_eq!(changed.body["ok"], true);

    // Everything before the reset is over: refresh tokens, access tokens, and the old password. The floor is in the principal.
    assert_refused(&fx.auth("/auth/reissue", json!({}), Some(&stale_cookie), None).await, "refresh before reset");
    assert_refused(&fx.notes(&stale_access).await, "access before reset");
    assert_refused(&fx.notes(&other_access).await, "access of the other session before reset");
    assert_eq!(fx.login(email, PASSWORD).await.status, 401, "the old password");
    assert!(
        fx.scalar("SELECT min_iat::text FROM {schema}.aip_principals WHERE actor_id = (SELECT actor_id FROM {schema}.aip_principals LIMIT 1)")
            .await
            .parse::<i64>()
            .unwrap()
            > 0
    );
    let again = fx.login(email, "a brand new password").await;
    assert_eq!(again.status, 200, "{}", again.body);
    assert_eq!(bodies(&fx.notes(&access_of(&again)).await), ["kept"]);
    let reused = fx.auth("/auth/password", json!({"email": email, "reset_token": token, "new_password": "yet another password"}), None, None).await;
    assert_eq!(reused.status, 400, "a reset token is used once: {}", reused.body);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_password_change_with_a_session_ends_the_other_sessions_and_keeps_this_one() {
    let fx = Fixture::start(json!({})).await;
    let email = "change@example.com";
    let one = fx.signup(email).await;
    let two = fx.login(email, PASSWORD).await;
    let (one_access, two_access, two_cookie) = (access_of(&one), access_of(&two), refresh_of(&two));
    let me = fx.actor_of(&two_access).await;
    fx.note_for(me, "n").await;

    // A mailbox route needs a session; without one it is refused like any other bearer route.
    let nobody = fx.auth("/auth/email/verification", json!({}), None, None).await;
    assert_eq!((nobody.status, nobody.body["reason"].as_str()), (422, Some("email_required")), "no session and no address: {}", nobody.body);
    let forged = fx.auth("/auth/email/verification", json!({}), None, Some("not.a.token")).await;
    assert_refused(&forged, "a bearer that is no token");
    let ask = fx.auth("/auth/email/verification", json!({}), None, Some(&two_access)).await;
    assert_eq!(ask.status, 200, "{}", ask.body);
    let code = fx.mailer.code_for(email);
    assert_eq!(code.len(), 6, "a code asked for with a session keeps the six digits of the MySQL adapter");
    let too_soon = fx.auth("/auth/email/verification", json!({}), None, Some(&two_access)).await;
    assert_eq!(
        (too_soon.status, too_soon.body["reason"].as_str()),
        (429, Some("resend_too_soon")),
        "a second code inside the resend interval: {}",
        too_soon.body
    );
    assert_eq!(fx.mailer.count_for(email), 1, "and no second mail was sent");
    let exchanged = fx.auth("/auth/password/verification", json!({"code": code}), None, Some(&two_access)).await;
    assert_eq!(exchanged.status, 200, "{}", exchanged.body);
    let token = exchanged.body["reset_token"].as_str().unwrap();
    let changed = fx.auth("/auth/password", json!({"reset_token": token, "new_password": "the changed password"}), None, Some(&two_access)).await;
    assert_eq!(changed.status, 200, "{}", changed.body);

    assert_refused(&fx.notes(&one_access).await, "the other session ended");
    assert_eq!(bodies(&fx.notes(&two_access).await), ["n"], "the session that changed the password stays");
    assert_eq!(fx.auth("/auth/reissue", json!({}), Some(&two_cookie), None).await.status, 200);
    assert_eq!(fx.login(email, PASSWORD).await.status, 401);
    assert_eq!(fx.login(email, "the changed password").await.status, 200);

    // The mailbox is confirmed with the same code mechanism.
    assert_eq!(fx.scalar("SELECT (email_verified_at IS NULL)::text FROM {infra}.aip_accounts").await, "true");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert_eq!(fx.auth("/auth/email/verification", json!({}), None, Some(&two_access)).await.status, 200);
    let confirmed = fx.auth("/auth/email/verify", json!({"code": fx.mailer.code_for(email)}), None, Some(&two_access)).await;
    assert_eq!(confirmed.status, 200, "{}", confirmed.body);
    assert_eq!(fx.scalar("SELECT (email_verified_at IS NOT NULL)::text FROM {infra}.aip_accounts").await, "true");
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn idle_and_absolute_lifetimes_end_a_session() {
    let fx = Fixture::start(json!({"session": {"refresh_idle_secs": 3600, "refresh_absolute_secs": 7200}})).await;
    let email = "expiry@example.com";
    let idle = fx.signup(email).await;
    let (idle_access, idle_cookie) = (access_of(&idle), refresh_of(&idle));
    let me = fx.actor_of(&idle_access).await;
    fx.note_for(me, "n").await;
    // The refresh token lives at most the idle time (and never past the absolute end); both are the configured seconds.
    let window: i64 =
        fx.scalar("SELECT extract(epoch FROM (expires_at - created_at))::bigint::text FROM {infra}.aip_auth_refresh_tokens").await.parse().unwrap();
    assert!((3599..=3601).contains(&window), "idle window {window}");
    let absolute: i64 = fx
        .scalar("SELECT extract(epoch FROM (absolute_expires_at - created_at))::bigint::text FROM {infra}.aip_auth_sessions")
        .await
        .parse()
        .unwrap();
    assert!((7199..=7201).contains(&absolute), "absolute window {absolute}");

    // Idle: the unused refresh token is past its time.
    fx.sql("UPDATE {infra}.aip_auth_refresh_tokens SET expires_at = clock_timestamp() - interval '1 second'").await;
    assert_refused(&fx.auth("/auth/reissue", json!({}), Some(&idle_cookie), None).await, "idle expiry");

    // Absolute: a session that is being used still ends at its absolute time.
    let busy = fx.login(email, PASSWORD).await;
    let (busy_access, busy_cookie) = (access_of(&busy), refresh_of(&busy));
    let used = fx.auth("/auth/reissue", json!({}), Some(&busy_cookie), None).await;
    assert_eq!(used.status, 200, "{}", used.body);
    fx.sql("UPDATE {infra}.aip_auth_sessions SET absolute_expires_at = clock_timestamp() - interval '1 second' WHERE revoked_at IS NULL").await;
    assert_refused(&fx.auth("/auth/reissue", json!({}), Some(&refresh_of(&used)), None).await, "absolute expiry");
    assert_refused(&fx.notes(&busy_access).await, "the access token of an expired session");
    assert_refused(&fx.notes(&access_of(&used)).await, "the access token of an expired session");
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_disabled_or_revoked_principal_is_refused_everywhere() {
    let fx = Fixture::start(json!({"api_keys": {"enabled": true}})).await;
    let email = "gone@example.com";
    let login = fx.signup(email).await;
    let (access, cookie) = (access_of(&login), refresh_of(&login));
    let subject = claims(&access)["sub"].as_str().unwrap().to_owned();
    let me = fx.actor_of(&access).await;
    fx.note_for(me, "n").await;
    let key = fx.cli(&["api-key", "issue", "--subject", &subject]).await["apiKey"].as_str().unwrap().to_owned();
    assert_eq!(bodies(&fx.notes(&key).await), ["n"]);

    let disabled = fx.cli(&["accounts", "disable", "--email", email]).await;
    assert_eq!(disabled["disabled"], true, "{disabled}");
    assert_refused(&fx.notes(&access).await, "access token of a disabled account");
    assert_refused(&fx.notes(&key).await, "API key of a disabled account");
    assert_refused(&fx.auth("/auth/reissue", json!({}), Some(&cookie), None).await, "refresh of a disabled account");
    let blocked = fx.login(email, PASSWORD).await;
    assert_eq!(
        without_request_id(&blocked),
        without_request_id(&fx.login("nobody@example.com", PASSWORD).await),
        "a disabled account looks like an unknown one"
    );
    assert_eq!(blocked.status, 401);

    fx.cli(&["accounts", "enable", "--email", email]).await;
    let back = fx.login(email, PASSWORD).await;
    assert_eq!(back.status, 200, "{}", back.body);
    assert_eq!(bodies(&fx.notes(&access_of(&back)).await), ["n"]);
    assert_refused(&fx.notes(&access).await, "tokens that ended stay ended after enabling");

    // `principal revoke` is the operator's switch for any principal, built-in account or external.
    fx.cli(&["principal", "revoke", "--subject", &subject]).await;
    assert_refused(&fx.notes(&access_of(&back)).await, "revoked principal");
    assert_refused(&fx.notes(&key).await, "API key of a revoked principal");
    let revoked_login = fx.login(email, PASSWORD).await;
    assert_eq!(
        (revoked_login.status, &revoked_login.body["reason"]),
        (403, &json!("account_disabled")),
        "a revoked principal cannot open a session: {}",
        revoked_login.body
    );
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn api_keys_are_bound_hashed_expiring_rotating_and_revocable() {
    let fx = Fixture::start(json!({"api_keys": {"enabled": true, "max_lifetime_days": 30}})).await;
    let signup = fx.signup("keys@example.com").await;
    let subject = claims(&access_of(&signup))["sub"].as_str().unwrap().to_owned();
    let me = fx.actor_of(&access_of(&signup)).await;
    fx.note_for(me, "mine").await;
    fx.sql("INSERT INTO {schema}.member(id, email, name) VALUES (9002, 'b@example.com', 'B')").await;
    fx.note_for(9002, "bs").await;

    let issued = fx.cli(&["api-key", "issue", "--subject", &subject, "--label", "ci"]).await;
    let (key, key_id) = (issued["apiKey"].as_str().unwrap().to_owned(), issued["keyId"].as_str().unwrap().to_owned());
    assert!(key.starts_with(&format!("aipk_{key_id}_")), "{key}");
    assert_eq!(bodies(&fx.notes(&key).await), ["mine"], "a key reads as its principal's actor and nobody else's rows");
    let stored = fx.scalar(&format!("SELECT count(*)::text FROM {{infra}}.aip_api_keys WHERE key_id = '{key_id}' AND position(secret_hash::text IN '{key}') = 0 AND octet_length(secret_hash) = 32")).await;
    assert_eq!(stored, "1", "only a digest is stored");
    let listed = fx.cli(&["api-key", "list", "--subject", &subject]).await;
    assert!(!listed.to_string().contains(&key), "a listing never shows a secret: {listed}");
    let window: i64 = fx
        .scalar(&format!("SELECT extract(epoch FROM (expires_at - created_at))::bigint::text FROM {{infra}}.aip_api_keys WHERE key_id = '{key_id}'"))
        .await
        .parse()
        .unwrap();
    assert!((30 * 86400 - 2..=30 * 86400 + 2).contains(&window), "the default lifetime is the configured maximum: {window}");
    let too_long = fx.cli_refused(&["api-key", "issue", "--subject", &subject, "--ttl-days", "31"]).await;
    assert!(too_long.to_string().contains("API_KEY"), "a lifetime past the maximum is refused: {too_long}");
    assert_eq!(
        fx.cli_refused(&["api-key", "issue", "--subject", "no-such-principal"]).await["ok"],
        json!(false),
        "a key needs an existing principal"
    );

    // A wrong secret, a malformed key and a key of an unknown id are the same refusal.
    let forged = format!("aipk_{key_id}_{}", "0".repeat(64));
    assert_refused(&fx.notes(&forged).await, "forged secret");
    assert_refused(&fx.notes(&format!("aipk_{}_{}", "f".repeat(16), "0".repeat(64))).await, "unknown key id");
    assert_refused(&fx.notes("aipk_short").await, "malformed key");

    // Rotation: the new key works, the old one stops at once.
    let rotated = fx.cli(&["api-key", "rotate", "--key-id", &key_id]).await;
    let new_key = rotated["apiKey"].as_str().unwrap().to_owned();
    assert_ne!(new_key, key);
    assert_eq!(bodies(&fx.notes(&new_key).await), ["mine"]);
    assert_refused(&fx.notes(&key).await, "the rotated-out key");

    // Expiry.
    let new_id = rotated["keyId"].as_str().unwrap().to_owned();
    fx.sql(&format!("UPDATE {{infra}}.aip_api_keys SET expires_at = clock_timestamp() - interval '1 second' WHERE key_id = '{new_id}'")).await;
    assert_refused(&fx.notes(&new_key).await, "an expired key");
    assert_eq!(
        fx.cli_refused(&["api-key", "rotate", "--key-id", &new_id]).await["ok"],
        json!(false),
        "an expired key is not rotated into a fresh one"
    );

    // Revocation.
    let third = fx.cli(&["api-key", "issue", "--subject", &subject]).await;
    let (third_key, third_id) = (third["apiKey"].as_str().unwrap().to_owned(), third["keyId"].as_str().unwrap().to_owned());
    assert_eq!(bodies(&fx.notes(&third_key).await), ["mine"]);
    assert_eq!(fx.cli(&["api-key", "revoke", "--key-id", &third_id]).await["revoked"], true);
    assert_refused(&fx.notes(&third_key).await, "a revoked key");

    // A key for an external principal (bound by the operator) reads as that principal's actor, never wider.
    fx.cli(&["principal", "bind", "--subject", "ext-1", "--actor", "9002"]).await;
    let ext_key = fx.cli(&["api-key", "issue", "--subject", "ext-1"]).await["apiKey"].as_str().unwrap().to_owned();
    assert_eq!(bodies(&fx.notes(&ext_key).await), ["bs"]);
    // An API key does not open the account routes (they are for sessions), and it cannot mint anything.
    let as_session = fx.auth("/auth/email/verification", json!({}), None, Some(&ext_key)).await;
    assert_ne!(as_session.status, 200, "{}", as_session.body);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn api_keys_are_refused_while_the_feature_is_off_and_external_tokens_are_unchanged() {
    let fx = Fixture::start(json!({})).await;
    let signup = fx.signup("plain@example.com").await;
    let subject = claims(&access_of(&signup))["sub"].as_str().unwrap().to_owned();
    // The operator command refuses too, so a disabled feature leaves no issued key behind.
    let refused = fx.cli_refused(&["api-key", "issue", "--subject", &subject]).await;
    assert_eq!(refused["code"], "API_KEYS_DISABLED", "{refused}");
    assert_refused(&fx.notes(&format!("aipk_{}_{}", "a".repeat(16), "b".repeat(64))).await, "API keys are off");

    // A token signed by the external identity provider carries no `sid` and takes the unchanged JWT path, beside the account tokens.
    fx.sql("INSERT INTO {schema}.member(id, email, name) VALUES (9003, 'ext@example.com', 'Ext')").await;
    fx.note_for(9003, "external").await;
    fx.cli(&["principal", "bind", "--subject", "idp-user", "--actor", "9003"]).await;
    assert_eq!(bodies(&fx.notes(&fx.external_token("idp-user")).await), ["external"]);
    assert_refused(&fx.notes(&fx.external_token("unbound-user")).await, "an unbound subject");
    fx.cli(&["principal", "revoke", "--subject", "idp-user"]).await;
    assert_refused(&fx.notes(&fx.external_token("idp-user")).await, "a revoked external principal");
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repeated_wrong_passwords_lock_the_account_behind_the_same_generic_answer() {
    let fx = Fixture::start(json!({"login_lockout": {"max_failures": 3, "lock_secs": 60}})).await;
    let email = "lock@example.com";
    assert_eq!(fx.signup(email).await.status, 201);
    let generic = without_request_id(&fx.login(email, "wrong one").await);
    for _ in 0..2 {
        assert_eq!(without_request_id(&fx.login(email, "wrong two").await), generic);
    }
    // The third failure locked it: the right password is now answered exactly like a wrong one, and nothing says the account exists.
    let locked = fx.login(email, PASSWORD).await;
    assert_eq!((locked.status, without_request_id(&locked)), (401, generic), "{}", locked.body);
    fx.sql("UPDATE {infra}.aip_accounts SET locked_until = clock_timestamp() - interval '1 second'").await;
    assert_eq!(fx.login(email, PASSWORD).await.status, 200, "the lock ends by itself");
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_recovery_answers_accumulate_across_reissued_codes() {
    let fx = Fixture::start(json!({"mail": {"integration": "mail_send", "max_attempts": 3, "resend_interval_secs": 1, "recovery_max_failures": 4, "recovery_window_secs": 3600}})).await;
    let email = "guess@example.com";
    assert_eq!(fx.signup(email).await.status, 201);
    let ask = |n: usize| {
        let fx = &fx;
        async move {
            fx.auth("/auth/email/verification", json!({"email": email}), None, None).await;
            fx.mailer.wait_for(email, n).await;
            fx.mailer.code_for(email)
        }
    };
    let wrong = |code: &str| if code.starts_with('0') { "99999999".to_owned() } else { "00000000".to_owned() };
    let exchange = |code: String| {
        let fx = &fx;
        async move { fx.auth("/auth/password/verification", json!({"email": email, "code": code}), None, None).await }
    };
    let first = ask(1).await;
    for _ in 0..3 {
        assert_eq!(exchange(wrong(&first)).await.status, 400);
    }
    // A fresh code resets the per-code count (3) but not the account's window (4 wrong answers in an hour).
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let second = ask(2).await;
    assert_eq!(exchange(wrong(&second)).await.status, 400);
    assert_eq!(fx.scalar("SELECT failures::text FROM {infra}.aip_auth_recovery_failures").await, "4");
    let refused = exchange(second.clone()).await;
    assert_eq!(
        (refused.status, refused.body["reason"].as_str()),
        (400, Some("verification_invalid")),
        "the right code is refused once the window is used up: {}",
        refused.body
    );
    assert!(refused.body.get("reset_token").is_none());
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let third = ask(3).await;
    assert_ne!(exchange(third.clone()).await.status, 200, "reissuing does not buy more guesses");

    // The window passes: the account can recover again.
    fx.sql("UPDATE {infra}.aip_auth_recovery_failures SET window_start = clock_timestamp() - interval '2 hours'").await;
    let ok = exchange(third).await;
    assert_eq!(ok.status, 200, "{}", ok.body);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn credential_routes_are_rate_limited_per_address_and_in_total() {
    let fx = Fixture::start(json!({"rate_limit": {"global_per_minute": 1000, "per_email_per_minute": 3}})).await;
    assert_eq!(fx.signup("limited@example.com").await.status, 201);
    assert_eq!(fx.login("limited@example.com", PASSWORD).await.status, 200);
    assert_eq!(fx.login("limited@example.com", PASSWORD).await.status, 200);
    let limited = fx.login("limited@example.com", PASSWORD).await;
    assert_eq!(
        (limited.status, &limited.body["code"], &limited.body["reason"]),
        (429, &json!("WIRE.RATE_LIMITED"), &json!("rate_limited")),
        "{}",
        limited.body
    );
    assert_eq!(fx.login("someone-else@example.com", PASSWORD).await.status, 401, "another address has its own budget");
    fx.finish().await;

    let fx = Fixture::start(json!({"rate_limit": {"global_per_minute": 3, "per_email_per_minute": 100}})).await;
    for n in 0..3 {
        assert_eq!(fx.login(&format!("u{n}@example.com"), PASSWORD).await.status, 401);
    }
    assert_eq!(fx.login("u9@example.com", PASSWORD).await.status, 429, "the total budget of the hashing routes is spent");
    let free = fx.auth("/auth/check-email", json!({"email": "free@example.com"}), None, None).await;
    assert_eq!(free.status, 200, "routes that do not hash have a budget of their own: {}", free.body);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failing_mail_provider_does_not_tell_recovery_callers_which_addresses_exist() {
    let fx = Fixture::start(json!({})).await;
    let email = "mailfail@example.com";
    let signup = fx.signup(email).await;
    fx.mailer.fail.store(true, std::sync::atomic::Ordering::SeqCst);
    let real = fx.auth("/auth/email/verification", json!({"email": email}), None, None).await;
    let ghost = fx.auth("/auth/email/verification", json!({"email": "nobody@example.com"}), None, None).await;
    assert_eq!((real.status, ghost.status), (200, 200), "{} {}", real.body, ghost.body);
    assert_eq!(real.body, ghost.body);
    fx.mailer.wait_for(email, 1).await;
    // A caller with a session is told: that route is about their own mailbox.
    let own = fx.auth("/auth/email/verification", json!({}), None, Some(&access_of(&signup))).await;
    assert_eq!((own.status, own.body["reason"].as_str()), (503, Some("mail_failed")), "{}", own.body);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_signing_key_not_a_sid_claim_decides_whether_a_token_is_a_built_in_session() {
    let fx = Fixture::start(json!({})).await;
    let signup = fx.signup("kid@example.com").await;
    let subject = claims(&access_of(&signup))["sub"].as_str().unwrap().to_owned();
    fx.sql("INSERT INTO {schema}.member(id, email, name) VALUES (9004, 'sid@example.com', 'Sid')").await;
    fx.note_for(9004, "oidc").await;
    fx.cli(&["principal", "bind", "--subject", "idp-sid", "--actor", "9004"]).await;

    // Standard OIDC providers send `sid` too. Their tokens are external tokens: no login-session lookup applies.
    let external = fx.token_signed(&fx.external_key, "ext", json!({"sub": "idp-sid", "sid": "an-idp-session-id"}));
    assert_eq!(bodies(&fx.notes(&external).await), ["oidc"], "an external token with a sid claim is served");
    // A token of the provider's own key is a built-in session or nothing.
    let no_sid = fx.token_signed(&fx.signing_key, "acct", json!({"sub": subject}));
    assert_refused(&fx.notes(&no_sid).await, "own key, no login session");
    let dead_sid = fx.token_signed(&fx.signing_key, "acct", json!({"sub": subject, "sid": uuid::Uuid::new_v4().to_string()}));
    assert_refused(&fx.notes(&dead_sid).await, "own key, no such session");
    assert_eq!(bodies(&fx.notes(&access_of(&signup)).await).len(), 0, "the real session still works (this account has no notes)");
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ended_sessions_are_cleared_by_ordinary_traffic_after_the_replay_grace() {
    let fx = Fixture::start(json!({})).await;
    let email = "purge@example.com";
    let one = fx.signup(email).await;
    let two = fx.login(email, PASSWORD).await;
    for reply in [&one, &two] {
        fx.auth("/auth/logout", json!({}), Some(&refresh_of(reply)), None).await;
    }
    let old = claims(&access_of(&one))["sid"].as_str().unwrap().to_owned();
    let recent = claims(&access_of(&two))["sid"].as_str().unwrap().to_owned();
    fx.sql(&format!("UPDATE {{infra}}.aip_auth_sessions SET revoked_at = clock_timestamp() - interval '8 days' WHERE family = '{old}'::uuid")).await;
    fx.sql(&format!("UPDATE {{infra}}.aip_auth_sessions SET revoked_at = clock_timestamp() - interval '1 day' WHERE family = '{recent}'::uuid"))
        .await;
    // Reissue without a cookie is the cheapest request that takes the same path as every other; about one in 32 runs the clean-up.
    let mut gone = false;
    for _ in 0..600 {
        fx.auth("/auth/reissue", json!({}), None, None).await;
        if fx.scalar(&format!("SELECT count(*)::text FROM {{infra}}.aip_auth_sessions WHERE family = '{old}'::uuid")).await == "0" {
            gone = true;
            break;
        }
    }
    assert!(gone, "a session ended a week ago was never cleared");
    assert_eq!(
        fx.scalar(&format!("SELECT count(*)::text FROM {{infra}}.aip_auth_sessions WHERE family = '{recent}'::uuid")).await,
        "1",
        "a session that ended a day ago is still recognisable as a replay"
    );
    assert_eq!(
        fx.scalar(&format!("SELECT count(*)::text FROM {{infra}}.aip_auth_refresh_tokens WHERE family = '{old}'::uuid")).await,
        "0",
        "its tokens go with it"
    );
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn installing_the_storage_from_several_processes_at_once_succeeds() {
    let fx = Fixture::start(json!({})).await;
    let runs = [fx.run(&["provision"], &[]), fx.run(&["provision"], &[]), fx.run(&["provision"], &[]), fx.run(&["provision"], &[])];
    for output in futures_util::future::join_all(runs).await {
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    }
    fx.finish().await;
}

// ---- server-session cookie mode (`accounts.session.mode = "cookie"`) --------------------------------------------------------------------

/// The declaration of a cookie-mode deployment: one key, and the signing material of token mode is not there.
fn cookie_mode(extra: Value) -> Value {
    let mut session = json!({"mode": "cookie"});
    let mut declaration = json!({"signing_key_file": null, "kid": null});
    if let Some(extra) = extra.as_object() {
        for (key, value) in extra {
            if key == "session" {
                session.as_object_mut().unwrap().extend(value.as_object().unwrap().clone());
            } else {
                declaration[key] = value.clone();
            }
        }
    }
    declaration["session"] = session;
    declaration
}

fn session_of(reply: &Reply) -> String {
    set_cookie(reply)
        .strip_prefix("__Host-aip_session=")
        .unwrap_or_else(|| panic!("a session cookie: {}", set_cookie(reply)))
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

impl Fixture {
    /// An `/auth/*` request in cookie mode: the session cookie and the marker header are each optional.
    async fn session_auth(&self, path: &str, body: Value, cookie: Option<&str>, marker: bool) -> Reply {
        let cookie = cookie.map(|value| format!("__Host-aip_session={value}"));
        let mut headers = vec![("Content-Type", "application/json"), ("Origin", ORIGIN)];
        if let Some(cookie) = cookie.as_deref() {
            headers.push(("Cookie", cookie));
        }
        if marker {
            headers.push(("X-AIP-Session", "1"));
        }
        http(&self.address, path, &headers, &body).await
    }

    /// A read through the normal service path carrying `extra` headers (a cookie, a marker, a bearer) and nothing else as a credential.
    async fn read_with(&self, extra: &[(&str, &str)]) -> Reply {
        let mut headers = vec![("x-aip-contract", self.fingerprint.as_str()), ("Origin", ORIGIN)];
        headers.extend_from_slice(extra);
        http(&self.address, "/read", &headers, &json!({"query": {"read": "Note", "select": ["id", "body"]}})).await
    }

    /// A read as the session cookie alone, with the marker header.
    async fn cookie_notes(&self, cookie: &str) -> Reply {
        let header = format!("__Host-aip_session={cookie}");
        self.read_with(&[("Cookie", &header), ("X-AIP-Session", "1")]).await
    }

    async fn actor_of_email(&self, email: &str) -> i64 {
        self.scalar(&format!(
            "SELECT actor_id::text FROM {{schema}}.aip_principals WHERE subject = (SELECT id::text FROM {{infra}}.aip_accounts WHERE email_key = '{}')",
            email.to_lowercase()
        ))
        .await
        .parse()
        .unwrap()
    }

    async fn subject_of_email(&self, email: &str) -> String {
        self.scalar(&format!("SELECT id::text FROM {{infra}}.aip_accounts WHERE email_key = '{}'", email.to_lowercase())).await
    }

    /// Seconds until the (single) session cookie token's idle horizon, read from the database clock.
    async fn idle_left(&self) -> i64 {
        self.scalar("SELECT floor(extract(epoch FROM (expires_at - clock_timestamp())))::bigint::text FROM {infra}.aip_auth_refresh_tokens")
            .await
            .parse()
            .unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_session_cookie_authenticates_service_requests_only_with_the_session_header() {
    let fx = Fixture::start(cookie_mode(json!({}))).await;
    let email = "cookie@example.com";
    let signup = fx.signup(email).await;
    assert_eq!(signup.status, 201, "{}", signup.body);
    // No access token exists in this mode: the reply says when the session ends if it is not used, and the credential is the cookie.
    let keys: Vec<&String> = signup.body.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["expires_at", "ok", "token_type"], "{}", signup.body);
    assert_eq!(signup.body["token_type"], "Cookie");
    let cookie = session_of(&signup);
    assert_eq!(cookie.len(), 64);
    let attributes = set_cookie(&signup);
    assert!(
        attributes.contains("HttpOnly") && attributes.contains("Secure") && attributes.contains("SameSite=Lax") && attributes.contains("Path=/;"),
        "{attributes}"
    );
    // The browser keeps the cookie for the session's absolute life; the server decides idleness (30 days by default).
    assert!(attributes.contains("Max-Age=2592000"), "{attributes}");
    assert!(!signup.body.to_string().contains(&cookie), "the credential is only in the cookie");
    // Only its digest is stored, in the session tables the refresh mode uses, under the cookie's own digest domain.
    assert_eq!(
        fx.scalar(&format!(
            "SELECT count(*)::text FROM {{infra}}.aip_auth_refresh_tokens WHERE token_hash = sha256(('aip-session-cookie:' || '{cookie}')::bytea) AND state = 'ACTIVE'"
        ))
        .await,
        "1"
    );
    assert_eq!(fx.scalar("SELECT count(*)::text FROM {infra}.aip_auth_refresh_tokens").await, "1");

    // The cookie alone (with the header) is the credential of the account's own actor: same principal resolution as a token.
    let me = fx.actor_of_email(email).await;
    fx.sql("INSERT INTO {schema}.member(id, email, name) VALUES (9001, 'other@example.com', 'Other')").await;
    fx.note_for(me, "mine").await;
    fx.note_for(9001, "theirs").await;
    assert_eq!(bodies(&fx.cookie_notes(&cookie).await), ["mine"]);
    let subject = fx.subject_of_email(email).await;
    // An IdP token reaches the same actor through a principal the operator bound to it. The one thing it cannot do is name an account
    // id as its `sub`: that part of the shared `(issuer, subject)` space belongs to the built-in accounts (`auth_equivalence_http.rs`).
    fx.cli(&["principal", "bind", "--subject", "idp-same-actor", "--actor", &me.to_string()]).await;
    assert_eq!(
        bodies(&fx.notes(&fx.external_token("idp-same-actor")).await),
        ["mine"],
        "the same actor is authorized identically by a bound IdP token"
    );
    assert_refused(&fx.notes(&fx.external_token(&subject)).await, "an IdP token whose sub is an account id is not that account");

    // CSRF: a cookie without the header is not a credential. The request is the anonymous one, never the account's.
    let header = format!("__Host-aip_session={cookie}");
    assert_anonymous(&fx.read_with(&[("Cookie", &header)]).await, "a cookie without the session header");
    for wrong in ["0", "true", ""] {
        assert_anonymous(&fx.read_with(&[("Cookie", &header), ("X-AIP-Session", wrong)]).await, "a session header that is not 1");
    }
    assert_anonymous(&fx.read_with(&[("X-AIP-Session", "1")]).await, "the header without a cookie");
    let mut garbled = cookie.clone();
    garbled.replace_range(0..1, if cookie.starts_with('a') { "b" } else { "a" });
    assert_refused(&fx.cookie_notes(&garbled).await, "a cookie that names no session");
    assert_anonymous(&fx.cookie_notes(&cookie.to_uppercase()).await, "a cookie of the wrong form");
    assert_anonymous(&fx.read_with(&[("Cookie", &format!("{header}; {header}")), ("X-AIP-Session", "1")]).await, "two cookies of the name");
    // A bearer wins over a cookie; an external token keeps working next to cookie sessions.
    fx.sql("INSERT INTO {schema}.member(id, email, name) VALUES (9003, 'ext@example.com', 'Ext')").await;
    fx.note_for(9003, "external").await;
    fx.cli(&["principal", "bind", "--subject", "idp-user", "--actor", "9003"]).await;
    let bearer = format!("Bearer {}", fx.external_token("idp-user"));
    assert_eq!(bodies(&fx.read_with(&[("Authorization", &bearer), ("Cookie", &header), ("X-AIP-Session", "1")]).await), ["external"]);

    // The marker is an intent a page on another origin cannot add without a preflight that only the allowed origins pass.
    let foreign = http(
        &fx.address,
        "/read",
        &[("x-aip-contract", &fx.fingerprint), ("Origin", "https://evil.example"), ("Cookie", &header), ("X-AIP-Session", "1")],
        &json!({"query": {"read": "Note", "select": ["id", "body"]}}),
    )
    .await;
    assert_eq!(foreign.body["code"], "WIRE.ORIGIN_NOT_ALLOWED", "{}", foreign.body);
    let preflight = http_as(
        &fx.address,
        "OPTIONS",
        "/read",
        &[("Origin", ORIGIN), ("Access-Control-Request-Method", "POST"), ("Access-Control-Request-Headers", "content-type, x-aip-session")],
        &json!({}),
    )
    .await;
    assert_eq!(preflight.status, 200, "{}", preflight.body);
    assert!(preflight.headers["access-control-allow-headers"].contains("x-aip-session"), "{:?}", preflight.headers);
    assert_eq!(preflight.headers["access-control-allow-credentials"], "true");
    let refused_preflight = http_as(
        &fx.address,
        "OPTIONS",
        "/read",
        &[("Origin", ORIGIN), ("Access-Control-Request-Method", "POST"), ("Access-Control-Request-Headers", "x-aip-session, x-other")],
        &json!({}),
    )
    .await;
    assert_eq!(refused_preflight.status, 200);
    assert_eq!(refused_preflight.body["code"], "WIRE.BAD_REQUEST", "only the one extra header is allowed: {}", refused_preflight.body);
    // A browser must be told it may send the cookie on the real request too.
    let allowed = fx.read_with(&[("Cookie", &header), ("X-AIP-Session", "1")]).await;
    assert_eq!(allowed.headers["access-control-allow-credentials"], "true");
    assert_eq!(allowed.headers["access-control-allow-origin"], ORIGIN);

    // `/auth/reissue` mints nothing here: it says whether the session is live (and uses it, so the idle window slides).
    let status = fx.session_auth("/auth/reissue", json!({}), Some(&cookie), true).await;
    let keys: Vec<&str> = status.body.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!((status.status, keys), (200, vec!["expires_at", "ok", "token_type"]), "{}", status.body);
    assert_eq!(status.body["token_type"], "Cookie");
    assert!(!status.headers.contains_key("set-cookie"), "the cookie is not rotated");
    let unmarked = fx.session_auth("/auth/reissue", json!({}), Some(&cookie), false).await;
    assert_eq!((unmarked.status, unmarked.body["reason"].as_str()), (403, Some("session_header_required")), "{}", unmarked.body);
    let dead = fx.session_auth("/auth/reissue", json!({}), Some(&garbled), true).await;
    assert_eq!((dead.status, dead.body["reason"].as_str()), (401, Some("session_ended")), "{}", dead.body);
    assert!(set_cookie(&dead).contains("Max-Age=0"), "a dead cookie is cleared: {}", set_cookie(&dead));
    assert_eq!(fx.session_auth("/auth/reissue", json!({}), None, true).await.body["reason"], "session_missing");

    // A second login is its own session with its own cookie.
    let login = fx.login(email, PASSWORD).await;
    assert_eq!((login.status, login.body["token_type"].as_str()), (200, Some("Cookie")), "{}", login.body);
    let second = session_of(&login);
    assert_ne!(second, cookie);
    assert_eq!(bodies(&fx.cookie_notes(&second).await), ["mine"]);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cookie_session_has_a_sliding_idle_life_and_a_fixed_absolute_end() {
    let fx = Fixture::start(cookie_mode(json!({"session": {"refresh_idle_secs": 3600, "refresh_absolute_secs": 7200}}))).await;
    let email = "slide@example.com";
    let signup = fx.signup(email).await;
    let cookie = session_of(&signup);
    assert!(set_cookie(&signup).contains("Max-Age=7200"), "{}", set_cookie(&signup));
    let me = fx.actor_of_email(email).await;
    fx.note_for(me, "n").await;
    let left = fx.idle_left().await;
    assert!((3598..=3600).contains(&left), "the idle window is the configured seconds: {left}");
    let absolute: i64 = fx
        .scalar("SELECT extract(epoch FROM (absolute_expires_at - created_at))::bigint::text FROM {infra}.aip_auth_sessions")
        .await
        .parse()
        .unwrap();
    assert!((7199..=7201).contains(&absolute), "absolute window {absolute}");

    // Use slides the idle horizon forward: an almost-spent window is a full one again after a request.
    fx.sql("UPDATE {infra}.aip_auth_refresh_tokens SET expires_at = clock_timestamp() + interval '100 seconds'").await;
    assert_eq!(bodies(&fx.cookie_notes(&cookie).await), ["n"]);
    let left = fx.idle_left().await;
    assert!((3598..=3600).contains(&left), "a request renewed the idle window: {left}");
    // A horizon that is still fresh is left alone: a busy client does not turn every request into a write.
    fx.sql("UPDATE {infra}.aip_auth_refresh_tokens SET expires_at = clock_timestamp() + interval '3590 seconds'").await;
    let before = fx.scalar("SELECT expires_at::text FROM {infra}.aip_auth_refresh_tokens").await;
    assert_eq!(bodies(&fx.cookie_notes(&cookie).await), ["n"]);
    assert_eq!(fx.scalar("SELECT expires_at::text FROM {infra}.aip_auth_refresh_tokens").await, before, "a fresh horizon is not rewritten");
    // The status route uses the session as well.
    fx.sql("UPDATE {infra}.aip_auth_refresh_tokens SET expires_at = clock_timestamp() + interval '100 seconds'").await;
    assert_eq!(fx.session_auth("/auth/reissue", json!({}), Some(&cookie), true).await.status, 200);
    assert!(fx.idle_left().await >= 3598);

    // Sliding never goes past the absolute end.
    fx.sql("UPDATE {infra}.aip_auth_sessions SET absolute_expires_at = clock_timestamp() + interval '600 seconds'").await;
    fx.sql("UPDATE {infra}.aip_auth_refresh_tokens SET expires_at = clock_timestamp() + interval '30 seconds'").await;
    assert_eq!(bodies(&fx.cookie_notes(&cookie).await), ["n"]);
    let left = fx.idle_left().await;
    assert!((598..=600).contains(&left), "renewed up to, not past, the absolute end: {left}");

    // Idle expiry: a session nobody used for the idle window is over, for service requests and the status route alike.
    fx.sql("UPDATE {infra}.aip_auth_refresh_tokens SET expires_at = clock_timestamp() - interval '1 second'").await;
    assert_refused(&fx.cookie_notes(&cookie).await, "idle expiry");
    assert_eq!(fx.session_auth("/auth/reissue", json!({}), Some(&cookie), true).await.status, 401);
    // Absolute expiry: a session in constant use still ends.
    let busy = session_of(&fx.login(email, PASSWORD).await);
    assert_eq!(bodies(&fx.cookie_notes(&busy).await), ["n"]);
    fx.sql("UPDATE {infra}.aip_auth_sessions SET absolute_expires_at = clock_timestamp() - interval '1 second' WHERE revoked_at IS NULL").await;
    assert_refused(&fx.cookie_notes(&busy).await, "absolute expiry");
    assert_eq!(fx.session_auth("/auth/reissue", json!({}), Some(&busy), true).await.status, 401);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn logout_password_change_reset_and_disabling_end_cookie_sessions_like_token_sessions() {
    let fx = Fixture::start(cookie_mode(json!({"api_keys": {"enabled": true}}))).await;
    let email = "ends@example.com";
    let one = session_of(&fx.signup(email).await);
    let two = session_of(&fx.login(email, PASSWORD).await);
    let three = session_of(&fx.login(email, PASSWORD).await);
    let me = fx.actor_of_email(email).await;
    fx.note_for(me, "n").await;
    for cookie in [&one, &two, &three] {
        assert_eq!(bodies(&fx.cookie_notes(cookie).await), ["n"]);
    }

    // Logout needs the marker (it is a state change by cookie), ends that session only and clears the cookie.
    let unmarked = fx.session_auth("/auth/logout", json!({}), Some(&three), false).await;
    assert_eq!((unmarked.status, unmarked.body["reason"].as_str()), (403, Some("session_header_required")), "{}", unmarked.body);
    assert_eq!(bodies(&fx.cookie_notes(&three).await), ["n"], "an unmarked logout changed nothing");
    let out = fx.session_auth("/auth/logout", json!({}), Some(&three), true).await;
    assert_eq!((out.status, &out.body["ok"]), (200, &json!(true)), "{}", out.body);
    assert!(set_cookie(&out).starts_with("__Host-aip_session=;") && set_cookie(&out).contains("Max-Age=0"), "{}", set_cookie(&out));
    assert_refused(&fx.cookie_notes(&three).await, "logged out");
    assert_eq!(fx.session_auth("/auth/reissue", json!({}), Some(&three), true).await.status, 401);
    assert_eq!(fx.session_auth("/auth/logout", json!({}), Some(&three), true).await.status, 200, "logging out twice is the same answer");
    assert_eq!(bodies(&fx.cookie_notes(&one).await), ["n"], "the other sessions are untouched");

    // A password change with a session (the cookie stands in for the bearer) ends the others and keeps this one.
    let ask = fx.session_auth("/auth/email/verification", json!({}), Some(&two), true).await;
    assert_eq!(ask.status, 200, "{}", ask.body);
    let code = fx.mailer.code_for(email);
    assert_eq!(code.len(), 6);
    let unmarked = fx.session_auth("/auth/email/verification", json!({}), Some(&two), false).await;
    assert_eq!(
        (unmarked.status, unmarked.body["reason"].as_str()),
        (422, Some("email_required")),
        "an unmarked cookie is no session: {}",
        unmarked.body
    );
    let exchanged = fx.session_auth("/auth/password/verification", json!({"code": code}), Some(&two), true).await;
    assert_eq!(exchanged.status, 200, "{}", exchanged.body);
    let token = exchanged.body["reset_token"].as_str().unwrap().to_owned();
    let changed = fx.session_auth("/auth/password", json!({"reset_token": token, "new_password": "the changed password"}), Some(&two), true).await;
    assert_eq!(changed.status, 200, "{}", changed.body);
    assert_refused(&fx.cookie_notes(&one).await, "the other session ended with the password change");
    assert_eq!(bodies(&fx.cookie_notes(&two).await), ["n"], "the session that changed the password stays");
    assert_eq!(fx.login(email, PASSWORD).await.status, 401);

    // A reset through the mailbox (no session) ends every session, and the floor in the principal refuses anything older.
    let kept = session_of(&fx.login(email, "the changed password").await);
    assert_eq!(bodies(&fx.cookie_notes(&kept).await), ["n"]);
    tokio::time::sleep(Duration::from_millis(1200)).await;
    fx.auth("/auth/email/verification", json!({"email": email}), None, None).await;
    fx.mailer.wait_for(email, 2).await;
    let exchanged = fx.auth("/auth/password/verification", json!({"email": email, "code": fx.mailer.code_for(email)}), None, None).await;
    assert_eq!(exchanged.status, 200, "{}", exchanged.body);
    let reset = fx
        .auth(
            "/auth/password",
            json!({"email": email, "reset_token": exchanged.body["reset_token"], "new_password": "a brand new password"}),
            None,
            None,
        )
        .await;
    assert_eq!(reset.status, 200, "{}", reset.body);
    for (label, cookie) in [("two", &two), ("kept", &kept)] {
        assert_refused(&fx.cookie_notes(cookie).await, label);
        assert_eq!(fx.session_auth("/auth/reissue", json!({}), Some(cookie), true).await.status, 401, "{label}");
    }
    let after = session_of(&fx.login(email, "a brand new password").await);
    assert_eq!(bodies(&fx.cookie_notes(&after).await), ["n"]);

    // Disabling the account (or revoking its principal) ends every session at once; enabling does not revive them.
    let subject = fx.subject_of_email(email).await;
    let key = fx.cli(&["api-key", "issue", "--subject", &subject]).await["apiKey"].as_str().unwrap().to_owned();
    assert_eq!(bodies(&fx.notes(&key).await), ["n"]);
    assert_eq!(fx.cli(&["accounts", "disable", "--email", email]).await["disabled"], true);
    assert_refused(&fx.cookie_notes(&after).await, "a disabled account's cookie");
    assert_refused(&fx.notes(&key).await, "and its API key");
    assert_eq!(fx.session_auth("/auth/reissue", json!({}), Some(&after), true).await.status, 401);
    assert_eq!(fx.login(email, "a brand new password").await.status, 401, "a disabled account cannot log in");
    fx.cli(&["accounts", "enable", "--email", email]).await;
    assert_refused(&fx.cookie_notes(&after).await, "a session that ended stays ended after enabling");
    let back = session_of(&fx.login(email, "a brand new password").await);
    assert_eq!(bodies(&fx.cookie_notes(&back).await), ["n"]);
    // A principal revoked by the operator refuses a cookie whose session row is still live (the per-request principal check).
    fx.cli(&["principal", "revoke", "--subject", &subject]).await;
    assert_refused(&fx.cookie_notes(&back).await, "a revoked principal");
    let revoked = fx.login(email, "a brand new password").await;
    assert_eq!((revoked.status, &revoked.body["reason"]), (403, &json!("account_disabled")), "{}", revoked.body);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn token_mode_is_unaffected_by_session_cookies_and_the_session_header() {
    let fx = Fixture::start(json!({})).await;
    let signup = fx.signup("token@example.com").await;
    let (access, refresh) = (access_of(&signup), refresh_of(&signup));
    let me = fx.actor_of(&access).await;
    fx.note_for(me, "n").await;
    assert!(set_cookie(&signup).starts_with("refresh_token=") && set_cookie(&signup).contains("Path=/auth"), "{}", set_cookie(&signup));

    // A cookie, even the live refresh token under any name, and the session header are no credential on a service route.
    for name in ["refresh_token", "aip_session", "__Host-aip_session"] {
        let header = format!("{name}={refresh}");
        assert_anonymous(&fx.read_with(&[("Cookie", &header), ("X-AIP-Session", "1")]).await, "a cookie is not a credential in token mode");
    }
    assert_refused(&fx.notes(&format!("aips_{refresh}")).await, "a session bearer is nothing in token mode");
    assert_eq!(bodies(&fx.notes(&access).await), ["n"]);
    // Replies carry no credentials grant on service routes and the preflight does not offer the session header.
    let plain = fx.notes(&access).await;
    assert!(!plain.headers.contains_key("access-control-allow-credentials"), "{:?}", plain.headers);
    let preflight = http_as(
        &fx.address,
        "OPTIONS",
        "/read",
        &[("Origin", ORIGIN), ("Access-Control-Request-Method", "POST"), ("Access-Control-Request-Headers", "x-aip-session")],
        &json!({}),
    )
    .await;
    assert_eq!(preflight.body["code"], "WIRE.BAD_REQUEST", "{}", preflight.body);
    let allowed = http_as(
        &fx.address,
        "OPTIONS",
        "/read",
        &[("Origin", ORIGIN), ("Access-Control-Request-Method", "POST"), ("Access-Control-Request-Headers", "authorization")],
        &json!({}),
    )
    .await;
    assert_eq!(allowed.headers["access-control-allow-headers"], "authorization, content-type, x-aip-contract, x-aip-sdk, x-aip-tenant");
    assert!(!allowed.headers.contains_key("access-control-allow-credentials"));
    // The refresh routes answer as before, with or without the header.
    let marked = http(
        &fx.address,
        "/auth/reissue",
        &[("Content-Type", "application/json"), ("Origin", ORIGIN), ("Cookie", &format!("refresh_token={refresh}")), ("X-AIP-Session", "1")],
        &json!({}),
    )
    .await;
    assert_eq!(marked.status, 200, "{}", marked.body);
    assert!(marked.body["access_token"].is_string() && marked.body["token_type"] == "Bearer", "{}", marked.body);
    fx.finish().await;
}

/// The declaration with a public create on `Note`, so a REST alias (`/rest/notes`) exists and its preflight branch can be exercised.
const APP_REST: &str = r#"
resource Member {
  fields { id: Id; email: Text; name: Text }
  rows read when true
  expose read { select id, name; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
actor Member
resource Note {
  fields { id: Id; owner: Member; body: Text }
  rows read when owner = actor
  expose read { select id, body; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  expose create { allow owner = actor; fields owner, body }
}
"#;

fn rest_notes() -> Value {
    json!({"rest_routes": [{"kind": "create", "path": "/rest/notes", "resource": "Note"}]})
}

/// One preflight, asking for the session header when `marker` is set.
async fn preflight(fx: &Fixture, path: &str, marker: bool) -> Reply {
    // A REST write alias takes an idempotency key; the general routes do not.
    let key = if path.starts_with("/rest/") { ", idempotency-key" } else { "" };
    let asked = if marker { format!("content-type, x-aip-session{key}") } else { format!("content-type{key}") };
    http_as(
        &fx.address,
        "OPTIONS",
        path,
        &[("Origin", ORIGIN), ("Access-Control-Request-Method", "POST"), ("Access-Control-Request-Headers", &asked)],
        &json!({}),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_credentials_grant_is_one_header_on_every_cookie_mode_reply_and_absent_elsewhere() {
    let fx = Fixture::start_with(cookie_mode(json!({})), APP_REST, rest_notes()).await;
    let signup = fx.signup("cors@example.com").await;
    let cookie = session_of(&signup);
    // A browser refuses `true, true`: each reply names the grant and the origin exactly once, in both preflight branches, on the
    // `/auth/*` routes and on the real service reply.
    for path in ["/read", "/rest/notes", "/auth/login"] {
        let reply = preflight(&fx, path, true).await;
        assert_eq!(reply.status, 200, "{path}: {}", reply.body);
        assert_eq!(reply.body["ok"], true, "{path}: {}", reply.body);
        assert_eq!(reply.count("access-control-allow-credentials"), 1, "{path}: {:?}", reply.lines);
        assert_eq!(reply.headers["access-control-allow-credentials"], "true", "{path}");
        assert_eq!(reply.count("access-control-allow-origin"), 1, "{path}: {:?}", reply.lines);
        assert!(reply.headers["access-control-allow-headers"].contains("x-aip-session"), "{path}: {:?}", reply.headers);
    }
    let header = format!("__Host-aip_session={cookie}");
    let real = fx.read_with(&[("Cookie", &header), ("X-AIP-Session", "1")]).await;
    assert_eq!(real.count("access-control-allow-credentials"), 1, "{:?}", real.lines);
    assert_eq!(real.count("access-control-allow-origin"), 1, "{:?}", real.lines);
    let refused = fx.read_with(&[("Cookie", &header), ("X-AIP-Session", "1"), ("Authorization", "Bearer nonsense")]).await;
    assert_eq!(refused.count("access-control-allow-credentials"), 1, "a refusal carries it once too: {:?}", refused.lines);
    let login = fx.login("cors@example.com", PASSWORD).await;
    assert_eq!(login.count("access-control-allow-credentials"), 1, "{:?}", login.lines);
    fx.finish().await;

    // Token mode (and so every deployment without `accounts`) has no grant on service routes, no marker header and the preflight it always had.
    let fx = Fixture::start_with(json!({}), APP_REST, rest_notes()).await;
    let signup = fx.signup("plain@example.com").await;
    let access = access_of(&signup);
    for path in ["/read", "/rest/notes"] {
        let reply = preflight(&fx, path, false).await;
        assert_eq!(reply.body["ok"], true, "{path}: {}", reply.body);
        assert_eq!(reply.count("access-control-allow-credentials"), 0, "{path}: {:?}", reply.lines);
        assert!(!reply.headers["access-control-allow-headers"].contains("x-aip-session"), "{path}: {:?}", reply.headers);
        let marked = preflight(&fx, path, true).await;
        assert_eq!(marked.body["code"], "WIRE.BAD_REQUEST", "{path}: the marker header is not offered: {}", marked.body);
    }
    let real = fx.notes(&access).await;
    assert_eq!((real.count("access-control-allow-credentials"), real.count("set-cookie")), (0, 0), "{:?}", real.lines);
    assert_eq!(preflight(&fx, "/auth/login", false).await.count("access-control-allow-credentials"), 1, "the refresh routes keep their grant, once");
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_dead_session_cookie_is_cleared_and_does_not_lock_its_holder_out_of_recovery() {
    let fx = Fixture::start(cookie_mode(json!({"mail": {"integration": "mail_send", "max_attempts": 3, "resend_interval_secs": 1}}))).await;
    let email = "stuck@example.com";
    let signup = fx.signup(email).await;
    let live = session_of(&signup);
    // A well-formed cookie that names no session (idle end, a logout elsewhere, a reset): every route that the cookie would authenticate
    // answers as a refused session and clears it once; the unmarked request, which never used the cookie, does not.
    let dead = "ab".repeat(32);
    let dead_cookie = format!("__Host-aip_session={dead}");
    let refused = fx.read_with(&[("Cookie", &dead_cookie), ("X-AIP-Session", "1")]).await;
    assert_eq!(refused.body["code"], "WIRE.UNAUTHENTICATED", "{}", refused.body);
    assert_eq!(refused.count("set-cookie"), 1, "{:?}", refused.lines);
    let clearing = set_cookie(&refused);
    assert!(clearing.starts_with("__Host-aip_session=;") && clearing.contains("Max-Age=0") && clearing.contains("Path=/;"), "{clearing}");
    assert!(clearing.contains("Secure") && clearing.contains("HttpOnly"), "{clearing}");
    let unmarked = fx.read_with(&[("Cookie", &dead_cookie)]).await;
    assert_anonymous(&unmarked, "no marker, so the cookie was never used");
    assert_eq!(unmarked.count("set-cookie"), 0, "{:?}", unmarked.lines);
    let fine = fx.cookie_notes(&live).await;
    assert_eq!((fine.status, fine.count("set-cookie")), (200, 0), "a live session is not touched: {:?}", fine.lines);

    // The routes that work without a session treat a dead cookie as no cookie, so a forgetful user can still recover the account.
    let marked = |body: Value, path: &'static str| {
        let fx = &fx;
        let header = dead_cookie.clone();
        async move {
            http(
                fx.address.as_str(),
                path,
                &[("Content-Type", "application/json"), ("Origin", ORIGIN), ("Cookie", &header), ("X-AIP-Session", "1")],
                &body,
            )
            .await
        }
    };
    let request = marked(json!({"email": email}), "/auth/email/verification").await;
    assert_eq!((request.status, request.body["ok"].as_bool()), (200, Some(true)), "{}", request.body);
    assert!(set_cookie(&request).contains("Max-Age=0"), "the dead cookie is cleared: {:?}", request.lines);
    fx.mailer.wait_for(email, 1).await;
    let code = fx.mailer.code_for(email);
    assert_eq!(code.len(), 8, "the session-less variant ran: {code}");
    let exchanged = marked(json!({"email": email, "code": code}), "/auth/password/verification").await;
    assert_eq!(exchanged.status, 200, "{}", exchanged.body);
    let token = exchanged.body["reset_token"].as_str().unwrap().to_owned();
    let reset = marked(json!({"email": email, "reset_token": token, "new_password": "an0ther horse battery"}), "/auth/password").await;
    assert_eq!(reset.status, 200, "{}", reset.body);
    // A route that needs a session still refuses, and clears.
    let verify = marked(json!({"code": "123456"}), "/auth/email/verify").await;
    assert_eq!((verify.status, verify.body["reason"].as_str()), (401, Some("token_invalid")), "{}", verify.body);
    assert!(set_cookie(&verify).contains("Max-Age=0"), "{:?}", verify.lines);
    // The reset ended the live session as well, so the same happens for its cookie.
    let ended = fx.cookie_notes(&live).await;
    assert_eq!(ended.body["code"], "WIRE.UNAUTHENTICATED", "{}", ended.body);
    assert_eq!(ended.count("set-cookie"), 1);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cookie_session_is_stored_under_its_own_digest_domain_so_it_is_no_refresh_token() {
    let fx = Fixture::start(cookie_mode(json!({}))).await;
    let signup = fx.signup("domain@example.com").await;
    let cookie = session_of(&signup);
    // The stored digest is of the cookie domain: after a switch back to token mode the value matches no refresh token row (the refresh
    // path digests the presented value plainly), and a refresh token is no cookie here.
    assert_eq!(
        fx.scalar(&format!("SELECT count(*)::text FROM {{infra}}.aip_auth_refresh_tokens WHERE token_hash = sha256('{cookie}'::bytea)")).await,
        "0",
        "the plain digest, the refresh token one, does not match"
    );
    assert_eq!(
        fx.scalar(&format!(
            "SELECT count(*)::text FROM {{infra}}.aip_auth_refresh_tokens WHERE token_hash = sha256(('aip-session-cookie:' || '{cookie}')::bytea) AND state = 'ACTIVE'"
        ))
        .await,
        "1"
    );
    fx.finish().await;
}
