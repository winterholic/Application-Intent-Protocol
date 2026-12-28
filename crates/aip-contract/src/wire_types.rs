//! Pure normalized-definition wire descriptors shared by runtime planning and SDK generation.
//! No database, executor, async runtime or service dependency belongs here.
/// facts 타입 문자열에서 참조 대상 resource를 꺼낸다. `Ref<Club>?` → Club
pub fn ref_target(ty: &str) -> Option<&str> {
    let t = ty.trim_end_matches('?');
    t.strip_prefix("Ref<").or_else(|| t.strip_prefix("Id<")).and_then(|x| x.strip_suffix('>'))
}

pub mod id_wire {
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

    pub fn id_kind(facts: &Value, resource: &str) -> &'static str {
        if facts["resources"][resource]["idKind"] == "uuid" { "uuid" } else { "bigint" }
    }
    pub fn id_cast(facts: &Value, ty: &str) -> &'static str {
        super::ref_target(ty).map_or("bigint", |r| id_kind(facts, r))
    }
}

pub mod scalar {
    pub fn supported(ty: &str) -> bool {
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
}

/// 서버가 정하는 묶음·조합 크기 상한. 실행기(`aip-write`)가 강제하고 생성 계약이 같은 값을 싣는다.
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
    use super::{id_wire::*, scalar::*, write_limits::*};
    use serde_json::json;

    #[test]
    fn stable_wire_descriptors() {
        assert_eq!(IdWire::default().label(), "legacy");
        assert_eq!(IdWire::SafeNumber.label(), "safe-number-v13");
        assert_eq!(IdWire::DecimalString.label(), "decimal-string-v13");
        assert_eq!(MAX_SAFE_ID, 9_007_199_254_740_991);
        let facts = json!({"resources":{"Item":{"idKind":"uuid"},"Counter":{}}});
        assert_eq!(id_cast(&facts, "Id<Item>"), "uuid");
        assert_eq!(id_cast(&facts, "Ref<Item>?"), "uuid");
        assert_eq!(id_cast(&facts, "Id<Counter>"), "bigint");
        assert_eq!(id_cast(&facts, "Text"), "bigint");
        assert_eq!(decimal_type("Decimal<38,10>"), Some((38, 10)));
        assert_eq!(decimal_type("Decimal<39,0>"), None);
        assert_eq!(decimal_type("Decimal<2,3>"), None);
        assert_eq!(decimal_type("Decimal<02,0>"), None);
        assert!(supported("Enum<State>?"));
        assert!(supported("Int?"));
        assert!(!supported("Id<Item>"));
        assert_eq!((BUNDLE_MAX_OPS, BUNDLE_MAX_ROWS, COMPOSE_MAX_STEPS), (20, 1000, 10));
    }
}
