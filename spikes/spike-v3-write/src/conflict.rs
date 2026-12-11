//! Internal preflight for a future opt-in natural-key write. Not a public wire operation.
use super::{literal, rej, Src};
use serde_json::{Map, Value};
use spike_v2_read::{id_wire::IdWire, plan::Reject};
use std::collections::BTreeSet;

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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
