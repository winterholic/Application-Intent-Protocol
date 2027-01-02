//! AUTH-05, decisions D-1 to D-3: several external identity providers, a separate issuer for the built-in accounts, a per-route policy of
//! allowed credential kinds, and operator linking of one actor to several `(issuer, subject)` principals.
//!
//! Everything runs against a real `aip service serve` process and a real PostgreSQL database with locally generated RSA keys (no network):
//! three external issuers whose key sets all use the kid `k1` (`primary` = `auth` itself, `staff` and `partner` = `auth.issuers`), the
//! built-in accounts in the shared, the separate token and the separate cookie namespace, and API keys.
//!
//! The matrices each test prints (`--nocapture`) are recorded in `CL-IDP-multi-issuer-route-policy-2027-01-02.md`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
// The route-policy tests of the next commit use the helpers below that the credential-routing tests do not.
#![allow(dead_code)]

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
const PRIMARY: &str = "https://idp.example/realms/primary";
const STAFF: &str = "https://staff.example/realm";
const PARTNER: &str = "https://partner.example";
const ACCOUNTS: &str = "https://accounts.example.internal";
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Accounts {
    /// No built-in accounts.
    None,
    /// Token mode; `accounts.issuer` omitted: the accounts share `auth.issuer` (the legacy namespace).
    Shared,
    /// Token mode; `accounts.issuer` names an `auth.issuers` entry of its own.
    SeparateToken,
    /// Server-session cookie mode; `accounts.issuer` is a bare namespace.
    SeparateCookie,
}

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

/// How a credential reaches the service.
#[derive(Clone)]
enum Credential {
    Bearer(String),
    Cookie(String),
    Anonymous,
}

struct Keys {
    primary: RsaPrivateKey,
    staff: RsaPrivateKey,
    partner: RsaPrivateKey,
    /// The built-in accounts' signing key (`kid` acct) in token mode.
    account: Option<RsaPrivateKey>,
    /// A key that sits in the accounts issuer's key set next to the accounts' own key, standing for a mis-provisioned key set.
    rogue: RsaPrivateKey,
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
    keys: Keys,
    mode: Accounts,
    counter: std::sync::atomic::AtomicU64,
}

fn jwk(kid: &str, key: &RsaPrivateKey) -> Value {
    let public = key.to_public_key();
    json!({"kty":"RSA","kid":kid,"alg":"RS256","use":"sig","n":URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())})
}

fn new_key() -> RsaPrivateKey {
    RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap()
}

impl Fixture {
    /// `policies` is `auth.route_policies` (a JSON array, `[]` for none).
    async fn start(mode: Accounts, policies: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let schema = format!("aip_idp_{}", uuid::Uuid::new_v4().simple());
        let infra = aip_execution::infrastructure_schema(&schema).unwrap();
        let file = dir.path().join("app.aip");
        std::fs::write(&file, APP).unwrap();
        let keys = Keys {
            primary: new_key(),
            staff: new_key(),
            partner: new_key(),
            account: (mode == Accounts::Shared || mode == Accounts::SeparateToken).then(new_key),
            rogue: new_key(),
        };
        // All three external key sets use the kid `k1`: the issuer named by a token, not its kid, picks the key set.
        let mut primary_keys = vec![jwk("k1", &keys.primary)];
        if let Some(account) = &keys.account {
            std::fs::write(dir.path().join("signing.pem"), account.to_pkcs8_pem(LineEnding::LF).unwrap().as_bytes()).unwrap();
            if mode == Accounts::Shared {
                primary_keys.push(jwk("acct", account));
            } else {
                std::fs::write(dir.path().join("jwks-accounts.json"), json!({"keys": [jwk("acct", account), jwk("rogue", &keys.rogue)]}).to_string())
                    .unwrap();
            }
        }
        std::fs::write(dir.path().join("jwks-primary.json"), json!({"keys": primary_keys}).to_string()).unwrap();
        std::fs::write(dir.path().join("jwks-staff.json"), json!({"keys": [jwk("k1", &keys.staff)]}).to_string()).unwrap();
        std::fs::write(dir.path().join("jwks-partner.json"), json!({"keys": [jwk("k1", &keys.partner)]}).to_string()).unwrap();
        std::fs::create_dir(dir.path().join("extensions")).unwrap();
        std::fs::write(dir.path().join("extensions").join("compute.py"), COMPUTE).unwrap();
        let mut issuers = vec![
            json!({"name": "staff", "issuer": STAFF, "audience": [AUDIENCE, "aip-staff"], "jwks": {"kind": "file", "path": "jwks-staff.json"}, "clock_skew_secs": 30}),
            json!({"name": "partner", "issuer": PARTNER, "audience": AUDIENCE, "jwks": {"kind": "file", "path": "jwks-partner.json"}}),
        ];
        if mode == Accounts::SeparateToken {
            issuers.push(
                json!({"name": "accounts-local", "issuer": ACCOUNTS, "audience": AUDIENCE, "jwks": {"kind": "file", "path": "jwks-accounts.json"}}),
            );
        }
        let mut service = json!({
            "schema": schema, "database_url_env": "AIP_TEST_DATABASE", "listen": "127.0.0.1:0", "wire": "decimal", "rate_limit": null,
            "allowed_origins": [ORIGIN],
            "auth": {"issuer": PRIMARY, "audience": AUDIENCE, "jwks": {"kind": "file", "path": "jwks-primary.json"}, "issuers": issuers},
            "workers": {"directory": "extensions", "language": "python"},
        });
        if policies != json!([]) {
            service["auth"]["route_policies"] = policies;
        }
        if mode != Accounts::None {
            let mut accounts = json!({
                "actor": "Member", "signup": "open", "actor_fields": {"email": "email", "display_name": "name"},
                "api_keys": {"enabled": true}, "rate_limit": {"per_email_per_minute": 1000},
            });
            match mode {
                Accounts::Shared => {
                    accounts["signing_key_file"] = json!("signing.pem");
                    accounts["kid"] = json!("acct");
                }
                Accounts::SeparateToken => {
                    accounts["signing_key_file"] = json!("signing.pem");
                    accounts["kid"] = json!("acct");
                    accounts["issuer"] = json!(ACCOUNTS);
                }
                Accounts::SeparateCookie => {
                    accounts["session"] = json!({"mode": "cookie"});
                    accounts["issuer"] = json!(ACCOUNTS);
                }
                Accounts::None => unreachable!(),
            }
            service["accounts"] = accounts;
        }
        let config = dir.path().join("service.json");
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
            keys,
            mode,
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

    /// A command that must fail; its error code.
    async fn cli_refused(&self, args: &[&str]) -> String {
        let output = self.run(args).await;
        assert!(!output.status.success(), "{args:?} unexpectedly succeeded: {}", String::from_utf8_lossy(&output.stdout));
        let text = String::from_utf8_lossy(&output.stderr).to_string() + &String::from_utf8_lossy(&output.stdout);
        let value: Value = text.lines().rev().find_map(|line| serde_json::from_str(line).ok()).unwrap_or(Value::Null);
        value["code"].as_str().unwrap_or("?").to_owned()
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

    /// A JWT signed with `key` under the kid `kid`, naming `issuer`. `age` moves the window into the past.
    fn jwt(&self, key: &RsaPrivateKey, kid: &str, issuer: &str, audience: &str, subject: &str, extra: Value) -> String {
        let at = now();
        let mut header = Header::new(Algorithm::RS256);
        header.typ = Some("at+jwt".into());
        header.kid = Some(kid.into());
        let key = EncodingKey::from_rsa_der(key.to_pkcs1_der().unwrap().as_bytes());
        let mut body = json!({"iss": issuer, "aud": audience, "sub": subject, "iat": at, "nbf": at, "exp": at + 300});
        body.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        encode(&header, &body, &key).unwrap()
    }

    fn primary(&self, subject: &str) -> Credential {
        Credential::Bearer(self.jwt(&self.keys.primary, "k1", PRIMARY, AUDIENCE, subject, json!({})))
    }

    fn staff(&self, subject: &str) -> Credential {
        Credential::Bearer(self.jwt(&self.keys.staff, "k1", STAFF, "aip-staff", subject, json!({})))
    }

    fn partner(&self, subject: &str) -> Credential {
        Credential::Bearer(self.jwt(&self.keys.partner, "k1", PARTNER, AUDIENCE, subject, json!({})))
    }

    async fn api_key(&self, subject: &str, issuer: Option<&str>) -> Credential {
        let mut args = vec!["api-key", "issue", "--subject", subject];
        if let Some(issuer) = issuer {
            args.extend(["--issuer", issuer]);
        }
        Credential::Bearer(self.cli(&args).await["apiKey"].as_str().unwrap().to_owned())
    }

    async fn bind(&self, issuer: Option<&str>, subject: &str, actor: i64) {
        let actor = actor.to_string();
        let mut args = vec!["principal", "bind", "--subject", subject, "--actor", &actor];
        if let Some(issuer) = issuer {
            args.extend(["--issuer", issuer]);
        }
        self.cli(&args).await;
    }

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
        let credential = if self.mode == Accounts::SeparateCookie {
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

    /// Read of `resource` as `credential`: the bodies of the rows served, or the refusal.
    async fn read(&self, credential: &Credential, resource: &str) -> String {
        shape_read(&self.post(credential, "/read", json!({"query": {"read": resource, "select": ["id", "body"]}})).await)
    }

    async fn close(&self, credential: &Credential, note: i64) -> String {
        let key = self.next_key("close");
        let reply =
            self.post(credential, "/apply", json!({"key": key, "request": {"apply": "Note.close", "target": {"ids": [note.to_string()]}}})).await;
        let done = self.scalar(&format!("SELECT done::text FROM {{schema}}.note WHERE id = {note}")).await;
        format!("{} done={done}", shape(&reply))
    }

    async fn enqueue(&self, credential: &Credential) -> String {
        let key = self.next_key("job");
        shape(&self.post(credential, "/jobs/enqueue", json!({"operation": "gate", "input": {}, "key": key, "delayMs": 0})).await)
    }

    async fn session_actor(&self, credential: &Credential) -> String {
        let reply = self.post(credential, "/session", json!({})).await;
        if reply.body["ok"] == json!(true) { format!("ok actor={}", reply.body["principal"]["actorId"]) } else { shape(&reply) }
    }

    async fn member(&self, id: i64, role: Option<&str>) {
        let role = role.map_or("NULL".to_owned(), |role| format!("'{role}'"));
        self.sql(&format!(
            "INSERT INTO {{schema}}.member(id, email, name, role) VALUES ({id}, 'm{id}@example.com', 'Member {id}', {role}) ON CONFLICT (id) DO NOTHING"
        ))
        .await;
    }

    async fn note_for(&self, owner: i64, body: &str) -> i64 {
        self.scalar(&format!("INSERT INTO {{schema}}.note(owner_id, body, done) VALUES ({owner}, '{body}', false) RETURNING id::text"))
            .await
            .parse()
            .unwrap()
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
    format!("ok rows={bodies:?}")
}

async fn stop(mut child: tokio::process::Child) {
    let id = child.id().unwrap();
    let status = std::process::Command::new("kill").args(["-TERM", &id.to_string()]).status().unwrap();
    assert!(status.success());
    assert!(tokio::time::timeout(Duration::from_secs(10), child.wait()).await.unwrap().unwrap().success());
}

fn refused(answer: &str) -> bool {
    answer.contains("WIRE.UNAUTHENTICATED") || answer.contains("WIRE.TOKEN_EXPIRED")
}

// =====================================================================================================================================
// D-1: several issuers, principals per issuer
// =====================================================================================================================================

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tokens_route_by_issuer_and_the_same_subject_under_two_issuers_is_two_principals() {
    let fx = Fixture::start(Accounts::None, json!([])).await;
    for id in [101, 102, 103] {
        fx.member(id, None).await;
    }
    fx.note_for(101, "note-of-primary-alice").await;
    fx.note_for(102, "note-of-staff-alice").await;
    fx.note_for(103, "note-of-bob").await;

    // `principal bind` without `--issuer` is what it always was: a principal of `auth.issuer`. With one, the name or the exact value of
    // the issuer picks the namespace.
    fx.bind(None, "alice", 101).await;
    fx.bind(Some("staff"), "alice", 102).await;
    fx.bind(Some("default"), "dora", 103).await;
    fx.bind(Some(PARTNER), "partner-pat", 103).await;
    let pairs =
        fx.scalar("SELECT string_agg(issuer || ' ' || subject || ' ' || actor_id, ';' ORDER BY issuer, subject) FROM {schema}.aip_principals").await;
    assert_eq!(pairs, format!("{PRIMARY} alice 101;{PRIMARY} dora 103;{PARTNER} partner-pat 103;{STAFF} alice 102"));

    // The subject `alice` is two people: each issuer's token reaches its own actor and its own rows.
    let primary_alice = fx.primary("alice");
    let staff_alice = fx.staff("alice");
    assert_eq!(fx.read(&primary_alice, "Note").await, "ok rows=[\"note-of-primary-alice\"]");
    assert_eq!(fx.read(&staff_alice, "Note").await, "ok rows=[\"note-of-staff-alice\"]");
    assert_eq!(fx.session_actor(&primary_alice).await, "ok actor=\"101\"");
    assert_eq!(fx.session_actor(&staff_alice).await, "ok actor=\"102\"");
    // A second audience of the staff issuer verifies too; the audience of the primary issuer does not carry over to it.
    let staff_api = Credential::Bearer(fx.jwt(&fx.keys.staff, "k1", STAFF, AUDIENCE, "alice", json!({})));
    assert_eq!(fx.read(&staff_api, "Note").await, "ok rows=[\"note-of-staff-alice\"]", "either audience of the staff issuer");
    let staff_wrong_audience = Credential::Bearer(fx.jwt(&fx.keys.staff, "k1", STAFF, "someone-else", "alice", json!({})));
    assert!(refused(&fx.read(&staff_wrong_audience, "Note").await));

    // An issuer with no binding for that subject is unbound, not anonymous and not another issuer's principal.
    let partner_alice = fx.partner("alice");
    assert!(refused(&fx.read(&partner_alice, "Note").await), "partner alice is nobody's principal");
    // D-3: several `(issuer, subject)` pairs bound to one actor are one person to the product, by explicit operator choice only.
    assert_eq!(fx.read(&fx.partner("partner-pat"), "Note").await, "ok rows=[\"note-of-bob\"]");
    assert_eq!(fx.read(&fx.primary("dora"), "Note").await, "ok rows=[\"note-of-bob\"]", "two issuers' principals of actor 103 see the same rows");

    // The issuer a token names picks the key set. Keys of the other issuers, the same kid, a mixed-up `iss`, an unknown issuer: refused.
    let mut matrix = vec![];
    let attempts: Vec<(&str, Credential)> = vec![
        ("staff key, iss = primary", Credential::Bearer(fx.jwt(&fx.keys.staff, "k1", PRIMARY, AUDIENCE, "alice", json!({})))),
        ("primary key, iss = staff", Credential::Bearer(fx.jwt(&fx.keys.primary, "k1", STAFF, "aip-staff", "alice", json!({})))),
        ("partner key, iss = staff", Credential::Bearer(fx.jwt(&fx.keys.partner, "k1", STAFF, "aip-staff", "alice", json!({})))),
        ("unknown issuer", Credential::Bearer(fx.jwt(&fx.keys.staff, "k1", "https://nobody.example", AUDIENCE, "alice", json!({})))),
        ("staff key, unknown kid", Credential::Bearer(fx.jwt(&fx.keys.staff, "other", STAFF, "aip-staff", "alice", json!({})))),
    ];
    for (label, credential) in &attempts {
        let answer = fx.read(credential, "Note").await;
        matrix.push(format!("| {label} | {answer} |"));
        assert!(refused(&answer), "{label}: {answer}");
    }
    println!("\n### routing by iss (same kid k1 in three key sets)\n| token | answer |\n|---|---|\n{}", matrix.join("\n"));

    // Clock skew is per issuer: staff accepts a token issued 20 s in the future (skew 30), primary does not.
    let ahead = |key: &RsaPrivateKey, issuer: &str, audience: &str| {
        Credential::Bearer(fx.jwt(key, "k1", issuer, audience, "alice", json!({"iat": now() + 20, "nbf": now() + 20, "exp": now() + 320})))
    };
    assert!(fx.read(&ahead(&fx.keys.staff, STAFF, "aip-staff"), "Note").await.starts_with("ok"), "staff has 30 s of skew");
    assert!(refused(&fx.read(&ahead(&fx.keys.primary, PRIMARY, AUDIENCE), "Note").await), "primary has none");

    // Revocation is per issuer: revoking staff alice leaves primary alice alone.
    fx.cli(&["principal", "revoke", "--issuer", "staff", "--subject", "alice"]).await;
    assert!(refused(&fx.read(&staff_alice, "Note").await));
    assert!(fx.read(&primary_alice, "Note").await.starts_with("ok"));
    // A binding of a pair to another actor is refused, as it always was; an unknown or malformed issuer is refused before anything is written.
    let conflict = fx.cli_refused(&["principal", "bind", "--subject", "alice", "--actor", "103"]).await;
    assert_eq!(conflict, "PRINCIPAL_CONFLICT");
    assert_eq!(fx.cli_refused(&["principal", "bind", "--issuer", "nobody", "--subject", "x", "--actor", "101"]).await, "BAD_PRINCIPAL");
    assert_eq!(
        fx.cli_refused(&["principal", "bind", "--issuer", "https://nobody.example", "--subject", "x", "--actor", "101"]).await,
        "BAD_PRINCIPAL"
    );
    assert_eq!(fx.cli_refused(&["principal", "revoke", "--issuer", "partner", "--subject", "alice"]).await, "PRINCIPAL_NOT_FOUND");
    assert_eq!(fx.scalar("SELECT count(*)::text FROM {schema}.aip_principals").await, "4", "nothing extra was written");

    fx.finish().await;
}

/// Built-in accounts in a namespace of their own: what an application then no longer has to worry about is an external provider's `sub`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_separate_accounts_issuer_keeps_every_external_token_away_from_account_principals() {
    let fx = Fixture::start(Accounts::SeparateToken, json!([])).await;
    let (mine, subject, actor) = fx.signup("mine@example.com").await;
    let (_other, other_subject, other_actor) = fx.signup("other@example.com").await;
    fx.member(9001, None).await;
    fx.note_for(actor, "my-note").await;
    fx.note_for(other_actor, "others-note").await;

    // The account's own token is minted under the accounts issuer and works; its principal lives in that namespace.
    let Credential::Bearer(token) = &mine else { panic!("token mode") };
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap()).unwrap();
    assert_eq!(claims["iss"], ACCOUNTS, "built-in tokens carry accounts.issuer");
    assert_eq!(fx.read(&mine, "Note").await, "ok rows=[\"my-note\"]");
    assert_eq!(fx.scalar(&format!("SELECT issuer FROM {{schema}}.aip_principals WHERE subject = '{subject}'")).await, ACCOUNTS);

    // An external token whose `sub` is an account id reaches nothing: under any external issuer the pair `(issuer, account id)` is a
    // different, unbound principal. By construction, not by a lookup that could be forgotten.
    let mut rows = vec![];
    let forged: Vec<(&str, Credential)> = vec![
        ("primary IdP, sub = account id", fx.primary(&subject)),
        ("staff IdP, sub = account id", fx.staff(&subject)),
        ("partner IdP, sub = account id", fx.partner(&subject)),
        (
            "primary IdP, sub = account id, sid claim of the live session",
            Credential::Bearer(fx.jwt(&fx.keys.primary, "k1", PRIMARY, AUDIENCE, &subject, json!({"sid": claims["sid"]}))),
        ),
        // A key set that holds more than the accounts' own key does not make its other keys accounts: a token of the accounts issuer must
        // be signed with `accounts.kid`.
        (
            "accounts issuer, rogue key in its key set, sub = account id",
            Credential::Bearer(fx.jwt(&fx.keys.rogue, "rogue", ACCOUNTS, AUDIENCE, &subject, json!({"sid": claims["sid"]}))),
        ),
        (
            "accounts issuer, rogue key, sub = account id, no sid",
            Credential::Bearer(fx.jwt(&fx.keys.rogue, "rogue", ACCOUNTS, AUDIENCE, &subject, json!({}))),
        ),
    ];
    for (label, credential) in &forged {
        let answer = fx.read(credential, "Note").await;
        rows.push(format!("| {label} | read Note: {answer} | /session: {} |", fx.session_actor(credential).await));
        assert!(refused(&answer), "{label}: {answer}");
        assert!(refused(&fx.session_actor(credential).await), "{label}");
    }
    println!("\n### external tokens against account principals (separate accounts issuer)\n| token | answer | |\n|---|---|---|\n{}", rows.join("\n"));
    assert_eq!(fx.read(&mine, "Note").await, "ok rows=[\"my-note\"]", "the account is unaffected");
    assert_eq!(fx.scalar("SELECT done::text FROM {schema}.note WHERE body = 'my-note'").await, "false");

    // The same `sub` value may be bound by an operator under an external issuer; it is then that issuer's principal and nobody else's.
    fx.bind(Some("staff"), &subject, 9001).await;
    fx.note_for(9001, "staff-version").await;
    assert_eq!(fx.read(&fx.staff(&subject), "Note").await, "ok rows=[\"staff-version\"]");
    assert_eq!(fx.read(&mine, "Note").await, "ok rows=[\"my-note\"]", "the account still reaches only its own actor");
    assert!(refused(&fx.read(&fx.primary(&subject), "Note").await), "and the other issuers stay unbound");

    // Operator commands: `principal` refuses the accounts' namespace (`accounts` owns it); API keys default to it and can name another.
    assert_eq!(fx.cli_refused(&["principal", "bind", "--issuer", ACCOUNTS, "--subject", "x", "--actor", "9001"]).await, "BAD_PRINCIPAL");
    assert_eq!(fx.cli_refused(&["principal", "bind", "--issuer", "accounts-local", "--subject", "x", "--actor", "9001"]).await, "BAD_PRINCIPAL");
    let account_key = fx.api_key(&subject, None).await;
    assert_eq!(fx.read(&account_key, "Note").await, "ok rows=[\"my-note\"]", "an API key of the account's principal");
    let staff_key = fx.api_key(&subject, Some("staff")).await;
    assert_eq!(fx.read(&staff_key, "Note").await, "ok rows=[\"staff-version\"]", "an API key of the staff issuer's principal with the same subject");
    assert_eq!(fx.scalar("SELECT string_agg(issuer, ',' ORDER BY issuer) FROM {infra}.aip_api_keys").await, format!("{ACCOUNTS},{STAFF}"));
    // Rotation keeps the key's issuer and re-checks the principal under it.
    let key_id = fx.scalar(&format!("SELECT key_id FROM {{infra}}.aip_api_keys WHERE issuer = '{STAFF}'")).await;
    let rotated = fx.cli(&["api-key", "rotate", "--key-id", &key_id]).await;
    assert_eq!(rotated["subject"], json!(subject));
    assert_eq!(fx.scalar(&format!("SELECT count(*)::text FROM {{infra}}.aip_api_keys WHERE issuer = '{STAFF}' AND revoked_at IS NULL")).await, "1");
    // Disabling the account stops its token and its key, and only those.
    fx.cli(&["accounts", "disable", "--email", "mine@example.com"]).await;
    assert!(refused(&fx.read(&mine, "Note").await) && refused(&fx.read(&account_key, "Note").await));
    assert_eq!(fx.read(&fx.staff(&subject), "Note").await, "ok rows=[\"staff-version\"]", "the staff principal is not the account");
    let _ = (other_subject, other_actor);
    fx.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_separate_accounts_issuer_in_cookie_mode_is_a_namespace_and_nothing_else() {
    let fx = Fixture::start(Accounts::SeparateCookie, json!([])).await;
    let (cookie, subject, actor) = fx.signup("cookie@example.com").await;
    fx.member(9001, None).await;
    fx.note_for(actor, "my-note").await;
    assert_eq!(fx.read(&cookie, "Note").await, "ok rows=[\"my-note\"]");
    assert_eq!(fx.scalar(&format!("SELECT issuer FROM {{schema}}.aip_principals WHERE subject = '{subject}'")).await, ACCOUNTS);
    // No JWT can name the accounts issuer: there is no entry verifying it. Every external issuer is another namespace.
    for (label, credential) in [
        ("primary, sub = account id", fx.primary(&subject)),
        ("staff, sub = account id", fx.staff(&subject)),
        ("a token naming the accounts issuer", Credential::Bearer(fx.jwt(&fx.keys.rogue, "rogue", ACCOUNTS, AUDIENCE, &subject, json!({})))),
    ] {
        assert!(refused(&fx.read(&credential, "Note").await), "{label}");
    }
    // The cookie session, an API key of the account and an operator-bound external principal of the same actor are three credentials.
    let key = fx.api_key(&subject, None).await;
    assert_eq!(fx.read(&key, "Note").await, "ok rows=[\"my-note\"]");
    fx.bind(Some("partner"), "partner-pat", actor).await;
    assert_eq!(fx.read(&fx.partner("partner-pat"), "Note").await, "ok rows=[\"my-note\"]");
    fx.finish().await;
}

/// Unchanged configuration: built-in accounts that share `auth.issuer` keep the namespace and the guard they always had, with an extra
/// issuer configured next to them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shared_accounts_issuer_keeps_today_s_namespace_next_to_extra_issuers() {
    let fx = Fixture::start(Accounts::Shared, json!([])).await;
    let (mine, subject, actor) = fx.signup("shared@example.com").await;
    fx.member(9001, None).await;
    fx.note_for(actor, "my-note").await;
    let Credential::Bearer(token) = &mine else { panic!("token mode") };
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(token.split('.').nth(1).unwrap()).unwrap()).unwrap();
    assert_eq!(claims["iss"], PRIMARY, "without accounts.issuer built-in tokens carry auth.issuer, exactly as before");
    assert_eq!(fx.scalar(&format!("SELECT issuer FROM {{schema}}.aip_principals WHERE subject = '{subject}'")).await, PRIMARY);
    assert_eq!(fx.read(&mine, "Note").await, "ok rows=[\"my-note\"]");
    // The collision guard is still what protects the shared namespace; a token of another issuer is a different pair anyway.
    assert!(refused(&fx.read(&fx.primary(&subject), "Note").await), "an IdP token of the shared issuer naming an account id");
    assert!(refused(&fx.read(&fx.staff(&subject), "Note").await), "an extra issuer's token naming an account id");
    // A token of another issuer signed under the accounts' kid is not the account's session: the kid alone does not make it one.
    let spoof = Credential::Bearer(fx.jwt(&fx.keys.staff, "acct", STAFF, "aip-staff", &subject, json!({"sid": claims["sid"]})));
    assert!(refused(&fx.read(&spoof, "Note").await));
    assert_eq!(fx.read(&mine, "Note").await, "ok rows=[\"my-note\"]");
    fx.finish().await;
}
