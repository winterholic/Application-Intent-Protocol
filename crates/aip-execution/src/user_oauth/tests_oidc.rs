//! HTTP-06 OpenID Connect ID token and nonce validation, key rotation without relinking, the operator listing, and the periodic
//! DNS re-resolution of the provider hosts. The provider is a loopback fixture with a token, a JWKS and a revocation route.
use super::id_token::{IdTokenAlgorithm, IdTokenConfig, nonce_for_state};
use super::oidc_keys::*;
use super::tests::MemoryStore;
use super::*;
use jsonwebtoken::{EncodingKey, Header};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::atomic::{AtomicUsize, Ordering},
};

const ISSUER: &str = "https://idp.example.test/realms/aip";
const CLIENT: &str = "client-1";

#[derive(Default)]
struct Script {
    token_body: String,
    jwks_body: String,
    token_status: u16,
    jwks_status: u16,
    revoked: Vec<String>,
}

/// A provider with `/token`, `/jwks` and `/revoke`; the test edits what each route answers and reads what reached it.
struct Idp {
    address: SocketAddr,
    script: Arc<Mutex<Script>>,
    jwks_requests: Arc<AtomicUsize>,
    token_requests: Arc<AtomicUsize>,
}

fn route(listener: TcpListener, script: Arc<Mutex<Script>>, jwks: Arc<AtomicUsize>, tokens: Arc<AtomicUsize>) {
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let (script, jwks, tokens) = (script.clone(), jwks.clone(), tokens.clone());
            std::thread::spawn(move || {
                let mut data = Vec::new();
                let mut chunk = [0u8; 4096];
                let (head, body) = loop {
                    let n = stream.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    data.extend_from_slice(&chunk[..n]);
                    if let Some(split) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&data[..split]).to_string();
                        let length = head
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if data.len() >= split + 4 + length {
                            break (head, String::from_utf8_lossy(&data[split + 4..split + 4 + length]).to_string());
                        }
                    }
                };
                let path = head.lines().next().unwrap_or("").split(' ').nth(1).unwrap_or("").to_owned();
                let (status, reply) = {
                    let mut script = script.lock().unwrap();
                    match path.as_str() {
                        "/jwks" => {
                            jwks.fetch_add(1, Ordering::SeqCst);
                            (script.jwks_status, script.jwks_body.clone())
                        }
                        "/token" => {
                            tokens.fetch_add(1, Ordering::SeqCst);
                            (script.token_status, script.token_body.clone())
                        }
                        "/revoke" => {
                            script.revoked.push(
                                url::form_urlencoded::parse(body.as_bytes())
                                    .find(|(k, _)| k == "token")
                                    .map(|(_, v)| v.into_owned())
                                    .unwrap_or_default(),
                            );
                            (200, "{}".into())
                        }
                        _ => (404, "{}".into()),
                    }
                };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}",
                        reply.len()
                    )
                    .as_bytes(),
                );
            });
        }
    });
}

impl Idp {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        Self::on(listener)
    }
    fn on(listener: TcpListener) -> Self {
        let address = listener.local_addr().unwrap();
        let script = Arc::new(Mutex::new(Script { token_status: 200, jwks_status: 200, ..Default::default() }));
        let (jwks_requests, token_requests) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        route(listener, script.clone(), jwks_requests.clone(), token_requests.clone());
        Self { address, script, jwks_requests, token_requests }
    }
    fn set_jwks(&self, keys: Vec<serde_json::Value>) {
        self.script.lock().unwrap().jwks_body = json!({"keys": keys}).to_string();
    }
    fn answer_token(&self, access: &str, refresh: &str, id_token: Option<String>) {
        let mut body = json!({"access_token":access,"refresh_token":refresh,"token_type":"Bearer","expires_in":3600,"scope":"openid profile"});
        if let Some(id_token) = id_token {
            body["id_token"] = id_token.into();
        }
        self.script.lock().unwrap().token_body = body.to_string();
    }
    fn revoked(&self) -> Vec<String> {
        self.script.lock().unwrap().revoked.clone()
    }
}

fn rsa_jwk(kid: &str, n: &str) -> serde_json::Value {
    json!({"kty":"RSA","kid":kid,"use":"sig","alg":"RS256","n":n,"e":RSA_E})
}
fn ec_jwk(kid: &str) -> serde_json::Value {
    json!({"kty":"EC","kid":kid,"use":"sig","alg":"ES256","crv":"P-256","x":EC_A_X,"y":EC_A_Y})
}

fn provider(idp: &Idp, oidc: impl FnOnce(&mut IdTokenConfig)) -> ProviderConfig {
    let base = format!("http://{}", idp.address);
    let mut settings = IdTokenConfig::new(ISSUER, &format!("{base}/jwks"), vec![idp.address]);
    settings.jwks_min_refresh = Duration::ZERO;
    oidc(&mut settings);
    ProviderConfig {
        name: "acme".into(),
        authorize_url: "http://127.0.0.1:1/authorize".into(),
        token_url: format!("{base}/token"),
        token_resolved: vec![idp.address],
        revoke_url: Some(format!("{base}/revoke")),
        revoke_resolved: vec![idp.address],
        client_id: CLIENT.into(),
        client_secret: "s3cr3t-client".into(),
        scopes: vec!["openid".into(), "profile".into()],
        redirect_uri: "http://127.0.0.1:1/callback".into(),
        basic_auth: true,
        allow_loopback: true,
        allow_private_networks: false,
        timeout: Duration::from_secs(3),
        flow_ttl: Duration::from_secs(120),
        id_token: Some(settings),
        dns_refresh: Duration::ZERO,
    }
}

fn service_with(idp: &Idp, key: DataKey, oidc: impl FnOnce(&mut IdTokenConfig)) -> (UserOAuth, Arc<MemoryStore>) {
    let oauth = UserOAuth::new(vec![provider(idp, oidc)], key, "aip_test").unwrap();
    let store = Arc::new(MemoryStore::default());
    oauth.install_store(store.clone());
    (oauth, store)
}

fn key(id: &str, version: u32, byte: u8) -> DataKey {
    DataKey::new(id, version, [byte; 32]).unwrap()
}

fn now() -> i64 {
    unix_now()
}

fn at_hash(access: &str) -> String {
    b64url(&Sha256::digest(access.as_bytes())[..16])
}

fn claims(nonce: &str, access: &str) -> serde_json::Value {
    json!({"iss":ISSUER,"sub":"user-1","aud":CLIENT,"exp":now()+300,"iat":now(),"nonce":nonce,"at_hash":at_hash(access)})
}

fn sign(alg: jsonwebtoken::Algorithm, kid: Option<&str>, claims: &serde_json::Value) -> String {
    let mut header = Header::new(alg);
    header.kid = kid.map(str::to_owned);
    let key = match alg {
        jsonwebtoken::Algorithm::RS256 => EncodingKey::from_rsa_der(&base64::engine::general_purpose::STANDARD.decode(RSA_A).unwrap()),
        jsonwebtoken::Algorithm::ES256 => EncodingKey::from_ec_der(&base64::engine::general_purpose::STANDARD.decode(EC_A).unwrap()),
        _ => EncodingKey::from_secret(b"s3cr3t-client"),
    };
    jsonwebtoken::encode(&header, claims, &key).unwrap()
}

fn rs256(claims: &serde_json::Value) -> String {
    sign(jsonwebtoken::Algorithm::RS256, Some("rsa-a"), claims)
}

fn state_and_nonce(url: &str) -> (String, String) {
    let q: HashMap<String, String> = Url::parse(url).unwrap().query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    (q["state"].clone(), q.get("nonce").cloned().unwrap_or_default())
}

async fn link(oauth: &UserOAuth, who: &str, idp: &Idp, access: &str, id_token: impl FnOnce(&str) -> String) -> Result<LinkInfo, Error> {
    let (url, _) = oauth.begin(who, "acme").await.unwrap();
    let (state, nonce) = state_and_nonce(&url);
    idp.answer_token(access, &format!("refresh-{who}"), Some(id_token(&nonce)));
    oauth.complete(who, &state, "code-1").await
}

#[tokio::test]
async fn an_openid_provider_needs_the_openid_scope_and_the_authorization_request_carries_a_nonce_bound_to_the_state() {
    let idp = Idp::start();
    idp.set_jwks(vec![rsa_jwk("rsa-a", RSA_A_N)]);
    let mut config = provider(&idp, |_| {});
    config.scopes = vec!["profile".into()];
    assert!(UserOAuth::new(vec![config], key("oauth", 1, 7), "aip_test").is_err(), "id_token without openid scope");
    let mut bad = provider(&idp, |oidc| oidc.leeway = Duration::from_secs(301));
    assert!(UserOAuth::new(vec![std::mem::replace(&mut bad, provider(&idp, |_| {}))], key("oauth", 1, 7), "aip_test").is_err(), "leeway above 300 s");
    assert!(UserOAuth::new(vec![provider(&idp, |oidc| oidc.max_age = Duration::ZERO)], key("oauth", 1, 7), "aip_test").is_err());

    let (oauth, _) = service_with(&idp, key("oauth", 1, 7), |_| {});
    let (url, _) = oauth.begin("alice", "acme").await.unwrap();
    let (state, nonce) = state_and_nonce(&url);
    assert_eq!(nonce, nonce_for_state(&state));
    assert_eq!(nonce.len(), 43);
    let (other, other_nonce) = state_and_nonce(&oauth.begin("alice", "acme").await.unwrap().0);
    assert_ne!(other_nonce, nonce, "every authorization request has its own nonce");
    assert_eq!(other_nonce, nonce_for_state(&other));
}

#[tokio::test]
async fn a_valid_rs256_or_es256_id_token_links_and_every_forgery_stores_nothing_and_revokes_the_grant() {
    let idp = Idp::start();
    idp.set_jwks(vec![rsa_jwk("rsa-a", RSA_A_N), ec_jwk("ec-a")]);
    let (oauth, store) = service_with(&idp, key("oauth", 1, 7), |oidc| oidc.algorithms = vec![IdTokenAlgorithm::Rs256, IdTokenAlgorithm::Es256]);
    let access = "access-1";
    let info = link(&oauth, "alice", &idp, access, |nonce| rs256(&claims(nonce, access))).await.unwrap();
    assert_eq!(info.provider, "acme");
    assert_eq!(oauth.bearer("alice", "acme").await.unwrap(), "Bearer access-1");
    link(&oauth, "bob", &idp, access, |nonce| sign(jsonwebtoken::Algorithm::ES256, Some("ec-a"), &claims(nonce, access))).await.unwrap();
    assert_eq!(store.links.lock().unwrap().len(), 2);
    assert!(idp.revoked().is_empty(), "valid links revoke nothing");

    type Forge = Box<dyn Fn(&str) -> String>;
    let cases: Vec<(&str, Forge)> = vec![
        ("a nonce of another authorization request", Box::new(|_| rs256(&claims("another-nonce-0000000000000000000000000000", access)))),
        (
            "no nonce at all",
            Box::new(|_| {
                let mut c = claims("x", access);
                c.as_object_mut().unwrap().remove("nonce");
                rs256(&c)
            }),
        ),
        (
            "another issuer",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["iss"] = "https://evil.example.test/realms/aip".into();
                rs256(&c)
            }),
        ),
        (
            "another audience",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["aud"] = "someone-else".into();
                rs256(&c)
            }),
        ),
        (
            "several audiences without azp",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["aud"] = json!([CLIENT, "other"]);
                rs256(&c)
            }),
        ),
        (
            "azp of another client",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["aud"] = json!([CLIENT, "other"]);
                c["azp"] = "other".into();
                rs256(&c)
            }),
        ),
        (
            "expired beyond the leeway",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["exp"] = (now() - 3600).into();
                c["iat"] = (now() - 3900).into();
                rs256(&c)
            }),
        ),
        (
            "issued in the future",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["iat"] = (now() + 3600).into();
                c["exp"] = (now() + 7200).into();
                rs256(&c)
            }),
        ),
        (
            "not yet valid",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["nbf"] = (now() + 3600).into();
                rs256(&c)
            }),
        ),
        (
            "issued long before this exchange",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["iat"] = (now() - 7200).into();
                c["exp"] = (now() + 300).into();
                rs256(&c)
            }),
        ),
        (
            "no issue time",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c.as_object_mut().unwrap().remove("iat");
                rs256(&c)
            }),
        ),
        (
            "at_hash of another access token",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["at_hash"] = at_hash("some-other-access-token").into();
                rs256(&c)
            }),
        ),
        (
            "empty subject",
            Box::new(|nonce| {
                let mut c = claims(nonce, access);
                c["sub"] = "".into();
                rs256(&c)
            }),
        ),
        (
            "an HMAC token signed with the client secret",
            Box::new(|nonce| sign(jsonwebtoken::Algorithm::HS256, Some("rsa-a"), &claims(nonce, access))),
        ),
        ("a key id that is not in the key set", Box::new(|nonce| sign(jsonwebtoken::Algorithm::RS256, Some("unknown"), &claims(nonce, access)))),
        ("no key id", Box::new(|nonce| sign(jsonwebtoken::Algorithm::RS256, None, &claims(nonce, access)))),
        ("the key id of an EC key used with RS256", Box::new(|nonce| sign(jsonwebtoken::Algorithm::RS256, Some("ec-a"), &claims(nonce, access)))),
        (
            "a tampered payload",
            Box::new(|nonce| {
                let token = rs256(&claims(nonce, access));
                let parts: Vec<&str> = token.split('.').collect();
                let mut forged = claims(nonce, access);
                forged["sub"] = "admin".into();
                format!("{}.{}.{}", parts[0], b64url(forged.to_string().as_bytes()), parts[2])
            }),
        ),
        (
            "the unsecured alg none",
            Box::new(|nonce| {
                let header = b64url(br#"{"alg":"none","typ":"JWT","kid":"rsa-a"}"#);
                format!("{header}.{}.AAAA", b64url(claims(nonce, access).to_string().as_bytes()))
            }),
        ),
        (
            "an embedded jwk header",
            Box::new(|nonce| {
                let header = b64url(json!({"alg":"RS256","kid":"rsa-a","jwk":{"kty":"RSA","n":RSA_A_N,"e":RSA_E}}).to_string().as_bytes());
                let valid = rs256(&claims(nonce, access));
                let parts: Vec<&str> = valid.split('.').collect();
                format!("{header}.{}.{}", parts[1], parts[2])
            }),
        ),
        (
            "a jku header",
            Box::new(|nonce| {
                let header = b64url(json!({"alg":"RS256","kid":"rsa-a","jku":"https://evil.example.test/keys"}).to_string().as_bytes());
                let valid = rs256(&claims(nonce, access));
                let parts: Vec<&str> = valid.split('.').collect();
                format!("{header}.{}.{}", parts[1], parts[2])
            }),
        ),
        ("not a token", Box::new(|_| "not.a.token!".into())),
        ("a token whose header is not JSON", Box::new(|_| "aaaa.bbbb.cccc".into())),
    ];
    for (index, (name, forge)) in cases.iter().enumerate() {
        let who = format!("mallory-{index}");
        let before = idp.revoked().len();
        let result = link(&oauth, &who, &idp, access, |nonce| forge(nonce)).await;
        assert_eq!(result, Err(Error::IdTokenInvalid), "{name}");
        assert!(store.links.lock().unwrap().get(&(who.clone(), "acme".into())).is_none(), "{name}: nothing is stored");
        assert_eq!(idp.revoked().len(), before + 1, "{name}: the grant the provider just issued is revoked");
        assert_eq!(idp.revoked().last().unwrap(), &format!("refresh-{who}"), "{name}");
        assert_eq!(oauth.bearer(&who, "acme").await, Err(Error::NotLinked), "{name}");
    }

    // A token response without any ID token is refused too, and so is an ES256 token when only RS256 is allowed.
    let (url, _) = oauth.begin("carol", "acme").await.unwrap();
    idp.answer_token("access-1", "refresh-carol", None);
    assert_eq!(oauth.complete("carol", &state_and_nonce(&url).0, "c").await, Err(Error::IdTokenInvalid));
    let (rs_only, rs_store) = service_with(&idp, key("oauth", 1, 7), |_| {});
    let result = link(&rs_only, "dave", &idp, access, |nonce| sign(jsonwebtoken::Algorithm::ES256, Some("ec-a"), &claims(nonce, access))).await;
    assert_eq!((result, rs_store.links.lock().unwrap().len()), (Err(Error::IdTokenInvalid), 0));
}

#[tokio::test]
async fn jwks_keys_rotate_without_restart_and_forged_key_ids_cannot_drive_requests() {
    let idp = Idp::start();
    idp.set_jwks(vec![rsa_jwk("rsa-old", RSA_B_N)]);
    let (oauth, _) = service_with(&idp, key("oauth", 1, 7), |oidc| oidc.jwks_min_refresh = Duration::from_secs(3600));
    let access = "access-r";
    // The provider has rotated to key A, which this process has not seen: one fetch, then the token verifies.
    link(&oauth, "alice", &idp, access, |nonce| rs256(&claims(nonce, access))).await.unwrap_err();
    assert_eq!(idp.jwks_requests.load(Ordering::SeqCst), 1);
    idp.set_jwks(vec![rsa_jwk("rsa-a", RSA_A_N)]);
    // The rate limit holds: more unknown key ids do not cause another fetch inside the interval.
    for round in 0..5 {
        let result = link(&oauth, &format!("eve-{round}"), &idp, access, |nonce| rs256(&claims(nonce, access))).await;
        assert_eq!(result, Err(Error::IdTokenInvalid));
    }
    assert_eq!(idp.jwks_requests.load(Ordering::SeqCst), 1, "unknown key ids are served from the cache inside the interval");

    // With a short interval the new key is picked up by the next token that names it.
    let (oauth, _) = service_with(&idp, key("oauth", 1, 7), |oidc| oidc.jwks_min_refresh = Duration::from_millis(1));
    link(&oauth, "alice", &idp, access, |nonce| rs256(&claims(nonce, access))).await.unwrap();
    let fetched = idp.jwks_requests.load(Ordering::SeqCst);
    link(&oauth, "bob", &idp, access, |nonce| rs256(&claims(nonce, access))).await.unwrap();
    assert_eq!(idp.jwks_requests.load(Ordering::SeqCst), fetched, "a known key is served from the cache");

    // An unusable key set (private key members, duplicate ids, wrong sizes) is refused, never half used.
    for keys in [
        vec![json!({"kty":"RSA","kid":"rsa-a","n":RSA_A_N,"e":RSA_E,"d":"AQAB"})],
        vec![rsa_jwk("rsa-a", RSA_A_N), rsa_jwk("rsa-a", RSA_B_N)],
        vec![json!({"kty":"RSA","kid":"small","n":"AQAB","e":"AQAB"})],
        vec![],
    ] {
        idp.set_jwks(keys);
        let (fresh, _) = service_with(&idp, key("oauth", 1, 7), |_| {});
        assert_eq!(link(&fresh, "alice", &idp, access, |nonce| rs256(&claims(nonce, access))).await, Err(Error::IdTokenInvalid));
    }
    idp.script.lock().unwrap().jwks_status = 503;
    let (fresh, _) = service_with(&idp, key("oauth", 1, 7), |_| {});
    assert_eq!(
        link(&fresh, "alice", &idp, access, |nonce| rs256(&claims(nonce, access))).await,
        Err(Error::IdTokenInvalid),
        "an outage of the key set is a refusal, not an acceptance"
    );
}

#[tokio::test]
async fn a_key_rotation_needs_no_relinking_the_rekey_tool_moves_every_row_and_never_touches_an_unreadable_one() {
    let idp = Idp::start();
    idp.set_jwks(vec![rsa_jwk("rsa-a", RSA_A_N)]);
    let (old, store) = service_with(&idp, key("user-oauth", 1, 7), |_| {});
    let access = "access-k";
    for who in ["alice", "bob", "carol"] {
        link(&old, who, &idp, access, |nonce| rs256(&claims(nonce, access))).await.unwrap();
    }
    // A row waiting for reauthorization has no token to move, and a row sealed under a key nobody configured stays as it is.
    store.links.lock().unwrap().insert(
        ("dave".into(), "acme".into()),
        LinkRow {
            owner: "dave".into(),
            provider: "acme".into(),
            access_sealed: None,
            refresh_sealed: None,
            expires_at: 0,
            scopes: "openid".into(),
            needs_reauthorization: true,
        },
    );
    let stranger = key("user-oauth", 9, 1);
    let stranger_frame = {
        let row = Self_row_id("erin");
        stranger
            .seal(
                &Context { schema: "aip_test", resource: "user_oauth", field: "access", row_id: &row, scope_kind: "service", scope_id: "global" },
                b"x",
            )
            .unwrap()
    };
    store.links.lock().unwrap().insert(
        ("erin".into(), "acme".into()),
        LinkRow {
            owner: "erin".into(),
            provider: "acme".into(),
            access_sealed: Some(stranger_frame.clone()),
            refresh_sealed: None,
            expires_at: now() + 99,
            scopes: "openid".into(),
            needs_reauthorization: false,
        },
    );
    let before: Vec<LinkRow> = store.links.lock().unwrap().values().cloned().collect();

    // The new key alone cannot open old frames: that is the situation the previous-key list exists for.
    let (new_only, _) = {
        let oauth = UserOAuth::new(vec![provider(&idp, |_| {})], key("user-oauth", 2, 8), "aip_test").unwrap();
        oauth.install_store(store.clone());
        (oauth, ())
    };
    assert_eq!(new_only.bearer("alice", "acme").await, Err(Error::ReauthRequired));

    let rotated = UserOAuth::new(vec![provider(&idp, |_| {})], key("user-oauth", 2, 8), "aip_test")
        .unwrap()
        .with_previous_keys(vec![key("user-oauth", 1, 7)])
        .unwrap();
    rotated.install_store(store.clone());
    // Old rows keep working immediately, with no relink.
    assert_eq!(rotated.bearer("alice", "acme").await.unwrap(), "Bearer access-k");
    let listed = rotated.list_links(None, None, None, 10).await.unwrap();
    assert_eq!(
        listed.iter().map(|l| (l.owner.as_str(), l.key.as_deref(), l.readable)).collect::<Vec<_>>(),
        vec![
            ("alice", Some("user-oauth:1"), true),
            ("bob", Some("user-oauth:1"), true),
            ("carol", Some("user-oauth:1"), true),
            ("dave", None, true),
            ("erin", Some("user-oauth:9"), false),
        ]
    );
    let text = format!("{listed:?}");
    assert!(!text.contains("v2:") && !text.contains("access-k") && !text.contains("refresh-"), "the listing never shows a token or a frame: {text}");

    let dry = rotated.rekey(true).await.unwrap();
    assert_eq!((dry.scanned, dry.rewritten, dry.current, dry.empty, dry.unreadable, dry.raced), (5, 3, 0, 1, 1, 0));
    assert_eq!(
        store.links.lock().unwrap().values().filter(|l| l.access_sealed.as_deref().is_some_and(|f| f.contains(":user-oauth:2:"))).count(),
        0,
        "a dry run changes nothing"
    );

    let report = rotated.rekey(false).await.unwrap();
    assert_eq!((report.scanned, report.rewritten, report.current, report.empty, report.unreadable, report.raced), (5, 3, 0, 1, 1, 0));
    let after = rotated.list_links(None, None, None, 10).await.unwrap();
    assert_eq!(
        after.iter().map(|l| l.key.as_deref()).collect::<Vec<_>>(),
        vec![Some("user-oauth:2"), Some("user-oauth:2"), Some("user-oauth:2"), None, Some("user-oauth:9")]
    );
    assert_eq!(
        store.links.lock().unwrap().get(&("erin".into(), "acme".into())).unwrap().access_sealed.as_deref(),
        Some(stranger_frame.as_str()),
        "an unreadable row is untouched"
    );
    assert!(store.links.lock().unwrap().get(&("dave".into(), "acme".into())).unwrap().needs_reauthorization);
    // Everything else about the rows is unchanged.
    for old_row in before.iter().filter(|l| ["alice", "bob", "carol"].contains(&l.owner.as_str())) {
        let now_row = store.links.lock().unwrap().get(&(old_row.owner.clone(), old_row.provider.clone())).unwrap().clone();
        assert_eq!(
            (&now_row.scopes, now_row.expires_at, now_row.needs_reauthorization),
            (&old_row.scopes, old_row.expires_at, old_row.needs_reauthorization)
        );
        assert_ne!(now_row.access_sealed, old_row.access_sealed);
        assert_ne!(now_row.refresh_sealed, old_row.refresh_sealed);
    }
    // Repeat is a no-op, and the retired key can now be removed: the new key alone opens every readable row.
    let again = rotated.rekey(false).await.unwrap();
    assert_eq!((again.rewritten, again.current, again.unreadable), (0, 3, 1));
    for who in ["alice", "bob", "carol"] {
        assert_eq!(new_only.bearer(who, "acme").await.unwrap(), "Bearer access-k", "{who}");
    }
    // A refresh token that went through the tool still works at the provider: the stored refresh frame opens to the same token.
    store.links.lock().unwrap().get_mut(&("alice".into(), "acme".into())).unwrap().expires_at = now() + 5;
    idp.answer_token("access-k2", "refresh-alice-2", None);
    assert_eq!(new_only.bearer("alice", "acme").await.unwrap(), "Bearer access-k2");

    // A row another instance changed between the read and the write is reported, not overwritten.
    let row = store.links.lock().unwrap().get(&("bob".into(), "acme".into())).unwrap().clone();
    store.links.lock().unwrap().get_mut(&("bob".into(), "acme".into())).unwrap().access_sealed =
        Some("v2:s:user-oauth:2:AAAAAAAAAAAAAAAA:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
    assert!(!store.replace_frames(&row, None, None, 0).await.unwrap());

    // Previous keys must not collide with the active key.
    assert!(
        UserOAuth::new(vec![provider(&idp, |_| {})], key("user-oauth", 2, 8), "aip_test")
            .unwrap()
            .with_previous_keys(vec![key("user-oauth", 2, 9)])
            .is_err()
    );
}

#[allow(non_snake_case)]
fn Self_row_id(owner: &str) -> String {
    UserOAuth::row_id(owner, "acme")
}

#[tokio::test]
async fn the_operator_listing_pages_filters_and_unlink_can_skip_the_provider() {
    let idp = Idp::start();
    idp.set_jwks(vec![rsa_jwk("rsa-a", RSA_A_N)]);
    let (oauth, store) = service_with(&idp, key("user-oauth", 1, 7), |_| {});
    let access = "access-l";
    for who in ["u1", "u2", "u3"] {
        link(&oauth, who, &idp, access, |nonce| rs256(&claims(nonce, access))).await.unwrap();
    }
    let first = oauth.list_links(Some("acme"), None, None, 2).await.unwrap();
    assert_eq!(first.iter().map(|l| l.owner.as_str()).collect::<Vec<_>>(), ["u1", "u2"]);
    let last = first.last().unwrap();
    let second = oauth.list_links(Some("acme"), None, Some((&last.owner, &last.provider)), 2).await.unwrap();
    assert_eq!(second.iter().map(|l| l.owner.as_str()).collect::<Vec<_>>(), ["u3"]);
    assert_eq!(oauth.list_links(None, Some("u2"), None, 10).await.unwrap().len(), 1);
    assert!(oauth.list_links(Some("no such provider!"), None, None, 10).await.is_err());
    assert!(oauth.list_links(None, None, None, 0).await.is_err());

    // Purge without contacting the provider, then with it.
    let revoked_before = idp.revoked().len();
    assert_eq!(oauth.unlink_with("u1", "acme", false).await, Ok((true, None)));
    assert_eq!(idp.revoked().len(), revoked_before, "--no-revoke sends nothing");
    assert_eq!(oauth.unlink_with("u2", "acme", true).await, Ok((true, Some(true))));
    assert_eq!(idp.revoked().last().unwrap(), "refresh-u2");
    assert_eq!(store.links.lock().unwrap().len(), 1);
    assert_eq!(oauth.unlink_with("ghost", "acme", true).await, Ok((false, None)));
}

/// A resolver whose answer the test edits.
#[derive(Default)]
struct Table(Mutex<HashMap<String, Vec<SocketAddr>>>);
impl Resolver for Table {
    fn resolve<'a>(&'a self, host: &'a str, port: u16) -> Pin<Box<dyn Future<Output = std::io::Result<Vec<SocketAddr>>> + Send + 'a>> {
        Box::pin(async move {
            let mut answer = self.0.lock().unwrap().get(host).cloned().ok_or_else(|| std::io::Error::other("no such host"))?;
            for address in &mut answer {
                if address.port() == 0 {
                    address.set_port(port);
                }
            }
            Ok(answer)
        })
    }
}

fn two_addresses() -> (TcpListener, TcpListener) {
    for _ in 0..50 {
        let a = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = a.local_addr().unwrap().port();
        for second in [format!("127.0.0.2:{port}"), format!("[::1]:{port}")] {
            if let Ok(b) = TcpListener::bind(&second) {
                return (a, b);
            }
        }
    }
    panic!("no second loopback address with a shared port is available");
}

#[tokio::test]
async fn the_token_revocation_and_key_set_hosts_follow_dns_and_a_hostile_answer_changes_nothing() {
    let (first, second) = two_addresses();
    let (addr_a, addr_b) = (first.local_addr().unwrap(), second.local_addr().unwrap());
    let (idp_a, idp_b) = (Idp::on(first), Idp::on(second));
    for idp in [&idp_a, &idp_b] {
        idp.set_jwks(vec![rsa_jwk("rsa-a", RSA_A_N)]);
    }
    // The provider is reached by a host name; the name resolves to the first address and later moves to the second.
    let port = addr_a.port();
    let base = format!("http://localhost:{port}");
    let mut config = provider(&idp_a, |oidc| {
        oidc.jwks_url = format!("{base}/jwks");
        oidc.jwks_resolved = vec![addr_a];
    });
    config.token_url = format!("{base}/token");
    config.token_resolved = vec![addr_a];
    config.revoke_url = Some(format!("{base}/revoke"));
    config.revoke_resolved = vec![addr_a];
    let oauth = Arc::new(UserOAuth::new(vec![config], key("oauth", 1, 7), "aip_test").unwrap());
    oauth.install_store(Arc::new(MemoryStore::default()));
    let table = Arc::new(Table::default());
    let access = "access-d";

    let reports = |outcome: DnsRefresh| vec![("token_url", outcome), ("revoke_url", outcome), ("jwks_url", outcome)];
    let summary = |reports: Vec<DnsRefreshReport>| reports.into_iter().map(|r| (r.target, r.outcome)).collect::<Vec<_>>();

    // Served by the first provider before any refresh.
    idp_a.answer_token(access, "refresh-1", Some(rs256(&claims("x", access))));
    let (url, _) = oauth.begin("alice", "acme").await.unwrap();
    let (state, nonce) = state_and_nonce(&url);
    idp_a.answer_token(access, "refresh-1", Some(rs256(&claims(&nonce, access))));
    oauth.complete("alice", &state, "c").await.unwrap();
    assert_eq!((idp_a.token_requests.load(Ordering::SeqCst), idp_b.token_requests.load(Ordering::SeqCst)), (1, 0));
    assert_eq!(oauth.pinned_addresses("acme", "token_url").unwrap().0, vec![addr_a]);

    // The name moves: the next token exchange, key-set fetch and revocation go to the second provider.
    table.0.lock().unwrap().insert("localhost".into(), vec![SocketAddr::new(addr_b.ip(), 0)]);
    assert_eq!(summary(oauth.refresh_dns(table.as_ref()).await), reports(DnsRefresh::Updated));
    assert_eq!(oauth.pinned_addresses("acme", "token_url").unwrap().0, vec![addr_b]);
    assert_eq!(oauth.pinned_addresses("acme", "revoke_url").unwrap().0, vec![addr_b]);
    assert_eq!(oauth.pinned_addresses("acme", "jwks_url").unwrap().0, vec![addr_b]);
    let (url, _) = oauth.begin("bob", "acme").await.unwrap();
    let (state, nonce) = state_and_nonce(&url);
    idp_b.answer_token(access, "refresh-2", Some(rs256(&claims(&nonce, access))));
    oauth.complete("bob", &state, "c").await.unwrap();
    assert_eq!(
        (idp_a.token_requests.load(Ordering::SeqCst), idp_b.token_requests.load(Ordering::SeqCst)),
        (1, 1),
        "the exchange moved with the name"
    );
    // The key set is fetched again when a token names an unknown key; that fetch goes to the new address as well.
    let jwks_before = (idp_a.jwks_requests.load(Ordering::SeqCst), idp_b.jwks_requests.load(Ordering::SeqCst));
    let (url, _) = oauth.begin("zed", "acme").await.unwrap();
    let (state, nonce) = state_and_nonce(&url);
    idp_b.answer_token(access, "refresh-zed", Some(sign(jsonwebtoken::Algorithm::RS256, Some("rotated"), &claims(&nonce, access))));
    assert_eq!(oauth.complete("zed", &state, "c").await, Err(Error::IdTokenInvalid));
    assert_eq!((idp_a.jwks_requests.load(Ordering::SeqCst), idp_b.jwks_requests.load(Ordering::SeqCst)), (jwks_before.0, jwks_before.1 + 1));
    assert_eq!(oauth.unlink("bob", "acme").await, Ok((true, Some(true))));
    assert_eq!(idp_b.revoked(), vec!["refresh-zed".to_owned(), "refresh-2".to_owned()]);
    assert!(idp_a.revoked().is_empty());

    // The same answer again is unchanged.
    assert_eq!(summary(oauth.refresh_dns(table.as_ref()).await), reports(DnsRefresh::Unchanged));
    // Hostile or broken answers leave the last vetted set serving.
    for (answer, expected) in [
        (Some(vec!["10.0.0.7:0".parse::<SocketAddr>().unwrap()]), DnsRefresh::Rejected),
        (Some(vec!["169.254.169.254:0".parse().unwrap()]), DnsRefresh::Rejected),
        (Some(vec!["[::ffff:127.0.0.1]:0".parse().unwrap()]), DnsRefresh::Rejected),
        (Some(vec![]), DnsRefresh::Rejected),
        (None, DnsRefresh::Unavailable),
    ] {
        match answer {
            Some(answer) => table.0.lock().unwrap().insert("localhost".into(), answer),
            None => table.0.lock().unwrap().remove("localhost"),
        };
        assert_eq!(summary(oauth.refresh_dns(table.as_ref()).await), reports(expected), "{expected:?}");
        assert_eq!(oauth.pinned_addresses("acme", "token_url").unwrap().0, vec![addr_b]);
    }
    assert!(oauth.pinned_addresses("acme", "nope").is_none() && oauth.pinned_addresses("other", "token_url").is_none());

    // The background task applies a move by itself and stops once the service is dropped.
    table.0.lock().unwrap().insert("localhost".into(), vec![SocketAddr::new(addr_a.ip(), 0)]);
    let mut config = provider(&idp_a, |oidc| {
        oidc.jwks_url = format!("{base}/jwks");
        oidc.jwks_resolved = vec![addr_b];
    });
    config.token_url = format!("{base}/token");
    config.token_resolved = vec![addr_b];
    config.revoke_url = None;
    config.revoke_resolved = vec![];
    config.dns_refresh = Duration::from_millis(50);
    let background = Arc::new(UserOAuth::new(vec![config], key("oauth", 1, 7), "aip_test").unwrap());
    assert_eq!(background.start_dns_refresh(table.clone()), 1);
    tokio::time::timeout(Duration::from_secs(5), async {
        while background.pinned_addresses("acme", "token_url").unwrap().0 != vec![addr_a] {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the background refresh applied the move");
    let weak = Arc::downgrade(&background);
    drop(background);
    assert!(weak.upgrade().is_none(), "the refresh task holds no strong reference");
}
