# Recycling activity — live reporting and correction slice (S08-adjacent)

This is an independently authored native PostgreSQL AIP application slice, not the full public S08 pilot. It makes a real live group-by report of weights, then evolves that report and an atomic correction transaction using current grammar. It deliberately does not invent client-side materialization, timezone algorithms, or external worker/gateway glue to make an incomplete capability appear complete.

| Phase | Declared behavior | Nonblank declaration LOC | Native request glue LOC |
| --- | --- | ---: | ---: |
| initial | Positive ingests, stable unique natural code, immediate native station counts and sums | 16 | 4 |
| change1 | Explicit opt-in direct Time half-open range filter before grouping | 17 | 8 |
| change2 | Directional positive-magnitude correction, typed underflow refusal, append-only numeric unique correction receipt, unchanged original identity and counts | 41 | 16 |

`reportSum` returns exact integer-weight sums as Decimal scale-zero **strings**, not floating-point approximations. A zero-weight corrected original remains an original record for count. Each explicit add/remove correction updates existing grams and creates the receipt in one native transition, under the owner's existing policy. Duplicate receipt number and invalid corrections must roll back the whole write. The current arithmetic-input contract admits only nonnullable positive bounded Int/Decimal operands, not signed or Text inputs. It has no native single signed-delta input or arbitrary ASCII correction ID in a transition. The equivalent add/remove direction is selected by the caller, with a positive magnitude and numeric correction number; the server still derives the write and receipt atomically. Zero/negative operands are invalid input, not typed business refusals. Underflow is a declared business refusal; overflow is the existing stored field range protection, not a new typed upper refusal. Test SQL is read-only after actor fixture setup; request glue does not compute sums, group dates, check ownership, implement replay, or update rows.

The full S08 requirements include an initially empty materialized snapshot before explicit refresh, a named IANA business timezone after change1, and a configurable refresh-on-read cutoff measured from the last committed refresh after change2. Current native report is live and only has UTC buckets. This example intentionally observes the first ingest immediately and uses caller-provided UTC range boundaries, not a named-timezone conversion. No materialized/scheduled snapshot, named-zone calendar computation, atomic refresh-on-read or interval policy is claimed. These are distinct product-expression gaps, not externally implemented requirements. The exact external HTTP contract and caller-assigned IDs are likewise not implemented.

```sh
AIP_BIN=/absolute/aip AIP_TEST_DATABASE_URL=... node --test product/tests/manual/public-s08-live-dashboard-native.test.mjs
```

Both generated SDK languages and wire modes, actual native write/read, exact SQL oracle, duplicate/replay, typed underflow and invalid operand/ownership, concurrent removal and restart are proposed in the manual test. Each phase initializes independently. Actual exact source `9756e676`: 6/6 PASS across phases and both wire modes; raw archive SHA-256 `4fb62d818ec2796b5204d7a621b810048d8ee0a7d7e00b4ad2fcf41d3c1a2acf`. This source, request glue and executable test remain unchanged in the separate S03 observer correction. No official benchmark score, comparator, hidden corpus, complete S08 acceptance, provider support, or release evidence is asserted.
