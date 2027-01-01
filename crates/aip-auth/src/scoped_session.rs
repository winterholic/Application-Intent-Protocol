//! Detached first-party scoped read-session candidate.
//!
//! No HTTP route, Authenticator implementation, credential login, tenant
//! authority or durable grant is provided here. The host must independently
//! approve the operation allowlist and apply its normal business read policy.
//! This process-local store intentionally invalidates all sessions on restart;
//! durable storage and host issuance are separate product decisions.
use crate::{AuthError, AuthenticatorImpl, now_secs};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use spike_v6_transport::auth::DurablePrincipal;
use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const MAX_TTL_SECONDS: u32 = 300;
const MAX_OPERATIONS: usize = 16;
const MAX_SESSIONS: usize = 1024;
const MAX_ACTOR_SESSIONS: usize = 8;
const PREFIX: &str = "aip_scoped_v1_";
const SECRET_LEN: usize = 32;
const ENCODED_LEN: usize = 43;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionError {
    InvalidPolicy,
    Denied,
    Unavailable,
    Capacity,
}
fn auth_error(error: AuthError) -> SessionError {
    match error {
        AuthError::Unavailable => SessionError::Unavailable,
        _ => SessionError::Denied,
    }
}

/// The opaque credential is returned only on successful issue, not available
/// through any list or metadata API. Debug must never expose it.
pub struct ScopedSecret(String);
impl ScopedSecret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for ScopedSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ScopedSecret(<redacted>)")
    }
}

#[derive(Debug)]
pub struct IssuedSession {
    pub secret: ScopedSecret,
    pub expires_at: i64,
}

/// Identity observation only; not a bearer Session or a durable grant.
/// Obtaining this value is not proof of business authorization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadIdentity {
    actor_id: i64,
}
impl ReadIdentity {
    pub fn actor_id(self) -> i64 {
        self.actor_id
    }
}

struct Record {
    grant: DurablePrincipal,
    scopes: BTreeSet<String>,
    expires_at: i64,
    monotonic_deadline: Instant,
}

impl Record {
    fn active(&self, wall: i64, monotonic: Instant) -> bool {
        wall < self.expires_at && monotonic < self.monotonic_deadline
    }
}

type Key = [u8; 32];
type Records = HashMap<Key, Arc<Record>>;

/// A bound, explicitly constructed store; no default global instance.
pub struct ScopedSessions {
    source: Arc<AuthenticatorImpl>,
    allowlist: BTreeSet<String>,
    records: Mutex<Records>,
}

fn operations(values: &[&str]) -> Result<BTreeSet<String>, SessionError> {
    if values.is_empty() || values.len() > MAX_OPERATIONS {
        return Err(SessionError::InvalidPolicy);
    }
    let mut set = BTreeSet::new();
    for value in values {
        let mut bytes = value.bytes();
        if value.len() > 128
            || !bytes.next().is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
            || !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            || !set.insert((*value).to_owned())
        {
            return Err(SessionError::InvalidPolicy);
        }
    }
    Ok(set)
}

/// Digest canonical 256-bit random secret; no user-chosen or low-entropy
/// passwords, no raw secret in the store. The prefix is a disjoint profile.
fn digest_secret(encoded: &str) -> Result<Key, SessionError> {
    let value = encoded.strip_prefix(PREFIX).ok_or(SessionError::Denied)?;
    if value.len() != ENCODED_LEN {
        return Err(SessionError::Denied);
    }
    let decoded = URL_SAFE_NO_PAD.decode(value).map_err(|_| SessionError::Denied)?;
    if decoded.len() != SECRET_LEN || URL_SAFE_NO_PAD.encode(&decoded) != value {
        return Err(SessionError::Denied);
    }
    let mut hash = Sha256::new();
    hash.update(b"AIP detached scoped read session v1\0");
    hash.update(&decoded);
    Ok(hash.finalize().into())
}

fn mint() -> Result<(ScopedSecret, Key), SessionError> {
    let mut random = [0u8; SECRET_LEN];
    getrandom::getrandom(&mut random).map_err(|_| SessionError::Unavailable)?;
    let secret = ScopedSecret(format!("{PREFIX}{}", URL_SAFE_NO_PAD.encode(random)));
    let key = digest_secret(secret.expose())?;
    Ok((secret, key))
}

impl ScopedSessions {
    /// This initial slice supports canonical principal actors, not externally
    /// mapped actors. A future host integration must also refuse tenant-scoped
    /// use unless a separately reviewed tenant binding has been implemented.
    pub fn new(source: Arc<AuthenticatorImpl>, allowlist: &[&str]) -> Result<Self, SessionError> {
        if source.actor_resource_sql.is_some() {
            return Err(SessionError::InvalidPolicy);
        }
        Ok(Self { source, allowlist: operations(allowlist)?, records: Mutex::new(HashMap::new()) })
    }

    /// Exchange only an actual accepted, already-bound source JWT; never
    /// provisions an actor and never accepts caller identity or a raw grant.
    /// TTL is at most the requested window, five minutes, and exact source
    /// access expiry. Host allowlist is fixed when the store is constructed.
    pub async fn issue(&self, source_jwt: &str, requested: &[&str], ttl_secs: u32) -> Result<IssuedSession, SessionError> {
        if !(1..=MAX_TTL_SECONDS).contains(&ttl_secs) {
            return Err(SessionError::InvalidPolicy);
        }
        let scopes = operations(requested)?;
        if !scopes.is_subset(&self.allowlist) {
            return Err(SessionError::Denied);
        }
        let claims = self.source.verify_token(source_jwt).await.map_err(auth_error)?;
        let session = self.source.session_for_verified_claims(&claims, true).await.map_err(auth_error)?;
        let grant = session.durable.ok_or(SessionError::Denied)?;
        let now = now_secs().map_err(auth_error)?;
        let expires_at = claims.expires_at.min(now.checked_add(i64::from(ttl_secs)).ok_or(SessionError::Unavailable)?);
        if expires_at <= now {
            return Err(SessionError::Denied);
        }
        let monotonic = Instant::now();
        let monotonic_deadline = monotonic.checked_add(Duration::from_secs((expires_at - now) as u64)).ok_or(SessionError::Unavailable)?;
        // Final exact current principal binding observation, not provisioning.
        self.source.verify_durable_principal(&grant).await.map_err(auth_error)?;
        let mut records = self.records.lock().map_err(|_| SessionError::Unavailable)?;
        let wall = now_secs().map_err(auth_error)?;
        let instant = Instant::now();
        records.retain(|_, record| record.active(wall, instant));
        let record = Arc::new(Record { grant, scopes, expires_at, monotonic_deadline });
        if !record.active(wall, instant) {
            return Err(SessionError::Denied);
        }
        if records.len() >= MAX_SESSIONS
            || records.values().filter(|r| r.grant.actor_id == record.grant.actor_id).count() >= MAX_ACTOR_SESSIONS
        {
            return Err(SessionError::Capacity);
        }
        // A CSPRNG collision must never replace another granted session.
        for _ in 0..4 {
            let (secret, key) = mint()?;
            if let std::collections::hash_map::Entry::Vacant(entry) = records.entry(key) {
                entry.insert(record);
                return Ok(IssuedSession { secret, expires_at });
            }
        }
        Err(SessionError::Unavailable)
    }

    /// Observe a scoped read identity only after fresh exact principal
    /// revalidation. The operation must come from the host's actual
    /// declared read dispatcher, never unchecked caller input. A later
    /// business read must still apply its ordinary actor/row/field policy
    /// and final authorization fence; this module cannot authorize it.
    pub async fn verify_read(&self, secret: &str, operation: &str) -> Result<ReadIdentity, SessionError> {
        if operation.len() > 128 || !self.allowlist.contains(operation) {
            return Err(SessionError::Denied);
        }
        let key = digest_secret(secret)?;
        let record = {
            let mut records = self.records.lock().map_err(|_| SessionError::Unavailable)?;
            let wall = now_secs().map_err(auth_error)?;
            let instant = Instant::now();
            records.retain(|_, r| r.active(wall, instant));
            let record = records.get(&key).ok_or(SessionError::Denied)?;
            if !record.scopes.contains(operation) {
                return Err(SessionError::Denied);
            }
            Arc::clone(record)
        };
        // Deliberately outside the in-memory lock. Do not hold a synchronous
        // mutex while waiting on the database.
        if let Err(error) = self.source.verify_durable_principal(&record.grant).await {
            let error = auth_error(error);
            if error == SessionError::Denied {
                let mut records = self.records.lock().map_err(|_| SessionError::Unavailable)?;
                if records.get(&key).is_some_and(|current| Arc::ptr_eq(current, &record)) {
                    let _ = records.remove(&key);
                }
            }
            return Err(error);
        }
        // Linearize the observation after revalidation. If revoke completed
        // while waiting, or the session expired, the old Arc is not accepted.
        let records = self.records.lock().map_err(|_| SessionError::Unavailable)?;
        let current = records.get(&key).ok_or(SessionError::Denied)?;
        if !Arc::ptr_eq(current, &record) || !record.active(now_secs().map_err(auth_error)?, Instant::now()) {
            return Err(SessionError::Denied);
        }
        Ok(ReadIdentity { actor_id: record.grant.actor_id })
    }

    /// Possession can end only its own credential. Idempotent for a valid
    /// credential shape; no actor selector or existence oracle.
    pub fn revoke(&self, secret: &str) -> Result<(), SessionError> {
        let key = digest_secret(secret)?;
        let _ = self.records.lock().map_err(|_| SessionError::Unavailable)?.remove(&key);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canonical_random_secret_has_no_debug_or_digest_alias() {
        let (secret, key) = mint().unwrap();
        assert_eq!(digest_secret(secret.expose()), Ok(key));
        assert!(!format!("{secret:?}").contains(secret.expose()));
        assert!(digest_secret(&format!("{}=", secret.expose())).is_err());
        assert!(digest_secret("aip_scoped_v1_invalid").is_err());
        assert!(digest_secret("not-an-aip-session").is_err());
        let (other, other_key) = mint().unwrap();
        assert_ne!(secret.expose(), other.expose());
        assert_ne!(key, other_key);
    }

    #[test]
    fn operation_policy_rejects_empty_duplicate_wildcard_and_malformed() {
        assert!(operations(&["readOwn", "readRecent"]).is_ok());
        for scopes in [&[][..], &["readOwn", "readOwn"], &["*"], &["read.any"], &["read own"], &[""], &["9read"]] {
            assert_eq!(operations(scopes), Err(SessionError::InvalidPolicy));
        }
        assert!(operations(&["x"; MAX_OPERATIONS + 1]).is_err());
    }
}
