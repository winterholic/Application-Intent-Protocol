//! Exact pure identity rules for the strict managed relational stores.
//! These are storage shape checks, not authentication or authorization.
//! Keep distinct infrastructure/deployment policies separate.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerStorage {
    PostgresText,
    MysqlVarchar255,
}

pub fn valid_managed_schema(value: &str) -> bool {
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
