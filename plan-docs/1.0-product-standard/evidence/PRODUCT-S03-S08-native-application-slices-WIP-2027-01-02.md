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
| S08 change2 | 41 / 1829 | 16 / 635 | +24/−0; +8/−0 |

S03 uses existing native actor default, explicit relationship predicates, DB uniqueness, typed refusal, partial patch and final committed-state validation. Authorization is ordinary app row/role policy with fixture-bound principals, not operational tenant/account/IdP certification. S08 uses native live report/filter and transactional directional add/remove positive-magnitude adjustment plus unique numeric receipt; does not substitute a client materializer or external service. Source phase increments reuse earlier declarations and request forms; actual cross-version migration is NOT_RUN, since each phase has its own managed fixture.

## Acceptance boundary / uncovered ordinary behavior

- S03: actual generated-ID and natural key native slice, not exact caller-controlled IDs or integration HTTP contracts. Fixture auth does not establish account provisioning/rotation, tenant middleware or production security acceptance.
- S08: full public materialized dashboard still missing. Native read computes against current committed rows immediately; the proposed consumer intentionally observes that difference. Report grouping Time supports UTC only. Caller-provided half-open UTC interval filtering is not named IANA grouping. Configurable refresh-on-read requires a real dedicated persisted snapshot/refresh model and DB-clock cutoff/atomicity (not a read cache hit, fake clock parameter, or manual client sequence). The existing arithmetic-input contract rejects signed/zero and Text operands, and arithmetic is not supported in general require expressions. Accordingly this slice exposes distinct add/remove transitions, positive magnitude and positive numeric receipt identity; no single signed correction input or exact ASCII correction ID. Typed underflow uses grams >= magnitude; zero/negative are invalid inputs, upper-result range is the existing field-range enforcement (not a new typed upper refusal). No new semantics approved or activated.
- No official public or hidden acceptance IDs scored. These are source illustrations with real proposed consumer commands. No product runtime/default fingerprint or existing golden snapshot edits.

## Actual prior run and correction (observer only)

Exact source `9756e6762530105c3c37c28c6463741b5e3bfd9e`, runtime-compatible CLI `9fd632` from prior `7400` runtime pin. Raw run archive SHA-256 `4fb62d818ec2796b5204d7a621b810048d8ee0a7d7e00b4ad2fcf41d3c1a2acf`. Managed PostgreSQL owned cluster (49 MB) removed and zero residual. S08 **6/6 PASS** across phases and both ID wires. S03 **0/6 FAIL** retained: the long-lived TS clients had cached the prior read before independent actors/raw requests committed. The concurrent Fern membership exists in SQL and a fresh Python reader observed it, but the warm TS reader did not; Dune's promotion commits/replays yet its previously warmed client still displayed MEMBER. Existing caches are per-client, not shared invalidation. This is an observation-harness defect, not evidence of missing database state or an entitlement to change product cache policy.

Correction: each independent roster/team/member-link observation connects a fresh generated TS client. Mutation/replay clients and every persistence, privilege, receipt and final invariant assertion remain unchanged. Current corrected S03 six-case actual rerun: NOT_RUN; S08 definition, glue and executable test bytes unchanged, so retained exact prior proof is not rerun.

## Remaining actual verification

Use the same verified runtime-compatible CLI and rerun only `product/tests/manual/public-s03-workshop-roster-native.test.mjs` using owned managed PostgreSQL and existing generated TS/Python SDK fixtures. Six cases (three phases × two ID wires), exact SQL oracle and actual fixture principal authorization/mutations. Prior actual results are recorded above; only corrected S03 six cases remain pending in this candidate. Independent source review identified and removed the initially invalid signed/Text transition input and arithmetic require; exact current DSL uses positive declared inputs, semicolon-separated effects and direct comparison for underflow. S03 separates the unreadable cross-org reference refusal from final integrity failure on a readable cross-org reference after a scoped dual-member promotion. Independently verify declaration parser and exact refusal/rollback semantics before accepting a result. Record any real parse/implementation defect or environment blocker; do not replace negative tests with mocks or weaken expectations. Retain current package/golden inventory before any explicit additive fixture admission. No public score or release readiness may be inferred from this source.
