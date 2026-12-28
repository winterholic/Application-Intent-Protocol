# S04 public scheduling pilot packet

**Preparation only.** The benchmark registry's S04 case is expanded into the
initial and two cumulative change requirements in [requirements.json](requirements.json).
It is independent fictional rehearsal-room scheduling, not a port of an existing
application. This pilot tests only ordinary booking business semantics, not
security, external provider behavior or concurrent stress.

## Implementer handoff (public)

Use only this packet and public product documentation. Implement the initial
phase first. Collect source, installation and run receipts, complete classifications
and initial measurement. Then apply change1 (review workflow), re-run the
initial requirements where still applicable, then change2 (new cutoff) and
measure each increment separately. Do not expose the private test inputs or
expected output to implementers.

Both modes use the same phase rules and data semantics. Native may use AIP's
wire; integration must expose the exact HTTP contract specified here and count
its mapping/gateway code. Use a deterministic test clock/adapter for observation,
never expose an arbitrary client clock in production. This probe specifies
ordered same-time behavior; actual races are separate.

- Time is UTC second precision; interval half-open; bookings must start in the
  future and last at most 120 minutes. Hold expiry is at creation + 15 minutes
  inclusive at the boundary.
- The initial phase confirms a HELD booking immediately. Both later phases
  require the additional approval action before confirmation. Pending occupies
  the room and expires at the original hold deadline.
- Initially and after change1, confirmed cancellation needs at least 10 minutes
  notice. Change2 raises this to exactly 30 minutes. Inclusive cutoff and
  rejection retain immutable details. Confirmed reservations do not expire at
  the original hold deadline.

`public_example_input.json` and `public_example_output.json` are illustrative
small public examples, **not hidden holdout tests** or implementation evidence.

## Reviewer use

The expected trace, held-out inputs, independent reference implementation and
its mutation controls are kept separately outside the public repository under
reviewer custody. The reviewer seals their hashes before implementation; this
packet is not a claim of an approved actual experiment. Before using the
comparison runner, verify the requirement, input, expected-output and
reference archive hashes against separately held reviewer receipts.

Invoke the actual application's public interfaces in an isolated fixture for
each case with the exact case input and test clock settings; normalize observed
outcomes to the specified shape. No observation can infer HTTP status from the
business code. Explicitly capture the actual transport status for integration.

```sh
python3 -m unittest discover -s tools/benchmark_kit/pilots/s04 -v
python3 tools/benchmark_kit/pilots/s04/acceptance.py \
    --expected /reviewer/private_expected.json \
    --expected-sha256 REVIEWER_PINNED_64_HEX_DIGEST \
    --actual /reviewer/actual_observations.json --phase initial --mode native
```

The comparator strictly checks nonempty fixed expected cases and observations,
requires exact expected case IDs, phase/mode, request order, complete field
shapes, values and status. It reports counts and mismatch location only, not
private expected values. Missing, extra, duplicate and malformed actual
observations are not successes; a missing output is a failed attempt in the
parent benchmark ledger, not a reason to reduce the denominator. The public
example is suitable only for validating this runner. The actual application
driver and independently reviewed official installation experiments remain
future work. Do not count reference or runner tests as AIP BENCH-02 evidence.
