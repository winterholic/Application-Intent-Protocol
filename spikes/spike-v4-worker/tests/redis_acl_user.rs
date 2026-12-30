//! RT-12: the Redis driver with a restricted ACL user instead of the fixture's root user. The user may only touch keys under one
//! pattern and only the commands the driver needs, so the test proves (1) every driver command works with that least privilege,
//! (2) a namespace configured wider than the ACL fails closed as unavailable and writes nothing, (3) a user missing one command fails the
//! matching driver command as unavailable and never reports success, (4) the ACL is really restrictive (the raw user cannot flush).
//!
//! Run-owned Redis only. `AIP_TEST_REDIS_ACL_URL` is the restricted user, `AIP_TEST_REDIS_ADMIN_URL` the administrator that prepares and
//! checks it; both must be loopback. Ignored by default (needs the fixture of `.github/workflows/native-store-hardening.yml`).
use serde_json::json;
use spike_v4_worker::{CapabilityPrincipal, RedisCapability, RedisDriverCapability};
use std::{collections::HashSet, time::Duration};

fn url_of(name: &str) -> String {
    let value = std::env::var(name).unwrap_or_else(|_| panic!("{name} is required; see the file header"));
    assert_eq!(url::Url::parse(&value).expect("Redis URL").host_str(), Some("127.0.0.1"), "only a loopback Redis is used");
    value
}

fn principal(grants: &[&str]) -> CapabilityPrincipal {
    CapabilityPrincipal { actor_id: Some(1), actor_uuid: None, grants: grants.iter().map(|g| (*g).to_string()).collect::<HashSet<_>>() }
}

fn denied(error: &redis::RedisError) -> bool {
    error.code() == Some("NOPERM")
}

async fn exists(con: &mut redis::aio::MultiplexedConnection, key: &str) -> bool {
    redis::cmd("EXISTS").arg(key).query_async::<i64>(con).await.unwrap() == 1
}

#[tokio::test]
#[ignore = "needs the restricted-ACL Redis fixture"]
async fn a_restricted_acl_user_runs_every_driver_command_and_fails_closed_outside_its_pattern() {
    let (acl, admin) = (url_of("AIP_TEST_REDIS_ACL_URL"), url_of("AIP_TEST_REDIS_ADMIN_URL"));
    let mut root = redis::Client::open(admin.as_str()).unwrap().get_multiplexed_async_connection().await.unwrap();
    let mut raw = redis::Client::open(acl.as_str()).unwrap().get_multiplexed_async_connection().await.unwrap();
    // The fixture is only meaningful if the user really is restricted.
    let flush: Result<String, _> = redis::cmd("FLUSHALL").query_async(&mut raw).await;
    assert!(denied(&flush.unwrap_err()), "the ACL user must not be able to flush");
    let config: Result<Vec<String>, _> = redis::cmd("CONFIG").arg("GET").arg("save").query_async(&mut raw).await;
    assert!(denied(&config.unwrap_err()), "the ACL user must not read the server config");
    let outside: Result<String, _> = redis::cmd("SET").arg("other:raw").arg("x").query_async(&mut raw).await;
    assert!(denied(&outside.unwrap_err()), "the ACL user must not touch keys outside its pattern");

    let driver = RedisDriverCapability::connect(&acl, vec!["rtacl:".into(), "other:".into()], Duration::from_secs(2))
        .await
        .expect("readiness as the ACL user");
    let who = principal(&["redis.rtacl:*", "redis.other:*"]);
    for key in ["rtacl:str", "rtacl:nx", "rtacl:count", "rtacl:list", "rtacl:hash", "other:x"] {
        let _: i64 = redis::cmd("DEL").arg(key).query_async(&mut root).await.unwrap();
    }

    // (1) Every write and read command of the driver under least privilege, including the compensation pre-image and restore.
    driver.write(&who, "rtacl:str", &json!({"command":"set_ex","value":"v1","ttl_seconds":100,"compensate":true})).await.expect("set_ex");
    assert_eq!(driver.call(&who, "rtacl:str", &json!({"command":"get"})).await.unwrap()["value"], "v1");
    assert_eq!(driver.call(&who, "rtacl:str", &json!({"command":"exists"})).await.unwrap()["exists"], true);
    let replaced =
        driver.write(&who, "rtacl:str", &json!({"command":"set_ex","value":"v2","ttl_seconds":100,"compensate":true})).await.expect("replace");
    driver.compensate("rtacl:str", &replaced.compensation.expect("pre-image")).await.expect("restore");
    assert_eq!(driver.call(&who, "rtacl:str", &json!({"command":"get"})).await.unwrap()["value"], "v1");
    assert_eq!(driver.write(&who, "rtacl:nx", &json!({"command":"set_nx_ex","value":"1","ttl_seconds":50})).await.unwrap().value["set"], true);
    assert_eq!(driver.write(&who, "rtacl:nx", &json!({"command":"set_nx_ex","value":"1","ttl_seconds":50})).await.unwrap().value["set"], false);
    assert_eq!(driver.write(&who, "rtacl:count", &json!({"command":"incr_expire","ttl_seconds":60})).await.unwrap().value["value"], 1);
    for n in 0..4 {
        driver.write(&who, "rtacl:list", &json!({"command":"push_trim_expire","value":n.to_string(),"max_len":3,"ttl_seconds":60})).await.unwrap();
    }
    assert_eq!(driver.call(&who, "rtacl:list", &json!({"command":"lrange","start":0,"stop":-1})).await.unwrap()["values"], json!(["3", "2", "1"]));
    driver.write(&who, "rtacl:hash", &json!({"command":"replace_hash_ex","fields":{"a":"1"},"ttl_seconds":60})).await.unwrap();
    assert_eq!(driver.call(&who, "rtacl:hash", &json!({"command":"hgetall"})).await.unwrap()["value"], json!({"a":"1"}));
    assert_eq!(driver.write(&who, "rtacl:str", &json!({"command":"getdel"})).await.unwrap().value["value"], "v1");
    assert_eq!(driver.write(&who, "rtacl:nx", &json!({"command":"del"})).await.unwrap().value["deleted"], 1);

    // (2) A namespace wider than the ACL pattern: the server refuses, the driver reports unavailable, nothing is written or leaked.
    for input in [json!({"command":"set_ex","value":"leak","ttl_seconds":30}), json!({"command":"incr_expire","ttl_seconds":30})] {
        let denied = driver.write(&who, "other:x", &input).await;
        assert_eq!(denied.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "{input}");
        assert!(!exists(&mut root, "other:x").await, "a refused write must leave no key: {input}");
    }
    let read = driver.call(&who, "other:x", &json!({"command":"get"})).await;
    assert_eq!(read.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "a read outside the ACL is not an empty result");

    // (3) A user that lacks one command: that command fails as unavailable and the key is not written; the others still work.
    let _: String = redis::cmd("ACL").arg("SETUSER").arg("aipcap").arg("-set").query_async(&mut root).await.unwrap();
    let no_set = driver.write(&who, "rtacl:str", &json!({"command":"set_ex","value":"v3","ttl_seconds":30})).await;
    assert_eq!(no_set.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"), "a missing command permission is never success");
    assert!(!exists(&mut root, "rtacl:str").await);
    assert_eq!(driver.write(&who, "rtacl:count", &json!({"command":"incr_expire","ttl_seconds":60})).await.unwrap().value["value"], 2);
    let _: String = redis::cmd("ACL").arg("SETUSER").arg("aipcap").arg("+set").query_async(&mut root).await.unwrap();

    // A disabled user cannot start a session, so readiness refuses it; once re-enabled it connects again.
    let _: String = redis::cmd("ACL").arg("SETUSER").arg("aipcap").arg("off").query_async(&mut root).await.unwrap();
    let refused = RedisDriverCapability::connect(&acl, vec!["rtacl:".into()], Duration::from_millis(800)).await;
    assert_eq!(refused.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));
    let _: String = redis::cmd("ACL").arg("SETUSER").arg("aipcap").arg("on").query_async(&mut root).await.unwrap();
    RedisDriverCapability::connect(&acl, vec!["rtacl:".into()], Duration::from_millis(800)).await.expect("re-enabled user connects again");
    for key in ["rtacl:count", "rtacl:list", "rtacl:hash"] {
        let _: i64 = redis::cmd("DEL").arg(key).query_async(&mut root).await.unwrap();
    }
}

/// `rediss://` is a supported transport (RT-12, live proof in `redis_tls.rs`), but never a weaker one: the certificate check cannot be
/// switched off and an unreachable TLS address is unavailable, not retried in plaintext. These need no server.
#[tokio::test]
async fn a_rediss_uri_never_downgrades_to_plaintext_or_skips_verification() {
    let refused = RedisDriverCapability::connect("rediss://:pw@127.0.0.1:1/", vec!["rtacl:".into()], Duration::from_millis(500)).await;
    assert_eq!(refused.err().map(|e| e.code), Some("WIRE.ADAPTER_UNAVAILABLE"));
    let insecure = RedisDriverCapability::connect("rediss://:pw@127.0.0.1:1/#insecure", vec!["rtacl:".into()], Duration::from_millis(500)).await;
    assert_eq!(insecure.err().map(|e| e.code), Some("WIRE.BAD_CONFIG"), "#insecure would skip certificate verification");
    let stray_ca = RedisDriverCapability::connect_with_tls(
        "redis://:pw@127.0.0.1:1/",
        Some(b"-----BEGIN CERTIFICATE-----\n-----END CERTIFICATE-----\n"),
        vec!["rtacl:".into()],
        Duration::from_millis(500),
        8,
    )
    .await;
    assert_eq!(stray_ca.err().map(|e| e.code), Some("WIRE.BAD_CONFIG"), "a CA for a plaintext address is a configuration mistake, not ignored");
}
