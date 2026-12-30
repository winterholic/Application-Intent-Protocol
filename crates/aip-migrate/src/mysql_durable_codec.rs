//! Shared value decoding and clock expression for MySQL durable row adapters.
//!
//! The adapters own row/error semantics; these helpers own only identical database representations.
//! SQL NULL is not a missing/unreadable column. JSON bytes and general text decoding intentionally differ.
use mysql_async::Value as MyValue;
use serde_json::Value;

/// MariaDB/InnoDB can reject a current locking read against an older snapshot.
/// This is neither a duplicate-key mismatch nor evidence of a committed mutation.
/// Do not retry a statement inside the same caller-owned transaction.
pub(crate) fn snapshot_conflict(error: &mysql_async::Error) -> bool {
    matches!(error, mysql_async::Error::Server(server) if server.code == 1020)
}

pub(crate) fn text(value: Option<&MyValue>) -> Option<String> {
    match value? {
        MyValue::Bytes(bytes) => String::from_utf8(bytes.clone()).ok(),
        MyValue::Int(n) => Some(n.to_string()),
        MyValue::UInt(n) => Some(n.to_string()),
        _ => None,
    }
}

pub(crate) fn int(value: Option<&MyValue>) -> Option<i64> {
    match value? {
        MyValue::Int(n) => Some(*n),
        MyValue::UInt(n) => i64::try_from(*n).ok(),
        MyValue::Bytes(bytes) => std::str::from_utf8(bytes).ok()?.parse().ok(),
        _ => None,
    }
}

pub(crate) fn optional_text(value: Option<&MyValue>) -> Result<Option<String>, ()> {
    match value {
        Some(MyValue::NULL) => Ok(None),
        Some(MyValue::Bytes(bytes)) => String::from_utf8(bytes.clone()).map(Some).map_err(|_| ()),
        _ => Err(()),
    }
}

pub(crate) fn json_bytes(value: Option<&MyValue>) -> Result<Value, ()> {
    match value {
        Some(MyValue::Bytes(bytes)) => serde_json::from_slice(bytes).map_err(|_| ()),
        _ => Err(()),
    }
}

pub(crate) fn optional_json_bytes(value: Option<&MyValue>) -> Result<Option<Value>, ()> {
    match value {
        Some(MyValue::NULL) => Ok(None),
        _ => json_bytes(value).map(Some),
    }
}

/// SQL expression for "now + n milliseconds" on the database clock.
pub(crate) fn after(ms: &str) -> String {
    format!("DATE_ADD(UTC_TIMESTAMP(6), INTERVAL ({ms}) * 1000 MICROSECOND)")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn common_columns_preserve_null_missing_malformed_and_numeric_boundaries() {
        assert_eq!(text(None), None);
        assert_eq!(text(Some(&MyValue::NULL)), None);
        assert_eq!(text(Some(&MyValue::Bytes(vec![255]))), None);
        assert_eq!(text(Some(&MyValue::Bytes("한".as_bytes().to_vec()))), Some("한".into()));
        assert_eq!(text(Some(&MyValue::Int(i64::MIN))), Some(i64::MIN.to_string()));
        assert_eq!(text(Some(&MyValue::UInt(u64::MAX))), Some(u64::MAX.to_string()));
        assert_eq!(int(Some(&MyValue::UInt(i64::MAX as u64))), Some(i64::MAX));
        assert_eq!(int(Some(&MyValue::UInt(i64::MAX as u64 + 1))), None);
        assert_eq!(int(Some(&MyValue::Bytes(i64::MIN.to_string().into_bytes()))), Some(i64::MIN));
        assert_eq!(int(Some(&MyValue::Bytes(b" 1".to_vec()))), None);
        assert_eq!(int(Some(&MyValue::Bytes(b"+1".to_vec()))), Some(1));
        for value in [MyValue::Float(1.0), MyValue::Double(1.0), MyValue::Date(2026, 12, 30, 0, 0, 0, 0), MyValue::Time(false, 0, 0, 0, 0, 0)] {
            assert_eq!(text(Some(&value)), None);
            assert_eq!(int(Some(&value)), None);
            assert_eq!(optional_text(Some(&value)), Err(()));
            assert_eq!(json_bytes(Some(&value)), Err(()));
        }
        assert_eq!(optional_text(None), Err(()));
        assert_eq!(optional_text(Some(&MyValue::NULL)), Ok(None));
        assert_eq!(optional_text(Some(&MyValue::Int(1))), Err(()));
        assert_eq!(optional_text(Some(&MyValue::Bytes(vec![255]))), Err(()));
        assert_eq!(optional_text(Some(&MyValue::Bytes(vec![]))), Ok(Some(String::new())));
    }

    #[test]
    fn json_bytes_never_conflates_sql_null_json_null_and_missing() {
        assert_eq!(json_bytes(None), Err(()));
        assert_eq!(json_bytes(Some(&MyValue::NULL)), Err(()));
        assert_eq!(json_bytes(Some(&MyValue::Int(1))), Err(()));
        assert_eq!(json_bytes(Some(&MyValue::UInt(1))), Err(()));
        assert_eq!(json_bytes(Some(&MyValue::Bytes(b"1".to_vec()))), Ok(json!(1)));
        assert_eq!(json_bytes(Some(&MyValue::Bytes(b"null".to_vec()))), Ok(Value::Null));
        assert_eq!(json_bytes(Some(&MyValue::Bytes(b"{".to_vec()))), Err(()));
        assert_eq!(json_bytes(Some(&MyValue::Bytes(vec![255]))), Err(()));
        assert_eq!(optional_json_bytes(None), Err(()));
        assert_eq!(optional_json_bytes(Some(&MyValue::NULL)), Ok(None));
        assert_eq!(optional_json_bytes(Some(&MyValue::Bytes(b"null".to_vec()))), Ok(Some(Value::Null)));
        assert_eq!(optional_json_bytes(Some(&MyValue::Bytes(b"[]".to_vec()))), Ok(Some(json!([]))));
    }

    #[test]
    fn database_clock_expression_preserves_bound_argument_and_inline_expression() {
        for ms in ["?", "1", "0", "j.retry_backoff_ms", "LEAST(?,j.max_ms)"] {
            assert_eq!(after(ms), format!("DATE_ADD(UTC_TIMESTAMP(6), INTERVAL ({ms}) * 1000 MICROSECOND)"));
        }
    }
}
