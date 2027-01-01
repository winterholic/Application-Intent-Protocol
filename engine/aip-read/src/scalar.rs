use crate::plan::Reject;
use chrono::{DateTime, Datelike, NaiveDate, Timelike, Utc};
use serde_json::Value;
pub use spike_v1_fixture::sema::valid_email;
use spike_v1_fixture::sema::{valid_date, valid_decimal};

pub use spike_v1_fixture::contract_metadata::{decimal_type, scalar_supported as supported};

fn bad(ty: &str) -> Reject {
    Reject { code: "WIRE.BAD_VALUE", msg: format!("`{ty}` 타입에 맞지 않는 값") }
}

fn time_binding(s: &str) -> Result<String, Reject> {
    let fail = || bad("Time");
    let b = s.as_bytes();
    if b.len() < 20
        || b.len() > 35
        || !b.is_ascii()
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b't')
        || b[13] != b':'
        || b[16] != b':'
    {
        return Err(fail());
    }
    if ![&b[0..4], &b[5..7], &b[8..10], &b[11..13], &b[14..16], &b[17..19]].iter().all(|part| part.iter().all(u8::is_ascii_digit))
        || &b[0..4] == b"0000"
    {
        return Err(fail());
    }
    let end = if matches!(b[b.len() - 1], b'Z' | b'z') {
        b.len() - 1
    } else {
        if b.len() < 25 {
            return Err(fail());
        }
        let tail = &b[b.len() - 6..];
        if !matches!(tail[0], b'+' | b'-') || tail[3] != b':' || ![&tail[1..3], &tail[4..6]].iter().all(|part| part.iter().all(u8::is_ascii_digit)) {
            return Err(fail());
        }
        b.len() - 6
    };
    let fraction = &s[19..end];
    if !fraction.is_empty() && (fraction.len() < 2 || !fraction.starts_with('.') || !fraction.as_bytes()[1..].iter().all(u8::is_ascii_digit)) {
        return Err(fail());
    }
    let parsed = DateTime::parse_from_rfc3339(s).map_err(|_| fail())?;
    let utc = parsed.with_timezone(&Utc);
    // Chrono truncates long fractions; PG rounds them. Preserve the caller's fraction for the DB cast.
    // PG uses 1 BC for astronomical year 0 and accepts year 10000 without Chrono's leading '+'.
    let year = utc.year();
    let (year, era) = if year <= 0 { (1 - year, " BC") } else { (year, "") };
    let second = utc.second() + u32::from(utc.nanosecond() >= 1_000_000_000);
    Ok(format!("{year:04}-{:02}-{:02}T{:02}:{:02}:{second:02}{fraction}+00:00{era}", utc.month(), utc.day(), utc.hour(), utc.minute()))
}

/// A PostgreSQL keyset cursor may echo the exact UTC representation of an
/// existing stored Time read on either recognized boundary year. The ordinary
/// Time input parser remains unchanged: these are not write/filter values.
pub(crate) fn valid_time_cursor_echo(value: &str) -> bool {
    let (year, rest) = if let Some(rest) = value.strip_prefix("10000-").and_then(|s| s.strip_suffix("+00:00")) {
        (10000, rest)
    } else if let Some(rest) = value.strip_prefix("0001-").and_then(|s| s.strip_suffix("+00:00 BC")) {
        (0, rest)
    } else {
        return false;
    };
    let b = rest.as_bytes();
    if !(14..=21).contains(&b.len()) || !b.is_ascii() || b[2] != b'-' || b[5] != b'T' || b[8] != b':' || b[11] != b':' {
        return false;
    }
    if ![&b[..2], &b[3..5], &b[6..8], &b[9..11], &b[12..14]].iter().all(|part| part.iter().all(u8::is_ascii_digit)) {
        return false;
    }
    let fraction = &b[14..];
    if !fraction.is_empty() && (fraction.len() < 2 || fraction[0] != b'.' || !fraction[1..].iter().all(u8::is_ascii_digit)) {
        return false;
    }
    let part = |start| rest[start..start + 2].parse::<u32>().ok();
    let (Some(month), Some(day), Some(hour), Some(minute), Some(second)) = (part(0), part(3), part(6), part(9), part(12)) else {
        return false;
    };
    // The astronomical year zero is 1 BC. Both boundary years are leap years;
    // PostgreSQL's canonical stored Time output never has a leap second.
    NaiveDate::from_ymd_opt(year, month, day).and_then(|date| date.and_hms_opt(hour, minute, second)).is_some()
}

pub fn validate_range(field: &Value, value: &Value, code: &'static str) -> Result<(), Reject> {
    if field[2].is_null() || value.is_null() {
        return Ok(());
    }
    let bounds = field[2].as_array().filter(|bounds| bounds.len() == 2);
    let bounds = bounds.and_then(|bounds| Some((bounds[0].as_i64()?, bounds[1].as_i64()?)));
    let measured = match value {
        Value::String(text) => i64::try_from(text.chars().count()).ok(),
        Value::Number(number) => number.as_i64(),
        _ => None,
    };
    if !matches!((bounds, measured), (Some((lo, hi)), Some(measured)) if lo <= measured && measured <= hi) {
        // The field name and the declared range come from the definition, never from the value the caller sent.
        let name = field[0].as_str().filter(|name| !name.is_empty());
        let what = if value.is_string() { "길이" } else { "값" };
        let msg = match (name, bounds) {
            (Some(name), Some((lo, hi))) => format!("필드 `{name}`: 선언한 값 범위 초과({what} {lo}..{hi})"),
            (Some(name), None) => format!("필드 `{name}`: 선언한 값 범위 초과"),
            (None, _) => "선언한 값 범위 초과".to_string(),
        };
        return Err(Reject { code, msg });
    }
    Ok(())
}

/// Exact signed i64 values are canonical decimal strings on every wire.
pub fn valid_int64(value: &Value) -> bool {
    value.as_str().is_some_and(|s| s.len() <= 20 && s.parse::<i64>().is_ok_and(|n| n.to_string() == s))
}

/// Approximate binary64 values are JSON numbers, never strings or nonfinite values.
pub fn valid_float(value: &Value) -> bool {
    value.as_f64().is_some_and(f64::is_finite)
}

/// The private stored-field path is separate from the existing scalar
/// parameter parser: feature-on must not widen old DTO/operation consumers.
/// Call only after the compiler-owned persisted-field marker is checked.
pub fn parse_prospective_storage(ty: &str, value: &Value) -> Result<(String, &'static str), Reject> {
    let base = ty.trim_end_matches('?');
    if !spike_v1_fixture::contract_metadata::prospective_storage_scalar(ty) {
        return Err(bad(base));
    }
    match (base, value) {
        ("Int64", Value::String(s)) if valid_int64(value) => Ok((s.clone(), "bigint")),
        ("Float", Value::Number(n)) if valid_float(value) => {
            // The private candidate delegates accepted finite binary64 to
            // PostgreSQL. No public signed-zero normalization is ratified.
            Ok((n.as_f64().ok_or_else(|| bad(base))?.to_string(), "double precision"))
        }
        _ => Err(bad(base)),
    }
}

/// Extension lists have an identical wire domain across Rust, JavaScript and Python.
/// They are not SQL values or database column types.
pub fn valid_list(ty: &str, value: &Value) -> bool {
    let Some((element, max)) = spike_v1_fixture::sema::list_type(ty) else { return false };
    let Some(items) = value.as_array() else { return false };
    items.len() <= usize::from(max)
        && items.iter().all(|item| match element {
            "Text" => item.as_str().is_some_and(|s| s.len() <= 4096 && !s.contains('\0')),
            "Int" => item.as_i64().is_some_and(|n| (-9_007_199_254_740_991..=9_007_199_254_740_991).contains(&n)),
            "Bool" => item.is_boolean(),
            _ => false,
        })
}

/// Records are worker values only, with optional keys distinct from nullable values.
pub fn valid_record(ty: &str, value: &Value) -> bool {
    let Some(fields) = spike_v1_fixture::sema::record_type(ty) else { return false };
    let Some(object) = value.as_object() else { return false };
    object.keys().all(|key| fields.iter().any(|(name, _, _)| name == key))
        && fields.iter().all(|(name, optional, ty)| {
            let Some(item) = object.get(name) else { return *optional };
            let base = ty.strip_suffix('?').unwrap_or(ty);
            if item.is_null() {
                return ty.ends_with('?');
            }
            match base {
                "Text" => item.as_str().is_some_and(|s| s.len() <= 4096 && !s.contains('\0')),
                "Int" => item.as_i64().is_some_and(|n| (-9_007_199_254_740_991..=9_007_199_254_740_991).contains(&n)),
                "Bool" => item.is_boolean(),
                _ if base.starts_with("List<") => valid_list(base, item),
                _ if base.starts_with("Record<") => valid_record(base, item),
                _ => false,
            }
        })
}

/// Equality filters require an explicit value. Other scalar domains already
/// reject missing values through their historical type validation; Json is
/// the exception because JSON null is a valid value, not an absent key.
#[doc(hidden)]
pub fn require_equality_filter_value(field: &str, ty: &str, present: bool) -> Result<(), Reject> {
    if !present && ty.trim_end_matches('?') == "Json" {
        return Err(Reject { code: "WIRE.BAD_VALUE", msg: format!("필드 `{field}`: eq 값 필요") });
    }
    Ok(())
}

pub fn parse(facts: &Value, ty: &str, value: &Value) -> Result<(String, &'static str), Reject> {
    let base = ty.trim_end_matches('?');
    if let Some((precision, scale)) = decimal_type(base) {
        return match value {
            Value::String(s) if valid_decimal(s, precision, scale) => Ok((s.clone(), "numeric")),
            _ => Err(bad(base)),
        };
    }
    match (base, value) {
        ("Bool", Value::Bool(b)) => Ok((b.to_string(), "boolean")),
        ("Int", Value::Number(n)) if n.is_i64() => Ok((n.to_string(), "bigint")),
        ("Text" | "Url", Value::String(s)) if !s.contains('\0') => Ok((s.clone(), "text")),
        ("Email", Value::String(s)) if valid_email(s) => Ok((s.clone(), "text")),
        ("Time", Value::String(s)) => time_binding(s).map(|s| (s, "timestamptz")),
        ("Date", Value::String(s)) if valid_date(s) => Ok((s.clone(), "date")),
        ("Json", value) => Ok((value.to_string(), "jsonb")),
        (ty, Value::String(s)) if ty.starts_with("Enum<") => {
            let name = ty.strip_prefix("Enum<").and_then(|s| s.strip_suffix('>')).ok_or_else(|| bad(base))?;
            if facts["enums"][name].as_array().is_some_and(|members| members.iter().any(|member| member.as_str() == Some(s))) {
                Ok((s.clone(), "text"))
            } else {
                Err(bad(base))
            }
        }
        _ => Err(bad(base)),
    }
}

#[cfg(test)]
mod scalar_domain_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn normalized_decimal_descriptor_has_one_canonical_domain() {
        for (ty, expected) in [
            ("Decimal<1,0>", Some((1, 0))),
            ("Decimal<38,38>", Some((38, 38))),
            ("Decimal<5,2>", Some((5, 2))),
            ("Decimal<0,0>", None),
            ("Decimal<39,0>", None),
            ("Decimal<5,6>", None),
            ("Decimal<05,2>", None),
            ("Decimal<5,02>", None),
            ("Decimal<+5,2>", None),
            ("Decimal<5,2,1>", None),
            ("Decimal<5,2>?", None),
            ("Decimal<5, 2>", None),
        ] {
            assert_eq!(decimal_type(ty), expected, "{ty}");
        }
    }

    #[test]
    fn compiler_and_runtime_share_scalar_literal_domains() {
        let facts = json!({"enums":{}});
        for (value, valid) in [("2000-02-29", true), ("1900-02-29", false), ("0000-01-01", false), ("9999-12-31", true)] {
            assert_eq!(valid_date(value), valid);
            assert_eq!(parse(&facts, "Date", &json!(value)).is_ok(), valid);
        }
        for (value, valid) in [("0.01", true), ("-999.99", true), ("1000.00", false), ("0.001", false), ("01.00", false)] {
            assert_eq!(valid_decimal(value, 5, 2), valid);
            assert_eq!(parse(&facts, "Decimal<5,2>", &json!(value)).is_ok(), valid);
        }
        for (value, valid) in [("a@b.test", true), ("a@b@@test", false), ("a@b.test ", false)] {
            assert_eq!(valid_email(value), valid);
            assert_eq!(parse(&facts, "Email", &json!(value)).is_ok(), valid);
        }
        assert!(!valid_decimal("0", 1, 2));
    }
}

#[cfg(test)]
mod json_input_tests {
    use super::{parse, supported};
    use serde_json::json;

    #[test]
    fn json_scalar_accepts_arrays_objects_and_primitive_values() {
        let facts = json!({"enums":{}});
        for value in [json!([]), json!({"a":[1,2.5,null]}), json!("text"), json!(7), json!(true)] {
            let (encoded, cast) = parse(&facts, "Json", &value).expect("Json input");
            assert_eq!(serde_json::from_str::<serde_json::Value>(&encoded).unwrap(), value);
            assert_eq!(cast, "jsonb");
        }
        assert!(supported("Json"));
    }
}

#[cfg(test)]
mod time_cursor_echo_tests {
    use super::{parse, valid_time_cursor_echo};
    use serde_json::json;

    #[test]
    fn exact_recognized_utc_cursor_output_is_not_generic_time_input() {
        let facts = json!({});
        for value in [
            "10000-01-01T01:30:00+00:00",
            "10000-01-01T01:30:00.654321+00:00",
            "10000-02-29T23:59:59.1+00:00",
            "0001-12-31T22:30:00.123456+00:00 BC",
            "0001-02-29T00:00:00+00:00 BC",
        ] {
            assert!(valid_time_cursor_echo(value), "{value}");
            assert!(parse(&facts, "Time", &json!(value)).is_err(), "{value}");
        }
        for value in [
            "10001-01-01T00:00:00+00:00",
            "0000-12-31T00:00:00+00:00",
            "+10000-01-01T00:00:00+00:00",
            "10000-02-30T00:00:00+00:00",
            "0001-02-30T00:00:00+00:00 BC",
            "10000-13-01T00:00:00+00:00",
            "10000-01-01T24:00:00+00:00",
            "10000-01-01T00:60:00+00:00",
            "0001-12-31T22:30:60+00:00 BC",
            "10000-01-01T00:00:00.1234567+00:00",
            "0001-12-31T00:00:00.+00:00 BC",
            "10000-01-01t00:00:00+00:00",
            "10000-01-01T00:00:00Z",
            "0001-12-31T00:00:00-00:00 BC",
            "10000-01-01T00:00:00+01:00",
            "10000-01-01T00:00:00+00:00 BC",
            "0001-12-31T00:00:00+00:00 bc",
            "0001-12-31T00:00:00+00:00 BC ",
            "0001-12-31T00:00:00+00:00",
            "10000-01-01T00:00:00.한+00:00",
        ] {
            assert!(!valid_time_cursor_echo(value), "{value}");
        }
        assert!(parse(&facts, "Time", &json!("2026-12-31T23:30:00-02:00")).is_ok());
    }
}
