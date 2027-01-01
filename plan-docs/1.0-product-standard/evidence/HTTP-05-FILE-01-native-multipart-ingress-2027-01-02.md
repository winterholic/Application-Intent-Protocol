# HTTP-05 / FILE-01: bounded native managed file FormData candidate
Base: exact main c11fd16e. Source-only; no compile or execution claim.

Actual source uses the existing /files/put transport route and canonical
durable request, one opt-in configuration flag, existing declaration and
runtime readiness gate, exact shared file size constant unchanged in value.
No unbounded multipart streaming, general custom route, alternate storage,
new auth authority, or file lifecycle implementation. Preserve old defaults,
canonical JSON and object storage paths. MySQL canonical decoder also uses
the shared pre-existing byte bound; no live MySQL proof claimed.

Proposed verification in official locked wrapper:
* cargo test --locked --manifest-path spikes/spike-v6-transport/Cargo.toml --lib multipart_ingress::tests
* cargo test --locked --manifest-path spikes/spike-v6-transport/Cargo.toml --test multipart_managed_fixture
* cargo test --locked --manifest-path spikes/spike-v6-transport/Cargo.toml --test multipart_managed_auto -- --ignored
* cargo test -p aip-service multipart_configuration_tests (plus existing config rejection suite)

Fixture native test deliberately configures the existing trusted synthetic
local test-only worker profile; it never enqueues a job or invokes worker
business code. This is separate from production default Auto: the explicit
Auto test retains Auto and cannot use a fallback. A host refusal is not a
pass. Both test real native HTTP plus disposable PG, exact compiled facts,
real persisted principal and deployment fence, exact bytes/canonical replay,
owner and quota, file policy, unavailable scanner quarantined state,
delete/cleanup and absence opt-in. Parser controls reject malformed,
duplicate/missing and over-size before storage. Existing tests unaffected.

All new unit/native fixture/Auto/configuration and MySQL verification
NOT_RUN. No checklist or RC upgrade, no production.

Reapplied only this candidate delta (66188b1b) to exact main109fd9e08bc84baecbe8539c6afc9295789d4884, retaining actual accepted REST/OpenAPI, bounded scheduler and earlier locked wrapper entries. New multipart tests still NOT_RUN; second group verification is not multipart evidence.
