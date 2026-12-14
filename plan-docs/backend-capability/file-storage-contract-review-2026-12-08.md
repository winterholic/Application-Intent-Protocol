# File, conversion and storage contract review (RT-05..09) — 2026-12-08

Status: partial implementation plus proposed follow-up. Not a public contract or provider certification.

## RT-05 — file validation

The managed file Store already bounds bytes, validates owner/bucket/name and bare MIME metadata, and uses opaque handles. Local object storage streams with descriptor-relative filesystem access, no-follow opens and quota locks. Signed object URLs bypass the AIP byte path. A metadata validator is not content verification: an executable can claim image/png.

Options:
- Preserve opaque storage and attachment/nosniff delivery for arbitrary files. This is the current compatible baseline.
- Add an explicit per-bucket content policy and quarantine/scan transition, using bounded content detection and a trusted scanner. Check actual bytes before enabling public/inline delivery. Direct provider uploads must remain untrusted until scanning completes; never infer verified bytes from a MIME header or client assertion.
- Unconditionally reject all files whose content cannot be identified: unsuitable for opaque binary files and existing workflows.

Prefer opt-in policy; separate declared media type, detected media type and scan verdict. Require bounded sniffing, archive expansion limits, parser time/memory caps, scanner failure behavior, and authorization at download. No new scan state or MIME sniffing implemented here.

## RT-06 — image/document conversion

Use a declared durable job and existing sandbox/managed file capabilities first for thumbnails and PDFs; use explicit input/output handles, stable effect keys, deadlines, and the same bucket authorization. A reusable managed converter is justified by repeated cases; an arbitrary shell runner is not. Compare a small trusted converter adapter with a declared Node/Python module. Real fixtures must include oversized image dimensions, malformed PDF, timeout, resource exhaustion, nonzero exit, and failed output cleanup. The 767 KiB managed file path is not a large-object pipeline. Do not add unrestricted filesystem/network grants to bridge that gap. No converter implemented or claimed verified.

## RT-07 — CSV/Excel import/export

Use a declared job with typed create/bundle contracts for small inputs. For larger imports compare bounded streaming parser + staged batch validation with a managed bulk-ingestion primitive (DATA-20/21 dependency). Report row errors and explicit atomic vs partial success; never bypass row/field authorization, quotas, unique constraints, or migration ownership. CSV must handle quoted delimiters/newlines, invalid encoding and header duplicates; spreadsheet export needs explicit handling of formula-leading untrusted strings, including whitespace/control prefixes, without silently changing typed values. XLSX must bound ZIP expanded bytes, entry count, rows, columns, cell lengths, parser CPU and external references; do not evaluate formulas by default. No spreadsheet parser, import/export wire or bulk contract introduced.

## RT-08 — provider verification

Existing S3 and GCS HMAC share an S3-compatible request path; official Node/Python bridge adapters are separate. TLS MinIO and PostgreSQL ledger evidence does not certify AWS IAM, temporary credentials, region, CORS, multipart ETag/error response semantics, or GCS XML/HMAC compatibility. The earlier storage job 147138474525 had passing storage tests but failed the diff check on a trailing space in the workflow review document. The exact whitespace has been removed. Require real AWS/GCS credentials and isolated disposable buckets for certification; check create/sign/upload/HEAD/list/complete/abort/delete, cross-owner negative cases, TTL/revocation, multipart failures and cleanup. No external accounts used.

## RT-09 — quota and reconciliation

Each newly claimed due reservation advances its existing version; a prior claimant cannot settle after a new claim. This fences ledger writes, not external provider actions. Existing owner locks and row/version checks remain. Outstanding races and compatibility decisions:
- Re-signing smaller PUT or multipart part sizes currently replaces the charge even though an older URL may still be usable. Consider conservative maximum charge until provider confirmation and expiry; document the availability/cost tradeoff and update the explicitly pinned replacement semantics only after a decision.
- Multipart complete/abort/reconcile can interleave across remote calls. In particular, a 404 from abort may mean already completed, not absent object. A provider observation and a durable operation fence are needed before releasing the reservation. An external abort is not made safe merely by rejecting its stale SQL result.
- Owner listing page claims currently do not carry a per-claim token into the final page update; late continuation results need fencing. A scan cannot promise deletion detection from a single listing page. Compare a persistent claim epoch with a transaction-local lease design; avoid holding DB locks over provider network calls.
- Optional list reconciliation and finite hold windows do not guarantee a hard quota; versioning, direct writes and unobserved uploads need provider-side storage/cost controls.

Acceptance: deterministic fault tests for late claims, stale HEAD, concurrent re-sign/complete/abort, provider 404 vs 403/timeout, nonmonotonic list pages, lease expiry, and re-created rows. No quota policy change, new schema, or hard-quota claim in this batch.

Existing release blockers remain; no item promoted to DONE.

### 2026-12-15 scheduled scan fence

The scheduled scan now carries the existing database lease deadline as an exact microsecond claim identity, checks it and the requested continuation under an owner-row lock before applying the page, retains the lease across pages in the same tick, and clears only its own lease on successful budget exhaustion. Repeated continuation tokens are rejected. The explicit coordinated page application API remains for existing callers and does not provide a scheduled claim guarantee. No schema migration; this does not prove provider-side deletion detection or fix multipart remote-operation races.
