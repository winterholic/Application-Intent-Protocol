//! Opt-in content policy for managed file buckets (RT-05).
//!
//! `files::valid_media_type` only checks that a declared type is well formed. A bucket with a `FilePolicy` additionally refuses
//! bytes that are not what they claim to be: the declared type must be one the bucket allows, the content must really be of
//! that type (magic bytes and a structural end, so a payload appended to an image is a refusal), the file name must carry an
//! extension of that type and no executable-looking inner extension (`shell.php.png`), and a zip archive is checked without being
//! trusted: entry names, encryption, symlinks, entry count, nested archives, and the declared sizes are verified by actually
//! inflating each entry under a hard output cap, so a header that understates its size is a refusal, not a bomb.
//!
//! The policy is operator-owned configuration, applied at the single point where managed file bytes enter (client uploads and
//! job `ctx.files.put`). A bucket without a policy behaves as before. Nothing here scans for malware; see the module docs of
//! the service for what is and is not claimed.

use serde::Deserialize;

/// Why bytes were refused. The wire only says `WIRE.FILE_REJECTED`; the reason is for operators and tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejection {
    /// The declared media type is not one the bucket allows.
    TypeNotAllowed,
    /// The bytes are not of the declared type (wrong magic, malformed, or a payload after the structural end).
    ContentMismatch,
    /// The extension is missing, not one of the type's, or an inner extension looks executable.
    Extension,
    /// The name has a control or bidirectional character, a leading dot, or a trailing dot.
    Name,
    TooLarge,
    /// A zip entry name escapes the extraction directory or is otherwise unsafe.
    ArchivePath,
    ArchiveEncrypted,
    ArchiveSymlink,
    ArchiveUnsupported,
    ArchiveTooManyEntries,
    /// An entry's declared size, CRC or real expansion disagree, or the expansion exceeds a limit.
    ArchiveBomb,
    ArchiveNested,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TypeRule {
    pub media_type: String,
    /// Lowercase extensions without the dot.
    pub extensions: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct ArchiveLimits {
    pub max_entries: usize,
    /// Real, verified expansion across all entries.
    pub max_expanded_bytes: usize,
    /// Per entry, uncompressed over compressed.
    pub max_ratio: usize,
    pub allow_nested: bool,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self { max_entries: 100, max_expanded_bytes: 8 * 1024 * 1024, max_ratio: 100, allow_nested: false }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct FilePolicy {
    pub bucket: String,
    pub types: Vec<TypeRule>,
    pub max_bytes: Option<usize>,
    #[serde(default)]
    pub archive: ArchiveLimits,
}

pub const SUPPORTED_TYPES: [&str; 9] =
    ["image/png", "image/jpeg", "image/gif", "image/webp", "application/pdf", "application/zip", "text/plain", "text/csv", "application/json"];

/// Extensions that make a name dangerous wherever they appear in it, because servers and users act on any segment.
const EXECUTABLE_EXTENSIONS: [&str; 30] = [
    "exe", "dll", "bat", "cmd", "com", "sh", "php", "phtml", "jsp", "asp", "aspx", "js", "mjs", "html", "htm", "svg", "jar", "py", "rb", "pl", "ps1",
    "vbs", "scr", "msi", "so", "dylib", "wasm", "app", "lnk", "hta",
];

impl FilePolicy {
    /// Operator configuration errors are startup errors: a policy that can never accept or that names an undetectable type.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.bucket.is_empty() || self.types.is_empty() || self.types.len() > 16 {
            return Err("file policy needs a bucket and between 1 and 16 types");
        }
        let mut seen = std::collections::HashSet::new();
        for rule in &self.types {
            if !SUPPORTED_TYPES.contains(&rule.media_type.as_str()) || !seen.insert(rule.media_type.as_str()) {
                return Err("file policy types must be distinct and one of the detectable types");
            }
            if rule.extensions.is_empty()
                || rule.extensions.len() > 8
                || rule.extensions.iter().any(|ext| {
                    ext.is_empty()
                        || ext.len() > 10
                        || !ext.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                        || EXECUTABLE_EXTENSIONS.contains(&ext.as_str())
                })
            {
                return Err("file policy extensions must be 1 to 8 lowercase non-executable extensions per type");
            }
        }
        if self.max_bytes.is_some_and(|max| max == 0 || max > crate::files::MAX_FILE_BYTES) {
            return Err("file policy max_bytes must be between 1 and the managed file limit");
        }
        let archive = &self.archive;
        if archive.max_entries == 0
            || archive.max_entries > 1000
            || archive.max_expanded_bytes == 0
            || archive.max_expanded_bytes > 64 * 1024 * 1024
            || archive.max_ratio == 0
            || archive.max_ratio > 1000
        {
            return Err("file policy archive limits are out of range");
        }
        Ok(())
    }

    /// The decision for one upload. `Ok` means accepted; the declared type has been proven to describe the bytes.
    pub fn check(&self, name: &str, declared: &str, bytes: &[u8]) -> Result<(), Rejection> {
        if bytes.len() > self.max_bytes.unwrap_or(crate::files::MAX_FILE_BYTES) {
            return Err(Rejection::TooLarge);
        }
        let declared = declared.to_ascii_lowercase();
        let rule = self.types.iter().find(|rule| rule.media_type == declared).ok_or(Rejection::TypeNotAllowed)?;
        check_name(name, rule)?;
        if !content_matches(&rule.media_type, bytes) {
            return Err(Rejection::ContentMismatch);
        }
        if rule.media_type == "application/zip" {
            check_zip(bytes, &self.archive)?;
        }
        Ok(())
    }
}

fn check_name(name: &str, rule: &TypeRule) -> Result<(), Rejection> {
    let bidi = |c: char| matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}');
    if name.is_empty() || name.starts_with('.') || name.ends_with('.') || name.chars().any(|c| c.is_control() || bidi(c)) {
        return Err(Rejection::Name);
    }
    let mut parts = name.split('.').map(str::to_ascii_lowercase).collect::<Vec<_>>();
    let extension = if parts.len() > 1 { parts.pop() } else { None }.ok_or(Rejection::Extension)?;
    if !rule.extensions.contains(&extension) {
        return Err(Rejection::Extension);
    }
    // Inner segments: `report.php.png` is served as PHP by a server that picks its handler from any extension.
    if parts.iter().skip(1).any(|part| EXECUTABLE_EXTENSIONS.contains(&part.as_str())) {
        return Err(Rejection::Extension);
    }
    Ok(())
}

/// Whether `bytes` really are `media_type`, including a structural end so nothing rides along after the payload.
fn content_matches(media_type: &str, bytes: &[u8]) -> bool {
    match media_type {
        "image/png" => {
            bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a])
                && bytes.ends_with(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82])
        }
        "image/jpeg" => bytes.starts_with(&[0xff, 0xd8, 0xff]) && bytes.ends_with(&[0xff, 0xd9]),
        "image/gif" => (bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) && bytes.ends_with(&[0x3b]),
        "image/webp" => {
            bytes.len() >= 12
                && bytes.starts_with(b"RIFF")
                && &bytes[8..12] == b"WEBP"
                && u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize + 8 == bytes.len()
        }
        "application/pdf" => bytes.starts_with(b"%PDF-") && bytes[bytes.len().saturating_sub(1024)..].windows(5).any(|window| window == b"%%EOF"),
        "application/zip" => bytes.starts_with(b"PK\x03\x04"),
        "text/plain" | "text/csv" => is_text(bytes),
        "application/json" => is_text(bytes) && serde_json::from_slice::<serde_json::Value>(bytes).is_ok(),
        _ => false,
    }
}

fn is_text(bytes: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(bytes) else { return false };
    !bytes.is_empty() && text.chars().all(|c| !c.is_control() || matches!(c, '\t' | '\n' | '\r' | '\u{feff}'))
}

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?) as usize)
}
fn u32_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?) as usize)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in data {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn unsafe_entry_name(name: &str) -> bool {
    name.is_empty()
        || name.starts_with('/')
        || name.contains('\\')
        || name.contains('\0')
        || name.chars().any(char::is_control)
        || name.split('/').any(|part| part == "..")
        || name.as_bytes().get(1) == Some(&b':')
}

const ARCHIVE_EXTENSIONS: [&str; 12] = ["zip", "jar", "war", "gz", "tgz", "tar", "bz2", "xz", "7z", "rar", "apk", "docx"];

fn check_zip(bytes: &[u8], limits: &ArchiveLimits) -> Result<(), Rejection> {
    use Rejection::*;
    // The end-of-central-directory record is within the last 22 + 65535 bytes.
    let from = bytes.len().saturating_sub(22 + 65535);
    let eocd = (from..bytes.len().saturating_sub(21)).rev().find(|&i| bytes[i..].starts_with(b"PK\x05\x06")).ok_or(ArchiveUnsupported)?;
    let (disk, cd_disk, here, total) = (u16_at(bytes, eocd + 4), u16_at(bytes, eocd + 6), u16_at(bytes, eocd + 8), u16_at(bytes, eocd + 10));
    let (cd_size, cd_offset, comment) = (u32_at(bytes, eocd + 12), u32_at(bytes, eocd + 16), u16_at(bytes, eocd + 20));
    let (Some(disk), Some(cd_disk), Some(here), Some(total), Some(cd_size), Some(cd_offset), Some(comment)) =
        (disk, cd_disk, here, total, cd_size, cd_offset, comment)
    else {
        return Err(ArchiveUnsupported);
    };
    // Zip64, multi-disk, a comment that does not end the file, and a directory outside the file are not archives we vet.
    if disk != 0
        || cd_disk != 0
        || here != total
        || total == 0xffff
        || cd_size == 0xffff_ffff
        || cd_offset == 0xffff_ffff
        || eocd + 22 + comment != bytes.len()
    {
        return Err(ArchiveUnsupported);
    }
    if total > limits.max_entries {
        return Err(ArchiveTooManyEntries);
    }
    if cd_offset.checked_add(cd_size).is_none_or(|end| end > eocd) {
        return Err(ArchiveUnsupported);
    }
    let mut cursor = cd_offset;
    let mut expanded_total = 0usize;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..total {
        if bytes.get(cursor..cursor + 4) != Some(b"PK\x01\x02") {
            return Err(ArchiveUnsupported);
        }
        let (made_by, flags, method) = (
            u16_at(bytes, cursor + 4).ok_or(ArchiveUnsupported)?,
            u16_at(bytes, cursor + 8).ok_or(ArchiveUnsupported)?,
            u16_at(bytes, cursor + 10).ok_or(ArchiveUnsupported)?,
        );
        let (crc, compressed, uncompressed) = (
            u32_at(bytes, cursor + 16).ok_or(ArchiveUnsupported)?,
            u32_at(bytes, cursor + 20).ok_or(ArchiveUnsupported)?,
            u32_at(bytes, cursor + 24).ok_or(ArchiveUnsupported)?,
        );
        let (name_len, extra_len, comment_len) = (
            u16_at(bytes, cursor + 28).ok_or(ArchiveUnsupported)?,
            u16_at(bytes, cursor + 30).ok_or(ArchiveUnsupported)?,
            u16_at(bytes, cursor + 32).ok_or(ArchiveUnsupported)?,
        );
        let (external, local) = (u32_at(bytes, cursor + 38).ok_or(ArchiveUnsupported)?, u32_at(bytes, cursor + 42).ok_or(ArchiveUnsupported)?);
        let name = bytes.get(cursor + 46..cursor + 46 + name_len).ok_or(ArchiveUnsupported)?;
        cursor = cursor + 46 + name_len + extra_len + comment_len;
        if cursor > eocd {
            return Err(ArchiveUnsupported);
        }
        let name = std::str::from_utf8(name).map_err(|_| ArchivePath)?;
        if unsafe_entry_name(name) || !seen.insert(name.to_owned()) {
            return Err(ArchivePath);
        }
        if flags & 1 == 1 {
            return Err(ArchiveEncrypted);
        }
        // Unix mode in the high half of the external attributes when made by Unix (3): a symlink would be materialised on extraction.
        if made_by >> 8 == 3 && (external >> 16) & 0o170000 == 0o120000 {
            return Err(ArchiveSymlink);
        }
        if compressed == 0xffff_ffff || uncompressed == 0xffff_ffff || local == 0xffff_ffff {
            return Err(ArchiveUnsupported);
        }
        let is_directory = name.ends_with('/');
        if !limits.allow_nested && !is_directory {
            let extension = name.rsplit('.').next().map(str::to_ascii_lowercase).unwrap_or_default();
            if name.contains('.') && ARCHIVE_EXTENSIONS.contains(&extension.as_str()) {
                return Err(ArchiveNested);
            }
        }
        // Local header: same name, and the data it points at lies inside the file before the central directory.
        if bytes.get(local..local + 4) != Some(b"PK\x03\x04") {
            return Err(ArchiveUnsupported);
        }
        let (local_name, local_extra) = (u16_at(bytes, local + 26).ok_or(ArchiveUnsupported)?, u16_at(bytes, local + 28).ok_or(ArchiveUnsupported)?);
        if bytes.get(local + 30..local + 30 + local_name) != Some(name.as_bytes()) {
            return Err(ArchiveUnsupported);
        }
        let start = local + 30 + local_name + local_extra;
        let data = bytes
            .get(start..start.checked_add(compressed).ok_or(ArchiveUnsupported)?)
            .filter(|_| start + compressed <= cd_offset)
            .ok_or(ArchiveUnsupported)?;
        if is_directory {
            if uncompressed != 0 {
                return Err(ArchiveBomb);
            }
            continue;
        }
        if uncompressed > limits.max_expanded_bytes || uncompressed > compressed.max(1).saturating_mul(limits.max_ratio) {
            return Err(ArchiveBomb);
        }
        // Verify, never trust: inflate under a cap one byte above the declared size.
        let real = match method {
            0 if compressed == uncompressed => data.to_vec(),
            8 => miniz_oxide::inflate::decompress_to_vec_with_limit(data, uncompressed.saturating_add(1)).map_err(|_| ArchiveBomb)?,
            _ => return Err(ArchiveUnsupported),
        };
        if real.len() != uncompressed || crc32(&real) != crc as u32 {
            return Err(ArchiveBomb);
        }
        expanded_total = expanded_total.saturating_add(real.len());
        if expanded_total > limits.max_expanded_bytes {
            return Err(ArchiveBomb);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
