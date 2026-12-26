use super::*;

fn policy(types: &[(&str, &[&str])]) -> FilePolicy {
    FilePolicy {
        bucket: "uploads".into(),
        types: types
            .iter()
            .map(|(media, ext)| TypeRule { media_type: (*media).into(), extensions: ext.iter().map(|e| (*e).into()).collect() })
            .collect(),
        max_bytes: None,
        archive: ArchiveLimits::default(),
    }
}

fn png() -> Vec<u8> {
    let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
    bytes.extend_from_slice(b"\0\0\0\rIHDR\0\0\0\x01\0\0\0\x01\x08\x06\0\0\0\x1f\x15\xc4\x89");
    bytes.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82]);
    bytes
}
fn jpeg() -> Vec<u8> {
    let mut bytes = vec![0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0];
    bytes.extend_from_slice(&[0xff, 0xd9]);
    bytes
}

struct Entry<'a> {
    name: &'a str,
    data: &'a [u8],
    deflate: bool,
    declared: Option<u32>,
    flags: u16,
    made_by: u16,
    external: u32,
    crc: Option<u32>,
}
fn entry<'a>(name: &'a str, data: &'a [u8]) -> Entry<'a> {
    Entry { name, data, deflate: true, declared: None, flags: 0, made_by: 20, external: 0, crc: None }
}

fn zip(entries: &[Entry]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for e in entries {
        let body = if e.deflate { miniz_oxide::deflate::compress_to_vec(e.data, 6) } else { e.data.to_vec() };
        let crc = e.crc.unwrap_or_else(|| crc32(e.data));
        let uncompressed = e.declared.unwrap_or(e.data.len() as u32);
        let offset = out.len() as u32;
        let method: u16 = if e.deflate { 8 } else { 0 };
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&[20, 0]);
        out.extend_from_slice(&e.flags.to_le_bytes());
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&uncompressed.to_le_bytes());
        out.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(e.name.as_bytes());
        out.extend_from_slice(&body);
        central.extend_from_slice(b"PK\x01\x02");
        central.extend_from_slice(&e.made_by.to_le_bytes());
        central.extend_from_slice(&[20, 0]);
        central.extend_from_slice(&e.flags.to_le_bytes());
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&[0, 0, 0, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(body.len() as u32).to_le_bytes());
        central.extend_from_slice(&uncompressed.to_le_bytes());
        central.extend_from_slice(&(e.name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 0]);
        central.extend_from_slice(&e.external.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(e.name.as_bytes());
    }
    let cd_offset = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

fn archive_policy() -> FilePolicy {
    policy(&[("application/zip", &["zip"])])
}

#[test]
fn a_declared_type_must_be_allowed_and_must_describe_the_bytes() {
    let images = policy(&[("image/png", &["png"]), ("image/jpeg", &["jpg", "jpeg"])]);
    assert_eq!(images.check("a.png", "image/png", &png()), Ok(()));
    assert_eq!(images.check("A.PNG", "IMAGE/PNG", &png()), Ok(()), "case-insensitive type and extension");
    assert_eq!(images.check("a.jpg", "image/jpeg", &jpeg()), Ok(()));
    assert_eq!(images.check("a.png", "image/gif", &png()), Err(Rejection::TypeNotAllowed));
    assert_eq!(images.check("a.jpg", "image/jpeg", &png()), Err(Rejection::ContentMismatch), "png bytes declared as jpeg");
    assert_eq!(images.check("a.png", "image/png", b"<html><script>alert(1)</script></html>"), Err(Rejection::ContentMismatch));
    assert_eq!(images.check("a.png", "image/png", b""), Err(Rejection::ContentMismatch));
}

#[test]
fn a_payload_after_the_structural_end_is_a_refusal_not_a_polyglot() {
    let images = policy(&[("image/png", &["png"]), ("image/jpeg", &["jpg"]), ("image/gif", &["gif"]), ("image/webp", &["webp"])]);
    let mut appended = png();
    appended.extend_from_slice(b"<?php system($_GET['c']); ?>");
    assert_eq!(images.check("a.png", "image/png", &appended), Err(Rejection::ContentMismatch));
    let mut with_zip = jpeg();
    with_zip.extend_from_slice(&zip(&[entry("x.txt", b"x")]));
    assert_eq!(images.check("a.jpg", "image/jpeg", &with_zip), Err(Rejection::ContentMismatch), "jpeg with a zip appended");
    let mut gif = b"GIF89a\x01\0\x01\0".to_vec();
    gif.push(0x3b);
    assert_eq!(images.check("a.gif", "image/gif", &gif), Ok(()));
    gif.extend_from_slice(b"tail");
    assert_eq!(images.check("a.gif", "image/gif", &gif), Err(Rejection::ContentMismatch));
    let mut webp = b"RIFF\0\0\0\0WEBPVP8 ".to_vec();
    let size = (webp.len() - 8) as u32;
    webp[4..8].copy_from_slice(&size.to_le_bytes());
    assert_eq!(images.check("a.webp", "image/webp", &webp), Ok(()));
    webp.push(0);
    assert_eq!(images.check("a.webp", "image/webp", &webp), Err(Rejection::ContentMismatch), "riff size must be the file size");
}

#[test]
fn names_cannot_forge_the_type_or_smuggle_an_executable_extension() {
    let images = policy(&[("image/png", &["png"])]);
    let ok = png();
    for (name, expected) in [
        ("photo.png", Ok(())),
        ("my.photo.png", Ok(())),
        ("shell.php.png", Err(Rejection::Extension)),
        ("run.EXE.png", Err(Rejection::Extension)),
        ("page.html.png", Err(Rejection::Extension)),
        ("photo.png.php", Err(Rejection::Extension)),
        ("photo", Err(Rejection::Extension)),
        ("photo.gif", Err(Rejection::Extension)),
        (".png", Err(Rejection::Name)),
        ("photo.png.", Err(Rejection::Name)),
        ("photo\u{202e}gnp.exe", Err(Rejection::Name)),
        ("pho\0to.png", Err(Rejection::Name)),
        ("", Err(Rejection::Name)),
    ] {
        assert_eq!(images.check(name, "image/png", &ok), expected, "{name:?}");
    }
}

#[test]
fn text_and_json_types_reject_binary_and_malformed_content() {
    let text = policy(&[("text/plain", &["txt"]), ("application/json", &["json"]), ("text/csv", &["csv"])]);
    assert_eq!(text.check("a.txt", "text/plain", "안녕\nhello\t1".as_bytes()), Ok(()));
    assert_eq!(text.check("a.txt", "text/plain", b"abc\0def"), Err(Rejection::ContentMismatch));
    assert_eq!(text.check("a.txt", "text/plain", &[0xff, 0xfe, 0x41]), Err(Rejection::ContentMismatch), "invalid utf-8");
    assert_eq!(text.check("a.txt", "text/plain", b"\x1b[31mred"), Err(Rejection::ContentMismatch), "terminal escape");
    assert_eq!(text.check("a.json", "application/json", br#"{"a":[1,2]}"#), Ok(()));
    assert_eq!(text.check("a.json", "application/json", b"{not json"), Err(Rejection::ContentMismatch));
    assert_eq!(text.check("a.csv", "text/csv", b"a,b\n1,2\n"), Ok(()));
    assert_eq!(text.check("a.txt", "text/plain", b""), Err(Rejection::ContentMismatch));
}

#[test]
fn size_limits_apply_before_inspection() {
    let mut small = policy(&[("text/plain", &["txt"])]);
    small.max_bytes = Some(8);
    assert_eq!(small.check("a.txt", "text/plain", b"12345678"), Ok(()));
    assert_eq!(small.check("a.txt", "text/plain", b"123456789"), Err(Rejection::TooLarge));
}

#[test]
fn a_well_formed_archive_is_accepted_stored_or_deflated() {
    let policy = archive_policy();
    let good =
        zip(&[entry("docs/", b""), entry("docs/readme.txt", b"hello hello hello hello"), Entry { deflate: false, ..entry("a.bin", b"stored") }]);
    // A directory entry is stored, not deflated.
    let good = {
        let mut entries = vec![Entry { deflate: false, ..entry("docs/", b"") }];
        entries.push(entry("docs/readme.txt", b"hello hello hello hello"));
        entries.push(Entry { deflate: false, ..entry("a.bin", b"stored") });
        let _ = good;
        zip(&entries)
    };
    assert_eq!(policy.check("bundle.zip", "application/zip", &good), Ok(()));
    assert_eq!(policy.check("bundle.zip", "application/zip", &good[..good.len() - 1]), Err(Rejection::ArchiveUnsupported), "truncated");
}

#[test]
fn unsafe_entry_names_encryption_symlinks_and_nesting_are_refused() {
    let policy = archive_policy();
    let check = |entries: &[Entry]| policy.check("a.zip", "application/zip", &zip(entries));
    for name in ["../evil.txt", "a/../../evil.txt", "/etc/passwd", "a\\b.txt", "C:/win.txt", "a/./..", ""] {
        let rejected = check(&[Entry { deflate: false, ..entry(name, b"x") }]);
        assert!(matches!(rejected, Err(Rejection::ArchivePath) | Err(Rejection::ArchiveUnsupported)), "{name:?}: {rejected:?}");
    }
    assert_eq!(
        check(&[Entry { deflate: false, ..entry("a.txt", b"x") }, Entry { deflate: false, ..entry("a.txt", b"y") }]),
        Err(Rejection::ArchivePath),
        "duplicate names"
    );
    assert_eq!(check(&[Entry { flags: 1, deflate: false, ..entry("secret.txt", b"x") }]), Err(Rejection::ArchiveEncrypted));
    assert_eq!(
        check(&[Entry { made_by: 3 << 8 | 20, external: 0o120777 << 16, deflate: false, ..entry("link", b"/etc/passwd") }]),
        Err(Rejection::ArchiveSymlink)
    );
    assert_eq!(check(&[Entry { deflate: false, ..entry("inner.zip", b"PK") }]), Err(Rejection::ArchiveNested));
    let mut allowing = archive_policy();
    allowing.archive.allow_nested = true;
    assert_eq!(allowing.check("a.zip", "application/zip", &zip(&[Entry { deflate: false, ..entry("inner.zip", b"PK") }])), Ok(()));
}

#[test]
fn declared_sizes_are_verified_by_inflating_so_a_lying_header_is_a_bomb() {
    let policy = archive_policy();
    let payload = vec![b'A'; 4096];
    // The header says 10 bytes; the real expansion is 4096. A naive extractor trusting the header would be surprised.
    let understated = zip(&[Entry { declared: Some(10), ..entry("a.txt", &payload) }]);
    assert_eq!(policy.check("a.zip", "application/zip", &understated), Err(Rejection::ArchiveBomb));
    // Overstated sizes disagree with the inflated length as well.
    let overstated = zip(&[Entry { declared: Some(100_000), ..entry("a.txt", &payload) }]);
    assert_eq!(policy.check("a.zip", "application/zip", &overstated), Err(Rejection::ArchiveBomb));
    let wrong_crc = zip(&[Entry { crc: Some(1), ..entry("a.txt", &payload) }]);
    assert_eq!(policy.check("a.zip", "application/zip", &wrong_crc), Err(Rejection::ArchiveBomb));
    // An honest, highly compressible entry beats the ratio limit.
    let zeros = vec![0u8; 512 * 1024];
    assert_eq!(policy.check("a.zip", "application/zip", &zip(&[entry("zeros.bin", &zeros)])), Err(Rejection::ArchiveBomb), "ratio");
    // The total real expansion is capped as well, independent of the ratio.
    let mut tight = archive_policy();
    tight.archive.max_expanded_bytes = 5000;
    tight.archive.max_ratio = 1000;
    let noisy: Vec<u8> = (0..4000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    assert_eq!(tight.check("a.zip", "application/zip", &zip(&[Entry { deflate: false, ..entry("a", &noisy) }])), Ok(()));
    assert_eq!(
        tight.check(
            "a.zip",
            "application/zip",
            &zip(&[Entry { deflate: false, ..entry("a", &noisy) }, Entry { deflate: false, ..entry("b", &noisy) }])
        ),
        Err(Rejection::ArchiveBomb)
    );
}

#[test]
fn entry_count_zip64_and_trailing_data_are_bounded() {
    let mut few = archive_policy();
    few.archive.max_entries = 2;
    let three: Vec<Entry> = ["a", "b", "c"].into_iter().map(|n| Entry { deflate: false, ..entry(n, b"x") }).collect();
    assert_eq!(few.check("a.zip", "application/zip", &zip(&three)), Err(Rejection::ArchiveTooManyEntries));
    let mut trailing = zip(&[Entry { deflate: false, ..entry("a", b"x") }]);
    trailing.extend_from_slice(b"extra");
    assert_eq!(archive_policy().check("a.zip", "application/zip", &trailing), Err(Rejection::ArchiveUnsupported), "data after the end record");
    let mut zip64 = zip(&[Entry { deflate: false, ..entry("a", b"x") }]);
    let eocd = zip64.len() - 22;
    zip64[eocd + 10..eocd + 12].copy_from_slice(&0xffffu16.to_le_bytes());
    zip64[eocd + 8..eocd + 10].copy_from_slice(&0xffffu16.to_le_bytes());
    assert_eq!(archive_policy().check("a.zip", "application/zip", &zip64), Err(Rejection::ArchiveUnsupported));
    // Plain PK magic without a directory is not an archive.
    assert_eq!(archive_policy().check("a.zip", "application/zip", b"PK\x03\x04junk"), Err(Rejection::ArchiveUnsupported));
}

#[test]
fn a_misconfigured_policy_is_refused_at_startup() {
    let mut p = policy(&[("image/png", &["png"])]);
    assert_eq!(p.validate(), Ok(()));
    p.types.clear();
    assert!(p.validate().is_err());
    assert!(policy(&[("image/svg+xml", &["svg"])]).validate().is_err(), "undetectable type");
    assert!(policy(&[("image/png", &["php"])]).validate().is_err(), "executable extension");
    assert!(policy(&[("image/png", &["PNG"])]).validate().is_err(), "extensions are lowercase");
    assert!(policy(&[("image/png", &["png"]), ("image/png", &["png"])]).validate().is_err(), "duplicate type");
    let mut big = policy(&[("image/png", &["png"])]);
    big.max_bytes = Some(crate::files::MAX_FILE_BYTES + 1);
    assert!(big.validate().is_err());
    let mut archive = policy(&[("application/zip", &["zip"])]);
    archive.archive.max_ratio = 0;
    assert!(archive.validate().is_err());
}
