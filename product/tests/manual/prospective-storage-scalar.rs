// Private DATA-01 design prototype, intentionally NOT imported by the product.
// This models type-token discrimination and scalar value rules only. It does
// not parse an AIP app, accept a new declaration, produce facts/SQL or claim
// adapter support. Existing parser and all product contracts remain unchanged.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StoredScalar {
    Int64,
    Float,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TypeSpelling<'a> {
    LegacyBare(&'a str),
    LegacyResourceIdentity(&'a str),
    ProspectiveStorage(StoredScalar),
    UnknownMember,
}

// Called after the existing lexer has read a base identifier and an optional
// dot-member identifier. Keep the old X.Id path FIRST, even for Scalar.Id.
fn classify<'a>(base: &'a str, member: Option<&str>) -> TypeSpelling<'a> {
    match (base, member) {
        (_, None) => TypeSpelling::LegacyBare(base),
        (_, Some("Id")) => TypeSpelling::LegacyResourceIdentity(base),
        ("Scalar", Some("Int64")) => TypeSpelling::ProspectiveStorage(StoredScalar::Int64),
        ("Scalar", Some("Float")) => TypeSpelling::ProspectiveStorage(StoredScalar::Float),
        _ => TypeSpelling::UnknownMember,
    }
}

// This mirrors the existing operation DTO canonical signed-i64 spelling.
// In eventual product code the existing DTO validator should be shared, not
// a second independent implementation. Do not accept a JSON number here.
fn canonical_int64(raw: &str) -> Option<i64> {
    if raw.len() > 20 {
        return None;
    }
    let n = raw.parse::<i64>().ok()?;
    (n.to_string() == raw).then_some(n)
}

// Only prospective finite numeric payload after JSON-number type validation.
// This is a design option for signed zero, not a change to the current DTO
// representation. A JSON string, null or Bool must be handled by the caller
// using the existing scalar/nullable contract. Neither infinity nor NaN is
// silently normalized to null or any finite value.
fn finite_float_normalized(value: f64) -> Option<f64> {
    value.is_finite().then_some(if value == 0.0 { 0.0 } else { value })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_bare_resource_and_enum_names_stay_legacy() {
        for name in ["Int64", "Float", "Scalar", "Text", "Id", "Uuid", "Meter"] {
            assert_eq!(classify(name, None), TypeSpelling::LegacyBare(name));
            assert_eq!(classify(name, Some("Id")), TypeSpelling::LegacyResourceIdentity(name));
        }
    }

    #[test]
    fn namespace_is_explicit_and_case_sensitive() {
        assert_eq!(classify("Scalar", Some("Int64")), TypeSpelling::ProspectiveStorage(StoredScalar::Int64));
        assert_eq!(classify("Scalar", Some("Float")), TypeSpelling::ProspectiveStorage(StoredScalar::Float));
        for (prefix, member) in [
            ("Sensor", "Int64"),
            ("Int64", "Float"),
            ("scalar", "Int64"),
            ("Scalar", "int64"),
            ("Scalar", "float"),
            ("Scalar", "Text"),
            ("Scalar", "Record"),
            ("Scalar", "List"),
        ] {
            assert_eq!(classify(prefix, Some(member)), TypeSpelling::UnknownMember);
        }
    }

    #[test]
    fn canonical_int64_preserves_signed_extrema_beyond_js_safe_integer() {
        for value in [i64::MIN, -9_007_199_254_740_993, -1, 0, 1, 9_007_199_254_740_993, i64::MAX] {
            assert_eq!(canonical_int64(&value.to_string()), Some(value));
        }
    }

    #[test]
    fn noncanonical_and_overflow_int64_never_admitted() {
        for invalid in [
            "",
            " ",
            "-0",
            "+0",
            "+1",
            "00",
            "012",
            "-01",
            "1.0",
            "1e2",
            " 1",
            "1 ",
            "−1",
            "١",
            "NaN",
            "Infinity",
            "9223372036854775808",
            "-9223372036854775809",
            "1000000000000000000000000000000000000",
        ] {
            assert_eq!(canonical_int64(invalid), None, "{invalid:?}");
        }
    }

    #[test]
    fn finite_binary64_retains_extrema_and_subnormals() {
        for value in [-f64::MAX, -0.125, -f64::from_bits(1), f64::from_bits(1), 0.125, f64::MIN_POSITIVE, f64::MAX] {
            assert_eq!(finite_float_normalized(value).unwrap().to_bits(), value.to_bits());
        }
    }

    #[test]
    fn prospective_signed_zero_option_is_explicit_and_nonfinite_refused() {
        assert_eq!(finite_float_normalized(-0.0).unwrap().to_bits(), 0.0f64.to_bits());
        assert_eq!(finite_float_normalized(0.0).unwrap().to_bits(), 0.0f64.to_bits());
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, f64::from_bits(0xfff8000000000001)] {
            assert_eq!(finite_float_normalized(value), None);
        }
    }
}
