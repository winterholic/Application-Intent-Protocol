# AIP 1.0 제품 표준 및 최종 고도화 프로그램

- 제정: 2026-12-28, 창시자와의 제품 철학·출시 방향 논의에 따른 문서화.
- 기준선: main bab925771de8d0088ebbcdbfa86faaeadef09972; 기존 RC 7262182b, Actions 52109405033 및 PostgreSQL soak 52109438384. 기존 증거는 해당 SHA의 결과이며 신규 기준 충족 증거가 아니다.
- 상태: 제품 목표와 실행 관리의 정본. 상세 기술 선택은 검증·결정 대상으로 유지한다. RELEASE_BLOCKED 유지.
- 범위: 기존 저장소 정제 및 1.0 고도화. 신규 저장소 생성·이관·이력 재작성·공개 범위 변경·태그·배포·registry 게시는 별도 창시자 승인 전 금지.

## 반드시 읽을 순서

| 순서 | 문서 | 책임 |
| --- | --- | --- |
| 1 | [PRODUCT-VISION](01-PRODUCT-VISION.md) | 제품의 목적, 양립해야 할 가치, 판단 사례 |
| 2 | [TARGET-ARCHITECTURE](02-TARGET-ARCHITECTURE.md) | 공통 의미·실행·설정·확장 모델과 내부 정제 |
| 3 | [CAPABILITY-STANDARD](03-CAPABILITY-STANDARD.md) | 영역별 현재 기준선, 목표 UX, 변형·조합·확장 |
| 4 | [IMPLEMENTATION-CHECKLIST](04-IMPLEMENTATION-CHECKLIST.md) | 신규 작업 정본, 수용 조건, 실행 순서 및 상태 |
| 5 | [VALIDATION-STANDARD](05-VALIDATION-STANDARD.md) | 기능·비교·AI 일관성·운영 검증 및 지표 |
| 6 | [RELEASE-GATE](06-RELEASE-GATE.md) | 출시 필수·선택 조건, 증거와 결정 절차 |

## 적용 방법

창시자가 명시한 원칙과 최신 지시가 우선한다. 기존 [PRINCIPLES](../../docs/PRINCIPLES.md), [2026-10-03 원문](../sources/founder-integrated-directive-2026-10-03.md), [2026-10-09 원문](../sources/founder-backend-capability-directive-2026-10-09.md)을 이 표준과 함께 읽는다. 기존 결정·공개 계약을 조용히 변경하지 않는다. 충돌 시 영향과 대안을 기록하고 필요한 결정만 분리한다.

이전 [126개 장부](../backend-capability/framework-completeness-checklist-2026-12-06.md), [FINAL-01~18](../final-1.0/LEDGER.md), [최종 보고](../final-1.0/FINAL-REPORT.md), [지원표](../../product/SUPPORT.md)는 과거 증거와 현재 제품 상태의 정본이다. 신규 체크리스트의 DONE으로 자동 이월하지 않는다. 이미 충족한 기능은 증거를 연결해 재사용하고 재구현하지 않는다.

제품 기능의 현재 지원 여부와 목표 수준은 별개다. 이 문서의 목표, 가상 문법, 성능 수치 및 우선순위는 현행 구현이나 출시 승인으로 홍보하지 않는다. 기존 제품 문서는 코드 및 실제 검증과 함께 갱신한다.

## RC-01 재사용 도구

- [최신 구조 검사 및 증거 탐색](evidence/RC-01-structural-reconciliation-2026-12-30.md): 이전 126개와 신규 103개 ID·상태·의존성 검사, 최근 실행 증거의 후보 연결. 수용 완료 판정이 아니다.
- `node tools/audit-product-standard.mjs --self-test --json`: 구조 오류 및 분모 변경 탐지, P0의 선언상 DONE 아닌 수와 DONE 상태의 미완료 선행 항목을 기계 판독 결과로 출력. `--require-no-done-dependency-conflicts`를 별도로 지정하면 선언상 DONE의 미완료 선행 항목이 있으면 실패한다. 기본 구조 검사와 별개이며 어느 쪽도 제품 수용·출시 합격을 뜻하지 않는다.

## Execution queue (read-only)

- `node tools/plan-product-standard.mjs --json` derives an ordered queue from the current structural audit, including all 103 registered tasks, exact checklist titles, acceptance and verification criteria, existing states, transitive acceptance blockers and downstream open P0 dependencies. The `taskMap` in the JSON result is keyed by task ID, so agents can retrieve the complete acceptance scope without a second checklist parse. The text output groups independent work into A–G batches; `--frontier` shows only dependency-ready work, parallel investigation count, root prerequisites with overlapping downstream P0 impact, and explicit blockers/conflicts; unresolved acceptance prerequisites do not prohibit investigation or implementation. Explicit environment/decision blockers and deferred work are separate. No task state is changed and no release is authorized.
- `node --test tools/product-standard-queue.test.mjs` checks planning invariants and the real ledger; this suite is also part of the existing portable and full verification path. A missing or invalid audit fails closed. Independent product execution and review remain required.
