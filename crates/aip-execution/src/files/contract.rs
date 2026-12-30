//! Shared managed-file metadata shape. Adapters retain their own error mapping,
//! SQL, replay comparison, expiry representation and owner visibility checks.
use super::{MAX_FILE_BYTES, valid_media_type};

pub fn valid_component(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value != "."
        && value != ".."
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn valid_object_key(value: &str) -> bool {
    value.len() <= 100 && !value.chars().any(char::is_control)
}

/// Common metadata checks for a new file or a persisted row. This does not
/// validate content bytes themselves or make a quarantine/expiry decision.
pub fn valid_metadata(bucket: &str, name: &str, media_type: &str, bytes: usize) -> bool {
    valid_component(bucket) && valid_component(name) && valid_media_type(media_type) && bytes <= MAX_FILE_BYTES
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_previous_file_metadata_component_and_object_key_contracts() {
        let old_component = |value: &str| {
            !value.is_empty()
                && value.len() <= 128
                && value != "."
                && value != ".."
                && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        let pg_old_key = |value: &str| !(value.len() > 100 || value.chars().any(char::is_control));
        let mysql_old_key = |value: &str| !(value.len() > 100 || !value.is_ascii() || value.chars().any(char::is_control));
        let mut inputs =
            ["", ".", "..", "...", "a.b", "a-b", "a_b", "file ", "a/b", "a\\b", "한", "é", "\0", "\n", "\u{007f}"].map(str::to_owned).to_vec();
        for c in ["a", "한", "é", ".", "_", " ", "\u{0085}"] {
            for count in [1, 2, 33, 34, 50, 51, 99, 100, 101, 127, 128, 129] {
                inputs.push(c.repeat(count));
            }
        }
        for value in &inputs {
            assert_eq!(valid_component(value), old_component(value));
            assert_eq!(valid_object_key(value), pg_old_key(value));
            assert_eq!(valid_object_key(value) && value.is_ascii(), mysql_old_key(value));
        }
        for bucket in &inputs {
            for file in ["file", "", ".", "nested/path", "é"] {
                for media in ["text/plain", "application/octet-stream", "text/", "text/plain; charset=utf-8"] {
                    for size in [0, 1, MAX_FILE_BYTES, MAX_FILE_BYTES + 1] {
                        let old = old_component(bucket) && old_component(file) && valid_media_type(media) && size <= MAX_FILE_BYTES;
                        assert_eq!(valid_metadata(bucket, file, media, size), old);
                    }
                }
            }
        }
    }
}
