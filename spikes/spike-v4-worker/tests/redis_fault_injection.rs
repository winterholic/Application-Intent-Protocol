//! RT-12: real Redis behind a loopback TCP proxy. A reply lost after the server applied a write must never be
//! reported as success, a driver must not resend a non-idempotent command on its own, a dead or silent endpoint
//! must fail inside the configured budget instead of returning empty data, and the same driver must recover once
//! the endpoint is back. The store is a run-owned Redis addressed by `AIP_TEST_REDIS_URL` (loopback only).
use serde_json::json;
use spike_v4_worker::{CapabilityPrincipal, RedisCapability, RedisDriverCapability};
use std::{
    collections::HashSet,
    net::SocketAddr,
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const PASS: u8 = 0;
/// The next server reply is read and discarded, then both sides are closed (applied, acknowledgement lost). One shot.
const DROP_NEXT_REPLY: u8 = 1;
/// New connections are closed immediately and existing ones are closed on the next byte (endpoint down).
const DOWN: u8 = 2;
/// Requests are swallowed and nothing is ever answered (a silent endpoint).
const BLACKHOLE: u8 = 3;

struct Proxy {
    address: SocketAddr,
    mode: Arc<AtomicU8>,
}

impl Proxy {
    async fn start(backend: SocketAddr) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let mode = Arc::new(AtomicU8::new(PASS));
        let accept_mode = mode.clone();
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                if accept_mode.load(Ordering::SeqCst) == DOWN {
                    drop(client);
                    continue;
                }
                let Ok(server) = TcpStream::connect(backend).await else { continue };
                tokio::spawn(relay(client, server, accept_mode.clone()));
            }
        });
        Self { address, mode }
    }

    fn set(&self, mode: u8) {
        self.mode.store(mode, Ordering::SeqCst);
    }
}

async fn relay(client: TcpStream, server: TcpStream, mode: Arc<AtomicU8>) {
    let (mut client_read, mut client_write) = client.into_split();
    let (mut server_read, mut server_write) = server.into_split();
    let upstream_mode = mode.clone();
    let upstream = tokio::spawn(async move {
        let mut buffer = vec![0u8; 16 * 1024];
        loop {
            let Ok(read) = client_read.read(&mut buffer).await else { break };
            if read == 0 {
                break;
            }
            match upstream_mode.load(Ordering::SeqCst) {
                DOWN => break,
                BLACKHOLE => continue,
                _ => {}
            }
            if server_write.write_all(&buffer[..read]).await.is_err() {
                break;
            }
        }
    });
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let Ok(read) = server_read.read(&mut buffer).await else { break };
        if read == 0 {
            break;
        }
        if mode.compare_exchange(DROP_NEXT_REPLY, PASS, Ordering::SeqCst, Ordering::SeqCst).is_ok() {
            break;
        }
        if mode.load(Ordering::SeqCst) == DOWN || client_write.write_all(&buffer[..read]).await.is_err() {
            break;
        }
    }
    upstream.abort();
    let _ = client_write.shutdown().await;
}

fn backend() -> (String, SocketAddr, String) {
    let value = std::env::var("AIP_TEST_REDIS_URL").expect("AIP_TEST_REDIS_URL is required for the run-owned Redis");
    let parsed = url::Url::parse(&value).expect("Redis URL");
    assert_eq!(parsed.host_str(), Some("127.0.0.1"), "fault tests only target a loopback Redis");
    let port = parsed.port().expect("Redis port");
    assert_eq!(port, 15442, "fault tests only target the dedicated fixture port");
    let password = parsed.password().unwrap_or_default().to_owned();
    (value, format!("127.0.0.1:{port}").parse().unwrap(), password)
}

fn via(proxy: &Proxy, password: &str) -> String {
    format!("redis://:{password}@{}", proxy.address)
}

fn principal() -> CapabilityPrincipal {
    CapabilityPrincipal { actor_id: Some(1), actor_uuid: None, grants: HashSet::from(["redis.rtfault:*".to_string()]) }
}

async fn direct(uri: &str) -> redis::aio::MultiplexedConnection {
    redis::Client::open(uri).unwrap().get_multiplexed_async_connection().await.unwrap()
}

/// A dropped reply also drops the connection. Wait until the driver has reconnected before arming the next fault,
/// otherwise the fault would swallow the reconnect handshake instead of a command reply.
async fn settle(driver: &RedisDriverCapability, who: &CapabilityPrincipal, key: &str) {
    for _ in 0..50 {
        if driver.call(who, key, &json!({"command":"exists"})).await.is_ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the driver did not reconnect");
}

async fn get(con: &mut redis::aio::MultiplexedConnection, key: &str) -> Option<String> {
    redis::cmd("GET").arg(key).query_async(con).await.unwrap()
}

#[tokio::test]
async fn lost_acknowledgement_is_unavailable_never_success_and_is_not_resent_by_the_driver() {
    let (uri, backend, password) = backend();
    let mut store = direct(&uri).await;
    let proxy = Proxy::start(backend).await;
    let driver = RedisDriverCapability::connect(&via(&proxy, &password), vec!["rtfault:".into()], Duration::from_secs(2)).await.unwrap();
    let who = principal();
    let counter = "rtfault:lost-ack:counter";
    let flag = "rtfault:lost-ack:flag";
    let value = "rtfault:lost-ack:value";
    let _: () = redis::cmd("DEL").arg(&[counter, flag, value]).query_async(&mut store).await.unwrap();

    // The counter increment reaches Redis, but its reply is lost. A driver that retried on reconnect would count twice.
    driver.write(&who, counter, &json!({"command":"incr_expire","ttl_seconds":60})).await.expect("baseline increment");
    proxy.set(DROP_NEXT_REPLY);
    let lost = driver.write(&who, counter, &json!({"command":"incr_expire","ttl_seconds":60})).await;
    assert_eq!(lost.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "a lost reply is an unknown outcome, not success");
    let applied: i64 = redis::cmd("GET").arg(counter).query_async::<String>(&mut store).await.unwrap().parse().unwrap();
    assert_eq!(applied, 2, "the write was applied exactly once; the driver did not resend the increment on its own");

    settle(&driver, &who, counter).await;
    // SET NX: the first (lost) attempt created the key, so a blind retry reports `set:false`. The caller cannot
    // tell "someone else won" from "my own earlier attempt won"; only a convergent command may be repeated.
    proxy.set(DROP_NEXT_REPLY);
    let lost = driver.write(&who, flag, &json!({"command":"set_nx_ex","value":"mine","ttl_seconds":60,"compensate":true})).await;
    assert_eq!(lost.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));
    assert_eq!(get(&mut store, flag).await.as_deref(), Some("mine"), "the lost-reply write is present in the store");
    let retry = driver.write(&who, flag, &json!({"command":"set_nx_ex","value":"mine","ttl_seconds":60})).await.unwrap();
    assert_eq!(retry.value["set"], false, "the blind retry cannot claim the key it already holds");

    settle(&driver, &who, counter).await;
    // A convergent command (set_ex) can be repeated safely after the same loss and ends in the intended state.
    proxy.set(DROP_NEXT_REPLY);
    assert!(driver.write(&who, value, &json!({"command":"set_ex","value":"v1","ttl_seconds":60})).await.is_err());
    driver.write(&who, value, &json!({"command":"set_ex","value":"v1","ttl_seconds":60})).await.expect("convergent repeat");
    assert_eq!(get(&mut store, value).await.as_deref(), Some("v1"));

    settle(&driver, &who, counter).await;
    // Reads lose their reply the same way and report failure instead of an empty value.
    proxy.set(DROP_NEXT_REPLY);
    let read = driver.call(&who, value, &json!({"command":"get"})).await;
    assert_eq!(read.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));
    assert_eq!(driver.call(&who, value, &json!({"command":"get"})).await.unwrap()["value"], "v1", "the driver reconnected on its own");

    let _: () = redis::cmd("DEL").arg(&[counter, flag, value]).query_async(&mut store).await.unwrap();
}

#[tokio::test]
async fn down_and_silent_endpoints_fail_within_the_budget_and_recover() {
    let (uri, backend, password) = backend();
    let mut store = direct(&uri).await;
    let proxy = Proxy::start(backend).await;
    let budget = Duration::from_millis(600);
    let driver = RedisDriverCapability::connect(&via(&proxy, &password), vec!["rtfault:".into()], budget).await.unwrap();
    let who = principal();
    let key = "rtfault:outage:key";
    let _: () = redis::cmd("DEL").arg(key).query_async(&mut store).await.unwrap();
    driver.write(&who, key, &json!({"command":"set_ex","value":"before","ttl_seconds":60})).await.unwrap();

    // Endpoint down: reads and writes fail as unavailable, and nothing is written.
    proxy.set(DOWN);
    let started = Instant::now();
    assert_eq!(driver.call(&who, key, &json!({"command":"get"})).await.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));
    assert_eq!(
        driver.write(&who, key, &json!({"command":"set_ex","value":"during-outage","ttl_seconds":60})).await.err().map(|e| e.code),
        Some("WIRE.ADAPTER_UNAVAILABLE")
    );
    assert!(started.elapsed() < budget * 4, "two failed calls stayed bounded: {:?}", started.elapsed());
    assert_eq!(get(&mut store, key).await.as_deref(), Some("before"), "an outage write left the store untouched");

    // Silent endpoint: the call ends at its budget instead of hanging.
    proxy.set(BLACKHOLE);
    let started = Instant::now();
    let silent = driver.call(&who, key, &json!({"command":"get"})).await;
    let waited = started.elapsed();
    assert_eq!(silent.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));
    assert!(waited < budget * 3, "a silent endpoint must not outlive the budget by much: {waited:?}");

    // The endpoint returns: the same driver serves again without being rebuilt.
    proxy.set(PASS);
    let mut recovered = false;
    for _ in 0..40 {
        if driver.call(&who, key, &json!({"command":"get"})).await.is_ok() {
            recovered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(recovered, "the connection manager reconnected after the outage");
    driver.write(&who, key, &json!({"command":"set_ex","value":"after","ttl_seconds":60})).await.unwrap();
    assert_eq!(driver.call(&who, key, &json!({"command":"get"})).await.unwrap()["value"], "after");

    // Starting against a down endpoint is refused at readiness rather than returning an unusable driver.
    proxy.set(DOWN);
    let refused = RedisDriverCapability::connect(&via(&proxy, &password), vec!["rtfault:".into()], budget).await;
    assert_eq!(refused.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));

    let _: () = redis::cmd("DEL").arg(key).query_async(&mut store).await.unwrap();
}

#[tokio::test]
async fn wrong_password_and_foreign_prefix_never_reach_data() {
    let (uri, backend, password) = backend();
    let mut store = direct(&uri).await;
    let proxy = Proxy::start(backend).await;
    let refused =
        RedisDriverCapability::connect(&format!("redis://:not-the-password@{}", proxy.address), vec!["rtfault:".into()], Duration::from_millis(600))
            .await;
    assert_eq!(refused.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "bad credentials are an unavailable adapter, not an empty store");

    // A key outside the configured prefix is refused before any command is sent, even when the principal grant names it.
    let driver = RedisDriverCapability::connect(&via(&proxy, &password), vec!["rtfault:".into()], Duration::from_secs(2)).await.unwrap();
    let outsider = "rtfault-other:secret";
    let _: () = redis::cmd("SET").arg(outsider).arg("hidden").arg("EX").arg(60).query_async(&mut store).await.unwrap();
    let broad = CapabilityPrincipal { actor_id: Some(1), actor_uuid: None, grants: HashSet::from(["redis.rtfault-other:*".to_string()]) };
    assert_eq!(driver.call(&broad, outsider, &json!({"command":"get"})).await.err().map(|e| e.code), Some("WIRE.CAPABILITY_DENIED"));
    assert_eq!(driver.write(&broad, outsider, &json!({"command":"del"})).await.err().map(|e| e.code), Some("WIRE.CAPABILITY_DENIED"));
    assert_eq!(get(&mut store, outsider).await.as_deref(), Some("hidden"));
    let _: () = redis::cmd("DEL").arg(outsider).query_async(&mut store).await.unwrap();
}
