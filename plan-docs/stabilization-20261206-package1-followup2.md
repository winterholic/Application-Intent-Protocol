# AIP 1차 안정화 후속 작업 2 (2026-12-06)

기준 main: e1a95ff183d2080d54573d44823a7956279a3562. 이전 기록: [1차 후속](stabilization-20261206-package1-followup.md). 출시 및 패키지 게시는 하지 않는다.

## 변경

- FIX-05/07 — 26fcede3: PostgreSQL 생성 DDL의 명시적 relation 이름 공간을 사전 검사한다. table/index/exclusion constraint의 인덱스 이름 충돌, runtime job/message 등 조건부 생성 테이블 충돌, actor identity/metadata 테이블, 63-byte 절단 충돌을 검출한다. FK constraint는 table-local이므로 전역 인덱스와 중복된 이름만으로 거부하지 않는다. DDL 생성 문자열 자체를 변경하지 않았다. CLI check --for-postgres-init의 DB 없는 회귀 시험도 추가했다.
- FIX-06/08 — 17ff08c2: RFC3339 입력의 UTC 정규화가 year 10000 또는 1 BC로 넘어가는 정상 PostgreSQL Time 출력을 read decoder에서 수용한다. 일반 input/extension 검증의 문법은 바꾸지 않는다. 관계 select 중복은 서버와 일치하게 거절하고, many traverse의 빈 select도 거절한다. prototype read-decoder의 기존 중복 허용 기대를 교체하고 Verify의 실행 목록에 포함했다. CI에서 첫 실행을 확인해야 한다.
- FIX-06 — 17ff08c2, e76e9751: 명시적인 Int 범위가 JS 안전 정수를 벗어날 때 --dev-checks에서 DEF.ADVISORY_INT_JS_PRECISION 안내 및 explain-code를 제공한다. facts, wire, 기본 check 판정을 유지한다. Python raw read와 typed operation/extension의 Int 경계를 문서에서 구분한다.
- SEC-07/RUN-06 — e76e9751: bundle 응답의 applied/created 범위가 실제 배열 내의 연속된 분할인지 먼저 검증하여 거대한 범위로 CPU를 소비하거나 overlap/gap/잘못된 kind로 identity kind 검사에서 빠지는 것을 방지한다. compose가 없는 구형 응답은 기존 순서 기반 경로 유지; compose가 있는데 ops가 없는 모호한 응답은 미확정으로 유지한다. 잘못된 응답을 확정 성공/실패로 바꾸지 않는다.

## 검증 근거

- 원격 main ref 반영 성공 및 코드 조회 확인. 원격 소스에서 Time 함수와 bundle span 검증 코드만 추출하여 TypeScript 타입 표기를 제거한 뒤 독립 JS 단언을 실행했다: Time 8/8, span 6/6. prototype read-decoder 파일은 import 제거 후 JavaScript 구문 파싱 성공. 이는 전체 SDK 실행/빌드가 아니다.
- 현재 환경 node v22.16.0, git 2.47.3; cargo/rustfmt 없음. GitHub 직접 접근은 DNS 실패. 원격 커넥터로 수정했다. Rust/PG/TypeScript 통합 실행 미실행.
- 이전 HEAD e1a95ff1 및 코드 HEAD e76e9751 각각 CI 16개 queued 확인. 결과 미확정.
- 추가 실행: cargo test -p aip-cli --test service --locked, cargo test -p aip-migrate --lib --locked generated_column_lookup_tests, cargo test --manifest-path spikes/spike-v11-dev-checks/Cargo.toml --locked, node --test spikes/spike-v6-transport/client/scalar-validation.test.ts spikes/spike-v6-transport/client/bundle-result-ids.test.ts prototype/tests/read-decoder.test.mjs, cargo fmt --all --check. 이전 패키지의 PG17/마이그레이션 검증도 필요.

## 남은 작업

- SQL: PostgreSQL 자동 생성 constraint/index/sequence 이름, 외부 DB 매핑 및 migration DDL 재해석 경로까지 전수 감사 완료한 것은 아니다. 새 검사는 명시 생성 이름에 한정.
- Int: unbounded/full int64의 새로운 wire/type, JS 숫자 write 정확성, typed Python 계약을 함께 바꾸는 설계는 보류. 이번 advisory는 완전한 int64 지원이 아니다.
- FIX-08: cache-completion 및 spike-0-ts 실제 실패 재현 미완료. read-decoder의 수정 및 Verify 복귀는 CI로 검증 필요.
- 보안 Phase 2: 이번엔 bundle 응답 계약 경계를 보완했다. 공개 집계/테넌트/숨은 제약 오류 정책의 의미 변경은 아직 시작하지 않았다.
- 기존 deployment 운영 DB 변경 없음. 릴리스 승인 및 게시 없음.
