# RT-05 managed file validation

Status: implemented 2026-12-27 (founder approved recommended designs as new public contracts). Author: Claude.

## Problem

Managed files only had a well-formedness check on `mediaType`, a name charset check and a size cap. A client could store HTML
declared as `image/png`, a PHP payload appended to a real image, `shell.php.png`, a zip whose entries escape the extraction
directory, or a few kilobytes that expand to gigabytes, and every consumer of the bucket (jobs, file mounts, converters) had to
re-implement the checks.

## Chosen design

An opt-in, operator-owned content policy per bucket: `file_policies` in the service configuration, enforced inside the single path
where managed bytes enter (`/files/put` and job `ctx.files.put`, PostgreSQL and MySQL adapters). A violation stores nothing and
returns `WIRE.FILE_REJECTED` (class request, retry never). The wire does not say which rule failed, so the response is not an oracle
for tuning an attack; the reason is a Rust enum available to operators in tests.

- Type check: declared type must be on the bucket allow list and the bytes must be that type, including a structural end so nothing
  rides along after the payload (PNG IEND, JPEG EOI, GIF trailer, WebP RIFF length, PDF `%%EOF`, JSON parse, UTF-8 text without
  control characters).
- Name check: allowed extension of the declared type; no executable-looking inner extension; no bidi or control characters.
- Archive check (zip): central directory parsed, every entry inflated for real under a cap, declared size and CRC compared, entry
  count, compression ratio, total expansion, path safety, duplicates, encryption, symlinks, nested archives, zip64 and trailing data.
  Nothing extracted is stored.
- Startup check: invalid policy, duplicate bucket, undetectable type, executable extension, or a bucket no job declares refuses start.
- Compatibility: no policy means unchanged behavior; no schema change; no change to existing facts or digests.

## Alternatives rejected

Platform-wide always-on sniffing (breaks existing buckets that legitimately store arbitrary bytes). A `ValidatedFile` flag column
(needs a schema migration and does not help before the bytes are stored). Delegating to a library zip reader (it would trust or
partially trust headers; the verification of declared sizes by actually inflating is the point). Returning the failed rule on the
wire (oracle). Quarantine states PENDING/ACCEPTED/REJECTED with an asynchronous scanner: not built (see below).

## Not claimed

This is not malware scanning. Exploits inside a structurally valid PDF or image, and HTML text stored as `text/plain`, are not
detected; downloads stay `attachment` + `nosniff` + owner-scoped. An asynchronous scan adapter with quarantine state needs a new
file state column and a scanner contract; it was left as an unmet criterion.

## Security

Fail closed on every parse doubt (ArchiveUnsupported counts as rejection). Deflate output is bounded to declared size + 1 byte, so
verification cannot be used as a bomb. Entry and total limits bound CPU. No filesystem access, so path traversal is rejected by
name rather than neutralised on disk.
