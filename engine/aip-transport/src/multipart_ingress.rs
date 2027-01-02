//! Bounded browser FormData ingress into the existing managed-file request.
//! No file storage, path construction, authentication, or provider calls.
use aip_execution::files::contract::{valid_component, valid_metadata};
use base64::{Engine as _, engine::general_purpose::STANDARD as B64};
use serde_json::{Value, json};

const BAD: &str = "WIRE.BAD_REQUEST";
const VALUE: &str = "WIRE.BAD_VALUE";
const LARGE: &str = "WIRE.PAYLOAD_TOO_LARGE";
const MAX_BOUNDARY: usize = 70;
const MAX_PART_HEADERS: usize = 2048;

pub(crate) fn is_multipart(media: &str) -> bool {
    media.split(';').next().is_some_and(|head| head.trim().eq_ignore_ascii_case("multipart/form-data"))
}

fn unquote(value: &str) -> Option<&str> {
    value.strip_prefix('"').and_then(|v| v.strip_suffix('"')).filter(|v| !v.contains(['"', '\\']))
}

fn boundary(media: &str) -> Result<&str, &'static str> {
    if !is_multipart(media) {
        return Err(BAD);
    }
    let mut segments = media.split(';');
    segments.next();
    let (key, value) = segments.next().and_then(|v| v.trim().split_once('=')).ok_or(BAD)?;
    let value = value.trim();
    if !key.trim().eq_ignore_ascii_case("boundary") || segments.next().is_some() {
        return Err(BAD);
    }
    // The browser FormData boundary subset. Quoted and bare forms are
    // accepted; never interpret control bytes, spaces or escape sequences.
    let value = if value.starts_with('"') { unquote(value).ok_or(BAD)? } else { value };
    if value.is_empty() || value.len() > MAX_BOUNDARY || !value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err(BAD);
    }
    Ok(value)
}

#[derive(Debug)]
enum Part {
    Bucket,
    File { name: String, media: String },
}
fn part_headers(bytes: &[u8]) -> Result<Part, &'static str> {
    if bytes.len() > MAX_PART_HEADERS || !bytes.is_ascii() {
        return Err(BAD);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| BAD)?;
    let mut disposition = None;
    let mut media = None;
    for line in text.split("\r\n") {
        let (key, value) = line.split_once(':').ok_or(BAD)?;
        let value = value.trim_matches([' ', '\t']);
        if key.is_empty() || key.bytes().any(|b| !b.is_ascii_alphabetic() && b != b'-') || value.bytes().any(|b| b.is_ascii_control()) {
            return Err(BAD);
        }
        if key.eq_ignore_ascii_case("content-disposition") && disposition.is_none() {
            disposition = Some(value);
        } else if key.eq_ignore_ascii_case("content-type") && media.is_none() {
            media = Some(value);
        } else {
            return Err(BAD);
        }
    }
    let mut pieces = disposition.ok_or(BAD)?.split(';');
    if !pieces.next().is_some_and(|v| v.trim().eq_ignore_ascii_case("form-data")) {
        return Err(BAD);
    }
    let (mut name, mut file) = (None, None);
    for piece in pieces {
        let (key, value) = piece.trim().split_once('=').ok_or(BAD)?;
        let value = unquote(value.trim()).ok_or(BAD)?;
        if key.trim().eq_ignore_ascii_case("name") && name.is_none() {
            name = Some(value);
        } else if key.trim().eq_ignore_ascii_case("filename") && file.is_none() {
            file = Some(value);
        } else {
            return Err(BAD);
        }
    }
    match (name, file, media) {
        (Some("bucket"), None, None) => Ok(Part::Bucket),
        (Some("bucket"), None, Some(t)) if t.eq_ignore_ascii_case("text/plain") => Ok(Part::Bucket),
        (Some("file"), Some(name), Some(media)) => {
            if !valid_component(name)
                || !aip_execution::files::valid_media_type(media)
                || media.split_once('/').is_some_and(|(kind, _)| kind.eq_ignore_ascii_case("multipart"))
            {
                return Err(VALUE);
            }
            Ok(Part::File { name: name.to_owned(), media: media.to_owned() })
        }
        _ => Err(BAD),
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|part| part == needle)
}

/// Delimiter candidates must have a real MIME boundary suffix. A byte
/// sequence resembling the boundary inside the file is otherwise left
/// untouched. Preamble, epilogue and nested multipart are unsupported.
fn delimiter(body: &[u8], marker: &[u8]) -> Option<(usize, usize, bool)> {
    let mut at = 0usize;
    while let Some(i) = find(&body[at..], marker) {
        let start = at + i;
        let end = start + marker.len();
        let tail = &body[end..];
        if tail.starts_with(b"\r\n") {
            return Some((start, end + 2, false));
        }
        if tail == b"--" || tail == b"--\r\n" {
            return Some((start, body.len(), true));
        }
        // A closing marker followed by epilogue is not a valid input. It
        // cannot be treated as file data with a second apparent terminator.
        if tail.starts_with(b"--\r\n") {
            return None;
        }
        at = start + 1;
    }
    None
}

pub(crate) fn parse(media: &str, body: &[u8]) -> Result<Value, &'static str> {
    if body.len() > crate::MAX_BODY {
        return Err(LARGE);
    }
    let boundary = boundary(media)?;
    let opening = format!("--{boundary}\r\n");
    let marker = format!("\r\n--{boundary}");
    let mut rest = body.strip_prefix(opening.as_bytes()).ok_or(BAD)?;
    let mut bucket = None;
    let mut file = None;
    for part in 0..2 {
        let sep = find(&rest[..rest.len().min(MAX_PART_HEADERS + 4)], b"\r\n\r\n").ok_or(BAD)?;
        let kind = part_headers(&rest[..sep])?;
        rest = &rest[sep + 4..];
        let (end, next, closed) = delimiter(rest, marker.as_bytes()).ok_or(BAD)?;
        let payload = &rest[..end];
        match kind {
            Part::Bucket if bucket.is_none() => {
                let value = std::str::from_utf8(payload).map_err(|_| VALUE)?;
                if !valid_component(value) {
                    return Err(VALUE);
                }
                bucket = Some(value);
            }
            Part::File { name, media } if file.is_none() => {
                if payload.len() > crate::MAX_MANAGED_UPLOAD_BYTES {
                    return Err(LARGE);
                }
                file = Some((name, media, payload));
            }
            _ => return Err(BAD),
        }
        if closed != (part == 1) {
            return Err(BAD);
        }
        rest = &rest[next..];
    }
    if !rest.is_empty() {
        return Err(BAD);
    }
    let bucket = bucket.ok_or(BAD)?;
    let (name, media, bytes) = file.ok_or(BAD)?;
    if !valid_metadata(bucket, &name, &media, bytes.len()) {
        return Err(VALUE);
    }
    let request = json!({"bucket":bucket,"name":name,"mediaType":media,"base64":B64.encode(bytes)});
    // No larger equivalent JSON request than the existing canonical endpoint.
    if serde_json::to_vec(&request).map_err(|_| BAD)?.len() > crate::MAX_BODY {
        return Err(LARGE);
    }
    Ok(request)
}

#[cfg(test)]
mod tests {
    use super::*;
    const MEDIA: &str = "multipart/form-data; boundary=Bound_123";
    fn body(bucket: &str, name: &str, media: &str, file: &[u8]) -> Vec<u8> {
        let mut out=format!("--Bound_123\r\nContent-Disposition: form-data; name=\"bucket\"\r\n\r\n{bucket}\r\n--Bound_123\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: {media}\r\n\r\n").into_bytes();
        out.extend(file);
        out.extend(b"\r\n--Bound_123--\r\n");
        out
    }
    #[test]
    fn binary_and_boundary_like_data_preserved_exactly() {
        let bytes = b"\x00\xff\x80\r\n--Bound_123X\r\n\r\n";
        let form = body("notes", "demo.bin", "application/octet-stream", bytes);
        let expected = json!({"bucket":"notes","name":"demo.bin","mediaType":"application/octet-stream","base64":B64.encode(bytes)});
        assert_eq!(parse(MEDIA, &form), Ok(expected.clone()));
        assert_eq!(parse("Multipart/Form-Data; Boundary=\"Bound_123\"", &form), Ok(expected));
        assert_eq!(parse(MEDIA, &body("notes", "empty.bin", "application/octet-stream", &[])).unwrap()["base64"], "");
        let reverse=b"--Bound_123\r\nContent-Disposition: form-data; name=\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\nabc\r\n--Bound_123\r\nContent-Disposition: form-data; name=\"bucket\"\r\n\r\nnotes\r\n--Bound_123--";
        assert_eq!(parse(MEDIA, reverse).unwrap()["base64"], "YWJj");
    }
    #[test]
    fn rejects_malformed_metadata_ambiguous_parts_and_excess_bytes() {
        let valid = body("notes", "a.txt", "text/plain", b"abc");
        for media in [
            "multipart/form-data",
            "multipart/form-data; boundary=Bound_123; boundary=other",
            "multipart/form-data; boundary=bad space",
            "multipart/form-data; boundary=\"\"",
            "multipart/form-data; boundary=wrong",
        ] {
            assert_eq!(parse(media, &valid), Err(BAD));
        }
        for name in ["../a.txt", "a/b.txt", "a\\b.txt", "..", "a%2fb.txt", "a\"\r\nX: y"] {
            assert!(parse(MEDIA, &body("notes", name, "text/plain", b"abc")).is_err());
        }
        assert_eq!(parse(MEDIA, &body("../notes", "a.txt", "text/plain", b"x")), Err(VALUE));
        assert_eq!(parse(MEDIA, &body("notes", "a.txt", "text/plain; charset=utf-8", b"x")), Err(VALUE));
        assert_eq!(parse(MEDIA, &body("notes", "a.txt", "Multipart/mixed", b"nested")), Err(VALUE));
        let text = String::from_utf8(valid.clone()).unwrap();
        for changed in [
            text.replace("name=\"file\"", "name=\"bucket\""),
            text.replace("name=\"bucket\"", "name=\"unknown\""),
            text.replace("filename=\"a.txt\"", "filename=\"a.txt\"; filename=\"b.txt\""),
            text.replace("Content-Type: text/plain", "Content-Type: text/plain\r\nContent-Type: image/png"),
            text.replace("Content-Type: text/plain", "Content-Transfer-Encoding: base64"),
            text.replace("--Bound_123--\r\n", "--Bound_123--\r\nepilogue"),
            text.replace("--Bound_123--\r\n", "--Bound_123\r\n"),
            text.replace("\r\n", "\n"),
        ] {
            assert!(parse(MEDIA, changed.as_bytes()).is_err(), "{changed:?}");
        }
        assert_eq!(parse(MEDIA, &body("notes", "a.txt", "text/plain", &vec![b'a'; crate::MAX_MANAGED_UPLOAD_BYTES + 1])), Err(LARGE));
        assert!(parse(MEDIA, &body("notes", "a.txt", "text/plain", &vec![b'a'; crate::MAX_MANAGED_UPLOAD_BYTES])).is_ok());
        assert_eq!(parse(MEDIA, &vec![0; crate::MAX_BODY + 1]), Err(LARGE));
    }
}
