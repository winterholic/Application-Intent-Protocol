//! Private feasibility module for managed PostgreSQL structured storage.
//! Not wired to definition admission, DDL, runtime, CLI, service or migration.
//! Reuses existing bounded DTO descriptor and value owners. The SQL sketch
//! is not an accepted database contract until actual differential PG proof.
use serde_json::Value;
use spike_v1_fixture::sema::{list_type, record_type};

const MAX_SAFE_INT: i64 = 9_007_199_254_740_991;
// A conservative upper bound on JSON-escaped Text bytes, not a new limit.
const TEXT_MAX_WIRE: usize = 4096 * 6 + 2;

/// Candidate top-level SQL NULL means a nullable absent stored value, never
/// the distinct JSONB top-level `null`. Existing opaque Json stays unchanged.
pub fn accepts(ty: &str, value: &Value) -> bool {
    let base = ty.strip_suffix('?').unwrap_or(ty);
    if list_type(base).is_none() && record_type(base).is_none() {
        return false;
    }
    if value.is_null() {
        return ty.ends_with('?');
    }
    if list_type(base).is_some() {
        super::scalar::valid_list(base, value)
    } else {
        super::scalar::valid_record(base, value)
    }
}

/// Pure conservative encoded-size estimate; does not adopt a per-field or
/// per-request budget. Validate the complete descriptor before recursing.
/// Actual request budgets include envelopes, multiple fields, and bundles.
pub fn worst_case_json_bytes(ty: &str) -> Option<usize> {
    let base = ty.strip_suffix('?').unwrap_or(ty);
    if list_type(base).is_none() && record_type(base).is_none() {
        return None;
    }
    size(ty)
}

fn size(ty: &str) -> Option<usize> {
    let base = ty.strip_suffix('?').unwrap_or(ty);
    let nonnull = match base {
        "Text" => TEXT_MAX_WIRE,
        "Int" => 17, // sign + 16 safe-integer digits
        "Bool" => 5,
        _ if list_type(base).is_some() => {
            let (element, max) = list_type(base)?;
            let max = usize::from(max);
            2 + max * size(element)? + max.saturating_sub(1)
        }
        _ => {
            let fields = record_type(base)?;
            let mut bytes = 2 + fields.len().saturating_sub(1);
            for (key, _, field_type) in fields {
                // Existing record keys are bounded ASCII identifiers.
                bytes += key.len() + 3 + size(&field_type)?;
            }
            bytes
        }
    };
    Some(if ty.ends_with('?') { nonnull.max(4) } else { nonnull })
}

/// Compile a deterministic constraint expression from a canonical DTO shape
/// and one physical column identifier. No user JSON values enter SQL text.
/// Caller must eventually pin UTF8, managed authority and exact facts marker.
/// The JSONB representation is a proposal, not a general SQL expression API.
pub fn check_expression(ty: &str, column: &str) -> Option<String> {
    let base = ty.strip_suffix('?').unwrap_or(ty);
    if list_type(base).is_none() && record_type(base).is_none() {
        return None;
    }
    let mut chars = column.bytes();
    if column.len() > 63 || !chars.next().is_some_and(|c| c.is_ascii_alphabetic()) || !chars.all(|c| c.is_ascii_alphanumeric() || c == b'_') {
        return None;
    }
    let expr = format!("\"{column}\"");
    let check = shape(base, &expr)?;
    // Unlike JSONB null, SQL NULL can represent a nullable root.
    Some(if ty.ends_with('?') {
        format!("({expr} IS NULL OR COALESCE(({check}), FALSE))")
    } else {
        format!("({expr} IS NOT NULL AND COALESCE(({check}), FALSE))")
    })
}

fn shape(base: &str, expr: &str) -> Option<String> {
    let kind = format!("jsonb_typeof({expr})");
    let text = format!("({expr} #>> '{{}}')");
    match base {
        "Text" => return Some(format!("CASE WHEN {kind} = 'string' THEN octet_length({text}) <= 4096 ELSE FALSE END")),
        "Bool" => return Some(format!("{kind} = 'boolean'")),
        "Int" => {
            // Require exact integral JSONB text, not 1.0. A guarded numeric
            // comparison keeps SQL overflow and nonnumeric values out.
            return Some(format!(
                "CASE WHEN {kind} = 'number' AND {text} ~ '^(0|-?[1-9][0-9]*)$' THEN ({text})::numeric BETWEEN -{MAX_SAFE_INT} AND {MAX_SAFE_INT} ELSE FALSE END"
            ));
        }
        _ => {}
    }
    if let Some((element, max)) = list_type(base) {
        let length = format!("jsonb_array_length({expr})");
        let mut conditions = vec![format!("{length} <= {max}")];
        for i in 0..max {
            let item = format!("({expr} -> {i})");
            let valid = shape(element, &item)?;
            conditions.push(format!("CASE WHEN {length} > {i} THEN COALESCE(({valid}), FALSE) ELSE TRUE END"));
        }
        return Some(format!("CASE WHEN {kind} = 'array' THEN ({}) ELSE FALSE END", conditions.join(" AND ")));
    }
    let fields = record_type(base)?;
    // Record descriptor owner has already constrained keys to ASCII names
    // and sorted them strictly, so these trusted schema literals need no
    // request value escaping. Always check against that owner first.
    let keys = fields.iter().map(|(key, _, _)| format!("'{key}'")).collect::<Vec<_>>().join(", ");
    let mut conditions = vec![format!("({expr} - ARRAY[{keys}]::text[]) = '{{}}'::jsonb")];
    for (key, optional, ty) in fields {
        let present = format!("({expr} ? '{key}')");
        let item = format!("({expr} -> '{key}')");
        let base = ty.strip_suffix('?').unwrap_or(&ty);
        let valid = shape(base, &item)?;
        let valid =
            if ty.ends_with('?') { format!("({item} = 'null'::jsonb OR COALESCE(({valid}), FALSE))") } else { format!("COALESCE(({valid}), FALSE)") };
        conditions.push(format!("CASE WHEN {present} THEN {valid} ELSE {} END", if optional { "TRUE" } else { "FALSE" }));
    }
    Some(format!("CASE WHEN {kind} = 'object' THEN ({}) ELSE FALSE END", conditions.join(" AND ")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn record() -> String {
        let nested = format!("Record<{}>", serde_json::to_string(&vec![("active", false, "Bool"), ("samples", false, "List<Int,4>")]).unwrap());
        format!(
            "Record<{}>",
            serde_json::to_string(&vec![("label", false, "Text".to_string()), ("meta", false, nested), ("note", true, "Text?".into())]).unwrap()
        )
    }

    #[test]
    fn existing_value_domain_reused_without_opaque_json_or_null_conflation() {
        let r = record();
        let v = json!({"label":"ice","meta":{"active":true,"samples":[-MAX_SAFE_INT,0,MAX_SAFE_INT]}});
        assert!(accepts(&r, &v));
        let mut explicit = v.clone();
        explicit["note"] = Value::Null;
        assert!(accepts(&r, &explicit));
        assert!(!accepts(&r, &Value::Null));
        assert!(accepts(&format!("{r}?"), &Value::Null));
        assert!(!accepts("Json?", &v));
        let mut extra = v.clone();
        extra["extra"] = json!(1);
        assert!(!accepts(&r, &extra));
        let mut invalid = v.clone();
        invalid["meta"]["samples"] = json!([1, 2, 3, 4, 5]);
        assert!(!accepts(&r, &invalid));
        assert!(!accepts("List<Int,2>", &json!([true])));
        assert!(!accepts("List<Int,2>", &json!([MAX_SAFE_INT + 1])));
        assert!(accepts("List<Int,2>", &json!([])));
        assert!(accepts("List<Text,2>", &json!(["é".repeat(2048)])));
        assert!(!accepts("List<Text,2>", &json!(["é".repeat(2049)])));
    }

    #[test]
    fn check_is_total_shape_guard_and_declared_bounded_only() {
        let r = record();
        let check = check_expression(&format!("{r}?"), "samples").unwrap();
        assert!(check.starts_with("(\"samples\" IS NULL OR COALESCE("));
        assert!(check.contains("CASE WHEN jsonb_typeof("));
        assert!(check.contains("ARRAY['label', 'meta', 'note']::text[]"));
        assert!(check.contains("? 'note'"));
        assert!(check.contains("= 'null'::jsonb"));
        assert!(check.contains("::numeric BETWEEN -9007199254740991 AND 9007199254740991"));
        assert!(check.contains("<= 4"));
        assert!(check_expression("List<Int,2>", "samples").unwrap().contains("IS NOT NULL"));
        assert!(check_expression("List<Int,65>", "samples").is_none());
        assert!(check_expression("Json", "samples").is_none());
        assert!(check_expression("List<Int,2>", "not a column").is_none());
        assert!(check_expression("Record<[[\"not key\",false,\"Text\"]]>", "samples").is_none());
    }

    #[test]
    fn conservative_size_is_explicit_without_claiming_transport_limit() {
        assert_eq!(worst_case_json_bytes("List<Int,64>"), Some(1153));
        assert_eq!(worst_case_json_bytes("List<Text,64>"), Some(1573057));
        assert!(worst_case_json_bytes(&record()).unwrap() > 4096);
        assert_eq!(worst_case_json_bytes("List<Float,2>"), None);
    }
}
