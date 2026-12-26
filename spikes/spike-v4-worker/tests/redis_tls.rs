//! RT-12: the Redis driver over TLS. Against a real Redis that only listens on TLS (certificate valid for the DNS name `localhost`
//! and signed by a throwaway CA, see `tests/fixtures/redis-tls/make-certs.sh`) the driver must (1) connect and serve reads when it
//! trusts that CA, and (2) refuse every weaker setup: an unrelated CA, no CA (platform store), a host name the certificate does not
//! cover, and a plaintext `redis://` to the TLS port. Nothing falls back to plaintext or to an unverified connection.
//!
//! Run-owned Redis only. `AIP_TEST_REDIS_TLS_PORT` is the loopback TLS port, `AIP_TEST_REDIS_TLS_DIR` the directory that holds
//! `ca.crt` and `other.crt`, and the password is `fixture-tls-only`. Ignored by default (fixture of
//! `.github/workflows/native-store-hardening.yml`).
use serde_json::json;
use spike_v4_worker::{CapabilityPrincipal, RedisCapability, RedisDriverCapability};
use std::{collections::HashSet, path::PathBuf, time::Duration};

const PASSWORD: &str = "fixture-tls-only";

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("{name} is required; see the file header"))
}

fn pem(name: &str) -> Vec<u8> {
    std::fs::read(PathBuf::from(env("AIP_TEST_REDIS_TLS_DIR")).join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
}

fn uri(host: &str, scheme: &str) -> String {
    format!("{scheme}://:{PASSWORD}@{host}:{}/", env("AIP_TEST_REDIS_TLS_PORT"))
}

async fn connect(uri: &str, ca: Option<Vec<u8>>) -> Result<RedisDriverCapability, spike_v2_read::plan::Reject> {
    RedisDriverCapability::connect_with_tls(uri, ca.as_deref(), vec!["rttls:".into()], Duration::from_secs(3), 8).await
}

#[tokio::test]
#[ignore = "needs the TLS-only Redis fixture"]
async fn a_trusted_ca_connects_and_every_weaker_setup_is_refused() {
    let good = uri("localhost", "rediss");
    let ca = pem("ca.crt");

    // Seed one key with a verified client of the test's own, so the driver read proves the encrypted channel carries real data.
    let info: redis::ConnectionInfo = redis::IntoConnectionInfo::into_connection_info(good.as_str()).unwrap();
    let seed = redis::Client::build_with_tls(info, redis::TlsCertificates { client_tls: None, root_cert: Some(ca.clone()) }).unwrap();
    let mut con = seed.get_multiplexed_async_connection().await.expect("the test's own verified connection");
    let _: () = redis::cmd("SET").arg("rttls:key").arg("tls-value").query_async(&mut con).await.unwrap();

    let driver = connect(&good, Some(ca.clone())).await.expect("a trusted private CA connects");
    let who = CapabilityPrincipal { actor_id: Some(1), actor_uuid: None, grants: HashSet::from(["redis.rttls:*".to_string()]) };
    assert_eq!(driver.call(&who, "rttls:key", &json!({"command":"get"})).await.unwrap()["value"], "tls-value");

    // An unrelated CA: the handshake must fail, not be skipped.
    let wrong = connect(&good, Some(pem("other.crt"))).await;
    assert_eq!(wrong.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "an untrusted CA must be refused");
    // No CA at all: the platform trust store does not know the throwaway CA, so the certificate is untrusted.
    let none = connect(&good, None).await;
    assert_eq!(none.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "a CA outside the trust store must be refused");
    // The right CA but a name the certificate does not cover (it has no IP address entry).
    let by_ip = connect(&uri("127.0.0.1", "rediss"), Some(ca.clone())).await;
    assert_eq!(by_ip.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "a host name outside the certificate must be refused");
    // A plaintext address to the TLS-only port never connects, and there is no silent retry over TLS either.
    let plain = connect(&uri("localhost", "redis"), None).await;
    assert_eq!(plain.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "plaintext to a TLS port must fail");
    // Garbage in the CA file is not silently ignored (which would fall back to the platform store).
    let garbage = connect(&good, Some(b"not a certificate".to_vec())).await;
    assert!(garbage.is_err(), "an unreadable CA must be refused");
    // The refusals above did not damage the first driver.
    assert_eq!(driver.call(&who, "rttls:key", &json!({"command":"exists"})).await.unwrap()["exists"], true);
}
