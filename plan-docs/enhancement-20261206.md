# AIP 후속 고도화 실행 계획 (2026-12-06)

기준 main: `57f04b31823642b9c98bdc2043d448ab3b00a603`. 사용자 지시: 코드 개선 우선, 대규모 검증 후순위, 독립 단위별 main 반영. 출시/태그/패키지 게시/운영 DB 변경 금지. 제품 경로 `aip service` 우선; PoC 성과와 구분한다. 기존 [원칙](../docs/PRINCIPLES.md), [1차 안정화](stabilization-20261206-package1.md), [교차 감사](stabilization-20261206-cross-review3.md)를 유지한다.

## 작업 순서 및 완료 조건

| ID | 범위 | 구현 목표 / 경계 | 상태 |
|---|---|---|---|
| CORE-01/02 | sema, identity, SQL/SDK facts | 공유 PK chain 해석 및 cycle/invalid target 처리, 소비 경로 대조. 기존 digest/외부 채택 영향 분리 | 부분 반영 |
| CORE-03/04 | SQL generation, migrate/adopt | identifier namespace와 기존 schema 비교/upgrade 경로의 잔여 결함을 좁게 수정; 자동 데이터 삭제 금지 | 대기 |
| CORE-05/07 | scalar, arithmetic, time | compiler/runtime/SDK 범위 불일치 수정; 새로운 int64 wire 의미는 별도 결정 | 대기 |
| CORE-08 | CLI/service compiler | check/gen/init/migrate/serve의 공유 검증 경계 대조; target-specific 검증을 무조건 강제하지 않음 | 대기 |
| SEC-11/13 | reference, worker grants | caller-supplied refs와 delegated refs 구분, 기존 access 경계의 누락 수정; 의미 변경 별도 결정 | 대기 |
| SEC-12/14/15 | policy, auth, diagnostics | tenant 관계 경로 및 재인가/오류 노출 검사; actor/tenant 의미 무단 변경 금지 | 대기 |
| RUN-09/12/13 | transport, job, pool | committed outcome 보존, deadline 및 취소/정리 경계 일치; 동기/비동기 tx 경계 유지 | 대기 |
| RUN-10/11 | durable effect/job | pending/unknown 복구 가능성 개선; 외부 mutation 자동 재실행 금지 | 대기 |
| SDK-01/03 | TS/Python clients | 응답 검증 및 상태 분류 차이를 대조, 기존 유효 호출 유지 | 부분 반영 |
| DX-07/09/11 | capabilities, diagnostics, explain | 기존 카탈로그와 분석 기능 재사용, 정보 공개 범위 변경은 분리 | 대기 |

## 작업 방식
- 각 묶음 착수 시 최신 main 및 관련 실제 코드 확인, 중복 변경 제외. 작은 의미 보존 변경과 회귀 소스를 우선한다. 같은 핵심 파일의 충돌을 피한다.
- 작업 단위별 커밋/기록. 기존 정의의 공개 의미, wire, digest, DB schema 변경이 필요한 경우 영향과 대안 기록 후 승인 범위 분리. 새 문법은 다섯 작성 형식 고려.
- 전체 Rust/PG/SDK/릴리스 검증은 후순위. 가능한 경량 정적 확인만 실행하고, 추가한 회귀를 통과로 기록하지 않는다. CI 대기로 독립 작업을 중단하지 않는다.
- 완료 기준: 코드 변경, 회귀 소스, 변경 범위/한계, 검증 상태를 구분. 미구현 작업은 명시한다.

## 진행 기록
- 계획 수립. 이후 커밋 및 미검증 항목을 아래에 누적한다.

### 1차 코드 반영
- `3a484ca4` CORE-01/02: sema에서 공유 PK의 실제 identity kind를 root까지 순회. 직접 FK 대상은 유지하며 숫자/UUID 연쇄 테스트 추가. rootless cycle은 기존 숫자 fallback을 유지(유효성 변경 미결정). 기존에 잘못된 UUID facts/digest와 배포 schema의 자동 이관은 하지 않음. SQL `id_kind`는 이미 facts를 읽으므로 별도 런타임 추론을 추가하지 않았다. 전체 소비 경로 및 external adoption 검토는 남음.
- `3bf2caff`, `fe13925d` SDK-01/03: Python bundle/compose 응답이 요청 연산의 수/순서/생성 resource 및 ops span과 일치하는지 검사. 잘못된 성공 및 boolean ok가 없는 오류를 미확정으로 유지. 기존 no-compose legacy 응답 허용. 회귀 추가. identity 값 종류 전체 검증은 별도.
- `973ec169`, `65f38613` SDK-01/03/RUN-09: 이전 apply 호출에서 남은 pending key의 첫 재시도도 실행 전 거절을 확정 실패로 처리하지 않도록 TS와 정합화. 명시 key 없이 동일 요청을 복구하는 회귀 추가. 메타데이터 recovered도 이전 호출 복구를 표시.
- 확인: 원격 ref 반영 성공. Rust/Python 전체 빌드와 DB/SDK 테스트 미실행. 새 회귀는 작성만 했음.
