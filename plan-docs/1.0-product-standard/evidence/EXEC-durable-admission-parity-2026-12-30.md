# Durable admission ownership and adapter parity — 2026-12-30

Implementation checkpoint for common execution ownership and backend parity. No release acceptance or checklist promotion. Base 14bcdbb27eeb3a7e685219f53013b21256ee0fd8. Implementation a489d8d58bea8951ec6ff4d4c3614fda7969bfc0, live regression additions 7a8e38051407557df160ed217bf528d2888fd080, formatting ce8d4825f3e7722bf74025d53b3fa2f03f0b13bb.

## Findings and changes

Job and workflow enqueue, message enqueue, job claim, message claim/nack, job output validation, and job retry deadline budget were independently implemented in PostgreSQL and MySQL/MariaDB. Existing PG rejection of NUL in JSON strings/keys and run fields had no equivalent in several MySQL paths. MySQL job finish only converted size failures to terminal results, not deterministic invalid outputs. Workflow parent trace IDs lacked preflight on either adapter.

The shared durable_admission module owns these checks, JSON encoding/digests, size bounds and budget. Both stores use it before SQL; MySQL finish_or_fail_oversized now uses the existing output_failure_code classifier. Normal payload digests, existing job key hash encoding, stored states, retry SQL, locks/fences, actor/identity semantics and workflow-specific rules remain unchanged. Invalid output still requires a live fence to settle and cannot be treated as a transient database failure. Both stores retain existing message owner byte limits (PG 512, MySQL/MariaDB 255) explicitly because the InnoDB indexed column boundary differs. No physical schema, contract fingerprint, DSL, release or CI trigger changes.

## Verification (actual)

Disposable Vercel sandbox with Rust 1.101.0, C toolchain and locked dependencies. 
- a489d8d: cargo check --locked -p aip-cli --features mysql: passed, 1m12s (compile check, not executable link or live DB).
- Initial cargo test stopped because strict-db requires explicit DSN. Retried with the documented AIP_TEST_NO_DB=1 mode for unit tests only, without changing the guard.
- a489d8d: cargo test --locked -p aip-execution --lib durable_admission::tests: 9/9; jobs:: 3/3; messages:: 2/2; workflow:: 11/11. Total 25 distinct targeted Rust unit tests. New tests exercise existing JSON bytes/digests, UTF-8 serialized-byte boundaries, nested NUL, identity, lease/priority scope, workflow-specific policy, terminal classification, owner limits and retry budget.
- 7a8e380: AIP_TEST_NO_DB=1 cargo check --locked -p aip-migrate --features mysql --test mysql_jobs --test mysql_workflows: passed, 16.84s. New live tests cover key preservation, invalid output terminal/stale lease and workflow parents. These compile but were not executed against MySQL/MariaDB.
- Final formatted Git tree 261206479b164892bd0d2f4699fc1a958ed89daf exactly matches sandbox git write-tree. git diff --cached --check passed; reran new unit tests 9/9 (same tests, not additive). Pinned rustfmt used for all changed Rust files. Whole workspace cargo fmt --all --check still reports unrelated historical engine files (e.g. engine/aip-codegen/src/python.rs, engine/aip-dev-checks/src/lib.rs, engine/aip-read/src/plan.rs, engine/aip-transport/src/durable/workflows_admission_tests.rs); no broad formatting sweep performed.
- Added one PG live workflow regression; no PG live suite execution or PG integration test compile in this increment. Sandbox package repository had PG18/MariaDB11.8 rather than required PG17/MySQL8.4/MariaDB11.4. No production services or DB touched.

## Remaining

Adapter SQL behavior, actual lease/retry/idempotency concurrency and all-feature executable build need dedicated database environments and fixed-SHA release verification. No claim of complete backend parity. Existing historical asset dependencies and separate engine workspace identities remain. Checklist remains 3 DONE, 19 IN_PROGRESS, 81 BASELINE_REVIEW, RELEASE_BLOCKED.
