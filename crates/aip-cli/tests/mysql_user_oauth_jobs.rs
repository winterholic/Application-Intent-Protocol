#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! HTTP-06 on MySQL 8.4, end to end through the real `aip service serve` binary and Node and Python workers: two users link their
//! own account at a loopback OpenID Connect provider (code with PKCE, nonce, signed ID token), and a managed job calls an
//! integration with the submitting user's own token. Then the operator tools: `aip service oauth list`, a key rotation with
//! `rekey` (no user authorizes again), and `unlink` with and without revocation at the provider.
//!
//! The provider enforces what a real one does: exact redirect URI, client authentication, single-use codes, S256 PKCE, rotating
//! refresh tokens, and an ID token signed RS256 that carries the nonce of the authorization request and `at_hash`.
//! Run with `-- --ignored --test-threads=1` against a run-owned MySQL 8.4 (`AIP_TEST_MYSQL_URL`).
mod mysql_worker_harness;

use axum::{
    Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    routing::{get, post},
};
use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD as B64URL},
};
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use mysql_worker_harness::{Harness, Server, Spec};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const CLIENT_ID: &str = "aip-mysql-client";
const CLIENT_SECRET: &str = "mysql-oauth-client-secret-0123456789";
const REDIRECT: &str = "http://127.0.0.1:9/callback";
const APP: &str = r#"actor Member
resource Member { fields { id: Id } }
operation job whoami {
  input { n: Int }
  output { who: Text; status: Int; code: Text }
  allow actor != null
  access http.drive
  effect managed
  deadline 10s
  implementation "app.whoami"
}
"#;
const APP_MJS: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/user-oauth/app.mjs");
const APP_PY: &str = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/user-oauth/app.py");

#[derive(Default)]
struct Idp {
    next: u32,
    /// code -> (challenge, user, nonce, used)
    codes: HashMap<String, (String, String, String, bool)>,
    /// user -> currently valid (access, refresh)
    current: HashMap<String, (String, String)>,
    revoked: Vec<String>,
    /// Sign the next ID tokens with a nonce that is not the request's.
    forge_nonce: bool,
    api_calls: usize,
}

struct Provider {
    idp: Mutex<Idp>,
    private: RsaPrivateKey,
    base: Mutex<String>,
}

fn reply(status: StatusCode, body: Value) -> axum::response::Response {
    (status, [("content-type", "application/json")], body.to_string()).into_response()
}

impl Provider {
    fn id_token(&self, user: &str, nonce: &str, access: &str) -> String {
        let mut header = Header::new(Algorithm::RS256);
        header.kid = Some("idp-1".into());
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let claims = json!({"iss": self.base.lock().unwrap().clone(), "sub": user, "aud": CLIENT_ID, "iat": now, "exp": now + 300,
            "nonce": nonce, "at_hash": B64URL.encode(&Sha256::digest(access.as_bytes())[..16])});
        jsonwebtoken::encode(&header, &claims, &EncodingKey::from_rsa_der(self.private.to_pkcs1_der().unwrap().as_bytes())).unwrap()
    }
}

async fn token_route(State(provider): State<Arc<Provider>>, headers: HeaderMap, body: String) -> axum::response::Response {
    let expected = format!("Basic {}", STANDARD.encode(format!("{CLIENT_ID}:{CLIENT_SECRET}")));
    if headers.get("authorization").and_then(|v| v.to_str().ok()) != Some(expected.as_str()) {
        return reply(StatusCode::UNAUTHORIZED, json!({"error":"invalid_client"}));
    }
    let fields: HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    let mut idp = provider.idp.lock().unwrap();
    let grant = fields.get("grant_type").cloned().unwrap_or_default();
    let (user, nonce) = if grant == "authorization_code" {
        let code = fields.get("code").cloned().unwrap_or_default();
        let verifier = fields.get("code_verifier").cloned().unwrap_or_default();
        let redirect_ok = fields.get("redirect_uri").is_some_and(|uri| uri == REDIRECT);
        let Some((challenge, user, nonce, used)) = idp.codes.get_mut(&code) else {
            return reply(StatusCode::BAD_REQUEST, json!({"error":"invalid_grant"}));
        };
        if *used || !redirect_ok || B64URL.encode(Sha256::digest(verifier.as_bytes())) != *challenge {
            return reply(StatusCode::BAD_REQUEST, json!({"error":"invalid_grant"}));
        }
        *used = true;
        (user.clone(), Some(nonce.clone()))
    } else if grant == "refresh_token" {
        let presented = fields.get("refresh_token").cloned().unwrap_or_default();
        match idp.current.iter().find(|(_, (_, refresh))| *refresh == presented).map(|(user, _)| user.clone()) {
            Some(user) => (user, None),
            None => return reply(StatusCode::BAD_REQUEST, json!({"error":"invalid_grant"})),
        }
    } else {
        return reply(StatusCode::BAD_REQUEST, json!({"error":"unsupported_grant_type"}));
    };
    idp.next += 1;
    let (access, refresh) = (format!("at-{user}-{}", idp.next), format!("rt-{user}-{}", idp.next));
    idp.current.insert(user.clone(), (access.clone(), refresh.clone()));
    let mut out = json!({"access_token":access,"token_type":"Bearer","expires_in":3600,"refresh_token":refresh,"scope":"openid profile"});
    if let Some(nonce) = nonce {
        let nonce = if idp.forge_nonce { "a-nonce-from-another-authorization-request-0000".to_owned() } else { nonce };
        out["id_token"] = provider.id_token(&user, &nonce, &access).into();
    }
    reply(StatusCode::OK, out)
}

async fn revoke_route(State(provider): State<Arc<Provider>>, body: String) -> axum::response::Response {
    let fields: HashMap<String, String> = url::form_urlencoded::parse(body.as_bytes()).into_owned().collect();
    provider.idp.lock().unwrap().revoked.push(fields.get("token").cloned().unwrap_or_default());
    reply(StatusCode::OK, json!({}))
}

async fn jwks_route(State(provider): State<Arc<Provider>>) -> axum::response::Response {
    let public = provider.private.to_public_key();
    reply(
        StatusCode::OK,
        json!({"keys":[{"kty":"RSA","kid":"idp-1","use":"sig","alg":"RS256","n":B64URL.encode(public.n().to_bytes_be()),"e":B64URL.encode(public.e().to_bytes_be())}]}),
    )
}

/// The API a job calls: answers with the user the bearer token belongs to.
async fn api_route(State(provider): State<Arc<Provider>>, headers: HeaderMap) -> axum::response::Response {
    let bearer = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("").to_owned();
    let mut idp = provider.idp.lock().unwrap();
    idp.api_calls += 1;
    match idp.current.iter().find(|(_, (access, _))| *access == bearer) {
        Some((user, _)) => reply(StatusCode::OK, json!({"user": user})),
        None => reply(StatusCode::UNAUTHORIZED, json!({"error":"invalid_token"})),
    }
}

async fn provider() -> (Arc<Provider>, std::net::SocketAddr) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let provider = Arc::new(Provider {
        idp: Mutex::default(),
        private: RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap(),
        base: Mutex::new(format!("http://{address}")),
    });
    let app = Router::new()
        .route("/token", post(token_route))
        .route("/revoke", post(revoke_route))
        .route("/jwks", get(jwks_route))
        .route("/api", post(api_route))
        .with_state(provider.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (provider, address)
}

/// What the user's browser does at the provider: checks the authorization request and returns the code and the state.
fn browser_authorizes(provider: &Provider, url: &str, user: &str) -> (String, String) {
    let parsed = url::Url::parse(url).unwrap();
    let q: HashMap<String, String> = parsed.query_pairs().into_owned().collect();
    assert_eq!((q["response_type"].as_str(), q["client_id"].as_str(), q["redirect_uri"].as_str()), ("code", CLIENT_ID, REDIRECT));
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["nonce"].len(), 43, "an OpenID Connect provider gets a nonce: {url}");
    let mut idp = provider.idp.lock().unwrap();
    idp.next += 1;
    let code = format!("code-{user}-{}", idp.next);
    idp.codes.insert(code.clone(), (q["code_challenge"].clone(), user.to_owned(), q["nonce"].clone(), false));
    (code, q["state"].clone())
}

fn key_b64(byte: u8) -> String {
    STANDARD.encode([byte; 32])
}

fn service_config(idp: std::net::SocketAddr, active: (&str, u32), previous: Option<(&str, u32)>) -> Value {
    let base = format!("http://{idp}");
    let mut user_oauth = json!({
        "encryption_key_env": active.0, "key_id": "user-oauth", "key_version": active.1,
        "providers": [{"name": "acme", "authorize_url": format!("{base}/authorize"), "token_url": format!("{base}/token"),
            "revoke_url": format!("{base}/revoke"), "client_id_env": "AIP_UO_CLIENT_ID", "client_secret_env": "AIP_UO_CLIENT_SECRET",
            "scopes": ["openid", "profile"], "redirect_uri": REDIRECT, "allow_loopback": true, "timeout_ms": 5000,
            "id_token": {"issuer": base, "jwks_url": format!("{base}/jwks")}, "dns_refresh_seconds": 0}],
    });
    if let Some((env, version)) = previous {
        user_oauth["previous_keys"] = json!([{"encryption_key_env": env, "key_id": "user-oauth", "key_version": version}]);
    }
    json!({
        "user_oauth": user_oauth,
        "workers": {"integrations": [{"name": "drive", "url": format!("{base}/api"), "method": "POST", "timeout_ms": 5000,
            "max_request_bytes": 1024, "max_response_bytes": 4096, "allow_loopback": true, "user_oauth": "acme", "dns_refresh_seconds": 0}]},
    })
}

fn env(h: &Harness) {
    h.set_env(&[
        ("AIP_UO_CLIENT_ID", CLIENT_ID),
        ("AIP_UO_CLIENT_SECRET", CLIENT_SECRET),
        ("AIP_UO_KEY_1", &key_b64(7)),
        ("AIP_UO_KEY_2", &key_b64(8)),
    ]);
}

async fn whoami(h: &Harness, server: &Server, who: &str, n: i64) -> Value {
    let id = h.enqueue_id(server, who, "whoami", json!({"n": n}), &format!("{who}-{n}-{}", uuid::Uuid::new_v4())).await;
    let done = h.settled(server, who, &id, 60).await;
    assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");
    h.result(server, who, &id).await["output"].clone()
}

async fn link(server: &Server, h: &Harness, provider: &Provider, who: &str) -> Value {
    let begun =
        mysql_worker_harness::post(&server.address, "/oauth/begin", Some(&h.token(who)), &server.fingerprint, &json!({"provider":"acme"})).await;
    assert_eq!(begun["ok"], true, "{begun}");
    let (code, state) = browser_authorizes(provider, begun["authorizeUrl"].as_str().unwrap(), who);
    mysql_worker_harness::post(&server.address, "/oauth/complete", Some(&h.token(who)), &server.fingerprint, &json!({"state":state,"code":code}))
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "live: needs a run-owned MySQL 8.4 (AIP_TEST_MYSQL_URL) and Node and Python workers under the platform sandbox"]
async fn mysql_user_oauth_oidc_jobs_with_the_users_token_and_the_operator_tools() {
    assert!(std::env::var_os("AIP_TEST_MYSQL_URL").is_some(), "set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
    let (provider, idp) = provider().await;
    let h = Harness::new(Spec {
        tag: "uoauth",
        app: APP.to_string(),
        source_sql: "CREATE TABLE member (id BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY) ENGINE=InnoDB;\nINSERT INTO member (id) VALUES (1);\n",
        mapping_tables: json!({"Member": {"table": "member", "columns": {"id": "id"}}}),
        extensions: vec![("app.mjs", APP_MJS.to_string()), ("app.py", APP_PY.to_string())],
        subjects: vec![("alice", 1), ("bob", 1), ("carol", 1)],
    })
    .await;
    env(&h);
    let server = h.start("node", service_config(idp, ("AIP_UO_KEY_1", 1), None)).await;

    // 1. Nobody is linked: the job fails closed, and no server credential stands in for the user.
    let before = provider.idp.lock().unwrap().api_calls;
    assert_eq!(whoami(&h, &server, "alice", 1).await["code"], "WIRE.USER_AUTHORIZATION_REQUIRED");
    assert_eq!(provider.idp.lock().unwrap().api_calls, before, "no request reached the provider API without a link");

    // 2. A provider answer whose ID token carries another request's nonce links nothing, and the fresh grant is revoked.
    provider.idp.lock().unwrap().forge_nonce = true;
    let forged = link(&server, &h, &provider, "carol").await;
    assert_eq!(forged["code"], "WIRE.OAUTH_EXCHANGE_FAILED", "{forged}");
    assert_eq!(provider.idp.lock().unwrap().revoked.len(), 1, "the grant of the refused link was revoked");
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM {}", h.meta_table("aip_oauth_links"))).await, 0, "nothing was stored");
    provider.idp.lock().unwrap().forge_nonce = false;
    let revoked_after_forgery = provider.idp.lock().unwrap().revoked.len();

    // 3. Two users link; each job acts as its own submitter.
    for who in ["alice", "bob"] {
        let done = link(&server, &h, &provider, who).await;
        assert_eq!(done["ok"], true, "{done}");
    }
    assert_eq!(whoami(&h, &server, "alice", 2).await["who"], "alice");
    assert_eq!(whoami(&h, &server, "bob", 3).await["who"], "bob");
    let rows = h.strings(&format!("SELECT CONCAT(access_token, refresh_token) FROM {}", h.meta_table("aip_oauth_links"))).await;
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| !row.contains("at-") && !row.contains("rt-")), "tokens are sealed at rest");
    drop(server);

    // 4. The same links serve a Python worker.
    let server = h.start("python", service_config(idp, ("AIP_UO_KEY_1", 1), None)).await;
    assert_eq!(whoami(&h, &server, "alice", 4).await["who"], "alice");
    assert_eq!(whoami(&h, &server, "bob", 5).await["who"], "bob");
    drop(server);

    // 5. Operator listing: both links, the key that sealed them, no token anywhere in the output.
    let config = h.config("node", service_config(idp, ("AIP_UO_KEY_1", 1), None));
    let listed = h.service_cli(&["oauth", "list"], &config).await.expect("oauth list");
    let links = listed["links"].as_array().unwrap();
    assert_eq!(links.len(), 2, "{listed}");
    assert!(links.iter().all(|l| l["key"] == "user-oauth:1" && l["readable"] == true && l["hasRefreshToken"] == true), "{listed}");
    let text = listed.to_string();
    assert!(!text.contains("at-") && !text.contains("rt-") && !text.contains(CLIENT_SECRET), "{text}");
    let paged = h.service_cli(&["oauth", "list", "--limit", "1"], &config).await.expect("oauth list --limit 1");
    assert_eq!((paged["links"].as_array().unwrap().len(), paged["next"].is_object()), (1, true), "{paged}");
    let one = h.service_cli(&["oauth", "list", "--subject", "bob", "--actor", "1"], &config).await.expect("oauth list --subject");
    assert_eq!(one["links"].as_array().unwrap().len(), 1, "{one}");

    // 6. Key rotation: the new key seals, the old one still opens; rekey moves every row; then the old key can go.
    let rotated = h.config("node", service_config(idp, ("AIP_UO_KEY_2", 2), Some(("AIP_UO_KEY_1", 1))));
    let alone = h.config("node", service_config(idp, ("AIP_UO_KEY_2", 2), None));
    let server = h.start("node", service_config(idp, ("AIP_UO_KEY_2", 2), Some(("AIP_UO_KEY_1", 1)))).await;
    assert_eq!(whoami(&h, &server, "alice", 6).await["who"], "alice", "old frames open after the rotation with no relink");
    drop(server);
    let dry = h.service_cli(&["oauth", "rekey", "--dry-run"], &rotated).await.expect("rekey dry run");
    assert_eq!((dry["scanned"].as_i64(), dry["rewritten"].as_i64(), dry["dryRun"].as_bool()), (Some(2), Some(2), Some(true)), "{dry}");
    let still_old = h.service_cli(&["oauth", "list"], &rotated).await.unwrap();
    assert!(still_old["links"].as_array().unwrap().iter().all(|l| l["key"] == "user-oauth:1"), "a dry run changes nothing: {still_old}");
    // Without the old key the rows cannot be read: the tool reports that and exits with an error instead of guessing.
    let refused = h.service_cli(&["oauth", "rekey"], &alone).await;
    assert_eq!(refused.as_ref().err().map(|e| e["unreadable"].as_i64()), Some(Some(2)), "{refused:?}");
    let done = h.service_cli(&["oauth", "rekey"], &rotated).await.expect("rekey");
    assert_eq!((done["rewritten"].as_i64(), done["unreadable"].as_i64(), done["raced"].as_i64()), (Some(2), Some(0), Some(0)), "{done}");
    let again = h.service_cli(&["oauth", "rekey"], &rotated).await.expect("rekey again");
    assert_eq!((again["rewritten"].as_i64(), again["alreadyCurrent"].as_i64()), (Some(0), Some(2)), "{again}");
    let after = h.service_cli(&["oauth", "list"], &alone).await.expect("list with the new key alone");
    assert!(after["links"].as_array().unwrap().iter().all(|l| l["key"] == "user-oauth:2" && l["readable"] == true), "{after}");
    let server = h.start("python", service_config(idp, ("AIP_UO_KEY_2", 2), None)).await;
    assert_eq!(whoami(&h, &server, "bob", 7).await["who"], "bob", "the retired key is gone and the users never authorized again");

    // 7. Unlink one user at the provider, the other only locally; jobs of an unlinked user fail closed again.
    let unlinked = h.service_cli(&["oauth", "unlink", "--provider", "acme", "--subject", "alice", "--actor", "1"], &alone).await.expect("unlink");
    assert_eq!((unlinked["unlinked"].as_bool(), unlinked["revoked"].as_bool()), (Some(true), Some(true)), "{unlinked}");
    assert_eq!(provider.idp.lock().unwrap().revoked.len(), revoked_after_forgery + 1, "alice's refresh token was revoked at the provider");
    let local = h
        .service_cli(&["oauth", "unlink", "--provider", "acme", "--subject", "bob", "--actor", "1", "--no-revoke"], &alone)
        .await
        .expect("unlink --no-revoke");
    assert_eq!((local["unlinked"].as_bool(), local["revoked"].is_null()), (Some(true), true), "{local}");
    assert_eq!(provider.idp.lock().unwrap().revoked.len(), revoked_after_forgery + 1, "--no-revoke sends nothing");
    let missing =
        h.service_cli(&["oauth", "unlink", "--provider", "acme", "--subject", "alice", "--actor", "1"], &alone).await.expect("unlink twice");
    assert_eq!(missing["unlinked"], false);
    assert_eq!(h.count(&format!("SELECT COUNT(*) FROM {}", h.meta_table("aip_oauth_links"))).await, 0);
    for (who, n) in [("alice", 8), ("bob", 9)] {
        assert_eq!(whoami(&h, &server, who, n).await["code"], "WIRE.USER_AUTHORIZATION_REQUIRED", "{who}");
    }
}
