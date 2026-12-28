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

## 실행 맵과 감독

[execution-map.json](execution-map.json)은 103개 정본 행의 파생 작업 맵이다. 작업 선택 전 해당 정본 행·의존성·최신 main·실제 작업자 상태를 확인하고, 작업별 증거와 차단 사유 및 다음 작업을 갱신한다. 작업 완료와 별도로 소유권의 heartbeat/만료를 관리한다.

`python3 scripts/validate-product-execution-map.py`는 로컬 맵의 구조, 정본 digest, 작업 ID와 분류, 의존성 참조, 증거 파일 포인터, 작업 소유권 만료를 확인한다. 종료 코드 2는 만료 lease를 실제 작업자와 대조해야 한다는 뜻이다. 맵 검사가 성공해도 작업 완료나 출시 준비를 의미하지 않으며, 자동 할당·상태 변경·원격 CI 실행은 하지 않는다. [감독 점검 증거](evidence/execution-lease-reconciliation-2026-12-28.md)를 참고한다.
