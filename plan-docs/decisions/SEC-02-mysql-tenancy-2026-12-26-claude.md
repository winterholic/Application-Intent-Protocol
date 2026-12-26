# SEC-02 on MySQL: tenant fence in the adoption views (2026-12-26, claude)

## Problem

SEC-02 (automatic tenant isolation) was PostgreSQL only: the fence is row-level security. MySQL has no RLS, and a `tenancy` section
on a MySQL deployment was refused with `TENANCY_UNSUPPORTED`. The founder approved implementing the recommended designs as public
contracts; this closes the MySQL half with the same attack matrix.

## Chosen design

MySQL deployments are always adopted external tables served through engine views in the AIP (meta) schema. Every statement the
adapter generates names those views (`Dialect::MySql.table`), so the views are the adapter's one choke point and the MySQL analogue
of a policy.

- `aip service tenancy enable` (migration role) replaces the view of each scoped resource with
  `... WHERE <owner> = CAST(aip_tenant() AS UNSIGNED) AND EXISTS(active membership of aip_actor() in aip_tenant()) [AND each scoped
  reference points into the same tenant] WITH CASCADED CHECK OPTION`. The membership test is evaluated by the database for every
  statement. `WITH CHECK OPTION` makes an INSERT or UPDATE that would put a row outside the active tenant (foreign owner, owner
  change) fail with 1369, which the write path reports as `WIRE.TENANT_FORBIDDEN` (the same code as PostgreSQL).
- Views cannot read user variables, so two stored functions (`aip_tenant()`, `aip_actor()`, `NO SQL`) return `@aip_tenant` and
  `@aip_actor`. The adapter sets both on every connection it leases (`MysqlDriver::with_tenant_fence`, including fenced
  transactions) from the request-scoped context the transport binds after it checked membership (`spike_v3_write::tenant_ctx`, the
  cell PostgreSQL uses too). A request without an active tenant sets both to NULL explicitly: no variable, no scoped row.
- The membership of `x-aip-tenant` is resolved before binding through a `Membership` trait on `Infrastructure` (MySQL answers from
  its own pool; PostgreSQL keeps its pool path). Refusals are identical for unknown tenant, revoked member and stranger.
- The idempotency principal key carries `:tenant:<id>` on MySQL as on PostgreSQL, so a receipt never replays across tenants.
- Startup check (`mysql_tenancy::verify`, also `tenancy status`): a seal function holds sha256(declaration, view check option,
  security type and stored definitions); the live definitions are re-read and compared, and the two functions are probed by
  behavior (a function body is visible only with SHOW_ROUTINE). A missing, replaced or modified fence, or a runtime role without
  `EXECUTE`/`SHOW VIEW`, stops the start (`TENANCY_NOT_READY`) and names the missing grant.
- `disable` puts the plain views back and drops the functions. Existing app facts, digests and the adoption `ddl_digest` are
  unchanged: the fence is installed by a separate operator command, not by `adopt-external`.

## Alternatives rejected

- Predicates only in generated SQL: every planner and the worker callbacks would need to remember them; a missed path leaks. The
  view is applied by the database for any statement through it, and the hand-written-SQL test proves it.
- Triggers on the business tables: the business tables are the customer's and never altered by AIP.
- Per-tenant database users or schemas: not compatible with adopted tables.

## Compatibility

No change without a `tenancy` section. The PostgreSQL model, wire codes and SDK header are unchanged. `Model::validate` still
refuses `externalStorage` for PostgreSQL; `validate_external` is its MySQL counterpart with the same closed-world rules.

## Security notes and limits

- The fence guards every AIP-generated path. An attacker with the runtime account's raw SQL can read the business table directly
  (INVOKER views); the account must not be handed to untrusted code, as for the PostgreSQL GUC.
- A plain MySQL SELECT is a REPEATABLE READ snapshot: a revocation is seen by reads at the next request, by locking reads and
  writes at the next statement.
- A scoped self reference cannot be a subquery of its own updatable view (1093); the planner's existence check reads through the
  fenced view instead.
- Jobs, files, messages and events on MySQL under tenancy: see the SEC-02 tenant-bound transports decision.
