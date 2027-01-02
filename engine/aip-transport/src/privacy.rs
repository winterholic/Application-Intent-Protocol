//! SEC-13 (identity verification and account lifecycle, K01) and SEC-14 (consent and personal data lifecycle, K02) on PostgreSQL.
//!
//! All state lives in server-owned tables of the infrastructure schema, installed by `aip service privacy enable`. Every route needs a
//! verified product principal and a contract fingerprint, acts only on that principal's own actor id, and is never delegable
//! (`x-aip-on-behalf-of` is refused on these routes). Nothing here claims legal compliance: it is the mechanism an application
//! uses to implement its own policy.
//!
//! Design: plan-docs/decisions/SEC-13-identity-verification-2026-12-26-claude.md and SEC-14-consent-personal-data-2026-12-26-claude.md.
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use tokio_postgres::{Client, GenericClient};

pub const ROUTES: [&str; 9] = [
    "/verify/start",
    "/verify/confirm",
    "/verify/status",
    "/privacy/consent",
    "/privacy/consents",
    "/privacy/export",
    "/privacy/export/get",
    "/privacy/erase",
    "/privacy/erase/status",
];

pub fn is_route(path: &str) -> bool {
    ROUTES.contains(&path)
}

// ---------------------------------------------------------------------------------------------------------------- configuration

fn d_ttl() -> u32 {
    600
}
fn d_attempts() -> u32 {
    5
}
fn d_floor() -> u32 {
    60
}
fn d_digits() -> u32 {
    6
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PurposeConfig {
    #[serde(default = "d_ttl")]
    pub ttl_secs: u32,
    #[serde(default = "d_attempts")]
    pub max_attempts: u32,
    /// A second start for the same account and purpose inside this window sends nothing new (and answers the same).
    #[serde(default = "d_floor")]
    pub resend_floor_secs: u32,
    #[serde(default = "d_digits")]
    pub code_digits: u32,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct DeliveryConfig {
    /// The mail or SMS gateway the operator runs. https, or http only to a loopback host.
    pub url: String,
    /// Environment variable that holds the Standard Webhooks signing secret of the gateway.
    pub secret_env: String,
    #[serde(default = "d_delivery_timeout")]
    pub timeout_ms: u64,
    #[serde(default = "d_delivery_attempts")]
    pub max_attempts: u32,
}
fn d_delivery_timeout() -> u64 {
    3000
}
fn d_delivery_attempts() -> u32 {
    5
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VerificationConfig {
    pub purposes: BTreeMap<String, PurposeConfig>,
    #[serde(default)]
    pub delivery: Option<DeliveryConfig>,
    /// `/verify/start` and `/verify/confirm` take at least this long to answer, so what a request did (sent a code, found the
    /// destination taken, was throttled, guessed wrong) cannot be read from how long it took. Every path already runs the same
    /// statements; the floor covers what is left (scheduling, connection and disk jitter). 0 turns it off.
    #[serde(default = "d_response_floor")]
    pub min_response_ms: u64,
}
fn d_response_floor() -> u64 {
    150
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConsentPurpose {
    pub versions: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConsentConfig {
    pub purposes: BTreeMap<String, ConsentPurpose>,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ExportRead {
    pub name: String,
    pub query: Value,
}

fn d_export_ttl() -> u32 {
    86400
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ExportConfig {
    #[serde(default = "d_export_ttl")]
    pub ttl_secs: u32,
    #[serde(default)]
    pub reads: Vec<ExportRead>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Disposition {
    Delete,
    Anonymize,
    Retain,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EraseResource {
    pub resource: String,
    /// The field that holds the person: a reference to the actor resource, or `id` for the actor resource itself.
    pub owner_field: String,
    pub disposition: Disposition,
    /// Fields set to null by `anonymize` (they must be nullable).
    #[serde(default)]
    pub anonymize: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EraseConfig {
    #[serde(default)]
    pub resources: Vec<EraseResource>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PrivacyConfig {
    #[serde(default)]
    pub verification: Option<VerificationConfig>,
    #[serde(default)]
    pub consent: Option<ConsentConfig>,
    #[serde(default)]
    pub export: Option<ExportConfig>,
    #[serde(default)]
    pub erase: Option<EraseConfig>,
}

fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}
fn ident_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 63 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

impl PrivacyConfig {
    pub fn validate(&self) -> Result<(), String> {
        if let Some(v) = &self.verification {
            if v.purposes.is_empty() {
                return Err("verification.purposes is empty".into());
            }
            for (name, p) in &v.purposes {
                if !name_ok(name)
                    || !(30..=86400).contains(&p.ttl_secs)
                    || !(1..=10).contains(&p.max_attempts)
                    || p.resend_floor_secs > 3600
                    || !(6..=9).contains(&p.code_digits)
                {
                    return Err(format!("verification purpose {name} is out of range"));
                }
            }
            if v.min_response_ms > 2000 {
                return Err("verification.min_response_ms is out of range".into());
            }
            if let Some(d) = &v.delivery {
                let loopback = d.url.starts_with("http://127.0.0.1") || d.url.starts_with("http://localhost") || d.url.starts_with("http://[::1]");
                if !(d.url.starts_with("https://") || loopback)
                    || d.url.len() > 512
                    || d.secret_env.is_empty()
                    || !d.secret_env.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    || !(100..=30000).contains(&d.timeout_ms)
                    || !(1..=20).contains(&d.max_attempts)
                {
                    return Err("verification.delivery is invalid".into());
                }
            }
        }
        if let Some(c) = &self.consent {
            for (name, p) in &c.purposes {
                if !name_ok(name)
                    || p.versions.is_empty()
                    || p.versions
                        .iter()
                        .any(|v| v.is_empty() || v.len() > 32 || !v.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.' || b == b'_'))
                {
                    return Err(format!("consent purpose {name} is invalid"));
                }
            }
        }
        if let Some(e) = &self.export {
            if !(60..=30 * 86400).contains(&e.ttl_secs) || e.reads.len() > 20 || e.reads.iter().any(|r| !name_ok(&r.name) || !r.query.is_object()) {
                return Err("export is invalid".into());
            }
        }
        if let Some(e) = &self.erase {
            for r in &e.resources {
                if !ident_ok(&r.resource)
                    || !ident_ok(&r.owner_field)
                    || r.anonymize.iter().any(|f| !ident_ok(f))
                    || (r.disposition == Disposition::Anonymize) == r.anonymize.is_empty()
                {
                    return Err(format!("erase resource {} is invalid", r.resource));
                }
            }
        }
        Ok(())
    }
}

/// What the server holds at run time: the validated configuration and the delivery secret read from the environment.
pub struct PrivacyRuntime {
    pub config: PrivacyConfig,
    pub delivery_secret: Option<Vec<u8>>,
}

// -------------------------------------------------------------------------------------------------------------------------- DDL

/// Idempotent DDL of the privacy tables, plus the audit redaction columns. Run by the operator (`aip service privacy enable`).
pub fn privacy_ddl(infra: &str) -> String {
    format!(
        "BEGIN; SELECT pg_advisory_xact_lock(hashtext('{infra}.aip_privacy')); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_verification_challenges(subject text NOT NULL, purpose text NOT NULL, target_digest text NOT NULL, \
           code_digest text NOT NULL, generation bigint NOT NULL, attempts integer NOT NULL DEFAULT 0, issued_at timestamptz NOT NULL DEFAULT clock_timestamp(), \
           expires_at timestamptz NOT NULL, resend_after timestamptz NOT NULL, PRIMARY KEY(subject, purpose)); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_verification_deliveries(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, subject text NOT NULL, purpose text NOT NULL, \
           generation bigint NOT NULL, target text, code text, state text NOT NULL CHECK (state IN ('PENDING','SENDING','SENT','FAILED','UNKNOWN','CANCELLED')), \
           attempts integer NOT NULL DEFAULT 0, ttl_secs integer NOT NULL, next_attempt_at timestamptz NOT NULL DEFAULT clock_timestamp(), \
           created_at timestamptz NOT NULL DEFAULT clock_timestamp(), updated_at timestamptz NOT NULL DEFAULT clock_timestamp()); \
         CREATE INDEX IF NOT EXISTS aip_verification_deliveries_due ON {infra}.aip_verification_deliveries(state, next_attempt_at); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_account_contacts(actor_id bigint NOT NULL, purpose text NOT NULL, target_digest text NOT NULL, \
           verified_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(actor_id, purpose), UNIQUE(purpose, target_digest)); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_account_state(actor_id bigint PRIMARY KEY, state text NOT NULL CHECK (state IN ('PENDING','ACTIVE','SUSPENDED','CLOSED')), \
           reason text, updated_at timestamptz NOT NULL DEFAULT clock_timestamp()); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_account_events(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, actor_id bigint NOT NULL, from_state text, to_state text NOT NULL, \
           reason text, at timestamptz NOT NULL DEFAULT clock_timestamp()); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_consent_events(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, actor_id bigint NOT NULL, purpose text NOT NULL, version text NOT NULL, \
           action text NOT NULL CHECK (action IN ('GIVE','WITHDRAW')), at timestamptz NOT NULL DEFAULT clock_timestamp()); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_consent_required(resource text NOT NULL, operation text NOT NULL, purpose text NOT NULL, version text, PRIMARY KEY(resource, operation)); \
         CREATE INDEX IF NOT EXISTS aip_consent_events_actor ON {infra}.aip_consent_events(actor_id, purpose, id); \
         CREATE OR REPLACE FUNCTION {infra}.aip_consent_append_only() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'aip_consent_events rows are append-only' USING ERRCODE='42501'; END $$; \
         CREATE OR REPLACE TRIGGER aip_consent_append_only BEFORE UPDATE ON {infra}.aip_consent_events FOR EACH ROW EXECUTE FUNCTION {infra}.aip_consent_append_only(); \
         CREATE OR REPLACE FUNCTION {infra}.aip_consent_erase_only() RETURNS trigger LANGUAGE plpgsql AS $fn$ BEGIN \
           IF TG_OP = 'DELETE' THEN \
             IF current_setting('aip.privacy_erase', true) = 'on' AND EXISTS (SELECT 1 FROM {infra}.aip_erase_requests r WHERE r.actor_id = OLD.actor_id AND r.completed_at IS NULL) THEN RETURN OLD; END IF; \
           END IF; \
           RAISE EXCEPTION 'aip_consent_events rows are removed only by the erase path of an open erase request' USING ERRCODE='42501'; END $fn$; \
         CREATE OR REPLACE TRIGGER aip_consent_erase_only BEFORE DELETE ON {infra}.aip_consent_events FOR EACH ROW EXECUTE FUNCTION {infra}.aip_consent_erase_only(); \
         CREATE OR REPLACE TRIGGER aip_consent_no_truncate BEFORE TRUNCATE ON {infra}.aip_consent_events FOR EACH STATEMENT EXECUTE FUNCTION {infra}.aip_consent_erase_only(); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_privacy_exports(id uuid PRIMARY KEY, actor_id bigint NOT NULL, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), \
           expires_at timestamptz NOT NULL, content jsonb NOT NULL, bytes integer NOT NULL); \
         CREATE INDEX IF NOT EXISTS aip_privacy_exports_actor ON {infra}.aip_privacy_exports(actor_id, expires_at); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_erase_requests(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, actor_id bigint NOT NULL, owner text NOT NULL, \
           created_at timestamptz NOT NULL DEFAULT clock_timestamp(), completed_at timestamptz); \
         CREATE UNIQUE INDEX IF NOT EXISTS aip_erase_requests_open ON {infra}.aip_erase_requests(actor_id) WHERE completed_at IS NULL; \
         CREATE TABLE IF NOT EXISTS {infra}.aip_erase_targets(request_id bigint NOT NULL REFERENCES {infra}.aip_erase_requests(id), target text NOT NULL, \
           state text NOT NULL CHECK (state IN ('PENDING','DONE','FAILED')), attempts integer NOT NULL DEFAULT 0, code text, ord integer NOT NULL, \
           updated_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(request_id, target)); \
         ALTER TABLE {infra}.aip_audit ADD COLUMN IF NOT EXISTS subject_id text; \
         ALTER TABLE {infra}.aip_audit ADD COLUMN IF NOT EXISTS delegation_id bigint; \
         ALTER TABLE {infra}.aip_audit ADD COLUMN IF NOT EXISTS redacted_at timestamptz; \
         ALTER TABLE {infra}.aip_audit ADD COLUMN IF NOT EXISTS redaction_request bigint; \
         CREATE OR REPLACE FUNCTION {infra}.aip_privacy_erase_consent(p_request bigint, p_actor bigint) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$ \
         DECLARE n bigint; BEGIN \
           IF NOT EXISTS (SELECT 1 FROM {infra}.aip_erase_requests r WHERE r.id = p_request AND r.actor_id = p_actor AND r.completed_at IS NULL) THEN \
             RAISE EXCEPTION 'no open erase request for this account' USING ERRCODE='42501'; END IF; \
           PERFORM set_config('aip.privacy_erase', 'on', true); \
           DELETE FROM {infra}.aip_consent_events WHERE actor_id = p_actor; \
           GET DIAGNOSTICS n = ROW_COUNT; \
           PERFORM set_config('aip.privacy_erase', 'off', true); \
           RETURN n; END $fn$; \
         CREATE OR REPLACE FUNCTION {infra}.aip_privacy_redact_audit(p_request bigint, p_actor bigint, p_resource text, p_target_ids text[], p_keep text[]) RETURNS bigint LANGUAGE plpgsql SECURITY DEFINER SET search_path = pg_catalog, pg_temp AS $fn$ \
         DECLARE n bigint; BEGIN \
           IF NOT EXISTS (SELECT 1 FROM {infra}.aip_erase_requests r WHERE r.id = p_request AND r.actor_id = p_actor AND r.completed_at IS NULL) THEN \
             RAISE EXCEPTION 'no open erase request for this account' USING ERRCODE='42501'; END IF; \
           PERFORM set_config('aip.audit_redaction', 'on', true); \
           UPDATE {infra}.aip_audit a SET \
             before = CASE WHEN a.resource = ANY(coalesce(p_keep, '{{}}'::text[])) THEN a.before WHEN jsonb_typeof(a.before)='object' THEN jsonb_build_object('$erased', jsonb_build_object('request', p_request, 'fields', (SELECT coalesce(jsonb_agg(k ORDER BY k),'[]'::jsonb) FROM jsonb_object_keys(a.before) k))) ELSE a.before END, \
             after = CASE WHEN a.resource = ANY(coalesce(p_keep, '{{}}'::text[])) THEN a.after WHEN jsonb_typeof(a.after)='object' THEN jsonb_build_object('$erased', jsonb_build_object('request', p_request, 'fields', (SELECT coalesce(jsonb_agg(k ORDER BY k),'[]'::jsonb) FROM jsonb_object_keys(a.after) k))) ELSE a.after END, \
             redacted_at = clock_timestamp(), redaction_request = p_request, \
             actor_id = CASE WHEN a.actor_id = p_actor THEN NULL ELSE a.actor_id END, \
             subject_id = CASE WHEN a.subject_id = p_actor::text THEN NULL ELSE a.subject_id END \
           WHERE a.redacted_at IS NULL AND ( \
             (p_resource IS NOT NULL AND a.resource = p_resource AND a.target_id::text = ANY(p_target_ids)) \
             OR (p_resource IS NULL AND (a.actor_id = p_actor OR a.subject_id = p_actor::text))); \
           GET DIAGNOSTICS n = ROW_COUNT; \
           PERFORM set_config('aip.audit_redaction', 'off', true); \
           RETURN n; END $fn$; \
         REVOKE ALL ON FUNCTION {infra}.aip_privacy_erase_consent(bigint, bigint) FROM PUBLIC; \
         REVOKE ALL ON FUNCTION {infra}.aip_privacy_redact_audit(bigint, bigint, text, text[], text[]) FROM PUBLIC; \
         COMMIT"
    )
}

// ----------------------------------------------------------------------------------------------------------------- primitives

fn digest(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for (i, p) in parts.iter().enumerate() {
        if i > 0 {
            h.update([0x1f]);
        }
        h.update(p.as_bytes());
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn subject_of(actor_id: i64) -> String {
    format!("actor:{actor_id}")
}

fn random_code(digits: u32) -> Result<String, &'static str> {
    let modulus = 10u64.pow(digits);
    let limit = u64::MAX - (u64::MAX % modulus);
    loop {
        let mut b = [0u8; 8];
        getrandom::getrandom(&mut b).map_err(|_| "WIRE.INTERNAL")?;
        let v = u64::from_le_bytes(b);
        if v < limit {
            return Ok(format!("{:0width$}", v % modulus, width = digits as usize));
        }
    }
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn normalize_target(raw: &str) -> Option<String> {
    let t = raw.trim().to_lowercase();
    ((3..=254).contains(&t.len()) && t.chars().all(|c| !c.is_control() && !c.is_whitespace())).then_some(t)
}

type R<T> = Result<T, &'static str>;
fn db_error<T>(_: T) -> &'static str {
    "WIRE.DB_UNAVAILABLE"
}

// ------------------------------------------------------------------------------------------------------------- verification

#[derive(Debug, PartialEq, Eq)]
pub enum Issued {
    /// A new code was recorded and queued for delivery.
    Queued { generation: i64 },
    /// Nothing was sent: inside the resend floor, or the destination already belongs to a verified account.
    /// The caller cannot tell the two apart.
    Suppressed,
}

/// Starts or resends a challenge. A resend bumps the generation, which invalidates the earlier code, and keeps the attempt count
/// of a still-live challenge so that resending cannot refill the guess budget.
pub async fn issue(db: &mut Client, infra: &str, cfg: &PurposeConfig, actor_id: i64, purpose: &str, raw_target: &str) -> R<Issued> {
    let target = normalize_target(raw_target).ok_or("WIRE.BAD_VALUE")?;
    let subject = subject_of(actor_id);
    let target_digest = digest(&["target", purpose, &target]);
    let mut tx = account_transaction(db).await.map_err(db_error)?;
    lock_open_account(&tx, infra, actor_id).await?;
    let owner = tx
        .query_opt(&format!("SELECT actor_id FROM {infra}.aip_account_contacts WHERE purpose=$1 AND target_digest=$2"), &[&purpose, &target_digest])
        .await
        .map_err(db_error)?;
    let row = tx
        .query_opt(
            &format!(
                "SELECT generation, attempts, expires_at > clock_timestamp(), resend_after > clock_timestamp() FROM {infra}.aip_verification_challenges \
                 WHERE subject=$1 AND purpose=$2 FOR UPDATE"
            ),
            &[&subject, &purpose],
        )
        .await
        .map_err(db_error)?;
    let (generation, attempts, throttled) = match &row {
        Some(r) => {
            let live: bool = r.get(2);
            (r.get::<_, i64>(0) + 1, if live { r.get::<_, i32>(1) } else { 0 }, r.get::<_, bool>(3))
        }
        None => (1, 0, false),
    };
    // A destination another account holds and a request inside the resend floor are answered like any other, and they also run the
    // same statements as a real issue: the work happens in a savepoint that is rolled back instead of committed. What the caller can
    // time is therefore the same for all three (SEC-13 enumeration by latency).
    let suppressed = owner.is_some() || throttled;
    let work = tx.savepoint("issue").await.map_err(db_error)?;
    let code = random_code(cfg.code_digits)?;
    let code_digest = digest(&["code", purpose, &subject, &target_digest, &generation.to_string(), &code]);
    let (ttl, floor) = (cfg.ttl_secs as f64, cfg.resend_floor_secs as f64);
    work.execute(
        &format!(
            "INSERT INTO {infra}.aip_verification_challenges(subject,purpose,target_digest,code_digest,generation,attempts,expires_at,resend_after) \
             VALUES($1,$2,$3,$4,$5,$6, clock_timestamp()+make_interval(secs=>$7), clock_timestamp()+make_interval(secs=>$8)) \
             ON CONFLICT(subject,purpose) DO UPDATE SET target_digest=EXCLUDED.target_digest, code_digest=EXCLUDED.code_digest, generation=EXCLUDED.generation, \
               attempts=EXCLUDED.attempts, issued_at=clock_timestamp(), expires_at=EXCLUDED.expires_at, resend_after=EXCLUDED.resend_after"
        ),
        &[&subject, &purpose, &target_digest, &code_digest, &generation, &attempts, &ttl, &floor],
    )
    .await
    .map_err(db_error)?;
    // An older generation can no longer succeed, so its pending delivery must not go out.
    work.execute(
        &format!(
            "UPDATE {infra}.aip_verification_deliveries SET state='CANCELLED', code=NULL, target=NULL, updated_at=clock_timestamp() \
             WHERE subject=$1 AND purpose=$2 AND state IN ('PENDING','UNKNOWN')"
        ),
        &[&subject, &purpose],
    )
    .await
    .map_err(db_error)?;
    work.execute(
        &format!("INSERT INTO {infra}.aip_verification_deliveries(subject,purpose,generation,target,code,state,ttl_secs) VALUES($1,$2,$3,$4,$5,'PENDING',$6)"),
        &[&subject, &purpose, &generation, &target, &code, &(cfg.ttl_secs as i32)],
    )
    .await
    .map_err(db_error)?;
    if suppressed {
        work.rollback().await.map_err(db_error)?;
    } else {
        work.commit().await.map_err(db_error)?;
    }
    tx.commit().await.map_err(db_error)?;
    Ok(if suppressed { Issued::Suppressed } else { Issued::Queued { generation } })
}

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Accepted,
    Wrong,
    Locked,
    Absent,
}

/// Judges a presented code in its own transaction on its own connection. A wrong guess is counted and committed here, whatever the
/// caller's business transaction does afterwards; the caller opens that transaction only after `Accepted`. The row is locked while it
/// is judged, so concurrent guesses are counted one by one.
pub async fn redeem(db: &mut Client, infra: &str, cfg: &PurposeConfig, actor_id: i64, purpose: &str, raw_target: &str, code: &str) -> R<Verdict> {
    let Some(target) = normalize_target(raw_target) else { return Ok(Verdict::Absent) };
    let subject = subject_of(actor_id);
    let target_digest = digest(&["target", purpose, &target]);
    let tx = account_transaction(db).await.map_err(db_error)?;
    lock_open_account(&tx, infra, actor_id).await?;
    let row = tx
        .query_opt(
            &format!(
                "SELECT target_digest, code_digest, generation, attempts, expires_at > clock_timestamp() FROM {infra}.aip_verification_challenges \
                 WHERE subject=$1 AND purpose=$2 FOR UPDATE"
            ),
            &[&subject, &purpose],
        )
        .await
        .map_err(db_error)?;
    // Absent, expired, locked and wrong all hash the presented code and write once to the challenge row, so the time they take is the
    // same (a missing row is hashed against placeholders and touches no row).
    let touch = format!("UPDATE {infra}.aip_verification_challenges SET attempts=attempts+$3 WHERE subject=$1 AND purpose=$2");
    let Some(row) = row else {
        let _ = digest(&["code", purpose, &subject, &target_digest, "0", code]);
        tx.execute(&touch, &[&subject, &purpose, &0_i32]).await.map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        return Ok(Verdict::Absent);
    };
    let (stored_target, stored_code, generation, attempts, live): (String, String, i64, i32, bool) =
        (row.get(0), row.get(1), row.get(2), row.get(3), row.get(4));
    let presented = digest(&["code", purpose, &subject, &stored_target, &generation.to_string(), code]);
    let right = constant_time_eq(&stored_code, &presented) & constant_time_eq(&stored_target, &target_digest);
    if !live {
        tx.execute(&format!("DELETE FROM {infra}.aip_verification_challenges WHERE subject=$1 AND purpose=$2"), &[&subject, &purpose])
            .await
            .map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        return Ok(Verdict::Absent);
    }
    if attempts >= cfg.max_attempts as i32 {
        tx.execute(&touch, &[&subject, &purpose, &0_i32]).await.map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        return Ok(Verdict::Locked);
    }
    if !right {
        tx.execute(&touch, &[&subject, &purpose, &1_i32]).await.map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        return Ok(Verdict::Wrong);
    }
    tx.execute(&format!("DELETE FROM {infra}.aip_verification_challenges WHERE subject=$1 AND purpose=$2"), &[&subject, &purpose])
        .await
        .map_err(db_error)?;
    tx.execute(
        &format!("UPDATE {infra}.aip_verification_deliveries SET state='CANCELLED', code=NULL, target=NULL, updated_at=clock_timestamp() WHERE subject=$1 AND purpose=$2 AND state IN ('PENDING','UNKNOWN')"),
        &[&subject, &purpose],
    )
    .await
    .map_err(db_error)?;
    // Another account may have verified the same destination while this code was in flight: the destination belongs to one account.
    let claimed = tx
        .execute(
            &format!(
                "INSERT INTO {infra}.aip_account_contacts(actor_id,purpose,target_digest) VALUES($1,$2,$3) \
                 ON CONFLICT(actor_id,purpose) DO UPDATE SET target_digest=EXCLUDED.target_digest, verified_at=clock_timestamp() \
                 WHERE NOT EXISTS (SELECT 1 FROM {infra}.aip_account_contacts o WHERE o.purpose=$2 AND o.target_digest=$3 AND o.actor_id<>$1)"
            ),
            &[&actor_id, &purpose, &target_digest],
        )
        .await;
    match claimed {
        Ok(1) => {}
        Ok(_) | Err(_) => {
            tx.rollback().await.map_err(db_error)?;
            return Ok(Verdict::Absent);
        }
    }
    transition_in(&tx, infra, actor_id, "ACTIVE", "contact verified", Some("PENDING")).await?;
    tx.commit().await.map_err(db_error)?;
    Ok(Verdict::Accepted)
}

// ------------------------------------------------------------------------------------------------------------ account state

pub const STATES: [&str; 4] = ["PENDING", "ACTIVE", "SUSPENDED", "CLOSED"];

/// The advisory-lock statement can wait behind another actor transaction.
/// With REPEATABLE READ (including a server/session default), that statement
/// would establish a snapshot before the wait, so later counts or CLOSED
/// checks could see stale state despite owning the lock. These lifecycle
/// transactions deliberately use a fresh snapshot for each following query.
async fn account_transaction(db: &mut Client) -> Result<tokio_postgres::Transaction<'_>, tokio_postgres::Error> {
    db.build_transaction().isolation_level(tokio_postgres::IsolationLevel::ReadCommitted).start().await
}

/// The state row may not exist yet. Serialize lifecycle changes and privacy
/// mutations on this deployment+actor, even for that first state insertion.
/// A hash collision only serializes unrelated actors; it never changes a
/// state or grants authority. Always take this before account/principal rows.
async fn lock_account(tx: &tokio_postgres::Transaction<'_>, infra: &str, actor_id: i64) -> R<()> {
    let key = format!("{infra}.aip_account_state:{actor_id}");
    tx.query_one("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", &[&key]).await.map_err(db_error)?;
    Ok(())
}

/// The existing SEC-14 cap counts only artifacts that are live on the
/// database clock. The preflight is an optimization; the authoritative check
/// must hold the same account lock as the insert.
async fn live_export_count(db: &impl GenericClient, infra: &str, actor_id: i64) -> R<i64> {
    Ok(db
        .query_one(
            &format!("SELECT count(*) FROM {infra}.aip_privacy_exports WHERE actor_id=$1 AND expires_at > clock_timestamp()"),
            &[&actor_id],
        )
        .await
        .map_err(db_error)?
        .get(0))
}

async fn lock_open_account(tx: &tokio_postgres::Transaction<'_>, infra: &str, actor_id: i64) -> R<()> {
    lock_account(tx, infra, actor_id).await?;
    let state = tx.query_opt(&format!("SELECT state FROM {infra}.aip_account_state WHERE actor_id=$1"), &[&actor_id]).await.map_err(db_error)?;
    if state.is_some_and(|row| row.get::<_, String>(0) == "CLOSED") {
        return Err("WIRE.UNAUTHENTICATED");
    }
    Ok(())
}

/// Disable every currently bound principal in the existing lifecycle model.
/// Their ordinary native write and durable grant checks take FOR SHARE on
/// these rows, so those transactions commit before closure or refuse after it.
async fn disable_principals(tx: &tokio_postgres::Transaction<'_>, schema: &str, actor_id: i64) -> R<()> {
    tx.execute(
        &format!("UPDATE {schema}.aip_principals SET enabled=false, min_iat=GREATEST(min_iat, floor(extract(epoch FROM clock_timestamp()))::bigint+1) WHERE actor_id=$1"),
        &[&actor_id],
    )
    .await
    .map_err(db_error)?;
    Ok(())
}

/// Caller holds the account lock. Closing again is safe, including the
/// operator retry of requests persisted by older versions.
async fn close_for_erase(tx: &tokio_postgres::Transaction<'_>, schema: &str, infra: &str, actor_id: i64) -> R<()> {
    let state = tx.query_opt(&format!("SELECT state FROM {infra}.aip_account_state WHERE actor_id=$1"), &[&actor_id]).await.map_err(db_error)?;
    if state.is_some_and(|row| row.get::<_, String>(0) == "CLOSED") {
        // Repeating an existing closure does not raise the floor again. A
        // principal newly enabled outside this lifecycle is still disabled.
        tx.execute(
            &format!("UPDATE {schema}.aip_principals SET enabled=false, min_iat=GREATEST(min_iat, floor(extract(epoch FROM clock_timestamp()))::bigint+1) WHERE actor_id=$1 AND enabled"),
            &[&actor_id],
        )
        .await
        .map_err(db_error)?;
        return Ok(());
    }
    disable_principals(tx, schema, actor_id).await?;
    transition_in(tx, infra, actor_id, "CLOSED", "erased", None).await
}

/// Moves an account to `to` and records the event. With `only_from`, a different current state is left alone. CLOSED is final.
async fn transition_in(db: &impl GenericClient, infra: &str, actor_id: i64, to: &str, reason: &str, only_from: Option<&str>) -> R<()> {
    let current: Option<String> = db
        .query_opt(&format!("SELECT state FROM {infra}.aip_account_state WHERE actor_id=$1 FOR UPDATE"), &[&actor_id])
        .await
        .map_err(db_error)?
        .map(|r| r.get(0));
    if current.as_deref() == Some("CLOSED") || current.as_deref() == Some(to) {
        return Ok(());
    }
    if only_from.is_some() && current.as_deref() != only_from {
        return Ok(());
    }
    db.execute(
        &format!(
            "INSERT INTO {infra}.aip_account_state(actor_id,state,reason) VALUES($1,$2,$3) \
             ON CONFLICT(actor_id) DO UPDATE SET state=EXCLUDED.state, reason=EXCLUDED.reason, updated_at=clock_timestamp()"
        ),
        &[&actor_id, &to, &reason],
    )
    .await
    .map_err(db_error)?;
    db.execute(
        &format!("INSERT INTO {infra}.aip_account_events(actor_id,from_state,to_state,reason) VALUES($1,$2,$3,$4)"),
        &[&actor_id, &current, &to, &reason],
    )
    .await
    .map_err(db_error)?;
    Ok(())
}

/// Operator-side account lifecycle. SUSPENDED and CLOSED disable every principal bound to the actor and raise the revocation floor, so
/// live sessions stop on their next check; ACTIVE after SUSPENDED enables them again. CLOSED cannot be left.
pub async fn set_account_state(db: &mut Client, schema: &str, infra: &str, actor_id: i64, to: &str, reason: &str) -> Result<Value, String> {
    if !STATES.contains(&to) || reason.is_empty() || reason.len() > 200 || actor_id <= 0 {
        return Err("invalid account state request".into());
    }
    let tx = account_transaction(db).await.map_err(|e| e.to_string())?;
    lock_account(&tx, infra, actor_id).await.map_err(str::to_string)?;
    let current: Option<String> = tx
        .query_opt(&format!("SELECT state FROM {infra}.aip_account_state WHERE actor_id=$1 FOR UPDATE"), &[&actor_id])
        .await
        .map_err(|e| e.to_string())?
        .map(|r| r.get(0));
    if current.as_deref() == Some("CLOSED") && to != "CLOSED" {
        return Err("a closed account cannot be reopened".into());
    }
    transition_in(&tx, infra, actor_id, to, reason, None).await.map_err(str::to_string)?;
    match to {
        "SUSPENDED" | "CLOSED" => {
            disable_principals(&tx, schema, actor_id).await.map_err(str::to_string)?;
        }
        "ACTIVE" if current.as_deref() == Some("SUSPENDED") => {
            tx.execute(&format!("UPDATE {schema}.aip_principals SET enabled=true WHERE actor_id=$1"), &[&actor_id])
                .await
                .map_err(|e| e.to_string())?;
        }
        _ => {}
    }
    tx.commit().await.map_err(|e| e.to_string())?;
    Ok(json!({"ok":true,"actorId":actor_id,"state":to,"previous":current}))
}

// ----------------------------------------------------------------------------------------------------------------- delivery

/// One delivery sweep. The row is claimed (`SENDING`, attempt counted) and committed before the request leaves, so a crash or a lost
/// answer is an `UNKNOWN` outcome, never a silent loss or an unbounded resend. A definite refusal retries with backoff up to the limit.
/// The code and the destination are cleared as soon as the row is final.
pub async fn deliver_due(db: &mut Client, infra: &str, cfg: &DeliveryConfig, secret: &[u8], http: &reqwest::Client) -> R<usize> {
    // A crashed sender left rows in SENDING: the outcome of those requests is unknown.
    db.execute(
        &format!("UPDATE {infra}.aip_verification_deliveries SET state='UNKNOWN', updated_at=clock_timestamp() WHERE state='SENDING' AND updated_at < clock_timestamp() - interval '2 minutes'"),
        &[],
    )
    .await
    .map_err(db_error)?;
    let mut sent = 0;
    loop {
        let tx = db.transaction().await.map_err(db_error)?;
        let row = tx
            .query_opt(
                &format!(
                    "SELECT id, subject, purpose, generation, target, code, attempts, ttl_secs FROM {infra}.aip_verification_deliveries \
                     WHERE state='PENDING' AND next_attempt_at <= clock_timestamp() ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED"
                ),
                &[],
            )
            .await
            .map_err(db_error)?;
        let Some(row) = row else {
            tx.commit().await.map_err(db_error)?;
            return Ok(sent);
        };
        let id: i64 = row.get(0);
        let (purpose, generation, target, code, attempts, ttl): (String, i64, Option<String>, Option<String>, i32, i32) =
            (row.get(2), row.get(3), row.get(4), row.get(5), row.get(6), row.get(7));
        tx.execute(
            &format!("UPDATE {infra}.aip_verification_deliveries SET state='SENDING', attempts=attempts+1, updated_at=clock_timestamp() WHERE id=$1"),
            &[&id],
        )
        .await
        .map_err(db_error)?;
        tx.commit().await.map_err(db_error)?;
        let (Some(target), Some(code)) = (target, code) else {
            db.execute(
                &format!("UPDATE {infra}.aip_verification_deliveries SET state='CANCELLED', updated_at=clock_timestamp() WHERE id=$1"),
                &[&id],
            )
            .await
            .map_err(db_error)?;
            continue;
        };
        let body = json!({"id": id, "kind": "verification", "purpose": purpose, "target": target, "code": code, "generation": generation, "expiresInSecs": ttl}).to_string();
        let timestamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let message_id = format!("verification-{id}");
        let signature = aip_execution::integrations::standard_webhook_signature(secret, &message_id, timestamp, body.as_bytes());
        let response = http
            .post(&cfg.url)
            .timeout(std::time::Duration::from_millis(cfg.timeout_ms))
            .header("content-type", "application/json")
            .header("webhook-id", &message_id)
            .header("webhook-timestamp", timestamp.to_string())
            .header("webhook-signature", format!("v1,{signature}"))
            .body(body)
            .send()
            .await;
        // Definite: the gateway answered 2xx (sent) or refused before acting (connection failure, 4xx other than 408/429).
        let outcome = match &response {
            Ok(r) if r.status().is_success() => "SENT",
            Ok(r) if r.status().is_client_error() && !matches!(r.status().as_u16(), 408 | 429) => "REFUSED",
            Err(e) if e.is_connect() => "REFUSED",
            _ => "UNKNOWN",
        };
        match outcome {
            "SENT" => {
                db.execute(&format!("UPDATE {infra}.aip_verification_deliveries SET state='SENT', code=NULL, target=NULL, updated_at=clock_timestamp() WHERE id=$1"), &[&id])
                    .await
                    .map_err(db_error)?;
                sent += 1;
            }
            "REFUSED" if attempts + 1 < cfg.max_attempts as i32 => {
                let backoff = f64::from(2i32.pow(attempts.min(10) as u32)) * 5.0;
                db.execute(
                    &format!("UPDATE {infra}.aip_verification_deliveries SET state='PENDING', next_attempt_at=clock_timestamp()+make_interval(secs=>$2), updated_at=clock_timestamp() WHERE id=$1"),
                    &[&id, &backoff],
                )
                .await
                .map_err(db_error)?;
            }
            "REFUSED" => {
                db.execute(&format!("UPDATE {infra}.aip_verification_deliveries SET state='FAILED', code=NULL, target=NULL, updated_at=clock_timestamp() WHERE id=$1"), &[&id])
                    .await
                    .map_err(db_error)?;
            }
            _ => {
                db.execute(
                    &format!("UPDATE {infra}.aip_verification_deliveries SET state='UNKNOWN', updated_at=clock_timestamp() WHERE id=$1"),
                    &[&id],
                )
                .await
                .map_err(db_error)?;
            }
        }
    }
}

/// Operator: requeue an UNKNOWN delivery (the gateway deduplicates on `webhook-id`) or give up on it.
pub async fn resolve_delivery(db: &Client, infra: &str, id: i64, retry: bool) -> Result<bool, String> {
    let sql = if retry {
        format!("UPDATE {infra}.aip_verification_deliveries SET state='PENDING', next_attempt_at=clock_timestamp(), updated_at=clock_timestamp() WHERE id=$1 AND state='UNKNOWN' AND code IS NOT NULL")
    } else {
        format!("UPDATE {infra}.aip_verification_deliveries SET state='FAILED', code=NULL, target=NULL, updated_at=clock_timestamp() WHERE id=$1 AND state='UNKNOWN'")
    };
    Ok(db.execute(&sql, &[&id]).await.map_err(|e| e.to_string())? == 1)
}

pub async fn list_deliveries(db: &Client, infra: &str, limit: i64) -> Result<Vec<Value>, String> {
    let rows = db
        .query(
            &format!("SELECT id, subject, purpose, generation, state, attempts, created_at::text FROM {infra}.aip_verification_deliveries ORDER BY id DESC LIMIT $1"),
            &[&limit.clamp(1, 500)],
        )
        .await
        .map_err(|e| e.to_string())?;
    Ok(rows
        .iter()
        .map(|r| json!({"id": r.get::<_, i64>(0), "subject": r.get::<_, String>(1), "purpose": r.get::<_, String>(2), "generation": r.get::<_, i64>(3), "state": r.get::<_, String>(4), "attempts": r.get::<_, i32>(5), "createdAt": r.get::<_, String>(6)}))
        .collect())
}

/// Removes expired challenges and exports, and clears the codes of deliveries that can no longer be used. Run periodically.
pub async fn purge(db: &Client, infra: &str) -> R<()> {
    for sql in [
        format!("DELETE FROM {infra}.aip_verification_challenges WHERE expires_at < clock_timestamp() - interval '1 hour'"),
        format!("DELETE FROM {infra}.aip_privacy_exports WHERE expires_at < clock_timestamp()"),
        format!(
            "UPDATE {infra}.aip_verification_deliveries d SET state='CANCELLED', code=NULL, target=NULL, updated_at=clock_timestamp() \
             WHERE d.state IN ('PENDING','UNKNOWN') AND d.created_at + make_interval(secs => d.ttl_secs) < clock_timestamp()"
        ),
    ] {
        db.execute(&sql, &[]).await.map_err(db_error)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------- erase

pub struct EraseContext<'a> {
    pub schema: &'a str,
    pub infra: &'a str,
    pub facts: &'a Value,
    pub config: &'a PrivacyConfig,
    /// The object store of this deployment, when it has one. Without it the `objects` target cannot reach external bytes and says so.
    pub objects: Option<&'a crate::infrastructure::ObjectStorage>,
    /// SEC-02: the tenant model of a tenant-isolated deployment. Scoped data and the durable objects of a tenant can only be reached
    /// through that tenant's fence, so an erase visits every tenant the account belongs to (see `erase_targets`).
    pub tenancy: Option<&'a crate::tenancy::Model>,
    /// The account's identity as the membership table spells it (the actor resource id), used to enter a tenant's fence.
    pub actor_ref: &'a str,
}

fn table_exists_sql() -> &'static str {
    "SELECT to_regclass($1) IS NOT NULL"
}

async fn exists(db: &impl GenericClient, name: &str) -> R<bool> {
    Ok(db.query_one(table_exists_sql(), &[&name]).await.map_err(db_error)?.get(0))
}

/// The targets of an erase. Without tenancy: every configured resource, then the account's jobs, files, objects and the rest. Under
/// tenancy a target that touches tenant data is repeated for each tenant the account has a membership row for
/// (`tenant:<id>:<target>`), because a tenant's rows and the durable objects owned in it are reachable only inside its fence; the plain
/// jobs, files and objects targets stay for what was made before tenancy was turned on. The account-wide targets are never per tenant.
fn erase_targets(config: &PrivacyConfig, scope: Option<(&crate::tenancy::Model, &[String])>) -> Vec<String> {
    let tenants: &[String] = scope.map_or(&[], |(_, tenants)| tenants);
    let mut t: Vec<String> = Vec::new();
    if let Some(e) = &config.erase {
        for r in &e.resources {
            match scope {
                Some((model, _)) if model.is_scoped(&r.resource) => {
                    t.extend(tenants.iter().map(|tenant| format!("tenant:{tenant}:resource:{}", r.resource)))
                }
                _ => t.push(format!("resource:{}", r.resource)),
            }
        }
    }
    for target in ["jobs", "files", "objects"] {
        t.push(target.to_owned());
        t.extend(tenants.iter().map(|tenant| format!("tenant:{tenant}:{target}")));
    }
    t.extend(["exports", "verification", "consent", "audit", "account"].map(String::from));
    t
}

/// Record the request, all targets and irrevocable logical account closure
/// in one transaction. Physical deletion follows separately. A concurrent
/// already-admitted repeat observes the same request, even if it just finished.
pub async fn request_erase(db: &mut Client, ctx: &EraseContext<'_>, actor_id: i64, owner: &str) -> R<i64> {
    let infra = ctx.infra;
    let tx = account_transaction(db).await.map_err(db_error)?;
    lock_account(&tx, infra, actor_id).await?;
    if let Some(existing) = tx
        .query_opt(&format!("SELECT id FROM {infra}.aip_erase_requests WHERE actor_id=$1 ORDER BY id DESC LIMIT 1"), &[&actor_id])
        .await
        .map_err(db_error)?
    {
        close_for_erase(&tx, ctx.schema, infra, actor_id).await?;
        tx.commit().await.map_err(db_error)?;
        return Ok(existing.get(0));
    }
    close_for_erase(&tx, ctx.schema, infra, actor_id).await?;
    // Membership enumeration follows the principal fence, so an admitted
    // native mutation of this actor has committed before this snapshot.
    let tenants: Vec<String> = match ctx.tenancy {
        Some(model) => crate::tenancy::member_tenants_in(model, &tx, ctx.schema, ctx.actor_ref)
            .await
            .map_err(db_error)?
            .into_iter()
            .map(|(tenant, _)| tenant)
            .collect(),
        None => Vec::new(),
    };
    let id: i64 = tx
        .query_one(&format!("INSERT INTO {infra}.aip_erase_requests(actor_id, owner) VALUES($1,$2) RETURNING id"), &[&actor_id, &owner])
        .await
        .map_err(db_error)?
        .get(0);
    let scope = ctx.tenancy.map(|model| (model, tenants.as_slice()));
    for (ord, target) in erase_targets(ctx.config, scope).iter().enumerate() {
        tx.execute(
            &format!("INSERT INTO {infra}.aip_erase_targets(request_id,target,state,ord) VALUES($1,$2,'PENDING',$3)"),
            &[&id, target, &(ord as i32)],
        )
        .await
        .map_err(db_error)?;
    }
    tx.commit().await.map_err(db_error)?;
    Ok(id)
}

/// Runs every target of a request that is not DONE, each in its own transaction. A failed target is recorded FAILED with a stable
/// code and attempt count and does not stop the others; retrying runs only the targets that are not DONE.
pub async fn run_erase(db: &mut Client, ctx: &EraseContext<'_>, request_id: i64) -> R<Value> {
    let infra = ctx.infra;
    let request = db
        .query_opt(&format!("SELECT actor_id, owner FROM {infra}.aip_erase_requests WHERE id=$1"), &[&request_id])
        .await
        .map_err(db_error)?
        .ok_or("WIRE.NOT_FOUND")?;
    let (actor_id, owner): (i64, String) = (request.get(0), request.get(1));
    // Also fence an open request created by an older binary before retrying
    // any remaining physical target. Already-DONE target receipts stay intact.
    {
        let tx = account_transaction(db).await.map_err(db_error)?;
        lock_account(&tx, infra, actor_id).await?;
        close_for_erase(&tx, ctx.schema, infra, actor_id).await?;
        tx.commit().await.map_err(db_error)?;
    }
    let targets: Vec<String> = db
        .query(&format!("SELECT target FROM {infra}.aip_erase_targets WHERE request_id=$1 AND state<>'DONE' ORDER BY ord"), &[&request_id])
        .await
        .map_err(db_error)?
        .iter()
        .map(|r| r.get(0))
        .collect();
    for target in targets {
        let result = erase_target(db, ctx, request_id, actor_id, &owner, &target).await;
        let (state, code) = match result {
            Ok(note) => ("DONE", note),
            Err(code) => ("FAILED", Some(code.to_string())),
        };
        db.execute(
            &format!(
                "UPDATE {infra}.aip_erase_targets SET state=$3, code=$4, attempts=attempts+1, updated_at=clock_timestamp() WHERE request_id=$1 AND target=$2"
            ),
            &[&request_id, &target, &state, &code],
        )
        .await
        .map_err(db_error)?;
    }
    db.execute(
        &format!(
            "UPDATE {infra}.aip_erase_requests SET completed_at=clock_timestamp() WHERE id=$1 AND completed_at IS NULL \
             AND NOT EXISTS (SELECT 1 FROM {infra}.aip_erase_targets WHERE request_id=$1 AND state<>'DONE')"
        ),
        &[&request_id],
    )
    .await
    .map_err(db_error)?;
    erase_status(db, infra, request_id).await
}

pub async fn erase_status(db: &impl GenericClient, infra: &str, request_id: i64) -> R<Value> {
    let head = db
        .query_opt(&format!("SELECT actor_id, created_at::text, completed_at::text FROM {infra}.aip_erase_requests WHERE id=$1"), &[&request_id])
        .await
        .map_err(db_error)?
        .ok_or("WIRE.NOT_FOUND")?;
    let rows = db
        .query(&format!("SELECT target, state, attempts, code FROM {infra}.aip_erase_targets WHERE request_id=$1 ORDER BY ord"), &[&request_id])
        .await
        .map_err(db_error)?;
    let targets: Vec<Value> = rows
        .iter()
        .map(|r| json!({"target": r.get::<_, String>(0), "state": r.get::<_, String>(1), "attempts": r.get::<_, i32>(2), "code": r.get::<_, Option<String>>(3)}))
        .collect();
    let state = if targets.iter().any(|t| t["state"] == "FAILED") {
        "FAILED"
    } else if targets.iter().any(|t| t["state"] == "PENDING") {
        "PENDING"
    } else {
        "DONE"
    };
    Ok(
        json!({"id": request_id, "actorId": head.get::<_, i64>(0), "state": state, "createdAt": head.get::<_, String>(1), "completedAt": head.get::<_, Option<String>>(2), "targets": targets}),
    )
}

/// Whether the SECURITY DEFINER erase functions are installed. They are the only way the erase path touches `aip_audit` and
/// `aip_consent_events`, so a runtime role needs `EXECUTE` on them and no `UPDATE`/`DELETE` on those tables.
pub async fn erase_functions_installed(db: &impl GenericClient, infra: &str) -> R<bool> {
    Ok(db
        .query_one(
            "SELECT to_regprocedure($1) IS NOT NULL AND to_regprocedure($2) IS NOT NULL",
            &[
                &format!("{infra}.aip_privacy_erase_consent(bigint,bigint)"),
                &format!("{infra}.aip_privacy_redact_audit(bigint,bigint,text,text[],text[])"),
            ],
        )
        .await
        .map_err(db_error)?
        .get(0))
}

const OBJECT_PAGE_KEYS: u16 = 1000;
/// A single erase attempt walks at most this many listing pages (a million keys); the rest is left to a retry.
const OBJECT_MAX_PAGES: usize = 1000;

/// Deletes every external object of `owner`. Order matters for honesty: open multipart uploads are aborted, every key under the
/// owner's prefix is deleted through the store (not only those the ledger knows), and only then are the ledger rows dropped. A presigned
/// upload that is still valid could recreate an object after the sweep, so the target stays FAILED (retry later) until the last
/// reservation of the owner has expired.
async fn erase_objects(db: &mut Client, ctx: &EraseContext<'_>, owner: &str) -> Result<Option<String>, &'static str> {
    use crate::infrastructure::ObjectStorage;
    let ledger = format!("{}.aip_object_ledger", ctx.infra);
    let ledger_present = exists(&*db, &ledger).await?;
    let store = match ctx.objects {
        None => {
            if ledger_present {
                let held: i64 = db.query_one(&format!("SELECT count(*) FROM {ledger} WHERE owner=$1"), &[&owner]).await.map_err(db_error)?.get(0);
                if held > 0 {
                    return Err("WIRE.ERASE_EXTERNAL_OBJECTS_UNSUPPORTED");
                }
            }
            return Ok(None);
        }
        Some(ObjectStorage::Local(local)) => {
            let (local, owner) = (local.clone(), owner.to_string());
            let removed = tokio::task::spawn_blocking(move || local.erase_owner(&owner))
                .await
                .map_err(|_| "WIRE.ERASE_OBJECTS_FAILED")?
                .map_err(|_| "WIRE.ERASE_OBJECTS_FAILED")?;
            return Ok(Some(format!("OBJECTS_REMOVED:{removed}")));
        }
        Some(ObjectStorage::S3(s3)) => s3.for_owner(owner).map_err(|_| "WIRE.ERASE_OBJECTS_FAILED")?,
        Some(ObjectStorage::GcsHmac(gcs)) => gcs.for_owner(owner).map_err(|_| "WIRE.ERASE_OBJECTS_FAILED")?.s3_compatible_store().clone(),
    };
    let failed = |_: aip_execution::objects::Error| "WIRE.ERASE_OBJECTS_FAILED";
    if ledger_present {
        let uploads = db
            .query(&format!("SELECT object_id, upload_id FROM {ledger} WHERE owner=$1 AND kind='MULTIPART' AND upload_id IS NOT NULL"), &[&owner])
            .await
            .map_err(db_error)?;
        for row in &uploads {
            let key = aip_execution::objects::ObjectKey::parse(&row.get::<_, String>(0)).map_err(failed)?;
            let upload = aip_execution::objects::MultipartUpload { key, upload_id: row.get(1) };
            match store.abort_multipart(&upload).await {
                Ok(()) | Err(aip_execution::objects::Error::NotFound) => {}
                Err(error) => return Err(failed(error)),
            }
        }
    }
    let mut token: Option<String> = None;
    let mut removed = 0usize;
    let mut finished = false;
    for _ in 0..OBJECT_MAX_PAGES {
        let page = store.list_objects_v2(OBJECT_PAGE_KEYS, token.as_deref()).await.map_err(failed)?;
        for (key, _) in &page.items {
            if store.delete_object(key).await.map_err(failed)? {
                removed += 1;
            }
        }
        match page.next_token {
            Some(next) => token = Some(next),
            None => {
                finished = true;
                break;
            }
        }
    }
    if !finished {
        return Err("WIRE.ERASE_OBJECTS_FAILED");
    }
    if ledger_present {
        let in_flight: i64 = db
            .query_one(
                &format!("SELECT count(*) FROM {ledger} WHERE owner=$1 AND kind='PUT' AND state='PENDING' AND expires_at > clock_timestamp()"),
                &[&owner],
            )
            .await
            .map_err(db_error)?
            .get(0);
        if in_flight > 0 {
            return Err("WIRE.ERASE_UPLOADS_IN_FLIGHT");
        }
        let tx = db.transaction().await.map_err(db_error)?;
        let infra = ctx.infra;
        for table in ["aip_object_parts", "aip_object_ledger", "aip_object_owners"] {
            if exists(&tx, &format!("{infra}.{table}")).await? {
                tx.execute(&format!("DELETE FROM {infra}.{table} WHERE owner=$1"), &[&owner]).await.map_err(db_error)?;
            }
        }
        tx.commit().await.map_err(db_error)?;
    }
    Ok(Some(format!("OBJECTS_REMOVED:{removed}")))
}

/// Redacts audit rows through the definer function: of the given resource's rows with these target ids, or (resource `None`) every
/// row where the account is the actor or the subject. Rows of a `retain` resource keep their snapshots (the row itself is retained, so
/// its history is too) and lose only the erased person's identity.
async fn redact_audit(
    tx: &impl GenericClient,
    ctx: &EraseContext<'_>,
    request_id: i64,
    actor_id: i64,
    resource: Option<&str>,
    ids: Option<&[String]>,
) -> R<()> {
    let keep: Vec<String> = ctx
        .config
        .erase
        .iter()
        .flat_map(|e| e.resources.iter())
        .filter(|r| r.disposition == Disposition::Retain)
        .map(|r| r.resource.clone())
        .collect();
    tx.query_one(&format!("SELECT {}.aip_privacy_redact_audit($1,$2,$3,$4,$5)", ctx.infra), &[&request_id, &actor_id, &resource, &ids, &keep])
        .await
        .map_err(map_erase_error)?;
    Ok(())
}

async fn erase_target(
    db: &mut Client,
    ctx: &EraseContext<'_>,
    request_id: i64,
    actor_id: i64,
    owner: &str,
    target: &str,
) -> Result<Option<String>, &'static str> {
    let Some(rest) = target.strip_prefix("tenant:") else {
        // Not a tenant's target: what an erase reaches without a fence, owned by the account's own (tenant-less) owner.
        let base = spike_v3_write::tenant_ctx::base_of_owner(owner);
        return erase_target_in(db, ctx, request_id, actor_id, base, target).await;
    };
    // A tenant's target runs inside that tenant's fence, over this connection, and only while the account is still an active member:
    // a departed member's rows cannot be reached, which is said (`WIRE.ERASE_TENANT_UNREACHABLE`) instead of reported as erased.
    let (tenant, inner) = rest.split_once(':').ok_or("WIRE.ERASE_TARGET_UNKNOWN")?;
    let model = ctx.tenancy.ok_or("WIRE.ERASE_TARGET_UNKNOWN")?;
    if !crate::tenancy::is_member(model, db, ctx.schema, ctx.actor_ref, tenant).await.map_err(db_error)? {
        return Err("WIRE.ERASE_TENANT_UNREACHABLE");
    }
    let context = crate::tenancy::TenantContext { actor: ctx.actor_ref.to_owned(), tenant: tenant.to_owned() };
    crate::tenancy::enter(db, &context).await.map_err(db_error)?;
    let tenant_owner = spike_v3_write::tenant_ctx::owner_in(spike_v3_write::tenant_ctx::base_of_owner(owner), tenant, ctx.actor_ref);
    let result = erase_target_in(db, ctx, request_id, actor_id, &tenant_owner, inner).await;
    // A connection that cannot leave the tenant is not handed back to anything else: its release resets the session.
    crate::tenancy::leave(db).await.map_err(db_error)?;
    result
}

async fn erase_target_in(
    db: &mut Client,
    ctx: &EraseContext<'_>,
    request_id: i64,
    actor_id: i64,
    owner: &str,
    target: &str,
) -> Result<Option<String>, &'static str> {
    let (schema, infra) = (ctx.schema, ctx.infra);
    if target == "objects" {
        return erase_objects(db, ctx, owner).await;
    }
    if !erase_functions_installed(&*db, infra).await? {
        return Err("WIRE.ERASE_NOT_INSTALLED");
    }
    let audit = format!("{infra}.aip_audit");
    let audit_present = exists(&*db, &audit).await?;
    let tx = if target == "account" { account_transaction(db).await } else { db.transaction().await }.map_err(db_error)?;
    let note = match target {
        t if t.starts_with("resource:") => {
            let name = &t["resource:".len()..];
            let cfg = ctx.config.erase.as_ref().and_then(|e| e.resources.iter().find(|r| r.resource == name)).ok_or("WIRE.ERASE_TARGET_UNKNOWN")?;
            let table = spike_v2_read::sqlgen::table(name);
            let owner_col = spike_v2_read::sqlgen::column(ctx.facts, name, &cfg.owner_field).ok_or("WIRE.ERASE_TARGET_UNKNOWN")?;
            let has_id = spike_v2_read::sqlgen::column(ctx.facts, name, "id").is_some();
            if audit_present && has_id && cfg.disposition != Disposition::Retain {
                // The row's own history goes, and so does the erased person's identity on it (as actor, or as the subject of a delegation).
                let ids: Vec<String> = tx
                    .query(&format!("SELECT id::text FROM {table} WHERE {owner_col}=$1"), &[&actor_id])
                    .await
                    .map_err(db_error)?
                    .iter()
                    .map(|r| r.get(0))
                    .collect();
                if !ids.is_empty() {
                    redact_audit(&tx, ctx, request_id, actor_id, Some(name), Some(&ids)).await?;
                }
            }
            match cfg.disposition {
                Disposition::Retain => Some("RETAINED".to_string()),
                Disposition::Delete => {
                    tx.execute(&format!("DELETE FROM {table} WHERE {owner_col}=$1"), &[&actor_id]).await.map_err(map_erase_error)?;
                    None
                }
                Disposition::Anonymize => {
                    let sets: Vec<String> = cfg
                        .anonymize
                        .iter()
                        .map(|f| spike_v2_read::sqlgen::column(ctx.facts, name, f).map(|c| format!("{c}=NULL")).ok_or("WIRE.ERASE_TARGET_UNKNOWN"))
                        .collect::<Result<_, _>>()?;
                    tx.execute(&format!("UPDATE {table} SET {} WHERE {owner_col}=$1", sets.join(", ")), &[&actor_id])
                        .await
                        .map_err(map_erase_error)?;
                    None
                }
            }
        }
        "jobs" => {
            let jobs = format!("{schema}.aip_jobs");
            if exists(&tx, &jobs).await? {
                let active: i64 = tx
                    .query_one(&format!("SELECT count(*) FROM {jobs} WHERE owner=$1 AND state NOT IN ('SUCCEEDED','FAILED','CANCELLED')"), &[&owner])
                    .await
                    .map_err(db_error)?
                    .get(0);
                if active > 0 {
                    tx.rollback().await.ok();
                    return Err("WIRE.ERASE_JOBS_ACTIVE");
                }
                let effects = format!("{schema}.aip_effects");
                if exists(&tx, &effects).await? {
                    tx.execute(&format!("DELETE FROM {effects} WHERE run_id IN (SELECT id FROM {jobs} WHERE owner=$1)"), &[&owner])
                        .await
                        .map_err(map_erase_error)?;
                }
                tx.execute(&format!("DELETE FROM {jobs} WHERE owner=$1"), &[&owner]).await.map_err(map_erase_error)?;
            }
            None
        }
        "files" => {
            let files = format!("{schema}.aip_files");
            if exists(&tx, &files).await? {
                tx.execute(&format!("DELETE FROM {files} WHERE owner=$1"), &[&owner]).await.map_err(db_error)?;
            }
            None
        }
        "exports" => {
            tx.execute(&format!("DELETE FROM {infra}.aip_privacy_exports WHERE actor_id=$1"), &[&actor_id]).await.map_err(db_error)?;
            None
        }
        "verification" => {
            let subject = subject_of(actor_id);
            tx.execute(&format!("DELETE FROM {infra}.aip_verification_challenges WHERE subject=$1"), &[&subject]).await.map_err(db_error)?;
            tx.execute(
                &format!("UPDATE {infra}.aip_verification_deliveries SET state=CASE WHEN state IN ('SENT','FAILED') THEN state ELSE 'CANCELLED' END, code=NULL, target=NULL, updated_at=clock_timestamp() WHERE subject=$1"),
                &[&subject],
            )
            .await
            .map_err(db_error)?;
            tx.execute(&format!("DELETE FROM {infra}.aip_account_contacts WHERE actor_id=$1"), &[&actor_id]).await.map_err(db_error)?;
            None
        }
        "consent" => {
            tx.query_one(&format!("SELECT {infra}.aip_privacy_erase_consent($1,$2)"), &[&request_id, &actor_id]).await.map_err(map_erase_error)?;
            None
        }
        "audit" => {
            if audit_present {
                redact_audit(&tx, ctx, request_id, actor_id, None, None).await?;
            }
            None
        }
        "account" => {
            lock_account(&tx, infra, actor_id).await?;
            close_for_erase(&tx, schema, infra, actor_id).await?;
            None
        }
        _ => return Err("WIRE.ERASE_TARGET_UNKNOWN"),
    };
    tx.commit().await.map_err(db_error)?;
    Ok(note)
}

fn map_erase_error(e: tokio_postgres::Error) -> &'static str {
    match e.code().map(|c| c.code()) {
        Some("23503") => "WIRE.ERASE_BLOCKED_BY_REFERENCE",
        Some("23502") | Some("23514") => "WIRE.ERASE_ANONYMIZE_INVALID",
        Some("42501") => "WIRE.ERASE_NOT_PERMITTED",
        _ => "WIRE.DB_UNAVAILABLE",
    }
}

// ------------------------------------------------------------------------------------------------------------------ routes

fn fail(code: &str) -> Value {
    json!({"ok": false, "code": code})
}

/// The one body a failed confirmation gets: a wrong, locked, absent or expired code are not told apart.
fn confirmation_failed() -> Value {
    json!({"ok": false, "code": "WIRE.VERIFICATION_FAILED", "msg": "확인하지 못함"})
}

fn exact(body: &Value, keys: &[&str]) -> bool {
    body.as_object().is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())) && keys.iter().all(|k| o.contains_key(*k)))
}

fn text<'a>(body: &'a Value, key: &str, max: usize) -> Option<&'a str> {
    body.get(key).and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= max)
}

pub struct Handler<'a> {
    pub runtime: &'a PrivacyRuntime,
    pub schema: &'a str,
    pub infra: &'a str,
    pub facts: &'a Value,
    pub wire: spike_v2_read::id_wire::IdWire,
    pub actor_id: i64,
    pub owner: &'a str,
    pub objects: Option<&'a crate::infrastructure::ObjectStorage>,
    /// SEC-02: the tenant model of a tenant-isolated deployment, and the account's identity as the membership table spells it.
    pub tenancy: Option<&'a crate::tenancy::Model>,
    pub actor_ref: &'a str,
}

impl Handler<'_> {
    pub async fn handle(&self, db: &mut Client, path: &str, body: &Value) -> Value {
        let started = tokio::time::Instant::now();
        let answer = match self.route(db, path, body).await {
            Ok(v) => v,
            Err(code) => fail(code),
        };
        // The two routes an enumerating caller times answer no sooner than the configured floor, whatever path they took.
        if matches!(path, "/verify/start" | "/verify/confirm") {
            if let Some(v) = &self.runtime.config.verification {
                tokio::time::sleep_until(started + std::time::Duration::from_millis(v.min_response_ms)).await;
            }
        }
        answer
    }

    async fn route(&self, db: &mut Client, path: &str, body: &Value) -> R<Value> {
        let infra = self.infra;
        let cfg = &self.runtime.config;
        match path {
            "/verify/start" | "/verify/confirm" | "/verify/status" => {
                let v = cfg.verification.as_ref().ok_or("WIRE.NOT_FOUND")?;
                if path == "/verify/status" {
                    if !exact(body, &[]) {
                        return Err("WIRE.BAD_REQUEST");
                    }
                    let state: Option<String> = db
                        .query_opt(&format!("SELECT state FROM {infra}.aip_account_state WHERE actor_id=$1"), &[&self.actor_id])
                        .await
                        .map_err(db_error)?
                        .map(|r| r.get(0));
                    let verified: Vec<String> = db
                        .query(&format!("SELECT purpose FROM {infra}.aip_account_contacts WHERE actor_id=$1 ORDER BY purpose"), &[&self.actor_id])
                        .await
                        .map_err(db_error)?
                        .iter()
                        .map(|r| r.get(0))
                        .collect();
                    return Ok(json!({"ok": true, "state": state.unwrap_or_else(|| "ACTIVE".into()), "verified": verified}));
                }
                let keys: &[&str] = if path == "/verify/start" { &["purpose", "target"] } else { &["purpose", "target", "code"] };
                if !exact(body, keys) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let purpose = text(body, "purpose", 32).ok_or("WIRE.BAD_REQUEST")?;
                let target = text(body, "target", 254).ok_or("WIRE.BAD_REQUEST")?;
                let pc = v.purposes.get(purpose).ok_or("WIRE.BAD_REQUEST")?;
                if path == "/verify/start" {
                    // Queued and suppressed answer alike: the caller learns nothing about the destination or the floor.
                    issue(db, infra, pc, self.actor_id, purpose, target).await?;
                    return Ok(json!({"ok": true, "accepted": true, "expiresInSecs": pc.ttl_secs}));
                }
                let code = text(body, "code", 16).ok_or("WIRE.BAD_REQUEST")?;
                return Ok(match redeem(db, infra, pc, self.actor_id, purpose, target, code).await? {
                    Verdict::Accepted => json!({"ok": true, "verified": true, "purpose": purpose}),
                    _ => confirmation_failed(),
                });
            }
            "/privacy/consent" | "/privacy/consents" => {
                let c = cfg.consent.as_ref().ok_or("WIRE.NOT_FOUND")?;
                if path == "/privacy/consents" {
                    if !exact(body, &[]) {
                        return Err("WIRE.BAD_REQUEST");
                    }
                    let rows = db
                        .query(
                            &format!(
                                "SELECT DISTINCT ON (purpose) purpose, version, action, at::text FROM {infra}.aip_consent_events WHERE actor_id=$1 ORDER BY purpose, id DESC"
                            ),
                            &[&self.actor_id],
                        )
                        .await
                        .map_err(db_error)?;
                    let given: Vec<Value> = rows
                        .iter()
                        .map(|r| json!({"purpose": r.get::<_, String>(0), "version": r.get::<_, String>(1), "given": r.get::<_, String>(2) == "GIVE", "at": r.get::<_, String>(3)}))
                        .collect();
                    return Ok(json!({"ok": true, "consents": given}));
                }
                if !exact(body, &["purpose", "version", "action"]) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let purpose = text(body, "purpose", 32).ok_or("WIRE.BAD_REQUEST")?;
                let version = text(body, "version", 32).ok_or("WIRE.BAD_REQUEST")?;
                let action = match text(body, "action", 8) {
                    Some("give") => "GIVE",
                    Some("withdraw") => "WITHDRAW",
                    _ => return Err("WIRE.BAD_REQUEST"),
                };
                if !c.purposes.get(purpose).is_some_and(|p| p.versions.iter().any(|v| v == version)) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let tx = account_transaction(db).await.map_err(db_error)?;
                lock_open_account(&tx, infra, self.actor_id).await?;
                tx.execute(
                    &format!("INSERT INTO {infra}.aip_consent_events(actor_id,purpose,version,action) VALUES($1,$2,$3,$4)"),
                    &[&self.actor_id, &purpose, &version, &action],
                )
                .await
                .map_err(db_error)?;
                tx.commit().await.map_err(db_error)?;
                Ok(json!({"ok": true, "purpose": purpose, "version": version, "given": action == "GIVE"}))
            }
            "/privacy/export" => {
                let e = cfg.export.as_ref().ok_or("WIRE.NOT_FOUND")?;
                if !exact(body, &[]) {
                    return Err("WIRE.BAD_REQUEST");
                }
                if live_export_count(&*db, infra, self.actor_id).await? >= 3 {
                    return Err("WIRE.RATE_LIMITED");
                }
                let content = self.build_export(db, e).await?;
                let text = content.to_string();
                if text.len() > 5 * 1024 * 1024 {
                    return Err("WIRE.LIMIT_EXCEEDED");
                }
                let id = uuid::Uuid::new_v4().to_string();
                let ttl = f64::from(e.ttl_secs);
                let tx = account_transaction(db).await.map_err(db_error)?;
                lock_open_account(&tx, infra, self.actor_id).await?;
                // Several admitted builders can all have observed free space.
                // Serialize the live count and INSERT, not the expensive reads.
                if live_export_count(&tx, infra, self.actor_id).await? >= 3 {
                    return Err("WIRE.RATE_LIMITED");
                }
                let row = tx
                    .query_one(
                        &format!(
                            "INSERT INTO {infra}.aip_privacy_exports(id,actor_id,expires_at,content,bytes) VALUES($1::text::uuid,$2,clock_timestamp()+make_interval(secs=>$3),$4,$5) RETURNING expires_at::text"
                        ),
                        &[&id, &self.actor_id, &ttl, &content, &(text.len() as i32)],
                    )
                    .await
                    .map_err(db_error)?;
                tx.commit().await.map_err(db_error)?;
                Ok(json!({"ok": true, "id": id, "expiresAt": row.get::<_, String>(0), "bytes": text.len()}))
            }
            "/privacy/export/get" => {
                cfg.export.as_ref().ok_or("WIRE.NOT_FOUND")?;
                if !exact(body, &["id"]) {
                    return Err("WIRE.BAD_REQUEST");
                }
                let id: String = text(body, "id", 36).and_then(|s| s.parse::<uuid::Uuid>().ok()).ok_or("WIRE.NOT_FOUND")?.to_string();
                // Another account's artifact and an expired one look the same as one that never existed.
                let row = db
                    .query_opt(
                        &format!("SELECT content, expires_at::text FROM {infra}.aip_privacy_exports WHERE id=$1::text::uuid AND actor_id=$2 AND expires_at > clock_timestamp()"),
                        &[&id, &self.actor_id],
                    )
                    .await
                    .map_err(db_error)?
                    .ok_or("WIRE.NOT_FOUND")?;
                let mut export: Value = row.get(0);
                if let (Some(model), Some(tenants)) = (self.tenancy, export["tenants"].as_object_mut()) {
                    // The artifact was made while the account was a member of these tenants. Reading it later must not hand out the data of a
                    // tenant the account has left since.
                    let active: std::collections::BTreeSet<String> = crate::tenancy::member_tenants(model, db, self.schema, self.actor_ref)
                        .await
                        .map_err(db_error)?
                        .into_iter()
                        .filter_map(|(tenant, active)| active.then_some(tenant))
                        .collect();
                    tenants.retain(|tenant, _| active.contains(tenant));
                }
                Ok(json!({"ok": true, "export": export, "expiresAt": row.get::<_, String>(1)}))
            }
            "/privacy/erase" | "/privacy/erase/status" => {
                cfg.erase.as_ref().ok_or("WIRE.NOT_FOUND")?;
                let ctx = EraseContext {
                    schema: self.schema,
                    infra,
                    facts: self.facts,
                    config: cfg,
                    objects: self.objects,
                    tenancy: self.tenancy,
                    actor_ref: self.actor_ref,
                };
                if path == "/privacy/erase/status" {
                    if !exact(body, &[]) {
                        return Err("WIRE.BAD_REQUEST");
                    }
                    let id: Option<i64> = db
                        .query_opt(
                            &format!("SELECT id FROM {infra}.aip_erase_requests WHERE actor_id=$1 ORDER BY id DESC LIMIT 1"),
                            &[&self.actor_id],
                        )
                        .await
                        .map_err(db_error)?
                        .map(|r| r.get(0));
                    return Ok(match id {
                        Some(id) => json!({"ok": true, "request": erase_status(db, infra, id).await?}),
                        None => return Err("WIRE.NOT_FOUND"),
                    });
                }
                if !exact(body, &["confirm"]) || body["confirm"] != "erase-my-data" {
                    return Err("WIRE.BAD_REQUEST");
                }
                let id = request_erase(db, &ctx, self.actor_id, self.owner).await?;
                let status = run_erase(db, &ctx, id).await?;
                // A partial result is stated, never hidden: `complete` is true only when every target is DONE.
                Ok(json!({"ok": true, "complete": status["state"] == "DONE", "request": status}))
            }
            _ => Err("WIRE.NOT_FOUND"),
        }
    }

    async fn build_export(&self, db: &mut Client, e: &ExportConfig) -> R<Value> {
        let infra = self.infra;
        let a = self.actor_id;
        let consents: Vec<Value> = db
            .query(&format!("SELECT purpose, version, action, at::text FROM {infra}.aip_consent_events WHERE actor_id=$1 ORDER BY id"), &[&a])
            .await
            .map_err(db_error)?
            .iter()
            .map(|r| json!({"purpose": r.get::<_, String>(0), "version": r.get::<_, String>(1), "action": r.get::<_, String>(2), "at": r.get::<_, String>(3)}))
            .collect();
        let contacts: Vec<Value> = db
            .query(&format!("SELECT purpose, verified_at::text FROM {infra}.aip_account_contacts WHERE actor_id=$1 ORDER BY purpose"), &[&a])
            .await
            .map_err(db_error)?
            .iter()
            .map(|r| json!({"purpose": r.get::<_, String>(0), "verifiedAt": r.get::<_, String>(1)}))
            .collect();
        let state: Option<String> =
            db.query_opt(&format!("SELECT state FROM {infra}.aip_account_state WHERE actor_id=$1"), &[&a]).await.map_err(db_error)?.map(|r| r.get(0));
        let audit_name = format!("{infra}.aip_audit");
        let audit: Vec<Value> = if exists(&*db, &audit_name).await? {
            db.query(
                &format!("SELECT recorded_at::text, via, resource, transition, target_id::text, before, after FROM {audit_name} WHERE actor_id=$1 ORDER BY id LIMIT 5000"),
                &[&a],
            )
            .await
            .map_err(db_error)?
            .iter()
            .map(|r| {
                json!({"at": r.get::<_, String>(0), "via": r.get::<_, String>(1), "resource": r.get::<_, String>(2), "transition": r.get::<_, String>(3),
                       "targetId": r.get::<_, String>(4), "before": r.get::<_, Value>(5), "after": r.get::<_, Value>(6)})
            })
            .collect()
        } else {
            vec![]
        };
        let now: String = db.query_one("SELECT clock_timestamp()::text", &[]).await.map_err(db_error)?.get(0);
        let caller = spike_v2_read::plan::Caller { actor_id: Some(a), now: now.clone() };
        // Application data: each configured read runs as the requester under their own `rows read` policy.
        let mut data = serde_json::Map::new();
        // SEC-02: a read of a tenant-scoped resource only answers inside a tenant's fence, so it runs once per tenant the account is an
        // active member of and lands under `tenants.<id>`; the reads of everything else stay in `data`. A tenant the account belongs to
        // no longer cannot be entered and is listed as unreachable instead of being left out silently.
        let mut tenants = serde_json::Map::new();
        let (mut active, mut unreachable): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
        if let Some(model) = self.tenancy {
            for (tenant, is_active) in crate::tenancy::member_tenants(model, db, self.schema, self.actor_ref).await.map_err(db_error)? {
                if is_active {
                    active.push(tenant)
                } else {
                    unreachable.push(tenant)
                }
            }
        }
        for read in &e.reads {
            let resource = read.query["read"].as_str().or_else(|| read.query["aggregate"].as_str().and_then(|name| name.split('.').next()));
            let scoped = self.tenancy.zip(resource).is_some_and(|(model, resource)| model.is_scoped(resource));
            if !scoped {
                let result = crate::handle(db, self.facts, "/read", &json!({"query": read.query}), &caller, self.wire).await;
                if result["ok"] != true {
                    return Err("WIRE.EXPORT_READ_FAILED");
                }
                data.insert(read.name.clone(), result["rows"].clone());
                continue;
            }
            for tenant in &active {
                let context = crate::tenancy::TenantContext { actor: self.actor_ref.to_owned(), tenant: tenant.clone() };
                crate::tenancy::enter(db, &context).await.map_err(db_error)?;
                let result = crate::handle(db, self.facts, "/read", &json!({"query": read.query}), &caller, self.wire).await;
                crate::tenancy::leave(db).await.map_err(db_error)?;
                if result["ok"] != true {
                    return Err("WIRE.EXPORT_READ_FAILED");
                }
                tenants
                    .entry(tenant.clone())
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .map(|rows| rows.insert(read.name.clone(), result["rows"].clone()));
            }
        }
        let mut content = json!({"generatedAt": now, "actorId": a, "account": {"state": state, "verifiedContacts": contacts}, "consents": consents, "audit": audit, "data": data,
                  "notice": "This export is produced by the service for the signed-in account; it makes no statement about legal completeness."});
        if self.tenancy.is_some() {
            content["tenants"] = Value::Object(tenants);
            content["unreachableTenants"] = json!(unreachable);
        }
        Ok(content)
    }
}

// -------------------------------------------------------------------------------------------------------------- background

/// Delivers queued verification codes and purges expired rows while the server runs. A database error never stops the loop.
pub(crate) async fn supervise(runtime: std::sync::Arc<crate::server::Runtime>) {
    let (Some(privacy), Some(deployment), Some(pool)) =
        (runtime.infrastructure.privacy.clone(), runtime.deployment.as_ref(), runtime.db_pool.clone())
    else {
        return;
    };
    let Ok(infra) = aip_execution::infrastructure_schema(&deployment.schema) else { return };
    let delivery = privacy.config.verification.as_ref().and_then(|v| v.delivery.clone());
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).build().ok();
    let mut tick: u64 = 0;
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        tick += 1;
        let Ok(mut db) = pool.acquire().await else { continue };
        if let (Some(cfg), Some(secret), Some(http)) = (&delivery, privacy.delivery_secret.as_deref(), http.as_ref()) {
            let _ = deliver_due(&mut db, &infra, cfg, secret, http).await;
        }
        if tick.is_multiple_of(120) {
            let _ = purge(&db, &infra).await;
        }
        let _ = db.release().await;
    }
}
