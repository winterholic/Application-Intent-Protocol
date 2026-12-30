# FINAL-08 Migration과 버전 공존

Track E, 2026-12-27. 새 무중단 이행 기능은 만들지 않았다. 기존 `crates/aip-migrate`(저널, plan digest, drift 검증, advisory lock, backfill chunk, compatibility manifest, rollout gate)를 재사용하고, 공식 CLI와 실제 PostgreSQL 17에서 운영자 시나리오를 고정했다.

## 시나리오별 근거

| 요구 시나리오 | 회귀 시험 | 결과 |
|---|---|---|
| 필드 추가(optional, required+backfill) | `migration_scenarios::field_changes_...`, `aip-migrate/tests/migrate.rs` | optional은 NULL, required는 값 없으면 `MIGRATION_BLOCKED`, 검토한 backfill로 적용 |
| 필드 변경 | 같은 시험, `migrate.rs`(`reviewed_type_change...`, decimal) | convert 없이는 blocked, convert로 적용, 값 불량이면 전체 롤백 |
| 필드 삭제 | 같은 시험 | Destructive, 검토 필요, 백업 복원으로 되돌림 |
| 기존 데이터 대 새 제약 충돌 | `migration_scenarios::existing_rows_against_a_new_constraint...`, `cardinality_and_scalar_migration.rs` | Text 길이 CHECK와 unique는 `MIGRATION_FAILED` 후 DDL과 저널이 함께 롤백, 데이터 수정 뒤 같은 digest로 적용. 정원은 계획 단계 blocked |
| 정원/범위 한계 | `migration_scenarios::an_integer_range_added...` | Int 범위는 DB 제약이 아니라 소급되지 않음(아래 한계로 고정) |
| 중단된 backfill 재개 | `backfill_chunks.rs::actual_backend_interruption_...same_key_retries`, `aip-cli/tests/backfill_chunks_cli.rs` | 실제 backend 중단 시 행, job, 영수증이 함께 롤백되고 같은 key로 재시도. 새로 만들지 않고 기존 시험을 인용 |
| 이전 SDK와 새 서버 | `migration_scenarios::old_server_old_sdk_...`, `mysql_compat_coexistence.rs`, `product/tests/compat-*.mjs` | 이전 계약 지문은 `WIRE.CONTRACT_MISMATCH`, 데이터 없음. compat manifest 쌍만 예외 |
| 이전 서버와 새 schema | 같은 시험, `service_flow.rs`, `deployment_fence*.rs` | `/ready` 503 `WIRE.DEPLOYMENT_CHANGED`, `/health` 200, 이전 정의 시작은 `WIRE.SCHEMA_MISMATCH` |
| 변경 중 실패와 복구 | `migrate.rs::invalid_conversion_rolls_back...`, `online_backfill.rs::terminated_migration_backend...`, `mid_ddl_interruption.rs`(ignore, 전용 superuser) | 롤백 뒤 이전 배포 그대로 |
| 결과 불명 상태의 정산 | `migration_scenarios::an_unknown_outcome_...`, `migrate.rs::applied_plan_retry...`, `competing_apply...` | 같은 digest 재실행은 `alreadyApplied:true`, 저널 한 행, 계획이 오래되면 `PLAN_CHANGED` |
| 백업 복원과 롤백 | `migration_scenarios::field_changes_...`, `old_server_...` | `pg_dump -n` 복원 뒤 이전 정의의 preflight 통과, 서버 시작, 같은 계약 지문(이전 SDK 재동작), 같은 계획 digest 재현 |

## 실행한 명령과 결과

- `cargo test -p aip-cli --test migration_scenarios` (PostgreSQL 17, 포트 55750): 5 passed, 0 failed (3회 반복 모두 통과, 종료 뒤 `aip_ms_%` schema 잔여 0).
- `cargo test -p aip-migrate`: 모든 바이너리 failed 0 (migrate 30 passed, backfill_chunks 6, online_backfill 4, cardinality_and_scalar_migration 5, 라이브러리 18 등). ignore: large_backfill 2, mid_ddl_interruption 1, 라이브러리 1(수동 실행용). MySQL 바이너리는 환경 변수가 없어 0 tests(live 시험은 ignore이거나 feature 필요).

## 문서

`product/OPERATIONS.md`의 "정의 변경의 지원 범위와 거부 범위"에 지원·거부 표, 버전 공존, 롤백을 추가했다. 기존 릴리스 업그레이드 롤백 절차(`pg_dump`/`pg_restore`, 인프라 schema 포함)는 그대로 인용한다.

## 한계(고정된 사실)

- Int 범위는 소급 검사나 DB 제약이 아니다(범위는 `Int`/`Text`에만 있고 Decimal은 scale만 선언한다). `aip service preflight --live`가 범위가 새로 생기거나 바뀐 필드마다 범위 밖 기존 행 수를 읽기 전용(`statement_timeout` 3초, 읽기 전용 트랜잭션)으로 세어 `RANGE_EXISTING_ROWS` 경고로 알린다(`preflight::live_warns_about_existing_rows_outside_a_new_integer_range`). 큰 table은 3초 안에 못 세면 `outOfRange: null`. `compat-plan`에는 넣지 않았다(DB에 접속하지 않는 도구). 이미 범위를 벗어난 행은 남고, 계획은 blocked가 아니라 검토 대상이다. 의도된 설계인지 결함인지는 결정 필요(권고: 문서화된 한계로 두고, 적용 전 데이터 점검 절차를 안내. 소급 검사를 넣으려면 계획 단계에서 위반 행 수를 세어 blocked로 올리는 별도 작업이 필요).
- 시험의 백업은 앱 schema 하나(`pg_dump -n`)다. 인프라 schema를 가진 배포는 기존 문서 절차대로 두 schema를 함께 받는다.
- 이전 SDK와 새 서버의 공존은 compat manifest의 좁은 범위뿐이다(SUPPORT.md 행 14).
- 대형 table lock 시간과 mid-DDL 중단은 ignore 시험(수동 실행)이라 이번 회귀에 포함하지 않았다.
- MySQL 정의 이행은 지원 범위가 아니다(`adopt-external`뿐).
