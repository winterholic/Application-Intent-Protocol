//! `auth.issuers` (AUTH-05, D-1): several providers in one verifier. Token verification only, with locally generated keys and file key
//! sets; the principal half (same `sub` under two issuers is two principals) is proven over PostgreSQL by `idp_multi_issuer_http`.
use aip_auth::{
    AuthError, AuthenticatorImpl, Config, JwksSource,
    multi::{Audience, IssuerConfig},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rand::thread_rng;
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

const PRIMARY: &str = "https://primary.example";
const STAFF: &str = "https://staff.example/realm";
const PARTNER: &str = "https://partner.example";

struct Provider {
    key: EncodingKey,
    path: PathBuf,
}

fn provider(dir: &Path, file: &str, kid: &str) -> Provider {
    let private = RsaPrivateKey::new(&mut thread_rng(), 2048).expect("test setup");
    let public = private.to_public_key();
    let jwks = json!({"keys":[{"kty":"RSA","kid":kid,"alg":"RS256","use":"sig","n":URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),"e":URL_SAFE_NO_PAD.encode(public.e().to_bytes_be())}]});
    let path = dir.join(file);
    std::fs::write(&path, jwks.to_string()).expect("test setup");
    Provider { key: EncodingKey::from_rsa_der(private.to_pkcs1_der().expect("test setup").as_bytes()), path }
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("clock").as_secs()
}

fn sign(key: &EncodingKey, kid: &str, claims: Value) -> String {
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some(kid.into());
    encode(&header, &claims, key).expect("test setup")
}

fn claims(iss: &str, aud: &str, sub: &str) -> Value {
    let at = now();
    json!({"iss": iss, "aud": aud, "sub": sub, "iat": at, "nbf": at, "exp": at + 300})
}

fn entry(name: &str, issuer: &str, audience: Audience, path: &Path, skew: u32) -> IssuerConfig {
    IssuerConfig { name: name.into(), issuer: issuer.into(), audience, jwks: JwksSource::File { path: path.to_owned() }, clock_skew_secs: skew }
}

struct Fixture {
    _dir: tempfile::TempDir,
    primary: Provider,
    staff: Provider,
    partner: Provider,
    auth: AuthenticatorImpl,
}

/// Three providers whose key sets all use the kid `k1`: a token's `iss` must pick the key set, not the kid.
async fn fixture(staff_skew: u32) -> Fixture {
    let dir = tempfile::tempdir().expect("test setup");
    let primary = provider(dir.path(), "primary.json", "k1");
    let staff = provider(dir.path(), "staff.json", "k1");
    let partner = provider(dir.path(), "partner.json", "k1");
    let config = Config {
        issuer: PRIMARY.into(),
        audience: "primary-api".into(),
        jwks: JwksSource::File { path: primary.path.clone() },
        provisioning: Default::default(),
        issuers: vec![
            entry("staff", STAFF, Audience::Many(vec!["staff-api".into(), "staff-mobile".into()]), &staff.path, staff_skew),
            entry("partner", PARTNER, Audience::One("partner-api".into()), &partner.path, 0),
        ],
        route_policies: Vec::new(),
    };
    let auth = AuthenticatorImpl::new(config, "host=unused".into(), "aip_example".into()).await.expect("verifier");
    Fixture { _dir: dir, primary, staff, partner, auth }
}

fn cause(error: AuthError) -> &'static str {
    match error {
        AuthError::Rejected(cause) => cause,
        AuthError::Expired => "expired",
        AuthError::Unavailable => "unavailable",
        AuthError::Invalid => "invalid",
    }
}

#[tokio::test]
async fn a_token_is_verified_by_the_issuer_it_names_and_only_with_that_issuers_keys() {
    let f = fixture(0).await;
    let verified = |token: String| {
        let auth = &f.auth;
        async move { auth.verify_token(&token).await }
    };
    // Every provider's own token verifies, although all three key sets hold a key with the kid `k1`.
    let mine = verified(sign(&f.primary.key, "k1", claims(PRIMARY, "primary-api", "alice"))).await.expect("primary");
    assert_eq!((mine.issuer.as_str(), mine.subject.as_str()), (PRIMARY, "alice"));
    let staff = verified(sign(&f.staff.key, "k1", claims(STAFF, "staff-api", "alice"))).await.expect("staff");
    assert_eq!((staff.issuer.as_str(), staff.subject.as_str()), (STAFF, "alice"));
    let mobile = verified(sign(&f.staff.key, "k1", claims(STAFF, "staff-mobile", "alice"))).await.expect("a second audience of the same issuer");
    assert_eq!(mobile.issuer, STAFF);
    let partner = verified(sign(&f.partner.key, "k1", claims(PARTNER, "partner-api", "alice"))).await.expect("partner");
    assert_eq!(partner.issuer, PARTNER);
    // The same `sub` under three issuers is three distinct identities: the principal key is the pair.
    let pairs = [(&mine.issuer, &mine.subject), (&staff.issuer, &staff.subject), (&partner.issuer, &partner.subject)];
    assert_eq!(pairs.iter().collect::<std::collections::HashSet<_>>().len(), 3);

    // A key of another provider never verifies a token that names this issuer, even under the same kid.
    assert_eq!(
        cause(verified(sign(&f.partner.key, "k1", claims(STAFF, "staff-api", "alice"))).await.expect_err("foreign key")),
        "auth.bad_signature"
    );
    assert_eq!(
        cause(verified(sign(&f.staff.key, "k1", claims(PARTNER, "partner-api", "alice"))).await.expect_err("foreign key")),
        "auth.bad_signature"
    );
    assert_eq!(
        cause(verified(sign(&f.primary.key, "k1", claims(STAFF, "staff-api", "alice"))).await.expect_err("foreign key")),
        "auth.bad_signature"
    );
    // Right key, but `iss` claims another issuer: the chosen issuer's key set refuses it.
    assert_eq!(cause(verified(sign(&f.staff.key, "k1", claims(PARTNER, "partner-api", "alice"))).await.expect_err("mixed")), "auth.bad_signature");
    // The audience is the issuer's own: another issuer's audience does not carry over, for any issuer.
    assert_eq!(
        cause(verified(sign(&f.staff.key, "k1", claims(STAFF, "partner-api", "alice"))).await.expect_err("audience")),
        "auth.audience_mismatch"
    );
    assert_eq!(
        cause(verified(sign(&f.partner.key, "k1", claims(PARTNER, "staff-api", "alice"))).await.expect_err("audience")),
        "auth.audience_mismatch"
    );
    assert_eq!(
        cause(verified(sign(&f.primary.key, "k1", claims(PRIMARY, "staff-api", "alice"))).await.expect_err("audience")),
        "auth.audience_mismatch"
    );
    // A kid the named issuer does not have is unknown there, whatever other key sets hold.
    assert_eq!(cause(verified(sign(&f.staff.key, "other", claims(STAFF, "staff-api", "alice"))).await.expect_err("kid")), "auth.unknown_kid");
}

#[tokio::test]
async fn an_unknown_issuer_is_refused_the_way_a_single_issuer_service_refuses_it() {
    let f = fixture(0).await;
    // Neither a configured issuer nor a token whose payload is not even JSON gets a new cause: both fall to `auth.*` causes of today.
    let unknown = sign(&f.staff.key, "k1", claims("https://nobody.example", "staff-api", "alice"));
    assert_eq!(cause(f.auth.verify_token(&unknown).await.expect_err("unknown issuer")), "auth.bad_signature");
    let unknown_kid = sign(&f.staff.key, "staff-only", claims("https://nobody.example", "staff-api", "alice"));
    assert_eq!(cause(f.auth.verify_token(&unknown_kid).await.expect_err("unknown issuer and kid")), "auth.unknown_kid");
    let no_issuer = {
        let at = now();
        sign(&f.primary.key, "k1", json!({"aud": "primary-api", "sub": "alice", "iat": at, "nbf": at, "exp": at + 300}))
    };
    assert_eq!(cause(f.auth.verify_token(&no_issuer).await.expect_err("missing iss")), "auth.malformed");
    // The single-issuer verifier answers the same for the same unknown issuer.
    let dir = tempfile::tempdir().expect("test setup");
    let only = provider(dir.path(), "only.json", "k1");
    let config = Config {
        issuer: PRIMARY.into(),
        audience: "primary-api".into(),
        jwks: JwksSource::File { path: only.path.clone() },
        provisioning: Default::default(),
        issuers: Vec::new(),
        route_policies: Vec::new(),
    };
    let single = AuthenticatorImpl::new(config, "host=unused".into(), "aip_example".into()).await.expect("verifier");
    let token = sign(&only.key, "k1", claims("https://nobody.example", "primary-api", "alice"));
    assert_eq!(cause(single.verify_token(&token).await.expect_err("unknown issuer")), "auth.issuer_mismatch");
    let missing = {
        let at = now();
        sign(&only.key, "k1", json!({"aud": "primary-api", "sub": "alice", "iat": at, "nbf": at, "exp": at + 300}))
    };
    assert_eq!(cause(single.verify_token(&missing).await.expect_err("missing iss")), "auth.malformed");
}

#[tokio::test]
async fn clock_skew_is_per_issuer_and_moves_only_the_lower_edges() {
    let f = fixture(30).await;
    let at = now();
    let ahead = |iss: &str, aud: &str, by: u64| json!({"iss": iss, "aud": aud, "sub": "alice", "iat": at + by, "nbf": at + by, "exp": at + by + 300});
    // Staff has 30 seconds of skew: a clock that runs 20 seconds ahead passes, 60 does not.
    f.auth.verify_token(&sign(&f.staff.key, "k1", ahead(STAFF, "staff-api", 20))).await.expect("within skew");
    assert_eq!(
        cause(f.auth.verify_token(&sign(&f.staff.key, "k1", ahead(STAFF, "staff-api", 60))).await.expect_err("beyond skew")),
        "auth.not_yet_valid"
    );
    // The other issuers have none.
    assert!(f.auth.verify_token(&sign(&f.partner.key, "k1", ahead(PARTNER, "partner-api", 20))).await.is_err());
    assert!(f.auth.verify_token(&sign(&f.primary.key, "k1", ahead(PRIMARY, "primary-api", 20))).await.is_err());
    // An expired token stays expired however much skew the issuer has, and the lifetime cap is not stretched.
    let stale = json!({"iss": STAFF, "aud": "staff-api", "sub": "alice", "iat": at - 400, "nbf": at - 400, "exp": at - 10});
    assert_eq!(f.auth.verify_token(&sign(&f.staff.key, "k1", stale)).await.expect_err("expired"), AuthError::Expired);
    let long = json!({"iss": STAFF, "aud": "staff-api", "sub": "alice", "iat": at + 20, "nbf": at + 20, "exp": at + 20 + 901});
    assert!(f.auth.verify_token(&sign(&f.staff.key, "k1", long)).await.is_err());
}

#[tokio::test]
async fn issuers_have_names_and_unknown_issuers_have_none() {
    let f = fixture(0).await;
    assert_eq!(f.auth.issuer_name(PRIMARY), Some("default"));
    assert_eq!(f.auth.issuer_name(STAFF), Some("staff"));
    assert_eq!(f.auth.issuer_name(PARTNER), Some("partner"));
    assert_eq!(f.auth.issuer_name("https://nobody.example"), None);
    // A principal namespace is owned by the service but verifies no token.
    let auth = f.auth.with_principal_namespace("https://accounts.example");
    assert_eq!(auth.issuer_name("https://accounts.example"), None);
    let token = sign(&f.primary.key, "k1", claims("https://accounts.example", "primary-api", "alice"));
    assert!(auth.verify_token(&token).await.is_err());
}

#[tokio::test]
async fn the_shape_of_auth_issuers_is_checked_before_anything_is_read() {
    let dir = tempfile::tempdir().expect("test setup");
    let base = provider(dir.path(), "base.json", "k1");
    let other = provider(dir.path(), "other.json", "k1");
    let make = |issuers: Vec<IssuerConfig>| Config {
        issuer: PRIMARY.into(),
        audience: "primary-api".into(),
        jwks: JwksSource::File { path: base.path.clone() },
        provisioning: Default::default(),
        issuers,
        route_policies: Vec::new(),
    };
    // Every entry reads a key set of its own: sharing one is refused (below).
    let good = |name: &str, issuer: &str| {
        entry(
            name,
            issuer,
            Audience::One("a".into()),
            &dir.path().join(format!("keys-{}.json", issuer.chars().filter(char::is_ascii_alphanumeric).collect::<String>())),
            0,
        )
    };
    assert!(make(vec![good("staff", STAFF)]).validate_shape().is_ok());
    assert!(make(vec![good("staff", STAFF), good("partner", PARTNER)]).validate_shape().is_ok());
    let refused = |config: Config| config.validate_shape().is_err();
    assert!(refused(make(vec![good("default", STAFF)])), "the primary issuer's name is taken");
    for kind in ["accounts_session", "accounts_cookie", "api_key"] {
        assert!(refused(make(vec![good(kind, STAFF)])), "{kind} names a built-in credential kind");
    }
    for bad in ["", "Staff", "has space", "x".repeat(33).as_str(), "dot.ted"] {
        assert!(refused(make(vec![good(bad, STAFF)])), "name {bad:?}");
    }
    assert!(refused(make(vec![good("staff", STAFF), good("staff", PARTNER)])), "names are unique");
    assert!(refused(make(vec![good("staff", STAFF), good("partner", STAFF)])), "issuers are unique");
    assert!(refused(make(vec![good("staff", PRIMARY)])), "an entry cannot repeat auth.issuer");
    assert!(refused(make(vec![good("staff", "http://staff.example")])), "https only");
    assert!(refused(make(vec![good("staff", "https://user:pw@staff.example")])), "no credentials in the issuer");
    assert!(refused(make(vec![entry("staff", STAFF, Audience::Many(vec![]), &other.path, 0)])), "at least one audience");
    assert!(refused(make(vec![entry("staff", STAFF, Audience::Many(vec!["a".into(), "a".into()]), &other.path, 0)])), "distinct audiences");
    assert!(refused(make(vec![entry("staff", STAFF, Audience::Many((0..9).map(|n| format!("a{n}")).collect()), &other.path, 0)])));
    assert!(refused(make(vec![entry("staff", STAFF, Audience::One("a".into()), &other.path, 301)])), "skew is bounded");
    assert!(make(vec![entry("staff", STAFF, Audience::One("a".into()), &other.path, 300)]).validate_shape().is_ok());
    let https = |url: &str| IssuerConfig {
        name: "staff".into(),
        issuer: STAFF.into(),
        audience: Audience::One("a".into()),
        jwks: JwksSource::Https { url: url.into() },
        clock_skew_secs: 0,
    };
    assert!(make(vec![https("https://staff.example/keys")]).validate_shape().is_ok());
    assert!(refused(make(vec![https("http://staff.example/keys")])), "a remote key set must be https");
    // Two issuers must not read one key set: each would accept the other's tokens. The main `auth.jwks` counts too, and so does a second
    // spelling of the same file.
    let same_as_primary = entry("staff", STAFF, Audience::One("a".into()), &base.path, 0);
    assert!(refused(make(vec![same_as_primary])), "an issuer may not share auth.jwks");
    let twin = |name: &str, issuer: &str| entry(name, issuer, Audience::One("a".into()), &other.path, 0);
    assert!(refused(make(vec![twin("a", "https://a.example"), twin("b", "https://b.example")])), "two entries on one file");
    let dotted = other.path.parent().unwrap().join(".").join(other.path.file_name().unwrap());
    let spelled = entry("b", "https://b.example", Audience::One("a".into()), &dotted, 0);
    assert!(refused(make(vec![twin("a", "https://a.example"), spelled])), "`./` does not make a second key set");
    assert!(refused(make(vec![
        https("https://k.example/keys"),
        IssuerConfig { name: "other".into(), issuer: PARTNER.into(), ..https("https://k.example/keys") }
    ])));
    let crowded: Vec<IssuerConfig> = (0..17).map(|n| good(&format!("i{n}"), &format!("https://i{n}.example"))).collect();
    assert!(refused(make(crowded)), "at most 16 issuers");
    // The same document parses from JSON: one audience as a string or several as a list, `clock_skew_secs` optional, unknown keys refused.
    let parsed: Config = serde_json::from_value(json!({
        "issuer": PRIMARY, "audience": "primary-api", "jwks": {"kind": "file", "path": "p.json"},
        "issuers": [
            {"name": "staff", "issuer": STAFF, "audience": ["a", "b"], "jwks": {"kind": "https", "url": "https://staff.example/keys"}, "clock_skew_secs": 30},
            {"name": "partner", "issuer": PARTNER, "audience": "c", "jwks": {"kind": "file", "path": "q.json"}}
        ]
    }))
    .expect("parses");
    assert_eq!(parsed.issuers.len(), 2);
    assert_eq!((parsed.issuers[0].clock_skew_secs, parsed.issuers[1].clock_skew_secs), (30, 0));
    assert!(serde_json::from_value::<Config>(json!({
        "issuer": PRIMARY, "audience": "a", "jwks": {"kind": "file", "path": "p.json"},
        "issuers": [{"name": "staff", "issuer": STAFF, "audience": "a", "jwks": {"kind": "file", "path": "q.json"}, "provisioning": {"enabled": true}}]
    }))
    .is_err());
}

#[tokio::test]
async fn a_second_issuer_whose_keys_cannot_be_read_stops_the_start() {
    let dir = tempfile::tempdir().expect("test setup");
    let base = provider(dir.path(), "base.json", "k1");
    let config = Config {
        issuer: PRIMARY.into(),
        audience: "primary-api".into(),
        jwks: JwksSource::File { path: base.path.clone() },
        provisioning: Default::default(),
        issuers: vec![entry("staff", STAFF, Audience::One("a".into()), &dir.path().join("missing.json"), 0)],
        route_policies: Vec::new(),
    };
    let failure = AuthenticatorImpl::new_explained(config, "host=unused".into(), "aip_example".into()).await.err().expect("refused");
    assert!(failure.reason.contains("jwks.path"), "{}", failure.reason);
}

/// One provider's key endpoint going away must not take the others down: every issuer has its own key cache and refresh lock.
#[tokio::test]
async fn one_issuers_outage_does_not_reach_the_others() {
    let f = fixture(0).await;
    let staff = sign(&f.staff.key, "k1", claims(STAFF, "staff-api", "alice"));
    let partner = sign(&f.partner.key, "k1", claims(PARTNER, "partner-api", "alice"));
    let primary = sign(&f.primary.key, "k1", claims(PRIMARY, "primary-api", "alice"));
    f.auth.verify_token(&staff).await.expect("staff before the outage");
    std::fs::remove_file(&f.staff.path).expect("remove the staff key set");
    assert_eq!(f.auth.verify_token(&staff).await.expect_err("staff keys unreadable"), AuthError::Unavailable);
    f.auth.verify_token(&partner).await.expect("partner is unaffected");
    f.auth.verify_token(&primary).await.expect("primary is unaffected");
}
