//! Normalized extension-only value descriptors and their pure acceptance domain.
//! No SQL conversion, database access, wire-mode policy or execution belongs here.
use serde_json::Value;

/// Canonical descriptor shared by the compiler and downstream validators.
pub fn list_type(ty: &str) -> Option<(&str, u8)> {
    let (element, max) = ty.strip_prefix("List<")?.strip_suffix('>')?.split_once(',')?;
    if !matches!(element, "Text" | "Int" | "Bool") || max.starts_with('0') || !max.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let max = max.parse::<u8>().ok()?;
    (1..=64).contains(&max).then_some((element, max))
}

pub type RecordField = (String, bool, String);

pub fn record_key(name: &str) -> bool {
    let mut bytes = name.bytes();
    name.len() <= 64
        && bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !matches!(name, "__proto__" | "constructor" | "prototype")
}

/// Parse the canonical, bounded normalized descriptor, not arbitrary JSON schema.
pub fn record_type(ty: &str) -> Option<Vec<RecordField>> {
    fn parse(ty: &str, depth: u8) -> Option<Vec<RecordField>> {
        if depth > 2 || ty.len() > 16_384 {
            return None;
        }
        let body = ty.strip_prefix("Record<")?.strip_suffix('>')?;
        let fields: Vec<RecordField> = serde_json::from_str(body).ok()?;
        if fields.is_empty() || fields.len() > 8 || serde_json::to_string(&fields).ok()?.as_str() != body {
            return None;
        }
        if fields.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return None;
        }
        for (name, _, field_ty) in &fields {
            let base = field_ty.strip_suffix('?').unwrap_or(field_ty);
            if !record_key(name) {
                return None;
            }
            if matches!(base, "Text" | "Int" | "Bool") || list_type(base).is_some_and(|(_, max)| max <= 8) {
                continue;
            }
            parse(base, depth + 1)?;
        }
        Some(fields)
    }
    parse(ty, 1)
}

fn valid_primitive(ty: &str, item: &Value) -> bool {
    match ty {
        "Text" => item.as_str().is_some_and(|s| s.len() <= 4096 && !s.contains('\0')),
        "Int" => item.as_i64().is_some_and(|n| (-9_007_199_254_740_991..=9_007_199_254_740_991).contains(&n)),
        "Bool" => item.is_boolean(),
        _ => false,
    }
}

/// Exact signed i64 values are canonical decimal strings on every wire.
pub fn valid_int64(value: &Value) -> bool {
    value.as_str().is_some_and(|s| s.len() <= 20 && s.parse::<i64>().is_ok_and(|n| n.to_string() == s))
}

/// Approximate binary64 values are JSON numbers, never strings or nonfinite values.
pub fn valid_float(value: &Value) -> bool {
    value.as_f64().is_some_and(f64::is_finite)
}

/// Extension lists have an identical wire domain across Rust, JavaScript and Python.
/// They are not SQL values or database column types.
pub fn valid_list(ty: &str, value: &Value) -> bool {
    let Some((element, max)) = list_type(ty) else { return false };
    let Some(items) = value.as_array() else { return false };
    items.len() <= usize::from(max)
        && items.iter().all(|item| valid_primitive(element, item))
}

/// Records are worker values only, with optional keys distinct from nullable values.
pub fn valid_record(ty: &str, value: &Value) -> bool {
    let Some(fields) = record_type(ty) else { return false };
    let Some(object) = value.as_object() else { return false };
    object.keys().all(|key| fields.iter().any(|(name, _, _)| name == key))
        && fields.iter().all(|(name, optional, ty)| {
            let Some(item) = object.get(name) else { return *optional };
            let base = ty.strip_suffix('?').unwrap_or(ty);
            if item.is_null() {
                return ty.ends_with('?');
            }
            match base {
                _ if base.starts_with("List<") => valid_list(base, item),
                _ if base.starts_with("Record<") => valid_record(base, item),
                _ => valid_primitive(base, item),
            }
        })
}

/// Return None for non-extension scalar descriptors; caller retains its own
/// nullability, ID-wire rules and error reporting.
pub fn extension_value_validity(base: &str, value: &Value) -> Option<bool> {
    Some(match base {
        "Int64" => valid_int64(value),
        "Float" => valid_float(value),
        ty if ty.starts_with("List<") => valid_list(ty, value),
        ty if ty.starts_with("Record<") => valid_record(ty, value),
        _ => return None,
    })
}
