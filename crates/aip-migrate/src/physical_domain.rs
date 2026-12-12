//! Physical capacity checks for explicit AIP scalar bounds on adopted schemas.
//! Unbounded legacy declarations retain their existing adapter compatibility.
use serde_json::Value;

pub(crate) fn declared_bounds(field: &Value) -> Option<(i64, i64)> {
    let range = field["range"].as_array()?;
    if range.len() != 2 {
        return None;
    }
    Some((range[0].as_i64()?, range[1].as_i64()?))
}

pub(crate) fn integer_problem(field: &Value, bits: u32, unsigned: bool) -> Option<String> {
    let (lo, hi) = declared_bounds(field)?;
    let (min, max) = if unsigned {
        (0, (1_i128 << bits) - 1)
    } else {
        (-(1_i128 << (bits - 1)), (1_i128 << (bits - 1)) - 1)
    };
    (i128::from(lo) < min || i128::from(hi) > max).then(|| {
        format!("declared Int range {lo}..{hi} exceeds physical range {min}..{max}")
    })
}

pub(crate) fn text_problem(field: &Value, max_chars: u64) -> Option<String> {
    let (_, hi) = declared_bounds(field)?;
    (hi >= 0 && hi as u64 > max_chars).then(|| {
        format!("declared text maximum {hi} exceeds physical character capacity {max_chars}")
    })
}

pub(crate) fn pg_character_capacity(ty: &str) -> Option<u64> {
    ty.strip_prefix("character varying(")
        .or_else(|| ty.strip_prefix("character("))?
        .strip_suffix(')')?
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signed_and_unsigned_physical_ranges_are_exact() {
        for (bits, unsigned, lo, hi, fits) in [
            (16, false, -32768, 32767, true),
            (16, false, -32769, 32767, false),
            (16, false, 0, 32768, false),
            (16, true, 0, 65535, true),
            (16, true, -1, 65535, false),
            (24, true, 0, 16777216, false),
            (32, false, -2147483648, 2147483647, true),
            (32, true, 0, 4294967295, true),
            (32, true, 0, 4294967296, false),
            (64, false, i64::MIN, i64::MAX, true),
        ] {
            assert_eq!(integer_problem(&json!({"range":[lo,hi]}), bits, unsigned).is_none(), fits);
        }
        assert!(integer_problem(&json!({}), 16, false).is_none());
    }

    #[test]
    fn text_capacity_uses_character_count_not_bytes() {
        assert_eq!(pg_character_capacity("character varying(40)"), Some(40));
        assert_eq!(pg_character_capacity("character(10)"), Some(10));
        assert_eq!(pg_character_capacity("character varying"), None);
        assert_eq!(pg_character_capacity("text"), None);
        assert!(text_problem(&json!({"range":[1,40]}),40).is_none());
        assert!(text_problem(&json!({"range":[1,41]}),40).is_some());
        assert!(text_problem(&json!({}),40).is_none());
    }
}
