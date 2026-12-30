//! `aip service oauth` on PostgreSQL (HTTP-06): list, key rotation with `rekey`, and unlink with or without revocation. The links
//! are made by the product's own `UserOAuth` against a loopback token endpoint, then the operator commands run through `run`.
use aip_execution::user_oauth::{ProviderConfig, UserOAuth};
use aip_service::{Command, OauthCommand};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
    time::Duration,
};

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_OAUTH_CLI_TEST_DATABASE";

struct Cleanup(Vec<String>, std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for schema in &self.0 {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

/// A token and revocation endpoint: every code exchange mints `at-N` / `rt-N`; revoked tokens are recorded.
fn provider() -> (std::net::SocketAddr, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let revoked = Arc::new(Mutex::new(Vec::new()));
    let (log, counter) = (revoked.clone(), Arc::new(Mutex::new(0u32)));
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
            let mut data = Vec::new();
            let mut chunk = [0u8; 4096];
            let (head, body) = loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                data.extend_from_slice(&chunk[..n]);
                if let Some(split) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&data[..split]).to_string();
                    let length = head
                        .lines()
                        .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                        .unwrap_or(0);
                    if data.len() >= split + 4 + length {
                        break (head, String::from_utf8_lossy(&data[split + 4..split + 4 + length]).to_string());
                    }
                }
                if n == 0 {
                    return;
                }
            };
            let reply = if head.starts_with("POST /revoke") {
                let token = body.split('&').find_map(|pair| pair.strip_prefix("token=")).unwrap_or("").to_owned();
                log.lock().unwrap().push(token);
                "{}".to_owned()
            } else {
                let mut n = counter.lock().unwrap();
                *n += 1;
                json!({"access_token":format!("at-{n}"),"refresh_token":format!("rt-{n}"),"token_type":"Bearer","expires_in":3600,"scope":"read"})
                    .to_string()
            };
            let _ = stream.write_all(
                format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{reply}", reply.len())
                    .as_bytes(),
            );
        }
    });
    (address, revoked)
}

fn user_oauth(address: std::net::SocketAddr, active: (&str, u32), previous: Option<(&str, u32)>) -> Value {
    let mut section = json!({
        "encryption_key_env": active.0, "key_id": "user-oauth", "key_version": active.1,
        "providers": [{"name": "acme", "authorize_url": "http://127.0.0.1:1/authorize", "token_url": format!("http://{address}/token"),
            "revoke_url": format!("http://{address}/revoke"), "client_id_env": "AIP_OAUTH_CLI_ID", "client_secret_env": "AIP_OAUTH_CLI_SECRET",
            "scopes": ["read"], "redirect_uri": "http://127.0.0.1:1/callback", "allow_loopback": true, "dns_refresh_seconds": 0}],
    });
    if let Some((env, version)) = previous {
        section["previous_keys"] = json!([{"encryption_key_env": env, "key_id": "user-oauth", "key_version": version}]);
    }
    section
}

async fn operator(config: &std::path::Path, command: OauthCommand) -> Result<Value, Value> {
    aip_service::run(Command::Oauth { config: config.to_path_buf(), command }).await
}

fn list(limit: usize) -> OauthCommand {
    OauthCommand::List { provider: None, owner: None, subject: None, actor: None, issuer: None, limit, after_owner: None, after_provider: None }
}

#[tokio::test]
async fn operator_lists_rekeys_and_unlinks_user_oauth_links_on_postgresql() {
    let schema = format!("aip_oauth_cli_{}", std::process::id());
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let dir = std::env::temp_dir().join(&schema);
    std::fs::create_dir_all(&dir).unwrap();
    let _cleanup = Cleanup(vec![schema.clone(), infra.clone()], dir.clone());
    // SAFETY: this test binary sets these variables before any other thread reads them, and no other test in it reads them.
    unsafe {
        std::env::set_var(DB_ENV, DB);
        std::env::set_var("AIP_OAUTH_CLI_ID", "client-1");
        std::env::set_var("AIP_OAUTH_CLI_SECRET", "client-secret-0123456789");
        std::env::set_var("AIP_OAUTH_CLI_KEY_1", STANDARD.encode([7u8; 32]));
        std::env::set_var("AIP_OAUTH_CLI_KEY_2", STANDARD.encode([8u8; 32]));
    }
    let facts =
        spike_v1_fixture::load_str(include_str!("../../../spikes/spike-v6-transport/tests/fixtures/user-oauth.aip"), spike_v1_fixture::Form::A)
            .unwrap()
            .execution;
    aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
    // The server provisions the tables at startup (`user_oauth_store::ddl`).
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&spike_v6_transport::user_oauth_store::ddl(&infra)).await.unwrap();
    let (address, revoked) = provider();
    let write = |name: &str, section: Value| {
        let path = dir.join(name);
        std::fs::write(
            &path,
            json!({"schema":schema,"database_url_env":DB_ENV,"auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}},"user_oauth":section})
                .to_string(),
        )
        .unwrap();
        path
    };
    let first = write("first.json", user_oauth(address, ("AIP_OAUTH_CLI_KEY_1", 1), None));
    let rotated = write("rotated.json", user_oauth(address, ("AIP_OAUTH_CLI_KEY_2", 2), Some(("AIP_OAUTH_CLI_KEY_1", 1))));
    let alone = write("alone.json", user_oauth(address, ("AIP_OAUTH_CLI_KEY_2", 2), None));

    // The server side makes three links (the owner is the digest the server derives from the verified principal).
    let owner = |subject: &str| spike_v1_fixture::digest(&json!(["test", subject, 1, 0]));
    let pool = Arc::new(
        spike_v6_transport::pool::ConnectionPool::new(DB.to_owned(), spike_v6_transport::pool::PoolOptions { max_size: 2, ..Default::default() })
            .unwrap(),
    );
    let provider_config = ProviderConfig {
        name: "acme".into(),
        authorize_url: "http://127.0.0.1:1/authorize".into(),
        token_url: format!("http://{address}/token"),
        token_resolved: vec![address],
        revoke_url: None,
        revoke_resolved: vec![],
        client_id: "client-1".into(),
        client_secret: "client-secret-0123456789".into(),
        scopes: vec!["read".into()],
        redirect_uri: "http://127.0.0.1:1/callback".into(),
        basic_auth: true,
        allow_loopback: true,
        allow_private_networks: false,
        timeout: Duration::from_secs(5),
        flow_ttl: Duration::from_secs(120),
        id_token: None,
        dns_refresh: Duration::ZERO,
    };
    let server = UserOAuth::new(vec![provider_config], aip_crypto::cell::DataKey::new("user-oauth", 1, [7u8; 32]).unwrap(), &schema).unwrap();
    server.install_store(Arc::new(spike_v6_transport::user_oauth_store::PgUserOAuthStore::new(pool, &infra).unwrap()));
    for subject in ["alice", "bob", "carol"] {
        let (url, _) = server.begin(&owner(subject), "acme").await.unwrap();
        let state = url::Url::parse(&url).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.into_owned();
        server.complete(&owner(subject), &state, "code").await.unwrap();
    }

    // list: every link with its key, never a token; paging and the principal filter.
    let listed = operator(&first, list(100)).await.unwrap();
    let links = listed["links"].as_array().unwrap();
    assert_eq!(links.len(), 3, "{listed}");
    assert!(links.iter().all(|l| l["key"] == "user-oauth:1" && l["readable"] == true && l["hasRefreshToken"] == true), "{listed}");
    let text = listed.to_string();
    assert!(!text.contains("at-") && !text.contains("rt-") && !text.contains("client-secret"), "{text}");
    let page = operator(&first, list(2)).await.unwrap();
    let cursor = &page["next"];
    assert_eq!(page["links"].as_array().unwrap().len(), 2, "{page}");
    let rest = operator(
        &first,
        OauthCommand::List {
            provider: None,
            owner: None,
            subject: None,
            actor: None,
            issuer: None,
            limit: 2,
            after_owner: Some(cursor["owner"].as_str().unwrap().to_owned()),
            after_provider: Some(cursor["provider"].as_str().unwrap().to_owned()),
        },
    )
    .await
    .unwrap();
    assert_eq!(rest["links"].as_array().unwrap().len(), 1, "{rest}");
    let one = operator(
        &first,
        OauthCommand::List {
            provider: Some("acme".into()),
            owner: None,
            subject: Some("bob".into()),
            actor: Some("1".into()),
            issuer: Some("test".into()),
            limit: 10,
            after_owner: None,
            after_provider: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(one["links"][0]["owner"], owner("bob"), "{one}");
    assert_eq!(
        operator(
            &first,
            OauthCommand::List {
                provider: None,
                owner: Some("x;y".into()),
                subject: None,
                actor: None,
                issuer: None,
                limit: 1,
                after_owner: None,
                after_provider: None
            }
        )
        .await
        .unwrap_err()["code"],
        "BAD_ARGUMENT"
    );

    // rekey: a dry run changes nothing; without the old key every row is reported unreadable; then all rows move.
    let dry = operator(&rotated, OauthCommand::Rekey { dry_run: true }).await.unwrap();
    assert_eq!((dry["scanned"].as_i64(), dry["rewritten"].as_i64()), (Some(3), Some(3)), "{dry}");
    assert!(operator(&rotated, list(100)).await.unwrap()["links"].as_array().unwrap().iter().all(|l| l["key"] == "user-oauth:1"));
    let refused = operator(&alone, OauthCommand::Rekey { dry_run: false }).await.unwrap_err();
    assert_eq!((refused["unreadable"].as_i64(), refused["ok"].as_bool()), (Some(3), Some(false)), "{refused}");
    let done = operator(&rotated, OauthCommand::Rekey { dry_run: false }).await.unwrap();
    assert_eq!((done["rewritten"].as_i64(), done["unreadable"].as_i64(), done["raced"].as_i64()), (Some(3), Some(0), Some(0)), "{done}");
    assert_eq!(operator(&rotated, OauthCommand::Rekey { dry_run: false }).await.unwrap()["alreadyCurrent"], 3);
    let after = operator(&alone, list(100)).await.unwrap();
    assert!(after["links"].as_array().unwrap().iter().all(|l| l["key"] == "user-oauth:2" && l["readable"] == true), "{after}");

    // unlink: with revocation at the provider, then only locally, then nothing left.
    let unlink = |subject: &str, no_revoke: bool| OauthCommand::Unlink {
        provider: "acme".into(),
        owner: None,
        subject: Some(subject.into()),
        actor: Some("1".into()),
        issuer: Some("test".into()),
        no_revoke,
    };
    let revoked_one = operator(&alone, unlink("alice", false)).await.unwrap();
    assert_eq!((revoked_one["unlinked"].as_bool(), revoked_one["revoked"].as_bool()), (Some(true), Some(true)), "{revoked_one}");
    assert_eq!(
        revoked.lock().unwrap().as_slice(),
        ["rt-1"],
        "the refresh token that was in the row went to the provider, decrypted by the rotated key"
    );
    let local = operator(&alone, unlink("bob", true)).await.unwrap();
    assert_eq!((local["unlinked"].as_bool(), local["revoked"].is_null()), (Some(true), true), "{local}");
    assert_eq!(revoked.lock().unwrap().len(), 1);
    assert_eq!(operator(&alone, unlink("bob", false)).await.unwrap()["unlinked"], false);
    let rows = operator(&alone, list(100)).await.unwrap();
    assert_eq!(rows["links"].as_array().unwrap().len(), 1, "{rows}");
    assert_eq!(rows["links"][0]["owner"], owner("carol"));
}
