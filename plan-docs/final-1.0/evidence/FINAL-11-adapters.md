# FINAL-11 DB 어댑터 공통 실행 의미

Track E, 2026-12-27. PostgreSQL 관리형 경로와 MySQL 8.4 외부 채택 경로를 같은 정의, 같은 요청으로 비교했다. MySQL 전체 동등성은 1.0 조건이 아니며 차이는 명시된 한계로 남겼다.

## 검토 범위와 발견

- 어댑터 지원 판정의 중복: `serve`(PostgreSQL), `mysql_service::serve`, 암호화 거부, `service check`에 흩어져 있던 판정을 `crates/aip-service/src/preflight.rs`의 `SECTIONS` 표와 공개 기능 레지스트리로 모았다(커밋 `ed902e76`, FINAL-04). 거부 코드와 문구는 그대로이고 기존 `privacy_mysql_refusal`, `encryption_mysql_refusal`이 통과한다.
- 실DB 차등 시험(`crates/aip-cli/tests/adapter_differential.rs`, feature `mysql`, ignore): 같은 정의(부분 수정+기대값, 전이, 벌크, 범위, 정원, commit 시점 check, 알림 효과, create)에 요청 46개를 PostgreSQL 17 관리형 서버와 MySQL 8.4 채택 서버(둘 다 `aip service serve` 프로세스)에 순서대로 보내 상태 코드, `code`, 행, 변경 id, 재생 표시를 비교하고 요청이 끝난 뒤 DB의 note 행도 비교한다. 허용 차이 목록에 없는 차이나, 목록에 있는데 더는 일어나지 않는 차이는 시험 실패다.
- 결과: 46개 모두 같았고(수정 전에는 45개였고 지문 1개가 달랐다)(비교에서 뺀 필드: `requestId`, `msg`, MySQL 번들 응답에만 있는 `ops`, `contractFingerprint`), DB 행도 같았다. 

## 결함과 수정: MySQL 서버의 계약 지문이 생성된 SDK와 다르다

- 재현(수정 전): `workers` 설정 없이 MySQL 채택 배포를 `serve`하고 `aip service gen`으로 만든 SDK의 지문(`60e45b96...`)을 `x-aip-contract`로 보내면 `WIRE.CONTRACT_MISMATCH`였다. 같은 정의의 PostgreSQL 서버는 같은 지문으로 성공했다. MySQL 서버가 알린 지문은 `d4ba12cc...`였다.
- PostgreSQL 경로의 선택(코드 확인): `spikes/spike-v6-transport/src/server.rs`의 PostgreSQL listener와 `lib.rs::serve`의 listening 이벤트는 조건 없이 `contract_fingerprint_with_all_extensions`를 쓴다. 관계형(MySQL) listener `listen_relational_with_worker_writes`만 쓰기 확장/관계형 job이면 all-extensions, 확장 설정만 있으면 with-extensions, 아무것도 없으면 with-apply를 골랐다(알리는 쪽 `mysql_service.rs`도 같은 3분기). 후자 둘은 어떤 생성기 출력과도 맞지 않았다.
- 수정(메인 승인): 관계형 listener와 `mysql_service.rs`의 알림을 PostgreSQL과 같은 `contract_fingerprint_with_all_extensions` 한 가지로 맞췄다. 지문의 정의와 계산 함수는 바꾸지 않았다. `server.rs`는 이 분기 한 곳만 바꿨다(Track B 영역, 선택 분기만 제거). 직접 listener를 부르는 시험(`mysql_read_http`, `mysql_write_http`, `mysql_upsert_http`, `slice13b_host`, `support/mod.rs`)의 기대 지문을 같은 함수로 바꿨다.
- 시험: 차등 시험의 허용 목록이 비었고, 두 서버와 생성기 지문의 일치를 단언하며 생성 SDK 지문으로 보낸 읽기가 두 어댑터에서 같은 답을 낸다(수정 전에는 이 한 단계가 달랐다).

## 명시한 한계(`product/LIMITS.md` E12)

- 스키마 소유(PostgreSQL 관리형 init/migrate, MySQL은 채택만), `default database`(관리형 init은 `EXTERNAL_DEFAULT_REQUIRED`로 거부), 개인정보·객체·broker·RAG·mount·저장 암호화(MySQL은 시작 전 거부), `--live`(MySQL은 `checked:false`), MariaDB 거부.
- 조기 진단: `aip service preflight --adapter postgres`가 `default database`를 DB 없이 `init`과 같은 코드로 알린다(`preflight.rs::a_database_default_is_refused_early...`).

## 실행한 명령과 결과

환경: PostgreSQL 17 로컬(포트 55750), MySQL 8.4 컨테이너 `aip-claude-final-e-mysql`(포트 55751, 종료 시 삭제).

- 수정 뒤 재실행: `cargo test -p aip-cli --features mysql` 의 모든 `mysql_*` 시험 바이너리와 `adapter_differential`, `preflight`(10), `migration_scenarios`(5): `-- --include-ignored --test-threads=1`, 실패 0. `aip-service`의 `--features mysql --tests`: `mysql_read_http`(1), `mysql_write_http`(24), `mysql_upsert_http`, `mysql_tenancy_http`(10) 통과. 환경(Vault, Mongo, Redis, objects 도구)이 없는 `secrets_vault`, `slice13b_host`, `objects_probe_cli`, 그리고 lib의 Mongo/Redis 시험 2개는 NotPresent로 못 돌렸다(`slice13b_host`는 기대 지문만 바꿨고 실행하지 못함). lib의 `mysql_jobs` 시험 13개는 프로세스당 schema 하나 제약 때문에 시험마다 별도 프로세스로 돌려 13/13 통과.
- `cargo test -p aip-cli --features mysql --test mysql_adoption_flow -- --ignored`: 3 passed.
- `cargo test -p aip-service --features mysql --test mysql_read_http --test mysql_write_http --test mysql_tenancy_http -- --ignored --test-threads=1`: 1, 10, 21 passed(3개 filtered), 실패 0.
- `cargo test -p aip-cli --features mysql --test mysql_rollout_gates --test mysql_compat_coexistence --test mysql_managed_jobs -- --ignored --test-threads=1`: 1, 12, 1 passed, 실패 0.
- `cargo clippy -p aip-service -p aip-cli --features aip-cli/mysql --lib --bins --tests`: 경고 없음.

## 미실행

- MariaDB 대상 시험, 감사 table 비교(PostgreSQL 감사는 `provision`이 만드는 인프라 schema에 있어 이 시험의 배포에서는 비교하지 않았다), MySQL 쪽 job·workflow·파일의 차등 비교, 동시성 차등.
- Linux 전용 workflow는 실행하지 않았다.
