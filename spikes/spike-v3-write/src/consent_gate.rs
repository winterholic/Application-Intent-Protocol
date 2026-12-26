//! SEC-14 consent as an enforced precondition (PostgreSQL). An operator declares that a transition (or `$create`) of a resource needs
//! the acting account's current consent to a purpose (`aip_consent_required`). The write transaction then refuses the request unless
//! the account's latest consent event for that purpose is a `GIVE` (of the declared version, when one is declared).
//!
//! Contract (plan-docs/decisions/SEC-14-consent-gate-2026-12-26-claude.md):
//! - Operator configuration, not DSL: no definition, fingerprint or generated binding changes, and an application that never declares a
//!   requirement behaves exactly as before. A policy predicate in the definition language stays out of scope.
//! - The check reads the consent log inside the write transaction, so a withdrawal that committed earlier is seen by the next write,
//!   and the evidence of the decision is the same log the export shows.
//! - Fail closed. A request without an actor, a delegated request (the subject's consent cannot be established from the grantee's
//!   account) and a missing log all give `WIRE.CONSENT_REQUIRED`; a service principal (job, schedule) has no consent to give and is
//!   refused too, so such an operation is for requests made by the person.
//! - Reads are not gated: consent for processing is enforced at the write that records or acts on the data.
use crate::Reject;
use std::sync::RwLock;
use tokio_postgres::{Client, Transaction};

#[derive(Clone, Debug)]
pub struct ConsentTables {
    /// `(resource, operation, purpose, version)` requirements.
    pub required: String,
    /// Append-only consent log of `aip service privacy`.
    pub events: String,
}

static TABLES: RwLock<Option<ConsentTables>> = RwLock::new(None);

fn valid_table(name: &str) -> bool {
    name.split('.').count() == 2
        && name.split('.').all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'))
}

/// Turns the consent checks of this process on or off. A process that serves no privacy configuration sets `None`.
pub fn set_consent_tables(tables: Option<ConsentTables>) -> Result<(), &'static str> {
    if let Some(t) = &tables {
        if !valid_table(&t.required) || !valid_table(&t.events) {
            return Err("invalid consent table");
        }
    }
    *TABLES.write().map_err(|_| "consent table lock poisoned")? = tables;
    Ok(())
}

fn tables() -> Option<ConsentTables> {
    TABLES.read().ok().and_then(|t| t.clone())
}

fn refused(purpose: &str) -> Reject {
    Reject { code: "WIRE.CONSENT_REQUIRED", msg: format!("`{purpose}` 동의가 필요함") }
}

fn unavailable(_e: tokio_postgres::Error) -> Reject {
    Reject { code: "WIRE.DB_UNAVAILABLE", msg: "동의 확인 실패".to_string() }
}

/// Runs inside the write transaction, after the delegation gate and before the transition is judged.
pub async fn gate(tx: &Transaction<'_>, actor_id: Option<i64>, delegated: bool, resource: &str, operation: &str) -> Result<(), Reject> {
    let Some(t) = tables() else { return Ok(()) };
    let sql = format!("SELECT purpose, version FROM {} WHERE resource = $1 AND operation = $2", t.required);
    let Some(row) = tx.query_opt(&sql, &[&resource, &operation]).await.map_err(unavailable)? else { return Ok(()) };
    let (purpose, version): (String, Option<String>) = (row.get(0), row.get(1));
    let (false, Some(actor)) = (delegated, actor_id) else { return Err(refused(&purpose)) };
    let sql = format!("SELECT action = 'GIVE', version FROM {} WHERE actor_id = $1 AND purpose = $2 ORDER BY id DESC LIMIT 1", t.events);
    let latest = tx.query_opt(&sql, &[&actor, &purpose]).await.map_err(unavailable)?;
    match latest {
        Some(r) if r.get::<_, bool>(0) && version.as_deref().is_none_or(|v| v == r.get::<_, String>(1)) => Ok(()),
        _ => Err(refused(&purpose)),
    }
}

/// Operator side: declares or removes a requirement. `resource` and `operation` are checked against the deployed definition by the caller.
pub async fn require(
    db: &Client,
    tables: &ConsentTables,
    resource: &str,
    operation: &str,
    purpose: &str,
    version: Option<&str>,
    remove: bool,
) -> Result<bool, String> {
    let name_ok = |s: &str| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$');
    if !valid_table(&tables.required) || !name_ok(resource) || !name_ok(operation) || !name_ok(purpose) || version.is_some_and(|v| !name_ok(v)) {
        return Err("invalid name".into());
    }
    let n = if remove {
        db.execute(&format!("DELETE FROM {} WHERE resource = $1 AND operation = $2", tables.required), &[&resource, &operation]).await
    } else {
        db.execute(
            &format!(
                "INSERT INTO {} (resource, operation, purpose, version) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (resource, operation) DO UPDATE SET purpose = EXCLUDED.purpose, version = EXCLUDED.version",
                tables.required
            ),
            &[&resource, &operation, &purpose, &version],
        )
        .await
    }
    .map_err(|e| e.to_string())?;
    Ok(n > 0)
}
