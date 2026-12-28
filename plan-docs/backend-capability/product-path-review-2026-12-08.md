# Product-path, security and extension boundary review

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

2026-12-08. Current source inspection; not release authorization. The 11/21 audited 19-feature support table, historical 105-feature matrix, and 126-task execution backlog are distinct denominators.

## G-03/G-04: route and evidence classification

| Feature | Actual path / scope | Classification / evidence |
|---|---|---|
| Standard product | crates/aip-cli/src/main.rs Cmd::Service → aip_service::execute → product compiler/runtime and generated bindings | Audited `aip service` path; exact support scope in product/SUPPORT.md |
| Core IR | root check/core/ddl/ir/explain/contract/gen-ts; run/migrate/rekey/token require poc-runtime | PoC, not a product support claim |
| PostgreSQL read/write | product declarations, spike-v2-read, spike-v3-write, spike-v6-transport, spike-v5-sdk | Historical real PG17 support; newer report/relationship/aggregate candidates require their specific tests |
| MySQL 8.4 | aip-service mysql_service/mysql_auth, aip-migrate adapter-owned metadata, mysql feature | Separate adopted-schema feature build; not default release bundle; historical real HTTP slices not full parity |
| Durable jobs/files/events | product/MANAGED-EXECUTION.md; PG and separately enabled MySQL slices | No inference of room membership ACL, provider exactly-once or DB-free runtime |
| External brokers | external-brokers feature | Separate Linux/real broker checks; not default release |
| Encryption | aip-crypto provider/cell, aip-execution sealer/opener/rekey, aip-service encryption_runtime | Engine and inventory candidates, listener activation and operational rekey gate closed |
| Resource-free operation | product/EXECUTION.md and operation-only service tests | Historical synchronous operation path exists; durable job-only declaration and runtime still needs explicit evidence |
| PoC delegation/consent | .aipoc CMS tests and Core runtime | Not product capability |

SUPPORT and README now distinguish stale historical wording from candidate implementation. No support status changed. LIMITS E8 still documents the older array limitation; List contract work is a candidate, not a general resource array declaration. Compatibility document path product/COMPATIBILITY.md was not found; do not create a parallel authority. Existing SDK and MANAGED-EXECUTION/INFRASTRUCTURE scope is retained.

## G-06: matched comparison protocol

Use existing sources.md official reference links (Spring integration/Actuator, Django tasks, FastAPI background tasks/WebSockets, NestJS queues). Additional reference targets for the paired baseline: Spring Data JPA locking, Django ORM transactions, SQLAlchemy session/transaction documentation (separate library, not FastAPI core), NestJS database integration with TypeORM (separate package), Celery/BullMQ (separate runtime). Freeze versions and archive references when actually implementing the comparison. No framework installation or new external source verification in this pass.

| Unit | Identical input and starting state | Output/DB oracle | Failure / permission oracle |
|---|---|---|---|
| Storefront checkout | Customer, products A/B with seeded stock, qty 3/2, fixed key | total 700, two lines, exact stock delta, one order | wrong owner, insufficient second line rolls back, repeated key once, concurrent oversell prohibited |
| SaaS task edit | Same tenant creator with expected version; other tenant/viewer | one patch, version +1, omitted values unchanged | stale version conflict, cross-tenant deny, viewer deny, no DB change |
| Community visibility | Same seeded owner/other user and private/public posts | same rows, field projection, cursor order | no hidden row or field leak, no forged author |
| Durable external effect | Same request/key, known provider response, simulated uncertain response | receipt and business state, bounded retries | no blind duplicate on unknown outcome; distinguish unsupported behavior |

Reuse the existing APP-09 inventory, count identical workload plus tests; compare framework core versus plugins/external workers explicitly. No code-reduction claim without matched implementations.

## SEC-07: delegation

The product principal binds issuer/subject to actor; owner scope includes revocation generation. Core CMS has separate impersonation evidence (additional-capabilities.md), not transferable to the product. Option A: keep administrative actions as explicit role-checked transitions/jobs; log acting principal and target separately. Option B: new narrowly scoped, expiring delegation grant with real actor/subject pair, audience, operation/resource bound, revocation, no onward delegation, and audit. Option C: broad impersonation is rejected because it collapses accountability and risks private data export/reset. A is current safe default; B needs approval and end-to-end policy/SDK/audit work. Acceptance: cross-tenant target denied, expired/revoked grant denied even in queued job, no re-delegation, cannot use grant for password change/private export unless separately approved. No grant API introduced.

## SEC-09: encryption

LocalProvider checks bounded specs, unique key IDs, active key presence, protected non-symlink regular key files, and AEAD context binding. encryption_runtime verifies normalized declaration and physical PG inventory, but rekey_operational_inventory_verified returns false deliberately. Caller inventory_complete cannot open the gate. Existing tests include missing target, wrong scope FK, nonunique ID and public execute_rekey gate. Options: keep disabled while testing isolated engines; or activate only with approved definition/deployment inventory, live catalog and rotation/restore evidence. Do not activate by removing the false predicate. Required negative cases: unavailable old KEK, ciphertext swap across scope/row/field, partial inventory, interrupted rekey, stale lease, backup restore with old keys, authorization and field-policy rejection, unsupported search/index/extension combinations. Current exact-SHA live encryption tests not rerun.

## SEC-13: mailbox challenge scope

This is not only a PoC: MySQL feature credentials/mail config and mysql_auth implement authenticated mailbox code, reset token, password change and session revocation. MysqlAuthChallenges stores purpose-scoped digests, uses DB clock and locks guesses in transactions. Original mail code supports both confirmation and password reset exchange by design. 05453f86/4c73d651 scope failed-delivery cleanup to subject, purpose and matching digest; previously clear(subject) could remove a concurrently issued different code or unrelated reset token. 5be570da adds a real MySQL test source covering stale/new challenge, other purpose and subject. This is a narrow race mitigation, not a unique issuance generation: same six-digit code collision is still possible. Provider response loss, resend/attempt limits across reissue, low-entropy offline digest resistance, target-email changes and purpose separation remain review items. Prefer external IdP flow where possible; a generic first-party challenge contract would need keyed digest, issuance generation, destination/actor/purpose binding, bounded resend and durable delivery outcome. No schema or public contract change; tests not executed here.

## EXEC-10/12: lifecycle and algorithm boundary

Reuse native policy/validation, error registry, trace/metric, idempotency and declared worker ctx instead of arbitrary request interceptors. Option A: built-in lifecycle metrics and typed operations (no hooks). Option B: narrowly typed prevalidation/post-commit observation hook, only with deterministic ordering, no side effect in validation, no mutation of actor/fingerprint/authorization, separate durable receipt for external effects. Generic arbitrary middleware over the transport rejected. Design only; no new hook.

For special algorithms keep L4 code in approved server-controlled dependency paths, declared input/output and ctx, bounded deadline and cost. Linux Bubblewrap and macOS Seatbelt existing isolation must remain enabled for untrusted code; env_clear and no direct network, no broad host mount. Alternatives: pure deterministic library in isolated worker (small transform/recommendation); separately deployed approved service via named HTTP (large ML/accelerator, explicit external effect). Avoid host shell/credential access or dynamic dependency installation. Acceptance: pinned package and artifact, small deterministic oracle, invalid input/zip expansion, memory and timeout, cancellation cleanup, denied files/network, no secrets in output/log. Actual image/ML package execution not performed in this environment.

## Evidence

4234e233: 13/16 workflows completed successfully (historical application evidence (retired; not current proof) remaining/PostOrder, service, SDK, DB, object, brokers, concurrency, Linux/macOS, cgroup, deployment, packages). Dependencies failed; Verify and release gate cancelled. Current auth and matrix changes require new CI. No release, encryption activation, delegation or SDK wire changes.
