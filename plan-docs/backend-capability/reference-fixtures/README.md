# Bounded synthetic application references

These declarations are reproducible examples, **not** new public product features or support classifications. Their separately archived reports contain actual native/synthetic HTTP, SQL oracle and explicitly external L4 behavior; running this lightweight compiler check alone does not reproduce those runtime results or promote WBS/release status.

| Declaration | Exact evidence and open boundary |
| --- | --- |
| app01-merrivoo-ranking.aip | [Source-derived ranking](../app01-merrivoo-public-ranking-reference-2026-12-25.md); actual 39 native assertions; distinct public count/order, not the original application or private ranking. |
| app01-merrivoo-ticket-delete.aip | [Ticket/delete reference](../app01-merrivoo-ticket-delete-reference-2026-12-25.md); actual 73 native assertions; prebound synthetic actor, source replay/auth non-parity. |
| app02-facereview-ranking-admin.aip | [Ranking/admin reference](../app02-facereview-ranking-admin-reference-2026-12-25.md); actual 40+95; original ranking comparator L4 only, no real managed recommendations. |
| app04-invite-role-plan.aip | [Invite/role/plan reference](../app04-invitation-role-plan-native-reference-2026-12-25.md); actual 83+89; no real billing, invitation delivery or managed wait. |
| app05-synthetic-collector.aip | [Collector reference](../app05-bounded-synthetic-collector-reference-2026-12-25.md); actual external L4 recovery/guard, no generic scheduler. |
| app06-observed-stream.aip | [Observed stream reference](../app06-observed-stream-reference-2026-12-25.md); actual 31 synthetic stream checks, no real AI or managed worker. |
| http12-local-delivery.aip | [Local synthetic delivery reference](../http12-live-local-delivery-operational-reference-2026-12-25.md); actual 55+39, no real provider or managed delivery. |

Optional compiler-admission regression from this directory:

```sh
node check.mjs /absolute/path/to/aip
```

This executes only the ordinary `aip service check --for-postgres-init` on every `.aip` declaration and requires the no-worker fixture contract. It neither starts PostgreSQL nor executes business operations. Nonzero exit indicates an actual declaration check failed or now requires a worker; inspect the source and evidence rather than bypassing admission. Runtime reproductions require their recorded local disposable environments and exact fixtures.

Actual regression receipt: all six sample declarations passed this command using both retained cd1 and independently tree-verified 0beaa6c exact-source CLI build; normalized compiler results identical. A separate deliberately invalid scratch declaration exits 1 and absent binary argument exits 2. No runtime/worker coverage is implied.

After the HTTP12 fixture was added, retained native admission check passed all seven fixtures, no required worker. The earlier exact-current built CLI receipt covers the original six; actual HTTP12 separate native runtime receipt is above.
