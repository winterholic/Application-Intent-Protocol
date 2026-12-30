# AIP 1차 안정화 후속 작업 (2026-12-06)

기준: `98fbb3c946d0f541fc9f650c15e4124bae38875a` ([1차 기록](stabilization-20261206-package1.md)). 출시/태그/패키지 게시 없음.

| 작업 | 반영 | 결과 및 검증 범위 |
|---|---|---|
| FIX-04 / FIX-07 — 공유 기본키 DDL | `d2dcaaaa` | managed PostgreSQL의 Ref id가 FK와 PRIMARY KEY를 함께 갖도록 변경. 순환 참조에서 FK를 나중에 만드는 경우에도 PK를 생성. 외부 DB 매핑의 DDL marker는 변경하지 않음. |
| FIX-04 / FIX-07 — 기존 schema 업그레이드 | `d2dcaaaa`, `db871f28` | 이전 공유 PK 누락 DDL을 별도 생성 모드로 정확히 재현하고, 과거 job trace_id 누락 버전과 조합된 지문도 식별. catalog drift 검증 유지. 기존 공유 id 중복이면 plan blocked, 중복 정리 후 명시 승인 계획을 적용할 때 PK 추가. 데이터 자동 삭제 없음. 기존 shared id 유형 변경은 별도 identity/FK 이관이 필요하므로 막음. 새 테이블이 기존 shared key를 참조할 수 있어 PK 복구를 새 테이블 생성보다 먼저 배치. |
| FIX-06 — 단독 Decimal 집계 | `db871f28` | TypeScript의 기존 aggregate() number/null 반환 계약을 유지. 새 aggregateDecimal()은 생성 descriptor가 있는 Decimal 집계만 허용하며 정확한 문자열을 검증. Decimal 단독 집계가 있는 정의만 descriptor와 fingerprint가 바뀌므로 binding 재생성 필요. Python read는 기존 exact string을 보존. mock, PostgreSQL/생성 binding/Python 교차 시험 추가. |
| FIX-03 — update 효과 증감 항 | `df4e69d9` | 런타임은 양수만 받으므로 범위 상한이 0 이하인 effect 항을 DEF.BAD_RANGE로 거절. mixed range는 effect guard로 실행 가능하므로 기존 계약 유지. 무범위 Int·Decimal의 양수 제약과 transition to의 mixed-range 규칙은 별도 설계. |
| FIX-01 — 신규 principal 최종 검증 | `df4e69d9` | COMMIT 이후 최종 조회한 principal의 enabled, min_iat, actor_id를 확인하여 저장된 상태와 발급 대상이 다르면 인증 실패. 기존 신규 등록·기존 principal COMMIT 처리를 유지. DB trigger/경쟁 상황 재현은 후속. |
| FIX-04 — 정렬 시험 보정 | `df4e69d9` | 공유 Ref id의 대상 행 가시성이 적용되는 것을 고려해 asc/desc 시험에서 세 parent 행을 모두 읽을 수 있도록 fixture 정책만 변경. 제품 행/필드 정책은 변경하지 않음. |

## 검증 및 남은 작업

- Git API의 main 반영과 SHA를 확인. Matrix JavaScript는 import 문 제거 및 import.meta 치환 후 구문 파싱 확인(실행 검증 아님). 이 환경에는 Rust/PG toolchain이 없고 GitHub 직접 DNS 연결이 실패한다. Rust fmt/clippy/test, PostgreSQL, TypeScript E2E 실측 미실행.
- 조회 시 이전 패키지 HEAD와 이번 제품 HEAD `df4e69d9`의 push workflow 각각 16개가 queued였다. CI가 통과했다는 의미는 아니다.
- 우선 검증: `cargo test -p aip-migrate --lib --locked shared_primary_key_upgrade_tests`, `cargo test -p aip-auth --lib --locked`, `cargo build -p aip-cli --locked`, `node --test spikes/spike-v6-transport/client/aggregate.test.ts`, 전용 PG17을 사용하는 `node --test --test-concurrency=1 product/tests/semantic-definition-matrix.test.mjs`. rustfmt/clippy 및 실제 fresh/legacy schema 비교를 함께 수행.
- 공유 PK: 실제 기존 schema(중복 없음/있음), UUID, 연쇄 shared id, job trace 업그레이드 동시 적용 및 외부 DB 기존 매핑의 PK 보장은 후속 실측. 신규 DDL을 변경한 만큼 이전 marker 처리 및 verify_target 통과가 필수. 직접 운영 DB 변경은 하지 않았다.
- 잔여 FIX-05/07: SQL 식별자·조건부 내부 테이블·인덱스/FK·외부 매핑 전수 감사. FIX-06: 범위 없는 64-bit Int wire, Python/TS 경계 설계. FIX-08: 나머지 prototype 실패 재현. 보안 Phase 2는 이후 진행.
