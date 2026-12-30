# Bounded synthetic application references

These declarations are reproducible examples, **not** new public product features or support classifications. Their separately archived reports contain actual native/synthetic HTTP, SQL oracle and explicitly external L4 behavior; running this lightweight compiler check alone does not reproduce those runtime results or promote WBS/release status.

| Declaration | Exact evidence and open boundary |
| --- | --- |
| app04-invite-role-plan.aip | [Invite/role/plan reference](../app04-invitation-role-plan-native-reference-2026-12-25.md); actual 83+89; no real billing, invitation delivery or managed wait. |
| app05-synthetic-collector.aip | [Collector reference](../app05-bounded-synthetic-collector-reference-2026-12-25.md); actual external L4 recovery/guard, no generic scheduler. |
| app06-observed-stream.aip | [Observed stream reference](../app06-observed-stream-reference-2026-12-25.md); actual 31 synthetic stream checks, no real AI or managed worker. |
| http12-local-delivery.aip | [Local synthetic delivery reference](../http12-live-local-delivery-operational-reference-2026-12-25.md); actual 55+39, no real provider or managed delivery. |

Three source-derived reference declarations have been retired from the active tree. Their historical evidence is retained in the pre-retirement [repository snapshot](https://github.com/winterholic/Application-Intent-Protocol/commit/2a2ecb6ad1b143679172a24ff20ab221cbd576da), not interpreted as new product acceptance. Independently authored product fixtures replace their bounded technical checks:

- [Environmental survey priority](../../1.0-product-standard/evidence/CLEAN-02-independent-survey-priority.md): deterministic public ordering, visibility, filtered counts and pagination.
- [Archive intake](../../1.0-product-standard/evidence/CLEAN-02-independent-archive-intake.md): one-time admission, concurrent physical capacity, deletion and replay, public count/sum.

- [Expedition catalogue](../../1.0-product-standard/evidence/CLEAN-02-independent-expedition-public-count-replacement.md): UUID visibility, explicit public count with private raw rows, stable ranking/cursor, role changes across two instances and archival. Its former source-derived sample remains in the [pre-retirement repository history](https://github.com/winterholic/Application-Intent-Protocol/commit/00e178d39be332422498978378887f1c23f77d95); original app/worker proof remains separate.

Those fixtures run in the existing native semantic workflow, not the compiler-only script below. Original application replay is not implied. The remaining four declarations pass the compiler-only check on the current linked product CLI; zero failures, no required workers.

Optional compiler-admission regression from this directory:

```sh
node check.mjs /absolute/path/to/aip
```

This executes only the ordinary `aip service check --for-postgres-init` on every `.aip` declaration and requires the no-worker fixture contract. It neither starts PostgreSQL nor executes business operations. Nonzero exit indicates an actual declaration check failed or now requires a worker; inspect the source and evidence rather than bypassing admission. Runtime reproductions require their recorded local disposable environments and exact fixtures.

Actual regression receipt: all six sample declarations passed this command using both retained cd1 and independently tree-verified 0beaa6c exact-source CLI build; normalized compiler results identical. A separate deliberately invalid scratch declaration exits 1 and absent binary argument exits 2. No runtime/worker coverage is implied.

After the HTTP12 fixture was added, retained native admission check passed all seven fixtures, no required worker. The earlier exact-current built CLI receipt covers the original six; actual HTTP12 separate native runtime receipt is above.
