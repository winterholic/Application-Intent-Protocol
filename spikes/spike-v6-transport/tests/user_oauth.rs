//! HTTP-06: users link their own account at an OAuth provider (authorization code with PKCE) and managed jobs call the provider
//! with the submitting user's token, on PostgreSQL through the product server. The provider is a loopback fixture that enforces
//! what a real one does: exact redirect URI, client authentication, single-use codes, S256 PKCE, rotating refresh tokens.
//! The test plays the browser and attacks: replayed, foreign, expired and malformed states, a refused code, an outage, a refused
//! refresh, concurrent refreshes and two users whose tokens must never mix.
use aip_execution::user_oauth::{ProviderConfig, UserOAuth};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64URL, Engine as _};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

struct SchemaCleanup(String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let _ =
                        db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE; DROP SCHEMA IF EXISTS aip_infra_{schema} CASCADE")).await;
                }
            });
        });
        let _ = cleanup.join();
    }
}

struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: 1, issued_at: self.iat, min_iat: 0 };
            self.verify_durable(&grant).await?;
            Session::new_durable(grant, self.iat + 600)
        })
    }
    fn verify_durable<'a>(
        &'a self,
        g: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&g.issuer, &g.subject, &g.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

async fn post(addr: std::net::SocketAddr, token: &str, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

async fn settle(addr: std::net::SocketAddr, token: &str, fp: &str, id: &str) -> Value {
    for _ in 0..400 {
        let status = post(addr, token, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

// ---------------------------------------------------------------- the provider

#[derive(Default)]
struct Idp {
    next: u32,
    /// code -> (challenge, user, used)
    codes: HashMap<String, (String, String, bool)>,
    /// user -> currently valid (access, refresh)
    current: HashMap<String, (String, String)>,
    down: bool,
    access_ttl: i64,
    reject_refresh: HashSet<String>,
    token_requests: Vec<(String, HashMap<String, String>)>,
    api_calls: usize,
    revoked: Vec<String>,
}

const CLIENT_ID: &str = "aip-client";
const CLIENT_SECRET: &str = "s3cr3t-client-value";

async fn read_request(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut buffer = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let n = stream.read(&mut chunk).await.unwrap_or(0);
        if n == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..n]);
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..at]).to_string();
            let length: usize = head
                .to_ascii_lowercase()
                .split("content-length:")
                .nth(1)
                .and_then(|rest| rest.split("\r\n").next())
                .and_then(|value| value.trim().parse().ok())
                .unwrap_or(0);
            if buffer.len() >= at + 4 + length {
                return Some((head, String::from_utf8_lossy(&buffer[at + 4..at + 4 + length]).to_string()));
            }
        }
    }
}

fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

fn json_reply(status: &str, body: Value) -> String {
    let body = body.to_string();
    format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len())
}

fn start_idp(idp: Arc<Mutex<Idp>>) -> std::net::SocketAddr {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let listener = tokio::net::TcpListener::from_std(listener).unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let idp = idp.clone();
            tokio::spawn(async move {
                let Some((head, body)) = read_request(&mut stream).await else { return };
                let request_line = head.lines().next().unwrap_or("").to_owned();
                let path = request_line.split(' ').nth(1).unwrap_or("").to_owned();
                let reply = handle(&idp, &path, &head, &body);
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    address
}

fn handle(idp: &Mutex<Idp>, path: &str, head: &str, body: &str) -> String {
    let mut idp = idp.lock().unwrap();
    if path == "/api" {
        idp.api_calls += 1;
        let bearer = head
            .lines()
            .find_map(|line| line.strip_prefix("authorization: Bearer ").or_else(|| line.strip_prefix("Authorization: Bearer ")))
            .unwrap_or("");
        return match idp.current.iter().find(|(_, (access, _))| access == bearer) {
            Some((user, _)) => json_reply("200 OK", json!({"user":user})),
            None => json_reply("401 Unauthorized", json!({"error":"invalid_token"})),
        };
    }
    if idp.down {
        return json_reply("503 Service Unavailable", json!({}));
    }
    let fields = form(body);
    let basic = head.lines().any(|line| line.to_ascii_lowercase().starts_with("authorization: basic "));
    if path == "/token" || path == "/revoke" {
        // Client authentication: Basic header with exactly the configured credentials.
        let expected = base64::engine::general_purpose::STANDARD.encode(format!("{CLIENT_ID}:{CLIENT_SECRET}"));
        if !basic || !head.contains(&expected) {
            return json_reply("401 Unauthorized", json!({"error":"invalid_client"}));
        }
    }
    if path == "/revoke" {
        idp.revoked.push(fields.get("token").cloned().unwrap_or_default());
        return json_reply("200 OK", json!({}));
    }
    let headline = head.lines().next().unwrap_or("").to_owned();
    idp.token_requests.push((headline, fields.clone()));
    let grant = fields.get("grant_type").cloned().unwrap_or_default();
    let user = if grant == "authorization_code" {
        let code = fields.get("code").cloned().unwrap_or_default();
        let verifier = fields.get("code_verifier").cloned().unwrap_or_default();
        let redirect_ok = fields.get("redirect_uri").is_some_and(|uri| uri == "http://127.0.0.1:9/callback");
        let Some((challenge, user, used)) = idp.codes.get_mut(&code) else { return json_reply("400 Bad Request", json!({"error":"invalid_grant"})) };
        let pkce_ok = B64URL.encode(Sha256::digest(verifier.as_bytes())) == *challenge;
        if *used || !pkce_ok || !redirect_ok {
            return json_reply("400 Bad Request", json!({"error":"invalid_grant"}));
        }
        *used = true;
        user.clone()
    } else if grant == "refresh_token" {
        let presented = fields.get("refresh_token").cloned().unwrap_or_default();
        let found = idp.current.iter().find(|(_, (_, refresh))| *refresh == presented).map(|(user, _)| user.clone());
        match found {
            Some(user) if !idp.reject_refresh.contains(&user) => user,
            _ => return json_reply("400 Bad Request", json!({"error":"invalid_grant"})),
        }
    } else {
        return json_reply("400 Bad Request", json!({"error":"unsupported_grant_type"}));
    };
    idp.next += 1;
    let (access, refresh) = (format!("at-{user}-{}", idp.next), format!("rt-{user}-{}", idp.next));
    idp.current.insert(user, (access.clone(), refresh.clone()));
    let ttl = idp.access_ttl;
    json_reply("200 OK", json!({"access_token":access,"token_type":"Bearer","expires_in":ttl,"refresh_token":refresh,"scope":"read write"}))
}

/// What the user's browser does at the provider: checks the request the way a real authorization endpoint does and returns the
/// `code` the provider would send to the redirect URI.
fn browser_authorizes(idp: &Mutex<Idp>, url: &str, user: &str) -> (String, String) {
    let parsed = url::Url::parse(url).unwrap();
    let q: HashMap<String, String> = parsed.query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
    assert_eq!(q["response_type"], "code");
    assert_eq!(q["client_id"], CLIENT_ID);
    assert_eq!(q["redirect_uri"], "http://127.0.0.1:9/callback", "the redirect URI is the configured one, verbatim");
    assert_eq!(q["code_challenge_method"], "S256");
    let mut idp = idp.lock().unwrap();
    idp.next += 1;
    let code = format!("code-{user}-{}", idp.next);
    idp.codes.insert(code.clone(), (q["code_challenge"].clone(), user.to_owned(), false));
    (code, q["state"].clone())
}

// ---------------------------------------------------------------- the test

fn user_oauth_service(idp: std::net::SocketAddr) -> Arc<UserOAuth> {
    let base = format!("http://127.0.0.1:{}", idp.port());
    let config = ProviderConfig {
        name: "acme".into(),
        authorize_url: "http://127.0.0.1:9/authorize".into(),
        token_url: format!("{base}/token"),
        token_resolved: vec![idp],
        revoke_url: Some(format!("{base}/revoke")),
        revoke_resolved: vec![idp],
        client_id: CLIENT_ID.into(),
        client_secret: CLIENT_SECRET.into(),
        scopes: vec!["read".into(), "write".into()],
        redirect_uri: "http://127.0.0.1:9/callback".into(),
        basic_auth: true,
        allow_loopback: true,
        allow_private_networks: false,
        timeout: Duration::from_secs(3),
        flow_ttl: Duration::from_secs(120),
        id_token: None,
        dns_refresh: Duration::ZERO,
    };
    let key = aip_crypto::cell::DataKey::new("user-oauth", 1, [9u8; 32]).unwrap();
    Arc::new(UserOAuth::new(vec![config], key, "unused").unwrap())
}

fn drive_endpoint(idp: std::net::SocketAddr) -> aip_execution::integrations::EndpointConfig {
    aip_execution::integrations::EndpointConfig {
        name: "drive".into(),
        url: format!("http://127.0.0.1:{}/api", idp.port()),
        method: "POST".into(),
        timeout: Duration::from_secs(3),
        max_request_bytes: 4096,
        max_response_bytes: 4096,
        secret_header: None,
        resolved: vec![idp],
        allow_loopback: true,
        allow_private_networks: false,
        circuit_breaker: None,
        oauth: None,
        query: None,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn users_link_their_own_account_and_jobs_call_the_provider_as_that_user() {
    use aip_execution::integrations::Broker;
    let schema = format!("aip_user_oauth_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/user-oauth.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) \
         VALUES('test','alice',1),('test','bob',1),('test','carol',1),('test','mallory',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let idp_state = Arc::new(Mutex::new(Idp { access_ttl: 3600, ..Default::default() }));
    let idp = start_idp(idp_state.clone());
    let infra_schema = aip_execution::infrastructure_schema(&schema).unwrap();

    let broker = Broker::new(vec![drive_endpoint(idp)]).unwrap().with_user_oauth(vec![("drive".into(), "acme".into())]).unwrap();
    // An endpoint that names user OAuth changes what a call means, so it changes the integration fingerprint.
    assert_ne!(broker.fingerprint(), Broker::new(vec![drive_endpoint(idp)]).unwrap().fingerprint());

    // A server that has an integration for user OAuth but no providers refuses to start rather than calling with no credential.
    let refused = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/user-oauth").into() }),
        ServerOptions::default(),
        false,
        auth.clone(),
        Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
        Some(Arc::new(Broker::new(vec![drive_endpoint(idp)]).unwrap().with_user_oauth(vec![("drive".into(), "acme".into())]).unwrap())),
        true,
        Infrastructure::default(),
    )
    .await;
    assert!(refused.is_err(), "no user_oauth providers configured: the server must not start");

    let infrastructure = Infrastructure { user_oauth: Some(user_oauth_service(idp)), ..Default::default() };
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/user-oauth").into() }),
        ServerOptions::default(),
        false,
        auth.clone(),
        Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
        Some(Arc::new(broker)),
        true,
        infrastructure,
    )
    .await
    .unwrap();
    let addr = server.address;
    let mut transcript: Vec<String> = Vec::new();
    macro_rules! call {
        ($who:expr, $path:expr, $body:expr) => {{
            let value = post(addr, $who, $path, &fp, $body).await;
            transcript.push(value.to_string());
            value
        }};
    }
    let whoami = |who: &'static str, n: i64| {
        let fp = fp.clone();
        async move {
            let queued =
                post(addr, who, "/jobs/enqueue", &fp, json!({"operation":"whoami","input":{"n":n},"key":format!("{who}-{n}"),"delayMs":0})).await;
            let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
            let done = settle(addr, who, &fp, &id).await;
            assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");
            let result = post(addr, who, "/jobs/result", &fp, json!({"id":id})).await;
            (done, result)
        }
    };
    let link = |who: &'static str| {
        let (fp, idp_state) = (fp.clone(), idp_state.clone());
        async move {
            let begun = post(addr, who, "/oauth/begin", &fp, json!({"provider":"acme"})).await;
            assert_eq!(begun["ok"], true, "{begun}");
            let (code, state) = browser_authorizes(&idp_state, begun["authorizeUrl"].as_str().unwrap(), who);
            let done = post(addr, who, "/oauth/complete", &fp, json!({"state":state,"code":code})).await;
            (begun, done, code, state)
        }
    };

    // 1. Two users link at the same time; each ends up with their own link.
    let ((_, done_a, code_a, state_a), (_, done_b, _, _)) = tokio::join!(link("alice"), link("bob"));
    transcript.extend([done_a.to_string(), done_b.to_string()]);
    assert_eq!(done_a["link"]["provider"], "acme", "{done_a}");
    assert_eq!(done_b["link"]["needsReauthorization"], false, "{done_b}");
    assert_eq!(done_a["link"]["scopes"], json!(["read", "write"]));
    let rows = db.query(&format!("SELECT owner, access, refresh FROM {infra_schema}.aip_oauth_links ORDER BY owner"), &[]).await.unwrap();
    assert_eq!(rows.len(), 2);
    let everything =
        db.query_one(&format!("SELECT string_agg(l::text, '|') FROM {infra_schema}.aip_oauth_links l"), &[]).await.unwrap().get::<_, String>(0);
    let flows_left: i64 = db.query_one(&format!("SELECT count(*) FROM {infra_schema}.aip_oauth_flows"), &[]).await.unwrap().get(0);
    assert_eq!(flows_left, 0, "a consumed state leaves nothing behind");
    for secret in ["at-alice", "at-bob", "rt-alice", "rt-bob", CLIENT_SECRET] {
        assert!(!everything.contains(secret), "tokens are stored sealed, found {secret} in the table");
    }
    assert!(rows[0].get::<_, String>(1).starts_with("v2:") || rows[0].get::<_, String>(1).contains(':'), "access token is a sealed frame");

    // 2. A job acts as the user who submitted it: two users, two accounts, never mixed.
    let (done, result) = whoami("alice", 1).await;
    assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");
    assert_eq!(result["output"]["who"], "alice", "{result}");
    let (_, result) = whoami("bob", 2).await;
    assert_eq!(result["output"]["who"], "bob");
    let before = idp_state.lock().unwrap().api_calls;
    let (done, result) = whoami("carol", 3).await;
    assert_eq!(
        (done["run"]["state"].as_str(), result["output"]["code"].as_str()),
        (Some("SUCCEEDED"), Some("WIRE.USER_AUTHORIZATION_REQUIRED")),
        "{result}"
    );
    assert_eq!(idp_state.lock().unwrap().api_calls, before, "a user without a link never reaches the provider, with or without another credential");
    assert_eq!((done["run"]["attempt"].as_i64(), result["output"]["who"].as_str()), (Some(1), Some("")), "authorization is not retried");

    // 3. Attacks on the callback.
    // 3a. Replaying the completed callback is refused and never reaches the provider's token endpoint.
    let token_requests = idp_state.lock().unwrap().token_requests.len();
    let replay = call!("alice", "/oauth/complete", json!({"state":state_a,"code":code_a}));
    assert_eq!(replay["code"], "WIRE.OAUTH_STATE_INVALID", "{replay}");
    assert_eq!(idp_state.lock().unwrap().token_requests.len(), token_requests, "a replayed callback does not reach the provider");
    // 3b. Login CSRF: mallory presents alice's pending state with a code mallory obtained. Refused before the exchange, and
    //     alice can still complete her own flow afterwards.
    let begun = call!("alice", "/oauth/begin", json!({"provider":"acme"}));
    let (alice_code, alice_state) = browser_authorizes(&idp_state, begun["authorizeUrl"].as_str().unwrap(), "alice");
    let (mallory_code, _) = {
        let begun = call!("mallory", "/oauth/begin", json!({"provider":"acme"}));
        browser_authorizes(&idp_state, begun["authorizeUrl"].as_str().unwrap(), "mallory")
    };
    let token_requests = idp_state.lock().unwrap().token_requests.len();
    let forged = call!("mallory", "/oauth/complete", json!({"state":alice_state,"code":mallory_code}));
    assert_eq!(forged["code"], "WIRE.OAUTH_STATE_INVALID", "{forged}");
    assert_eq!(idp_state.lock().unwrap().token_requests.len(), token_requests, "a foreign state never reaches the provider");
    let mallory_link = call!("mallory", "/oauth/status", json!({"provider":"acme"}));
    assert!(mallory_link["link"].is_null(), "mallory did not get a link: {mallory_link}");
    let honest = call!("alice", "/oauth/complete", json!({"state":alice_state,"code":alice_code}));
    assert_eq!(honest["ok"], true, "the victim's flow survived the attack: {honest}");
    // 3c. Expired, unknown, malformed, wrong shape.
    let begun = call!("bob", "/oauth/begin", json!({"provider":"acme"}));
    let (code, state) = browser_authorizes(&idp_state, begun["authorizeUrl"].as_str().unwrap(), "bob");
    db.execute(&format!("UPDATE {infra_schema}.aip_oauth_flows SET expires_at = expires_at - 100000"), &[]).await.unwrap();
    assert_eq!(call!("bob", "/oauth/complete", json!({"state":state,"code":code}))["code"], "WIRE.OAUTH_STATE_INVALID", "expired");
    for bad in [json!({"state":"A".repeat(43),"code":"x"}), json!({"state":"short","code":"x"})] {
        assert_eq!(call!("bob", "/oauth/complete", bad)["code"], "WIRE.OAUTH_STATE_INVALID");
    }
    assert_eq!(call!("bob", "/oauth/complete", json!({"state":"A".repeat(43)}))["code"], "WIRE.BAD_REQUEST");
    assert_eq!(
        call!("bob", "/oauth/complete", json!({"state":"A".repeat(43),"code":"x","redirectUri":"https://evil.example/cb"}))["code"],
        "WIRE.BAD_REQUEST"
    );
    assert_eq!(call!("bob", "/oauth/begin", json!({"provider":"acme","redirectUri":"https://evil.example/cb"}))["code"], "WIRE.BAD_REQUEST");
    assert_eq!(call!("bob", "/oauth/begin", json!({"provider":"nope"}))["code"], "WIRE.NOT_EXPOSED");
    assert_eq!(call!("bob", "/oauth/complete", json!({"state":7,"code":"x"}))["code"], "WIRE.BAD_VALUE");
    // 3d. The provider refuses the code: nothing is linked, the state is spent.
    db.execute(&format!("DELETE FROM {infra_schema}.aip_oauth_flows"), &[]).await.unwrap();
    let begun = call!("carol", "/oauth/begin", json!({"provider":"acme"}));
    let (_, state) = browser_authorizes(&idp_state, begun["authorizeUrl"].as_str().unwrap(), "carol");
    let refused = call!("carol", "/oauth/complete", json!({"state":state,"code":"code-never-issued"}));
    assert_eq!(refused["code"], "WIRE.OAUTH_EXCHANGE_FAILED", "{refused}");
    assert!(call!("carol", "/oauth/status", json!({"provider":"acme"}))["link"].is_null());
    assert_eq!(call!("carol", "/oauth/complete", json!({"state":state,"code":"code-never-issued"}))["code"], "WIRE.OAUTH_STATE_INVALID");
    // 3e. Provider outage during the exchange: reported as unavailable, nothing linked.
    let begun = call!("carol", "/oauth/begin", json!({"provider":"acme"}));
    let (code, state) = browser_authorizes(&idp_state, begun["authorizeUrl"].as_str().unwrap(), "carol");
    idp_state.lock().unwrap().down = true;
    let down = call!("carol", "/oauth/complete", json!({"state":state,"code":code}));
    idp_state.lock().unwrap().down = false;
    assert_eq!(down["code"], "WIRE.OAUTH_PROVIDER_UNAVAILABLE", "{down}");
    assert!(call!("carol", "/oauth/status", json!({"provider":"acme"}))["link"].is_null());
    // 3e2. A delegation never links or unlinks someone else's account: the header is refused outright.
    let delegated = {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let body = json!({"provider":"acme"}).to_string();
        stream
            .write_all(
                format!(
                    "POST /oauth/begin HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer mallory\r\nx-aip-contract: {fp}\r\nx-aip-on-behalf-of: alice\r\ncontent-length: {}\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut out = Vec::new();
        stream.read_to_end(&mut out).await.unwrap();
        String::from_utf8(out).unwrap()
    };
    assert!(delegated.contains("WIRE.FORBIDDEN"), "{delegated}");
    // 3f. Too many pending authorizations for one principal.
    let mut last = Value::Null;
    for _ in 0..12 {
        last = call!("mallory", "/oauth/begin", json!({"provider":"acme"}));
    }
    assert_eq!(last["code"], "WIRE.QUOTA_EXCEEDED", "{last}");
    db.execute(&format!("DELETE FROM {infra_schema}.aip_oauth_flows"), &[]).await.unwrap();

    // 4. Refresh: a token about to expire is replaced once however many jobs need it, and the rotated refresh token is kept.
    idp_state.lock().unwrap().token_requests.clear();
    // Expire both users' access tokens.
    db.execute(&format!("UPDATE {infra_schema}.aip_oauth_links SET expires_at = extract(epoch FROM clock_timestamp())::bigint + 5"), &[])
        .await
        .unwrap();
    let jobs: Vec<_> = (10..18).map(|n| tokio::spawn(whoami("alice", n))).collect();
    for job in jobs {
        let (done, result) = job.await.unwrap();
        assert_eq!((done["run"]["state"].as_str(), result["output"]["who"].as_str()), (Some("SUCCEEDED"), Some("alice")), "{done}");
    }
    let refreshes = idp_state.lock().unwrap().token_requests.iter().filter(|(_, f)| f["grant_type"] == "refresh_token").count();
    assert_eq!(refreshes, 1, "eight concurrent jobs of one user cost one refresh");
    let (_, result) = whoami("alice", 30).await;
    assert_eq!(result["output"]["who"], "alice", "the rotated token keeps working and the next refresh presents the new refresh token");

    // 5. An outage while refreshing changes nothing; the link works again afterwards.
    db.execute(
        &format!("UPDATE {infra_schema}.aip_oauth_links SET expires_at = extract(epoch FROM clock_timestamp())::bigint + 5 WHERE owner<>'x'"),
        &[],
    )
    .await
    .unwrap();
    let snapshot: String =
        db.query_one(&format!("SELECT string_agg(l::text, '|' ORDER BY owner) FROM {infra_schema}.aip_oauth_links l"), &[]).await.unwrap().get(0);
    idp_state.lock().unwrap().down = true;
    let (_, result) = whoami("bob", 40).await;
    idp_state.lock().unwrap().down = false;
    assert_eq!(result["output"]["code"], "WIRE.INTEGRATION_AUTH_FAILED", "an outage is not a reason to ask the user to authorize again: {result}");
    let after: String =
        db.query_one(&format!("SELECT string_agg(l::text, '|' ORDER BY owner) FROM {infra_schema}.aip_oauth_links l"), &[]).await.unwrap().get(0);
    assert_eq!(snapshot, after, "an outage leaves every stored token byte-identical");
    let (_, result) = whoami("bob", 41).await;
    assert_eq!(result["output"]["who"], "bob");

    // 6. The provider no longer honors Alice's refresh token: she must authorize again, nobody else is affected.
    db.execute(&format!("UPDATE {infra_schema}.aip_oauth_links SET expires_at = extract(epoch FROM clock_timestamp())::bigint + 5"), &[])
        .await
        .unwrap();
    idp_state.lock().unwrap().reject_refresh.insert("alice".into());
    let (_, result) = whoami("alice", 50).await;
    assert_eq!(result["output"]["code"], "WIRE.USER_AUTHORIZATION_REQUIRED", "{result}");
    let status = call!("alice", "/oauth/status", json!({"provider":"acme"}));
    assert_eq!(status["link"]["needsReauthorization"], true, "{status}");
    let calls = idp_state.lock().unwrap().token_requests.len();
    let (_, result) = whoami("alice", 51).await;
    assert_eq!(result["output"]["code"], "WIRE.USER_AUTHORIZATION_REQUIRED");
    assert_eq!(idp_state.lock().unwrap().token_requests.len(), calls, "a link that needs authorization is not retried against the provider");
    let (_, result) = whoami("bob", 52).await;
    assert_eq!(result["output"]["who"], "bob", "bob is unaffected by alice's refusal");
    idp_state.lock().unwrap().reject_refresh.clear();
    let (_, done, _, _) = link("alice").await;
    assert_eq!(done["link"]["needsReauthorization"], false, "{done}");
    let (_, result) = whoami("alice", 53).await;
    assert_eq!(result["output"]["who"], "alice", "authorizing again restores the link");

    // 7. Unlinking deletes the tokens, revokes the refresh token at the provider, and jobs stop acting as the user.
    let bob_refresh = idp_state.lock().unwrap().current["bob"].1.clone();
    let unlinked = call!("bob", "/oauth/unlink", json!({"provider":"acme"}));
    assert_eq!((unlinked["unlinked"].as_bool(), unlinked["revoked"].as_bool()), (Some(true), Some(true)), "{unlinked}");
    assert_eq!(idp_state.lock().unwrap().revoked, vec![bob_refresh]);
    assert!(call!("bob", "/oauth/status", json!({"provider":"acme"}))["link"].is_null());
    let (_, result) = whoami("bob", 60).await;
    assert_eq!(result["output"]["code"], "WIRE.USER_AUTHORIZATION_REQUIRED", "{result}");
    assert_eq!(call!("bob", "/oauth/unlink", json!({"provider":"acme"}))["unlinked"], false, "unlinking twice is harmless");
    assert_eq!(
        db.query_one(&format!("SELECT count(*) FROM {infra_schema}.aip_oauth_links"), &[]).await.unwrap().get::<_, i64>(0),
        1,
        "alice's link remains"
    );

    // 8. Nothing a client can read ever contains a token, a code's verifier or the client secret.
    let all = transcript.join("\n");
    for secret in ["at-alice", "at-bob", "rt-alice", "rt-bob", CLIENT_SECRET, "code_verifier"] {
        assert!(!all.contains(secret), "{secret} leaked into a response");
    }
    server.shutdown().await.unwrap();
}

// ------------------------------------------------------------ real provider: Keycloak

/// The user's browser against Keycloak's login page, played by `fixtures/keycloak/browser.py`.
async fn keycloak_browser(url: String, user: &'static str) -> (String, String) {
    let output = tokio::task::spawn_blocking(move || {
        std::process::Command::new("python3")
            .args(["-I", concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/keycloak/browser.py"), &url, user, &format!("{user}-fixture-pw")])
            .output()
            .unwrap()
    })
    .await
    .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    let parsed: Value =
        serde_json::from_str(text.trim()).unwrap_or_else(|_| panic!("browser helper: {text} {}", String::from_utf8_lossy(&output.stderr)));
    assert!(output.status.success(), "{parsed}");
    assert_eq!(parsed["redirect"], "http://127.0.0.1:9/callback", "Keycloak redirects only to the registered URI");
    (parsed["code"].as_str().unwrap().to_owned(), parsed["state"].as_str().unwrap().to_owned())
}

/// Authorization code with PKCE against a real Keycloak (`AIP_TEST_KEYCLOAK_URL`, realm `aip` from `fixtures/keycloak/aip-realm.json`):
/// real login page, real PKCE and redirect-URI enforcement, a refresh token that rotates on every use, and revocation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a Keycloak 26 container with fixtures/keycloak/aip-realm.json (scripts/test-keycloak-user-oauth.sh)"]
async fn keycloak_authorization_code_with_rotating_refresh_tokens_for_two_users() {
    use aip_execution::integrations::Broker;
    let keycloak = std::env::var("AIP_TEST_KEYCLOAK_URL").expect("AIP_TEST_KEYCLOAK_URL names the Keycloak base URL, e.g. http://127.0.0.1:9645");
    let keycloak_addr: std::net::SocketAddr = keycloak.trim_start_matches("http://").parse().unwrap();
    let schema = format!("aip_user_oauth_kc_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/user-oauth.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.aip_actors VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','alice',1),('test','bob',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let infra_schema = aip_execution::infrastructure_schema(&schema).unwrap();
    let realm = format!("{keycloak}/realms/aip/protocol/openid-connect");
    let provider = ProviderConfig {
        name: "keycloak".into(),
        authorize_url: format!("{realm}/auth"),
        token_url: format!("{realm}/token"),
        token_resolved: vec![keycloak_addr],
        revoke_url: Some(format!("{realm}/revoke")),
        revoke_resolved: vec![keycloak_addr],
        client_id: "aip-client".into(),
        client_secret: "keycloak-fixture-client-secret".into(),
        scopes: vec!["openid".into(), "profile".into()],
        redirect_uri: "http://127.0.0.1:9/callback".into(),
        basic_auth: true,
        allow_loopback: true,
        allow_private_networks: false,
        timeout: Duration::from_secs(10),
        flow_ttl: Duration::from_secs(300),
        // Keycloak signs ID tokens with RS256; its issuer is the realm URL as the client reached it.
        id_token: Some(aip_execution::user_oauth::id_token::IdTokenConfig::new(
            &format!("{keycloak}/realms/aip"),
            &format!("{realm}/certs"),
            vec![keycloak_addr],
        )),
        dns_refresh: Duration::ZERO,
    };
    let service = Arc::new(UserOAuth::new(vec![provider], aip_crypto::cell::DataKey::new("user-oauth", 1, [5u8; 32]).unwrap(), "unused").unwrap());
    let mut endpoint = drive_endpoint(keycloak_addr);
    endpoint.url = format!("{realm}/userinfo");
    endpoint.timeout = Duration::from_secs(10);
    endpoint.max_response_bytes = 16 * 1024;
    let broker = Broker::new(vec![endpoint]).unwrap().with_user_oauth(vec![("drive".into(), "keycloak".into())]).unwrap();
    let server = listen_with_infrastructure(
        facts.clone(),
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        aip_test_support::test_database_url!().into(),
        Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/user-oauth").into() }),
        ServerOptions::default(),
        false,
        auth.clone(),
        Some(DeploymentFence::new(schema.clone(), digest.clone()).unwrap()),
        Some(Arc::new(broker)),
        true,
        Infrastructure { user_oauth: Some(service), ..Default::default() },
    )
    .await
    .unwrap();
    let addr = server.address;
    let whoami = |who: &'static str, n: i64| {
        let fp = fp.clone();
        async move {
            let queued =
                post(addr, who, "/jobs/enqueue", &fp, json!({"operation":"whoami","input":{"n":n},"key":format!("{who}-{n}"),"delayMs":0})).await;
            let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("{queued}")).to_owned();
            let done = settle(addr, who, &fp, &id).await;
            assert_eq!(done["run"]["state"], "SUCCEEDED", "{done}");
            post(addr, who, "/jobs/result", &fp, json!({"id":id})).await["output"].clone()
        }
    };
    let link = |who: &'static str| {
        let fp = fp.clone();
        async move {
            let begun = post(addr, who, "/oauth/begin", &fp, json!({"provider":"keycloak"})).await;
            assert_eq!(begun["ok"], true, "{begun}");
            let url = begun["authorizeUrl"].as_str().unwrap().to_owned();
            assert!(
                url.starts_with(&format!("{realm_prefix}/auth?", realm_prefix = url.split("/auth?").next().unwrap()))
                    && url.contains("code_challenge_method=S256")
                    && url.contains("nonce="),
                "{url}"
            );
            let (code, state) = keycloak_browser(url, who).await;
            let done = post(addr, who, "/oauth/complete", &fp, json!({"state":state,"code":code})).await;
            (done, code, state)
        }
    };

    // Two users sign in at Keycloak's real login page and link at the same time.
    let ((done_a, code_a, state_a), (done_b, _, _)) = tokio::join!(link("alice"), link("bob"));
    assert_eq!((done_a["ok"].as_bool(), done_b["ok"].as_bool()), (Some(true), Some(true)), "{done_a} {done_b}");
    let granted: Vec<&str> = done_a["link"]["scopes"].as_array().unwrap().iter().map(|scope| scope.as_str().unwrap()).collect();
    assert!(
        granted.contains(&"openid") && granted.contains(&"profile"),
        "the scopes Keycloak actually granted are what the link reports: {granted:?}"
    );
    assert_eq!(whoami("alice", 1).await["who"], "alice");
    assert_eq!(whoami("bob", 2).await["who"], "bob");
    // The callback cannot be replayed (and Keycloak would refuse the used code as well).
    let replay = post(addr, "alice", "/oauth/complete", &fp, json!({"state":state_a,"code":code_a})).await;
    assert_eq!(replay["code"], "WIRE.OAUTH_STATE_INVALID", "{replay}");
    // Keycloak itself refuses a code that was never issued for this client; the state is spent and nothing is linked for mallory-like input.
    let begun = post(addr, "alice", "/oauth/begin", &fp, json!({"provider":"keycloak"})).await;
    let state = url::Url::parse(begun["authorizeUrl"].as_str().unwrap()).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.into_owned();
    let refused = post(addr, "alice", "/oauth/complete", &fp, json!({"state":state,"code":"not-a-keycloak-code"})).await;
    assert_eq!(refused["code"], "WIRE.OAUTH_EXCHANGE_FAILED", "{refused}");
    assert_eq!(whoami("alice", 3).await["who"], "alice", "a refused callback does not disturb the existing link");

    // Refresh tokens rotate on every use (revokeRefreshToken): eight concurrent jobs of one user need exactly one refresh to
    // succeed, and the stored refresh token must be the new one the next time.
    for round in 0..2 {
        db.execute(&format!("UPDATE {infra_schema}.aip_oauth_links SET expires_at = extract(epoch FROM clock_timestamp())::bigint + 5"), &[])
            .await
            .unwrap();
        let before: String =
            db.query_one(&format!("SELECT string_agg(refresh, '|' ORDER BY owner) FROM {infra_schema}.aip_oauth_links"), &[]).await.unwrap().get(0);
        let jobs: Vec<_> = (0..8).map(|n| tokio::spawn(whoami(if n % 2 == 0 { "alice" } else { "bob" }, 100 + round * 10 + n))).collect();
        for (n, job) in jobs.into_iter().enumerate() {
            let output = job.await.unwrap();
            assert_eq!(output["who"], if n % 2 == 0 { "alice" } else { "bob" }, "round {round}: {output}");
            assert_eq!(output["code"], "", "{output}");
        }
        let after: String =
            db.query_one(&format!("SELECT string_agg(refresh, '|' ORDER BY owner) FROM {infra_schema}.aip_oauth_links"), &[]).await.unwrap().get(0);
        assert_ne!(before, after, "round {round}: the rotated refresh tokens were stored");
    }

    // Unlinking revokes at Keycloak and deletes locally; the other user keeps working.
    let unlinked = post(addr, "bob", "/oauth/unlink", &fp, json!({"provider":"keycloak"})).await;
    assert_eq!((unlinked["unlinked"].as_bool(), unlinked["revoked"].as_bool()), (Some(true), Some(true)), "{unlinked}");
    assert_eq!(whoami("bob", 200).await["code"], "WIRE.USER_AUTHORIZATION_REQUIRED");
    assert_eq!(whoami("alice", 201).await["who"], "alice");
    server.shutdown().await.unwrap();
}
