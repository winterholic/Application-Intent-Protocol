# EXEC-08 잔여: job status의 업무 거절 사유 구현 증거 (2026-12-27)

설계 결정: [EXEC-08-job-rejection-status-2026-12-27-claude.md](../decisions/EXEC-08-job-rejection-status-2026-12-27-claude.md). 이 문서는 실행한 검증만 적는다. 수용 판정은 하지 않는다.

## 변경 계층

- 저장: `crates/aip-execution/src/jobs.rs`(PostgreSQL `aip_jobs.reject_code/reject_message`, `Rejection`, `Store::fail_rejected`, 상태 SELECT, `expire_payloads`, `redrive`), `crates/aip-migrate/src/mysql_driver.rs`(MySQL DDL, `upgrade_job_columns`), `crates/aip-migrate/src/mysql_jobs.rs`(MySQL store), `crates/aip-migrate/src/mysql_adopt.rs`(재채택이 열을 더함).
- 마이그레이션: `crates/aip-migrate/src/lib.rs`(`HistoricalDdl::missing_reject`, `without_job_columns`, `derive` 단계 `ADD COLUMN IF NOT EXISTS`).
- 런타임: `spikes/spike-v4-worker/src/lib.rs::job_rejection`, `spikes/spike-v6-transport/src/durable.rs`, `crates/aip-service/src/mysql_jobs.rs`(두 어댑터의 settle).
- SDK: `spikes/spike-v6-transport/client/jobs.ts`, `product/sdk/index.ts`, `product/python/aip_sdk/__init__.py`, 생성 모듈 `spikes/spike-v5-sdk/src/python.rs`.
- 레지스트리/문서: `spikes/spike-v6-transport/src/wire_codes.rs`와 생성 `spec/wire-errors.md`, `product/MANAGED-EXECUTION.md`, `product/SDK.md`.

## 테스트와 로컬 실행 결과 (PostgreSQL 17 포트 55646, MySQL 8.4 도커 포트 55647)

| 범위 | 테스트 | 결과 |
| --- | --- | --- |
| PG store | `aip-execution --test jobs::a_business_rejection_is_readable_by_its_owner_only_and_only_for_its_run` (30 통과) | ok |
| PG 종단(Node, Python worker) | `spike-v6-transport --test exec08_error_classes` (appCode/message, throw/exit에는 없음, 잘못된 코드는 `WIRE.EXTENSION_ERROR`) | ok |
| PG 재시도 계약 | `spike-v6-transport --test job_retry` (기존 "private-detail 비노출" 단언을 정확한 `rejection` 단언으로 교체, 잘못된 거절과 `/jobs/result`는 계속 비노출) | ok |
| PG 마이그레이션 | `aip-migrate --lib` 18 통과(`historical_kinds_name_the_exact_missing_job_columns`, `pre_reject_job_schema_upgrade_adds_only_the_reject_columns`), 무시된 `explicit_parent_job_schema_upgrade_adds_trace_id_and_rejects_drift` 통과 | ok |
| MySQL store | `aip-migrate --features mysql --test mysql_jobs::mysql_job_store_exposes_a_business_rejection_and_upgrades_older_job_tables`(열이 없는 이전 테이블을 재채택으로 업그레이드, 만료·redrive에서 삭제 포함) 외 14개 | 14 ok |
| MySQL 종단 | `aip-cli --features mysql --test mysql_exec_contracts::extension_access_and_error_classes_hold_on_mysql`, `mysql_managed_jobs` 10개, `aip-service --lib mysql_jobs::*` 9개(프로세스별) | ok |
| TypeScript SDK | `node --test spikes/spike-v6-transport/client/jobs.test.ts` 60 통과(신규: "status exposes the business reason of a rejected job and refuses a reason it cannot trust") | ok |
| Python SDK | `python3 -m unittest product.tests.python_sdk_infrastructure_test product.tests.python_sdk_test product.tests.python_sdk_contract_test` 170 통과(신규: `test_job_status_exposes_a_business_rejection_and_refuses_one_it_cannot_trust`) | ok |
| 두 SDK 동일성 | `node --test product/tests/sdk-parity-matrix.test.mjs product/tests/sdk-parity-wire.test.mjs`(신규 시나리오 `jobs-rejection`) | 39 ok |
| 레지스트리 | `--test wire_codes` (생성 spec 일치) | ok |
| 정적 | `cargo fmt --all -- --check`, clippy `-D warnings`(spike-v6-transport, aip-execution, aip-migrate, aip-service, aip-cli, mysql 기능 포함), `tsc --strict`(`product/sdk/index.ts`) | ok |

MySQL 어댑터와 MariaDB: `database-contracts.yml`은 같은 `mysql_jobs` 테스트를 MariaDB에도 돌린다. 이번 로컬 실행은 MySQL 8.4만이다. MariaDB 결과는 CI 실행 id에서 확인한다(아래 갱신).

## CI 연결

- `worker-jobs-linux.yml`: `--test jobs`(aip-execution)를 추가했다. 그 밖의 테스트는 이미 기존 단계가 실행한다: `exec08_error_classes`(exec-resources.yml), `job_retry`(worker-jobs-linux.yml), `jobs.test.ts`, `mysql_exec_contracts`, `mysql_jobs`(worker-jobs-linux.yml과 database-contracts.yml), Python SDK와 parity(ops-gaps.yml, focused-recovery.yml).
