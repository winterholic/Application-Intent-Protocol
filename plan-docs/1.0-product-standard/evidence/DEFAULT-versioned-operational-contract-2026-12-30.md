# Operational default compatibility and unambiguous configuration — 2026-12-30

DEFAULT-04 and DEFAULT-01 incremental checkpoint. Base b7df09f465c0daa30bea1bab5cad85a798057b53; implementation 6b5df91e7842086c22493935bab0db1836f9c5ca; infrastructure parity test ad2f06aba765089f7c73eac168c8c630ea3f1fbb; final tested candidate 503c799b8b3313567a4344b891345e8de4bb4a78, tree 501ac31d2525e03478df2627f018a8f7472a5c61.

## Product behavior

- Freeze a candidate 1.0 operational-default comparison reference, aip-service-defaults/1, in crates/aip-service/src/effective_config/service-defaults-v1.json. Four fixed synthetic configurations cover omission, Socket.IO opt-in, explicit null, partial overrides and replacement of job pools/grouped job policies. Reference expected values are pinned, rather than calculated using the runtime under test. This is not a second source of live defaults.
- Existing preflight effectiveConfig adds defaultsContract: compatible, drift or unavailable, with profile count and fixed reference paths/reasons for differences. Actual values and raw configuration are never echoed by this subreport. The comparison is against the interpreter, not the user's intentional overrides; no environment/provider/database lookup or automatic config migration. Report is advisory/static and existing readiness gates remain unchanged.
- The shared typed service configuration loader still validates types and unknown struct fields first, then performs a bounded recursive duplicate-key pass. This also rejects ambiguity in dynamically keyed maps and arbitrary nested JSON, including differently escaped spellings of the same decoded key. Separate objects may reuse a key. Duplicate-map errors report a location without echoing key names/values. No last-wins map behavior for duplicate members in service configuration.
- Product INFRASTRUCTURE.md describes the versioned reference and migration boundary. Existing valid nonduplicate configuration, defaults, authentication, schema, wire fingerprint and persisted job policy are unchanged.

## Verification

Disposable Vercel sandbox, pinned Rust 1.101.0, locked dependencies and C toolchain. Initial candidate product compile and 16 effective-configuration + 2 unique-key tests passed. Final formatted candidate checked out at the exact SHA/tree above:
- AIP_TEST_NO_DB=1 cargo test --locked -p aip-service --features mysql --lib effective_config:: : 16/16, including actual preflight handler, pinned default comparison, simulated drift/redaction, refusal of invalid reference and explicit-vs-omitted runtime infrastructure parity.
- Same configuration, config_json:: : 2/2. Includes proof that old typed deserialization accepted duplicate dynamic maps and the shared loader now rejects them.
- Same configuration, managed_config_tests : 39/39; triggers::tests : 7/7. Total 64 distinct scoped tests, no repeated runs counted.
- cargo check --locked -p aip-cli --features mysql passed; final tree matched; pinned rustfmt on changed Rust files and staged whitespace check passed.

## Boundaries

No live DB or actual CLI executable invocation; no full workspace/RC acceptance. The reference covers selected operational defaults, not all DSL, auth or infrastructure semantics. No historical released 1.0 migration is implied: it is a prospective 1.0 reference. Versioned selection of alternate defaults, generalized cross-resource named-policy reuse, and owner-approved auth default changes remain open. The duplicate-key restriction deliberately rejects previously ambiguous invalid service documents. Checklist and RELEASE_BLOCKED unchanged.
