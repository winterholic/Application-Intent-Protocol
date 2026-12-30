use super::*;
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::Mutex,
};

type LinkLocks = Mutex<HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>>;
type Mutation = Box<dyn Fn(&mut ProviderConfig)>;

/// In-memory store with the same atomicity the SQL stores provide: one lock around each statement and a per-link async lock
/// held across the refresh step, like a row lock.
#[derive(Default)]
pub(super) struct MemoryStore {
    pub(super) flows: Mutex<HashMap<String, (NewFlow, i64)>>,
    pub(super) links: Mutex<HashMap<(String, String), LinkRow>>,
    locks: LinkLocks,
}

impl Store for MemoryStore {
    fn put_flow(&self, flow: NewFlow, now: i64) -> StoreFuture<'_, ()> {
        Box::pin(async move {
            let mut flows = self.flows.lock().unwrap();
            flows.retain(|_, (existing, _)| existing.expires_at > now);
            if flows.values().filter(|(existing, _)| existing.owner == flow.owner).count() >= MAX_PENDING_FLOWS {
                return Err(Error::TooManyFlows);
            }
            flows.insert(flow.state_hash.clone(), (flow.clone(), now));
            Ok(())
        })
    }
    fn take_flow<'a>(&'a self, state_hash: &'a str, owner: &'a str, now: i64) -> StoreFuture<'a, Option<Flow>> {
        Box::pin(async move {
            let mut flows = self.flows.lock().unwrap();
            let usable = flows.get(state_hash).is_some_and(|(flow, _)| flow.owner == owner && flow.expires_at > now);
            if !usable {
                return Ok(None);
            }
            let (flow, _) = flows.remove(state_hash).unwrap();
            Ok(Some(Flow { provider: flow.provider, verifier_sealed: flow.verifier_sealed }))
        })
    }
    fn save_link(&self, link: LinkRow, _now: i64) -> StoreFuture<'_, ()> {
        Box::pin(async move {
            self.links.lock().unwrap().insert((link.owner.clone(), link.provider.clone()), link);
            Ok(())
        })
    }
    fn load_link<'a>(&'a self, owner: &'a str, provider: &'a str) -> StoreFuture<'a, Option<LinkRow>> {
        Box::pin(async move { Ok(self.links.lock().unwrap().get(&(owner.to_owned(), provider.to_owned())).cloned()) })
    }
    fn delete_link<'a>(&'a self, owner: &'a str, provider: &'a str) -> StoreFuture<'a, Option<LinkRow>> {
        Box::pin(async move { Ok(self.links.lock().unwrap().remove(&(owner.to_owned(), provider.to_owned()))) })
    }
    fn list_links<'a>(
        &'a self,
        provider: Option<&'a str>,
        owner: Option<&'a str>,
        after: Option<(&'a str, &'a str)>,
        limit: usize,
    ) -> StoreFuture<'a, Vec<LinkRow>> {
        Box::pin(async move {
            let links = self.links.lock().unwrap();
            let mut rows: Vec<LinkRow> = links
                .values()
                .filter(|row| provider.is_none_or(|p| row.provider == p) && owner.is_none_or(|o| row.owner == o))
                .filter(|row| after.is_none_or(|(o, p)| (row.owner.as_str(), row.provider.as_str()) > (o, p)))
                .cloned()
                .collect();
            rows.sort_by(|a, b| (&a.owner, &a.provider).cmp(&(&b.owner, &b.provider)));
            rows.truncate(limit);
            Ok(rows)
        })
    }
    fn replace_frames<'a>(&'a self, old: &'a LinkRow, access: Option<String>, refresh: Option<String>, _now: i64) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            let mut links = self.links.lock().unwrap();
            let Some(row) = links.get_mut(&(old.owner.clone(), old.provider.clone())) else { return Ok(false) };
            if row.access_sealed != old.access_sealed || row.refresh_sealed != old.refresh_sealed {
                return Ok(false);
            }
            row.access_sealed = access;
            row.refresh_sealed = refresh;
            Ok(true)
        })
    }
    fn refresh_locked<'a>(
        &'a self,
        owner: &'a str,
        provider: &'a str,
        now: i64,
        margin: i64,
        step: &'a RefreshFn<'a>,
    ) -> StoreFuture<'a, RefreshOutcome> {
        Box::pin(async move {
            let key = (owner.to_owned(), provider.to_owned());
            let lock = self.locks.lock().unwrap().entry(key.clone()).or_default().clone();
            let _held = lock.lock().await;
            let Some(link) = self.links.lock().unwrap().get(&key).cloned() else { return Ok(RefreshOutcome::NotLinked) };
            if link.needs_reauthorization {
                return Ok(RefreshOutcome::ReauthRequired);
            }
            if link.expires_at - now > margin && link.access_sealed.is_some() {
                return Ok(RefreshOutcome::Current(link));
            }
            match step(link.clone()).await {
                RefreshStep::Refreshed(new) => {
                    self.links.lock().unwrap().insert(key, new.clone());
                    Ok(RefreshOutcome::Current(new))
                }
                RefreshStep::Rejected => {
                    let mut marked = link;
                    marked.access_sealed = None;
                    marked.refresh_sealed = None;
                    marked.needs_reauthorization = true;
                    self.links.lock().unwrap().insert(key, marked);
                    Ok(RefreshOutcome::ReauthRequired)
                }
                RefreshStep::Unavailable => Ok(RefreshOutcome::Unavailable),
            }
        })
    }
}

/// A scripted provider: answers each request with the next queued `(status, body)` (the last one repeats) and records the
/// request head and body.
struct Fake {
    address: SocketAddr,
    seen: Arc<Mutex<Vec<(String, String)>>>,
    script: Arc<Mutex<Vec<(u16, String)>>>,
}

impl Fake {
    fn start(script: Vec<(u16, String)>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(script));
        let (seen_in, script_in) = (seen.clone(), script.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (seen, script) = (seen_in.clone(), script_in.clone());
                std::thread::spawn(move || {
                    let mut data = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        let n = stream.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            break;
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
                                let body = String::from_utf8_lossy(&data[split + 4..split + 4 + length]).to_string();
                                seen.lock().unwrap().push((head, body));
                                break;
                            }
                        }
                    }
                    let (status, body) = {
                        let mut script = script.lock().unwrap();
                        if script.len() > 1 { script.remove(0) } else { script[0].clone() }
                    };
                    let reply = format!(
                        "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(reply.as_bytes());
                });
            }
        });
        Self { address, seen, script }
    }
    fn requests(&self) -> Vec<(String, String)> {
        self.seen.lock().unwrap().clone()
    }
    fn reply_with(&self, script: Vec<(u16, String)>) {
        *self.script.lock().unwrap() = script;
    }
}

fn token(access: &str, refresh: Option<&str>, expires_in: i64) -> (u16, String) {
    let mut body = serde_json::json!({"access_token":access,"token_type":"Bearer","expires_in":expires_in,"scope":"read write"});
    if let Some(refresh) = refresh {
        body["refresh_token"] = refresh.into();
    }
    (200, body.to_string())
}

fn config(fake: &Fake) -> ProviderConfig {
    let base = format!("http://{}", fake.address);
    ProviderConfig {
        name: "acme".into(),
        authorize_url: "http://127.0.0.1:1/authorize".into(),
        token_url: format!("{base}/token"),
        token_resolved: vec![fake.address],
        revoke_url: Some(format!("{base}/revoke")),
        revoke_resolved: vec![fake.address],
        client_id: "client-1".into(),
        client_secret: "s3cr3t-client".into(),
        scopes: vec!["read".into(), "write".into()],
        redirect_uri: "http://127.0.0.1:1/callback".into(),
        basic_auth: true,
        allow_loopback: true,
        allow_private_networks: false,
        timeout: Duration::from_secs(3),
        flow_ttl: Duration::from_secs(120),
        id_token: None,
        dns_refresh: Duration::ZERO,
    }
}

fn service(fake: &Fake) -> (UserOAuth, Arc<MemoryStore>) {
    let key = DataKey::new("oauth", 1, [7u8; 32]).unwrap();
    let oauth = UserOAuth::new(vec![config(fake)], key, "aip_test").unwrap();
    let store = Arc::new(MemoryStore::default());
    oauth.install_store(store.clone());
    (oauth, store)
}

fn query(url: &str) -> HashMap<String, String> {
    Url::parse(url).unwrap().query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
}

#[tokio::test]
async fn begin_issues_a_pkce_authorization_url_and_keeps_only_hashes_and_ciphertext() {
    let fake = Fake::start(vec![token("at", None, 3600)]);
    let (oauth, store) = service(&fake);
    let (url, ttl) = oauth.begin("alice", "acme").await.unwrap();
    assert_eq!(ttl, 120);
    let q = query(&url);
    assert_eq!(q["response_type"], "code");
    assert_eq!((q["client_id"].as_str(), q["redirect_uri"].as_str(), q["scope"].as_str()), ("client-1", "http://127.0.0.1:1/callback", "read write"));
    assert_eq!(q["code_challenge_method"], "S256");
    assert_eq!(q["state"].len(), 43);
    assert!(!url.contains("s3cr3t-client"), "the client secret never appears in the browser URL");
    {
        let flows = store.flows.lock().unwrap();
        let (flow, _) = flows.values().next().unwrap();
        assert_eq!(flow.state_hash, sha256_hex(&q["state"]));
        assert!(!flows.contains_key(&q["state"]), "the raw state is not stored");
        assert!(flow.verifier_sealed.starts_with("v2:"), "the verifier is stored sealed");
    }
    assert_eq!(oauth.begin("alice", "nope").await, Err(Error::UnknownProvider));
    for _ in 0..MAX_PENDING_FLOWS - 1 {
        oauth.begin("alice", "acme").await.unwrap();
    }
    assert_eq!(oauth.begin("alice", "acme").await, Err(Error::TooManyFlows), "one principal cannot pile up authorizations");
    oauth.begin("bob", "acme").await.unwrap();
}

#[tokio::test]
async fn complete_exchanges_the_code_with_the_verifier_and_stores_sealed_tokens_per_principal() {
    let fake = Fake::start(vec![token("access-A", Some("refresh-A"), 3600), token("access-B", Some("refresh-B"), 3600)]);
    let (oauth, store) = service(&fake);
    let (url_a, _) = oauth.begin("alice", "acme").await.unwrap();
    let (url_b, _) = oauth.begin("bob", "acme").await.unwrap();
    let (qa, qb) = (query(&url_a), query(&url_b));
    assert_ne!(qa["state"], qb["state"]);

    let info = oauth.complete("alice", &qa["state"], "code-a").await.unwrap();
    assert_eq!(
        (info.provider.as_str(), info.scopes.clone(), info.needs_reauthorization),
        ("acme", vec!["read".to_owned(), "write".to_owned()], false)
    );
    let (head, body) = fake.requests().remove(0);
    let sent = form(&body);
    assert_eq!(
        (sent["grant_type"].as_str(), sent["code"].as_str(), sent["redirect_uri"].as_str()),
        ("authorization_code", "code-a", "http://127.0.0.1:1/callback")
    );
    assert_eq!(b64url(&Sha256::digest(sent["code_verifier"].as_bytes())), qa["code_challenge"], "the verifier answers the challenge in the URL");
    assert!(head.to_ascii_lowercase().contains("authorization: basic "), "{head}");
    assert!(!sent.contains_key("client_secret"), "basic auth keeps the secret out of the body");

    oauth.complete("bob", &qb["state"], "code-b").await.unwrap();
    assert_eq!(oauth.bearer("alice", "acme").await.unwrap(), "Bearer access-A");
    assert_eq!(oauth.bearer("bob", "acme").await.unwrap(), "Bearer access-B");
    assert_eq!(oauth.bearer("carol", "acme").await, Err(Error::NotLinked));
    for link in store.links.lock().unwrap().values() {
        let stored = format!("{:?}{:?}", link.access_sealed, link.refresh_sealed);
        assert!(!stored.contains("access-") && !stored.contains("refresh-"), "tokens are not stored in the clear: {stored}");
        assert!(!format!("{link:?}").contains("v2:"), "Debug never prints a frame");
    }
    // A row copied to another principal cannot be opened: the associated data binds the principal.
    let mut moved = store.links.lock().unwrap().get(&("alice".into(), "acme".into())).unwrap().clone();
    moved.owner = "mallory".into();
    store.links.lock().unwrap().insert(("mallory".into(), "acme".into()), moved);
    assert_eq!(oauth.bearer("mallory", "acme").await, Err(Error::ReauthRequired));
}

#[tokio::test]
async fn a_state_is_refused_before_any_exchange_when_replayed_foreign_expired_or_malformed() {
    let fake = Fake::start(vec![token("at", Some("rt"), 3600)]);
    let (oauth, store) = service(&fake);
    let (url, _) = oauth.begin("alice", "acme").await.unwrap();
    let state = query(&url)["state"].clone();
    // Another signed-in principal presenting alice's state (login CSRF) is refused and does not burn alice's flow.
    assert_eq!(oauth.complete("mallory", &state, "stolen-code").await, Err(Error::InvalidState));
    assert!(fake.requests().is_empty(), "no token exchange for a foreign principal");
    // Unknown and malformed states look the same.
    assert_eq!(oauth.complete("alice", &"A".repeat(43), "c").await, Err(Error::InvalidState));
    assert_eq!(oauth.complete("alice", "short", "c").await, Err(Error::InvalidState));
    assert_eq!(oauth.complete("alice", &format!("{}!", &state[..42]), "c").await, Err(Error::InvalidState));
    assert_eq!(oauth.complete("alice", &state, "bad code with space").await, Err(Error::InvalidInput));
    assert!(fake.requests().is_empty());
    // The legitimate completion works once; the replay is refused without a second exchange.
    oauth.complete("alice", &state, "good-code").await.unwrap();
    assert_eq!(fake.requests().len(), 1);
    assert_eq!(oauth.complete("alice", &state, "good-code").await, Err(Error::InvalidState));
    assert_eq!(fake.requests().len(), 1, "a replayed callback never reaches the provider");
    // An expired flow is refused (the store checks the clock).
    let (url, _) = oauth.begin("alice", "acme").await.unwrap();
    let expired = query(&url)["state"].clone();
    store.flows.lock().unwrap().get_mut(&sha256_hex(&expired)).unwrap().0.expires_at = unix_now() - 1;
    assert_eq!(oauth.complete("alice", &expired, "late-code").await, Err(Error::InvalidState));
    assert_eq!(fake.requests().len(), 1);
}

#[tokio::test]
async fn provider_refusals_and_outages_never_produce_a_link() {
    let fake = Fake::start(vec![(400, r#"{"error":"invalid_grant","error_description":"code expired for alice@example.test"}"#.into())]);
    let (oauth, store) = service(&fake);
    let state = query(&oauth.begin("alice", "acme").await.unwrap().0)["state"].clone();
    assert_eq!(oauth.complete("alice", &state, "bad").await, Err(Error::ProviderRejected));
    assert!(store.links.lock().unwrap().is_empty());
    assert_eq!(oauth.complete("alice", &state, "bad").await, Err(Error::InvalidState), "a failed exchange still consumed the state");
    for (status, body) in [
        (500, "{}".to_string()),
        (503, "oops".to_string()),
        (429, "{}".to_string()),
        (200, "not json".to_string()),
        (200, r#"{"access_token":"x y","token_type":"Bearer"}"#.to_string()),
    ] {
        fake.reply_with(vec![(status, body)]);
        let state = query(&oauth.begin("alice", "acme").await.unwrap().0)["state"].clone();
        assert_eq!(oauth.complete("alice", &state, "c").await, Err(Error::ProviderUnavailable), "{status}");
        assert!(store.links.lock().unwrap().is_empty());
    }
    // Unreachable provider (closed port) is an outage, not a refusal.
    let closed = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let mut cfg = config(&fake);
    cfg.token_url = format!("http://{closed}/token");
    cfg.token_resolved = vec![closed];
    cfg.revoke_url = None;
    let down = UserOAuth::new(vec![cfg], DataKey::new("oauth", 1, [7u8; 32]).unwrap(), "aip_test").unwrap();
    down.install_store(Arc::new(MemoryStore::default()));
    let state = query(&down.begin("alice", "acme").await.unwrap().0)["state"].clone();
    assert_eq!(down.complete("alice", &state, "c").await, Err(Error::ProviderUnavailable));
}

#[tokio::test]
async fn token_response_parsing_is_strict() {
    for body in [
        r#"{"access_token":"a","token_type":"Bearer","access_token":"b"}"#,
        r#"{"access_token":"a","token_type":"mac"}"#,
        r#"{"access_token":"a"}"#,
        r#"{"access_token":"a","token_type":"Bearer","expires_in":-5}"#,
        r#"{"access_token":"a","token_type":"Bearer","expires_in":"soon"}"#,
        r#"{"access_token":"a","token_type":"Bearer","refresh_token":7}"#,
        r#"{"access_token":"a\r\nX: y","token_type":"Bearer"}"#,
        r#"{"access_token":"a","token_type":"Bearer","scope":"bad\"scope"}"#,
    ] {
        assert!(parse_token_response(body.as_bytes()).is_err(), "{body}");
    }
    let ok = parse_token_response(br#"{"access_token":"a.b-c_d~e+f/g==","token_type":"bearer","expires_in":99999999,"refresh_token":"r"}"#).unwrap();
    assert_eq!(ok.lifetime, MAX_ACCESS_LIFETIME_SECONDS, "a huge lifetime is clamped");
    assert_eq!(parse_token_response(br#"{"access_token":"a","token_type":"Bearer"}"#).unwrap().lifetime, DEFAULT_ACCESS_LIFETIME_SECONDS);
}

#[tokio::test]
async fn an_expiring_token_is_refreshed_once_across_concurrent_callers_and_a_rotated_refresh_token_replaces_the_old() {
    let fake = Fake::start(vec![token("access-1", Some("refresh-1"), 3600)]);
    let (oauth, store) = service(&fake);
    let oauth = Arc::new(oauth);
    let state = query(&oauth.begin("alice", "acme").await.unwrap().0)["state"].clone();
    oauth.complete("alice", &state, "c").await.unwrap();
    // Make it expire now and let the provider rotate the refresh token.
    store.links.lock().unwrap().get_mut(&("alice".into(), "acme".into())).unwrap().expires_at = unix_now() + 5;
    fake.reply_with(vec![token("access-2", Some("refresh-2"), 3600)]);
    let calls: Vec<_> = (0..8)
        .map(|_| {
            let oauth = oauth.clone();
            tokio::spawn(async move { oauth.bearer("alice", "acme").await })
        })
        .collect();
    for call in calls {
        assert_eq!(call.await.unwrap().unwrap(), "Bearer access-2");
    }
    let refreshes: Vec<_> = fake.requests().into_iter().filter(|(_, body)| body.contains("grant_type=refresh_token")).collect();
    assert_eq!(refreshes.len(), 1, "eight concurrent callers must cost one refresh, got {}", refreshes.len());
    assert_eq!(form(&refreshes[0].1)["refresh_token"], "refresh-1");
    // The next refresh must present the rotated token, never the first one again.
    store.links.lock().unwrap().get_mut(&("alice".into(), "acme".into())).unwrap().expires_at = unix_now() + 5;
    fake.reply_with(vec![token("access-3", None, 3600)]);
    assert_eq!(oauth.bearer("alice", "acme").await.unwrap(), "Bearer access-3");
    let last = fake.requests().pop().unwrap();
    assert_eq!(form(&last.1)["refresh_token"], "refresh-2");
    // Without a new refresh token in the answer the stored one is kept.
    store.links.lock().unwrap().get_mut(&("alice".into(), "acme".into())).unwrap().expires_at = unix_now() + 5;
    assert_eq!(oauth.bearer("alice", "acme").await.unwrap(), "Bearer access-3");
    assert_eq!(form(&fake.requests().pop().unwrap().1)["refresh_token"], "refresh-2");
}

#[tokio::test]
async fn a_rejected_refresh_requires_reauthorization_and_an_outage_changes_nothing() {
    let fake = Fake::start(vec![token("access-1", Some("refresh-1"), 3600)]);
    let (oauth, store) = service(&fake);
    for who in ["alice", "bob"] {
        let state = query(&oauth.begin(who, "acme").await.unwrap().0)["state"].clone();
        fake.reply_with(vec![token(&format!("access-{who}"), Some(&format!("refresh-{who}")), 3600)]);
        oauth.complete(who, &state, "c").await.unwrap();
        store.links.lock().unwrap().get_mut(&(who.into(), "acme".into())).unwrap().expires_at = unix_now() + 5;
    }
    let before = store.links.lock().unwrap().get(&("alice".into(), "acme".into())).unwrap().clone();
    fake.reply_with(vec![(503, "{}".into())]);
    assert_eq!(oauth.bearer("alice", "acme").await, Err(Error::ProviderUnavailable), "an outage is not a success");
    assert!(
        store.links.lock().unwrap().get(&("alice".into(), "acme".into())).unwrap() == &before,
        "an outage leaves the stored tokens byte-identical"
    );
    fake.reply_with(vec![(400, r#"{"error":"invalid_grant"}"#.into())]);
    assert_eq!(oauth.bearer("alice", "acme").await, Err(Error::ReauthRequired));
    let count = fake.requests().len();
    assert_eq!(oauth.bearer("alice", "acme").await, Err(Error::ReauthRequired));
    assert_eq!(fake.requests().len(), count, "a link that needs reauthorization is not retried against the provider");
    let status = oauth.status("alice", "acme").await.unwrap().unwrap();
    assert!(status.needs_reauthorization);
    assert!(store.links.lock().unwrap().get(&("alice".into(), "acme".into())).unwrap().refresh_sealed.is_none(), "dead tokens are dropped");
    // Bob's link is unaffected by Alice's failure.
    fake.reply_with(vec![token("access-bob-2", Some("refresh-bob-2"), 3600)]);
    assert_eq!(oauth.bearer("bob", "acme").await.unwrap(), "Bearer access-bob-2");
    // Authorizing again clears the flag.
    let state = query(&oauth.begin("alice", "acme").await.unwrap().0)["state"].clone();
    fake.reply_with(vec![token("access-new", Some("refresh-new"), 3600)]);
    oauth.complete("alice", &state, "c").await.unwrap();
    assert_eq!(oauth.bearer("alice", "acme").await.unwrap(), "Bearer access-new");
}

#[tokio::test]
async fn unlink_deletes_locally_first_and_revokes_the_refresh_token_at_the_provider() {
    let fake = Fake::start(vec![token("access-1", Some("refresh-1"), 3600)]);
    let (oauth, store) = service(&fake);
    let state = query(&oauth.begin("alice", "acme").await.unwrap().0)["state"].clone();
    oauth.complete("alice", &state, "c").await.unwrap();
    fake.reply_with(vec![(200, "{}".into())]);
    assert_eq!(oauth.unlink("alice", "acme").await, Ok((true, Some(true))));
    let (head, body) = fake.requests().pop().unwrap();
    assert!(head.starts_with("POST /revoke"), "{head}");
    assert_eq!((form(&body)["token"].as_str(), form(&body)["token_type_hint"].as_str()), ("refresh-1", "refresh_token"));
    assert!(store.links.lock().unwrap().is_empty());
    assert_eq!(oauth.bearer("alice", "acme").await, Err(Error::NotLinked));
    assert_eq!(oauth.unlink("alice", "acme").await, Ok((false, None)), "nothing to unlink");
    // A provider that refuses or is down still leaves the local link deleted, and says it did not confirm.
    fake.reply_with(vec![token("access-2", Some("refresh-2"), 3600)]);
    let state = query(&oauth.begin("alice", "acme").await.unwrap().0)["state"].clone();
    oauth.complete("alice", &state, "c").await.unwrap();
    fake.reply_with(vec![(500, "{}".into())]);
    assert_eq!(oauth.unlink("alice", "acme").await, Ok((true, Some(false))));
    assert!(store.links.lock().unwrap().is_empty());
}

#[tokio::test]
async fn provider_configuration_is_validated_at_startup() {
    let fake = Fake::start(vec![token("a", None, 60)]);
    let key = || DataKey::new("oauth", 1, [7u8; 32]).unwrap();
    let bad: Vec<Mutation> = vec![
        Box::new(|c| c.name = "has space".into()),
        Box::new(|c| c.authorize_url = "http://idp.example.test/authorize".into()),
        Box::new(|c| c.authorize_url = "https://idp.example.test/authorize?x=1".into()),
        Box::new(|c| c.redirect_uri = "https://app.example.test/cb#frag".into()),
        Box::new(|c| c.redirect_uri = "http://app.example.test/cb".into()),
        Box::new(|c| c.token_url = "http://token.example.test/token".into()),
        Box::new(|c| c.allow_loopback = false),
        Box::new(|c| c.client_secret = String::new()),
        Box::new(|c| c.scopes = vec!["bad scope".into()]),
        Box::new(|c| c.flow_ttl = Duration::from_secs(5)),
        Box::new(|c| c.flow_ttl = Duration::from_secs(7200)),
    ];
    for (index, edit) in bad.iter().enumerate() {
        let mut cfg = config(&fake);
        edit(&mut cfg);
        assert!(UserOAuth::new(vec![cfg], key(), "aip_test").is_err(), "case {index}");
    }
    assert!(UserOAuth::new(vec![config(&fake), config(&fake)], key(), "aip_test").is_err(), "duplicate provider names");
    assert!(UserOAuth::new(vec![], key(), "aip_test").is_err());
    assert!(!format!("{:?}", config(&fake)).contains("s3cr3t"), "Debug redacts the secret");
    // Without a store nothing works and nothing panics.
    let bare = UserOAuth::new(vec![config(&fake)], key(), "aip_test").unwrap();
    assert_eq!(bare.begin("alice", "acme").await, Err(Error::Storage));
}
