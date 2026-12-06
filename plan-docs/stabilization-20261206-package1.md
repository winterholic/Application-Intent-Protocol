# AIP 1차 후속 작업 기록 (2026-12-06)

기준 main: `39ba6fc059b09a8903da710554af3a527694f4e3`. 범위: FIX-01~08, DX-06. 1.0 승인, 태그, GitHub Release, npm/PyPI 게시 작업은 하지 않는다.

## 이번 반영

| ID | 변경 커밋 | 구현·검토 내용 | 남은 확인 |
|---|---|---|---|
| FIX-01 | `11942826` | aip-auth의 advisory lock 이후 기존 principal을 발견한 분기도 bounded COMMIT의 성공을 확인하고 실패 시 Unavailable로 종료. JIT 신규 생성의 기존 commit_succeeded 판정을 재사용. 이 파일의 두 명시 COMMIT 경로를 검토했다. | 실제 PostgreSQL COMMIT 실패·연결 단절·동시 최초 로그인 재현; 인증 관련 다른 모듈까지 전수 감사는 미완료 |
| FIX-02 | `b1b22a5c`, `28f209cf` | 잘못된 C1 todo를 실제 요청별 계약 검증으로 교체. 기본 limit 5는 COST_EXCEEDED, 명시 limit 1은 허용. 비용의 곱셈·덧셈 오버플로 및 포화로 인한 허용 우회 방지. | PG17 fixture 및 Rust unit 실행; 기본 요청 비용 advisory는 별도 결정 |
| FIX-03 | 조사 | 기존 C2는 범위가 있는 Int this-field 전이 항을 정적 거부한다. 범위 없는 Int 및 Decimal은 런타임 양수 가드가 있고 effect update는 별도의 기존 의미를 가진다. | 양수 보장의 선언·from 조건 분석, Decimal 제약 표현, effect의 음수·0 의미는 계약 설계 필요. 실제 PG 경계 재현 아직 없음 |
| FIX-04 | `59f291c9` | 공유 기본키인 id만 root sort 허용. 일반 Ref 정렬 금지 유지. asc/desc HTTP 회귀 시험과 matrix 기대값 변경. | PG17 실행; 공유 기본키의 DB 물리 PK/unique 보장 및 기존 데이터 이관은 아래 별도 위험으로 추적 |
| FIX-05 | `3a11ab8b` | migration DDL parser의 기존 nickname 회귀를 실제 예약어 grant/order까지 확대. 기존 정상 DDL digest 변경 없음. | 모든 DDL 재독자·외부 매핑·예약어 테이블·제약/인덱스 경로 전수 점검 미완료 |
| FIX-06 | `ab0302c5` | TS 단독 집계의 안전 정수 검증: 정밀도를 잃는 정수·분수 응답을 거부. 기존 number/null 응답 계약 유지. | Decimal 단독 집계 타입·wire 계약, 64-bit Int 및 Python/TS 경계 차이는 설계 및 실제 검증 필요 |
| FIX-07 | `3a11ab8b` | managed schema 생성 전 항상 존재하는 내부 table 이름과 resource의 snake 이름 충돌을 거절. 동일 creation 경로를 쓰는 --for-postgres-init와 init/migration에 적용. | 조건부 job/actor table, index/FK 이름, 기존 schema catalog와 migration plan 대조 추가 필요 |
| FIX-08 | `ab0302c5` | prototype cache-completion fixture가 실제 Response의 headers/body를 요구하는 최신 transport와 맞지 않는 문제 수정, 무한 대기 대신 5초 제한. | 회귀 실행 결과는 아직 없음. read-decoder와 spike-0-ts 실패 원인은 별도 재현 필요. 필수 CI에 복귀시키지 않음 |
| DX-06 | `0c68493b`, `ab0302c5` | `aip --version --verbose` 및 역순 옵션으로 build 시점 checkout HEAD를 노출. 일반 --version 출력은 유지. Git 없는 소스는 unknown. Git HEAD/ref 변화를 Cargo가 추적하도록 구현. | Rust build/test, clean checkout·detached HEAD·worktree·archive 실측. SHA는 소스 기준점이지 작업트리 청결/재현성 증명이 아님 |

## 새로 발견한 위험

- 공유 기본키: sema는 `sharedPrimaryKey`를 facts에 기록하지만 `spike-v2-read/src/sqlgen.rs::create_ddl_in`의 Ref id 분기는 FK와 NOT NULL을 만들 뿐 해당 분기에 PRIMARY KEY가 없다. 명시 unique가 없는 경우 실제 managed PG schema에서 동일 id 두 행이 저장 가능한지 먼저 재현한다. 확인되면 중복 데이터 검사·PK/unique 제약 migration·DDL digest/upgrade 경로를 함께 설계해야 한다. 기존 배포 DDL을 조용히 바꾸지 않는다.
- 단독 Decimal 집계: plan_aggregate는 Decimal sum을 JSON 문자열로 내보내는 경로가 있지만 TS aggregate의 반환 타입은 number|null이다. 이 차이는 응답 스키마 및 코드 생성 계약으로 해결해야 하며 모든 문자열을 무조건 허용하지 않는다.
- 내부 테이블 충돌 방지는 무조건 존재하는 이름에 한정했다. 조건부 내부 테이블 및 인덱스 식별자는 별도 감사 대상으로 남긴다.

## 검증 증거와 제한

- 원격 소스 조회, 정확한 문자열 교체 및 Git API의 ref 갱신 성공을 확인했다. 로컬 Rust toolchain이 없고 GitHub 호스트에 직접 연결할 수 없어 cargo fmt/clippy/test 및 PostgreSQL 테스트를 실행하지 못했다.
- 새 회귀 시험의 결과와 새 golden은 실측 성공으로 취급하지 않는다. 확인한 제품 커밋 `3a11ab8b`의 push workflow 16개는 조회 시 queued 상태였다. 최종 HEAD CI에서 실패가 있으면 먼저 해당 결함을 교정한다.
- 다음 검증: `cargo fmt --all --check`; `cargo test -p aip-auth --lib --locked`; `cargo test --manifest-path spikes/spike-v2-read/Cargo.toml --locked cost_overflow_cannot_wrap_or_saturate_into_an_allowed_budget`; `cargo test -p aip-cli --test build_version --locked`; `cargo test -p aip-migrate --lib --locked generated_column_lookup_tests`; PG17 semantic-definition-matrix 및 SDK aggregate, prototype cache-completion. DB 필요 시험은 전용 테스트 PostgreSQL을 사용한다.
- 이전 안정화 보고서와 저부하 작업 기록의 역사적 검증 결과는 변경하지 않는다.
