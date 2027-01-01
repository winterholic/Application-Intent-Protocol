//! Pure contract metadata derived from normalized definition facts.
//! The read/write execution engines and generated clients consume this
//! single owner. SQL parameter binding, row decoding, runtime validation
//! and I/O deliberately remain in their execution adapters.
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum IdWire {
    #[default]
    Legacy,
    SafeNumber,
    DecimalString,
}

impl IdWire {
    pub fn label(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::SafeNumber => "safe-number-v13",
            Self::DecimalString => "decimal-string-v13",
        }
    }
}

pub const MAX_SAFE_ID: i64 = 9_007_199_254_740_991;

/// Private typed-storage candidate. Existing DTO scalar support and the
/// ordinary generic scalar allowlist are not widened by default.
pub fn prospective_storage_scalar(ty: &str) -> bool {
    cfg!(feature = "prospective-storage-scalars") && matches!(ty.strip_suffix('?').unwrap_or(ty), "Int64" | "Float")
}

/// Recognize the explicit persisted-field marker regardless of feature
/// activation so adapters and migration can refuse candidate facts.
pub fn has_prospective_storage(facts: &serde_json::Value) -> bool {
    facts["resources"].as_object().into_iter().flatten().any(|(_, resource)| {
        resource["fields"].as_object().into_iter().flatten().any(|(_, field)| {
            field["storageScalar"] == true || field["ty"].as_str().is_some_and(|ty| matches!(ty.trim_end_matches('?'), "Int64" | "Float"))
        })
    })
}

pub fn scalar_supported(ty: &str) -> bool {
    let ty = ty.trim_end_matches('?');
    matches!(ty, "Bool" | "Int" | "Text" | "Email" | "Url" | "Time" | "Date" | "Json")
        || decimal_type(ty).is_some()
        || ty.strip_prefix("Enum<").is_some_and(|s| s.ends_with('>'))
}

/// Canonical normalized-facts Decimal descriptor; shared by DDL and migration.
pub fn decimal_type(ty: &str) -> Option<(u8, u8)> {
    let inner = ty.strip_prefix("Decimal<")?.strip_suffix('>')?;
    let (precision, scale) = inner.split_once(',')?;
    let canonical_uint = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) && (s == "0" || !s.starts_with('0'));
    if !canonical_uint(precision) || !canonical_uint(scale) {
        return None;
    }
    let (precision, scale) = (precision.parse::<u8>().ok()?, scale.parse::<u8>().ok()?);
    ((1..=38).contains(&precision) && scale <= precision).then_some((precision, scale))
}

/// facts 타입 문자열에서 참조 대상 resource를 꺼낸다. `Ref<Club>?` → Club
pub fn reference_target(ty: &str) -> Option<&str> {
    let t = ty.trim_end_matches('?');
    t.strip_prefix("Ref<").or_else(|| t.strip_prefix("Id<")).and_then(|x| x.strip_suffix('>'))
}

pub fn identity_kind(facts: &Value, resource: &str) -> &'static str {
    if facts["resources"][resource]["idKind"] == "uuid" {
        "uuid"
    } else {
        "bigint"
    }
}
pub fn reference_identity_kind(facts: &Value, ty: &str) -> &'static str {
    reference_target(ty).map_or("bigint", |r| identity_kind(facts, r))
}

/// Exact normalized-facts source assignment used by ordinary compose. Do not
/// replace this with TS/Python primitive equality: e.g. Time and Url are both
/// strings but are not interchangeable. Ref and Id retain their exact facts
/// types; a nullable source cannot be assigned to a non-null target.
pub fn compose_source_assignable(source: &str, target: &str) -> bool {
    source.trim_end_matches('?') == target.trim_end_matches('?') && (!source.ends_with('?') || target.ends_with('?'))
}

/// 서버가 정하는 묶음·조합 크기 상한. 실행기(`spike-v3-write`)가 강제하고 생성 계약이 같은 값을 싣는다.
pub mod write_limits {
    /// 묶음 하나가 담을 수 있는 연산 수. 커밋 시점 검사와 잠금이 연산 수만큼 늘기 때문이다.
    pub const BUNDLE_MAX_OPS: usize = 20;
    /// 묶음·조합 하나가 건드릴 수 있는 대상 행 수. 한 트랜잭션이 잠그는 행을 묶는다.
    pub const BUNDLE_MAX_ROWS: usize = 1000;
    /// 조합 하나가 담을 수 있는 단계 수.
    pub const COMPOSE_MAX_STEPS: usize = 10;
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn compose_source_assignability_is_exact_old_decision() {
        let types = [
            "Text",
            "Email",
            "Url",
            "Time",
            "Date",
            "Int",
            "Bool",
            "Decimal<8,2>",
            "Decimal<10,2>",
            "Enum<State>",
            "Ref<Book>",
            "Id<Book>",
            "Ref<Shelf>",
            "Json",
            "List<Int,3>",
            "Other",
        ];
        let variants = types.into_iter().flat_map(|base| [base.to_owned(), format!("{base}?")]).collect::<Vec<_>>();
        for source in &variants {
            for target in &variants {
                let old_refusal = source.trim_end_matches('?') != target.trim_end_matches('?') || (source.ends_with('?') && !target.ends_with('?'));
                assert_eq!(compose_source_assignable(source, target), !old_refusal, "{source} -> {target}");
            }
        }
    }

    #[test]
    fn shared_metadata_preserves_existing_identity_and_wire_labels() {
        let facts = json!({"resources":{"Book":{"idKind":"uuid"},"Shelf":{"idKind":"bigint"}}});
        assert_eq!(IdWire::default(), IdWire::Legacy);
        assert_eq!(IdWire::Legacy.label(), "legacy");
        assert_eq!(IdWire::SafeNumber.label(), "safe-number-v13");
        assert_eq!(IdWire::DecimalString.label(), "decimal-string-v13");
        assert_eq!(MAX_SAFE_ID, 9_007_199_254_740_991);
        assert_eq!(reference_target("Ref<Book>?"), Some("Book"));
        assert_eq!(reference_target("Id<Shelf>"), Some("Shelf"));
        assert_eq!(reference_target("Text"), None);
        assert_eq!(identity_kind(&facts, "Book"), "uuid");
        assert_eq!(identity_kind(&facts, "Shelf"), "bigint");
        assert_eq!(reference_identity_kind(&facts, "Ref<Book>?"), "uuid");
        assert_eq!(reference_identity_kind(&facts, "Id<Shelf>"), "bigint");
        assert_eq!(reference_identity_kind(&facts, "Ref<Unknown>"), "bigint");
        assert_eq!(reference_identity_kind(&facts, "Text"), "bigint");
    }

    #[test]
    fn static_scalar_descriptors_and_contract_limits_are_unchanged() {
        for supported in ["Bool", "Int?", "Text", "Email", "Url", "Time", "Date", "Json", "Enum<State>", "Decimal<5,2>?"] {
            assert!(scalar_supported(supported), "{supported}");
        }
        for unsupported in ["Id<Book>", "Money", "Decimal<01,0>", "Decimal<1,2>", "Decimal<39,0>"] {
            assert!(!scalar_supported(unsupported), "{unsupported}");
        }
        assert_eq!(decimal_type("Decimal<5,2>"), Some((5, 2)));
        assert_eq!(decimal_type("Decimal<38,38>"), Some((38, 38)));
        assert_eq!(decimal_type("Decimal<5,02>"), None);
        assert_eq!(decimal_type("Decimal<0,0>"), None);
        assert_eq!(write_limits::BUNDLE_MAX_OPS, 20);
        assert_eq!(write_limits::BUNDLE_MAX_ROWS, 1000);
        assert_eq!(write_limits::COMPOSE_MAX_STEPS, 10);
    }
}
