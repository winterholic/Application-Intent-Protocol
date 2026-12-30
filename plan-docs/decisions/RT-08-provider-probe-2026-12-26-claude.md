# RT-08 object storage operations: provider probe and substitutes

Status: implemented (commit b6f069a6). Author: Claude.

## Problem

S3-compatible and GCS storage worked in unit tests and against a TLS MinIO, but an operator had no product command to learn whether
a given bucket, credential and CORS setup behaves the way the service assumes (signature and size binding, expiry, owner prefix
isolation, multipart cleanup, least privilege), and permission failures were reported as generic HTTP errors.

## Chosen design

- `aip service objects probe` (migration-role operator CLI): runs a fixed check list against the configured store and prints a
  JSON report with no URLs, credentials or bodies. Checks: put-get-head, signature-and-size-binding, presigned-expiry,
  owner-prefix-isolation, multipart-roundtrip, multipart-interruption, list-scan, iam-unprivileged-credentials (optional second
  identity from environment variable names), cors (optional allowed and denied origins), cleanup (always runs). Non-zero exit on any
  failure.
- `Error::AccessDenied` for 401/403 so permission problems are distinguishable from outages.
- `ListMultipartUploads` with a prefix filter plus an unfiltered client-side fallback (MinIO ignores the filter).
- S3 config `ca_file` to trust a private CA (never a TLS bypass).
- Substitutes for forbidden real accounts: MinIO (TLS, IAM via `mc admin`) and fake-gcs-server with the official Node and Python
  Google SDKs through a pass-through auth client so nothing reaches Google.

## Alternatives rejected

Mocking provider responses only (does not exercise real signature validation); a bypass flag for TLS verification (forbidden);
asking operators to script curl checks (not repeatable).

## Compatibility and security

Additive CLI and error variant; the only behavior change is 401/403 on abort now reported as `AccessDenied` (one unit test updated
with a comment). Probe objects live under a random owner prefix and are always cleaned up; reports never contain secrets.
Unmet by design: real AWS/GCS accounts, true credential expiry (MinIO minimum 16 minutes), STS, GCS XML multipart.
