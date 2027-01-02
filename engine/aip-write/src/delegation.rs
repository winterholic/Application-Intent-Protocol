//! SEC-07 delegated administrator access (PostgreSQL). A grant is a server-owned, operator-created record
//! `(grantee actor, subject, audience, resource, operation, not_before, expires_at, revoked_at)`.
//!
//! Contract (plan-docs/decisions/SEC-07-delegated-access-2026-12-26-claude.md):
//! - A grant never substitutes the actor. The operation still runs as the grantee, under the grantee's own policies, so a grant
//!   cannot authorize more than the grantee already may. It is an additional gate plus audit attribution.
//! - A request that names a subject (`x-aip-on-behalf-of`) needs one active grant for exactly (grantee, subject, audience, resource,
//!   operation). Every failure (no grant, other subject, other operation, expired, revoked, not yet valid, delegation not installed)
//!   gives the same refusal, so the subject set cannot be enumerated by differing errors.
//! - `required` operations (`aip_delegation_required`) refuse a request that names no subject.
//! - An operator may bind an operation to row ownership (`aip_delegation_owner`): a delegated write then changes, or creates, only rows
//!   whose owner field references the subject, checked inside the write transaction before any change.
//! - The grant row is read `FOR SHARE` inside the write transaction: a revocation waits for that transaction and takes effect
//!   for the next one, and the expiry is checked again right before COMMIT.
//! - Grants are never created over the wire (the grantee cannot mint or extend one), and a delegated request carries the grant
//!   id with it, so nothing a delegated request starts can delegate again (non-transitive).
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, RwLock};
use tokio_postgres::{Client, GenericClient, Transaction};

use spike_v2_read::plan::Reject;

/// Names of the delegation tables in the infrastructure schema, set by the server when they are installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DelegationTables {
    pub grants: String,
    pub required: String,
    /// `aip_delegation_owner`: per (resource, operation) the field that must reference the subject. `None` when the table is absent
    /// (a deployment enabled before it existed): then no operation is bound to an owner.
    pub owner: Option<String>,
}

static TABLES: RwLock<Option<DelegationTables>> = RwLock::new(None);

fn valid_table(name: &str) -> bool {
    name.split('.').count() == 2
        && name.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
}

/// Enables the delegation checks of this process. `None` turns them off: a request that names a subject is then refused.
pub fn set_delegation_tables(tables: Option<DelegationTables>) -> Result<(), &'static str> {
    if let Some(t) = &tables {
        if !valid_table(&t.grants) || !valid_table(&t.required) || t.owner.as_deref().is_some_and(|o| !valid_table(o)) {
            return Err("invalid delegation table");
        }
    }
    *TABLES.write().map_err(|_| "delegation table lock poisoned")? = tables;
    Ok(())
}

pub fn delegation_tables() -> Option<DelegationTables> {
    TABLES.read().ok().and_then(|t| t.clone())
}

/// Audiences a grant can be issued for.
pub const AUDIENCES: [&str; 4] = ["apply", "read", "extension", "job"];
/// Operation of a read grant (the resource names what may be read) and of a create.
pub const READ_OPERATION: &str = "$read";
pub const CREATE_OPERATION: &str = "$create";
/// Resource name of a job-enqueue grant; its operation is the job operation's name.
pub const JOB_RESOURCE: &str = "$job";

/// The delegation a request carries. `used` collects the grants the transaction locked so the commit can check them again.
#[derive(Clone)]
pub struct DelegationCtx {
    pub grantee: i64,
    pub subject: String,
    pub audience: &'static str,
    /// A job lease names the grant it was admitted under; the grant must still be that one.
    pub grant_id: Option<i64>,
    used: Arc<Mutex<BTreeMap<(String, String), i64>>>,
}

impl DelegationCtx {
    pub fn new(grantee: i64, subject: String, audience: &'static str) -> Self {
        Self { grantee, subject, audience, grant_id: None, used: Arc::default() }
    }
    pub fn with_grant(mut self, id: i64) -> Self {
        self.grant_id = Some(id);
        self
    }
    /// The grant that covered `(resource, operation)` in this transaction, for the audit row.
    pub fn grant_for(&self, resource: &str, operation: &str) -> Option<i64> {
        self.used.lock().ok().and_then(|m| m.get(&(resource.to_string(), operation.to_string())).copied())
    }
}

tokio::task_local! {
    static SUBJECT: String;
}

/// Runs `f` with the subject the request named (`x-aip-on-behalf-of`). Every write started inside builds its knobs through
/// [`current`], so no function signature has to carry the subject. `None` runs `f` unchanged.
pub async fn scope<F: std::future::Future>(subject: Option<String>, f: F) -> F::Output {
    match subject {
        Some(subject) => SUBJECT.scope(subject, f).await,
        None => f.await,
    }
}

/// The delegation of the running request, if it named a subject. An anonymous caller gets grantee 0, which no grant matches.
pub fn current(grantee: Option<i64>, audience: &'static str) -> Option<DelegationCtx> {
    SUBJECT.try_with(|s| DelegationCtx::new(grantee.unwrap_or(0), s.clone(), audience)).ok()
}

/// The subject the running request named, for admission checks outside a write.
pub fn current_subject() -> Option<String> {
    SUBJECT.try_with(Clone::clone).ok()
}

tokio::task_local! {
    static JOB_BINDING: (String, i64);
}

/// Runs `f` (a job enqueue) with the grant the job is admitted under, so the stored job grant can carry it.
pub async fn job_scope<F: std::future::Future>(binding: Option<(String, i64)>, f: F) -> F::Output {
    match binding {
        Some(b) => JOB_BINDING.scope(b, f).await,
        None => f.await,
    }
}

/// `{"subject":..., "grant":...}` to store in the job's grant data, when the enqueue was delegated.
pub fn job_binding_json() -> Option<Value> {
    JOB_BINDING.try_with(|(subject, id)| serde_json::json!({"subject": subject, "grant": id})).ok()
}

/// The delegation a stored job grant carries, as write knobs. `None` for an ordinary job.
pub fn from_job_grant(grant: &Value, grantee: i64) -> Option<DelegationCtx> {
    let d = grant.get("delegation")?;
    Some(DelegationCtx::new(grantee, d.get("subject")?.as_str()?.to_string(), "job").with_grant(d.get("grant")?.as_i64()?))
}

/// Admission outside a write transaction (read, extension call, job enqueue): with a subject there must be an active grant for exactly
/// this audience/resource/operation; without one the operation must not be marked required. One uniform refusal.
pub async fn admission(
    db: &impl GenericClient,
    grantee: Option<i64>,
    subject: Option<&str>,
    audience: &str,
    resource: &str,
    operation: &str,
) -> Result<Option<i64>, Reject> {
    let tables = delegation_tables();
    match (subject, &tables) {
        (None, None) => Ok(None),
        (None, Some(t)) => {
            let sql = format!("SELECT 1 FROM {} WHERE resource = $1 AND operation = $2", t.required);
            if db.query_opt(&sql, &[&resource, &operation]).await.map_err(db_failure)?.is_some() {
                return Err(denied());
            }
            Ok(None)
        }
        (Some(_), None) => Err(denied()),
        (Some(subject), Some(_)) => {
            let grantee = grantee.filter(|g| *g > 0).ok_or_else(denied)?;
            if !valid_subject(subject) {
                return Err(denied());
            }
            active_grant(db, grantee, subject, audience, resource, operation).await?.map(Some).ok_or_else(denied)
        }
    }
}

/// One uniform refusal. The message names nothing the caller sent.
pub fn denied() -> Reject {
    Reject { code: "WIRE.FORBIDDEN", msg: "위임 권한 없음".to_string() }
}

/// A subject is the id of an actor resource row: decimal digits or a UUID. Anything else is refused before any lookup.
pub fn valid_subject(subject: &str) -> bool {
    !subject.is_empty() && subject.len() <= 64 && subject.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn db_failure(_e: tokio_postgres::Error) -> Reject {
    Reject { code: "WIRE.DB_UNAVAILABLE", msg: "위임 확인 실패".to_string() }
}

/// Locks and returns the active grant that covers `(resource, operation)`; checks `required` operations when the request has none.
/// Runs inside the write transaction.
pub async fn gate(tx: &Transaction<'_>, delegation: Option<&DelegationCtx>, resource: &str, operation: &str) -> Result<(), Reject> {
    let tables = delegation_tables();
    match (delegation, &tables) {
        (None, None) => Ok(()),
        (None, Some(t)) => {
            let sql = format!("SELECT 1 FROM {} WHERE resource = $1 AND operation = $2", t.required);
            if tx.query_opt(&sql, &[&resource, &operation]).await.map_err(db_failure)?.is_some() {
                return Err(denied());
            }
            Ok(())
        }
        (Some(_), None) => Err(denied()),
        (Some(d), Some(t)) => {
            if d.used.lock().is_ok_and(|m| m.contains_key(&(resource.to_string(), operation.to_string()))) {
                return Ok(());
            }
            // A job lease names the grant it was admitted under: re-resolve exactly that grant at every effect (a revocation denies it).
            if let Some(id) = d.grant_id {
                if !grant_still_active(tx, id, d.grantee, &d.subject).await? {
                    return Err(denied());
                }
                d.used.lock().map_err(|_| denied())?.insert((resource.to_string(), operation.to_string()), id);
                return Ok(());
            }
            // clock_timestamp(): the validity window is judged at the statement, not at the start of a long transaction.
            let sql = format!(
                "SELECT id FROM {} WHERE grantee_actor = $1 AND subject = $2 AND audience = $3 AND resource = $4 AND operation = $5 \
                 AND revoked_at IS NULL AND not_before <= clock_timestamp() AND expires_at > clock_timestamp() \
                 ORDER BY id LIMIT 1 FOR SHARE",
                t.grants
            );
            let row = tx.query_opt(&sql, &[&d.grantee, &d.subject, &d.audience, &resource, &operation]).await.map_err(db_failure)?;
            let Some(row) = row else { return Err(denied()) };
            let id: i64 = row.get(0);
            d.used.lock().map_err(|_| denied())?.insert((resource.to_string(), operation.to_string()), id);
            Ok(())
        }
    }
}

/// The owner field an operator bound to `(resource, operation)`, if the request is delegated and one is declared.
async fn bound_owner_field(
    tx: &Transaction<'_>,
    delegation: Option<&DelegationCtx>,
    resource: &str,
    operation: &str,
) -> Result<Option<String>, Reject> {
    let (Some(_), Some(t)) = (delegation, delegation_tables()) else { return Ok(None) };
    let Some(owner) = t.owner else { return Ok(None) };
    let sql = format!("SELECT owner_field FROM {owner} WHERE resource = $1 AND operation = $2");
    Ok(tx.query_opt(&sql, &[&resource, &operation]).await.map_err(db_failure)?.map(|r| r.get(0)))
}

/// A delegated transition may only change rows the subject owns, when the operator bound the transition to an owner field. Runs in the
/// write transaction before any change, on the rows the judgement selected (changed and unchanged alike: a delegated request must not
/// even reveal a row of someone else as "already in that state"). Refused with the same uniform refusal as a missing grant.
pub async fn require_owned_rows(
    tx: &Transaction<'_>,
    facts: &Value,
    delegation: Option<&DelegationCtx>,
    resource: &str,
    operation: &str,
    ids: &[String],
) -> Result<(), Reject> {
    let Some(field) = bound_owner_field(tx, delegation, resource, operation).await? else { return Ok(()) };
    let Some(d) = delegation else { return Ok(()) };
    if ids.is_empty() {
        return Ok(());
    }
    let (Some(owner_col), Some(_)) = (crate::column(facts, resource, &field), crate::column(facts, resource, "id")) else { return Err(denied()) };
    let sql = format!(
        "SELECT count(*), count(*) FILTER (WHERE {owner_col}::text = $2) FROM {} WHERE id::text = ANY($1)",
        spike_v2_read::sqlgen::table(resource)
    );
    let row = tx.query_one(&sql, &[&ids, &d.subject]).await.map_err(db_failure)?;
    let (found, owned): (i64, i64) = (row.get(0), row.get(1));
    if found != ids.len() as i64 || owned != found {
        return Err(denied());
    }
    Ok(())
}

/// A delegated create may only create a row owned by the subject, when the operator bound `$create` to an owner field: the value the
/// request gives for that field must be the subject itself. A missing or computed value is refused.
pub async fn require_owned_values(
    tx: &Transaction<'_>,
    delegation: Option<&DelegationCtx>,
    resource: &str,
    values: &[(String, crate::Src)],
) -> Result<(), Reject> {
    require_owned_values_from(tx, delegation, resource, values, |_| true).await
}

/// A resolved reference is not necessarily a caller literal. Bundle `refs`
/// and compose `item` produce the same Src::Lit representation after the DB
/// lookup; their original source must still be excluded at the owner gate.
pub(crate) async fn require_owned_values_from(
    tx: &Transaction<'_>,
    delegation: Option<&DelegationCtx>,
    resource: &str,
    values: &[(String, crate::Src)],
    is_request_literal: impl Fn(&str) -> bool,
) -> Result<(), Reject> {
    let Some(field) = bound_owner_field(tx, delegation, resource, CREATE_OPERATION).await? else { return Ok(()) };
    let Some(d) = delegation else { return Ok(()) };
    match values.iter().find(|(name, _)| *name == field) {
        Some((_, crate::Src::Lit(value, _))) if is_request_literal(&field) && *value == d.subject => Ok(()),
        _ => Err(denied()),
    }
}

/// Right before COMMIT: every grant the transaction relied on must still be inside its validity window (expiry race).
/// A revocation cannot have committed meanwhile, because the grant row is locked `FOR SHARE` by this transaction.
pub async fn recheck_before_commit(tx: &Transaction<'_>, delegation: Option<&DelegationCtx>) -> Result<(), Reject> {
    let (Some(d), Some(t)) = (delegation, delegation_tables()) else { return Ok(()) };
    let ids: Vec<i64> = d.used.lock().map_err(|_| denied())?.values().copied().collect::<std::collections::BTreeSet<_>>().into_iter().collect();
    if ids.is_empty() {
        return Ok(());
    }
    let sql = format!("SELECT count(*) FROM {} WHERE id = ANY($1) AND revoked_at IS NULL AND expires_at > clock_timestamp()", t.grants);
    let n: i64 = tx.query_one(&sql, &[&ids]).await.map_err(db_failure)?.get(0);
    if n != ids.len() as i64 {
        return Err(denied());
    }
    Ok(())
}

/// Read and job admission outside a write transaction: is there an active grant for exactly this?
pub async fn active_grant(
    db: &impl GenericClient,
    grantee: i64,
    subject: &str,
    audience: &str,
    resource: &str,
    operation: &str,
) -> Result<Option<i64>, Reject> {
    let Some(t) = delegation_tables() else { return Ok(None) };
    let sql = format!(
        "SELECT id FROM {} WHERE grantee_actor = $1 AND subject = $2 AND audience = $3 AND resource = $4 AND operation = $5 \
         AND revoked_at IS NULL AND not_before <= clock_timestamp() AND expires_at > clock_timestamp() ORDER BY id LIMIT 1 FOR SHARE",
        t.grants
    );
    Ok(db.query_opt(&sql, &[&grantee, &subject, &audience, &resource, &operation]).await.map_err(db_failure)?.map(|r| r.get(0)))
}

/// Is this grant still valid? Used by job guards (`FOR SHARE`, so a revocation waits for the guard's transaction).
pub async fn grant_still_active(tx: &impl GenericClient, grant_id: i64, grantee: i64, subject: &str) -> Result<bool, Reject> {
    let Some(t) = delegation_tables() else { return Ok(false) };
    let sql = format!(
        "SELECT 1 FROM {} WHERE id = $1 AND grantee_actor = $2 AND subject = $3 AND revoked_at IS NULL \
         AND not_before <= clock_timestamp() AND expires_at > clock_timestamp() FOR SHARE",
        t.grants
    );
    Ok(tx.query_opt(&sql, &[&grant_id, &grantee, &subject]).await.map_err(db_failure)?.is_some())
}

/// Audit columns a delegated write adds: `(column list suffix, value list suffix)`, both empty without delegation.
/// The values are bound parameters; `bind` returns the placeholder text.
pub fn audit_columns(
    delegation: Option<&DelegationCtx>,
    resource: &str,
    operation: &str,
    mut bind: impl FnMut(Option<String>, &'static str) -> String,
) -> (String, String) {
    let Some(d) = delegation else { return (String::new(), String::new()) };
    let subject = bind(Some(d.subject.clone()), "text");
    let grant = bind(d.grant_for(resource, operation).map(|id| id.to_string()), "bigint");
    (", subject_id, delegation_id".to_string(), format!(", {subject}, {grant}"))
}

/// DDL of the delegation tables. Idempotent, created in the infrastructure schema (a server-owned table).
pub fn delegation_ddl(infra: &str) -> String {
    format!(
        "BEGIN; SELECT pg_advisory_xact_lock(hashtext('{infra}.aip_delegations')); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_delegations(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
         grantee_actor bigint NOT NULL, subject text NOT NULL, audience text NOT NULL, resource text NOT NULL, operation text NOT NULL, \
         not_before timestamptz NOT NULL DEFAULT clock_timestamp(), expires_at timestamptz NOT NULL, revoked_at timestamptz, \
         created_by text NOT NULL, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), \
         CONSTRAINT aip_delegations_window CHECK (expires_at > not_before), \
         CONSTRAINT aip_delegations_audience CHECK (audience IN ('apply','read','extension','job')), \
         CONSTRAINT aip_delegations_not_self CHECK (subject <> grantee_actor::text)); \
         CREATE INDEX IF NOT EXISTS aip_delegations_lookup ON {infra}.aip_delegations(grantee_actor, subject, audience, resource, operation); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_delegation_required(resource text NOT NULL, operation text NOT NULL, created_at timestamptz NOT NULL DEFAULT clock_timestamp(), \
         PRIMARY KEY(resource, operation)); \
         CREATE TABLE IF NOT EXISTS {infra}.aip_delegation_owner(resource text NOT NULL, operation text NOT NULL, owner_field text NOT NULL, \
         created_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(resource, operation)); \
         COMMIT"
    )
}

/// Adds the audit columns of delegated writes to an existing business audit table (migration of a server-owned table).
pub fn audit_migration_ddl(infra: &str) -> String {
    format!(
        "ALTER TABLE {infra}.aip_audit ADD COLUMN IF NOT EXISTS subject_id text; \
         ALTER TABLE {infra}.aip_audit ADD COLUMN IF NOT EXISTS delegation_id bigint; \
         ALTER TABLE {infra}.aip_audit ADD COLUMN IF NOT EXISTS redacted_at timestamptz; \
         ALTER TABLE {infra}.aip_audit ADD COLUMN IF NOT EXISTS redaction_request bigint; \
         CREATE INDEX IF NOT EXISTS aip_audit_subject ON {infra}.aip_audit(subject_id, id) WHERE subject_id IS NOT NULL"
    )
}

/// A grant as the operator creates it.
#[derive(Debug, Clone)]
pub struct NewGrant<'a> {
    pub grantee_actor: i64,
    pub subject: &'a str,
    pub audience: &'a str,
    pub resource: &'a str,
    pub operation: &'a str,
    pub valid_for_secs: i64,
    pub not_before_in_secs: i64,
    pub created_by: &'a str,
}

fn identifier(s: &str) -> bool {
    !s.is_empty() && s.len() <= 63 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Operator-side: creates a grant. Refuses malformed names, a self grant, unknown audiences and windows over 30 days.
pub async fn create_grant(db: &Client, tables: &DelegationTables, g: &NewGrant<'_>) -> Result<i64, String> {
    if !valid_subject(g.subject) || g.subject == g.grantee_actor.to_string() {
        return Err("invalid subject".into());
    }
    if !AUDIENCES.contains(&g.audience) {
        return Err("invalid audience".into());
    }
    let op_ok = identifier(g.operation) || g.operation == READ_OPERATION || g.operation == CREATE_OPERATION;
    if !(identifier(g.resource) || g.resource == JOB_RESOURCE) || !op_ok {
        return Err("invalid resource or operation".into());
    }
    if g.valid_for_secs <= 0 || g.valid_for_secs > 30 * 24 * 3600 || g.not_before_in_secs < 0 || g.not_before_in_secs > 30 * 24 * 3600 {
        return Err("invalid validity window".into());
    }
    if g.created_by.is_empty() || g.created_by.len() > 128 {
        return Err("invalid created_by".into());
    }
    let sql = format!(
        "INSERT INTO {} (grantee_actor, subject, audience, resource, operation, not_before, expires_at, created_by) \
         VALUES ($1,$2,$3,$4,$5, clock_timestamp() + make_interval(secs => $6::double precision), clock_timestamp() + make_interval(secs => ($6 + $7)::double precision), $8) RETURNING id",
        tables.grants
    );
    let (nb, vf) = (g.not_before_in_secs as f64, g.valid_for_secs as f64);
    let row = db
        .query_one(&sql, &[&g.grantee_actor, &g.subject, &g.audience, &g.resource, &g.operation, &nb, &vf, &g.created_by])
        .await
        .map_err(|e| e.to_string())?;
    Ok(row.get(0))
}

/// Operator-side: revokes. Idempotent; returns whether a live grant was revoked. Waits for transactions holding the grant.
pub async fn revoke_grant(db: &Client, tables: &DelegationTables, id: i64) -> Result<bool, String> {
    let sql = format!("UPDATE {} SET revoked_at = clock_timestamp() WHERE id = $1 AND revoked_at IS NULL", tables.grants);
    Ok(db.execute(&sql, &[&id]).await.map_err(|e| e.to_string())? == 1)
}

/// Operator-side: marks an operation as delegation-only (a request without a subject is refused).
pub async fn require_operation(db: &Client, tables: &DelegationTables, resource: &str, operation: &str, required: bool) -> Result<(), String> {
    if !identifier(resource) || !(identifier(operation) || operation == CREATE_OPERATION) {
        return Err("invalid resource or operation".into());
    }
    let sql = if required {
        format!("INSERT INTO {} (resource, operation) VALUES ($1,$2) ON CONFLICT DO NOTHING", tables.required)
    } else {
        format!("DELETE FROM {} WHERE resource = $1 AND operation = $2", tables.required)
    };
    db.execute(&sql, &[&resource, &operation]).await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Operator-side: binds a transition (or `$create`) to row ownership. For a delegated request the rows it changes must reference the
/// subject through `owner_field`, which has to be a reference to the actor resource (or `id` on the actor resource itself).
pub async fn bind_owner(
    db: &Client,
    tables: &DelegationTables,
    facts: &Value,
    resource: &str,
    operation: &str,
    owner_field: &str,
    remove: bool,
) -> Result<(), String> {
    let owner = tables.owner.as_deref().ok_or("the owner table is not installed; run `delegation enable` again")?;
    if !identifier(resource) || !(identifier(operation) || operation == CREATE_OPERATION) || !identifier(owner_field) {
        return Err("invalid resource, operation or field".into());
    }
    if remove {
        db.execute(&format!("DELETE FROM {owner} WHERE resource = $1 AND operation = $2"), &[&resource, &operation])
            .await
            .map_err(|e| e.to_string())?;
        return Ok(());
    }
    let actor = facts["actor"].as_str().ok_or("the definition has no actor resource")?;
    let resource_facts = &facts["resources"][resource];
    if resource_facts.is_null() {
        return Err(format!("unknown resource {resource}"));
    }
    let known =
        if operation == CREATE_OPERATION { !resource_facts["exposeCreate"].is_null() } else { !resource_facts["transitions"][operation].is_null() };
    if !known {
        return Err(format!("{resource} has no operation {operation}"));
    }
    if resource_facts["fields"]["id"].is_null() {
        return Err(format!("{resource} has no id column"));
    }
    let ty = resource_facts["fields"][owner_field]["ty"].as_str().ok_or_else(|| format!("{resource} has no field {owner_field}"))?;
    let points_at_actor = spike_v2_read::sqlgen::ref_target(ty) == Some(actor) && owner_field != "id";
    if !(points_at_actor || (resource == actor && owner_field == "id")) {
        return Err(format!("{resource}.{owner_field} must reference the actor resource {actor}"));
    }
    let sql = format!(
        "INSERT INTO {owner} (resource, operation, owner_field) VALUES ($1,$2,$3) ON CONFLICT (resource, operation) DO UPDATE SET owner_field = EXCLUDED.owner_field"
    );
    db.execute(&sql, &[&resource, &operation, &owner_field]).await.map_err(|e| e.to_string())?;
    Ok(())
}

/// Lists grants (newest first) without touching them.
pub async fn list_grants(db: &Client, tables: &DelegationTables, limit: i64) -> Result<Vec<Value>, String> {
    let sql = format!(
        "SELECT id, grantee_actor, subject, audience, resource, operation, \
         to_char(not_before AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), to_char(expires_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), \
         to_char(revoked_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"'), created_by FROM {} ORDER BY id DESC LIMIT $1",
        tables.grants
    );
    let rows = db.query(&sql, &[&limit.clamp(1, 500)]).await.map_err(|e| e.to_string())?;
    Ok(rows
        .iter()
        .map(|r| {
            serde_json::json!({
                "id": r.get::<_, i64>(0), "granteeActor": r.get::<_, i64>(1), "subject": r.get::<_, String>(2), "audience": r.get::<_, String>(3),
                "resource": r.get::<_, String>(4), "operation": r.get::<_, String>(5), "notBefore": r.get::<_, String>(6), "expiresAt": r.get::<_, String>(7),
                "revokedAt": r.get::<_, Option<String>>(8), "createdBy": r.get::<_, String>(9)
            })
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subject_syntax_is_narrow() {
        for ok in ["7", "123456789", "0b9a7d0e-1f3c-4c52-9a21-4f3f2d6f0a11"] {
            assert!(valid_subject(ok), "{ok}");
        }
        for bad in ["", "7;DROP", "a b", "x'", "../1", &"1".repeat(65)] {
            assert!(!valid_subject(bad), "{bad}");
        }
    }

    #[test]
    fn table_names_are_validated() {
        assert!(set_delegation_tables(Some(DelegationTables {
            grants: "s.aip_delegations".into(),
            required: "s.aip_delegation_required".into(),
            owner: None
        }))
        .is_ok());
        assert!(set_delegation_tables(Some(DelegationTables { grants: "s.a;b".into(), required: "s.r".into(), owner: None })).is_err());
        let _ = set_delegation_tables(None);
    }

    #[test]
    fn audit_columns_are_empty_without_delegation() {
        let (c, v) = audit_columns(None, "R", "t", |_, _| unreachable!());
        assert!(c.is_empty() && v.is_empty());
    }
}
