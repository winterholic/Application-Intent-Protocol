# HTTP-06 residuals: OIDC ID token + nonce, operator tools, key rotation, DNS refresh (2026-12-26)

Status: founder-approved recommended design. New public contract: provider config `id_token`, `previous_keys`, `dns_refresh_seconds`; CLI `aip service oauth list|unlink|rekey`. No wire, DSL or schema change.

## Problem

The first HTTP-06 delivery linked an account by authorization code and PKCE but accepted whatever the token endpoint returned as "this user". Residuals: (1) no OpenID Connect ID token or nonce validation, so a provider that signs identity cannot be trusted as such; (2) operators could not list or delete links; (3) a token encryption key could not rotate without every user authorizing again; (4) the token endpoint address was fixed at startup; (5) no MySQL end-to-end proof of a job running with a user's token.

## Design

- **ID token.** `id_token { issuer, jwks_url, algorithms, leeway_seconds, max_age_seconds }` per provider; `openid` scope required. `begin` adds `nonce = b64url(sha256("aip-user-oauth-nonce\0" + state))`. The state is single use and bound to principal and provider, so the nonce needs no new column and the flow table is unchanged. `complete` verifies, in this order: shape and size, header (RS256/ES256 only, `kid` required, no `jku/jwk/x5u/x5c/crit/zip`), signature against the cached JWKS, `iss`, `aud` (with `azp` when several), `exp/nbf/iat` with leeway and `max_age`, `nonce` (constant time), `at_hash`. Any failure stores nothing, revokes the freshly issued grant best effort, and answers `WIRE.OAUTH_EXCHANGE_FAILED` (no new wire code; the SDKs need no change).
- **JWKS.** Fetched through a pinned, vetted client (same destination rules as the token endpoint), 64 KiB cap, 1 h TTL, refetch for an unknown `kid` at most once per minimum interval, so forged key ids cannot make the service send requests. Private members, duplicate ids, short moduli and empty sets are refused as a whole.
- **Key rotation.** Frame headers already name the key. The active key seals; `previous_keys` (max 8) only open. `rekey` re-seals each row under the active key with a compare-and-set on the old frames (`IS NOT DISTINCT FROM` on PostgreSQL, `<=>` on MySQL), so it is safe beside a running server, repeatable, never touches an unreadable row, and exits non-zero when any row was unreadable or raced.
- **Operator tools.** `aip service oauth list` (keyset paging, never prints a token or frame, shows the sealing key), `unlink` (owner digest or `--subject --actor [--issuer]`, `--no-revoke`), `rekey [--dry-run]`. Both stores implement `list_links` and `replace_frames`.
- **DNS.** Token, revocation and JWKS hosts are held as `Pinned` clients and re-resolved every `dns_refresh_seconds` (default 300, 0 off) with the HTTP-11 machinery (`refresh_pin`): a new answer is vetted exactly like the startup one, a rejected or failed answer keeps the last vetted set. The background task holds only a weak reference and ends with the service.

## Alternatives rejected

- Storing a nonce column: needs a migration on both databases for no gain, since the state is already single use and principal bound.
- HS256 with the client secret, or accepting `none`: both are standard downgrade vectors.
- Fetching `jku`/`jwk` from the token: lets the token choose its own trust anchor.
- A rekey that decrypts and rewrites unconditionally: loses a concurrent refresh-token rotation.
- Verifying the ID token only when present: a provider downgrade would silently skip the check, so with `id_token` configured a missing token is a refusal.

## Compatibility

Providers without `id_token` behave as before. New config keys are optional. `previous_keys` empty plus unchanged key means no behavior change. Stores gain two trait methods (both implemented). The Cargo dependency `jsonwebtoken` (aws_lc_rs, already in the workspace for `aip-auth`) was added to `aip-execution`; all lockfiles were regenerated.

## Security

Tokens, frames, state, code and secrets never appear in CLI output, errors or `Debug`. The ID token is validated before any token is stored. Algorithm confusion, embedded keys, key-id probing, replay across authorization requests (nonce), audience confusion and stale tokens each have a test. Residual: the provider is trusted to sign honestly; no `acr`/`amr` policy, no ID token encryption (JWE), no logout tokens.

## Evidence

Unit: `cargo test -p aip-execution --lib user_oauth::` (15 tests, 20+ forged tokens). PostgreSQL CLI: `cargo test -p aip-service --test oauth_cli`. Real Keycloak 26.0: `scripts/test-keycloak-user-oauth.sh`. MySQL 8.4 end to end: `cargo test -p aip-cli --features mysql --test mysql_user_oauth_jobs -- --ignored`. CI: `.github/workflows/user-oauth.yml`, `worker-jobs-linux.yml` (run ids in `plan-docs/backend-capability/httprt2-gaps-2026-12-27-claude.md`).
