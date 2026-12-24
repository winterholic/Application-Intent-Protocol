# JOB-08 / OPS-06 — job receipt validation after catalog invalidation (2026-12-24)

Pinned input main `027da49bbb7a34e68d7685a61c9664d869aea949`. The actual Python SDK and its existing scripted-transport tests exposed a receipt-validation downgrade: after successful typed durable capability discovery, a failed refresh empties the catalog. A pinned-fingerprint status/cancel path could then misclassify that invalidated catalog as the never-discovered legacy case, accepting a run without the required operation or attempt. An invalidated catalog following renewal and a reentrant lookup during refresh exhibited the same gap.

The existing discovery policy intentionally discards stale descriptors on refresh failure/credential renewal; retaining old descriptors is not the fix. Once discovery has been requested, job status/cancel/wait must refresh invalidated capabilities before dispatch. If refresh fails again, no job operation is sent. Same-generation reentrant discovery refuses before dispatch; generation ownership prevents an obsolete refresh from clearing a newer generation's guard. Successful undiscovered-pinned/descriptorless legacy responses remain compatible; no wire, generated contract, DSL, retry count, accepted state, or server schema changes. No automatic mutation retry is introduced.

## Executed evidence

```sh
PYTHONDONTWRITEBYTECODE=1 python3 product/tests/python_sdk_test.py -k job_lookup
PYTHONDONTWRITEBYTECODE=1 python3 product/tests/python_sdk_test.py
```

Python 3.12.16: new regression source against unchanged SDK produces 8 failing subcases (expected refusal missing). Fixed SDK: 6 focused tests PASS, full SDK protocol suite **105/105 PASS**. Cases cover transient and malformed refresh, both status and cancel, repeated failed refresh before dispatch, session renewal, reentrant transport, existing typed/untyped receipts, valid request ID and retry guidance on malformed replies.

The unmodified TypeScript managed-job and job-cache suites also passed **50/50** on Node 24.24.0:
```sh
node --experimental-strip-types --test spikes/spike-v6-transport/client/jobs.test.ts spikes/spike-v6-transport/client/job-cache.test.ts
```
This is portable cross-language regression evidence, not live transport parity.

The test transport is scripted except the preexisting local loopback HTTP suite. It does **not** execute a durable job store or imply live DB/provider proof, release qualification, or all retry/DLQ acceptance cases. JOB-01/02/03/04/05/06/07/08/09/10/11/12 and OPS-06 acceptance remain tracked by the canonical WBS; no DONE flags are changed here. Multi-job workflow persistence, cross-instance recovery, provider reconciliation, real authorization and queue behavior still need their specific evidence.
