//! Pure durable-event contract shared by PostgreSQL and MySQL adapters.
//! SQL, transaction boundaries, digest storage and owner representation stay
//! adapter-owned. Preserve the historical backend owner byte-limit asymmetry.
use super::Error;

pub const MAX_SCAN_LIMIT: i64 = 1000;
pub const MAX_PAYLOAD_BYTES: usize = 64 * 1024;
pub const MAX_SCAN_BYTES: i64 = 1024 * 1024;
const MAX_RETAINED_EVENTS: i64 = 1000;
pub const DEFAULT_LEDGER_WINDOW: i64 = 10_000;
const LEDGER_PRUNE_INTERVAL: i64 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerStorage {
    PostgresText,
    MysqlVarchar255,
}

pub fn valid_schema(value: &str) -> bool {
    value.len() <= 63
        && value.starts_with("aip_")
        && value.as_bytes().get(4).is_some_and(u8::is_ascii_lowercase)
        && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

pub fn valid_owner(value: &str, storage: OwnerStorage) -> bool {
    let max = match storage {
        OwnerStorage::PostgresText => 512,
        OwnerStorage::MysqlVarchar255 => 255,
    };
    !value.is_empty() && value.len() <= max && !value.chars().any(char::is_control)
}

pub fn valid_name(value: &str) -> bool {
    !value.is_empty() && value.len() <= 128 && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn valid_key(value: &str) -> bool {
    !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control)
}

pub fn parse_cursor(value: &str) -> Result<i64, Error> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(Error::InvalidEvent);
    }
    value.parse::<i64>().map_err(|_| Error::InvalidEvent)
}

/// Same retained payload window in both stores.
pub fn retained_from(cursor: i64) -> i64 {
    cursor.saturating_sub(MAX_RETAINED_EVENTS - 1).max(1)
}

/// Idempotency keys outlive payloads; prune only at the existing interval.
pub fn ledger_prune_floor(cursor: i64, retained_from: i64, ledger_window: i64) -> Option<i64> {
    (cursor % LEDGER_PRUNE_INTERVAL == 0).then(|| retained_from.saturating_sub(ledger_window))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_previous_adapter_validation_and_owner_limits() {
        let pg_schema = |value: &str| {
            value.len() <= 63
                && value.starts_with("aip_")
                && value.as_bytes().get(4).is_some_and(u8::is_ascii_lowercase)
                && value.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        let mysql_schema = |value: &str| {
            let bytes = value.as_bytes();
            !(bytes.len() > 63
                || !bytes.starts_with(b"aip_")
                || !bytes.get(4).is_some_and(u8::is_ascii_lowercase)
                || !bytes[5..].iter().all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'_'))
        };
        let previous_name = |value: &str| {
            !value.is_empty() && value.len() <= 128 && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        let previous_key = |value: &str| !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control);
        let previous_owner = |value: &str, bound| !value.is_empty() && value.len() <= bound && !value.chars().any(char::is_control);
        let previous_cursor = |value: &str| {
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(Error::InvalidEvent);
            }
            value.parse::<i64>().map_err(|_| Error::InvalidEvent)
        };
        let mut values = [
            "",
            "aip_",
            "aip_a",
            "aip_0",
            "aip_A",
            "aip_é",
            "aip_a_b9",
            "bad stream",
            ".",
            "..",
            "owner ",
            "0",
            "000",
            "-1",
            "+1",
            "١",
            "9223372036854775807",
            "9223372036854775808",
            "한글",
            "x\0",
            "x\n",
            "x\u{0085}",
        ]
        .map(str::to_owned)
        .to_vec();
        for ch in ['a', '한', 'é', '0', '_', ' ', '\u{007f}'] {
            for n in [1, 2, 58, 59, 60, 127, 128, 129, 254, 255, 256, 257, 511, 512, 513] {
                let plain = ch.to_string().repeat(n);
                values.push(format!("aip_{plain}"));
                values.push(plain);
            }
        }
        for value in &values {
            assert_eq!(valid_schema(value), pg_schema(value), "PG schema: {value:?}");
            assert_eq!(valid_schema(value), mysql_schema(value), "MySQL schema: {value:?}");
            assert_eq!(valid_name(value), previous_name(value));
            assert_eq!(valid_key(value), previous_key(value));
            assert_eq!(valid_owner(value, OwnerStorage::PostgresText), previous_owner(value, 512));
            assert_eq!(valid_owner(value, OwnerStorage::MysqlVarchar255), previous_owner(value, 255));
            assert_eq!(parse_cursor(value), previous_cursor(value));
        }
        assert!(valid_owner(&"a".repeat(512), OwnerStorage::PostgresText));
        assert!(!valid_owner(&"a".repeat(256), OwnerStorage::MysqlVarchar255));
    }

    #[test]
    fn exact_previous_retention_and_ledger_window_arithmetic() {
        let old_retained = |cursor: i64| cursor.saturating_sub(1000 - 1).max(1);
        let old_prune = |cursor: i64, retained_from: i64, window: i64| {
            if cursor % 100 == 0 { Some(retained_from.saturating_sub(window)) } else { None }
        };
        for cursor in (-1001..=10001).chain([i64::MIN, i64::MAX - 1, i64::MAX]) {
            assert_eq!(retained_from(cursor), old_retained(cursor));
            for window in [0, 1, 99, 100, 1000, 10_000, i64::MAX] {
                assert_eq!(ledger_prune_floor(cursor, retained_from(cursor), window), old_prune(cursor, old_retained(cursor), window));
            }
        }
        assert_eq!(MAX_SCAN_LIMIT, 1000);
        assert_eq!(MAX_PAYLOAD_BYTES, 64 * 1024);
        assert_eq!(MAX_SCAN_BYTES, 1024 * 1024);
        assert_eq!(DEFAULT_LEDGER_WINDOW, 10_000);
    }
}
