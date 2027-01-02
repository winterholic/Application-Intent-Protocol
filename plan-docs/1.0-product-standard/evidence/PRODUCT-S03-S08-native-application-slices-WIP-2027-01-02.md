# Independent native application slices: roster and live dashboard (source-only)

Basis: public validation standard 05 and public S03/S08 requirement packets; checked baseline 65dbe39da27ff3446bd7ba5edae80d1d2064ea63. No private application, port source, hidden expected trace, reviewer-held cases or comparator implementation was used. Earlier S01/S02/S07 examples and existing golden files are untouched. These new examples are exploratory, not fixed 60-ID benchmark acceptance or release evidence.

## App-authored effort inventory (exact source, nonblank lines and ASCII bytes)

Count app.aip and request.mjs separately, excluding tests/generated code. App-specific backend/extension/gateway/migration/operations scripts and app-specific configuration: zero files in each illustrated phase. This does not mean the standard managed PostgreSQL server authentication/infrastructure/configuration is absent or free. Fixture provisioning, generated SDK modules, test harness and independent SQL observations are separate. No baseline competitor, wall time, tokens, percentage savings or UX denominator measured.

| Slice/phase | Declaration LOC/bytes | Request LOC/bytes | Nonblank source delta from preceding phase (decl +/−; glue +/−) |
| --- | --- | --- | --- |
| S03 initial | 52 / 2715 | 19 / 741 | new |
| S03 change1 | 56 / 3159 | 22 / 830 | +6/−2; +3/−0 |
| S03 change2 | 58 / 3323 | 25 / 943 | +2/−0; +3/−0 |
| S08 initial | 16 / 570 | 4 / 173 | new |
| S08 change1 | 17 / 635 | 8 / 319 | +2/−1; +4/−0 |
| S08 change2 | 35 / 1527 | 12 / 466 | +18/−0; +4/−0 |

S03 uses existing native actor default, explicit relationship predicates, DB uniqueness, typed refusal, partial patch and final committed-state validation. Authorization is ordinary app row/role policy with fixture-bound principals, not operational tenant/account/IdP certification. S08 uses native live report/filter and transactional signed adjustment plus unique receipt; does not substitute a client materializer or external service. Source phase increments reuse earlier declarations and request forms; actual cross-version migration is NOT_RUN, since each phase has its own managed fixture.

## Acceptance boundary / uncovered ordinary behavior

- S03: actual generated-ID and natural key native slice, not exact caller-controlled IDs or integration HTTP contracts. Fixture auth does not establish account provisioning/rotation, tenant middleware or production security acceptance.
- S08: full public materialized dashboard still missing. Native read computes against current committed rows immediately; the proposed consumer intentionally observes that difference. Report grouping Time supports UTC only. Caller-provided half-open UTC interval filtering is not named IANA grouping. Configurable refresh-on-read requires a real dedicated persisted snapshot/refresh model and DB-clock cutoff/atomicity (not a read cache hit, fake clock parameter, or manual client sequence). No new semantics approved or activated.
- No official public or hidden acceptance IDs scored. These are source illustrations with real proposed consumer commands. No product runtime/default fingerprint or existing golden snapshot edits.

## Actual verification required

Build exact current product CLI once. Run both manual test modules using owned managed PostgreSQL and existing generated TS/Python SDK fixtures. Six cases each (three phases × two ID wires), SQL oracle and actual fixture principal authorization/mutations. Native compiler, TypeScript/Python execution, concurrency/restart and SQL assertions are all NOT_RUN here. Independently verify declaration parser and exact refusal/rollback semantics before accepting a result. Record any real parse/implementation defect or environment blocker; do not replace negative tests with mocks or weaken expectations. Retain current package/golden inventory before any explicit additive fixture admission. No public score or release readiness may be inferred from this source.
