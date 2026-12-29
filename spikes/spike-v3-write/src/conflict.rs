//! Natural-key upsert (DATA-21). The conflict target, the update transition and the resource are always read from the
//! definition facts (`exposeUpsert`); a request only supplies the candidate row and the update input.
use super::{
    apply_in_with_wire, apply_input, column, create_literals, create_row_with_conflict, ensure_refs_readable, exposed, internal, keys, literal, rej,
    typed_query, write_err, Applied, CreateAttempt, Knobs, Src,
};
use serde_json::{json, Map, Value};
use spike_v2_read::{
    id_wire::{emit_entity_id, EntityId, IdWire},
    plan::{Caller, Reject},
    sqlgen::{Ctx, Env},
};
use std::collections::BTreeSet;
use tokio_postgres::Transaction;

/// Resolve a server-declared ordered unique key against a fully supplied create candidate.
/// The first slice deliberately excludes nullable, encrypted and non-Text/Int/Ref keys.
/// No lookup, locking, authorization, SQL execution or upsert is performed here.
pub fn conflict_values(
    facts: &Value,
    resource: &str,
    declared_key: &[&str],
    values: &Map<String, Value>,
    wire: IdWire,
) -> Result<Vec<(String, Src)>, Reject> {
    let rf = &facts["resources"][resource];
    let Some(exposed) = rf["exposeCreate"]["fields"].as_array() else {
        return rej("WIRE.NOT_EXPOSED", "create is not exposed");
    };
    let distinct: BTreeSet<_> = declared_key.iter().copied().collect();
    if declared_key.is_empty() || distinct.len() != declared_key.len() {
        return rej("WIRE.BAD_VALUE", "conflict key must contain distinct fields");
    }
    if !rf["unique"].as_array().is_some_and(|keys| {
        keys.iter().any(|key| {
            key.as_array().is_some_and(|fields| {
                fields.len() == declared_key.len() && fields.iter().zip(declared_key).all(|(field, name)| field.as_str() == Some(*name))
            })
        })
    }) {
        return rej("WIRE.BAD_VALUE", "conflict key must match an ordered unique declaration");
    }
    let mut parsed = Vec::with_capacity(declared_key.len());
    for &field in declared_key {
        let fd = &rf["fields"][field];
        let ty = fd["ty"].as_str().unwrap_or("");
        if ty.ends_with('?') || fd.get("encrypted").is_some() || !(matches!(ty, "Text" | "Int") || ty.starts_with("Ref<")) {
            return rej("WIRE.UNSUPPORTED", "unsupported conflict key field");
        }
        if !exposed.iter().any(|name| name.as_str() == Some(field)) {
            return rej("WIRE.FIELD_NOT_EXPOSED", "conflict key field is not exposed for create");
        }
        let Some(value) = values.get(field).filter(|value| !value.is_null()) else {
            return rej("WIRE.BAD_VALUE", "conflict key field must be supplied and non-null");
        };
        parsed.push((field.to_string(), literal(facts, resource, field, value, wire)?));
    }
    Ok(parsed)
}

/// Internal PostgreSQL lookup for a server-selected key. The caller must still authorize
/// create and the declared update transition; a missing visible row is not proof of
/// absence. The unique constraint must arbitrate concurrent inserts. Never expose this
/// intermediate result to a client or reuse the ID outside this transaction.
pub async fn lock_visible_conflict(
    tx: &Transaction<'_>,
    facts: &Value,
    resource: &str,
    declared_key: &[&str],
    values: &Map<String, Value>,
    caller: &Caller,
    wire: IdWire,
) -> Result<Option<EntityId>, Reject> {
    if !facts["externalStorage"].is_null() {
        return rej("WIRE.ADAPTER_UNSUPPORTED", "conflict lookup requires managed PostgreSQL storage");
    }
    let key = conflict_values(facts, resource, declared_key, values, wire)?;
    let rf = &facts["resources"][resource];
    if rf["fields"].get("id").is_none() || !rf["fieldRead"]["id"].is_null() || declared_key.iter().any(|field| !rf["fieldRead"][*field].is_null()) {
        return rej("WIRE.POLICY_FIELD_NOT_FILTERABLE", "conflict lookup requires unguarded identity and key fields");
    }
    let knobs = Knobs::default();
    ensure_refs_readable(tx, facts, resource, &key, caller, &knobs, |_, _| " FOR SHARE OF t").await?;
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
    cx.lock_reads = true;
    let env = Env { this: Some(("t".into(), resource.to_string())), ..Default::default() };
    let mut conditions = vec![cx.cond(&rf["rowRead"], &env).map_err(internal)?];
    for (field, src) in key {
        let Src::Lit(value, cast) = src else {
            return rej("WIRE.BAD_VALUE", "conflict key requires literal values");
        };
        let col = column(facts, resource, &field).ok_or_else(|| internal("conflict key column missing"))?;
        let param = cx.params.bind(Some(value), cast);
        conditions.push(format!("t.{col} = {param}"));
    }
    let sql = format!("SELECT t.id FROM {} t WHERE {} LIMIT 2 FOR UPDATE OF t", cx.table(resource), conditions.join(" AND "));
    let rows = typed_query(tx, &sql, &cx.params.values).await.map_err(|e| write_err("conflict lookup", e))?;
    match rows.as_slice() {
        [] => Ok(None),
        [row] => Ok(Some(row.get(0))),
        _ => rej("WIRE.INTERNAL", "declared conflict key is not unique"),
    }
}

/// A validated public upsert request. `key` and `transition` come from the definition, never from the request.
#[derive(Debug)]
pub struct PublicUpsert {
    pub resource: String,
    pub key: Vec<String>,
    pub transition: String,
    pub candidate: Map<String, Value>,
    pub update: Map<String, Value>,
}

/// Parse `{"upsert":"Resource","values":{..},"update":{..}}`. Only resources that declare `expose upsert` accept it.
pub fn parse_public_upsert(facts: &Value, req: &Value) -> Result<PublicUpsert, Reject> {
    let object = req.as_object().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "request must be an object".into() })?;
    keys(object, &["upsert", "values", "update"], "upsert request")?;
    let resource =
        object.get("upsert").and_then(Value::as_str).ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "upsert resource required".into() })?;
    let declared = &facts["resources"][resource]["exposeUpsert"];
    let (Some(key), Some(transition)) = (declared["key"].as_array(), declared["onConflict"].as_str()) else {
        return rej("WIRE.NOT_EXPOSED", format!("upsert is not exposed for `{resource}`"));
    };
    let key =
        key.iter().map(|field| field.as_str().map(str::to_string).ok_or_else(|| internal("upsert key facts"))).collect::<Result<Vec<_>, _>>()?;
    let candidate = match object.get("values") {
        Some(Value::Object(values)) => values.clone(),
        _ => return rej("WIRE.BAD_VALUE", "upsert `values` must be an object"),
    };
    let update = match object.get("update") {
        None => Map::new(),
        Some(Value::Object(update)) => update.clone(),
        Some(_) => return rej("WIRE.BAD_VALUE", "upsert `update` must be an object"),
    };
    Ok(PublicUpsert { resource: resource.to_string(), key, transition: transition.to_string(), candidate, update })
}

/// A server-owned definition binding; never construct it from caller-provided
/// resource, key or transition names.
pub struct UpsertSpec<'a> {
    pub resource: &'a str,
    pub key: &'a [&'a str],
    pub transition: &'a str,
}

#[derive(Debug)]
pub enum UpsertOutcome {
    Created(EntityId),
    Updated(Applied),
}

/// Shared structural preparation for public dry-run and actual upsert.
/// This does not inspect rows, authorize, begin SQL or predict outcomes.
fn prepare_upsert_values(
    facts: &Value,
    spec: &UpsertSpec<'_>,
    candidate: &Map<String, Value>,
    update: &Map<String, Value>,
    wire: IdWire,
) -> Result<(String, Vec<(String, Src)>), Reject> {
    let resource = spec.resource;
    let rf = &facts["resources"][resource];
    if !facts["externalStorage"].is_null()
        || rf["fields"].as_object().is_some_and(|fields| fields.values().any(|field| field.get("encrypted").is_some()))
    {
        return rej("WIRE.ADAPTER_UNSUPPORTED", "upsert requires managed unencrypted storage");
    }
    conflict_values(facts, resource, spec.key, candidate, wire)?;
    if rf["fields"].get("id").is_none() || !rf["fieldRead"]["id"].is_null() || spec.key.iter().any(|field| !rf["fieldRead"][*field].is_null()) {
        return rej("WIRE.POLICY_FIELD_NOT_FILTERABLE", "upsert requires unguarded identity and key fields");
    }
    let name = format!("{resource}.{}", spec.transition);
    let (res, tr, ex) = exposed(facts, &name)?;
    let transition = &rf["transitions"][tr];
    if res != resource
        || ex["internal"] == true
        || !ex["target"].as_array().is_some_and(|forms| forms.iter().any(|form| form == "id"))
        || transition["delete"] == true
        || transition["effects"].as_array().is_some_and(|effects| !effects.is_empty())
        || spec.key.iter().any(|field| {
            transition["to"].get(*field).is_some()
                || transition["patch"].as_array().is_some_and(|fields| fields.iter().any(|name| name.as_str() == Some(*field)))
        })
    {
        return rej("WIRE.UNSUPPORTED", "upsert transition must preserve the key and have no effects");
    }
    keys(update, &["values", "expect", "input"], "upsert update")?;
    apply_input(facts, res, tr, update, wire)?;
    let row = create_literals(facts, resource, candidate, wire, false)?;
    Ok((name, row))
}

/// Validate the same pre-transaction structure as the write path. The
/// author-tool caller supplies already compiled definition facts; no row or
/// authorization decision is made and no prepared values are returned.
#[doc(hidden)]
pub fn preflight_public_upsert(facts: &Value, upsert: &PublicUpsert, wire: IdWire) -> Result<(), Reject> {
    let key: Vec<&str> = upsert.key.iter().map(String::as_str).collect();
    let spec = UpsertSpec { resource: &upsert.resource, key: &key, transition: &upsert.transition };
    prepare_upsert_values(facts, &spec, &upsert.candidate, &upsert.update, wire).map(|_| ())
}

/// Internal transaction-owning entry point for a server-selected natural-key write.
/// Reuse the established write deadline, SERIALIZABLE retry bound, commit outcome
/// classification and invariant checks. Never retry an unknown commit; durable
/// request-key replay belongs to the product journal, not this helper.
pub async fn upsert_owned(
    db: &mut tokio_postgres::Client,
    facts: &Value,
    spec: &UpsertSpec<'_>,
    candidate: &Map<String, Value>,
    update: &Map<String, Value>,
    caller: &Caller,
    wire: IdWire,
) -> Result<UpsertOutcome, Reject> {
    super::with_deadline(|ctl| async move {
        let knobs = Knobs::default();
        let mut attempt = 0;
        loop {
            let result = async {
                let tx = super::begin(&mut *db, true, ctl.started).await?;
                let out = upsert_in(&tx, facts, spec, candidate, update, caller, wire).await.map_err(|e| super::before_commit_rejection(&tx, e))?;
                super::refresh_write_timeout(&tx, ctl.started).await?;
                super::run_checks(&tx, facts, caller, &knobs).await.map_err(|e| super::before_commit_rejection(&tx, e))?;
                super::commit(tx, &ctl, &knobs).await?;
                Ok(out)
            }
            .await;
            match result {
                Err(e) if super::retry_owned_transaction(&e, attempt) => {
                    attempt += 1;
                    super::retry_backoff(attempt).await;
                }
                other => return other,
            }
        }
    })
    .await
}

/// Internal first execution slice. Requires a managed PostgreSQL SERIALIZABLE
/// transaction. The caller owns deadline, retry, journal, checks_in and commit;
/// roll back the entire transaction on any rejection. Not a public wire route.
pub async fn upsert_in(
    tx: &Transaction<'_>,
    facts: &Value,
    spec: &UpsertSpec<'_>,
    candidate: &Map<String, Value>,
    update: &Map<String, Value>,
    caller: &Caller,
    wire: IdWire,
) -> Result<UpsertOutcome, Reject> {
    upsert_in_with_knobs(tx, facts, spec, candidate, update, caller, wire, &Knobs::default()).await
}

/// Server-owned write context; the journal caller supplies the ordinary audit and policy knobs.
#[allow(clippy::too_many_arguments)]
pub async fn upsert_in_with_knobs(
    tx: &Transaction<'_>,
    facts: &Value,
    spec: &UpsertSpec<'_>,
    candidate: &Map<String, Value>,
    update: &Map<String, Value>,
    caller: &Caller,
    wire: IdWire,
    knobs: &Knobs,
) -> Result<UpsertOutcome, Reject> {
    let resource = spec.resource;
    let (name, row) = prepare_upsert_values(facts, spec, candidate, update, wire)?;
    let isolation: String = tx.query_one("SHOW transaction_isolation", &[]).await.map_err(|e| write_err("upsert isolation", e))?.get(0);
    if isolation != "serializable" {
        return rej("WIRE.UNSUPPORTED", "upsert requires serializable transaction");
    }
    ensure_refs_readable(tx, facts, resource, &row, caller, knobs, |_, _| " FOR SHARE OF t").await?;
    match create_row_with_conflict(tx, facts, resource, &row, caller, knobs, Some(spec.key)).await? {
        CreateAttempt::Created(Some(id)) => Ok(UpsertOutcome::Created(id)),
        CreateAttempt::Created(None) => Err(internal("upsert created row without id")),
        CreateAttempt::Conflict => {
            let Some(id) = lock_visible_conflict(tx, facts, resource, spec.key, candidate, caller, wire).await? else {
                // Same generic unique-conflict result as normal create. Never return
                // an invisible ID or treat a missing visible match as permission.
                return rej("WIRE.ALREADY_EXISTS", "unique constraint conflict");
            };
            let mut request = update.clone();
            request.insert("apply".into(), json!(name));
            // Legacy request IDs are decimal strings even though legacy result IDs
            // are JSON numbers. Keep the existing input parser and its bounds.
            let target_id = if wire == IdWire::Legacy { json!(id.to_string()) } else { emit_entity_id(id, wire)? };
            request.insert("target".into(), json!({"ids":[target_id]}));
            let result = apply_in_with_wire(tx, facts, &Value::Object(request), caller, knobs, wire).await?;
            Ok(UpsertOutcome::Updated(result))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Value {
        spike_v1_fixture::load_str(
            "resource Member { fields { id: Id } } actor Member resource Reservation { fields { id: Id; owner: Member; code: Text(1..20); memo: Text? } unique owner, code; unique memo; expose create { allow owner = actor; fields owner, code, memo } }",
            spike_v1_fixture::Form::A,
        )
        .unwrap()
        .execution
    }

    #[test]
    fn conflict_key_is_declared_ordered_complete_and_typed() {
        let facts = facts();
        for (wire, owner) in [(IdWire::Legacy, json!("01")), (IdWire::DecimalString, json!("1")), (IdWire::SafeNumber, json!(1))] {
            let candidate = json!({"owner":owner,"code":"sku"});
            let result = conflict_values(&facts, "Reservation", &["owner", "code"], candidate.as_object().unwrap(), wire).unwrap();
            assert_eq!(result.len(), 2);
            assert!(matches!(&result[0], (field, Src::Lit(value, "bigint")) if field == "owner" && value == "1"));
            assert!(matches!(&result[1], (field, Src::Lit(value, "text")) if field == "code" && value == "sku"));
            for key in [&["code", "owner"][..], &["owner"][..], &["owner", "owner"][..], &[][..]] {
                assert!(conflict_values(&facts, "Reservation", key, candidate.as_object().unwrap(), wire).is_err());
            }
            for invalid in [json!({"owner":owner}), json!({"owner":owner,"code":null}), json!({"owner":owner,"code":""})] {
                assert!(conflict_values(&facts, "Reservation", &["owner", "code"], invalid.as_object().unwrap(), wire).is_err());
            }
        }
    }

    #[test]
    fn conflict_key_does_not_infer_nullable_hidden_or_encrypted_values() {
        let mut facts = facts();
        let candidate = json!({"owner":"1","code":"sku","memo":"note"});
        let values = candidate.as_object().unwrap();
        assert!(conflict_values(&facts, "Reservation", &["memo"], values, IdWire::DecimalString).is_err());
        facts["resources"]["Reservation"]["exposeCreate"]["fields"] = json!(["owner", "memo"]);
        assert!(conflict_values(&facts, "Reservation", &["owner", "code"], values, IdWire::DecimalString).is_err());
        facts["resources"]["Reservation"]["exposeCreate"]["fields"] = json!(["owner", "code", "memo"]);
        facts["resources"]["Reservation"]["fields"]["code"]["encrypted"] = json!({});
        assert!(conflict_values(&facts, "Reservation", &["owner", "code"], values, IdWire::DecimalString).is_err());
    }
}
