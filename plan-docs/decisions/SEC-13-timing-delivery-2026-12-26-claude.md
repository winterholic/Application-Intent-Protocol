# SEC-13 timing measurement in Linux CI and delivery through a local gateway

Date: 2026-12-27. Supersedes the line "지연 시간 차이는 측정하지 않았다(한계)" of `SEC-13-identity-verification-2026-12-26-claude.md`: equal-path timing was measured from 2026-12-26 evening, and this record makes the measurement a dedicated, recorded CI step.

## Problem

Two residuals were open: the enumeration timing channel (a caller comparing `/verify/start` and `/verify/confirm` latency across a fresh destination, a destination another account holds, a repeat inside the resend floor; and a wrong, locked or absent challenge) had medians compared inside a larger test run with 30 rounds and no recorded numbers, and the delivery gateway had only been proven against an in-process webhook receiver.

## Chosen design

1. Timing. The same server paths are timed interleaved (every round runs all paths once, so drift hits them alike). The verdict has two parts: every pairwise median difference within `max(12 ms, 35% of the slowest median)`, and, when at least 100 rounds were taken, the 99% bootstrap interval (2000 resamples, fixed seed) of every pairwise median difference inside the same band. A statistically invisible difference therefore does not pass merely because the sample was noisy. Confirm rounds set the guess budget column directly so that the real budget of 10 does not cap the sample count; the timed request is the real HTTP call.
2. Dedicated step. `worker-jobs-linux.yml` runs the timing tests alone (`--test-threads=1`, `AIP_TIMING_ROUNDS=200`) after the rest of `privacy_http`, which skips them. The numbers (per path n, median, p10, p90, min, max, every pair's difference and interval, tolerance, runner os/arch/cpus) are written as JSON (`AIP_TIMING_EVIDENCE_DIR`), uploaded as the artifact `sec13-timing-evidence-<run id>` and printed to the step summary by `tools/sec13_timing_summary.py`, which fails when no evidence exists.
3. Slowed negative control on the real stack. A deferred constraint trigger on the delivery table sleeps 80 ms and fires only for the request that actually commits a delivery, because the suppressed paths roll their savepoint back and PostgreSQL drops the queued trigger event. No production code changes. The control asserts the measurement fails, that the slowdown sits on the fresh path (at least 60 ms above both others), and that after dropping the trigger the same measurement passes again. The earlier synthetic control (`the_latency_comparison_detects_a_slower_path`) stays.
4. Delivery. The reference gateway of the tests verifies the Standard Webhooks signature, hands the code to an SMTP relay (a minimal client in the test that checks every reply code) and answers 502 when the relay refuses. CI's Mailpit service gets its SMTP port mapped; the test reads the mail through Mailpit's HTTP API, takes the code from the message body, checks it equals what the server issued, and confirms with it. A refusing relay leaves the delivery `UNKNOWN` (the existing operator `resolve-delivery` path), nothing reaches the mailbox, and the caller's answer is unchanged. `AIP_REQUIRE_MAILPIT=1` in CI makes a missing sink a failure instead of a skip.

## Alternatives rejected

- Rank-sum significance testing: with 200 samples it flags sub-millisecond real differences that no observer can exploit, so it would fail on harmless noise or be loosened until meaningless. An equivalence band with an interval on the effect size says what is claimed.
- Slowing a path with a test-only hook in production code: the control would prove the hook, not the server. The trigger changes the database only.
- Sending through Mailpit's HTTP `send` endpoint: it does not exercise a mail wire protocol; SMTP does.
- A real provider account: forbidden for this work and not reproducible in CI.

## Compatibility

No change to the served routes, configuration, schemas or answers. Test fixtures only, plus CI wiring (SMTP port mapping, one step, one artifact).

## Security

The measurement drives only the local test server and a disposable schema. Mail addresses in the test are `@example.test`. Trigger and function live in the disposable infrastructure schema and are dropped by the test.

## Residuals

- A real SMS or e-mail provider is not exercised: provider-specific latency, rate limits, deduplication and bounce handling are not proven. The webhook contract (signature, `webhook-id` dedupe, 2xx/4xx/5xx classification) is.
- The timing evidence is same-host. Network jitter between a remote caller and the server is larger than the measured differences, which bounds what an attacker can see but is not itself measured here. The floor `min_response_ms` (default 150) is the production mitigation.
