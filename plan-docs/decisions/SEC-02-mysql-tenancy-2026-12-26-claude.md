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

## Tenant-bound durable stores (PostgreSQL and MySQL)

Jobs, managed files, event streams and messages are all keyed by an *owner* string derived from the verified principal
(`durable::owner`, `mysql_jobs::owner`). While a tenant is active the owner carries it:
`<owner>|tenant=<id>|actor=<id>` (`spike_v3_write::tenant_ctx::bind_owner`). Everything those stores key or filter by owner
(enqueue idempotency, status, result, cancel, signal, file get/delete, event scan/head, message queues) is therefore per tenant with
no schema change and no per-store filter, and an id from another tenant answers like an unknown id (`WIRE.NOT_FOUND`).

A run queued under a tenant executes inside that tenant's fence: `execute` recovers the tenant and actor from `lease.owner`
(`run_as_owner`) and installs the same request-scoped context a request has, so `ctx.data.*` on PostgreSQL (pool `apply_to`) and
MySQL (`with_tenant_fence`) is fenced, and `check_job_grant_identity` finds the same owner string it stored. A member who left
the tenant meanwhile finds no rows (the membership is checked by the fence for every statement).

Alternatives rejected: a `tenant` column on each store (migration of four tables on two databases and a filter in every query, with
the risk of a missed one); a separate store per tenant.

Still refused with `WIRE.TENANT_UNSUPPORTED`: `/objects/*` (the object ledger requires a 64 hex owner prefix), `/rag*`, realtime
(`/events/subscribe`, `/events/socket`, socket.io), `/operation/stream`, `/privacy/*` and file mounts, and at start `privacy`,
triggers, Mongo and Redis capabilities. Rows made before tenancy was turned on keep the plain owner and are visible only to
requests without a tenant.
