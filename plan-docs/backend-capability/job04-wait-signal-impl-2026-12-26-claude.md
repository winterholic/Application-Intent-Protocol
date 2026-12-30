# JOB-04 durable wait and signal: implementation evidence (2026-12-26)

Design: [decision record](../decisions/JOB-04-wait-signal-2026-12-26-claude.md). Product text: `product/MANAGED-EXECUTION.md` ("신호 대기"), `product/SDK.md` (`jobs.signal`).

Source SHAs on main: `ba43e37b` (wait/payload/allow syntax and facts), `65a44a84` (PostgreSQL wait state, `/jobs/signal`, signer authorization, expiry), `8f7c23e4` (TypeScript `client/jobs.ts`/`transport.ts` and Python `aip_sdk` `jobs.signal`), `d35b802a` (MySQL), `1bbf0be3` (CI).

Executed locally:
- `spikes/spike-v6-transport` `--test workflow_signals` -> `3 passed` against real PostgreSQL: approve then continue, unauthorized signer and unknown run/signal both `WIRE.NOT_FOUND`, extra payload field `WIRE.BAD_VALUE`, replay (`replayed:true`), same key with other payload `IDEMPOTENCY_MISMATCH`, second key `CONFLICT`, timeout `WIRE.DEADLINE_EXCEEDED`, late signal `NOT_FOUND`, restart while waiting, deployment change `DEPLOYMENT_CHANGED`.
- `node --test spikes/spike-v6-transport/client/jobs.test.ts` -> `57 passed` (before the last rebase); `python3 -W error::ResourceWarning -m unittest product.tests.python_sdk_test` -> `147 OK` locally (CI runs only `PythonSdkTest -k signal` in the worker workflow because the codegen tests need mypy).
- MySQL: `mysql_workflows` store contract (MySQL 8.4 and MariaDB 11.4) and `mysql_workflow_e2e` through the real service (unauthorized owner `NOT_FOUND`, restart while waiting, accept, replay, key mismatch, conflict, timeout, late signal).

Limits: the signal route has no rate limit beyond the global request limits; a denied signer cost is one authorization query. The signer-policy refusals are intentionally indistinguishable, so a legitimate client cannot tell "not allowed" from "no such run". No Redeploy e2e on MySQL (PostgreSQL covers it).

Acceptance: ledger decision; this file records implementation and executed verification only.
