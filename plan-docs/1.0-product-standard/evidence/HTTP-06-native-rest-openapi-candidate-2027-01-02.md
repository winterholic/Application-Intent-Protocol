# HTTP-06 native REST OpenAPI candidate (dependent source)
Parent: native REST candidate 893315953a060ed233af6f957028edaba7d08c33.

This is a first-party offline developer feature, not a hosted auto-discovery
endpoint. Generate actual OpenAPI 3.1 JSON via aip service rest-openapi FILE
--config service.json. The normal compiler and route facts validation reject
invalid/unregistered native targets. Shared context validation covers exactly
the runtime REST mount/webhook namespace gate and relational GET exclusion.
No deployment/network/secret-provider access or runtime authority change.
Typed declared create/patch/expect/input and native output, two Id wires,
authentication/fingerprint/idempotency and optional tenant context, and
native response envelope are documented. Equivalent template names across
verbs are coalesced only in OpenAPI document keys (actual literal target/route
unchanged). Unsupported scalar schema fails closed.

Source-only checkpoint: native compilation/tests NOT_RUN; CLI execution
NOT_RUN; external OpenAPI parser/client consumer NOT_RUN; native two-wire
integration NOT_RUN. Existing first package gates and API fingerprint bytes
are not promoted by this work. No checklist completion or RC claim.
Verification batch after native REST: cargo test -p aip-transport --lib
rest_openapi::tests (use actual Cargo package name), both real rest_http
integration tests, CLI invocation using an exact neutral definition and
service file, independent OpenAPI 3.1 parser/type consumer, no-route,
invalid-route, configured adapter/namespace, route parity and secret absence.

Reapplied source-only to exact first worker-excluded candidate f38ca7844b230c7a8053d5d14ee6099ac389f77e (tree69bdcd90). Only the ten OpenAPI paths are changed. Existing REST first-package real native HTTP 2/2 (safe/decimal), unit 2/2 and configuration 1/1 previously passed on combined verified source; new projection tests remain NOT_RUN. Official wrapper registration is retained unchanged.
