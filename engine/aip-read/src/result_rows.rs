//! Shared relational read result boundary. SQL NULL is different from a JSON
//! null document; neither adapter may panic or truncate on a malformed cell.
use crate::plan::{Plan, Reject, MAX_OUTPUT_BYTES};
use crate::sqlgen::Dialect;
use serde_json::Value;

pub fn invalid_cell() -> Reject {
    Reject { code: "WIRE.INTERNAL", msg: "결과 열 누락 또는 형식 오류".into() }
}

pub struct Decoder<'a> {
    plan: &'a Plan,
    dialect: Dialect,
    bytes: usize,
}

impl<'a> Decoder<'a> {
    pub fn new(plan: &'a Plan, dialect: Dialect) -> Self {
        Self { plan, dialect, bytes: 0 }
    }

    pub fn decode(&mut self, text: Option<&str>) -> Result<Value, Reject> {
        let value = match text {
            Some(text) => {
                self.bytes = self.bytes.saturating_add(text.len());
                if self.bytes > MAX_OUTPUT_BYTES {
                    return Err(Reject { code: "WIRE.OUTPUT_TOO_LARGE", msg: format!("응답이 {MAX_OUTPUT_BYTES} bytes 상한을 넘음") });
                }
                serde_json::from_str(text).map_err(|_| Reject { code: "WIRE.INTERNAL", msg: "결과 JSON 해석 실패".into() })?
            }
            None if self.plan.null_is_denied => return Err(Reject { code: "WIRE.ACCESS_DENIED", msg: "집계 접근 권한 없음".into() }),
            None => Value::Null,
        };
        match self.dialect {
            Dialect::Postgres => Ok(value),
            Dialect::MySql => crate::mysql_rows::normalize(value, &self.plan.output_type),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn plan(output_type: Value, null_is_denied: bool) -> Plan {
        Plan { sql: String::new(), params: vec![], deadline_ms: 2000, output_type, cost: 1, null_is_denied, deps: vec![] }
    }

    #[test]
    fn aggregate_denial_is_not_a_json_null_document() {
        for dialect in [Dialect::Postgres, Dialect::MySql] {
            let p = plan(json!({"value":{"ty":"Int","nullable":true}}), true);
            let mut decoder = Decoder::new(&p, dialect);
            assert_eq!(decoder.decode(None).unwrap_err().code, "WIRE.ACCESS_DENIED");
            assert_eq!(decoder.decode(Some("null")).unwrap(), Value::Null);
            assert_eq!(decoder.decode(Some("42")).unwrap(), json!(42));
        }
    }

    #[test]
    fn malformed_cells_are_refused_without_echoing_data() {
        let p = plan(json!({"value":{"ty":"Json","nullable":false}}), false);
        for dialect in [Dialect::Postgres, Dialect::MySql] {
            for cell in ["PRIVATE_MARKER", "{\"secret\":\"PRIVATE_MARKER\"", "[1,2,]"] {
                let error = Decoder::new(&p, dialect).decode(Some(cell)).unwrap_err();
                assert_eq!(error.code, "WIRE.INTERNAL");
                assert!(!error.msg.contains("PRIVATE_MARKER"));
            }
        }
    }

    #[test]
    fn exact_byte_budget_is_shared_across_cells() {
        let p = plan(json!({"value":{"ty":"Text","nullable":false}}), false);
        let half = format!("\"{}\"", "a".repeat(MAX_OUTPUT_BYTES / 2 - 2));
        for dialect in [Dialect::Postgres, Dialect::MySql] {
            let mut decoder = Decoder::new(&p, dialect);
            assert!(decoder.decode(Some(&half)).is_ok());
            assert!(decoder.decode(Some(&half)).is_ok());
            assert_eq!(decoder.decode(Some("\"\"")).unwrap_err().code, "WIRE.OUTPUT_TOO_LARGE");
        }
    }

    #[test]
    fn nested_relationship_and_aggregate_result_shapes_match() {
        let p = plan(
            json!({"rows":{
                "parent":{"object":{"active":{"ty":"Bool","nullable":false}},"nullable":true},
                "children":{"array":{"count":{"ty":"Int","nullable":false},"price":{"ty":"Decimal<5,2>","nullable":true}},"nullable":false}
            }}),
            false,
        );
        let pg = Decoder::new(&p, Dialect::Postgres)
            .decode(Some(r#"{"parent":{"active":true},"children":[{"count":3,"price":"1.20"},{"count":0,"price":null}]}"#))
            .unwrap();
        let my = Decoder::new(&p, Dialect::MySql)
            .decode(Some(r#"{"parent":{"active":1},"children":[{"count":3,"price":"1.20"},{"count":0,"price":null}]}"#))
            .unwrap();
        assert_eq!(pg, my);
        let p = plan(json!({"value":{"ty":"Int","nullable":false}}), false);
        assert!(Decoder::new(&p, Dialect::MySql).decode(Some("\"9223372036854775808\"")).is_err());
    }
}
