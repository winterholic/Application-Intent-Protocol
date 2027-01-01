# RC-03 — full-mode evidence verifier regression correction (2027-01-01)

Scope: pure local verdict helper, not a real soak, Worker, DB, release or acceptance-status result. Base commit `7aef9629dc189147f98bfa51ad4e3cd60ea72765`, tree `1b8ffa1757cb0dfc01200df58e5f6a4b8b88228a`.

The RC G7 requirements in 06-RELEASE-GATE require a measured full run; the existing full profile has six latency bounds, a job-settlement bound, and uninterrupted A/C memory and descriptor growth. The actual harness always exercises API and job lanes in full mode (jobRatePerS=2). Previously the helper passed missing or fewer than 20 samples, even when an available p99 exceeded the bound, and treated a null growth result as success. This permitted a synthetic full verdict to be green without the measured evidence.

The existing threshold of 20 and all bounds are unchanged. Full mode alone now requires an integral count of at least 20 and a finite nonnegative p99 for each declared latency and settlement measurement. The uninterrupted A/C growth check requires finite nonnegative observations and a non-null finite result using the same growth algorithm and minimum sample calculation. Missing evidence is an explicit failed existing check; existing check names remain. Self-test short-window exemptions, optional B short epochs, optional harness memory, latency drift observation conditions, sampling cadence, fault-window/error classification and all other checks remain unchanged. The DB sampler may omit individual connection/queue measurements when a DB fault interrupts sampling; this correction does not change that behavior or claim complete DB sample coverage.

Actual test-first and candidate commands, run with Node 24.24.0:

```
node --test product/tests/long-soak-lib.test.mjs
```

- Original synthetic reproducer: seven separate corruptions appeared green, including missing latency, n=19 with high p99, null p99, missing/empty job-settlement measurements, absent A samples and absent DB connection measurements. SHA256 `72f1c6e056a372d7b31dd8703b9dbcb87983a0b833c72fa72f3bf92a2cd7f732`.
- Test-first against unchanged helper: 17 tests, 15 pass / 2 fail / 0 skip. SHA256 `197a558a4b5ec67f32bc71c7574c548548aa15512c527e3c5769409f0151da0c`.
- Candidate: 17/17 pass, 0 fail/skip. SHA256 `6358cc73a30bae9d0f8415bbcc8dee86acde34ca687f979d00d0a499d132692e`.
- New cases exercise every six latency lanes and settlement against absent, null, short, fractional-count, nonfinite and negative measurements; exact count and latency bound positive controls; both A/C absent/short/invalid observations; self-test exemptions and optional B/harness RSS positive controls. All original 14 tests remain.

RC-03 full mode still NOT_RUN in this environment (actual duration, both databases, real Worker and fault infrastructure are independent prerequisites). No synthetic case constitutes a soak or release result; no prior historical receipt or acceptance status changed.
