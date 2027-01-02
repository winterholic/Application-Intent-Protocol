//! Operator settlement of an unresolved external effect (JOB-07).
//!
//! A mutation whose outcome the broker could not observe stays `UNKNOWN` (or a crash-stranded `PENDING`) in the effect
//! journal and is never sent again by the runtime. This module is the one audited way out: an operator, holding evidence
//! from the provider, records that the effect was applied (with the receipt the job will replay) or was not applied (the
//! job may then resend it under the same provider idempotency key). Nothing here replays an effect; a settled job is
//! redriven only by an explicit `jobs retry`.
//!
//! The ledger `aip_effect_settlements` lives in the infrastructure schema, is append-only, and is written in the same
//! transaction as the journal change, so a settlement without its record (or the reverse) cannot exist.
use serde_json::{Value, json};
use tokio_postgres::GenericClient;

pub const MAX_RECEIPT_BYTES: usize = 1024 * 1024;
const MAX_REASON_CHARS: usize = 1000;
const MAX_OPERATOR_CHARS: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Applied,
    NotApplied,
}

impl Outcome {
    pub fn label(self) -> &'static str {
        match self {
            Outcome::Applied => "APPLIED",
            Outcome::NotApplied => "NOT_APPLIED",
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum SettleError {
    /// A caller-supplied field is outside its bounds; the message names the field, never a value.
    Invalid(&'static str),
    JobNotFound,
    /// The job is not FAILED, so a worker may still hold or take its lease.
    JobNotFailed,
    EffectNotFound,
    /// The journal row is not an unresolved receipt (already settled, or never uncertain).
    EffectNotUnresolved,
    /// Only outbound HTTP effects can be settled by an operator; atomic data effects cannot be uncertain.
    NotHttpEffect,
    Database,
}

pub struct Settlement<'a> {
    pub run_id: &'a str,
    pub effect_key: &'a str,
    pub outcome: Outcome,
    pub operator: &'a str,
    pub reason: &'a str,
    /// For `Applied`: the provider status and JSON body the job replays as the call's result.
    pub status: Option<u16>,
    pub body: Option<Value>,
    /// Machine evidence recorded beside the reason, for example the provider status lookup that decided it.
    pub evidence: Option<Value>,
}

#[derive(Debug, PartialEq)]
pub struct Settled {
    pub id: i64,
    pub prior_state: String,
}

pub fn ddl(infra: &str) -> String {
    format!(
        "CREATE SCHEMA IF NOT EXISTS {infra}; \
         CREATE TABLE IF NOT EXISTS {infra}.aip_effect_settlements(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, \
           settled_at timestamptz NOT NULL DEFAULT clock_timestamp(), operator text NOT NULL, run_id uuid NOT NULL, effect_key text NOT NULL, \
           request_digest text NOT NULL, outcome text NOT NULL CHECK(outcome IN ('APPLIED','NOT_APPLIED')), prior_state text NOT NULL, \
           reason text NOT NULL, receipt jsonb, evidence jsonb); \
         CREATE INDEX IF NOT EXISTS aip_effect_settlements_run ON {infra}.aip_effect_settlements(run_id, effect_key, id); \
         CREATE OR REPLACE FUNCTION {infra}.aip_effect_settlements_append_only() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
           RAISE EXCEPTION 'aip_effect_settlements rows are append-only' USING ERRCODE='42501'; END $$; \
         CREATE OR REPLACE TRIGGER aip_effect_settlements_append_only BEFORE UPDATE OR DELETE ON {infra}.aip_effect_settlements \
           FOR EACH ROW EXECUTE FUNCTION {infra}.aip_effect_settlements_append_only()"
    )
}

/// Serializes concurrent installers; the statements above are idempotent but `CREATE OR REPLACE TRIGGER` races without it.
pub fn install_sql(infra: &str) -> String {
    format!("BEGIN; SELECT pg_advisory_xact_lock(hashtext('{infra}.aip_effect_settlements')); {}; COMMIT", ddl(infra))
}

/// The effect's endpoint name when the journal key is an outbound HTTP effect (`http.<name>:<suffix>`, possibly nested
/// below `<parent>/`), which is the only kind an operator may settle.
pub fn http_effect_endpoint(effect_key: &str) -> Option<&str> {
    let leaf = effect_key.rsplit('/').next()?;
    let (name, _) = leaf.strip_prefix("http.")?.split_once(':')?;
    (!name.is_empty()).then_some(name)
}

/// The receipt a job replays for an applied call, in exactly the shape the broker returns.
pub fn applied_receipt(status: u16, body: Value) -> Value {
    json!({"status":status,"body":body,"retryAfterSeconds":Value::Null})
}

/// What a not-applied settlement stores: the marker the runtime itself writes for a certain "not sent" outcome, so the
/// next explicit redrive reopens the entry and resends it under the same provider idempotency key.
pub fn not_applied_receipt() -> Value {
    json!({"code":"WIRE.DELIVERY_FAILED","retryableHttp":true})
}

// Both storage backends must accept the same receipt and evidence documents.
fn validate_document(value: &Value, field: &'static str) -> Result<(), SettleError> {
    if !crate::messages::valid_message_payload(value) || serde_json::to_vec(value).map_err(|_| SettleError::Invalid(field))?.len() > MAX_RECEIPT_BYTES
    {
        return Err(SettleError::Invalid(field));
    }
    Ok(())
}

/// The operator's declared name and the evidence text, with the bounds every operator write shares (the settlement ledger and the
/// compensation commands). `reason` is checked only when given; a command that requires one passes it.
pub fn validate_operator_reason(operator: &str, reason: Option<&str>) -> Result<(), SettleError> {
    let operator_ok = !operator.trim().is_empty() && operator.chars().count() <= MAX_OPERATOR_CHARS && operator.chars().all(|c| !c.is_control());
    if !operator_ok {
        return Err(SettleError::Invalid("operator"));
    }
    if let Some(reason) = reason
        && (reason.trim().is_empty() || reason.chars().count() > MAX_REASON_CHARS || reason.chars().any(|c| c.is_control() && c != '\n'))
    {
        return Err(SettleError::Invalid("reason"));
    }
    Ok(())
}

/// Bounds of the operator's own input; shared by the PostgreSQL and MySQL ledgers.
pub fn validate(request: &Settlement<'_>) -> Result<(), SettleError> {
    validate_operator_reason(request.operator, Some(request.reason))?;
    match request.outcome {
        Outcome::Applied => {
            if !request.status.is_some_and(|status| (100..=599).contains(&status)) {
                return Err(SettleError::Invalid("status"));
            }
            validate_document(request.body.as_ref().unwrap_or(&Value::Null), "body")?;
        }
        Outcome::NotApplied => {
            if request.status.is_some() || request.body.is_some() {
                return Err(SettleError::Invalid("receipt"));
            }
        }
    }
    if let Some(evidence) = &request.evidence {
        validate_document(evidence, "evidence")?;
    }
    Ok(())
}

/// Canonical receipt and state transition, shared by both adapters.
/// Database locking and commit ownership remain with the caller.
pub fn prepare_receipt(request: &Settlement<'_>) -> Result<(&'static str, Value), SettleError> {
    validate(request)?;
    match request.outcome {
        Outcome::Applied => {
            Ok(("SUCCEEDED", applied_receipt(request.status.ok_or(SettleError::Invalid("status"))?, request.body.clone().unwrap_or(Value::Null))))
        }
        Outcome::NotApplied => Ok(("FAILED", not_applied_receipt())),
    }
}

/// SQL NULL is absence; a stored JSON null is an existing result.
pub fn is_unresolved(state: &str, has_result: bool) -> bool {
    matches!(state, "PENDING" | "UNKNOWN") && !has_result
}

/// Settles one unresolved HTTP effect inside the caller's transaction (`tx`), which the caller commits. The job row and the
/// effect row are locked, so a worker cannot touch either meanwhile.
pub async fn settle(tx: &impl GenericClient, schema: &str, infra: &str, request: &Settlement<'_>) -> Result<Settled, SettleError> {
    let (state, receipt) = prepare_receipt(request)?;
    http_effect_endpoint(request.effect_key).ok_or(SettleError::NotHttpEffect)?;
    let db = |_| SettleError::Database;
    let job = tx
        .query_opt(&format!("SELECT state FROM {schema}.aip_jobs WHERE id=$1::text::uuid FOR UPDATE"), &[&request.run_id])
        .await
        .map_err(db)?
        .ok_or(SettleError::JobNotFound)?;
    if job.try_get::<_, String>(0).map_err(db)? != "FAILED" {
        return Err(SettleError::JobNotFailed);
    }
    let effect = tx
        .query_opt(
            &format!("SELECT request_digest,state,result FROM {schema}.aip_effects WHERE run_id=$1::text::uuid AND effect_key=$2 FOR UPDATE"),
            &[&request.run_id, &request.effect_key],
        )
        .await
        .map_err(db)?
        .ok_or(SettleError::EffectNotFound)?;
    let digest: String = effect.try_get(0).map_err(db)?;
    let prior_state: String = effect.try_get(1).map_err(db)?;
    let prior_result: Option<Value> = effect.try_get(2).map_err(db)?;
    // The same predicate the runtime uses: an unresolved receipt has no result.
    if !is_unresolved(&prior_state, prior_result.is_some()) {
        return Err(SettleError::EffectNotUnresolved);
    }
    let changed = tx
        .execute(
            &format!(
                "UPDATE {schema}.aip_effects SET state=$3,result=$4 WHERE run_id=$1::text::uuid AND effect_key=$2 AND request_digest=$5 AND state=$6 AND result IS NULL"
            ),
            &[&request.run_id, &request.effect_key, &state, &receipt, &digest, &prior_state],
        )
        .await
        .map_err(db)?;
    if changed != 1 {
        return Err(SettleError::EffectNotUnresolved);
    }
    let row = tx
        .query_one(
            &format!(
                "INSERT INTO {infra}.aip_effect_settlements(operator,run_id,effect_key,request_digest,outcome,prior_state,reason,receipt,evidence) \
                 VALUES($1,$2::text::uuid,$3,$4,$5,$6,$7,$8,$9) RETURNING id"
            ),
            &[
                &request.operator,
                &request.run_id,
                &request.effect_key,
                &digest,
                &request.outcome.label(),
                &prior_state,
                &request.reason,
                &(request.outcome == Outcome::Applied).then_some(receipt.clone()),
                &request.evidence,
            ],
        )
        .await
        .map_err(db)?;
    Ok(Settled { id: row.try_get(0).map_err(db)?, prior_state })
}

/// Unresolved HTTP effects of FAILED runs: what an operator may settle. Payloads, owners and grants are never listed.
pub async fn list_unresolved(tx: &impl GenericClient, schema: &str, run: Option<&str>, limit: i64) -> Result<Vec<Value>, SettleError> {
    if !(1..=500).contains(&limit) {
        return Err(SettleError::Invalid("limit"));
    }
    let rows = tx
        .query(
            &format!(
                "SELECT e.run_id::text,e.effect_key,e.state,j.operation,j.state \
                 FROM {schema}.aip_effects e JOIN {schema}.aip_jobs j ON j.id=e.run_id \
                 WHERE e.state IN ('PENDING','UNKNOWN') AND e.result IS NULL AND ($1::text IS NULL OR e.run_id=$1::text::uuid) \
                 ORDER BY j.created_at DESC, e.effect_key LIMIT {limit}"
            ),
            &[&run],
        )
        .await
        .map_err(|_| SettleError::Database)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let db = |_| SettleError::Database;
        let key: String = row.try_get(1).map_err(db)?;
        let job_state: String = row.try_get(4).map_err(db)?;
        out.push(json!({
            "runId": row.try_get::<_, String>(0).map_err(db)?,
            "effectKey": key,
            "state": row.try_get::<_, String>(2).map_err(db)?,
            "operation": row.try_get::<_, String>(3).map_err(db)?,
            "jobState": job_state,
            "endpoint": http_effect_endpoint(&key),
            "settleable": job_state == "FAILED" && http_effect_endpoint(&key).is_some(),
        }));
    }
    Ok(out)
}

/// The append-only ledger, newest first.
pub async fn history(tx: &impl GenericClient, infra: &str, run: Option<&str>, limit: i64) -> Result<Vec<Value>, SettleError> {
    if !(1..=500).contains(&limit) {
        return Err(SettleError::Invalid("limit"));
    }
    let rows = tx
        .query(
            &format!(
                "SELECT id,to_char(settled_at AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"'),operator,run_id::text,effect_key,outcome,prior_state,reason,receipt,evidence \
                 FROM {infra}.aip_effect_settlements WHERE ($1::text IS NULL OR run_id=$1::text::uuid) ORDER BY id DESC LIMIT {limit}"
            ),
            &[&run],
        )
        .await
        .map_err(|_| SettleError::Database)?;
    rows.iter()
        .map(|row| {
            let db = |_| SettleError::Database;
            Ok(json!({
                "id": row.try_get::<_, i64>(0).map_err(db)?,
                "settledAt": row.try_get::<_, String>(1).map_err(db)?,
                "operator": row.try_get::<_, String>(2).map_err(db)?,
                "runId": row.try_get::<_, String>(3).map_err(db)?,
                "effectKey": row.try_get::<_, String>(4).map_err(db)?,
                "outcome": row.try_get::<_, String>(5).map_err(db)?,
                "priorState": row.try_get::<_, String>(6).map_err(db)?,
                "reason": row.try_get::<_, String>(7).map_err(db)?,
                "receipt": row.try_get::<_, Option<Value>>(8).map_err(db)?,
                "evidence": row.try_get::<_, Option<Value>>(9).map_err(db)?,
            }))
        })
        .collect()
}

/// A provider's answer to a status lookup, read against the declared rules of the integration. `None` means the answer
/// does not decide the outcome, and the effect stays unresolved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookupRules {
    pub applied_statuses: Vec<u16>,
    pub applied_json_pointer: Option<String>,
    pub applied_values: Vec<Value>,
    pub not_applied_statuses: Vec<u16>,
}

impl LookupRules {
    pub fn classify(&self, status: u16, body: &Value) -> Option<Outcome> {
        let not_applied = self.not_applied_statuses.contains(&status);
        let applied = self.applied_statuses.contains(&status)
            && match &self.applied_json_pointer {
                None => true,
                Some(pointer) => body.pointer(pointer).is_some_and(|value| self.applied_values.contains(value)),
            };
        match (applied, not_applied) {
            (true, false) => Some(Outcome::Applied),
            (false, true) => Some(Outcome::NotApplied),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_outbound_http_effects_are_settleable_at_any_nesting() {
        assert_eq!(http_effect_endpoint("http.crm:first"), Some("crm"));
        assert_eq!(http_effect_endpoint("jobs.child:abc/http.pay.charge:k"), Some("pay.charge"));
        for key in ["apply.Order:abc", "create.Order:abc", "jobs.child:abc", "http.:x", "http.crm", "files.put:x", ""] {
            assert_eq!(http_effect_endpoint(key), None, "{key}");
        }
    }

    #[test]
    fn lookup_rules_decide_only_when_unambiguous() {
        let rules = LookupRules {
            applied_statuses: vec![200],
            applied_json_pointer: Some("/state".into()),
            applied_values: vec![json!("captured")],
            not_applied_statuses: vec![404],
        };
        assert_eq!(rules.classify(200, &json!({"state":"captured"})), Some(Outcome::Applied));
        assert_eq!(rules.classify(200, &json!({"state":"pending"})), None, "a provider still working proves nothing");
        assert_eq!(rules.classify(200, &json!({})), None);
        assert_eq!(rules.classify(404, &json!(null)), Some(Outcome::NotApplied));
        assert_eq!(rules.classify(500, &json!(null)), None);
        let overlap = LookupRules { applied_statuses: vec![200], not_applied_statuses: vec![200], ..LookupRules::default() };
        assert_eq!(overlap.classify(200, &json!({})), None, "contradictory rules never decide");
    }

    #[test]
    fn settlement_input_is_bounded_and_not_applied_carries_no_receipt() {
        let base = Settlement {
            run_id: "r",
            effect_key: "http.crm:first",
            outcome: Outcome::Applied,
            operator: "ops-1",
            reason: "provider dashboard shows the charge",
            status: Some(200),
            body: Some(json!({"id":"ch_1"})),
            evidence: None,
        };
        assert_eq!(validate(&base), Ok(()));
        assert_eq!(validate(&Settlement { operator: "  ", ..clone(&base) }), Err(SettleError::Invalid("operator")));
        assert_eq!(validate(&Settlement { reason: "", ..clone(&base) }), Err(SettleError::Invalid("reason")));
        assert_eq!(validate(&Settlement { status: Some(99), ..clone(&base) }), Err(SettleError::Invalid("status")));
        assert_eq!(validate(&Settlement { status: None, ..clone(&base) }), Err(SettleError::Invalid("status")));
        let big = Value::String("x".repeat(MAX_RECEIPT_BYTES + 1));
        assert_eq!(validate(&Settlement { body: Some(big), ..clone(&base) }), Err(SettleError::Invalid("body")));
        assert_eq!(validate(&Settlement { outcome: Outcome::NotApplied, ..clone(&base) }), Err(SettleError::Invalid("receipt")));
        assert_eq!(validate(&Settlement { outcome: Outcome::NotApplied, status: None, body: None, ..clone(&base) }), Ok(()));
    }

    #[test]
    fn settlement_documents_are_portable_and_bounded() {
        let base = Settlement {
            run_id: "r",
            effect_key: "http.crm:first",
            outcome: Outcome::Applied,
            operator: "ops",
            reason: "verified provider status",
            status: Some(200),
            body: None,
            evidence: None,
        };
        for value in [json!({"nested":["bad\0"]}), json!({"bad\0key":true})] {
            assert_eq!(validate(&Settlement { body: Some(value.clone()), ..clone(&base) }), Err(SettleError::Invalid("body")));
            assert_eq!(validate(&Settlement { evidence: Some(value), ..clone(&base) }), Err(SettleError::Invalid("evidence")));
        }
        let exact = json!("x".repeat(MAX_RECEIPT_BYTES - 2));
        let over = json!("x".repeat(MAX_RECEIPT_BYTES - 1));
        assert_eq!(validate(&Settlement { body: Some(exact.clone()), evidence: Some(exact), ..clone(&base) }), Ok(()));
        assert_eq!(validate(&Settlement { evidence: Some(over), ..clone(&base) }), Err(SettleError::Invalid("evidence")));
        assert_eq!(validate(&Settlement { body: Some(json!({"literal":"\\u0000"})), evidence: Some(Value::Null), ..clone(&base) }), Ok(()));
        let not_applied = Settlement { outcome: Outcome::NotApplied, status: None, body: None, ..clone(&base) };
        assert_eq!(validate(&Settlement { evidence: Some(json!("bad\0")), ..clone(&not_applied) }), Err(SettleError::Invalid("evidence")));
        assert_eq!(validate(&Settlement { evidence: Some(json!({"status":404})), ..not_applied }), Ok(()));
    }

    #[test]
    fn canonical_receipt_preserves_state_and_absent_result_contract() {
        let applied = Settlement {
            run_id: "r",
            effect_key: "http.crm:first",
            outcome: Outcome::Applied,
            operator: "ops",
            reason: "verified provider status",
            status: Some(200),
            body: None,
            evidence: None,
        };
        assert_eq!(prepare_receipt(&applied), Ok(("SUCCEEDED", json!({"status":200,"body":null,"retryAfterSeconds":null}))));
        let not_applied = Settlement { outcome: Outcome::NotApplied, status: None, ..clone(&applied) };
        assert_eq!(prepare_receipt(&not_applied), Ok(("FAILED", json!({"code":"WIRE.DELIVERY_FAILED","retryableHttp":true}))));
        assert_eq!(prepare_receipt(&Settlement { status: None, ..applied }), Err(SettleError::Invalid("status")));
        for state in ["PENDING", "UNKNOWN", "FAILED", "SUCCEEDED", "OTHER"] {
            assert_eq!(is_unresolved(state, false), matches!(state, "PENDING" | "UNKNOWN"));
            assert!(!is_unresolved(state, true));
        }
    }

    fn clone<'a>(s: &Settlement<'a>) -> Settlement<'a> {
        Settlement {
            run_id: s.run_id,
            effect_key: s.effect_key,
            outcome: s.outcome,
            operator: s.operator,
            reason: s.reason,
            status: s.status,
            body: s.body.clone(),
            evidence: s.evidence.clone(),
        }
    }
}
