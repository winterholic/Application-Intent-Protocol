# FINAL-04 통합 배포 사전 검사

Track E, 2026-12-27. 구현 커밋 `ed902e76`(main에 push됨).

## 원래 문제와 재현

검사가 단계별로 흩어져 있었고, 정의가 맞아도 서버가 시작하지 못하거나 시작은 해도 첫 요청에서야 실패하는 구성이 있었다.

| 검사 | 위치 | 보는 것 |
|---|---|---|
| `service check` | `crates/aip-service/src/lib.rs` | 정의, worker 구현, execution digest. 설정과 어댑터를 보지 않는다 |
| 기동 거부 | `lib.rs::serve`, `mysql_service.rs`, `server.rs::listen_*` | 어댑터별 거부 문구와 코드가 `serve`, `mysql_service`마다 따로 있었다 |
| DB marker | `aip_migrate::preflight` | 기동할 때만 실행 |
| 정의의 어댑터 지원 | 공개 레지스트리(`spikes/spike-v5-sdk/src/public_catalog.rs`) | `catalog`에서만 보이고 시작 검사는 따로 암호화만 거부 |

재현(변경 전 동작, 변경 후에도 유지됨): `operation job notify`를 선언하고 `workers` 설정이 없는 정의는 `service check`를 통과하고 `serve`도 시작한다. 이 서버의 `/jobs/*`는 첫 요청에서 `WIRE.NOT_AVAILABLE`이다. `crates/aip-cli/tests/preflight.rs::a_job_without_workers_...`가 이 사실(serve는 시작함, preflight는 `WORKERS_REQUIRED`로 막음)을 고정한다.

## 변경

- `aip service preflight FILE [--config] [--adapter postgres|mysql|mariadb] [--live]`. 기계가 읽는 `aip-preflight/1` JSON을 stdout에 내고 막는 문제가 있으면 종료 코드 1이다. `service check`의 출력과 의미는 그대로다(`preflight.rs`의 첫 시험이 키 집합을 고정).
- 기능 지원 판정의 한 출처: 정의 기능은 공개 레지스트리, 운영 설정 섹션은 `crates/aip-service/src/preflight.rs`의 `SECTIONS` 표(어댑터별 지원, cargo feature, 거부 코드·문구, SUPPORT.md 행). `serve`(PostgreSQL), MySQL의 `serve`, 암호화 거부가 같은 표를 읽는다. 단위 시험이 표의 SUPPORT.md 분류를 `product/SUPPORT.md`와, 섹션을 공개 레지스트리와 대조한다.
- 기동 검사의 재현: 트리거·job 정책·file policy·file scan·job pool은 `build_static_infrastructure`를 `serve`와 공유하고, 서버 `listen`의 정적 검증은 같은 `RESERVED_ROUTES`를 쓴다. 소켓은 열지 않는다.
- `server.rs`(Track B 소유)는 `RESERVED_ROUTES` 상수를 꺼내고 `listen_with_fingerprint`가 그것을 쓰도록 바꾼 한 군데뿐이다(동작 변경 없음, 17개 경로 동일).
- 보고 항목: 선언 가능 여부(`definition`), 현재 바이너리 포함(`binary`, `adapters[].built`), 어댑터 지원(`adapters`, `features[].adapterSupported`), 필요한 설정·인프라(`features[].requires`), 활성화 가능(`activatable`), 지원 범위(`support`: SUPPORT.md 행과 분류), 못 채운 조건과 정확한 해결(`unmet[].fix`).
- `--live`: worker 실행기, PostgreSQL marker(`serve`와 같은 함수), 정의가 바뀐 경우 `migrate`와 같은 digest의 읽기 전용 계획, compatibility manifest. DB 주소와 비밀은 출력하지 않는다(시험).

## 실행한 명령과 결과

환경: `PATH=$HOME/.cargo/bin`, `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/aip-target-final-e`, PostgreSQL 17(로컬, 포트 55750).

- `cargo test -p aip-cli --test preflight`: 8 passed, 0 failed (실제 PostgreSQL 17 `--live` 시나리오 포함: 미초기화, init 뒤 통과, 정의 변경의 `WIRE.SCHEMA_MISMATCH`와 계획 digest 일치, blocked 계획).
- `cargo test -p aip-service --lib`: 94 passed (preflight 표 단위 시험 4개 포함).
- `cargo test -p aip-cli --test service --test help_commands --test service_boundaries --test codes --test error_codes --test least_privilege`: 11, 4, 2, 1, 8, 14개(바이너리별) 통과, 실패 0.
- `cargo test -p aip-service --features mysql --test privacy_mysql_refusal --test encryption_mysql_refusal`: 통과(기존 MySQL 거부 문구 유지).
- `cargo build -p aip-cli --features mysql`: 오류 없음.

## 후속(메인 결정 3): 시작 경고

`serve`는 job 또는 worker 구현을 선언했는데 `workers`가 없는 구성을 막지 않는다. 서버가 `listening` 이벤트를 낸 뒤 stderr에 `startup_warning` JSON 한 줄(`code: WORKERS_REQUIRED`, preflight와 같은 문구와 fix)을 남긴다. 서비스 조립부(`lib.rs::serve`, `mysql_service.rs::serve`)에서 내며 `server.rs`는 건드리지 않았다. 시작을 거부할 때의 stderr 한 줄 오류 계약을 깨지 않도록 listening 이후에 낸다(처음에 시작 전에 냈다가 `mysql_adoption_flow`가 stderr 전체를 JSON으로 읽는 것을 깨서 이 순서로 바꿨다). 시험: `preflight.rs`의 `startup_warnings` 확인(경고 1줄, 정상 구성은 0줄).

## 한계와 미실행

- 운영 인프라 table(rate limit, outbox, audit, privacy, 객체 ledger)이 만들어졌는지는 보지 않는다. `serve`가 권한이 있으면 만들고 없으면 거부하며 `aip service provision`이 같은 일을 한다.
- 외부 IdP, S3/GCS, broker, Redis/Mongo의 실제 접속은 확인하지 않는다.
- MySQL의 `--live`는 확인하지 않고 `checked:false`로 알린다(`adopt-external` 계획이 같은 역할).
- MariaDB는 `serve`/`adopt` 거부 대상으로만 보고한다.
- Linux 전용 workflow는 실행하지 않았다.

## SUPPORT.md 제안(main 소유, 수정 안 함)

- 행 1(check) 뒤에 "배포 전 사전 검사: `aip service preflight`, 조건부(PostgreSQL 17, `--live`는 PostgreSQL 한정)" 행 추가 제안.
- `not-classified`로 보고되는 기능(create, compose, upsert, report, window, 그 외)은 SUPPORT.md가 따로 분류하면 `preflight.rs::support_of`에서 행 번호만 바꾸면 된다.
