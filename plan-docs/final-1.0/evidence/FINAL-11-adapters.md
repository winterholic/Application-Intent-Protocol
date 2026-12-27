# FINAL-11 DB 어댑터 공통 실행 의미

Track E, 2026-12-27. PostgreSQL 관리형 경로와 MySQL 8.4 외부 채택 경로를 같은 정의, 같은 요청으로 비교했다. MySQL 전체 동등성은 1.0 조건이 아니며 차이는 명시된 한계로 남겼다.

## 검토 범위와 발견

- 어댑터 지원 판정의 중복: `serve`(PostgreSQL), `mysql_service::serve`, 암호화 거부, `service check`에 흩어져 있던 판정을 `crates/aip-service/src/preflight.rs`의 `SECTIONS` 표와 공개 기능 레지스트리로 모았다(커밋 `ed902e76`, FINAL-04). 거부 코드와 문구는 그대로이고 기존 `privacy_mysql_refusal`, `encryption_mysql_refusal`이 통과한다.
- 실DB 차등 시험(`crates/aip-cli/tests/adapter_differential.rs`, feature `mysql`, ignore): 같은 정의(부분 수정+기대값, 전이, 벌크, 범위, 정원, commit 시점 check, 알림 효과, create)에 요청 46개를 PostgreSQL 17 관리형 서버와 MySQL 8.4 채택 서버(둘 다 `aip service serve` 프로세스)에 순서대로 보내 상태 코드, `code`, 행, 변경 id, 재생 표시를 비교하고 요청이 끝난 뒤 DB의 note 행도 비교한다. 허용 차이 목록에 없는 차이나, 목록에 있는데 더는 일어나지 않는 차이는 시험 실패다.
- 결과: 46개 중 45개가 같았고(비교에서 뺀 필드: `requestId`, `msg`, MySQL 번들 응답에만 있는 `ops`, `contractFingerprint`), DB 행도 같았다. 다른 1개는 아래 결함이다.

## 결함: MySQL 서버의 계약 지문이 생성된 SDK와 다르다 (결정 필요)

- 재현: `workers` 설정 없이 MySQL 채택 배포를 `serve`하고 `aip service gen`으로 만든 SDK의 지문(`60e45b96...`)을 `x-aip-contract`로 보내면 `WIRE.CONTRACT_MISMATCH`다. 같은 정의의 PostgreSQL 서버는 같은 지문으로 성공한다. MySQL 서버가 알린 지문은 `d4ba12cc...`다.
- 원인: `crates/aip-service/src/mysql_service.rs`의 지문 선택(workers 없음 → `contract_fingerprint_with_apply`)이 `gen`과 PostgreSQL 서버(항상 `contract_fingerprint_with_all_extensions`)가 쓰는 값과 다르다. 확장이 없는 정의에서는 `contract_fingerprint_with_extensions`와 `with_all_extensions`가 같으므로 이 분기는 어느 생성기 출력과도 맞지 않는다.
- 조치하지 않은 이유: 계약 지문은 승인 없이 확정할 수 없는 항목이고 Track A 영역과 겹친다. 시험이 현재 동작을 `ALLOWED_DIFFERENCES`에 이유와 함께 고정해 두었다. 권고: 해당 분기를 `contract_fingerprint_with_extensions`로 바꾸고 허용 목록에서 지운다(한 줄 변경, 시험이 고쳐졌음을 알려 준다). 영향: workers 없는 MySQL 배포의 클라이언트가 이전에 받던 지문은 어떤 생성기와도 맞지 않았으므로 호환성 손실은 없다고 본다(확인 필요: 외부에 따로 구형 apply 전용 생성기를 쓰는 소비자가 없는지).

## 명시한 한계(`product/LIMITS.md` E12)

- 스키마 소유(PostgreSQL 관리형 init/migrate, MySQL은 채택만), `default database`(관리형 init은 `EXTERNAL_DEFAULT_REQUIRED`로 거부), 개인정보·객체·broker·RAG·mount·저장 암호화(MySQL은 시작 전 거부), `--live`(MySQL은 `checked:false`), MariaDB 거부.
- 조기 진단: `aip service preflight --adapter postgres`가 `default database`를 DB 없이 `init`과 같은 코드로 알린다(`preflight.rs::a_database_default_is_refused_early...`).

## 실행한 명령과 결과

환경: PostgreSQL 17 로컬(포트 55750), MySQL 8.4 컨테이너 `aip-claude-final-e-mysql`(포트 55751, 종료 시 삭제).

- `cargo test -p aip-cli --features mysql --test adapter_differential --test preflight --test migration_scenarios -- --include-ignored`: 1 passed(차등), 5 passed(migration), 9 passed(preflight), 실패 0.
- `cargo test -p aip-cli --features mysql --test mysql_adoption_flow -- --ignored`: 3 passed.
- `cargo test -p aip-service --features mysql --test mysql_read_http --test mysql_write_http --test mysql_tenancy_http -- --ignored --test-threads=1`: 1, 10, 21 passed(3개 filtered), 실패 0.
- `cargo test -p aip-cli --features mysql --test mysql_rollout_gates --test mysql_compat_coexistence --test mysql_managed_jobs -- --ignored --test-threads=1`: 1, 12, 1 passed, 실패 0.
- `cargo clippy -p aip-service -p aip-cli --features aip-cli/mysql --lib --bins --tests`: 경고 없음.

## 미실행

- MariaDB 대상 시험, 감사 table 비교(PostgreSQL 감사는 `provision`이 만드는 인프라 schema에 있어 이 시험의 배포에서는 비교하지 않았다), MySQL 쪽 job·workflow·파일의 차등 비교, 동시성 차등.
- Linux 전용 workflow는 실행하지 않았다.
