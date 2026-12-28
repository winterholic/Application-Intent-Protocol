# Phase 2 보안/정책 안정화 1차 (2026-12-06)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

기준 main: f8a94cef2e46c93351fe7c421b352442d72889c9. 이전 [1차 안정화 후속](stabilization-20261206-package1-followup2.md), [기존 소유자 결정](stabilization-20261122/decisions/a.md)을 참고. 출시/패키지 게시 없음.

## 변경 사항

| ID | commit | 내용 |
|---|---|---|
| SEC-02/05 | b1e2a0eb | 단독 count의 테넌트 경고는 집계를 선언한 resource의 rowRead가 true, exists 또는 default인지와 관계없이 source 정책을 기준으로 평가. 기존에는 선언 resource의 읽기/쓰기 정책 검사에서 early continue 되어 경고를 놓쳤다. 응답 값 및 facts 변경 없음. |
| SEC-03 | b1e2a0eb | K1 숨은 field-read 필드가 unique에 포함되는 경우 DEF.ADVISORY_HIDDEN_UNIQUE를 기본 check에 추가. 제약 오류 계약 및 허용 정의 유지. actor가 principal인 정의에도 제약 조언이 적용되게 분리. |
| SEC-04 | 3afe80de | DB default 필드를 읽는 expose create allow에 DEF.ADVISORY_CREATE_DB_DEFAULT_POLICY 기본 경고 및 explain-code 추가. 후보 행에 생략된 값을 INSERT 후 평가하는 현재 계약의 한계를 알림. 실제 K4 누출을 제거했다고 보지 않는다. |
| SEC-07 | 3afe80de | compose_plan에서 on:null/number/bool을 targets로 묵시 해석하지 않음. item/const wrapper에 정확히 하나의 출처만 허용. stale/hand-built facts에도 internal transition을 공개 compose로 호출할 수 없도록 방어. 정상적으로 컴파일된 정의에서는 기존 sema가 internal을 거절한다. |

회귀: 공개/비공개/rowRead 없는 집계 선언 resource에 대한 tenant 경고, 숨은 unique 대 공개 field policy, DB default 의존 여부, compose malformed on, 복수 source 및 internal 거절.

## 감사 결과 / 결정 보류

- SEC-01/02: 공개 count의 기본 의미, input where의 허용 여부는 D-A1/D-A2 결정까지 변경하지 않는다. 이번 경고 수정은 공개 count 자체의 데이터 노출을 닫는 것이 아니다.
- SEC-03: K1 경고만 적용. K2 숨은 범위 필드 산술의 성공/실패와 K3 숨은 자식에 따른 FK 거절은 기존 계약이며, 응답 코드를 통합하거나 정의를 거부하는 변경은 보류.
- SEC-04: 기존 D-A6 문서에는 historical application evidence (retired; not current proof) comments가 MySQL fixture라고 되어 있으나, 현재 파일 [historical source retired] 주석은 PostgreSQL reconstruction이라고 명시하고 DB default(is_deleted, is_modified, version)에 의존하는 create allow가 남아 있다. 과거 영향 조사만으로 호환 영향 0이라고 판단할 수 없다. strict reject 전 PG fixture/실제 consumer에 대한 재조사가 필요하다.
- SEC-07: bundle create는 ensure_refs_readable을 호출하고 compose create는 정의에 명시된 item path를 Src::Item으로 전달한 뒤 create_row를 직접 호출한다. 직접 입력 참조와 서버가 위임한 복사 출처 사이의 권한 계약이 다를 수 있으므로 임의로 경로를 차단하지 않았다. source row/field 가시성, 참조 대상 가시성, actor 예외를 나란히 비교하는 PG 회귀가 필요. extension/job 내부 권한 경로 전수 감사 미완료.
- 다음: 위 비교 회귀 및 SEC-06 extension/job access의 write grant 검사, K4 엄격 모드 영향 검토, tenant 관계 경로 검사. 누적 1차 CI가 실패하면 먼저 수리한다.

## 검증

- 원격 main의 두 코드 커밋 ref 갱신 성공. 현재 환경 cargo/rustc/psql 없음(node만 있음). Rust 빌드·fmt/clippy·PG17·전체 CI 실측은 미완료.
- 이전 HEAD f8a94cef의 workflow 16개는 조회 시 모두 queued였다. 테스트 추가는 통과 증거가 아니다.
- 권장 실행: cargo test --manifest-path spikes/spike-v11-dev-checks/Cargo.toml --locked --test policy_advice; cargo test --manifest-path spikes/spike-v3-write/Cargo.toml --locked compose_policy_boundary_tests; cargo test -p aip-cli --test service --locked; 전용 PG17에서 product/tests/policy-residual-paths.test.mjs 및 policy/compose/extension 통합 시험. release gate는 승인이나 게시 작업으로 대체하지 않는다.
