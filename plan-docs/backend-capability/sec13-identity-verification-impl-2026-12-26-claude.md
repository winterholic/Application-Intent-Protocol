# SEC-13 identity verification and account lifecycle: implementation evidence (2026-12-26)

Design: [decision record](../decisions/SEC-13-identity-verification-2026-12-26-claude.md). Source SHA: `6a4873ea` (PostgreSQL only; MySQL refuses the configuration with `PRIVACY_UNSUPPORTED`, not implemented).

Layers: `spike-v6-transport/src/privacy.rs` (tables, issue/redeem, delivery supervisor, account states, routes), `lib.rs`/`server.rs`/`infrastructure.rs` wiring, wire code registry + `spec/wire-errors.md`, `aip-service` (`privacy` config and `aip service privacy` CLI), TS `createPrivacyClient`/`client.privacy`, Python `client.privacy`, `product/OPERATIONS.md`.

Executed verification (local PostgreSQL 17):
- `spike-v6-transport --test privacy_http` (3 tests, ok, about 9 s). The verification test covers: code stored as digest only; one signed gateway message with normalized destination; delivery SENT clears code and destination; resend floor answers identically and sends nothing; wrong guess, right code for another destination and another purpose all return the same `WIRE.VERIFICATION_FAILED` body; attempts persisted (`attempts=2`) although no business transaction commits; lock after budget refuses the right code; resend bumps generation and keeps the attempt budget; correct confirm gives `ACTIVE`; a code is spent once; another account asking for an already verified destination gets the same answer and no message; a gateway 503 leaves `UNKNOWN` with the code kept and no automatic resend, `resolve_delivery` resends and clears; delegation header -> `WIRE.FORBIDDEN`; bad purpose -> `WIRE.BAD_REQUEST`; unknown token -> `WIRE.UNAUTHENTICATED`.
- `aip-service --test privacy_cli`: enable idempotent and refused before the audit table exists; account state transitions, SUSPENDED disables the principal and raises `min_iat`, CLOSED cannot be reopened, every transition recorded.
- `wire_codes`, `client_codes` ok; `cargo check --workspace --all-targets` ok.
- `product/tests/python_sdk_privacy_test.py` 3 tests OK; `spikes/spike-v6-transport/client/privacy.test.ts` 1 pass.

Not executed or not covered: MySQL (not implemented); latency side channels of start/confirm are not measured; no test that the server refuses to start with `privacy` configured and tables missing (the check exists in `server.rs`); no real mail/SMS provider (a local signed-webhook receiver stands in). TS compile-time checks (`tsc`) were not run (not installed here).
