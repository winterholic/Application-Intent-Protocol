//! SEC-10 against a real Vault-compatible server (HashiCorp Vault dev mode or OpenBao). The service reads named secrets from the
//! provider, fails closed when it cannot, refuses to fall back to the environment, picks up a rotated value on the next start and
//! never prints a secret, a path, a key or the provider token.
//!
//! Needs `AIP_TEST_VAULT_ADDR` (e.g. `http://127.0.0.1:8200`) and `AIP_TEST_VAULT_TOKEN`; run with `--ignored`.
use aip_execution::secret_provider::VaultConfig;
use aip_service::{Command, SecretsCommand};
use serde_json::{Value, json};
use std::{net::SocketAddr, sync::Arc};
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
};

const DB: &str = aip_test_support::test_database_url!();
const TOKEN_ENV: &str = "AIP_SECGAP_VAULT_TOKEN";
const DB_NAME: &str = "AIP_SECGAP_DB_URL";

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn vault_addr() -> String {
    std::env::var("AIP_TEST_VAULT_ADDR").expect("AIP_TEST_VAULT_ADDR names the local Vault-compatible server")
}

fn root_token() -> String {
    std::env::var("AIP_TEST_VAULT_TOKEN").expect("AIP_TEST_VAULT_TOKEN is the dev server's root token")
}

fn vault(addr: &str) -> VaultConfig {
    VaultConfig { addr: addr.into(), mount: "secret".into(), namespace: None, timeout_ms: 800, ca_file: None }
}

struct Cleanup(String, std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for schema in [self.0.clone(), aip_execution::infrastructure_schema(&self.0).unwrap()] {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        }
        let _ = std::fs::remove_dir_all(&self.1);
    }
}

/// A TCP forwarder in front of the provider that the test can take down and bring back on the same port.
struct Proxy {
    addr: SocketAddr,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
}
impl Proxy {
    async fn start(upstream: SocketAddr, port: Option<u16>, black_hole: bool) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port.unwrap_or(0))).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, mut stopped) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut stopped => return,
                    accepted = listener.accept() => {
                        let Ok((mut client, _)) = accepted else { return };
                        if black_hole {
                            // Accepts and never answers: a hung provider.
                            tokio::spawn(async move { tokio::time::sleep(std::time::Duration::from_secs(30)).await; drop(client) });
                            continue;
                        }
                        tokio::spawn(async move {
                            if let Ok(mut server) = TcpStream::connect(upstream).await {
                                let _ = tokio::io::copy_bidirectional(&mut client, &mut server).await;
                            }
                            let _ = client.shutdown().await;
                        });
                    }
                }
            }
        });
        Self { addr, stop: Some(stop) }
    }
    fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
    async fn stop(mut self) -> u16 {
        let port = self.addr.port();
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        port
    }
}

struct Env {
    schema: String,
    dir: std::path::PathBuf,
    definition: std::path::PathBuf,
    _cleanup: Cleanup,
}

fn env() -> Env {
    let schema = format!("aip_secgap_vault_{}", std::process::id());
    let dir = std::env::temp_dir().join(&schema);
    std::fs::create_dir_all(&dir).unwrap();
    let definition = dir.join("tenancy.aip");
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tenancy.aip"), &definition).unwrap();
    // SAFETY: this test binary's tests are serialised by SERIAL and nothing else reads these variables concurrently.
    unsafe { std::env::set_var(TOKEN_ENV, root_token()) };
    Env { _cleanup: Cleanup(schema.clone(), dir.clone()), schema, dir, definition }
}

fn config(env: &Env, addr: &str, map: Value, extra: Value) -> std::path::PathBuf {
    let mut config = json!({
        "schema": env.schema,
        "database_url_env": DB_NAME,
        "auth": {"issuer": "test", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}},
        "secrets": {"provider": {"kind": "vault", "addr": addr, "token_env": TOKEN_ENV, "timeout_ms": 800}, "map": map}
    });
    for (key, value) in extra.as_object().cloned().unwrap_or_default() {
        config[key] = value;
    }
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let path = env.dir.join(format!("service-{}.json", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    std::fs::write(&path, config.to_string()).unwrap();
    path
}

fn mapped() -> Value {
    json!({DB_NAME: {"path": "aip/secgap/database", "key": "url"}})
}

async fn put(path: &str, fields: Value) -> u64 {
    vault(&vault_addr()).put(&root_token(), path, &fields).await.expect("seed the provider")
}

fn serialized(value: &Value) -> String {
    value.to_string()
}

#[tokio::test]
#[ignore = "needs a Vault-compatible server: AIP_TEST_VAULT_ADDR and AIP_TEST_VAULT_TOKEN"]
async fn the_database_url_comes_from_the_provider_rotates_with_a_restart_and_is_never_printed() {
    let _serial = SERIAL.lock().await;
    let env = env();
    let secret_value = DB.to_string();
    // The environment holds a different, unusable value under the same name: the provider must win for a mapped name.
    // SAFETY: serialised, see `env`.
    unsafe { std::env::set_var(DB_NAME, "host=127.0.0.1 port=1 dbname=wrong user=wrong") };
    let bad = "host=127.0.0.1 port=1 dbname=rotated_away user=nobody".to_string();
    let v1 = put("aip/secgap/database", json!({"url": bad})).await;
    let service = config(&env, &vault_addr(), mapped(), json!({}));
    let run = |command: Command| aip_service::run(command);

    let check = run(Command::Secrets { config: service.clone(), command: SecretsCommand::Check }).await.unwrap();
    assert_eq!(check["secrets"][DB_NAME]["version"], v1, "{check}");
    // Old value in the provider: the database cannot be reached, and the failure does not echo the value.
    let before = run(Command::Init { file: env.definition.clone(), config: service.clone() }).await.unwrap_err();
    assert!(!serialized(&before).contains("rotated_away") && !serialized(&before).contains("nobody"), "{before}");

    // Rotation: a new version in the provider, picked up by the next start (a new command run), with no config change.
    let v2 = put("aip/secgap/database", json!({"url": secret_value})).await;
    assert_eq!(v2, v1 + 1);
    let check = run(Command::Secrets { config: service.clone(), command: SecretsCommand::Check }).await.unwrap();
    assert_eq!(check["secrets"][DB_NAME]["version"], v2, "{check}");
    let init = run(Command::Init { file: env.definition.clone(), config: service.clone() }).await.unwrap();
    assert_eq!(init["ok"], true, "{init}");
    for output in [&check, &init] {
        let text = serialized(output);
        for forbidden in [DB, "aip/secgap/database", "secgap-dev", TOKEN_ENV, &root_token()] {
            assert!(!text.contains(forbidden), "output leaked `{forbidden}`: {text}");
        }
    }

    // The value lives in this process's memory only: it was never written into the environment a child (or a worker) inherits.
    // The environment still holds the unusable value the test put there, not the provider's.
    assert_eq!(std::env::var(DB_NAME).unwrap(), "host=127.0.0.1 port=1 dbname=wrong user=wrong");

    // Rotating back withdraws the working value: nothing of the previous resolution survives into the next run.
    put("aip/secgap/database", json!({"url": "host=127.0.0.1 port=1 dbname=withdrawn user=nobody"})).await;
    let after = run(Command::Provision { config: service.clone() }).await.unwrap_err();
    assert!(!serialized(&after).contains("withdrawn"), "{after}");
    assert_ne!(after["code"], "SECRET_PROVIDER_UNAVAILABLE", "the provider answered; the database is what is unreachable: {after}");

    // SAFETY: serialised, see `env`.
    unsafe { std::env::remove_var(DB_NAME) };
}

#[tokio::test]
#[ignore = "needs a Vault-compatible server: AIP_TEST_VAULT_ADDR and AIP_TEST_VAULT_TOKEN"]
async fn an_unavailable_provider_stops_the_command_without_falling_back_to_the_environment_and_recovery_is_automatic() {
    let _serial = SERIAL.lock().await;
    let env = env();
    let upstream: SocketAddr = vault_addr().trim_start_matches("http://").parse().unwrap();
    put("aip/secgap/database", json!({"url": DB})).await;
    // The environment holds the right URL under the mapped name; an outage must not make the service use it.
    // SAFETY: serialised, see `env`.
    unsafe { std::env::set_var(DB_NAME, DB) };
    let proxy = Proxy::start(upstream, None, false).await;
    let service = config(&env, &proxy.url(), mapped(), json!({}));
    let init = |env: &Env, service: &std::path::PathBuf| aip_service::run(Command::Init { file: env.definition.clone(), config: service.clone() });
    let schema_exists = || async {
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        db.query_one("SELECT to_regnamespace($1) IS NOT NULL", &[&env.schema]).await.unwrap().get::<_, bool>(0)
    };

    // Up: a check works.
    assert_eq!(aip_service::run(Command::Secrets { config: service.clone(), command: SecretsCommand::Check }).await.unwrap()["ok"], true);
    // Down: refused with the stable code, the database untouched even though the environment could have served it.
    let port = proxy.stop().await;
    let down = init(&env, &service).await.unwrap_err();
    assert_eq!(down["code"], "SECRET_PROVIDER_UNAVAILABLE", "{down}");
    assert!(!schema_exists().await, "no database work may happen on the strength of the environment value");
    // A hung provider is bounded by the timeout, not by the caller's patience.
    let hung = Proxy::start(upstream, None, true).await;
    let slow = config(&env, &hung.url(), mapped(), json!({}));
    let started = std::time::Instant::now();
    let timed_out = init(&env, &slow).await.unwrap_err();
    assert_eq!(timed_out["code"], "SECRET_PROVIDER_UNAVAILABLE", "{timed_out}");
    assert!(started.elapsed() < std::time::Duration::from_secs(5), "bounded by timeout_ms, took {:?}", started.elapsed());
    hung.stop().await;
    // Back up on the same address: the next run recovers with no other action.
    let proxy = Proxy::start(upstream, Some(port), false).await;
    let recovered = init(&env, &service).await.unwrap();
    assert_eq!(recovered["ok"], true, "{recovered}");
    assert!(schema_exists().await);
    proxy.stop().await;
    // SAFETY: serialised, see `env`.
    unsafe { std::env::remove_var(DB_NAME) };
}

#[tokio::test]
#[ignore = "needs a Vault-compatible server: AIP_TEST_VAULT_ADDR and AIP_TEST_VAULT_TOKEN"]
async fn denied_missing_and_malformed_secrets_have_their_own_codes_and_leave_nothing_resolved() {
    let _serial = SERIAL.lock().await;
    let env = env();
    put("aip/secgap/database", json!({"url": DB, "empty": "", "number": 5})).await;
    let check = |config: &std::path::PathBuf| aip_service::run(Command::Secrets { config: config.clone(), command: SecretsCommand::Check });
    let assert_refused = |reply: &Value, code: &str| {
        assert_eq!(reply["code"], code, "{reply}");
        let text = serialized(reply);
        for forbidden in [DB, "aip/secgap", &root_token(), "wrong-token"] {
            assert!(!text.contains(forbidden), "`{forbidden}` leaked into {text}");
        }
    };

    // A token the provider rejects.
    // SAFETY: serialised, see `env`.
    unsafe { std::env::set_var(TOKEN_ENV, "wrong-token-for-the-test") };
    let denied = check(&config(&env, &vault_addr(), mapped(), json!({}))).await.unwrap_err();
    assert_refused(&denied, "SECRET_PROVIDER_DENIED");
    // No token at all.
    unsafe { std::env::remove_var(TOKEN_ENV) };
    let missing = check(&config(&env, &vault_addr(), mapped(), json!({}))).await.unwrap_err();
    assert_refused(&missing, "SECRET_TOKEN_MISSING");
    // A token file works as well as the environment.
    let token_file = env.dir.join("token");
    std::fs::write(&token_file, format!("{}\n", root_token())).unwrap();
    let mut by_file = config(&env, &vault_addr(), mapped(), json!({}));
    let mut document: Value = serde_json::from_str(&std::fs::read_to_string(&by_file).unwrap()).unwrap();
    document["secrets"]["provider"].as_object_mut().unwrap().remove("token_env");
    document["secrets"]["provider"]["token_file"] = json!(token_file);
    by_file = env.dir.join("by-file.json");
    std::fs::write(&by_file, document.to_string()).unwrap();
    assert_eq!(check(&by_file).await.unwrap()["ok"], true);

    // SAFETY: serialised, see `env`.
    unsafe { std::env::set_var(TOKEN_ENV, root_token()) };
    for (map, code) in [
        (json!({DB_NAME: {"path": "aip/secgap/absent", "key": "url"}}), "SECRET_NOT_FOUND"),
        (json!({DB_NAME: {"path": "aip/secgap/database", "key": "absent"}}), "SECRET_NOT_FOUND"),
        (json!({DB_NAME: {"path": "aip/secgap/database", "key": "empty"}}), "SECRET_INVALID"),
        (json!({DB_NAME: {"path": "aip/secgap/database", "key": "number"}}), "SECRET_INVALID"),
        // One good name next to a failing one still refuses the whole set.
        (
            json!({DB_NAME: {"path": "aip/secgap/database", "key": "url"}, "AIP_SECGAP_OTHER": {"path": "aip/secgap/absent", "key": "x"}}),
            "SECRET_NOT_FOUND",
        ),
    ] {
        let reply = check(&config(&env, &vault_addr(), map, json!({}))).await.unwrap_err();
        assert_refused(&reply, code);
    }
    // Configuration mistakes are refused before any request.
    for (map, why) in [
        (json!({"lower": {"path": "a/b", "key": "k"}}), "name must be an environment variable name"),
        (json!({TOKEN_ENV: {"path": "a/b", "key": "k"}}), "the bootstrap token cannot be a mapped secret"),
        (json!({DB_NAME: {"path": "../sys/seal-status", "key": "k"}}), "path escaping the mount"),
        (json!({}), "an empty map"),
    ] {
        let reply = check(&config(&env, &vault_addr(), map, json!({}))).await.unwrap_err();
        assert!(["BAD_CONFIG", "SECRET_INVALID"].contains(&reply["code"].as_str().unwrap()), "{why}: {reply}");
    }
    let plain_remote = check(&config(&env, "http://vault.example.com:8200", mapped(), json!({}))).await.unwrap_err();
    assert_eq!(plain_remote["code"], "BAD_CONFIG", "a non-loopback provider must use https: {plain_remote}");
}
