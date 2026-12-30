//! V8 인증(실험): segment = base64url(payload JSON). 토큰 = segment "." base64url(HMAC-SHA256(key, segment의 바이트)).
//! payload = { sub: actor id, iat, exp }(초). 키는 서버 기동 때 무작위로 만들고 코드·설정에 두지 않는다.
//! 토큰이 있는데 검증에 실패하면 익명으로 낮추지 않고 거부한다.
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine;
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::Sha256;
use std::time::{SystemTime, UNIX_EPOCH};

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone)]
pub struct Keyring {
    key: [u8; 32],
}

#[derive(Debug, PartialEq)]
pub enum AuthError {
    Malformed,
    BadSignature,
    Expired,
    Unavailable,
    /// Refused for a reason the authenticator can name (`auth.bad_signature`, `auth.issuer_mismatch`, `auth.principal_unbound`, ...).
    /// The caller still gets the one generic `WIRE.UNAUTHENTICATED` (a reply that told a forger which check failed would help the
    /// forger); the class goes to the request log, and to the response only when `developer_diagnostics` is on.
    Rejected(&'static str),
}

impl AuthError {
    /// The cause class for the request log, when the failure has one.
    pub fn cause(&self) -> Option<&'static str> {
        match self {
            AuthError::Rejected(cause) => Some(cause),
            AuthError::Expired => Some("auth.expired"),
            _ => None,
        }
    }
}

/// What a developer should check for a refused-token cause class. Static text: it names the configuration entry or the command, never
/// a value from the token.
pub fn explain_cause(cause: &str) -> Option<&'static str> {
    Some(match cause {
        "auth.malformed" => "the bearer value is not a well-formed compact JWT (empty, over the size limit, or an undecodable header)",
        "auth.algorithm" => "the token header alg is not RS256",
        "auth.token_type" => "the token header typ is not at+jwt (RFC 9068 access token profile)",
        "auth.kid_missing" => "the token header has no usable kid",
        "auth.header_rejected" => "the token header carries a parameter the profile refuses (jku, jwk, x5u, x5c, crit, zip, cty or an unknown one)",
        "auth.unknown_kid" => {
            "the token kid is not in the configured JWKS (auth.jwks); the key may have rotated or the token comes from another issuer"
        }
        "auth.bad_signature" => "the signature does not verify with the JWKS key that kid names",
        "auth.issuer_mismatch" => "the token iss does not equal auth.issuer",
        "auth.audience_mismatch" => "the token aud does not contain auth.audience",
        "auth.not_yet_valid" => "the token nbf is in the future",
        "auth.claim_missing" => "a required claim is missing (iss, aud, sub, exp, iat)",
        "auth.claims_invalid" => "sub, iat or exp are outside the accepted profile (lifetime 1 to 900 seconds, iat not in the future)",
        "auth.expired" => "the token has expired",
        "auth.principal_unbound" => "the token is valid but no principal is bound to its issuer and subject; run `aip service principal bind`",
        "auth.principal_revoked" => "the principal bound to this subject is disabled (principal revoke)",
        "auth.token_revoked" => "the token was issued before the principal's not-before time; request a new token",
        "auth.actor_missing" => "the principal is bound to an actor row that no longer exists",
        "auth.email_unverified" => "auto-provisioning requires an email_verified claim that is true",
        "auth.provision_claims" => "the username or email claim that auto-provisioning reads is missing or malformed",
        _ => return None,
    })
}

pub trait Authenticator: Send + Sync {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>>;

    /// Revalidate a token before returning a read result. Implementations that
    /// share the business connection pool must avoid waiting for a second
    /// pooled connection while the caller holds the deployment fence.
    fn verify_session_for_result<'a>(
        &'a self,
        token: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        self.verify_session(token)
    }

    fn provision_or_verify_session<'a>(
        &'a self,
        token: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        self.verify_session(token)
    }

    fn verify_durable<'a>(
        &'a self,
        _grant: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async { Err(AuthError::Unavailable) })
    }

    /// A durable guard already holds a PostgreSQL transaction. Implementations
    /// may reuse it where their verification contract permits. The default
    /// preserves independent verification for existing authenticators.
    fn verify_durable_in<'a>(
        &'a self,
        grant: &'a DurablePrincipal,
        _tx: &'a tokio_postgres::Transaction<'_>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        self.verify_durable(grant)
    }

    /// The public actor-resource id a session of this bound principal carries (`Session::actor_resource_id`), for the steps that act as
    /// a principal without a token (a trigger firing). `None` means the numeric actor id is the resource id, which is also the default.
    fn actor_resource<'a>(
        &'a self,
        _grant: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Option<String>, AuthError>> + Send + 'a>> {
        Box::pin(async { Ok(None) })
    }

    /// Called once when the server builds its database pool. An authenticator that looks principals up in the
    /// database should use it so those lookups share the pool's size limit and acquire deadline.
    fn use_pool(&self, _pool: std::sync::Arc<crate::pool::ConnectionPool>) {}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DurablePrincipal {
    pub issuer: String,
    pub subject: String,
    pub actor_id: i64,
    pub issued_at: i64,
    pub min_iat: i64,
}

impl DurablePrincipal {
    /// Structural checks shared by the session constructor and persisted-grant consumers.
    /// Provider-specific subject and issuer constraints are checked at the provider boundary.
    pub fn valid_shape(&self) -> bool {
        !self.issuer.is_empty()
            && !self.subject.is_empty()
            && self.actor_id > 0
            && self.min_iat >= 0
            && self.issued_at >= self.min_iat
    }

    /// Recheck the binding that was observed when this grant was issued.
    /// A changed revocation floor invalidates the entire grant, not just older tokens.
    pub fn matches_binding(&self, actor_id: i64, enabled: bool, min_iat: i64) -> bool {
        self.valid_shape() && enabled && actor_id == self.actor_id && min_iat == self.min_iat
    }

    /// Some stores use non-binary collations for key lookups. Retain exact
    /// issuer and subject equality when the store returns the identity columns.
    pub fn matches_identity(&self, issuer: &str, subject: &str) -> bool {
        issuer == self.issuer && subject == self.subject
    }
}

pub struct Session {
    pub actor_id: i64,
    pub actor_resource_id: Option<String>,
    pub durable: Option<DurablePrincipal>,
    expires_at: i64,
}

impl Session {
    pub fn new(actor_id: i64, expires_at: i64) -> Result<Self, AuthError> {
        if actor_id <= 0 {
            return Err(AuthError::Malformed);
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| AuthError::Unavailable)?;
        let seconds = i64::try_from(now.as_secs()).map_err(|_| AuthError::Unavailable)?;
        if expires_at <= seconds {
            return Err(AuthError::Expired);
        }
        Ok(Self { actor_id, actor_resource_id: None, durable: None, expires_at })
    }
    pub fn new_durable(grant: DurablePrincipal, expires_at: i64) -> Result<Self, AuthError> {
        let mut session = Self::new(grant.actor_id, expires_at)?;
        if !grant.valid_shape() {
            return Err(AuthError::Malformed);
        }
        session.durable = Some(grant);
        Ok(session)
    }
    pub fn remaining_ms(&self) -> u64 {
        let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) else { return 0 };
        remaining_at(self.expires_at, now.as_millis())
    }
}

fn remaining_at(expires_at: i64, now_ms: u128) -> u64 {
    let expiry = i128::from(expires_at) * 1000;
    let now = i128::try_from(now_ms).unwrap_or(i128::MAX);
    expiry.saturating_sub(now).clamp(0, i128::from(u64::MAX)) as u64
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64
}

impl Keyring {
    pub fn generate() -> Keyring {
        let mut key = [0u8; 32];
        getrandom::getrandom(&mut key).expect("난수");
        Keyring { key }
    }

    fn mac(&self, data: &[u8]) -> HmacSha256 {
        let mut m = HmacSha256::new_from_slice(&self.key).unwrap();
        m.update(data);
        m
    }

    /// 로그인 제공자가 하는 일을 흉내 낸다(실험). 실제 신원 확인은 범위 밖.
    pub fn issue(&self, actor: i64, ttl_secs: i64) -> String {
        let iat = now_secs();
        let payload = B64.encode(json!({ "sub": actor, "iat": iat, "exp": iat + ttl_secs }).to_string());
        let sig = B64.encode(self.mac(payload.as_bytes()).finalize().into_bytes());
        format!("{payload}.{sig}")
    }

    pub fn verify(&self, token: &str) -> Result<i64, AuthError> {
        self.verify_session(token).map(|session| session.actor_id)
    }

    pub fn verify_session(&self, token: &str) -> Result<Session, AuthError> {
        let (payload, sig) = token.split_once('.').ok_or(AuthError::Malformed)?;
        let sig = B64.decode(sig).map_err(|_| AuthError::Malformed)?;
        // 서명 비교는 상수 시간(verify_slice).
        self.mac(payload.as_bytes()).verify_slice(&sig).map_err(|_| AuthError::BadSignature)?;
        let claims: Value = serde_json::from_slice(&B64.decode(payload).map_err(|_| AuthError::Malformed)?).map_err(|_| AuthError::Malformed)?;
        let (sub, exp) = (claims["sub"].as_i64().ok_or(AuthError::Malformed)?, claims["exp"].as_i64().ok_or(AuthError::Malformed)?);
        if exp <= now_secs() {
            return Err(AuthError::Expired);
        }
        Ok(Session { actor_id: sub, actor_resource_id: None, durable: None, expires_at: exp })
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;

    fn grant() -> DurablePrincipal {
        DurablePrincipal { issuer: "https://issuer.example".into(), subject: "fixture-subject".into(), actor_id: 7, issued_at: 100, min_iat: 50 }
    }

    #[test]
    fn durable_binding_rechecks_identity_enabled_actor_and_floor() {
        let g = grant();
        assert!(g.matches_identity("https://issuer.example", "fixture-subject"));
        assert!(g.matches_binding(7, true, 50));
        assert!(!g.matches_identity("https://other.example", "fixture-subject"));
        assert!(!g.matches_identity("https://issuer.example", "other-subject"));
        assert!(!g.matches_binding(7, false, 50));
        assert!(!g.matches_binding(8, true, 50));
        assert!(!g.matches_binding(7, true, 51));
        assert!(!g.matches_binding(7, true, 49));
    }

    #[test]
    fn malformed_grants_are_not_valid_bindings() {
        let edits: [fn(&mut DurablePrincipal); 5] = [
            |g| g.issuer.clear(),
            |g| g.subject.clear(),
            |g| g.actor_id = 0,
            |g| g.min_iat = -1,
            |g| g.issued_at = 49,
        ];
        for edit in edits {
            let mut g = grant();
            edit(&mut g);
            assert!(!g.valid_shape());
            assert!(!g.matches_binding(g.actor_id, true, g.min_iat));
        }
    }

    #[test]
    fn session_remaining_time_is_exact_and_saturates() {
        assert_eq!(remaining_at(100, 98_999), 1001);
        assert_eq!(remaining_at(100, 99_999), 1);
        assert_eq!(remaining_at(100, 100_000), 0);
        assert_eq!(remaining_at(100, 100_001), 0);
        assert_eq!(remaining_at(-1, 0), 0);
        assert_eq!(remaining_at(i64::MAX, 0), u64::MAX);
        assert_eq!(remaining_at(100, u128::MAX), 0);
    }
}
