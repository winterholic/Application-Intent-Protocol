# G-02 exact current engine static gates and distinct runtime acceptance

Exact source 0beaa6cc04ffb3708262b838d9d5e4e1b325fad1 full Git tree d45f800dd58e4cafb4d70cf6bb29ecec6f89af17, independently hash-verified unchanged after checks. Later main changes are evidence/reference-tool docs, not Rust product behavior. Rust1.98.1/Clippy0.1.98, locked/offline, explicit synthetic dedicated PG test DSNs and own isolated TMPFS cluster, no external workers/real accounts. Actual seven excluded engine `cargo clippy --manifest-path spikes/<engine>/Cargo.toml --all-targets --locked --offline --target-dir <owned cache> -- -D warnings` commands all exit0:
- spike-v1-fixture
- spike-v2-read
- spike-v3-write
- spike-v4-worker
- spike-v5-sdk
- spike-v6-transport
- spike-v11-dev-checks

Combined with earlier exact full Rust fmt; strict workspace lib/bin; auth/migrate/service all-target; PoC runtime all-target; MySQL migrate/service/CLI all-target; crypto all-feature Clippy, **all 13 static stages of the current tools/verify.sh lint section succeeded** (separate command runs, not an assertion of full verify.sh runtime success). Actual current CLI build and direct native PG identity/namespace/quoted migration/SDK generation proof in [exact source build receipt](g02-exact-current-workspace-build-clippy-core-2026-12-25.md); current portable113 and broker module18 separate. No actual MySQL/broker/provider or worker process was launched during lint. Own test PG stopped/data removed. Archive 5,131 bytes SHA256 4f1e8cb021c4a7c52b248d872354be5f5287384c3e62c1ff9e1ccd7f3340e128 contains all seven actual logs/exit, guard, test DB and tree proof.

## Remaining targeted runtime regression, not release-wide task inflation

Original G-02 ten stabilization bundles include managed nested grants, worker job/effect settlement, retry, cancellation and uncertain commit, in addition to already confirmed compiler/CLI/scalar/direct PG/SDK work. Known previous managed runtime startup refused at mandatory worker isolation before the business tests; this does not authorize removing isolation or claiming runtime success. The next executable unit needs an environment supported by the existing **default managed worker isolation**, real disposable PostgreSQL and normal explicit test DSNs, existing Rust/Node/Python dependency matrix. Do not pass a flag to relax isolation or use a direct Store test in place of a worker. If startup fails, retain exact log and distinguish NOT RUN product acceptance from a business failure.

Suggested existing exact targeted test families (inspect and pin against the future actual current commit; use ordinary official harness/config, explicit isolated test DB):
- `spikes/spike-v4-worker`: startup/worker_bootstrap, ctx_deadline, write_send_deadline, write_ctx_key_and_rejection, write_isolation, native_capabilities, actual nested/authorized declared reads and effects. Keep source and worker process cleanup receipts.
- `spikes/spike-v6-transport`: durable_job_commit_loss (three ACK/withheld/before-commit cases), job_breaker, job_retry, job_data, durable_cancel_settlement, v8_auth/product_auth and actual delegated scoped extension/effect routes. Do not count existing direct Store/classifier evidence as actual managed settlement.
- Current RT02 retained-event `realtime` suite requires the existing event-access worker and generated fingerprint. Current ordinary direct owner /events/read and SSE actual NOT_AVAILABLE is the separately verified gate; positive disconnect, expiry, revoke and cursor recovery must be measured in a supported worker run.
- Managed file/positive jobs/events full TS/Python same-fixture parity for OPS06 likewise requires the supported worker route. Current direct query parity is green; no-worker file refusal is expected.

Use fixed source tree/commit, command, runtime/adapter versions, owned DB proof, raw exit/test/negative result, independent SQL/effect oracle, cleanup and exact supported contract classification. No production action, no real user data, no publication or release. Original G02 remains IN_PROGRESS until its named positive managed regression is verified; release remains blocked and other WBS rows retain their own criteria.
