use aip_auth::{AuthenticatorImpl, Config, JwksSource};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rand::thread_rng;
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::json;
use spike_v6_transport::auth::Authenticator;
use std::process::Command;

struct SchemaGuard(String);

impl Drop for SchemaGuard {
    fn drop(&mut self) {
        let _ = psql(&format!("DROP SCHEMA IF EXISTS {} CASCADE", self.0));
    }
}

fn psql(sql: &str) -> std::process::Output {
    Command::new("psql").args(["-X", "-q", "-d", aip_test_support::test_database_url!(), "-Atc", sql]).output().expect("test setup")
}

fn mapped_schema() -> SchemaGuard {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("test setup").as_nanos();
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let sequence = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let schema = format!("aip_durable_auth_{}_{}_{}", std::process::id(), stamp, sequence);
    let created = psql(&format!(
        "CREATE SCHEMA {schema}; CREATE TABLE {schema}.actor(id bigint PRIMARY KEY); INSERT INTO {schema}.actor VALUES(42), (43); CREATE TABLE {schema}.aip_principals(issuer text NOT NULL,subject text NOT NULL,actor_id bigint NOT NULL REFERENCES {schema}.actor(id),enabled boolean NOT NULL,min_iat bigint NOT NULL DEFAULT 0,PRIMARY KEY(issuer,subject)); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id,enabled) VALUES('https://issuer.example','user-1',42,true)"
    ));
    assert!(created.status.success(), "{}", String::from_utf8_lossy(&created.stderr));
    SchemaGuard(schema)
}

fn fixture() -> (tempfile::TempDir, Config, EncodingKey) {
    let dir = tempfile::tempdir().expect("test setup");
    let private = RsaPrivateKey::new(&mut thread_rng(), 2048).expect("test setup");
    let public = private.to_public_key();
    let jwks = json!({"keys":[{"kty":"RSA","kid":"current","alg":"RS256","use":"sig","n":URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]});
    let path = dir.path().join("jwks.json");
    std::fs::write(&path, jwks.to_string()).expect("test setup");
    let key = EncodingKey::from_rsa_der(private.to_pkcs1_der().expect("test setup").as_bytes());
    (
        dir,
        Config {
            issuer: "https://issuer.example".into(),
            audience: "aip-api".into(),
            jwks: JwksSource::File { path },
            provisioning: Default::default(),
        },
        key,
    )
}

#[tokio::test]
async fn durable_grant_survives_token_expiry_but_not_principal_revocation() {
    let schema = mapped_schema();
    let (_dir, config, key) = fixture();
    let auth = AuthenticatorImpl::new(config, aip_test_support::test_database_url!().into(), schema.0.clone()).await.expect("test setup");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("test setup").as_secs() as i64;
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some("current".into());
    let jwt = encode(&header, &json!({"iss":"https://issuer.example","aud":"aip-api","sub":"user-1","iat":now,"nbf":now,"exp":now+2}), &key)
        .expect("test setup");
    let grant = auth.session_for(&jwt).await.expect("test setup").durable.expect("product grant");
    assert_eq!(grant.actor_id, 42);
    assert_eq!(grant.issued_at, now);
    assert_eq!(grant.min_iat, 0);
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    assert!(auth.session_for(&jwt).await.is_err());
    assert!(auth.verify_durable(&grant).await.is_ok());

    let revoked = psql(&format!("UPDATE {}.aip_principals SET enabled=false,min_iat={} WHERE subject='user-1'", schema.0, now + 1));
    assert!(revoked.status.success());
    assert!(auth.verify_durable(&grant).await.is_err());
    let rebound = psql(&format!("UPDATE {}.aip_principals SET enabled=true WHERE subject='user-1'", schema.0));
    assert!(rebound.status.success());
    assert!(auth.verify_durable(&grant).await.is_err());
}

#[tokio::test]
async fn durable_grant_is_bound_to_subject_actor_and_revocation_floor() {
    let schema = mapped_schema();
    let (_dir, config, key) = fixture();
    let auth = AuthenticatorImpl::new(config, aip_test_support::test_database_url!().into(), schema.0.clone()).await.expect("test setup");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("test setup").as_secs() as i64;
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some("current".into());
    let jwt = encode(&header, &json!({"iss":"https://issuer.example","aud":"aip-api","sub":"user-1","iat":now,"nbf":now,"exp":now+60}), &key)
        .expect("test setup");
    let grant = auth.session_for(&jwt).await.expect("test setup").durable.expect("product grant");
    let mut forged = grant.clone();
    forged.subject = "someone-else".into();
    assert!(auth.verify_durable(&forged).await.is_err());
    forged = grant.clone();
    forged.actor_id = 43;
    assert!(auth.verify_durable(&forged).await.is_err());
    forged = grant.clone();
    forged.min_iat = 1;
    assert!(auth.verify_durable(&forged).await.is_err());
    forged = grant;
    forged.issued_at = -1;
    assert!(auth.verify_durable(&forged).await.is_err());
}

#[tokio::test]
async fn detached_scoped_read_session_lifecycle_uses_real_bound_source_and_never_extends_it() {
    use aip_auth::scoped_session::{ScopedSessions, SessionError};
    use std::{sync::Arc, time::Duration};

    let schema = mapped_schema();
    let (_dir, config, key) = fixture();
    let auth = Arc::new(
        AuthenticatorImpl::new(config, aip_test_support::test_database_url!().into(), schema.0.clone()).await.expect("test setup"),
    );
    let store = ScopedSessions::new(Arc::clone(&auth), &["readOwn", "readRecent"]).expect("explicit host policy");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("test setup").as_secs() as i64;
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some("current".into());
    let source = |subject: &str, expires_at: i64| {
        encode(&header, &json!({"iss":"https://issuer.example","aud":"aip-api","sub":subject,
            "iat":now,"nbf":now,"exp":expires_at}), &key).expect("test token")
    };
    let jwt = source("user-1", now + 90);
    let unbound = source("unbound", now + 90);
    assert_eq!(store.issue(&unbound, &["readOwn"], 30).await.unwrap_err(), SessionError::Denied);
    assert_eq!(store.issue("not-a-source-token", &["readOwn"], 30).await.unwrap_err(), SessionError::Denied);
    assert_eq!(store.issue(&jwt, &["writeAccount"], 30).await.unwrap_err(), SessionError::Denied);
    assert_eq!(store.issue(&jwt, &["readOwn"], 301).await.unwrap_err(), SessionError::InvalidPolicy);
    let session = store.issue(&jwt, &["readOwn"], 300).await.expect("accepted bound source");
    assert_eq!(session.expires_at, now + 90);
    let secret = session.secret.expose();
    assert!(!format!("{session:?}").contains(secret));
    assert_eq!(store.verify_read(secret, "readOwn").await.unwrap().actor_id(), 42);
    assert_eq!(store.verify_read(secret, "readRecent").await, Err(SessionError::Denied));
    assert_eq!(store.verify_read(secret, "writeAccount").await, Err(SessionError::Denied));
    assert_eq!(store.verify_read(&jwt, "readOwn").await, Err(SessionError::Denied));
    assert!(auth.session_for(secret).await.is_err(), "detached opaque token is not an existing JWT or durable grant");
    assert_eq!(store.issue(secret, &["readOwn"], 1).await.unwrap_err(), SessionError::Denied);

    let other = ScopedSessions::new(Arc::clone(&auth), &["readOwn"]).unwrap();
    assert_eq!(other.verify_read(secret, "readOwn").await, Err(SessionError::Denied), "a new process-local store has no previous session");
    let second = store.issue(&jwt, &["readRecent"], 30).await.unwrap();
    assert_eq!(store.verify_read(second.secret.expose(), "readRecent").await.unwrap().actor_id(), 42);
    store.revoke(secret).unwrap();
    store.revoke(secret).unwrap();
    assert_eq!(store.verify_read(secret, "readOwn").await, Err(SessionError::Denied));
    assert_eq!(store.verify_read(second.secret.expose(), "readRecent").await.unwrap().actor_id(), 42);

    // Actual DB changes must invalidate the original binding, not grant the
    // new principal to a previously issued local bearer.
    assert!(psql(&format!("UPDATE {}.aip_principals SET actor_id=43 WHERE subject='user-1'", schema.0)).status.success());
    assert_eq!(store.verify_read(second.secret.expose(), "readRecent").await, Err(SessionError::Denied));
    assert!(psql(&format!("UPDATE {}.aip_principals SET actor_id=42 WHERE subject='user-1'", schema.0)).status.success());
    assert_eq!(store.verify_read(second.secret.expose(), "readRecent").await, Err(SessionError::Denied), "observed changed binding permanently retires local session");
    let disabled_session = store.issue(&jwt, &["readRecent"], 30).await.unwrap();
    assert!(psql(&format!("UPDATE {}.aip_principals SET enabled=false WHERE subject='user-1'", schema.0)).status.success());
    assert_eq!(store.verify_read(disabled_session.secret.expose(), "readRecent").await, Err(SessionError::Denied));
    assert_eq!(store.issue(&jwt, &["readOwn"], 1).await.unwrap_err(), SessionError::Denied);
    assert!(psql(&format!("UPDATE {}.aip_principals SET enabled=true,min_iat={} WHERE subject='user-1'", schema.0, now+1)).status.success());
    assert_eq!(store.verify_read(second.secret.expose(), "readRecent").await, Err(SessionError::Denied));
    assert_eq!(store.issue(&jwt, &["readOwn"], 1).await.unwrap_err(), SessionError::Denied);

    // Fresh verified source, real expiry and bounded capacity.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let now2 = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let jwt2 = encode(&header, &json!({"iss":"https://issuer.example","aud":"aip-api","sub":"user-1",
        "iat":now2,"nbf":now2,"exp":now2+3}), &key).unwrap();
    let expiring = store.issue(&jwt2, &["readOwn"], 300).await.unwrap();
    assert_eq!(expiring.expires_at, now2 + 3);
    tokio::time::sleep(Duration::from_millis(3100)).await;
    assert_eq!(store.verify_read(expiring.secret.expose(), "readOwn").await, Err(SessionError::Denied));
    assert_eq!(store.issue(&jwt2, &["readOwn"], 10).await.unwrap_err(), SessionError::Denied);
    store.revoke(second.secret.expose()).unwrap();

    let now3 = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let jwt3 = encode(&header, &json!({"iss":"https://issuer.example","aud":"aip-api","sub":"user-1",
        "iat":now3,"nbf":now3,"exp":now3+90}), &key).unwrap();
    let mut admitted = Vec::new();
    for _ in 0..8 {
        admitted.push(store.issue(&jwt3, &["readOwn"], 60).await.unwrap());
    }
    assert_eq!(store.issue(&jwt3, &["readOwn"], 60).await.unwrap_err(), SessionError::Capacity);
    let retired = admitted.pop().unwrap();
    store.revoke(retired.secret.expose()).unwrap();
    let replacement = store.issue(&jwt3, &["readOwn"], 60).await.unwrap();
    assert_eq!(store.verify_read(replacement.secret.expose(), "readOwn").await.unwrap().actor_id(), 42);
    assert_eq!(store.verify_read(retired.secret.expose(), "readOwn").await, Err(SessionError::Denied));
}
