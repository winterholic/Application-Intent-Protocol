# S08 public dashboard pilot (preparation only)

[Requirements](requirements.json) define a fictional recycling activity dashboard with three cumulative phases: grouped integer-weight totals, business timezone change, then signed adjustment and configurable refresh. They refine the existing S08 domain registry without changing its assertion IDs or denominator. A real implementation must expose the prescribed HTTP contract in integration mode and record all app-authored glue; native mode uses its normal public contract.

The explicit test clock is a deterministic harness. No claim about a production scheduler or cache is made. The cutoff is measured against the last materialized snapshot; reads before it must not expose adjustments, reads at it must include them. Use IANA timezone rules and pin the timezone data/version in actual experiment receipts. Preserve count and unrelated station totals; count adjustments as changes to existing records. Each case is isolated. Public examples are hand-authored illustrative traces, not product executions or reviewer-held hidden tests.

```sh
node tools/benchmark_kit/pilots/s08/acceptance.mjs --self-test
node tools/benchmark_kit/pilots/s08/acceptance.mjs --expected /reviewer/expected.json --expected-sha256 REVIEWER_PIN --actual /reviewer/actual.json --phase change2 --mode integration
````

The comparator fixes the denominator from a pinned expected trace, checks strict JSON and shapes, and reports missing/extra cases and mismatching fields without printing expected values. The reviewer must separately author and seal reference implementation, holdout inputs and expected traces, check public/hidden packet hashes, and run actual installed framework implementations in both modes. Include midnight/DST boundary, cutoff before/at/after, adjustment replay and unrelated station checks in reviewer design; no hidden input or answer is committed here. Never infer HTTP status from desired result. No comparative target or release approval.
