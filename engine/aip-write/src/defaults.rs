//! Server-owned field defaults (DEFAULT-01) for a create.
//!
//! A resource field declares `default <literal>`, `default now` or `default actor`; the compiler records it as
//! `fields.<f>.default` (`{"lit":v}`, `{"now":true}`, `{"actor":true}`). When a create leaves the field out, the server supplies
//! the value before the create `allow` is judged, so the policy sees the final row. A field the caller did supply, including an
//! explicit `null`, is never replaced: omission is the absence of the key, nothing else. A field the public create does not list
//! cannot be supplied by the caller at all (`WIRE.FIELD_NOT_EXPOSED`, decided by the request parser before this module runs).
//!
//! Every create path (public `expose create`, bundle `create`, compose `create` step, natural-key upsert insert) reaches
//! `create_row_with_conflict`, which calls [`fill`] once. A transition `create` effect gets its omitted defaults at compile
//! time (`default_values.rs` writes them into the effect's values), and the MySQL writer uses [`fills`] with its own
//! actor-identity lookup.
use super::{literal, rej, typed_query, write_err, Src};
use serde_json::{json, Value};
use spike_v2_read::id_wire::{id_kind, IdWire};
use spike_v2_read::plan::{Caller, Reject};
use spike_v2_read::sqlgen::{Ctx, Env};
use tokio_postgres::Transaction;

/// What the server puts into one omitted field.
pub enum Fill {
    /// A value that needs no database lookup.
    Value(Src),
    /// The caller's own identity, for an actor resource with UUID identities. The numeric handle on the caller is only an
    /// internal handle; the stored reference is the UUID that handle maps to, resolved inside the same transaction.
    ActorUuid(i64),
}

/// Whether the resource declares any default (the common case is no, and then nothing below runs).
pub fn declared(facts: &Value, target: &str) -> bool {
    facts["resources"][target]["fields"].as_object().is_some_and(|fields| fields.values().any(|field| field.get("default").is_some()))
}

/// The defaults to fill for a create whose supplied fields are `supplied`, in field order. No database access.
pub fn fills(facts: &Value, target: &str, supplied: &[(String, Src)], caller: &Caller) -> Result<Vec<(String, Fill)>, Reject> {
    let mut out = vec![];
    let Some(fields) = facts["resources"][target]["fields"].as_object() else { return Ok(out) };
    for (name, field) in fields {
        let Some(default) = field.get("default") else { continue };
        if supplied.iter().any(|(given, _)| given == name) {
            continue;
        }
        let fill = if default.get("now").is_some() {
            Fill::Value(Src::Lit(caller.now.clone(), "timestamptz"))
        } else if default.get("actor").is_some() {
            // An unauthenticated create is refused, never stored with a null author.
            let Some(handle) = caller.actor_id else {
                return rej("WIRE.FORBIDDEN", format!("`{target}.{name}`의 default actor를 채울 호출자가 없음"));
            };
            let actor = facts["actor"].as_str().unwrap_or_default();
            if id_kind(facts, actor) == "uuid" {
                Fill::ActorUuid(handle)
            } else {
                Fill::Value(Src::Lit(handle.to_string(), "bigint"))
            }
        } else if let Some(value) = default.get("lit") {
            // The same parser and range check a supplied value goes through.
            Fill::Value(literal(facts, target, name, value, IdWire::DecimalString)?)
        } else {
            return Err(super::internal(format!("`{target}.{name}` default 형식을 알 수 없음")));
        };
        out.push((name.clone(), fill));
    }
    Ok(out)
}

/// `values` plus every omitted default, or `None` when the resource declares none or nothing was omitted.
pub(crate) async fn fill(
    tx: &Transaction<'_>,
    facts: &Value,
    target: &str,
    values: &[(String, Src)],
    caller: &Caller,
) -> Result<Option<Vec<(String, Src)>>, Reject> {
    if !declared(facts, target) {
        return Ok(None);
    }
    let pending = fills(facts, target, values, caller)?;
    if pending.is_empty() {
        return Ok(None);
    }
    let mut filled = values.to_vec();
    for (field, fill) in pending {
        let src = match fill {
            Fill::Value(src) => src,
            Fill::ActorUuid(_) => Src::Lit(actor_uuid(tx, facts, caller).await?, "uuid"),
        };
        filled.push((field, src));
    }
    Ok(Some(filled))
}

/// The UUID of the caller's actor row, through the same identity mapping the policy evaluator uses for `actor`.
async fn actor_uuid(tx: &Transaction<'_>, facts: &Value, caller: &Caller) -> Result<String, Reject> {
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
    let actor = cx.value(&json!({ "path": { "root": "actor", "segs": [] } }), &Env::default()).map_err(super::internal)?;
    let rows = typed_query(tx, &format!("SELECT ({actor})::text"), &cx.params.values).await.map_err(|e| write_err("default actor", e))?;
    match rows.first().and_then(|row| row.get::<_, Option<String>>(0)) {
        Some(uuid) => Ok(uuid),
        None => rej("WIRE.FORBIDDEN", "default actor를 채울 호출자 행이 없음"),
    }
}
