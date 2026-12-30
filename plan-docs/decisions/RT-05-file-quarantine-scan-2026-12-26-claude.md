# RT-05 quarantine and asynchronous scan adapter

Status: implemented 2026-12-27 (founder approved the recommended design as a new public contract). Author: Claude.
Follows `RT-05-file-content-policy-2026-12-26-claude.md`, which left the quarantine states as an unmet criterion.

## Problem

The content policy checks structure, not content. A structurally valid PDF or image can still carry an exploit or a known virus, and a
consumer cannot tell a file that was examined by a malware scanner from one that was not. A scan takes seconds to minutes, so it cannot
sit inside the upload request, and a file that has not been scanned must not be served in the meantime.

## Design

Opt-in `file_scan` in the service configuration: the buckets that quarantine, and one scanner (`clamd` over TCP, `INSTREAM`).

- States `PENDING`, `ACCEPTED`, `REJECTED`, kept in a separate additive table: PostgreSQL `<schema>.aip_file_scans` (no foreign key,
  the worker removes orphans), MySQL `aip_managed_file_scans` (foreign key to `aip_managed_files`, `ON DELETE CASCADE`).
  A file without a row is readable. That keeps files stored before the feature, and every non-quarantined bucket, unchanged, and needs
  no change to existing tables, facts or fingerprints.
- Quarantine row and file bytes are written in one transaction (`/files/put` and job `ctx.files.put`, both adapters).
- Reads (`/files/get`, `file_mounts`, job `ctx.files.get`) join the state. `PENDING` gives `WIRE.FILE_SCAN_PENDING` (class availability,
  retry later), `REJECTED` gives the existing `WIRE.FILE_REJECTED`. Delete uses a lookup that ignores the state so owners can clear files.
- Responses of upload and job put carry `file.scan` for quarantined buckets only.
- The worker runs in every instance: claims due `PENDING` rows with a lease (`FOR UPDATE SKIP LOCKED`), scans concurrently, then
  `ACCEPTED`, or `REJECTED` with the bytes emptied in the same transaction. A scanner that is down, slow, or answers anything other than a
  clean `OK` / `FOUND` leaves the file `PENDING` with exponential backoff (`min(2^attempts, 256)` s): fail closed. After `max_pending`
  (default 24 h) the file is rejected with reason `timeout`, so a dead scanner cannot hold data forever.
- Scanner trait (`Scanner`) with `ClamdScanner`. Its address is resolved and vetted on every scan: link-local and metadata ranges are
  refused always, loopback needs `allow_loopback`, private networks need `allow_private_networks`. Reply and stream sizes are bounded;
  `INSTREAM` chunking follows the clamd protocol, with a size limit reply treated as unavailable (never as clean).
- Metrics: `aip_file_scan_total{outcome=accepted|rejected|timeout|deferred|store_error}`, fixed labels.
- Startup: buckets must be declared `files` buckets, settings are range-checked. PostgreSQL creates the table when the role may
  (else `aip service provision`); MySQL requires the table (`adopt-external --apply` again) and refuses start otherwise.

## Alternatives rejected

A `state` column on the file tables: needs migration of existing rows and a default that either blocks old files or lets new ones through.
Synchronous scan in the request: ties upload latency and availability to the scanner. An accepted-by-default state while scanning:
defeats the purpose. A hosted scanner API (VirusTotal and the like): sends customer bytes to a third party and needs an account; the
trait allows it as a later adapter. Pretending a scanner error means clean: never.

## Compatibility

Without `file_scan` nothing changes: the read queries do not consult the scan table unless the feature is on. New wire code
`WIRE.FILE_SCAN_PENDING` is additive (spec `wire-errors.md` regenerated). MySQL adoption gains one additional `CREATE TABLE IF NOT EXISTS`.

## Security

Fail closed on every scanner doubt. Rejected bytes are deleted, not just hidden. The scanner endpoint is an SSRF surface and is vetted
per scan against rebinding. The scan row gives no oracle beyond what the owner already knows about their own file. Ownership checks are
unchanged and apply before the state is revealed.

## Not claimed

Detection quality is that of ClamAV and its signatures. Only `clamd` is implemented. A file accepted earlier is not re-scanned when
signatures update.
