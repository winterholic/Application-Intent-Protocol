# AIP 백엔드 기능 포괄성 감사

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

> 2026-12-06 실행 백로그: [범용 백엔드 기능 포괄성 고도화 체크리스트](framework-completeness-checklist-2026-12-06.md) — 최신 제품 경로 기준 126개 작업·수용 조건·검증 및 진행 장부. 기존 105개 감사와 12월 안정화 계획을 연결하며 기존 구현을 중복 개발하지 않는다. 체크리스트는 정식 지원 판정이나 설계 승인 자체가 아니다.

> 2026-12-26 범위별 실행 근거: [G-02·EXEC-06·SEC-11·OPS-07·HTTP-11·RT-12·OPS-12 검증 장부](ops12-scoped-evidence-2026-12-26.md). 정확한 변경 SHA, 실제 회귀 및 미검증 경계를 분리한다. 체크리스트 72/126, RELEASE_BLOCKED는 변경하지 않았다.

> 최신 판정(2026-10-13): [기능 갭 표](capability-gap-2026-10-13.md)가 105개 항목을 현재 제품 코드로 다시 판정하고 Spring·NestJS·Django/FastAPI·Rails의 대표 구현과 비교한다. JS/TS·Python 확장 경로의 통제 점검과 남은 우선순위도 그 문서에 있다. 아래 감사와 matrix는 역사적 기록이다.

> 후속(2026-10-11): 이 문서와 아래 matrix는 `ecf3369` 기준의 역사적 감사다. 이후 동기 operation과 durable job·managed file/event·named HTTP broker가 제품 경로에 추가됐다. 최신 실행 계약은 [관리형 durable execution](../../product/MANAGED-EXECUTION.md), [동기 operation](../../product/EXECUTION.md)을 따른다. 당시의 미지원 판정과 제안은 현재 상태로 읽지 않는다.


> 2026-10-09 분석·제안 단계. [창시자 원문](../sources/founder-backend-capability-directive-2026-10-09.md)을 보관하고 제품/PoC 코드·공식 자료·실행 반례로 대조했다. 새 실행 모델의 대규모 구조 변경은 수행하지 않았다.

현재 서버 인프라 구현과 미지원 경계는 [INFRASTRUCTURE](../../product/INFRASTRUCTURE.md)를 따른다.

이 문단의 “현재 제품” 판정은 2026-10-09 감사 시점이다. 당시 데이터·정책·전이·제한 확장의 지원과 durable Job·외부 효과·managed file·realtime·catalog의 gap을 비교했다. 이후 구현 범위는 위의 현재 문서 링크를 확인한다. 짧은 순수 계산·일부 사용량 집계는 감사 당시에도 가능했으므로 “SQL 밖 기능은 전부 불가”라고 단정하지 않았다.

## 요청 결과물

| 결과물 | 파일 | 범위 |
|---|---|---|
| A Backend Capability Matrix | [전체 CSV](capability-matrix.csv), [읽기용 표](capability-matrix.md), [추가 수명 계약](additional-capabilities.md) | 원문 A~J 105개 최소 항목과 별도 본인 확인·동의/개인 데이터 수명. 전통 구현/현재 제품/PoC/현재·목표 Level/프론트·서버·확장/제약/OSS/우선순위/중복 제거 가설 |
| B SQL 편향 감사 | [sql-bias-audit](sql-bias-audit.md) | resource/PG/효과/수명/transport 결합 원인, SQL-free 의미 구분 |
| C 실행 모델 고도화 | [execution-model-proposal](execution-model-proposal.md) | 설계 관문 8개, L1–4와 효과·수명·의존 축, 공통 계약/전문 executor 경계 |
| D 실제 시나리오 | [scenarios](scenarios.md), [validation](validation.md) | commerce/approval/SaaS/integration/realtime/SQL 없는 작업. 시나리오별 8항목과 실제/PoC/가상 문법 구분 |
| E 구현 로드맵 | [roadmap-and-risks](roadmap-and-risks.md) | 반복 glue·AI 선택·재사용·위험·비용의 정성 비교와 수직 검증 관문 |
| F 위험·미해결 | [roadmap-and-risks](roadmap-and-risks.md), [cross-review](cross-review.md) | 독립 검토 정정/이견, 미검증 provider·OS·durability, 후속 작은 제품 허점 |
| 조사 근거 | [sources](sources.md) | 제품/PoC 경로, 6 framework+관련 실행 프로젝트 공식 문서, 실제 앱 pinned source/test, 16 root license 파일 |

## 읽는 기준

- 제품 지원은 `aip service`에서 도달하는 경로로 판단한다. root `aip-runtime` PoC 기능은 별도 표시한다.
- Level1–4는 표준화 위치이며 구현 현황 점수가 아니다. 목표 Level을 현재 지원으로 합산하지 않는다.
- 새 JSON/YAML 실행 계약은 가상 제안이며 최종 DSL/SDK/쓰기 모델 결정이 아니다. 기존 유효 문법은 원본 fixture/probe로 연결한다.
- 외부 소스 관찰, AIP 적용 추론, 실제 AIP 실행 결과, 미검증 가설을 분리한다. 외부 프로젝트 전체를 실행하거나 신규 의존성을 채택하지 않았다.
- 이번 검증은 포괄성 감사와 일부 반례의 증거다. 여섯 전체 업무 흐름을 제품에서 완성했다는 결과가 아니다. 생산성·성능 개선 수치는 측정하지 않았다.

## 후속 작업에서 유지할 기준

새 기능을 SQL/CRUD 테스트만으로 닫지 않는다. 해당 기능이 Job·event·external/file·realtime 경로에서도 권한·tenant·멱등·실행 비용·실패·취소 계약을 유지하는지 확인한다. 반복되는 L4 glue부터 L1–3 후보를 찾고, 특수 알고리즘을 무리하게 DSL화하지 않는다. 실행 근거 없는 지원 주장이나 정정 전 독립 초안을 정본으로 사용하지 않는다.

## 진행 장부 자동 집계

저장소 루트에서 `node plan-docs/backend-capability/status-report.mjs`를 실행하면 105개 역사적 기능과 126개 작업을 별도 분모로 유지한 JSON을 얻는다. `totals`, `byGroup`, `byPriority`는 전체·분야·우선순위별 상태 집계이며 `closed`는 DONE과 RESOLVED_BY_DESIGN의 합이다. `remaining`은 나머지 모든 상태(설계/환경 차단 포함)를 센다. 정식 제품 지원율 또는 실제 실행 성공률이 아니다. `node --test plan-docs/backend-capability/check-crosswalk.test.mjs plan-docs/backend-capability/status-report.test.mjs`는 이름/ID 매핑, 분모, 상태 및 집계 정합성을 검증한다.

### 수용·감사·증거 통합 조회 (G-07)

`node plan-docs/backend-capability/coverage-evidence-report.mjs`는 위의 기존 두 집계기를 재사용해 역사적 CSV 105개(A–J), 현재 감사 107개(A–K), 체크리스트 126개를 세 가지 분모로 분리한 JSON을 만든다. 역사적/목표 Level, 원본 및 현재 감사 연결(차이가 있는 ID 별도 표시), 상태와 부분 증거, 실행 SHA/run/job/test/한계를 연결한다. K01/K02는 원본 CSV에 없으므로 메타데이터가 null이다. 여러 감사 항목을 통해 같은 증거에 닿는 경우 중복 없이 표시하지만, 그 연결은 작업 수용 증거가 아니다. CSV의 인용 및 열/ID/이름 드리프트와 기존 ledger 참조·상태 오류는 fail-closed 처리한다.

기준 `027da49bbb7a34e68d7685a61c9664d869aea949`: 29/126 DONE, 81/107 부분 실행 증거 연결, 26 미검증, 36 실행 증거 그룹, 원본 대응과 현재 대응이 다른 ID 50개. 마지막 수치는 두 감사 시점의 연결 차이를 드러낸 것이며 그 자체로 오류나 기능 부족 판정이 아니다. 실제 현재 Native/Declarative/Extension 분모, adapters/SDK 및 제품 구현 판정은 별도 수용 조건이다. 기존 수용/지원/출시 상태를 변경하지 않는다.

`node --test plan-docs/backend-capability/check-crosswalk.test.mjs plan-docs/backend-capability/status-report.test.mjs plan-docs/backend-capability/coverage-evidence-report.test.mjs` 16/16 PASS 및 `node plan-docs/backend-capability/checklist-progress.mjs --self-test` 24 PASS (Node 24.24.0). 이 체크포인트는 G-07 정적 집계 개선만 입증하고 실DB/SDK/provider 검증은 NOT RUN이다.

### 확장 중복 후보 조회 (DX-06)

[2026-12-24 실행 근거](dx06-projection-reuse-evidence-2026-12-24.md)는 실제 historical application evidence (retired; not current proof) 읽기/Job projection 중복 제거 및 historical application evidence (retired; not current proof) 효과 순서의 부정 대조를 기록한다. 범위를 고정한 Python AST 후보 보고서와 offline 회귀를 추가했으며 생산성 및 공식 제품 지원은 추정하지 않는다.
