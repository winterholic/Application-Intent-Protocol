# S08 public dashboard pilot (preparation only)

[Requirements](requirements.json) define a fictional recycling activity dashboard with three cumulative phases: grouped integer-weight totals, business timezone change, then signed adjustment and configurable refresh. They refine the existing S08 domain registry without changing its assertion IDs or denominator. A real implementation must expose the prescribed HTTP contract in integration mode and record all app-authored glue; native mode uses its normal public contract.

The explicit test clock is a deterministic harness. No claim about a production scheduler or cache is made. The cutoff is measured against the last materialized snapshot; reads before it must not expose adjustments, reads at it must include them. Use IANA timezone rules and pin the timezone data/version in actual experiment receipts. Preserve count and unrelated station totals; count adjustments as changes to existing records. Each case is isolated. Public examples are hand-authored illustrative traces, not product executions or reviewer-held hidden tests.

```sh
node tools/benchmark_kit/pilots/s08/acceptance.mjs --self-test
node tools/benchmark_kit/pilots/s08/acceptance.mjs --expected /reviewer/expected.json --expected-sha256 REVIEWER_PIN --actual /reviewer/actual.json --phase change2 --mode integration
````

The comparator fixes the denominator from a pinned expected trace, checks strict JSON and shapes, and reports missing/extra cases and mismatching fields without printing expected values. The reviewer must separately author and seal reference implementation, holdout inputs and expected traces, check public/hidden packet hashes, and run actual installed framework implementations in both modes. Include midnight/DST boundary, cutoff before/at/after, adjustment replay and unrelated station checks in reviewer design; no hidden input or answer is committed here. Never infer HTTP status from desired result. No comparative target or release approval.

## Executable public reviewer reference

`reference.py` is an independent, deterministic Python standard-library state model for the public packet's input. It never reads the example expected output or invokes an application. It produces a normalized observation pack for `native`, `integration`, or both; the integration status is **the expected code mapping only**, not an observed HTTP exchange. It does not implement an AIP app, gateway, scheduler, or benchmark competitor.

The reviewer must identify the exact `America/New_York` TZif data used in a run and pin its SHA256. For example, on a local Unix host with that IANA file:

```sh
ZONE=/usr/share/zoneinfo/America/New_York
PIN=$(sha256sum "$ZONE" | cut -d' ' -f1)
python3 tools/benchmark_kit/pilots/s08/reference.py \
  --input tools/benchmark_kit/pilots/s08/public_example_input.json \
  --zoneinfo "$ZONE" --zone-sha256 "$PIN" --mode both
S08_TZIF="$ZONE" S08_TZ_SHA256="$PIN" \
  python3 -m unittest discover -s tools/benchmark_kit/pilots/s08 -p test_reference.py
```

The reference materializes the initial empty snapshot at `clock_start` (so the change2 initial cutoff is defined), and only successful committed adjustments own their adjustment IDs. These are explicitly documented public-pilot assumptions, not newly ratified hidden-suite rules. All arithmetic is integral; dates are grouped by original event timestamp and the pinned timezone. Tests check the published sample, independent DST/cutoff/retry/zero-weight/ordering cases, malformed fixture or pin refusal, and exact existing comparator acceptance/mutation rejection. Tests do not modify the fixed 60 registered acceptance IDs, current required controls, hidden denominator, or benchmark policy. A reviewer must independently seal the real corpus and adjudicate any ambiguity before a comparison run.
