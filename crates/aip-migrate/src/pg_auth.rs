//! PostgreSQL storage of the built-in account provider: accounts, rotating refresh sessions, mailbox challenges and API keys.
//!
//! The tables live in the AIP-managed infrastructure schema (`aip_execution::infrastructure_schema`), never in the application's
//! deployment schema, so application tables and the deployment's structure digest do not change. They exist only when the
//! `accounts` section of the service configuration is present (`aip service provision` or the server's own start installs them).
//!
//! Session semantics are those of `mysql_auth_sessions`: every refresh token is single use; a token that was already used is a
//! replay and revokes its whole family; only SHA-256 digests are stored; every decision uses the database clock. The store never
//! decides who a subject is, and it holds no plaintext secret.
use crate::session_policy::SessionPolicy;
use sha2::{Digest, Sha256};
use tokio_postgres::GenericClient;
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidSchema,
    InvalidSubject,
    InvalidPolicy,
    /// The session was revoked (logout, suspension, replay) between `consume` and `issue_next`.
    Revoked,
    /// A unique key (the email of an account) is already taken.
    Duplicate,
    Database,
}

fn dberr(_: tokio_postgres::Error) -> Error {
    Error::Database
}

fn digest(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}

/// 244 random bits (two UUIDv4, 122 random bits each), ASCII hex only, 64 characters.
fn random_hex() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Compared without an early exit, so the time does not say how many leading bytes were right.
pub fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    left.len() == right.len() && left.iter().zip(right).fold(0u8, |acc, (a, b)| acc | (a ^ b)) == 0
}

fn valid_subject(subject: &str) -> bool {
    !subject.is_empty() && subject.len() <= 256 && !subject.chars().any(char::is_control)
}

fn valid_infra(infra: &str) -> bool {
    infra.starts_with("aip_infra_") && infra.len() <= 63 && infra.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// The installation statements, idempotent. Objects created here are new; nothing existing is altered.
///
/// The statements run in one transaction under an advisory lock of their own, so instances that start or provision at the same time
/// install one after the other instead of racing on `CREATE ... IF NOT EXISTS`.
pub fn ddl(infra: &str) -> String {
    format!(
        "BEGIN; SELECT pg_advisory_xact_lock(hashtextextended('aip-accounts-ddl:{infra}', 0::bigint)); \
         CREATE SCHEMA IF NOT EXISTS {infra}; \
         CREATE TABLE IF NOT EXISTS {infra}.aip_accounts (\
            id uuid PRIMARY KEY DEFAULT gen_random_uuid(), \
            email text NOT NULL CHECK (char_length(email) BETWEEN 3 AND 255), \
            email_key text NOT NULL UNIQUE, \
            password_hash text NOT NULL, \
            disabled boolean NOT NULL DEFAULT false, \
            email_verified_at timestamptz, \
            failed_logins integer NOT NULL DEFAULT 0, \
            locked_until timestamptz, \
            created_at timestamptz NOT NULL DEFAULT clock_timestamp(), \
            password_changed_at timestamptz NOT NULL DEFAULT clock_timestamp()); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_auth_sessions (\
            family uuid PRIMARY KEY, subject text NOT NULL, created_at timestamptz NOT NULL, absolute_expires_at timestamptz NOT NULL, \
            revoked_at timestamptz, revoked_reason text); \
         CREATE INDEX IF NOT EXISTS aip_auth_sessions_subject ON {infra}.aip_auth_sessions (subject, revoked_at); \
         CREATE INDEX IF NOT EXISTS aip_auth_sessions_end ON {infra}.aip_auth_sessions (absolute_expires_at); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_auth_refresh_tokens (\
            token_hash bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32), \
            family uuid NOT NULL REFERENCES {infra}.aip_auth_sessions (family) ON DELETE CASCADE, \
            state text NOT NULL CHECK (state IN ('ACTIVE', 'USED')), created_at timestamptz NOT NULL, expires_at timestamptz NOT NULL); \
         CREATE INDEX IF NOT EXISTS aip_auth_refresh_family ON {infra}.aip_auth_refresh_tokens (family); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_auth_challenges (\
            subject text NOT NULL, purpose text NOT NULL CHECK (purpose IN ('email_code', 'reset_token')), \
            secret_hash bytea NOT NULL CHECK (octet_length(secret_hash) = 32), attempts integer NOT NULL CHECK (attempts >= 0), \
            created_at timestamptz NOT NULL, expires_at timestamptz NOT NULL, PRIMARY KEY (subject, purpose)); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_api_keys (\
            key_id text PRIMARY KEY CHECK (key_id ~ '^[0-9a-f]{{16}}$'), \
            secret_hash bytea NOT NULL CHECK (octet_length(secret_hash) = 32), \
            issuer text NOT NULL, subject text NOT NULL, label text, \
            created_at timestamptz NOT NULL, expires_at timestamptz, revoked_at timestamptz, revoked_reason text, replaced_by text); \
         CREATE INDEX IF NOT EXISTS aip_api_keys_subject ON {infra}.aip_api_keys (issuer, subject); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_auth_recovery_failures (\
            subject text PRIMARY KEY, failures integer NOT NULL CHECK (failures >= 0), window_start timestamptz NOT NULL); \
         COMMIT"
    )
}

/// What a challenge proves. The email code is shared by the email confirmation and the password reset; the reset token is the proof
/// a code was just redeemed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    EmailCode,
    ResetToken,
}

impl Purpose {
    fn name(self) -> &'static str {
        match self {
            Purpose::EmailCode => "email_code",
            Purpose::ResetToken => "reset_token",
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The secret was right; the challenge is spent.
    Accepted,
    /// The secret was wrong. The attempt is counted, so the caller must commit.
    Wrong,
    /// Too many wrong attempts: the challenge no longer accepts anything, even the right secret.
    Locked,
    /// Nothing was issued, it expired, or it was already used.
    Absent,
}

#[derive(PartialEq, Eq)]
pub struct Issued {
    pub family: String,
    pub refresh_token: String,
    /// Unix seconds, from the database clock.
    pub expires_at: i64,
}

/// The refresh token is a bearer credential; a stray `{:?}` must not print it.
impl std::fmt::Debug for Issued {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Issued").field("family", &self.family).field("refresh_token", &"<redacted>").field("expires_at", &self.expires_at).finish()
    }
}

/// A refresh token that was valid and is now used up. The caller checks the subject and then calls `issue_next` or `revoke_family`,
/// in the same transaction.
#[derive(Debug, PartialEq, Eq)]
pub struct Consumed {
    pub family: String,
    pub subject: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Consume {
    Fresh(Consumed),
    /// The token was used before. The session is revoked now; the caller must commit that, not roll back.
    Replayed {
        family: String,
        subject: String,
    },
    Expired,
    Revoked,
    Unknown,
}

/// A live server-side session found by its cookie token. Times are Unix seconds from the database clock.
#[derive(Debug, PartialEq, Eq)]
pub struct CookieSession {
    pub family: String,
    pub subject: String,
    /// When the login happened: what a principal's revocation floor (`min_iat`) is compared with.
    pub created_at: i64,
    /// The sliding idle horizon, at most the absolute end.
    pub expires_at: i64,
}

/// A stored account, as the login and recovery routes read it.
pub struct Account {
    pub id: String,
    pub email: String,
    pub password_hash: String,
    pub disabled: bool,
    pub locked: bool,
    pub verified: bool,
}

/// The digest of a stored API key, with the state the verifier needs. Never the secret.
pub struct ApiKeyRow {
    pub secret_hash: Vec<u8>,
    pub issuer: String,
    pub subject: String,
    pub created_at: i64,
    pub expires_at: Option<i64>,
    pub revoked: bool,
    pub expired: bool,
}

/// A newly issued API key. The bearer value is shown once; only its digest is stored.
pub struct IssuedKey {
    pub key_id: String,
    pub token: String,
    pub expires_at: Option<i64>,
}

impl std::fmt::Debug for IssuedKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IssuedKey").field("key_id", &self.key_id).field("token", &"<redacted>").field("expires_at", &self.expires_at).finish()
    }
}

/// The unambiguous bearer prefix of an API key. No JWT starts with it (a compact JWT starts with `eyJ`).
pub const API_KEY_PREFIX: &str = "aipk_";

/// `aipk_<16 hex key id>_<64 hex secret>`, or `None` for anything else.
pub fn parse_api_key(bearer: &str) -> Option<(&str, &str)> {
    let rest = bearer.strip_prefix(API_KEY_PREFIX)?;
    let (key_id, secret) = rest.split_once('_')?;
    let hex = |value: &str, length: usize| value.len() == length && value.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (hex(key_id, 16) && hex(secret, 64)).then_some((key_id, secret))
}

#[derive(Clone, Debug)]
pub struct PgAuthStore {
    infra: String,
    policy: SessionPolicy,
    max_attempts: u32,
    /// Wrong recovery answers an account accepts in `recovery_window_secs`, however often its code is reissued.
    recovery_max_failures: i32,
    recovery_window_secs: i64,
    /// Server-session cookie deployment: the session's token is stored under its own digest domain, so the same value is never a refresh token
    /// (after a switch back to token mode, or presented to `/auth/reissue`), and a refresh token is never a session cookie.
    cookie_sessions: bool,
}

impl PgAuthStore {
    pub fn new(infra: impl Into<String>, policy: SessionPolicy, max_attempts: u32) -> Result<Self, Error> {
        let infra = infra.into();
        if !valid_infra(&infra) {
            return Err(Error::InvalidSchema);
        }
        if max_attempts == 0 {
            return Err(Error::InvalidPolicy);
        }
        Ok(Self {
            infra,
            policy: policy.validate().map_err(|_| Error::InvalidPolicy)?,
            max_attempts,
            recovery_max_failures: 10,
            recovery_window_secs: 3600,
            cookie_sessions: false,
        })
    }

    /// Stores and looks up session tokens as server-session cookies (`accounts.session.mode = "cookie"`), see `cookie_sessions`.
    pub fn with_cookie_sessions(mut self) -> Self {
        self.cookie_sessions = true;
        self
    }

    /// The digest a session token is stored under: plain for a refresh token, domain separated for a server-session cookie.
    fn token_digest(&self, token: &str) -> Vec<u8> {
        if self.cookie_sessions { digest(&format!("aip-session-cookie:{token}")) } else { digest(token) }
    }

    /// The cumulative limit of wrong recovery answers per account and window. Reissuing a code does not reset it.
    pub fn with_recovery_limit(mut self, max_failures: u32, window_secs: u32) -> Result<Self, Error> {
        if max_failures == 0 || window_secs == 0 {
            return Err(Error::InvalidPolicy);
        }
        self.recovery_max_failures = i32::try_from(max_failures).map_err(|_| Error::InvalidPolicy)?;
        self.recovery_window_secs = i64::from(window_secs);
        Ok(self)
    }

    fn t(&self, name: &str) -> String {
        format!("{}.{name}", self.infra)
    }

    // ---- accounts -------------------------------------------------------------------------------------------------------------

    pub async fn create_account(&self, db: &impl GenericClient, email: &str, password_hash: &str) -> Result<String, Error> {
        let key = email.to_lowercase();
        let row = db
            .query_one(
                &format!("INSERT INTO {} (email, email_key, password_hash) VALUES ($1, $2, $3) RETURNING id::text", self.t("aip_accounts")),
                &[&email, &key, &password_hash],
            )
            .await
            .map_err(
                |error| if error.code() == Some(&tokio_postgres::error::SqlState::UNIQUE_VIOLATION) { Error::Duplicate } else { Error::Database },
            )?;
        row.try_get(0).map_err(dberr)
    }

    pub async fn email_taken(&self, db: &impl GenericClient, email: &str) -> Result<bool, Error> {
        let row =
            db.query_opt(&format!("SELECT 1 FROM {} WHERE email_key = $1", self.t("aip_accounts")), &[&email.to_lowercase()]).await.map_err(dberr)?;
        Ok(row.is_some())
    }

    fn account_row(row: &tokio_postgres::Row) -> Result<Account, Error> {
        Ok(Account {
            id: row.try_get(0).map_err(dberr)?,
            email: row.try_get(1).map_err(dberr)?,
            password_hash: row.try_get(2).map_err(dberr)?,
            disabled: row.try_get(3).map_err(dberr)?,
            locked: row.try_get(4).map_err(dberr)?,
            verified: row.try_get(5).map_err(dberr)?,
        })
    }

    const ACCOUNT_COLUMNS: &'static str = "id::text, email, password_hash, disabled, \
         (locked_until IS NOT NULL AND locked_until > clock_timestamp()), email_verified_at IS NOT NULL";

    pub async fn account_by_email(&self, db: &impl GenericClient, email: &str) -> Result<Option<Account>, Error> {
        let row = db
            .query_opt(&format!("SELECT {} FROM {} WHERE email_key = $1", Self::ACCOUNT_COLUMNS, self.t("aip_accounts")), &[&email.to_lowercase()])
            .await
            .map_err(dberr)?;
        row.as_ref().map(Self::account_row).transpose()
    }

    /// Whether `subject` is the id of a built-in account. Accounts are bound as principals under `(auth.issuer, <account id>)`, the same
    /// space an external identity provider's `sub` lives in, so a subject of that exact shape presented by any credential other than
    /// the provider's own is a namespace collision, never an identity. Only the canonical lowercase hyphenated form is asked about:
    /// the principal lookup compares the subject as text, so no other spelling could resolve to an account.
    pub async fn is_account_id(&self, db: &impl GenericClient, subject: &str) -> Result<bool, Error> {
        match Uuid::parse_str(subject) {
            Ok(id) if id.hyphenated().to_string() == subject => {}
            _ => return Ok(false),
        }
        let row = db.query_opt(&format!("SELECT 1 FROM {} WHERE id = $1::text::uuid", self.t("aip_accounts")), &[&subject]).await.map_err(dberr)?;
        Ok(row.is_some())
    }

    /// The account row, locked for the rest of the transaction.
    pub async fn account_locked(&self, db: &impl GenericClient, id: &str) -> Result<Option<Account>, Error> {
        let row = db
            .query_opt(&format!("SELECT {} FROM {} WHERE id = $1::text::uuid FOR UPDATE", Self::ACCOUNT_COLUMNS, self.t("aip_accounts")), &[&id])
            .await
            .map_err(dberr)?;
        row.as_ref().map(Self::account_row).transpose()
    }

    /// Counts a wrong password and locks the account for `lock_secs` once `max_failures` wrong ones followed each other.
    pub async fn record_login_failure(&self, db: &impl GenericClient, id: &str, max_failures: i32, lock_secs: i64) -> Result<(), Error> {
        db.execute(
            &format!(
                "UPDATE {} SET failed_logins = CASE WHEN failed_logins + 1 >= $2 THEN 0 ELSE failed_logins + 1 END, \
                 locked_until = CASE WHEN failed_logins + 1 >= $2 THEN clock_timestamp() + ($3::bigint * interval '1 second') ELSE locked_until END \
                 WHERE id = $1::text::uuid",
                self.t("aip_accounts")
            ),
            &[&id, &max_failures, &lock_secs],
        )
        .await
        .map_err(dberr)?;
        Ok(())
    }

    pub async fn record_login_success(&self, db: &impl GenericClient, id: &str) -> Result<(), Error> {
        db.execute(
            &format!(
                "UPDATE {} SET failed_logins = 0, locked_until = NULL WHERE id = $1::text::uuid AND (failed_logins <> 0 OR locked_until IS NOT NULL)",
                self.t("aip_accounts")
            ),
            &[&id],
        )
        .await
        .map_err(dberr)?;
        Ok(())
    }

    pub async fn replace_password(&self, db: &impl GenericClient, id: &str, password_hash: &str) -> Result<(), Error> {
        db.execute(
            &format!(
                "UPDATE {} SET password_hash = $2, password_changed_at = clock_timestamp(), failed_logins = 0, locked_until = NULL WHERE id = $1::text::uuid",
                self.t("aip_accounts")
            ),
            &[&id, &password_hash],
        )
        .await
        .map_err(dberr)?;
        Ok(())
    }

    pub async fn mark_verified(&self, db: &impl GenericClient, id: &str) -> Result<(), Error> {
        db.execute(&format!("UPDATE {} SET email_verified_at = clock_timestamp() WHERE id = $1::text::uuid", self.t("aip_accounts")), &[&id])
            .await
            .map_err(dberr)?;
        Ok(())
    }

    pub async fn set_disabled(&self, db: &impl GenericClient, id: &str, disabled: bool) -> Result<bool, Error> {
        let changed = db
            .execute(&format!("UPDATE {} SET disabled = $2 WHERE id = $1::text::uuid", self.t("aip_accounts")), &[&id, &disabled])
            .await
            .map_err(dberr)?;
        Ok(changed == 1)
    }

    // ---- refresh sessions -----------------------------------------------------------------------------------------------------

    /// Starts a session for a subject the service has just authenticated.
    pub async fn open(&self, db: &impl GenericClient, subject: &str) -> Result<Issued, Error> {
        if !valid_subject(subject) {
            return Err(Error::InvalidSubject);
        }
        let family = Uuid::new_v4().to_string();
        db.execute(
            &format!(
                "INSERT INTO {} (family, subject, created_at, absolute_expires_at) \
                 VALUES ($1::text::uuid, $2, clock_timestamp(), clock_timestamp() + ($3::bigint * interval '1 second'))",
                self.t("aip_auth_sessions")
            ),
            &[&family, &subject, &i64::from(self.policy.absolute_secs)],
        )
        .await
        .map_err(dberr)?;
        self.insert_token(db, &family, subject).await
    }

    async fn insert_token(&self, db: &impl GenericClient, family: &str, subject: &str) -> Result<Issued, Error> {
        let token = random_hex();
        // The token lives for the idle window, but never past the session's absolute end, and not for a revoked session.
        let row = db
            .query_opt(
                &format!(
                    "INSERT INTO {} (token_hash, family, state, created_at, expires_at) \
                     SELECT $1, family, 'ACTIVE', clock_timestamp(), \
                            LEAST(clock_timestamp() + ($2::bigint * interval '1 second'), absolute_expires_at) \
                     FROM {} WHERE family = $3::text::uuid AND subject = $4 AND revoked_at IS NULL AND absolute_expires_at > clock_timestamp() \
                     RETURNING floor(extract(epoch FROM expires_at))::bigint",
                    self.t("aip_auth_refresh_tokens"),
                    self.t("aip_auth_sessions")
                ),
                &[&self.token_digest(&token), &i64::from(self.policy.idle_secs), &family, &subject],
            )
            .await
            .map_err(dberr)?;
        let row = row.ok_or(Error::Revoked)?;
        Ok(Issued { family: family.to_owned(), refresh_token: token, expires_at: row.try_get(0).map_err(dberr)? })
    }

    /// Uses up the presented refresh token. The row is locked, so two requests with the same token cannot both win: the second one
    /// sees a used token, which is a replay.
    pub async fn consume(&self, db: &impl GenericClient, presented: &str) -> Result<Consume, Error> {
        if presented.is_empty() || presented.len() > 256 {
            return Ok(Consume::Unknown);
        }
        let row = db
            .query_opt(
                &format!(
                    "SELECT t.family::text, s.subject, t.state, s.revoked_at IS NOT NULL, \
                            t.expires_at <= clock_timestamp() OR s.absolute_expires_at <= clock_timestamp() \
                     FROM {} t JOIN {} s ON s.family = t.family WHERE t.token_hash = $1 FOR UPDATE OF t",
                    self.t("aip_auth_refresh_tokens"),
                    self.t("aip_auth_sessions")
                ),
                &[&digest(presented)],
            )
            .await
            .map_err(dberr)?;
        let Some(row) = row else { return Ok(Consume::Unknown) };
        let (family, subject, state, revoked, expired): (String, String, String, bool, bool) = (
            row.try_get(0).map_err(dberr)?,
            row.try_get(1).map_err(dberr)?,
            row.try_get(2).map_err(dberr)?,
            row.try_get(3).map_err(dberr)?,
            row.try_get(4).map_err(dberr)?,
        );
        if revoked {
            return Ok(Consume::Revoked);
        }
        if state == "USED" {
            self.revoke_family(db, &family, "replay").await?;
            return Ok(Consume::Replayed { family, subject });
        }
        if expired {
            return Ok(Consume::Expired);
        }
        if state != "ACTIVE" {
            return Err(Error::Database);
        }
        let changed = db
            .execute(
                &format!("UPDATE {} SET state = 'USED' WHERE token_hash = $1 AND state = 'ACTIVE'", self.t("aip_auth_refresh_tokens")),
                &[&digest(presented)],
            )
            .await
            .map_err(dberr)?;
        if changed != 1 {
            return Err(Error::Database);
        }
        Ok(Consume::Fresh(Consumed { family, subject }))
    }

    /// The next refresh token of a session whose previous one was just consumed.
    pub async fn issue_next(&self, db: &impl GenericClient, consumed: &Consumed) -> Result<Issued, Error> {
        self.insert_token(db, &consumed.family, &consumed.subject).await
    }

    pub async fn revoke_family(&self, db: &impl GenericClient, family: &str, reason: &str) -> Result<bool, Error> {
        let changed = db
            .execute(
                &format!(
                    "UPDATE {} SET revoked_at = clock_timestamp(), revoked_reason = $2 WHERE family = $1::text::uuid AND revoked_at IS NULL",
                    self.t("aip_auth_sessions")
                ),
                &[&family, &reason],
            )
            .await
            .map_err(dberr)?;
        Ok(changed == 1)
    }

    /// Ends every session of a subject, for a suspended account or a password reset. Returns how many sessions it ended.
    pub async fn revoke_subject(&self, db: &impl GenericClient, subject: &str, reason: &str) -> Result<u64, Error> {
        db.execute(
            &format!(
                "UPDATE {} SET revoked_at = clock_timestamp(), revoked_reason = $2 WHERE subject = $1 AND revoked_at IS NULL",
                self.t("aip_auth_sessions")
            ),
            &[&subject, &reason],
        )
        .await
        .map_err(dberr)
    }

    /// A password change ends every other login of the account and leaves the one that changed it.
    pub async fn revoke_others(&self, db: &impl GenericClient, subject: &str, keep_family: &str, reason: &str) -> Result<u64, Error> {
        db.execute(
            &format!(
                "UPDATE {} SET revoked_at = clock_timestamp(), revoked_reason = $3 WHERE subject = $1 AND family <> $2::text::uuid AND revoked_at IS NULL",
                self.t("aip_auth_sessions")
            ),
            &[&subject, &keep_family, &reason],
        )
        .await
        .map_err(dberr)
    }

    /// The live session of an opaque session-cookie token (`accounts.session.mode = "cookie"`), or `None` for a token that is unknown,
    /// already used (a refresh token), expired by idleness, past the session's absolute end or revoked. The cookie token is the
    /// `ACTIVE` row `open` made: its `expires_at` is the sliding idle horizon, so the same two tables serve both modes. A use that
    /// finds less than `idle - slide_after` of the horizon left pushes it out to a full idle window again (never past the absolute
    /// end); a fresher horizon is left alone so a busy client does not turn every request into a write.
    pub async fn cookie_session(&self, db: &impl GenericClient, token: &str, slide_after_secs: i64) -> Result<Option<CookieSession>, Error> {
        if token.is_empty() || token.len() > 256 {
            return Ok(None);
        }
        let idle = i64::from(self.policy.idle_secs);
        let row = db
            .query_opt(
                &format!(
                    "SELECT t.family::text, s.subject, floor(extract(epoch FROM s.created_at))::bigint, \
                            floor(extract(epoch FROM t.expires_at))::bigint, \
                            t.expires_at < clock_timestamp() + (($2::bigint - $3::bigint) * interval '1 second') \
                     FROM {} t JOIN {} s ON s.family = t.family \
                     WHERE t.token_hash = $1 AND t.state = 'ACTIVE' AND s.revoked_at IS NULL \
                       AND s.absolute_expires_at > clock_timestamp() AND t.expires_at > clock_timestamp()",
                    self.t("aip_auth_refresh_tokens"),
                    self.t("aip_auth_sessions")
                ),
                &[&self.token_digest(token), &idle, &slide_after_secs],
            )
            .await
            .map_err(dberr)?;
        let Some(row) = row else { return Ok(None) };
        let mut session = CookieSession {
            family: row.try_get(0).map_err(dberr)?,
            subject: row.try_get(1).map_err(dberr)?,
            created_at: row.try_get(2).map_err(dberr)?,
            expires_at: row.try_get(3).map_err(dberr)?,
        };
        if row.try_get::<_, bool>(4).map_err(dberr)? {
            let renewed = db
                .query_opt(
                    &format!(
                        "UPDATE {} t SET expires_at = LEAST(clock_timestamp() + ($2::bigint * interval '1 second'), \
                                (SELECT absolute_expires_at FROM {} WHERE family = t.family)) \
                         WHERE t.token_hash = $1 AND t.state = 'ACTIVE' RETURNING floor(extract(epoch FROM t.expires_at))::bigint",
                        self.t("aip_auth_refresh_tokens"),
                        self.t("aip_auth_sessions")
                    ),
                    &[&self.token_digest(token), &idle],
                )
                .await
                .map_err(dberr)?;
            if let Some(renewed) = renewed {
                session.expires_at = renewed.try_get(0).map_err(dberr)?;
            }
        }
        Ok(Some(session))
    }

    /// Logout: ends the session that owns the presented token, whichever state the token is in. Returns whether a session ended.
    pub async fn revoke_by_token(&self, db: &impl GenericClient, presented: &str, reason: &str) -> Result<bool, Error> {
        if presented.is_empty() || presented.len() > 256 {
            return Ok(false);
        }
        let family = db
            .query_opt(
                &format!("SELECT family::text FROM {} WHERE token_hash = $1", self.t("aip_auth_refresh_tokens")),
                &[&self.token_digest(presented)],
            )
            .await
            .map_err(dberr)?;
        match family {
            Some(row) => self.revoke_family(db, &row.try_get::<_, String>(0).map_err(dberr)?, reason).await,
            None => Ok(false),
        }
    }

    /// True while the session exists, is not revoked and has not reached its absolute end. Access tokens carry the family as their
    /// session id and are only honoured while this holds.
    pub async fn is_active(&self, db: &impl GenericClient, family: &str, subject: &str) -> Result<bool, Error> {
        if Uuid::parse_str(family).is_err() {
            return Ok(false);
        }
        let row = db
            .query_opt(
                &format!(
                    "SELECT 1 FROM {} WHERE family = $1::text::uuid AND subject = $2 AND revoked_at IS NULL AND absolute_expires_at > clock_timestamp()",
                    self.t("aip_auth_sessions")
                ),
                &[&family, &subject],
            )
            .await
            .map_err(dberr)?;
        Ok(row.is_some())
    }

    /// Like `is_active`, with the session row locked until the transaction ends so a concurrent revocation waits for it.
    pub async fn is_active_locked(&self, db: &impl GenericClient, family: &str, subject: &str) -> Result<bool, Error> {
        if Uuid::parse_str(family).is_err() {
            return Ok(false);
        }
        let row = db
            .query_opt(
                &format!(
                    "SELECT revoked_at IS NULL AND absolute_expires_at > clock_timestamp() FROM {} WHERE family = $1::text::uuid AND subject = $2 FOR SHARE",
                    self.t("aip_auth_sessions")
                ),
                &[&family, &subject],
            )
            .await
            .map_err(dberr)?;
        match row {
            Some(row) => row.try_get(0).map_err(dberr),
            None => Ok(false),
        }
    }

    /// Deletes sessions that ended (expired or revoked) at least `grace_secs` ago with their tokens, at most `limit` per call. A
    /// replayed token is only recognised while its row exists, so the grace period is how long a stolen token stays detectable.
    pub async fn purge(&self, db: &impl GenericClient, grace_secs: i64, limit: i64) -> Result<u64, Error> {
        let sessions = db
            .execute(
                &format!(
                    "DELETE FROM {} WHERE family IN (SELECT family FROM {} WHERE LEAST(absolute_expires_at, COALESCE(revoked_at, absolute_expires_at)) \
                     <= clock_timestamp() - ($1::bigint * interval '1 second') LIMIT $2)",
                    self.t("aip_auth_sessions"),
                    self.t("aip_auth_sessions")
                ),
                &[&grace_secs, &limit],
            )
            .await
            .map_err(dberr)?;
        // Spent challenges and counting windows that no longer limit anything.
        let challenges = db
            .execute(
                &format!(
                    "DELETE FROM {t} WHERE (subject, purpose) IN (SELECT subject, purpose FROM {t} WHERE expires_at <= clock_timestamp() \
                     - ($1::bigint * interval '1 second') LIMIT $2)",
                    t = self.t("aip_auth_challenges")
                ),
                &[&grace_secs, &limit],
            )
            .await
            .map_err(dberr)?;
        let windows = db
            .execute(
                &format!(
                    "DELETE FROM {t} WHERE subject IN (SELECT subject FROM {t} WHERE window_start <= clock_timestamp() - ($1::bigint * interval '1 second') LIMIT $2)",
                    t = self.t("aip_auth_recovery_failures")
                ),
                &[&self.recovery_window_secs, &limit],
            )
            .await
            .map_err(dberr)?;
        Ok(sessions + challenges + windows)
    }

    // ---- mailbox challenges ---------------------------------------------------------------------------------------------------

    fn secret_hash(purpose: Purpose, subject: &str, secret: &str) -> Vec<u8> {
        // Bound to the subject, so a leaked table does not let one account's code be tried against another.
        digest(&format!("{}:{subject}:{secret}", purpose.name()))
    }

    /// True when a challenge of this purpose was issued for the subject less than `within_secs` ago (a resend throttle).
    pub async fn challenge_recent(&self, db: &impl GenericClient, subject: &str, purpose: Purpose, within_secs: i64) -> Result<bool, Error> {
        let row = db
            .query_opt(
                &format!(
                    "SELECT 1 FROM {} WHERE subject = $1 AND purpose = $2 AND created_at > clock_timestamp() - ($3::bigint * interval '1 second')",
                    self.t("aip_auth_challenges")
                ),
                &[&subject, &purpose.name(), &within_secs],
            )
            .await
            .map_err(dberr)?;
        Ok(row.is_some())
    }

    /// Replaces any earlier challenge of this purpose for the subject; the attempt count starts again.
    pub async fn issue_challenge(&self, db: &impl GenericClient, subject: &str, purpose: Purpose, secret: &str, ttl_secs: i64) -> Result<(), Error> {
        if !valid_subject(subject) {
            return Err(Error::InvalidSubject);
        }
        if ttl_secs <= 0 {
            return Err(Error::InvalidPolicy);
        }
        db.execute(
            &format!(
                "INSERT INTO {} (subject, purpose, secret_hash, attempts, created_at, expires_at) \
                 VALUES ($1, $2, $3, 0, clock_timestamp(), clock_timestamp() + ($4::bigint * interval '1 second')) \
                 ON CONFLICT (subject, purpose) DO UPDATE SET secret_hash = EXCLUDED.secret_hash, attempts = 0, \
                 created_at = EXCLUDED.created_at, expires_at = EXCLUDED.expires_at",
                self.t("aip_auth_challenges")
            ),
            &[&subject, &purpose.name(), &Self::secret_hash(purpose, subject, secret), &ttl_secs],
        )
        .await
        .map_err(dberr)?;
        Ok(())
    }

    /// Whether `secret` is the live, unlocked challenge of the subject, without spending or counting anything. It lets a caller do
    /// expensive work only for a request that can succeed; `redeem` still decides.
    pub async fn peek_challenge(&self, db: &impl GenericClient, subject: &str, purpose: Purpose, secret: &str) -> Result<bool, Error> {
        if self.recovery_locked(db, subject, false).await? {
            return Ok(false);
        }
        let row = db
            .query_opt(
                &format!(
                    "SELECT secret_hash, attempts FROM {} WHERE subject = $1 AND purpose = $2 AND expires_at > clock_timestamp()",
                    self.t("aip_auth_challenges")
                ),
                &[&subject, &purpose.name()],
            )
            .await
            .map_err(dberr)?;
        let Some(row) = row else { return Ok(false) };
        let (stored, attempts): (Vec<u8>, i32) = (row.try_get(0).map_err(dberr)?, row.try_get(1).map_err(dberr)?);
        Ok(u32::try_from(attempts).unwrap_or(u32::MAX) < self.max_attempts && constant_time_eq(&stored, &Self::secret_hash(purpose, subject, secret)))
    }

    /// True while the account has used up its wrong answers of the current window.
    async fn recovery_locked(&self, db: &impl GenericClient, subject: &str, lock_row: bool) -> Result<bool, Error> {
        let row = db
            .query_opt(
                &format!(
                    "SELECT failures >= $2 FROM {} WHERE subject = $1 AND window_start > clock_timestamp() - ($3::bigint * interval '1 second'){}",
                    self.t("aip_auth_recovery_failures"),
                    if lock_row { " FOR UPDATE" } else { "" }
                ),
                &[&subject, &self.recovery_max_failures, &self.recovery_window_secs],
            )
            .await
            .map_err(dberr)?;
        match row {
            Some(row) => row.try_get(0).map_err(dberr),
            None => Ok(false),
        }
    }

    async fn note_recovery_failure(&self, db: &impl GenericClient, subject: &str) -> Result<(), Error> {
        db.execute(
            &format!(
                "INSERT INTO {t} (subject, failures, window_start) VALUES ($1, 1, clock_timestamp()) \
                 ON CONFLICT (subject) DO UPDATE SET \
                   failures = CASE WHEN {t}.window_start <= clock_timestamp() - ($2::bigint * interval '1 second') THEN 1 ELSE {t}.failures + 1 END, \
                   window_start = CASE WHEN {t}.window_start <= clock_timestamp() - ($2::bigint * interval '1 second') THEN clock_timestamp() ELSE {t}.window_start END",
                t = self.t("aip_auth_recovery_failures")
            ),
            &[&subject, &self.recovery_window_secs],
        )
        .await
        .map_err(dberr)?;
        Ok(())
    }

    /// Judges a presented secret. The row is locked while it is judged, so concurrent guesses are counted one by one. Wrong answers
    /// also count against the account's window, which a fresh code does not reset: reissuing is not a way to more guesses.
    pub async fn redeem(&self, db: &impl GenericClient, subject: &str, purpose: Purpose, secret: &str) -> Result<Verdict, Error> {
        if self.recovery_locked(db, subject, true).await? {
            return Ok(Verdict::Locked);
        }
        let row = db
            .query_opt(
                &format!(
                    "SELECT secret_hash, attempts, expires_at > clock_timestamp() FROM {} WHERE subject = $1 AND purpose = $2 FOR UPDATE",
                    self.t("aip_auth_challenges")
                ),
                &[&subject, &purpose.name()],
            )
            .await
            .map_err(dberr)?;
        let Some(row) = row else { return Ok(Verdict::Absent) };
        let (stored, attempts, live): (Vec<u8>, i32, bool) =
            (row.try_get(0).map_err(dberr)?, row.try_get(1).map_err(dberr)?, row.try_get(2).map_err(dberr)?);
        let delete = format!("DELETE FROM {} WHERE subject = $1 AND purpose = $2", self.t("aip_auth_challenges"));
        if !live {
            db.execute(&delete, &[&subject, &purpose.name()]).await.map_err(dberr)?;
            return Ok(Verdict::Absent);
        }
        if u32::try_from(attempts).unwrap_or(u32::MAX) >= self.max_attempts {
            return Ok(Verdict::Locked);
        }
        if constant_time_eq(&stored, &Self::secret_hash(purpose, subject, secret)) {
            db.execute(&delete, &[&subject, &purpose.name()]).await.map_err(dberr)?;
            return Ok(Verdict::Accepted);
        }
        db.execute(
            &format!("UPDATE {} SET attempts = attempts + 1 WHERE subject = $1 AND purpose = $2", self.t("aip_auth_challenges")),
            &[&subject, &purpose.name()],
        )
        .await
        .map_err(dberr)?;
        self.note_recovery_failure(db, subject).await?;
        Ok(Verdict::Wrong)
    }

    /// Removes only the matching challenge after a failed delivery, so a later resend and other purposes stay valid.
    pub async fn clear_matching(&self, db: &impl GenericClient, subject: &str, purpose: Purpose, secret: &str) -> Result<(), Error> {
        db.execute(
            &format!("DELETE FROM {} WHERE subject = $1 AND purpose = $2 AND secret_hash = $3", self.t("aip_auth_challenges")),
            &[&subject, &purpose.name(), &Self::secret_hash(purpose, subject, secret)],
        )
        .await
        .map_err(dberr)?;
        Ok(())
    }

    /// Ends every challenge of a subject (a password change or a suspension).
    pub async fn clear_challenges(&self, db: &impl GenericClient, subject: &str) -> Result<(), Error> {
        db.execute(&format!("DELETE FROM {} WHERE subject = $1", self.t("aip_auth_challenges")), &[&subject]).await.map_err(dberr)?;
        db.execute(&format!("DELETE FROM {} WHERE subject = $1", self.t("aip_auth_recovery_failures")), &[&subject]).await.map_err(dberr)?;
        Ok(())
    }

    // ---- API keys -------------------------------------------------------------------------------------------------------------

    /// Stores a new key bound to `(issuer, subject)`. The caller has already checked that the principal exists; the key never carries
    /// authority of its own, it resolves to that principal at every use.
    pub async fn issue_api_key(
        &self,
        db: &impl GenericClient,
        issuer: &str,
        subject: &str,
        label: Option<&str>,
        ttl_secs: Option<i64>,
    ) -> Result<IssuedKey, Error> {
        if !valid_subject(subject) || ttl_secs.is_some_and(|ttl| ttl <= 0) {
            return Err(Error::InvalidSubject);
        }
        let key_id: String = Uuid::new_v4().simple().to_string().chars().take(16).collect();
        let secret = random_hex();
        let row = db
            .query_one(
                &format!(
                    "INSERT INTO {} (key_id, secret_hash, issuer, subject, label, created_at, expires_at) \
                     VALUES ($1, $2, $3, $4, $5, clock_timestamp(), CASE WHEN $6::bigint IS NULL THEN NULL ELSE clock_timestamp() + ($6::bigint * interval '1 second') END) \
                     RETURNING floor(extract(epoch FROM expires_at))::bigint",
                    self.t("aip_api_keys")
                ),
                &[&key_id, &digest(&secret), &issuer, &subject, &label, &ttl_secs],
            )
            .await
            .map_err(dberr)?;
        Ok(IssuedKey { token: format!("{API_KEY_PREFIX}{key_id}_{secret}"), key_id, expires_at: row.try_get(0).map_err(dberr)? })
    }

    pub async fn api_key(&self, db: &impl GenericClient, key_id: &str) -> Result<Option<ApiKeyRow>, Error> {
        let row = db
            .query_opt(
                &format!(
                    "SELECT secret_hash, issuer, subject, floor(extract(epoch FROM created_at))::bigint, \
                            floor(extract(epoch FROM expires_at))::bigint, revoked_at IS NOT NULL, \
                            expires_at IS NOT NULL AND expires_at <= clock_timestamp() FROM {} WHERE key_id = $1",
                    self.t("aip_api_keys")
                ),
                &[&key_id],
            )
            .await
            .map_err(dberr)?;
        row.map(|row| {
            Ok(ApiKeyRow {
                secret_hash: row.try_get(0).map_err(dberr)?,
                issuer: row.try_get(1).map_err(dberr)?,
                subject: row.try_get(2).map_err(dberr)?,
                created_at: row.try_get(3).map_err(dberr)?,
                expires_at: row.try_get(4).map_err(dberr)?,
                revoked: row.try_get(5).map_err(dberr)?,
                expired: row.try_get(6).map_err(dberr)?,
            })
        })
        .transpose()
    }

    /// The SHA-256 digest a presented secret must equal.
    pub fn api_key_digest(secret: &str) -> Vec<u8> {
        digest(secret)
    }

    pub async fn revoke_api_key(&self, db: &impl GenericClient, key_id: &str, reason: &str) -> Result<bool, Error> {
        let changed = db
            .execute(
                &format!(
                    "UPDATE {} SET revoked_at = clock_timestamp(), revoked_reason = $2 WHERE key_id = $1 AND revoked_at IS NULL",
                    self.t("aip_api_keys")
                ),
                &[&key_id, &reason],
            )
            .await
            .map_err(dberr)?;
        Ok(changed == 1)
    }

    /// Revokes the old key and issues a new one for the same principal in the caller's transaction. The old key stops at commit.
    pub async fn rotate_api_key(&self, db: &impl GenericClient, key_id: &str, ttl_secs: Option<i64>) -> Result<Option<(IssuedKey, String)>, Error> {
        let old = db
            .query_opt(
                &format!(
                    "SELECT issuer, subject, label FROM {} WHERE key_id = $1 AND revoked_at IS NULL AND (expires_at IS NULL OR expires_at > clock_timestamp()) FOR UPDATE",
                    self.t("aip_api_keys")
                ),
                &[&key_id],
            )
            .await
            .map_err(dberr)?;
        let Some(old) = old else { return Ok(None) };
        let (issuer, subject, label): (String, String, Option<String>) =
            (old.try_get(0).map_err(dberr)?, old.try_get(1).map_err(dberr)?, old.try_get(2).map_err(dberr)?);
        let issued = self.issue_api_key(db, &issuer, &subject, label.as_deref(), ttl_secs).await?;
        db.execute(
            &format!(
                "UPDATE {} SET revoked_at = clock_timestamp(), revoked_reason = 'rotated', replaced_by = $2 WHERE key_id = $1",
                self.t("aip_api_keys")
            ),
            &[&key_id, &issued.key_id],
        )
        .await
        .map_err(dberr)?;
        Ok(Some((issued, subject)))
    }

    /// Key metadata, never a secret or its digest.
    pub async fn list_api_keys(&self, db: &impl GenericClient, subject: Option<&str>) -> Result<Vec<serde_json::Value>, Error> {
        let rows = db
            .query(
                &format!(
                    "SELECT key_id, issuer, subject, label, floor(extract(epoch FROM created_at))::bigint, floor(extract(epoch FROM expires_at))::bigint, \
                            revoked_at IS NOT NULL, revoked_reason, replaced_by FROM {} WHERE ($1::text IS NULL OR subject = $1) ORDER BY created_at, key_id LIMIT 500",
                    self.t("aip_api_keys")
                ),
                &[&subject],
            )
            .await
            .map_err(dberr)?;
        rows.iter()
            .map(|row| {
                Ok(serde_json::json!({
                    "keyId": row.try_get::<_, String>(0).map_err(dberr)?, "issuer": row.try_get::<_, String>(1).map_err(dberr)?,
                    "subject": row.try_get::<_, String>(2).map_err(dberr)?, "label": row.try_get::<_, Option<String>>(3).map_err(dberr)?,
                    "createdAt": row.try_get::<_, i64>(4).map_err(dberr)?, "expiresAt": row.try_get::<_, Option<i64>>(5).map_err(dberr)?,
                    "revoked": row.try_get::<_, bool>(6).map_err(dberr)?, "revokedReason": row.try_get::<_, Option<String>>(7).map_err(dberr)?,
                    "replacedBy": row.try_get::<_, Option<String>>(8).map_err(dberr)?,
                }))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_bearer_has_one_unambiguous_shape() {
        let good = format!("aipk_{}_{}", "0123456789abcdef", "a".repeat(64));
        assert_eq!(parse_api_key(&good), Some(("0123456789abcdef", "a".repeat(64).as_str())));
        for bad in [
            "",
            "aipk_",
            "aipk_0123456789abcdef_short",
            &format!("aipk_0123456789ABCDEF_{}", "a".repeat(64)),
            &format!("aipk_0123456789abcdef_{}x", "a".repeat(64)),
            &format!("aipk_0123456789abcdef-{}", "a".repeat(64)),
            &format!("Aipk_0123456789abcdef_{}", "a".repeat(64)),
            "eyJhbGciOiJSUzI1NiJ9.e30.c2ln",
        ] {
            assert_eq!(parse_api_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn infrastructure_schema_names_are_validated_and_secrets_never_print() {
        assert!(PgAuthStore::new("aip_infra_0123abcd", SessionPolicy::default(), 5).is_ok());
        for bad in ["public", "aip_infra_x; drop", "aip_infra_UP", ""] {
            assert_eq!(PgAuthStore::new(bad, SessionPolicy::default(), 5).err(), Some(Error::InvalidSchema), "{bad}");
        }
        assert_eq!(PgAuthStore::new("aip_infra_ok", SessionPolicy::default(), 0).err(), Some(Error::InvalidPolicy));
        let shown = format!(
            "{:?} {:?}",
            Issued { family: "f".into(), refresh_token: "secret-refresh".into(), expires_at: 1 },
            IssuedKey { key_id: "k".into(), token: "secret-key".into(), expires_at: None }
        );
        assert!(!shown.contains("secret-"), "{shown}");
    }

    #[test]
    fn constant_time_comparison_is_exact() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
    }
}
