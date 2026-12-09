# AIP 범용 백엔드 기능 포괄성 고도화 — 실행 체크리스트

> 작성: 2026-12-06. 감사 기준 main `e42d41dad738e87656d966314610d097a28c9bc8`.
> 상태: [추천] 실행 백로그. 창시자 요청에 따라 누락/제약을 추적하는 문서이며 신규 DSL·wire·보안 의미·출시 승인은 아니다.
> 목표: 일반 백엔드 프레임워크로 가능한 업무를 AIP 제품 경로에서 안전하고 자연스럽게 수행하도록 확장한다. 단순 기능 수 증가보다 앱별 반복 코드와 별도 서버 필요성을 줄이는 것이 목적이다.

## 1. 기준과 범위

- 원칙: [창시자 기능 포괄성 지침](../sources/founder-backend-capability-directive-2026-10-09.md), [문서 규칙](../00-rules.md), [설계 원칙](../../docs/PRINCIPLES.md).
- 기존 감사: [105개 matrix 및 근거](README.md), [10월 재감사](capability-gap-2026-10-13.md), [추가 수명 기능](additional-capabilities.md), [공식 비교 자료](sources.md), [시나리오](scenarios.md).
- 기존 안정화 정본: [12월 6일 후속 고도화](../enhancement-20261206.md). CORE/SEC/RUN/SDK/DX의 코드 개선은 그 문서에서 추적하며 아래 항목은 기존 작업을 참조한다. 중복 구현하지 않는다.
- 제품 기준: [SUPPORT](../../product/SUPPORT.md), [LIMITS](../../product/LIMITS.md), [제품 문법](../../spec/definition-syntax.md), [MANAGED-EXECUTION](../../product/MANAGED-EXECUTION.md), [EXECUTION](../../product/EXECUTION.md), [INFRASTRUCTURE](../../product/INFRASTRUCTURE.md), [SDK](../../product/SDK.md), [RELEASE-GATE](../../product/RELEASE-GATE.md).
- `aip service`와 `.aip`/다섯 작성 형식이 기준이다. `.aipoc` PoC, feature-only, adapter-specific, 실 provider 미검증은 별도 분류한다. 공식 지원표의 19개 후보(지원 11/조건부 7/제외 1)는 11월 감사 시점의 판정이며 이 체크리스트의 분모가 아니다.
- 12월 6일 기준 코드에서 물리 삭제와 연관 행 삭제가 존재하고, bundle/compose, durable job, 외부 HTTP·webhook, SSE/WS, 파일, RAG, MySQL 등의 경로도 존재한다. 오래된 갭 판정을 그대로 믿고 재개발하지 않는다. 최신 CI semantic conformance는 fmt 단계 실패가 확인되었고 다른 workflow는 아직 완료되지 않았다. 최신 개선의 전체 실행은 미확인이다.

## 2. 실행 규칙 (다음 작업자 필독)

1. 최신 main, 관련 AGENTS.md가 존재하면 해당 지침, 위 정본 및 관련 코드/테스트를 먼저 확인한다. 아래 미체크는 **작업 필요 또는 재검증 필요**이지 전부 미구현이라는 뜻이 아니다. 이미 구현되었으면 최소 증거로 확인하고 누락만 개선한다.
2. P0=안전성·기준선·실행 차단, P1=범용성 핵심, P2=활용성/운영 확장, P3=수요 확인 후 결정. 우선순위는 제안이다. 선행 조건 없는 작업을 묶어 진행하되, P0 결함에 의존하는 새 기능을 완료 처리하지 않는다.
3. 기존 계약 유지 범위의 구현은 관련 작업을 묶어 진행한다. 공개 의미·DSL·wire·fingerprint·권한 모델·DB schema·ABI에 중대한 변경이 필요하면 최소 2개 대안과 실제 사례, 보안/호환/비용 비교를 기록한다. 기존 결정 문서에 연결하고 창시자 결정이 필요한 것만 별도 표시한다. 승인 전 가능한 실험/반례/독립 작업은 계속한다. 일괄적인 설계 승인으로 해석하지 않는다.
4. L1(내장), L2(선언 조합), L3(재사용 서버 명세), L4(JS/TS·Python 확장)를 구분한다. 표준화가 불필요한 특수 알고리즘은 L4가 올바른 종결이다. 정책 우회 raw SQL, unrestricted worker/network, 임의 endpoint 실행은 해결책이 아니다.
5. parser/정규 의미 모델/facts, 다섯 작성 형식, compiler, planner/SQL, runtime, 권한·budget, SDK, migration, 문서에 영향을 주는 경로를 확인하고 하나의 의미 계약을 재사용한다. DB adapter/feature 별로 범위를 명시한다.
6. 각 작업은 정상/실패/권한/경계/동시성 중 해당되는 회귀를 작성한다. 실행 가능한 소규모 테스트와 fmt를 수행하고, 실제 PG/SDK/provider/부하 시험은 필요한 환경에서 실행한다. 작성만 한 테스트와 실행 통과를 구분한다. CI 대기나 설계 대기 때문에 독립 작업을 멈추지 않는다.
7. 최신 main 기준 작업 단위별 커밋과 push, 체크리스트 기록 갱신. 동시 편집 시 최신 변경을 보존하고 같은 항목/핵심 파일을 중복 작업하지 않는다. 브랜치 분산을 기본으로 삼지 않는다. 기존 사용자 작업을 되돌리거나 강제 push하지 않는다.
8. 출시/태그/패키지 게시/운영 DB 변경은 별도 승인 전 금지. 테스트는 전용 DB/fixture로 수행. 외부 provider 계정·장비가 없으면 검증 대기로 남긴다.
9. 미완 항목을 전부 처리할 때까지 가능한 작업 묶음을 계속 진행하되 실제 환경 차단/설계 승인 필요/사용자 요청 중지와 구별한다. 모든 완료 주장에는 evidence가 필요하다. 체크리스트 완료 후에도 기록을 삭제하지 않고 최종 결과·기존 105개 ID 대응을 남긴다.

### 상태 및 체크 규칙

- `[ ]` OPEN / IN_PROGRESS / IMPLEMENTED_UNVERIFIED / BLOCKED_DECISION / BLOCKED_ENV / VERIFIED_PENDING_REVIEW. 상태 변경은 ID 옆에 명시하고 아래 증거 장부에 기록한다.
- `[x]` DONE: 정의된 수용 조건에 해당하는 구현·실행 증거와 main SHA가 있고 필요한 문서가 반영되었다. 이미 지원되던 기능도 증거 확인 후 DONE 처리한다.
- `[x]` RESOLVED_BY_DESIGN: 실제 수요/비용/원칙 검토로 L4 또는 외부 도구가 올바른 답임을 확인하거나, 필요 없는 기능으로 판정한 경우. 의도적 제외·공개 계약 변경 등 창시자 결정 대상은 승인 링크가 있어야 한다. 구현 지원 수에 합산하지 않는다.
- BLOCKED_DECISION/BLOCKED_ENV를 완료로 처리하지 않는다. 작업을 추가할 때 기존 ID를 바꾸지 않고 하위 ID를 추가한다. 체크리스트 항목 삭제 대신 사유와 대체 ID를 기록한다.

### 의존관계 및 권장 작업 묶음

G-01~05 및 기존 안정화 P0를 먼저 다루면서 독립적인 표현력 반례를 준비한다. DATA-01~07(집계), DATA-08~12(관계/페이지), DATA-16~19(표현식/타입), SEC-01~05(정책), EXEC-01~08(확장/조합), JOB-01/07(복구), HTTP-01~05(통신), OPS-01~06(호환성) 단위로 수직 구현한다. RT-03은 SEC-02, HTTP-06은 SEC-09/10, EXEC-02는 DATA-17/18, JOB-04/06은 JOB-01/07, RT-11은 HTTP-04/05에 의존하거나 연계된다. DX 및 APP 시나리오는 각 구현과 함께 증분 갱신한다. 동일 파일 변경이 겹치면 순차 작업한다.

## 3. 작업 체크리스트

각 항목은 우선순위, 실제 작업, 수용 조건을 포함한다. 최초 상태는 모두 OPEN(재검증 포함)이며 검증 완료 수치가 아니다.

### G. 기준선·통합 검증 (P0) (7개)

- [ ] **G-01 [P0] 기준선 고정 및 기존 105개 갭 재판정 [IN_PROGRESS]** — 10월 matrix 105개+additional-capabilities 전체를 최신 제품 호출 경로에 매핑하고 중복·누락·지원 증거를 기록; 물리 삭제처럼 이미 구현된 것은 재구현 금지. **수용:** 각 기존 ID의 새 ID 또는 유지 사유와 제품 소스·테스트 SHA가 존재.
- [ ] **G-02 [P0] 오늘 안정화 10묶음 검증 [IN_PROGRESS]** — enhancement-20261206.md의 CORE/SEC/RUN/SDK/DX 잔여를 해당 정본에서 해결; formatting, build, lint, 회귀 실패부터 복구. **수용:** 고정 SHA의 fmt/build/clippy 및 해당 Rust/TS/Python/PG 회귀 결과; 실패·미실행 분리.
- [ ] **G-03 [P0] 제품 경로와 PoC 분리 [IN_PROGRESS]** — aip service에서 CLI→compiler→runtime→SDK→DB까지 연결된 기능과 .aipoc/feature 전용을 분류. **수용:** PoC 성공을 제품 지원으로 합산하지 않는 실행 가능한 지원표.
- [ ] **G-04 [P0] 기능 지원 문서 최신화 [IN_PROGRESS]** — SUPPORT/LIMITS/README/COMPATIBILITY/SDK/INFRASTRUCTURE 사이의 오래된 판정 및 상충 문구 확인. **수용:** 실제 실행 증거와 지원 정책이 일치; 정식 지원 확대는 별도 승인.
- [ ] **G-05 [P0] 제품 CI 검증 기준 [IN_PROGRESS]** — rolling main과 고정 후보의 증거 분리, 필요한 workflow와 feature matrix 확인. **수용:** 동일 SHA에 결과를 연결하고 실패·취소·대기·미실행을 통과로 세지 않음.
- [ ] **G-06 [P1] 비교 기준선 구축 [IN_PROGRESS]** — Spring Boot+JPA/QueryDSL, Django ORM, FastAPI, NestJS 등 공식 문서와 실제 앱의 동일 업무를 비교; 공식 모듈과 서드파티 구분. **수용:** 시나리오마다 입력·기대 출력·권한·DB 효과·실패 조건 및 출처 고정.
- [ ] **G-07 [P1] 지원 매트릭스와 측정 자동화 [IN_PROGRESS]** — 기존 matrix 재사용, ID별 구현 위치/Level/adapter/SDK/증거/상태와 시나리오 연결. **수용:** 누락·중복 ID를 검출하고 native/declarative/extension/unsupported 분모 공개.

### DATA. 데이터 표현력·영속성 (24개)

- [x] **DATA-01 [P1] AVG [DONE]** — 빈 집합, null, 정밀도 및 결과 타입을 명시한 집계. **수용:** 실제 PG와 SQL oracle 결과 일치; 비인가 행 미집계.
- [x] **DATA-02 [P1] COUNT DISTINCT [DONE]** — 중복·null 의미와 비용 제한을 정한 집계. **수용:** 중복 포함 데이터, 빈 집합, 권한 경계 회귀.
- [x] **DATA-03 [P1] 계산 집계 [DONE]** — 수량×단가 등 typed expression을 DB에서 계산; overflow/rounding 규칙. **수용:** 대량 데이터를 worker로 전송하지 않고 SUM 결과 SQL oracle 일치.
- [x] **DATA-04 [P1] 다중 GROUP BY [DONE]** — 범주+월 등 제한된 그룹 키 조합과 결과 계약. **수용:** 다중 그룹, null 그룹, 결과 순서·상한 검증.
- [x] **DATA-05 [P1] 날짜·시간 그룹화 [DONE]** — day/week/month 및 timezone 경계; Date/Time 혼동 방지. **수용:** 월말·DST·UTC 및 타임존 회귀.
- [x] **DATA-06 [P1] HAVING 및 집계 결과 정렬 [DONE]** — 집계 후 조건·정렬·페이지를 허용 목록으로 표현. **수용:** 순위/상위 N 결과, tie-break, 비용 검증.
- [ ] **DATA-07 [P1] 집계 타입 확장 [VERIFIED_PENDING_REVIEW]** — Decimal min/max 및 필요한 standalone/row aggregate 타입 지원 범위 대조. **수용:** 빈 집합, precision, null, overflow 일관성.
- [ ] **DATA-08 [P1] 관계 필드 필터 [IMPLEMENTED_UNVERIFIED]** — 허용된 to-one/to-many 경로의 필터 및 exists/any/all 의미 검토. **수용:** 숨겨진 관계·필드가 필터 오라클이 되지 않고 결과 일치.
- [ ] **DATA-09 [P1] 관계 필드 정렬 [IMPLEMENTED_UNVERIFIED]** — 권한이 있는 관계의 정렬과 tie-break. **수용:** null 관계·중복·권한 거절·cursor 테스트.
- [ ] **DATA-10 [P1] 다단계 관계 탐색 [VERIFIED_PENDING_REVIEW]** — 중첩 traverse와 fan-out/depth 비용 계산. **수용:** 2~3단계 조회의 정책 상속 및 상한 검증.
- [x] **DATA-11 [P1] NULL cursor 페이지 [DONE]** — 정렬 방향 및 null first/last, 복합 keyset. **수용:** 중복·누락 없이 전체 페이지 순회.
- [x] **DATA-12 [P1] 복합 검색 조건 [DONE]** — 안전한 AND/OR/NOT 및 관련 predicate, 필터 조합 한도. **수용:** 중첩·빈 조건·SQL injection·비용 우회 반례.
- [ ] **DATA-13 [P1] Full-text search [IMPLEMENTED_UNVERIFIED]** — PoC와 제품 격차 조사, 언어·랭킹·색인·검색 권한을 제한 선언으로 제공. **수용:** PG tsvector 등 실제 검색 및 비인가 결과 제외.
- [ ] **DATA-14 [P2] Window function [IN_PROGRESS]** — 순위/이동 평균/누적 합 등 반복 수요 우선; 무제한 SQL 노출 금지. **수용:** partition/order/frame 결과 및 비용 oracle.
- [ ] **DATA-15 [P2] 복잡한 서브쿼리·CTE [IN_PROGRESS]** — 대표 업무에서 필요한 상관 조회와 중간 집합을 안전한 조합으로 제공할지 검토. **수용:** 최소 2개 실제 사례, 정책·budget 적용; 임의 SQL 허용을 전제하지 않음.
- [ ] **DATA-16 [P1] 산술·표현식 [VERIFIED_PENDING_REVIEW]** — 곱셈·나눗셈·복합 산식·시간 계산의 typed 표현력 검토. **수용:** 0 나누기·overflow·반올림·null·기존 산술 회귀.
- [ ] **DATA-17 [P1] 배열 타입 [VERIFIED_PENDING_REVIEW]** — typed list, 길이·원소 null·중첩 비용 계약; Json 우회 감소. **수용:** 5개 작성 형식, TS/Python, worker 왕복 및 악성 입력.
- [ ] **DATA-18 [P1] 구조화된 객체 타입 [VERIFIED_PENDING_REVIEW]** — nested record/optional·nullable 구별과 정형 검증. **수용:** 생성 SDK·서버·worker의 동일 검증, 추가/누락 필드 사례.
- [ ] **DATA-19 [P2] Float 및 큰 정수 [VERIFIED_PENDING_REVIEW]** — Float/NaN/Infinity와 int64 wire 필요성·Decimal 대안 비교. **수용:** 정밀도 손실·직렬화 테스트; 기존 Id/Int 계약 무단 변경 금지.
- [ ] **DATA-20 [P1] Bulk 작업 [IN_PROGRESS]** — bulk create/update/delete와 성공·원자성·부분 실패 모델 비교. **수용:** 한도, rollback, 중복 key, 항목별 결과 계약.
- [ ] **DATA-21 [P1] 복합 upsert 및 uniqueness [IN_PROGRESS]** — 기존 create/transition으로 처리 가능한지 먼저 검증; conflict target·인가 계약. **수용:** 동시 요청, 타 테넌트 충돌, 중복 생성 방지.
- [ ] **DATA-22 [P2] 조회 캐시 [IN_PROGRESS]** — SDK 캐시와 별개로 서버 캐시 필요성, invalidation·권한 scope·TTL. **수용:** 쓰기/권한 변경/배포 이후 stale 및 다른 actor 유출 방지.
- [ ] **DATA-23 [P2] 검증·정규화 [IN_PROGRESS]** — 자주 쓰는 문자열·날짜·입력 변환/교차 필드 제약을 공통화. **수용:** 경계값과 정규화 결과의 compiler/runtime/SDK 정합.
- [ ] **DATA-24 [P2] 인덱스·쿼리 진단 [IN_PROGRESS]** — 기존 migration/index 지원 확인, explain 및 index 제안/관리. **수용:** 실행 계획·마이그레이션·식별자 충돌; 실제 DB 측정.

### SEC. 인증·인가·정책 (14개)

- [ ] **SEC-01 [P0] 공개 count 가시성 [BLOCKED_DECISION]** — 현재 의도적 public count 계약과 row policy의 차이 검토; 명시 공개/호환 정책 대안. **수용:** 숨은 행 추론 및 caller filter 반례; 기존 공개 의미 변경 승인 필요.
- [ ] **SEC-02 [P0] 테넌트 자동 격리 [IN_PROGRESS]** — 현재 명시적 predicate와 PoC를 대조; actor/tenant membership 및 활성 테넌트 모델 설계. **수용:** read/create/apply/bundle/compose/aggregate/job/extension/events 전 경로의 교차 tenant 공격 테스트.
- [ ] **SEC-03 [P1] 재사용 RBAC/ABAC [IN_PROGRESS]** — 역할/권한/조직 membership의 반복 정책을 단일 정의로 재사용. **수용:** 역할 폐기·권한 변경·동일 정책 다중 경로 검증.
- [ ] **SEC-04 [P0] 참조·위임 권한 [IN_PROGRESS]** — SEC-11/13 정본과 연결; literal/delegated ref, internal 전이 grant. **수용:** 권한 없는 FK 주입, 복사된 값, 관계 경로 및 race 회귀.
- [ ] **SEC-05 [P0] 재인가 원자성 [IN_PROGRESS]** — SEC-12/14/15 정본과 연결; snapshot/lease/결과 반환 경계 대안. **수용:** 권한 변경·token revoke·deploy 변경 중 조회/효과 실DB 동시 시험.
- [ ] **SEC-06 [P1] API Key 및 기계 인증 [IN_PROGRESS]** — 기존 credential_auth와 IdP client credentials 지원 확인; key scope·rotation·revocation 필요성. **수용:** 키 유출 범위·만료·폐기·rate limit 및 기존 JWT 회귀.
- [ ] **SEC-07 [P2] 관리자 대리·위임 접근 [IN_PROGRESS]** — PoC와 제품 차이, 제한된 delegation과 audit 모델. **수용:** actor/subject 구분·권한 상승 방지·만료 및 추적.
- [ ] **SEC-08 [P1] 외부 IdP 호환 [IN_PROGRESS]** — 실계정 OIDC/JWT·issuer/JWKS rotation·audience 및 세션 복구. **수용:** 실 provider 또는 명시 fixture 증거, 실패 닫힘; 자체 로그인 서버는 목표 아님.
- [ ] **SEC-09 [P1] 저장 암호화 [IN_PROGRESS]** — 기존 aip-crypto/encryption 구현 재사용, 활성화 게이트와 key rotation 검증. **수용:** 암호화 필드 CRUD/검색/백업/재키/권한 및 실제 DB; 미지원 조합 명시.
- [ ] **SEC-10 [P2] 비밀 관리 [IN_PROGRESS]** — env 외 secret provider/Vault/KMS 어댑터 검토. **수용:** worker 및 로그 비밀 노출 차단, rotation·provider 장애.
- [ ] **SEC-11 [P1] 감사 범위 [IN_PROGRESS]** — 전이·확장·job·보상·관리자·외부 효과의 audit 연결. **수용:** 민감 값 redaction, actor/trace/key, rollback 후 허위 기록 방지.
- [ ] **SEC-12 [P2] Rate limit·quota 확장 [IN_PROGRESS]** — 기존 fixed window 기준, tenant/route/action·분산 정책. **수용:** 다중 instance·race·revoke, 비용 상한; DDoS는 proxy 책임.

- [ ] **SEC-13 [P1] 본인 확인 및 계정 수명 (K01) [IN_PROGRESS]** — 기존 JWT/IdP, ariari PoC와 제품 경로를 대조하고 일회용 확인 코드·초대/계정 연결의 반복 구현을 검토한다. **수용:** 목적/주체/대상 바인딩, 만료·단일 소진·재전송·실패 시도 보존·계정 열거 방지 및 외부 발송의 효과 경계 검증; 자체 IdP 구현을 전제하지 않음.
- [ ] **SEC-14 [P1] 동의 및 개인 데이터 수명 (K02) [IN_PROGRESS]** — 기존 CMS/ariari PoC와 제품 권한·Job·파일 경계를 대조해 동의 버전/철회, 본인 export/erase 및 retention을 검토한다. **수용:** 대리·tenant 접근 차단, export 파일 만료·erase 참조/감사 충돌·외부 저장소 부분 실패와 복구 검증; 법률 적합성 보장 주장 금지.

### EXEC. 관리형 확장·업무 표현력 (12개)

- [ ] **EXEC-01 [P1] 확장 ABI 안정화 [IN_PROGRESS]** — Node/TS/Python 공식 ABI, 입력·출력·capability·오류·version 및 호환 계약. **수용:** 동일 fixture 양 언어 실행, 구버전 호환 및 부정 호출 검증.
- [ ] **EXEC-02 [P1] 확장 타입 계약 [IN_PROGRESS]** — DATA-17/18과 연결; 배열/객체/union 필요성 및 SDK 생성. **수용:** Json 임의 검증 반복 감소, 서버와 worker 오류 경계 동일.
- [ ] **EXEC-03 [P1] 확장 접근 능력 [IN_PROGRESS]** — ctx.data.read/aggregate/create/apply 및 각 adapter 차이, pagination/stream 필요성. **수용:** 공개와 internal grant 및 actor 정책 보존, 트랜잭션 중 실패 rollback.
- [ ] **EXEC-04 [P1] 중간 결과 조합 [IN_PROGRESS]** — bundle/compose의 typed refs와 조건부 단계 결과 전달 확대. **수용:** 선행 결과 타입/소유권·미실행/rollback·멱등성 검사.
- [ ] **EXEC-05 [P1] 조건 분기·반복 [IN_PROGRESS]** — 자주 반복되는 조건/ bounded iteration을 L2/L3로 처리할지 비교. **수용:** 정원/승인/재고 사례에서 코드 감소, 비용 상한 및 무한 실행 방지.
- [ ] **EXEC-06 [P1] 업무 규칙 재사용 [IN_PROGRESS]** — predicate/check/invariant/state machine의 재사용성과 cross-resource rule 검토. **수용:** 같은 규칙을 읽기/쓰기/job 경로에 복붙하지 않고 검증.
- [ ] **EXEC-07 [P2] 트랜잭션 세부 제어 [IN_PROGRESS]** — savepoint/전파/격리 수준 필요성과 단일 원자성 원칙 비교. **수용:** 동시성 및 부분 실패 oracle; 위험한 임의 tx 접근 금지.
- [ ] **EXEC-08 [P1] 업무 오류 계약 [IN_PROGRESS]** — ctx.reject가 read/write/job에서 일관되게 동작하는 범위 확인 및 개선. **수용:** 업무 거절/worker 오류/인프라 오류 구분, 내부 정보 비노출.
- [ ] **EXEC-09 [P2] 재사용 확장 모듈 [IN_PROGRESS]** — 버전 고정·의존성·허용 capability·패키지 무결성. **수용:** 두 앱에서 같은 모듈 재사용, 권한 확대·dependency 오류 검출.
- [ ] **EXEC-10 [P2] Middleware/Interceptor 대안 [IN_PROGRESS]** — 인증·로깅·변환·검증 등 반복 요구를 제한된 lifecycle hook으로 해결할지 검토. **수용:** hook이 정책/멱등/감사를 우회하지 않으며 실패 경계 명확.
- [ ] **EXEC-11 [P1] 확장 실행 리소스 [IN_PROGRESS]** — RUN-09/12/13과 연결; deadline/cancel/IPC/cgroup/Seatbelt/pool 회수. **수용:** 장애 주입 시 orphan/connection/slot leak 및 committed outcome 손실 없음.
- [ ] **EXEC-12 [P2] 특수 알고리즘 escape hatch [IN_PROGRESS]** — 이미지/추천/ML/수치 계산용 라이브러리와 sandbox 자원 요구 검토. **수용:** 대표 패키지 실행 및 비용/파일/네트워크 권한 검증; 무제한 호스트 접근 금지.

### JOB. 비동기·Workflow·이벤트 (12개)

- [ ] **JOB-01 [P0] 중첩 Job 복구 [IN_PROGRESS]** — RUN-10/11 최신 journal/retryable marker 및 lease 작업 재사용. **수용:** fresh launch 실패, pending 재개, key mismatch, COMMIT ACK 유실 실DB 회귀.
- [ ] **JOB-02 [P1] Job DAG 의존성 [IN_PROGRESS]** — 순차/분기/조인 및 cycle 검출, typed 결과 전달. **수용:** 의존 실패/취소/재시작/중복 enqueue 테스트.
- [ ] **JOB-03 [P1] Fan-out/Fan-in [IN_PROGRESS]** — bounded parallel execution 및 부분 실패 정책. **수용:** 동시성 한도·결과 순서/취소·중복 실행 방지.
- [ ] **JOB-04 [P1] 장기 지속 Workflow [IN_PROGRESS]** — worker를 유지하지 않는 단계별 durable 상태, sleep/wait/signal. **수용:** 수일 승인/결제 모사, 재배포/재시작 후 재개; 기존 1h job 경계 보존.
- [ ] **JOB-05 [P1] 승인·반려 패턴 [IN_PROGRESS]** — 다단계 승인, quorum, 기한, 사람 입력의 표준화 검토. **수용:** 권한 없는 승인, 중복 승인, 반려/만료/재개 회귀.
- [ ] **JOB-06 [P1] Saga·보상 [IN_PROGRESS]** — 확장 직접 구현을 비교하여 재사용 가능한 보상 계약 도출. **수용:** 결제 실패/재고 복구/중복 보상/보상 실패를 안전하게 복구.
- [ ] **JOB-07 [P0] 외부 효과 대사 [IN_PROGRESS]** — RUN-10/11 연결; provider idempotency key/status/reconciliation 및 unknown 분리. **수용:** 전송 전후 disconnect/ACK 유실; 불명 mutation 자동 재전송 금지.
- [ ] **JOB-08 [P1] Retry·DLQ 운영 [IN_PROGRESS]** — 현재 retry/backoff/jobs list/retry 및 outbox poison 경계 검증. **수용:** 독립 topic 진행, 실패 재처리/격리, unknown 효과 보호.
- [ ] **JOB-09 [P2] 스케줄 고도화 [IN_PROGRESS]** — cron/timezone/DST/misfire/긴 지연·중복 방지 정책. **수용:** 다중 instance 및 재시작·시계 변화.
- [ ] **JOB-10 [P1] 이벤트 전달 계약 [IN_PROGRESS]** — outbox/event/message handler의 순서·at-least-once·consumer dedupe·retention. **수용:** 중복/순서 역전/poison/재연결 시험; exactly-once 과장 금지.
- [ ] **JOB-11 [P2] Kafka/RabbitMQ 정식 경로 [IN_PROGRESS]** — 기존 external-brokers feature 재사용·패키징·인증·운영 검증. **수용:** 실 broker 및 restart/redelivery/DLQ, 지원 범위 승인 전 표기 구분.
- [ ] **JOB-12 [P2] 분산 Job 운영 [IN_PROGRESS]** — priority/queue routing/worker pool/tenant fairness 및 수평 확장. **수용:** 다중 worker lease 경쟁/고장/자원 고갈 및 지표.

### HTTP. HTTP·외부 연동 (12개)

- [ ] **HTTP-01 [P1] Ingress adapter [IN_PROGRESS]** — 기존 고정 AIP protocol 유지, 외부 REST route/method/path/query/header 매핑 대안. **수용:** 기존 클라이언트 계약을 보존하며 정책·validation·budget·journal 통과.
- [ ] **HTTP-02 [P1] 응답 adapter [IN_PROGRESS]** — status/header/content-type/typed JSON 및 오류 mapping. **수용:** FastAPI/NestJS식 호환 응답 사례, 민감 header·오류 누출 금지.
- [ ] **HTTP-03 [P1] Multipart·binary 처리 [IN_PROGRESS]** — 관리형 파일 API 재사용, form metadata/streaming binary 안전한 매핑. **수용:** 크기·MIME·중단·quota·임시 파일 회수.
- [ ] **HTTP-04 [P1] Outbound streaming [IN_PROGRESS]** — 관리형 HTTP의 JSON 1MiB 제한과 별도 stream capability 검토. **수용:** chunk backpressure, timeout/cancel, SSRF/allowlist 및 quota.
- [ ] **HTTP-05 [P1] Streaming operation [IN_PROGRESS]** — LLM token/점진 응답의 입력·출력·종료·오류 계약. **수용:** 중간 취소·권한 폐기·연결 종료·buffer 제한 및 TS/Python SDK.
- [ ] **HTTP-06 [P1] 사용자 OAuth authorization code [IN_PROGRESS]** — client credentials와 구별; callback/state/PKCE/token refresh/revoke 및 비밀 저장. **수용:** 사용자별 동시 연동·CSRF·만료·provider 장애.
- [ ] **HTTP-07 [P2] OpenAPI 호환 [IN_PROGRESS]** — AIP 정본에서 외부 adapter의 스키마·오류 명세 생성. **수용:** 생성 문서와 실제 호출 일치; 별도 계약 중복 금지.
- [ ] **HTTP-08 [P2] gRPC/외부 protocol [IN_PROGRESS]** — 실제 필요 사례를 먼저 확인; protocol adapter/기존 gateway 대안. **수용:** 필요시 typed request/stream/auth/budget parity; 불필요하면 근거로 종료.
- [ ] **HTTP-09 [P1] 결제 연동 모듈 [IN_PROGRESS]** — provider별 결제 요청·서명 webhook·대사·환불 경계 표준화. **수용:** 중복 결제 방지 및 timeout/unknown/환불 장애 시나리오.
- [ ] **HTTP-10 [P2] 메일·SMS·Push 모듈 [IN_PROGRESS]** — named integration 기반 template/provider adapter와 retry. **수용:** 수신자 권한·중복 발송·provider 장애·비밀 보호.
- [ ] **HTTP-11 [P1] 외부 HTTP 안전성 [IN_PROGRESS]** — 기존 circuit breaker/timeout/SSRF/redirect/response limit 검증 및 필요한 개선. **수용:** DNS 변경·redirect·악성 응답·rate limit·장애 시 journal 일관성.
- [ ] **HTTP-12 [P2] Webhook 호환·운영 [IN_PROGRESS]** — 기존 서명 검증/발송/구독 관리 기능의 provider 차이와 관측. **수용:** replay·rotation·signature mismatch·중복 전달 및 subscription 폐기.

### RT. 실시간·파일·AI·인프라 (14개)

- [ ] **RT-01 [P1] 실시간 조회 SDK [IN_PROGRESS]** — 기존 snapshot/changed SSE/WS를 TS/Python 계약에 연결. **수용:** 필터/정렬/권한/취소/재연결 및 배포 변경 테스트.
- [ ] **RT-02 [P1] 재연결·resume [IN_PROGRESS]** — event cursor와 조회 snapshot을 구분, backoff·만료 cursor 복구. **수용:** disconnect/중복/보존 만료/권한 폐기 후 상태 일치.
- [ ] **RT-03 [P1] 그룹·테넌트 채널 [IN_PROGRESS]** — owner stream에서 조직/채팅방 broadcast·구독 ACL로 확장 검토. **수용:** 교차 조직 유출 금지, membership revoke 및 다중 인스턴스 전달.
- [ ] **RT-04 [P2] 양방향 실시간 동작 [IN_PROGRESS]** — 메시지 send/receive·presence/typing 등 공통 계약. **수용:** 인증·backpressure·slow consumer·재연결·rate limit.
- [ ] **RT-05 [P2] 파일 검증 [IN_PROGRESS]** — MIME sniffing·크기·metadata·검역/스캔 adapter. **수용:** 위조 확장자·경로 순회·압축 폭탄 제한 및 권한.
- [ ] **RT-06 [P2] 이미지·문서 변환 [IN_PROGRESS]** — 반복적인 thumbnail/문서 변환을 관리형 job/모듈로 제공할지 검토. **수용:** 실제 fixture 변환 및 sandbox·CPU/메모리·파일 제한.
- [ ] **RT-07 [P2] CSV/Excel import/export [IN_PROGRESS]** — streaming parsing, typed validation, bulk 처리·오류 보고. **수용:** 대량 파일, 잘못된 행, formula injection 및 원자성/부분 실패 계약.
- [ ] **RT-08 [P1] S3/GCS 운영 지원 [IN_PROGRESS]** — MinIO 검증과 실제 AWS/GCS IAM/CORS/multipart/권한 차이 분리. **수용:** 실 provider 증거, 만료/실패/중단 처리; 계정 없으면 검증 대기.
- [ ] **RT-09 [P1] 객체 quota·대사 [IN_PROGRESS]** — 기존 reservation ledger와 미계상 객체/늦은 PUT 경계 보완. **수용:** 동시 업로드·만료·직접 쓰기·slow transfer; hard quota 주장 금지.
- [ ] **RT-10 [P1] RAG 정식 사용 경계 [IN_PROGRESS]** — 기존 RAG 엔진/pg store/provider/SDK 재사용; 권한·tenant·문서 갱신. **수용:** 검색 결과 oracle, 삭제 후 stale 방지, provider 실패 및 비용.
- [ ] **RT-11 [P2] AI 모델 호출 공통화 [IN_PROGRESS]** — named model provider, typed output, usage budget, HTTP-04/05 연계. **수용:** 취소·token 사용량·오류 및 비밀/데이터 범위.
- [ ] **RT-12 [P2] MongoDB/Redis 활용 [IN_PROGRESS]** — 기존 managed grant와 adapter, 정식 지원 및 사용 패턴 확인. **수용:** 실 서비스 read/write/권한/key prefix/장애·멱등, DB 간 원자성 과장 금지.
- [ ] **RT-13 [P1] MySQL 제품 범위 [IN_PROGRESS]** — feature 구현의 read/write/adopt/jobs와 PG 차이, MariaDB 별도 확인. **수용:** 실DB parity matrix, unsupported 기능 fail-closed, release 정책 분리.
- [ ] **RT-14 [P3] 기타 DB adapter [IN_PROGRESS]** — SQLite/Oracle/MSSQL의 실제 수요 및 dialect 비용 조사. **수용:** 지원 필요성·최소 adapter 계약·실DB 증거; 무조건 구현하지 않음.

### OPS. 배포·운영·호환성 (12개)

- [ ] **OPS-01 [P0] 계약 버전 공존 [IN_PROGRESS]** — fingerprint 정확성 유지하며 additive compatibility/multi-contract routing 대안. **수용:** 구 SDK+신 서버, 신 SDK+구 서버, breaking 변경 거부; policy downgrade 방지.
- [ ] **OPS-02 [P1] 문법·IR·ABI 호환 [IN_PROGRESS]** — 기존 5 작성 형식·normalized facts/digest/version 정책. **수용:** 이전 fixture 재컴파일, 동일 의미 fingerprint, breaking 진단.
- [ ] **OPS-03 [P1] 무중단 migration [IN_PROGRESS]** — expand/backfill/contract, lock budget, chunk progress와 concurrent writes. **수용:** 실DB 대량 fixture, 중단/재시작/호환 기간 및 무손실.
- [ ] **OPS-04 [P1] Rollback 및 복구 [IN_PROGRESS]** — 자동 역방향이 안전한 변경과 불가 변경, backup/restore 전략 구분. **수용:** 실DB 업그레이드·복원 drill, 데이터 손실·irreversible 경고.
- [ ] **OPS-05 [P1] 기존 DB 채택 [IN_PROGRESS]** — 공유 PK/UUID/외부 schema/제약/권한/인덱스 및 MySQL 기존 경로 재사용. **수용:** 원본 데이터 보존·drift/fence·충돌 탐지, 승인 없는 DDL 금지.
- [ ] **OPS-06 [P1] TS/Python SDK 기능 동등성 [IN_PROGRESS]** — SDK-01/03과 연결; read/aggregate/create/bundle/compose/jobs/files/events/stream 지원표. **수용:** 동일 fixture·오류·응답·pending recovery 양 언어 parity.
- [ ] **OPS-07 [P1] 관측·진단 [IN_PROGRESS]** — 기존 metrics/OTLP/audit/trace 확장, 외부 효과/worker/job correlation. **수용:** 실 trace 연결, cardinality/PII 제한, 장애 원인 추적.
- [ ] **OPS-08 [P2] 운영 대시보드 및 SLO [IN_PROGRESS]** — 기존 지표 활용, 표준 대시보드/알림 샘플·runbook. **수용:** latency/error/queue/pool 등 재현 가능한 측정, 외부 도구 재사용.
- [ ] **OPS-09 [P1] 장시간 부하·회복력 [IN_PROGRESS]** — 대표 혼합 workload와 동시성, 메모리·pool·worker·DB 부하, soak/fault injection. **수용:** 기준 대비 p50/p95/p99·throughput·자원·누수 결과; 목표는 측정 후 결정.
- [ ] **OPS-10 [P2] 배포·플랫폼 [IN_PROGRESS]** — Linux/macOS 아키텍처/패키지/컨테이너 설치 검증, Windows 수요 검토. **수용:** fresh install, upgrade, sandbox·dependency matrix; 지원 정책 분리.
- [ ] **OPS-11 [P2] 설정·Feature Flag [IN_PROGRESS]** — 환경별 설정 검증·안전한 변경·feature rollout 요구. **수용:** 비밀 분리, 잘못된 설정 fail-closed, 정책 우회 없음.
- [ ] **OPS-12 [P1] 운영 문서 및 지원 게이트 [IN_PROGRESS]** — 공식 support matrix와 실제 artifact/CI SHA 일치, release blocked 유지. **수용:** 기능별 제품 실행 증거, 지원/조건부/제외 구분; 출시 실행 금지.

### DX. AI Native 개발 경험 (8개)

- [ ] **DX-01 [P1] 전체 기능 카탈로그 [IN_PROGRESS]** — 오늘 추가된 service catalog와 /capabilities를 재사용; read/apply/create/aggregate/compose/operation 공개 범위. **수용:** internal/권한 민감 metadata 누출 없이 SDK·계약과 일치.
- [ ] **DX-02 [P1] 머신 판독 가능한 계약 [IN_PROGRESS]** — 타입/제약/효과/실행 수명/budget/권한 실패/호환성의 정본 생성. **수용:** CLI/HTTP/TS/Python 간 semantic parity.
- [ ] **DX-03 [P1] 실행 설명 [IN_PROGRESS]** — 기존 explain-read에 aggregate/write/compose/job 설명을 단계적으로 확장. **수용:** 정적 설명과 실제 실행 분리, 비밀/SQL parameter 미노출.
- [ ] **DX-04 [P1] 변경 영향 분석 [IN_PROGRESS]** — 기존 diff resourceDetails에 SDK/DDL/호환·정책 영향 평가 연계. **수용:** additive/breaking/unknown 구분, 실제 migration 계획과 비교.
- [ ] **DX-05 [P1] 실행 전 검증 [IN_PROGRESS]** — 필수 validation과 선택적 dev advice를 유지하며 예상 비용·실패 원인 설명. **수용:** 필수 보안 검사를 끌 수 없고, 실행 여부·실제 비용과 추정치 구분.
- [ ] **DX-06 [P2] 반복 확장 탐지 [IN_PROGRESS]** — 실제 앱의 JS/Python 확장 중 L1~3으로 대체 가능한 패턴 식별. **수용:** 최소 2개 앱의 실제 코드 비교, 오탐 및 중복 감소 측정.
- [ ] **DX-07 [P2] AI 작성·수정 루프 [IN_PROGRESS]** — 정의→check/gen→호출→diagnostics→수정의 작은 피드백 사이클. **수용:** 동일 과제를 여러 에이전트로 실행하고 성공/수정 횟수/토큰 측정.
- [ ] **DX-08 [P2] 시작 템플릿·문서 [IN_PROGRESS]** — 실행 가능한 소형 예제와 기능별 cookbook/공식 SDK 계약 연결. **수용:** fresh checkout에서 사람이 및 AI가 예제 실행, stale 예제 탐지.

### APP. 실서비스 동등성·생산성 검증 (11개)

- [ ] **APP-01 [P1] 커뮤니티/Merrivoo 유형 [IN_PROGRESS]** — CRUD·댓글·좋아요·북마크·랭킹·공개 권한·삭제·검색. **수용:** 기존 동작과 DB/권한/오류 비교; 앱별 L4 코드와 우회 수 기록.
- [ ] **APP-02 [P1] FaceReview 유형 [IN_PROGRESS]** — 가입/프로필/평가/추천/랭킹/관리자 및 기존 데이터 이관. **수용:** 기존 FaceReview 검증 자산 재사용, 실제 범위·미도달 흐름 분리.
- [ ] **APP-03 [P1] 전자상거래 [IN_PROGRESS]** — 주문/재고/결제/webhook/환불/정산/통계. **수용:** 동시 구매·중복 결제·보상 실패·결과 불명 비교.
- [ ] **APP-04 [P1] 업무 승인·멀티테넌트 SaaS [IN_PROGRESS]** — 초대/역할/조직/승인/사용량/요금제. **수용:** 타 tenant 공격, 장기 승인·재개·권한 변경.
- [ ] **APP-05 [P1] Stock-gosu 유형 [IN_PROGRESS]** — 주기 수집/시계열·계산 집계/검색/대량 조회. **수용:** 실제 DB 집계 oracle, Job 재시도·중복 수집·비용.
- [ ] **APP-06 [P1] 따까리 유형 [IN_PROGRESS]** — AI streaming/지속 job/RAG/세션/파일/외부 API. **수용:** 장애·취소·재개·장기 상태·비밀 접근 검증.
- [ ] **APP-07 [P1] 실시간 채팅 [IN_PROGRESS]** — 방 권한/메시지/broadcast/presence/reconnect. **수용:** 다중 인스턴스·순서·중복·느린 소비자·권한 폐기.
- [ ] **APP-08 [P2] SQL 없는 업무 [IN_PROGRESS]** — 이미지/CSV/문서 처리·외부 호출 및 결과 전달. **수용:** 업무 resource가 없어도 관리형 계약 및 비용·권한 유지.
- [ ] **APP-09 [P1] 생산성 측정 [IN_PROGRESS]** — 동일 시나리오의 일반 프레임워크 대비 L1/L2/L3/L4/불가 분류 및 코드량 비교. **수용:** 업무 단위 분모 고정, backend glue/정의/확장/중복 DTO 및 별도 서버 요구를 각각 집계.
- [ ] **APP-10 [P1] 통합 회귀·독립 리뷰 [IN_PROGRESS]** — 기존 6 시나리오와 신규 사례를 고정 fixture로 유지, 다른 에이전트 교차 검토. **수용:** 실행 SHA/명령/결과/환경/한계, 부정 테스트 및 기존 지원 기능 회귀.
- [ ] **APP-11 [P1] 최종 포괄성 판정 [IN_PROGRESS]** — 모든 체크 항목의 구현/검증/설계 제외와 기존 105개 ID 연결. **수용:** 미검증·미지원·별도 서버 필요 항목 공개, 정식 출시 승인과 분리.

## 4. 측정 방법 및 종료 기준

시나리오의 기능 단위를 명시적으로 정의하고 같은 분모에서 각 동작을 L1/L2/L3/L4/UNSUPPORTED/UNVERIFIED 중 하나로 분류한다. L1~3은 선언·공통 런타임 비율로, L4는 공식 확장으로 가능한 비율로 따로 집계한다. Native Coverage=L1/N, Declarative Coverage=(L2+L3)/N, Extension Dependency=L4/N, Unsupported Capability=UNSUPPORTED 개수, Unverified 별도 개수. 동일 동작을 두 번 집계하지 않으며 N에는 미검증도 포함한다. 이 분류는 사용자 업무 단위이지 아래 체크박스 수가 아니다.

Backend Code Reduction은 동일 기능·검증 수준의 기존 구현과 AIP 정의/확장/앱별 서버 glue의 비생성 코드량을 비교한다. 생성 SDK와 공통 프레임워크 코드는 별도 계상한다. Contract Duplication은 수동 DTO·스키마·API 계약 중복 수, Semantic Parity는 기대 업무 결과(데이터·권한·오류 포함)의 통과/전체 시나리오 수, Operational Parity는 장애/동시성/배포/복구 시나리오의 통과/전체로 기록한다. 단순 LOC/통과율만으로 생산성을 단정하지 않는다. 실제 테스트 없이 목표 점수나 성공률을 만들지 않는다.

종료 시 기존 105개+추가 기능의 모든 ID 매핑, 위 항목별 상태와 증거, 남은 별도 서버 필요 업무, 의도적 제외, 실패/미실행, 제품 지원 범위를 명시한다. 구현 완료와 출시 가능성은 별도 판단이다.

## 4-A. 기존 감사 ID 대응 (1차 매핑; G-01 진행 중)

기존 105개 항목을 누락 없이 새 작업 ID에 연결했다. 과거 판정은 **2026-10-13 역사적 값**이고 현재 판정이 아니다. 대응 관계는 조사 및 회귀 대상의 초안이며, 각 항목의 최신 제품 소스/실행 증거는 후속 검증으로 추가한다. 슬래시 뒤 번호 및 범위는 직전 동일 prefix를 따른다. 기존 A01의 물리 삭제 등 현재 구현된 기능은 재구현하지 않는다. 매핑만으로 G-01 완료 체크하지 않는다.

| 기존 ID | 기능 | 과거 판정 | 신규 작업 연결 | 최신 실행 증거 |
| --- | --- | --- | --- | --- |
| A01 | CRUD | 부분 | DATA-20/21, APP-01 | 미검증 |
| A02 | 관계 조회 | 지원 | DATA-08/10 | 미검증 |
| A03 | 조건·집계 | 부분 | DATA-01~07/14~16 | 미검증 |
| A04 | 검색·필터 | 부분 | DATA-12/13 | 미검증 |
| A05 | 정렬·페이지 | 지원 | DATA-09/11 | 미검증 |
| A06 | Bulk | 부분 | DATA-20 | 미검증 |
| A07 | 검증·변환 | 부분 | DATA-17/18/23 | 미검증 |
| A08 | 트랜잭션 | 지원 | EXEC-03/07, APP-03 | 미검증 |
| A09 | 잠금·CAS | 부분 | EXEC-07, DATA-21 | 미검증 |
| A10 | 캐시 | 부분 | DATA-22 | 미검증 |
| A11 | Migration | 지원 | OPS-03~05 | 미검증 |
| A12 | DB별 차이 | 미지원 | RT-12~14 | 미검증 |
| B01 | 인증·인가 | 지원 | SEC-08 | 미검증 |
| B02 | RBAC/ABAC | 부분 | SEC-03 | 미검증 |
| B03 | 테넌트 격리 | 부분 | SEC-02 | 미검증 |
| B04 | 리소스 정책 | 지원 | SEC-01~05 | 미검증 |
| B05 | 세션·토큰 | 부분 | SEC-05/08/13 | 미검증 |
| B06 | API Key | 미지원 | SEC-06 | 미검증 |
| B07 | 위임 접근 | 미지원 | SEC-07 | 미검증 |
| B08 | Rate Limiting | 지원 | SEC-12 | 미검증 |
| B09 | Audit Logging | 부분 | SEC-11 | 미검증 |
| B10 | 민감 정보 | 부분 | SEC-09/14 | 미검증 |
| B11 | 비밀 관리 | 부분 | SEC-10 | 미검증 |
| C01 | 분기 | 부분 | EXEC-05 | 미검증 |
| C02 | 반복 | 부분 | EXEC-05 | 미검증 |
| C03 | 데이터 변환 | 확장 | DATA-23, EXEC-12 | 미검증 |
| C04 | 다단계 업무 | 부분 | EXEC-04, JOB-02/04 | 미검증 |
| C05 | 상태 머신 | 지원 | EXEC-06, APP-04 | 미검증 |
| C06 | 업무 규칙 | 부분 | EXEC-06 | 미검증 |
| C07 | 유효성 검사 | 부분 | DATA-23 | 미검증 |
| C08 | 승인·반려 | 부분 | JOB-05 | 미검증 |
| C09 | 재시도 | 지원 | JOB-08 | 미검증 |
| C10 | 보상 작업 | 확장 | JOB-06 | 미검증 |
| C11 | 멱등성 | 지원 | JOB-01/07 | 미검증 |
| C12 | 복합 트랜잭션 | 부분 | EXEC-07, JOB-06/07 | 미검증 |
| C13 | 예외 처리 | 부분 | EXEC-08 | 미검증 |
| D01 | Job Queue | 지원 | JOB-01/12 | 미검증 |
| D02 | Scheduler | 지원 | JOB-09 | 미검증 |
| D03 | Cron | 지원 | JOB-09 | 미검증 |
| D04 | 지연 실행 | 지원 | JOB-09 | 미검증 |
| D05 | 장기 실행 | 지원 | JOB-04 | 미검증 |
| D06 | 상태 조회 | 지원 | JOB-08/12 | 미검증 |
| D07 | 취소 | 지원 | EXEC-11, JOB-04 | 미검증 |
| D08 | Retry/Backoff | 지원 | JOB-08 | 미검증 |
| D09 | DLQ | 지원 | JOB-08 | 미검증 |
| D10 | 작업 의존성 | 확장 | JOB-02 | 미검증 |
| D11 | 병렬 실행 | 확장 | JOB-03 | 미검증 |
| D12 | 분산 작업 | 부분 | JOB-12 | 미검증 |
| E01 | Domain Event | 부분 | JOB-10 | 미검증 |
| E02 | Event Handler | 지원 | JOB-10 | 미검증 |
| E03 | Pub/Sub | 부분 | RT-03/04, JOB-10 | 미검증 |
| E04 | 메시지 브로커 | 지원 | JOB-11 | 미검증 |
| E05 | Webhook | 지원 | HTTP-12 | 미검증 |
| E06 | 이벤트 기반 후속 작업 | 지원 | JOB-10 | 미검증 |
| E07 | Outbox | 지원 | JOB-10 | 미검증 |
| E08 | 중복 처리 | 부분 | JOB-07/10 | 미검증 |
| E09 | 순서 보장 | 미지원 | JOB-10 | 미검증 |
| F01 | HTTP API 호출 | 지원 | HTTP-11 | 미검증 |
| F02 | OAuth 외부 연동 | 부분 | HTTP-06 | 미검증 |
| F03 | 결제 | 확장 | HTTP-09 | 미검증 |
| F04 | 이메일 | 확장 | HTTP-10 | 미검증 |
| F05 | SMS | 확장 | HTTP-10 | 미검증 |
| F06 | Push | 확장 | HTTP-10 | 미검증 |
| F07 | 파일 업·다운로드 | 지원 | HTTP-03, RT-05 | 미검증 |
| F08 | Object Storage | 지원 | RT-08/09 | 미검증 |
| F09 | 외부 데이터 동기화 | 확장 | APP-05, HTTP-11 | 미검증 |
| F10 | 외부 실패 처리 | 지원 | HTTP-11, JOB-07 | 미검증 |
| F11 | Timeout/Circuit Breaker | 지원 | HTTP-11, EXEC-11 | 미검증 |
| G01 | 파일 검증 | 부분 | RT-05 | 미검증 |
| G02 | 이미지 처리 | 확장 | RT-06 | 미검증 |
| G03 | 문서 변환 | 확장 | RT-06 | 미검증 |
| G04 | CSV/Excel | 확장 | RT-07 | 미검증 |
| G05 | 대용량 파일 | 부분 | HTTP-03, RT-08/09 | 미검증 |
| G06 | Streaming | 부분 | HTTP-04/05, RT-01 | 미검증 |
| G07 | 파일 메타데이터 | 지원 | RT-05/08 | 미검증 |
| G08 | 파일 접근 제어 | 부분 | RT-05/09, SEC-02 | 미검증 |
| G09 | 저장소 추상화 | 지원 | RT-08/09 | 미검증 |
| H01 | WebSocket | 지원 | RT-01/04 | 미검증 |
| H02 | SSE | 지원 | RT-01 | 미검증 |
| H03 | 실시간 알림 | 부분 | RT-03/04 | 미검증 |
| H04 | 데이터 변경 전달 | 부분 | RT-01 | 미검증 |
| H05 | 구독·해제 | 부분 | RT-01/02/03 | 미검증 |
| H06 | 사용자별 전달 | 부분 | RT-03 | 미검증 |
| H07 | 재연결 | 부분 | RT-02 | 미검증 |
| I01 | Logging | 부분 | OPS-07 | 미검증 |
| I02 | Metrics | 부분 | OPS-07/08 | 미검증 |
| I03 | Tracing | 부분 | OPS-07 | 미검증 |
| I04 | Health Check | 지원 | OPS-08/09 | 미검증 |
| I05 | Configuration | 지원 | OPS-11 | 미검증 |
| I06 | Feature Flag | 미지원 | OPS-11 | 미검증 |
| I07 | 장애 복구 | 부분 | OPS-04/09, JOB-07 | 미검증 |
| I08 | 실행 비용 제한 | 부분 | EXEC-11, DX-05 | 미검증 |
| I09 | Resource Quota | 부분 | SEC-12, RT-09 | 미검증 |
| I10 | 운영 진단 | 부분 | OPS-07/08, DX-03 | 미검증 |
| I11 | 버전·호환성 | 부분 | OPS-01/02 | 미검증 |
| J01 | 계약 탐색 | 부분 | DX-01/02 | 미검증 |
| J02 | 기능 카탈로그 | 부분 | DX-01 | 미검증 |
| J03 | 선언 메타데이터 | 부분 | DX-02 | 미검증 |
| J04 | 타입 호출 검증 | 지원 | OPS-06, DX-02 | 미검증 |
| J05 | 자동 발견 | 부분 | DX-01 | 미검증 |
| J06 | 선택 최소화 | 부분 | DX-07/08 | 미검증 |
| J07 | 선택적 정적 분석 | 지원 | DX-05 | 미검증 |
| J08 | 선언 일관성 | 부분 | OPS-02, DX-02 | 미검증 |
| J09 | 중복 구현 탐지 | 미지원 | DX-06 | 미검증 |
| J10 | AI 생성 로직 검증 | 부분 | DX-07, APP-10 | 미검증 |
| K01 | 본인 확인 및 계정 수명 | PoC 일부 | SEC-13 | 미검증 |
| K02 | 동의 및 개인 데이터 수명 | PoC 일부 | SEC-14 | 미검증 |

## 5. 진행·증거 장부

현재 상태: 총 126개 작업 항목 모두 미체크. G-01/G-02/G-05 진행 중; DATA-01~07 부분 구현·미검증. 기존 구현 여부와 진행 중인 안정화 작업의 상태는 별도 정본에서 확인한다.

| 작업 ID | 상태 | 기준/반영 SHA | 변경 경로·결정 링크 | 테스트 명령·결과·환경 | 남은 작업/한계 |
| --- | --- | --- | --- | --- | --- |
| — | OPEN | e42d41da | 신규 체크리스트 | 소스·지원 문서·CI 상태 대조만 수행; 실행 미실시 | G-01부터 재검증 |
| G-01 | IN_PROGRESS | 70272458 | §4-A 기존 105개 ID 전수 대응 및 K01/K02 추가 | ID 중복/누락 검사 105/105, 추가 2개 대응; 최신 실행 재검증 미실시 | 최신 제품 소스·회귀 증거 및 판정 추가 |
| G-02/G-05 | IN_PROGRESS | [70272458](https://github.com/winterholic/Application-Intent-Protocol/commit/70272458615be5f571ac93530723b49f796e068f) | Rust 9개 파일 포맷 수정 (CI 출력 28개 고유 diff 적용) | fd4c4556의 [service-flow](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/47635632313) 및 [SDK](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/47635632041) fmt 실패; 원본 hunk 유일 일치 확인, 변경은 rustfmt가 출력한 내용만 적용. 70272458의 [service](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/47636039117), [SDK](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/47636039067) 기동 확인, 결과 미확정 | fmt 재확인, build/clippy/PG/TS/Python 및 나머지 안정화 검증; rolling main 취소와 실패 구분 |

| DATA-01/02/07 | IMPLEMENTED_UNVERIFIED (부분 범위) | [02749f07](https://github.com/winterholic/Application-Intent-Protocol/commit/02749f079f422ecafac7ff34e7c4b4364aaa470c), [87fb5125](https://github.com/winterholic/Application-Intent-Protocol/commit/87fb5125d5309651e130483f70b87935719099bd) | 제품 sema/parser, read planner, 오류 매핑, 문법 카드·제품 한계, PG 회귀 및 TS 생성 descriptor 시험 | 기존 소스 및 typed facts 대조; 02749f07 service CI fmt 실패의 3개 diff 반영; 실제 Rust/PG/TS/Python 검증 미확정 | avg는 PostgreSQL 행별 Int/Decimal→nullable Decimal(p,s), PG numeric 평균 후 선언 scale round 및 overflow OUTPUT_INVALID; 단독 nullable 집계는 guard 거부와 NULL을 구분할 새 계약 필요. countDistinct는 Int/Decimal/Bool/Date/Time/Id/Ref 단일 필드, NULL 제외, 빈 집합 0, row policy 및 Ref 대상 가시성 검사; Text/enum collation, 다중 필드, MySQL 실측 후속. Decimal min/max는 행별 동일 nullable 타입, 단독 미지원. DATA-03~06 미착수; 신규 DSL/출시 지원 확정 아님. |
| DATA-03 | IMPLEMENTED_UNVERIFIED (부분 범위) | 본 변경 커밋 | parser/sema, PG planner, 문법 및 제품 한계, aggregate_sum_product 회귀 | 소스 대조 및 회귀 작성; Rust/PG/SDK 실행 미확인 | sumProduct 두 숫자 필드 한정, 정확한 Decimal scale 합 및 overflow, NULL 제외·빈 집합 0·원본 행 정책 적용; 일반 표현식, MySQL, 다섯 작성 형식/SDK 실측 후속 |
| DATA-06 | IMPLEMENTED_UNVERIFIED (부분 범위) | 본 변경 커밋 | sema, read planner, TS filter types, 문법 카드, aggregate_order_filter | 2a4b4d96의 service/SDK fmt 실패 2곳 수정; 새 회귀 작성, 실행 미확인 | PostgreSQL 기존 행별 집계에 명시된 numeric range filter/sort, id 동률 정렬 및 offset. guard/rowRead 적용, cursor·MySQL·단독 집계 filter 미지원. 실제 scan 제한 및 다중 그룹 HAVING 후속 |
| DATA-04/05/06 | IN_PROGRESS (내부 플래너) | 본 변경 커밋 | PostgreSQL grouped_report 내부 Rust 계획기 및 회귀; 3ba0b584 CI fmt 1곳 수정 | SQL·권한·타입 계약 소스 대조, DB 실행 미확인 | 1~3개 그룹, Date/Time UTC day/week/month, count/sum, min-count HAVING, numeric sort 및 결정적 tie-break. 공개 DSL/HTTP/SDK 미연결, 실제 실행·일반 timezone/다중 measure·scan 비용 후속. 기존 scalar aggregate wire 유지 |
| DATA-04/05/06 | IN_PROGRESS (opt-in wire path) | 본 변경 커밋 | A/H parser + sema/facts + existing /read planner dispatch; report request regression | 15b06f41 Database contracts success, Service/SDK/Verify fmt failure 3 hunks corrected; Verify isolation timeout failure remains separate | Explicit report field.bucket list, optional reportSum; server fixes group/measure/precision; limit/minCount/order only, no caller SQL. Existing scalar wire unchanged. TS/Python generated descriptor validation, other writing forms, PG end-to-end and release decision pending. |
| DATA-04/05/06 | IMPLEMENTED_UNVERIFIED (opt-in report SDK) | 본 변경 커밋 | Existing 42922f19 report facts + TS typed report shape, descriptor/fingerprint, response validation + Python generated TypedDict helper + PG request-path test | Code and regression authored; actual TS/Python/PG execution pending | report is server-owned one per resource; public /read reuses current auth/policy/budget. Existing scalar aggregate unchanged. UTC-only buckets, count/one sum, no arbitrary caller fields or source filters, actual scan cost and release review remain |
| DATA-08/09 | IMPLEMENTED_UNVERIFIED (to-one) | 본 변경 커밋 | read-only relationFilter/relationSort A/E/H parser, sema, PG correlated scalar planner, TS contract + regression | 6255b1e4 Service/DB success, SDK matrix Decimal-min-max expected updated only to observed check-only; Clippy report match repaired; isolation and update-effect diagnostic test remain | one-hop explicit traverse, target row policy, guarded/encrypted fields refused, NULL-safe hidden target, eq/range and deterministic sort; to-many/multi-hop/cursor/MySQL follow-up |
| DATA-11 | IMPLEMENTED_UNVERIFIED (opt-in) | 본 변경 커밋 | nullableCursor budget, keyset NULL-aware comparison, TS fingerprint and PG walk regression | ccca7349 Service/Database passed, full Verify failed; fixture diagnostics repaired for aggregate_extended, aggregate_sum_product, relation_query_codegen | preserve old cursor rejection and exact non-null SQL; ASC NULLS LAST / DESC NULLS FIRST, tie-break id, mixed keys, policy/encoding checks remain. PG/MySQL execution evidence pending |

| G-02/G-05, DATA-12 | IN_PROGRESS / IMPLEMENTED_UNVERIFIED | [3ef39c41](https://github.com/winterholic/Application-Intent-Protocol/commit/3ef39c41), [53c46ca3](https://github.com/winterholic/Application-Intent-Protocol/commit/53c46ca3), [7f3d850b](https://github.com/winterholic/Application-Intent-Protocol/commit/7f3d850b) | planner/filter_tree Rust fmt diff 및 32/33 leaf·비용 상한 회귀 | 2b268f10 Service/SDK/Verify fmt 실패의 동일 2개 hunk를 실제 로그에서 확인하여 수정; 새 회귀 소스 작성 및 비용 공식 대조, 실행 미확인 | 고정 SHA에서 fmt/Clippy 및 PG/SDK 테스트 재검증; DATA-10/13 미착수 |
| G-02/G-04/G-05 | IN_PROGRESS | [d0cab0ec](https://github.com/winterholic/Application-Intent-Protocol/commit/d0cab0ec), [e0771776](https://github.com/winterholic/Application-Intent-Protocol/commit/e0771776), [f1c8c84e](https://github.com/winterholic/Application-Intent-Protocol/commit/f1c8c84e) | parser의 report/reportSum/relationFilter/relationSort/nullableCursor/booleanFilter와 진단 키 registry 동기화; syntax card 두 행 및 누락 advisory 세 항목 동기화 | 2b268f10 Linux worker jobs 및 PostOrder diagnostics 실패 로그; registry/card 원문과 문서 대조; generator 실제 실행 미실시 | diagnostics golden 및 전체 문서 정합성 CI 확인 |
| G-02/G-05, 기존 RUN-10/11 | IN_PROGRESS | [274f24fe](https://github.com/winterholic/Application-Intent-Protocol/commit/274f24fe), [40442092](https://github.com/winterholic/Application-Intent-Protocol/commit/40442092) | job_breaker 회귀를 기존 안전한 HTTP FAILED retryableHttp journal 계약에 맞춤; circuit-open/connection refused/OAuth marker 정확 확인, redrive 시 digest 유지 및 SUCCEEDED 확인 | 2b268f10 Linux worker jobs의 job_breaker 두 실패를 실제 로그에서 확인; durable.rs marker/재개 코드와 대조; runtime 변경 없음, 새 회귀 실행 미확인 | 동일 입력 redrive, UNKNOWN 재전송 금지 및 Node/Python 실DB 검증. 별도 Verify isolation /proc 관측 실패, Dependencies yanked pin-project-lite 및 npm 취약점, release gate 실패는 미해결 |

| DATA-10 | IMPLEMENTED_UNVERIFIED (bounded PostgreSQL to-one) | [8b25729e](https://github.com/winterholic/Application-Intent-Protocol/commit/8b25729e), [bf324c83](https://github.com/winterholic/Application-Intent-Protocol/commit/bf324c83), [38395b83](https://github.com/winterholic/Application-Intent-Protocol/commit/38395b83), [7848d67c](https://github.com/winterholic/Application-Intent-Protocol/commit/7848d67c), [a93b71dc](https://github.com/winterholic/Application-Intent-Protocol/commit/a93b71dc), [8d2b3f3f](https://github.com/winterholic/Application-Intent-Protocol/commit/8d2b3f3f) | 기존 traverse 재사용, enclosing select allowlist와 target traverse 이중 확인; root depth 3/4 (루트=1), 최대 3 hops; 각 hop의 source field/target row 정책, nullable output, 관계 비용 누적; TS 생성 및 응답 validation | Rust planner/PG/SDK codegen 회귀 작성, 실행 미확인. 별도 로컬 TypeScript 축약 타입 probe strict/noEmit 통과(3-hop 타입·nullable·depth2/미허용 필드 거절); 저장소 전체 TS 검증은 아님 | nested 1:N/fan-out, MySQL, Python SDK, HTTP/service 실행·암호화/UUID 및 전체 fmt/clippy 검증, 공식 지원 검토. 기존 depth>=3 및 사용 가능한 nested edge가 있는 생성 계약은 depth descriptor/fingerprint가 변경됨; 나머지 생성 계약 변경 의도 없음. |

| DATA-13 | IMPLEMENTED_UNVERIFIED (PostgreSQL plain token matching) | [acbb78b1](https://github.com/winterholic/Application-Intent-Protocol/commit/acbb78b1), [3a59f7c8](https://github.com/winterholic/Application-Intent-Protocol/commit/3a59f7c8), [63a52220](https://github.com/winterholic/Application-Intent-Protocol/commit/63a52220), [cd049783](https://github.com/winterholic/Application-Intent-Protocol/commit/cd049783), [150e9390](https://github.com/winterholic/Application-Intent-Protocol/commit/150e9390) | Explicit filter field.fullText; existing root read planner, PostgreSQL pg_catalog.simple to_tsvector/plainto_tsquery, bound input, visible unguarded nonencrypted Text only; 200-character limit, estimate weight, generated TS filter type and fingerprint; syntax card and spec sync | Source review and regression code added for token matching, visibility, NULL, injection, malformed/oversized input, declaration and budget; compilation and actual PG/SDK execution pending | No ranking, language choice, automatic GIN index/migration, nested filterTree, standalone aggregate, MySQL, Python SDK or full service E2E verification; no claim of scan bound or production support. |
| G-02/G-05, DATA-10 | IN_PROGRESS | [acbb78b1](https://github.com/winterholic/Application-Intent-Protocol/commit/acbb78b1), [72724678](https://github.com/winterholic/Application-Intent-Protocol/commit/72724678) | Exact two rustfmt hunks from [service conformance run 47785542764](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/47785542764) at 0f98bea0 applied | CI failure verified, rerun result pending | Check Rust compilation, PG nested traversal, SDK validation and remaining failures. |

| DATA-16 | IMPLEMENTED_UNVERIFIED (one-term multiplication/division) | [571fde4f](https://github.com/winterholic/Application-Intent-Protocol/commit/571fde4f), [6f3e0605](https://github.com/winterholic/Application-Intent-Protocol/commit/6f3e0605), [09953d9e](https://github.com/winterholic/Application-Intent-Protocol/commit/09953d9e), [db4a2201](https://github.com/winterholic/Application-Intent-Protocol/commit/db4a2201), [5753bf64](https://github.com/winterholic/Application-Intent-Protocol/commit/5753bf64), [e1fa4abb0](https://github.com/winterholic/Application-Intent-Protocol/commit/e1fa4abb0), [c9769f1b](https://github.com/winterholic/Application-Intent-Protocol/commit/c9769f1b) | Multiplicative parser precedence, existing arith facts for positive Int multipliers (Int/Decimal targets) and Int division (truncate toward zero), same-row locked PostgreSQL update, SQLSTATE 22012 mapped to BAD_VALUE, legacy increment encoding and read-policy/null/range checks retained. MySQL limited arithmetic refusal retained. Syntax/diagnostic docs synchronized. | Compiler/5 authoring forms and PostgreSQL bulk rollback, scale, division by zero and overflow regression source added; no execution evidence. | Verify actual compiler/PG/SDK/service, effects, null drift, legacy facts and parser limits. Decimal division/rounding, arbitrary compound expressions, time arithmetic, MySQL remain open. |
| G-02/G-05, DATA-13 | IN_PROGRESS | [10cf931b](https://github.com/winterholic/Application-Intent-Protocol/commit/10cf931b), [2a58e57a](https://github.com/winterholic/Application-Intent-Protocol/commit/2a58e57a) | Exact SDK fmt correction and two outdated diagnostic help key expectations corrected | db5e4942 CI 9 success/7 failure; service/SDK fmt and worker diagnostics failure logs inspected. New CI unverified. | Recheck all failing workflows and fix remaining independently. |

| DATA-17 | IMPLEMENTED_UNVERIFIED (bounded primitive extension lists) | [add12660](https://github.com/winterholic/Application-Intent-Protocol/commit/add12660), [6ccf6ddb](https://github.com/winterholic/Application-Intent-Protocol/commit/6ccf6ddb), [d810177d](https://github.com/winterholic/Application-Intent-Protocol/commit/d810177d), [a6ec5958](https://github.com/winterholic/Application-Intent-Protocol/commit/a6ec5958), [bc3d3bba](https://github.com/winterholic/Application-Intent-Protocol/commit/bc3d3bba), [ce29354e](https://github.com/winterholic/Application-Intent-Protocol/commit/ce29354e), [86f8a597](https://github.com/winterholic/Application-Intent-Protocol/commit/86f8a597), [8f565bf7](https://github.com/winterholic/Application-Intent-Protocol/commit/8f565bf7), [8507c9f9](https://github.com/winterholic/Application-Intent-Protocol/commit/8507c9f9), [1162886f](https://github.com/winterholic/Application-Intent-Protocol/commit/1162886f) | List(Text/Int/Bool,max) 1..64, non-null elements, optional nullable container but required key, UTF-8 per Text max 4096 bytes, safe integer bounds; extension input/output and operation output, compiler/worker/TS/Python type and descriptor validation, generated syntax sync | Source implementation and worker/codegen regression source only; compilation and actual worker/SDK E2E pending | DB fields/storage, operation policy inputs, nested lists/records, nullable elements, additional scalar types, 5-form parity, actual worker/SDK HTTP verification, migration and support remain open. |
| G-02/G-05, DATA-16 | IN_PROGRESS | [73445934](https://github.com/winterholic/Application-Intent-Protocol/commit/73445934), [06a65179](https://github.com/winterholic/Application-Intent-Protocol/commit/06a65179) | Two exact rustfmt hunks from 4a68784e Service/SDK logs applied. Prior Linux worker jobs and FlaskBB PostOrder passed. | At 4a68784e: 10 successful, 4 failed, 2 cancelled workflows; SDK/Service blocked by formatting, Dependencies and release gate still failed. | Recheck current CI, no gate promotion. |

작업자가 실제로 상태를 변경할 때 행을 추가/갱신한다. 여러 작업을 한 커밋으로 묶었더라도 각각 ID와 증거를 연결한다. 실패 결과도 보존한다. 기존 안정화 문서의 진행 기록을 여기로 복제하지 않고 해당 항목/커밋을 참조한다.


## 6. 작업 재개 지시

> 최신 main에서 이 문서와 연결된 기존 계획을 읽고, 미체크 항목 중 현재 진행 가능한 가장 가치 있는 작업 묶음을 선정해 실제 소스를 수정하고 테스트·기록·main 반영을 수행하라. 구현된 기능을 다시 만들지 말고 제품 경로의 실행 증거를 확보하라. 설계 승인이나 실제 환경이 필요한 경우 해당 ID와 근거만 남기고 독립 작업을 계속하라. 단순 감사 문서 추가나 회귀 소스 작성만으로 완료 체크하지 말고, 실제로 사용 가능한 AIP 기능을 늘려라. 기존 안전 계약·창시자 원칙을 보존하고 출시를 수행하지 마라.

## 변경 이력

- 2026-12-06: 최초 실행 체크리스트 작성. 최근 main과 기존 105개 감사·12월 안정화 계획의 관계, 작업 수용 조건 및 실서비스 비교 기준 명시.
- 2026-12-06: G-01 105개 기존 ID 1차 매핑, 추가 K01/K02를 SEC-13/14로 명시하여 126개로 확대. G-02/G-05 CI fmt 차단 수정 및 검증 대기 기록.

- 2026-12-06: DATA-01/02/07 집계 기능 1차 부분 구현, PG/SDK 회귀 작성 및 CI fmt diff 반영. 실행 검증 전 완료 체크 금지. DATA-03~06 및 단독 nullable 계약은 후속.
- 2026-12-06: DATA-03 sumProduct 부분 구현. 원본 행 정책, 필드 정책 및 암호화 제한, 정확한 numeric 곱/합과 정밀도 검사. 실행 전 완료 체크하지 않음.

- 2026-12-06: DATA-06 기존 행별 집계의 범위 filter 및 숫자 정렬 경로 부분 구현. DATA-04/05의 다중 차원 보고서 계약 및 해당 HAVING은 미착수. 2a4b4d96 Database contracts 성공, Service/SDK fmt 실패 및 Verify의 isolation 시험 실패 확인; 전체 검증은 미완료.

- 2026-12-06: DATA-04/05/06 내부 PostgreSQL 보고서 계획기 추가. 기존 scalar 응답 계약 유지, 공개 선언/transport/SDK 별도 설계. 3ba0b584 CI fmt 오류 1곳 수정. 실행 결과 미확인.

- 2026-12-06: grouped report opt-in A/H declaration and existing read wire planning added; SDK/other authoring forms and execution verification pending. No release approval or support promotion.

- 2026-12-06: 42922f19의 기존 opt-in report 계약을 재사용해 TS/Python 생성 및 응답 검증 연결. 실행 검증과 공식 지원 승격은 미확정.

- 2026-12-06: dae15a17 CI fmt 오류 2곳을 로그 기준 수정. Python 생성 함수 실행 회귀, TS report type cases, 기존 /read handler 양 wire 검증 추가. 아직 실행 검증 미확정.

- 2026-12-06: 보고서 opt-in을 문법 카드와 로컬 CLI catalog에 연결. SDK 커밋 dae15a17, 회귀 및 fmt 수정 e864c1fc. 15b06f41 Database contracts 성공은 내부 플래너 시점 증거이며 이후 고정 SHA의 전체 실행 통과를 의미하지 않는다.

- 2026-12-07: DATA-08/09 read-only 관계 필터·정렬 후보 구현. 쓰기 필터 목록과 분리, 실행 검증 대기. 6255b1e4 SDK 골든의 확인된 Decimal-min-max 변화만 갱신.

- 2026-12-07: 46d73a62 CI formatting 실패 네 곳의 로그 기준 수정, 관계 필터/정렬 문법 카드 및 SDK 생성 회귀 추가. 6255b1e4 전체 검증 실패의 다른 원인(격리 시험·update-effect 진단)은 별도 추적. DATA-08/09 실행 검증 대기.

- 2026-12-07: DATA-11 opt-in nullableCursor added; existing cursor contract unchanged. Previous full Verify revealed invalid test declarations (nonnullable access argument null comparison, missing actor); corrected fixtures rather than relaxing compiler policy. Durable/commit/webhook regressions remain separate.

- 2026-12-07: DATA-12 booleanFilter opt-in budget, separate filterTree read contract, recursive AND/OR/NOT, depth 4/64 nodes/32 leaves/10 siblings, reuse existing bound scalar predicates, reject references/aggregates/encrypted/guarded fields and concurrent flat filter. SQL three-valued semantics; cost weighted by leaves. TS generated conditional type and PG regression authored, execution verification pending. DATA-10 nested traversal remains open.

- 2026-12-07: 고정 2b268f10 CI 실패 로그 기반 DATA-12 fmt 및 추가 leaf/cost 회귀, compiler 진단 registry/문서, 기존 HTTP journal 회귀 정합성 개선을 main 반영. 실행 결과는 미확정. Dependency audit, 격리 및 release gate 잔여 실패 별도 추적. 공식 지원 승격/출시 없음.

- 2026-12-07: DATA-10의 PostgreSQL to-one 2~3 hop 후보를 기존 선언/루트 budget으로 연결, TS 계약 및 응답 검증 추가. 다단계 1:N·Python·실DB 실행 증거 및 공식 지원 판정은 미완. 체크 완료하지 않음.

- 2026-12-07: DATA-13 explicit PostgreSQL fullText root filter candidate added with declaration, planner, TypeScript and regression source. DATA-10 CI formatting hunks applied; DATA-16 not started. No actual execution evidence or support/release promotion.

- 2026-12-07: DATA-16 one-term positive Int multiplication and Int division candidates added, PostgreSQL execution path and regression source updated. DATA-13 CI fmt and diagnostic help assertions fixed based on actual logs. No execution evidence or release promotion; compound/Decimal division/time expressions remain open.

- 2026-12-07: DATA-17 first bounded primitive List slice for extension wire values and operation outputs; DATA-18 record types not started. SDK generators and validation, Rust worker and codegen regression source added; real compilation/worker/HTTP results unverified. Prior DATA-16 formatting hunks fixed from CI.

- 2026-12-07 DATA-18: [8977f708](https://github.com/winterholic/Application-Intent-Protocol/commit/8977f7082e915bb3ebeea38bc3da6c2f621ef79f) adds canonical bounded nested Record wire descriptors, compiler/worker/TS/Python validation; follow-up adds named Python TypedDict aliases, generated contracts, worker/Python regression source and syntax notes. Optional keys and nullable values independent, undeclared keys refused. First slice only extension input/output and operation output; depth 2, 1..8 fields, primitive/List(1..8), no DB column, references, arbitrary nested arrays or policy input. Actual Rust/SDK/HTTP execution and five-form parity pending. Prior CI d9e0e184: 12 pass / 4 fail, Service semantic conformance passed; Verify's exact nested traversal needless borrow fixed in 8977f708; worker process ownership diagnostic, SDK semantic-definition-matrix extra DEF.MISSING_ITEM, dependencies and release gate remain open. No release or support promotion.

- 2026-12-07: SDK semantic-definition-matrix failure at d9e0e184 (run 47793328832) traced to a secondary missing-item diagnostic after rejecting the sole provided update-effect assignment. Check source presence instead of the empty lowered map; preserve DEF.BAD_RANGE and truly absent syntax rejection. Rust regression source added; rerun pending. DATA-18 follow-up already present at 117e4b3a; no duplicate changes.

- 2026-12-07 DATA-19: additive worker-only Int64 (canonical signed decimal string, exact i64 bounds) and Float (finite approximate binary64 JSON number) candidates, shared Rust validation and TS/Python codegen and response checks. Existing Int/Id/Decimal wire unchanged, existing resource/enum name resolution preserved. Extension I/O and operation output only; no DB storage, policy inputs, nested types, arithmetic or migration. Regression source added; execution and full acceptance pending. Decimal remains the exact fixed-point alternative. No support or release promotion.

- 2026-12-07 DATA-20: reviewed existing atomic create/apply(delete/update)/compose, result spans and idempotent journal; no new duplicate API. PostgreSQL bundle planner now enforces operation-count cap even when called directly, preflights exposed apply targets, duplicate IDs, typed input and create shape for every item before executing bundle rows. Transaction-time authorization, locking, sealed assignment checks and rollback retained. No partial-success mode, no bulk create batching or MySQL parity claim. Malformed later items can now be rejected before earlier runtime/business errors. Regression source added; actual CI pending.

- 2026-12-08 DATA-21..24 first hardening batch: duplicate unique member and exact ordered unique declaration refusal (different index order preserved); no automatic upsert or cross-tenant conflict response added. Existing atomic create/transition is not an atomic upsert; designing a conflict target, authorization and concurrent retry remains open. DATA-22 private/no-store default for JSON transport responses, existing SDK caching unchanged; no shared server result cache introduced because row/field policy, actor, time, deployment and external writes cannot be safely invalidated from local dependency names alone. DATA-23 strict whole-string TS date/time/decimal validation and Python Email Unicode White_Space alignment; no silent value normalization. DATA-24 definition-only btree candidates in explain-read, no live catalog/EXPLAIN/DDL execution; explicit managed PostgreSQL relation/index name collision and length preflight. Existing migrations keep their names, further generated/implicit index collision coverage and actual DB measurement pending. All four remain IN_PROGRESS; source tests only, no acceptance promotion. Prior ab2fbd4b CI 13 success / 3 failed; corrected obsolete nonnullable avg diagnostic and bundle malformed shape assertion from Verify logs. Parser small-stack, isolation, commit-unknown and durable-job/webhook regressions and dependency/release gates remain open.

- DATA-24 follow-up: regression source covers explicit index/table namespace collision, identifier truncation and explicit unique/partial-index collision. DATA-23 List descriptor exact consumption also aligned with server. Tests not executed in this session.

- 2026-12-08 DATA-22/23/24 follow-up: SDK cache default capacity 128 entries (0 disables storage, maximum configurable 1024), LRU eviction and expired-entry cleanup, actor epoch prevents A→B→A from reviving an earlier pending response; no change to server-issued TTL or dependency-based invalidation. Legacy direct worker record validator enforces declared ranges; typed List sparse-array guard tightened; index diagnostics restrict candidates to known indexable scalar types. Regression source added, runtime/CI acceptance pending. DATA-21 remains conflict-target/authorization design work, not an automatic upsert. No production DDL or release.

- 2026-12-08 CI recovery after DATA-21..24: b332040c push had 11 successful / 5 failed workflows. Service semantic conformance (47928906425), SDK semantic E2E (47928906423) and Verify (47928906454) show the same rustfmt diff in service index diagnostics; applied the exact correction in ce02c5c3. Verify also recorded a failed isolated leader-ownership diagnostic with unavailable /proc state, while the subsequent 21-test isolation suite passed. 5696645f moves diagnostic sampling before kill_tree/start_kill instead of after termination, preserves the existing strict regression assertion and cleanup order, and does not extend the 5-second deadline. This is a targeted candidate, not proof of the root cause or passing CI. Dependencies (47928906397) reported serde_json 1.0.151 (RUSTSEC-2026-0649/0650; patched >=1.0.157), yanked pin-project-lite 0.2.17 and ws 8.0.0–8.22.2 in the Socket.IO client fixture. Regenerate all affected lockfiles with the native package managers, review resolved versions and rerun audits; no advisory waiver or fabricated lockfile checksums. Release gate (47928906369) reported full-regression failure; no release acceptance. New SHA runtime, PostgreSQL and CI validation remain pending. DATA-21..24 remain IN_PROGRESS.

- 2026-12-08 CI recovery round 2: 42dfdf4d push 13/16 successful; SDK semantic end-to-end and Service semantic conformance passed; Verify fast passed, core failed (47939465309). Core failures included aggregate_order_filter and nullable_cursor process-global schema initialization, commit_unknown_wire SQLSTATE 57P01, durable_job_commit_loss attempt count 3 vs expected 2, and outbound_webhook retained failed effect journals. 72aa8a35/ec4680c2 initialize identical per-binary fixture schema before planner-only tests; 64ec06b8 classifies asynchronous termination and explicit unknown-completion SQLSTATEs at COMMIT as unknown, not a definite rejection, while preserving pre-send/constraint semantics. c6110ebd updates webhook regression to require one signed delivery, one successful journal and two distinct failed intents with retryable markers and request digests, consistent with existing durable digest retention. Dependency audit 47939465356 confirmed serde_json across 10 lockfiles, pin-project-lite across 9, and ws in Socket.IO fixture; d3f816ab adds a targeted native regeneration script (not executed here; no lockfile or advisory exceptions changed). Durable retry count remains unresolved; do not relax the exact-attempt assertion. Release gate 47939465277 failed full regression; new commits not runtime-verified. No acceptance promotion or release.

- 2026-12-08 durable recovery round 3: Verify job 147048959125 showed epoch 2 outcome update rejected three times and settlement abandoned, before attempt 3 succeeded. This establishes the failure point, not whether the lease/attempt deadline or another predicate caused it. 6377e4aa skips already closed idle connections before checkout and adds a real PostgreSQL termination regression. 1884e13e fixes false success on Ok(false) in early outcome persistence, treats transient settlement guard/effect lookup failures as settlement retries rather than new business attempts (preserves an observed COMMIT_UNKNOWN through bounded settlement), and logs only lifecycle eligibility flags on rejected outcome updates. a6d7faa7 installs statement/lock timeouts before the claim deployment lock and makes post-admission pool reset failure non-fatal. None relaxes lease ownership, deadlines, or the exact two-attempt regression. Root cause and runtime acceptance remain unproven; if rejected updates recur, inspect lifecycle flags, elapsed time and fault proxy evidence. Bounded settlement exhaustion and durable recovery of an unknown outcome still need explicit fault-injection coverage. 5373f077 CI snapshot: 11 success, 1 dependency failure, 4 cancelled (including Verify and Release Gate); cancellations are not passes. Cargo unavailable and registry DNS resolution fails in current environment, so no native lockfile regeneration. No release or DATA acceptance promotion.

- 2026-12-08 feature continuation (DATA-20/22/24, SEC-08): df89443f bounds cache epoch metadata (1,024 distinct tracked resource counters, global invalidation on overflow, clearing snapshots while preserving unresolved writes); a1b5b170 adds overflow regression. The exact cache.ts Git blob 86b2275649e27c08839d8c85340914c54cf38989 was verified locally and five independent Node 22.16 regression cases passed (large batch overflow, incremental overflow, selective/duplicate tags, actor ABA, unresolved write). This is not a full SDK/PG test run. 5663ab92 checks physical column collisions and 63-byte limits including generated encrypted lookup columns and reserved aip_outbox at the DDL generator; existing product migration validation remains. 496c6ceb rejects malformed optional alg/use/kty and private key material even in skipped JWKS entries, retaining supported public mixed key sets. 84cce2d4 shares create literal allowlist/type checks between atomic preflight and execution and validates compose constants before target locks; authorization and rollback remain transactional, no partial success or upsert claim. Rust compile/fmt/PG regression execution unavailable here. 281ad210 records [DATA/SEC design review](data-security-decision-review-2026-12-08.md): actual report/aggregate capabilities and four window/subquery use cases, upsert alternatives, explicit count compatibility decision, tenant policy options, SEC-04–14 source triage. SEC-01 BLOCKED_DECISION for default semantics, DATA-14/15 and SEC-02/03/08 IN_PROGRESS. No unchecked item promoted to DONE. No public DSL/wire changes or release.

- 2026-12-08 SEC/EXEC continuation: 93e24bd2 CI observed 8 success / 4 failure / 4 running at inspection; Service semantic conformance 47959896665, SDK semantic E2E 47959897042 and Object storage 47959896726 reported the same durable.rs rustfmt hunk, applied exactly in d5cfd67e. Dependency failure remains independent. 7152f65b applies the existing six-field managed call validator to read extensions before host dispatch and refuses a sub-millisecond remaining SQL budget rather than granting 1 ms. c57384f0 applies the same frame validator to both write invocation paths, retaining prior unknown-key and expired-token classification and transaction poisoning; mock host regression for missing input added. f2d06a10 locks existing DB quota scopes through update and rechecks scope existence under the new-key capacity advisory lock, avoiding insertion outside the capacity fence or redundant eviction when the same scope was concurrently inserted. ef3a0c6c adds concurrent first-hit regression at full capacity (exactly one allowed, one limited, row cap preserved). Existing live-window eviction is an explicit availability tradeoff in existing tests: strict non-evicting security quotas would need a separate policy decision; no change to quota keys, window, default limits, or credential-route admission. SEC-04/05 and EXEC-02 track prior implemented stabilization (reference checks, nested grant/reauthorization, typed record/list) rather than duplicate work; SEC-12 and EXEC-01/03/08/11 move to IN_PROGRESS for this ABI/budget and quota work. EXEC-08 still has distinct read/write/job business error contracts; not unified. Rust/PG tests and compilation not run locally, new CI pending. No acceptance promotion or release.

- 2026-12-08 JOB/event continuation: 30b44703 push completed 13/16 workflows successfully, including SDK semantic E2E, service conformance, object storage, Linux worker jobs/cgroup, database contracts and concurrency. Verify head-fast passed; core (147124017619) failed the isolated runtime probe leader ownership observation, despite the pre-kill sample change: /proc fields unavailable, detached fixture survived as documented; root cause not established. Dependencies and release gate remain failed. cd91aebd changes age-based event expiry to delete only the contiguous old prefix before the first fresh event, using one statement timestamp rather than assuming monotonic wall time; deterministic stream ordering; c32dfcdc adds a nonmonotonic timestamp replay regression. 2387c785 fences operator job redrive by observed lease epoch, deployment, result expiry and retained grant; returns success only for an actual one-row update, with current-state classification on a rejected CAS. a0c28c2f locks job row before the CLI checks unresolved effects to keep that check within the redrive transaction. 35a30c62 adds a two-connection concurrent redrive regression. SEC-11/OPS-07 track existing fixed-field trace and bounded log sink; SEC-14/RT-02/JOB-10 track existing event replay and payload expiry plus this hardening; JOB-07/08 track journal/CLI retry fences. No new workflow DSL, global event ordering, generic consent/erase API or release claim. New Rust/PG regressions pending CI; existing strict worker observation test unchanged. No item promoted to DONE.

- 2026-12-08 scheduler/claim continuation: previous batch confirmed on main through 8f6cb4e7 (six commits including concurrent redrive regression and ledger). Service conformance run 47963935734 failed on the event regression rustfmt hunk only; f10b0c00 applies the exact logged correction. ed8ca7aa fixes latest cron slot selection across DST folds by comparing actual UTC instants on a matching local day (at most 1,440 local minute candidates); fixed-hour first-only and wildcard-hour both-occurrence policies remain, and four regression assertions cover the repeated hour. 58dea35e rejects duplicate explicit message owner/queue combinations even when handler principals differ, keys implicit owner scopes by issuer and subject, and requires a declared job grant; explicit versus resolved implicit owner collisions still need deployment-time binding evidence. 6efcd433 bounds claim-time expired-run sweep to 128 rows and uses FOR UPDATE SKIP LOCKED so locked expired work cannot stall unrelated claims; 90fe80fc adds separate-connection regression retaining terminal expiry semantics. JOB-01 tracks existing nested replay/authorization recovery work; JOB-09/11/12 now IN_PROGRESS. No DAG, fan-out, long-duration workflow, generic compensation or real broker support promotion. New Rust/PG tests not run locally; CI pending. Existing dependency and probe ownership failures unresolved. No item promoted to DONE.

- 2026-12-08 workflow continuation: 75a46730 Service conformance run 47964349282 stopped on the triggers.rs rustfmt hunk, corrected exactly in 35c1716d. c7726481 introduces a pure internal graph validator/ready batch planner, 83c77011 compiles it in aip-execution, 95687712 bounds dependency identifier allocation and expands invalid graph tests. Candidate bounds 64 steps/256 edges/16 concurrent running steps; deterministic dependency ordering, cycle/duplicate/unknown dependency rejection, independent branches proceed, failed/cancelled ancestors block descendants, uncertain outcomes do not unlock children. Unit regression source covers fan-out/join, limits and invalid snapshots; no Rust toolchain locally, no execution evidence yet. 5217d24c [workflow contract review](workflow-contract-review-2026-12-08.md) compares existing nested jobs/app transitions versus opt-in persisted graph, wait/signal, and compensation alternatives with representative cases and security/cost boundaries. JOB-02/03 implementation partial; JOB-04/05/06 and EXEC-04/05/06/07/09 design/source review started, not implementation completion. No public DSL, wire, fingerprint, storage schema, or worker state change; no actual DAG dispatch or durable workflow migration. Existing release blockers remain. No item promoted to DONE.

- 2026-12-08 outbound HTTP/OAuth continuation: 0ea7a385 fences circuit breaker admission/outcome by generation so an old success or failure cannot alter a newer open/half-open circuit. eee96043 adds bounded single-flight OAuth client-credentials token refresh, compares rejected token before invalidating the cache, records HTTP status before body parsing so non-JSON 5xx and 401 still affect breaker/token management without changing returned parse errors. 26d9b67b exercises concurrent token misses in the existing loopback integration fixture; f51991f9 adds stale 401 cache regression alongside the circuit breaker unit regression. fc9ccef2 applies the exact workflow_plan.rs formatting hunks from Service conformance 47964905929 (previous f0c78ab0 push had 1 pass, 2 failures, 13 cancelled; no complete fresh CI evidence). SEC-06/10 and HTTP-06 track machine-token and secret handling improvements, NOT an authorization-code/PKCE implementation or secret provider. HTTP-11/12 track existing named broker, pinned destination, response bounds and signed webhook infrastructure plus the broker corrections; no new streaming or payment contract. Rust toolchain unavailable locally; tests not executed here. New CI pending; no item promoted to DONE.

- 2026-12-08 HTTP/files continuation: ae4fc6fd CI completed 12/16 workflows successfully, including Service semantic conformance, SDK E2E, DB, concurrency, external brokers and Linux worker jobs. Verify core 147138573427 still fails runtime probe leader ownership observation; Object storage 147138474525, Dependencies and Release Gate failed. Object failure root cause not yet isolated. 1899991f makes the existing bare MIME type/subtype validation reject multiple slashes and adds unit test source; ea11126d and 5551596e share it across object storage and HTTP file response. 96123b92 moves worker file bucket checking into the existing owner/bucket SQL predicate before content retrieval; 418729e8 adds DB regressions. This is metadata validation, not content sniffing/quarantine. Existing malformed stored types may fail validation; no data rewritten. c3f79749 [HTTP adapter review](http-adapter-contract-review-2026-12-08.md) compares external gateway, opt-in typed adapter and unrestricted alternatives for REST/OpenAPI, streaming, multipart and provider modules. HTTP-01/02/03/04/05/07/08/09/10 and RT-05/08 started (mostly source/design review, not feature implementation). No public adapter API, streaming, provider certification or real AWS/GCS testing; no new schema or wire contract. New Rust/PG regression tests not executed locally. No item promoted to DONE.

- 2026-12-08 RT-01..04 continuation: 04fc4db3/09fef836 discard incomplete SSE frames at EOF and stop buffered event delivery on cancellation, with regressions; 61005dc6/0e6475fa add TS `client.subscribeRead(query, signal?)` over the existing SSE query subscription, reusing generated read row validation, contract fingerprint, bounded parser, credential/redirect policy and session generation fence. Session replacement aborts old subscriptions; query reconnect starts from a full snapshot, not the event cursor. 17c848fa adds mock regressions for validated snapshots, invalid row/type, wire error and session replacement. 91aee65a/6fb59797 fail closed on malformed/oversized WebSocket frames and non-increasing event cursor; no implicit retry. 45ba3db7/b1f7beb0 update infrastructure and SDK usage docs. 07cb0bc0 [realtime contract review](realtime-contract-review-2026-12-08.md) compares explicit vs bounded retry, existing resource subscriptions vs group event ACL, existing typed HTTP commands vs opt-in socket command envelope. RT-01/02 partial code; RT-03/04 source/design review only. Python, query WebSocket helper, bounded retry and actual membership/tenant ACL or bidirectional protocol remain open; no server DSL/wire/schema change. Current environment cannot resolve github.com for native checkout, Rust toolchain absent; new tests written, not executed locally. Existing release gates remain; no item promoted to DONE.

- 2026-12-08 RT-05..09 continuation: Object storage job 147138474525 reported only failed label diff; Rust/PG/MinIO storage checks passed at ae4fc6fd. dce38530 removes the exact trailing whitespace in the workflow review (new CI not yet confirmed). 27759227 advances ledger version on each reconcile claim, fencing stale absent/stored/hold settlements after reclaim; 4803de89/7bb1d322 add a regression without exposing private version. 0171398f/b0bca3e4 share TS bare MIME validation, enforce full-string component rules on managed file upload/download; 6c417b93 aligns Python managed file metadata, bounded canonical base64, size and delete response with the existing TS contract. f9ff8198/4d279433 add SDK regression sources and repair incomplete mock metadata. 4728f901 [file/storage contract review](file-storage-contract-review-2026-12-08.md) compares opt-in scanning, durable converter and bounded ingestion options; identifies unresolved old presigned URL charges, multipart completion/abort and listing lease races. RT-05/09 partial code; RT-06/07 design/source review; RT-08 previous MinIO evidence only, real AWS/GCS unverified. No new parser, converter, sniffing/quarantine, public DSL/wire/schema, provider certification or hard quota claim. New tests not executed locally; release gates remain. No item promoted to DONE.

- 2026-12-08 RT-10..14 continuation: bc279fb4 preflights overlapping chunk counts before allocation, refuses mismatched per-batch embedding cardinality and out-of-scope store rows, and checks answer provider before spending on query embeddings. 85abf642/cf62a417 add RAG regressions for wrong batches, overlap limits, search-only answer and cross-owner adapter output. f01aea81/f97abb3f refuse explicitly malformed Redis LRANGE indices and add native test cases. 73bfa059/0231e96d reconcile MySQL managed-execution documentation and unsupported infrastructure messages with existing job/files/events/messages/HTTP slices; no MySQL gate removed. 0c85d67e corrects RAG corpus sizing inequality and documents limits. b04ddcf2 [AI/data adapter review](ai-data-adapter-review-2026-12-08.md) compares RAG ACL/vector options, named AI adapter, Mongo/Redis external effects, MySQL parity and other dialect acceptance. RT-10/12 partial code; RT-11/13/14 review only (RT-13 documentation/diagnostics). No new model API, tenant ACL, ANN, dialect support or release. New tests not executed locally; existing release gates remain. No item promoted to DONE.

- 2026-12-08 OPS-01..06 continuation: a39b6adb/ede98882/fc0cdcfc prevent unpinned Python discovery from retargeting unsettled writes to a different fingerprint, enforce exact fingerprint strings, JSON content type and 32 MiB real HTTP response bound with sanitized request IDs; injected transport remains caller-controlled. Regression sources added, existing wire negotiation retained. c06bc73e marks query object/list cardinality changes breaking even when row shape matches (PoC compatibility report only). c0b03d91/f92a1d86/64b1a384 apply external PostgreSQL adoption total plan/apply deadlines of 12/25s with unsettled apply outcome and stable unique physical table lock order; no business DDL or online migration change. df0f1b0a fixes seven Clippy unwrap-used violations from Verify job 147238366786 without weakening JWKS assertions. ac1041fd documents Python behavior. 6b360a77 [operations compatibility review](operations-compatibility-review-2026-12-08.md) compares version routing, expand/backfill/contract, rollback/restore, external adoption and SDK parity. OPS-01/02/05/06 partial code, OPS-03/04 design review only. At 2c0aace5 13/16 CI passed (Object storage now passed); Dependencies, Verify, release gate failed; worker timeout leader observation still missing. At 22754fc3 1 pass/15 cancelled. New tests not run locally (GitHub DNS unavailable, Cargo absent); no new runtime evidence, release or DONE promotion.

- 2026-12-08 OPS-07..12 continuation: fc06c193/12bbc63d/bb90dbb9 bound counter label tuples per family to 4096 plus one overflow and operation/job histogram labels to 256 plus one overflow; unregistered wire codes and unknown job states collapse to UNKNOWN. 33f8e286/6cb1a2df validate OTLP endpoint authority, headers and duplicate names, refuse redirects, skip missed timer ticks, count full/closed queue drops and non-2xx/network export batch failures in Prometheus/OTLP. Added source tests for metric cardinality, invalid configuration and collector 503; no partial-success parsing or retry guarantee. 2be58094/6ddd31b6 fix exact formatting failures in previous OPS commit 046739b9 (Service semantic conformance job 147254928685; other 15 workflows cancelled). 0d8df99e documents exporter behavior and corrects stale MySQL scope. 3280c3ee [operations runbook](../../product/OPERATIONS-RUNBOOK.md) adds existing-metric PromQL dashboard examples, missing queue/pool/resource measurements, fault/soak protocol, platform/feature/support gates. OPS-07/11 partial code; OPS-08/09/10/12 runbook and evidence review only. No actual dashboard deployment, soak, platform install, SLO certification or feature rollout. Rust formatting/compiler/tests cannot run locally; new head CI pending verification. Existing worker leader-ownership and dependency blockers remain, release blocked; no DONE promotion.

- 2026-12-08 DX-01..08 continuation: 7d6257bb fixes exact OTLP formatting errors from prior head CI job 147257605318. 43122dfd/0b986e1e add offline explain-operation with shared operation descriptor and explicit non-execution/non-authorization flags, full/read-only fingerprints in catalog/diff, field policy and exposure change indicators and conservative impact label; test source uses actual documented operation DSL. cdf57396/811acdd1 reuse generated read descriptor projector in local catalog without altering binding text or runtime exposure. 870b58a7 [developer workflow](../../product/DEVELOPER-WORKFLOW.md) documents CLI author loop, fixture-based commands and controlled agent comparison. 0687ddd7 [DX review](dx-author-tooling-review-2026-12-08.md) records concrete FaceReview duplicate projection and FlaskBB ordered move orchestration, with no unsupported L3 or quantified reduction claim. DX-01/02/03/04 partial code; DX-05 static inspection only, DX-06 source review, DX-07/08 procedure/example sources only. No actual agent trials, fresh install, runtime test, migration approval, SDK/ABI change or release. No DONE promotion.

- 2026-12-08 APP-01/02 continuation: latest main already contained DX-01..08 (82e791ca), so avoid duplicate DX changes. CI jobs 147260504863/147260493800/147260510868 all show the same serde_json macro compile error in the offline diff; b4478bc1 calculates exposureChanged before the macro. New CI not yet verified. 6369d4dc/d2862e27 harden FaceReview read adapter scalar JSON bridge container shape, page metadata and invalid-detail-before-write handling with mock regression sources; intentional original null/missing list handling and view count failure behavior retained. f30e89cd [community review](app-community-review-2026-12-08.md) compares actual Merrivoo source f4d9340b (owner/guest permissions, idempotent create/visit, locked projection recompute, ranking tie order) against candidate L1-L4 boundaries and defines negative cases; no source app changes. APP-01 source review, APP-02 partial code; no live DB/UI test or productivity measure this run. Other APP items remain open; no DONE promotion or release.

- 2026-12-08 APP-03..08 continuation: 2993957c/fc083414/4fd88429 fix bare UNKNOWN/PRIVATE_SECRET wire registry audit failure (FlaskBB remaining contracts job 147263376647) by using lowercase metric-only unknown labels, retaining registry enforcement. At 5b1f433a ten CI workflows passed including service, DB, SDK, concurrency and storage; Dependencies and FlaskBB remaining contracts failed; three were running. 479215fb/b226bc07 add scenario evidence/duplicate/process checks, selected-unit preflight, full source SHA/dirty state and tested binary SHA-256/version; stop printing configured DSN in summary. 32936ff1 fixes storefront exact decimal ID lock ordering using BigInt; 4cc0f63b adds PG-free mock regressions. Node v22.16.0: 3/3 passed on local files whose Git blob IDs exactly match main; full runner/PG/provider tests not executed. 48ee3c8a [cross-domain review](app-cross-domain-review-2026-12-08.md) compares existing storefront/saas/teamdocs fixtures, actual Stock-gosu checkpoint/store and Ttakkari work/evidence code, owner event ACL and managed execution limits. Identifies payment test-double public primitive and unbacked restock gaps, approval/revocation, bulk/time-series, agent lifecycle, group ACL and resource-free definition proof. APP-03 partial fixture code, APP-04..08 source/design review only. No app deployment, provider action, DB-free runtime claim, release or DONE promotion. Current head CI not verified.

- 2026-12-08 APP-09..11 continuation: 85fabd3e/a5c6876b bound expression app runner startup output and direct child lifetime, reclaim failed readiness processes, escalate SIGTERM to SIGKILL, clean runner-owned PostgreSQL startup failure and attempt schema cleanup even after stop failure. 532fc91d adds actual Node subprocess regression tests; 4/4 pass on local Node v22.16.0 with exact main blob hashes. cd8efbfe [105-ID crosswalk](capability-crosswalk-2026-12-08.md) maps historical capabilities to related current tasks; b087e572/a6a6755b add structural validator and four tests (4/4 local pass with exact main blobs). Connector-side checks against actual current documents confirm 105/105 unique legacy IDs, 126 unique tasks, 105 linked tasks, 21 additional/cross-cutting tasks, no dangling links. e645e679 [productivity and provisional evidence review](app-productivity-and-final-review-2026-12-08.md) measures selected source lines for SaaS/community/teamdocs/storefront (312 definition, 806 TS scenario, 181 Python scenario, 64 selected extension; 58 named scenario call sites, not executed passes). No matched framework LOC or time comparison. CI 845ec6f9 completed 2/16 success and 14 cancelled. No independent reviewer, full Rust/PG run, support verdict or release. APP-09 source inventory, APP-10 partial harness code, APP-11 crosswalk only. Remaining nine untouched G-03/04/06/07, SEC-07/09/13, EXEC-10/12; no DONE promotion.

- 2026-12-08 final untouched-group continuation G-03/04/06/07, SEC-07/09/13, EXEC-10/12: 05453f86/4c73d651 constrain MySQL mailbox delivery-failure cleanup by subject/purpose/secret digest instead of deleting all challenges; 5be570da adds actual-DB regression source for a different newer secret, reset purpose and another subject. Same-code collision and provider-outcome uncertainty remain; no schema or public contract change, test not run here. ab854b48/d383eba5 correct historical support vs current feature candidates and stale README job claim. e3e05e55/77e356d7 add machine-readable task report and regression sources with separate 105/126 denominators and no inferred product support. Connector-side validation on current document text: 105 unique mapped legacy IDs, 126 unique task IDs, no dangling links or checkbox mismatch; Node test suite not executed in this turn. 909e64eb [product path review](product-path-review-2026-12-08.md) covers actual product/PoC/feature routes, matched comparison protocol, delegation and middleware alternatives, encryption gates and bounded special algorithm execution; no new live framework or provider run, no delegation, middleware or crypto activation. At 4234e233 13/16 CI succeeded, Dependencies failed, Verify/release gate cancelled. Current combined CI pending verification. All 126 tasks now assigned a non-OPEN status; this is only initial traversal, not completion. G-03/04/07 partial documentation/tooling; G-06/SEC-07/SEC-09/EXEC-10/12 source/design only; SEC-13 partial fix. No DONE promotion.

- 2026-12-08 second pass: 5b134e8a adds independent focused-recovery workflow, existing required gates unchanged. Run 48009818465 job 147284751971 resolved real registry dependency candidate and passed tools/dependency-check.sh (all ten Rust manifests plus npm/pip). Artifact 16145008943: source SHA 5b134e8a6af93d531c4d33198d3565c87b1bbef7, zip SHA256 8716b123bdb86f62c970df4999e3d7fbaf3d5b8db116e0bbe96e45c02c977760 and patch SHA256 e50b4bf622e714a6d136a5e5e6534af3cf64d4049d18645d4f35909e030a695f verified. Reviewed exact 12-file patch (10 Cargo.lock, npm lock/manifest); applied via 8fecf7d0..cd895097 with each old blob matching source and each new blob matching candidate patch. serde_json 1.0.151→1.0.157, pin-project-lite 0.2.17→0.2.19, ws 8.21.3→8.23.1 with compatible transitive override; socket.io-client 4.8.3 unchanged. No advisory waivers. New main required CI still needs confirmation.
- Focused DATA job 147284752246 at 5b134e8a: read suite 16/18 tests passed including aggregate_extended, grouped_report, filter_tree, full_text, nullable_cursor, relation_query; sum_product and nested_traverse live tests failed at sqlgen::set_schema because planner-only tests initialized process-wide default first. 2d0dab52/141c6bbe/9151fdf5/ec29ec5b/6541f61d/fd81c137/0f9cdc83 initialize same process-specific schema in all planner-only tests in seven affected files; no change to product schema fence. Compiler arithmetic 24/24, worker list/record/int64/float 3/3, generated contract 11/11, Node SDK/harness 25/25 passed. Python 53/55 (two failures missing mypy/uv, not a verified typecheck result). c8714a03 registers new report/evidence regressions in normal Verify. Next focused run must install pinned mypy and execute actual write arithmetic too. No item promoted DONE: evidence covers bounded candidate slices, remaining full product/SDK/adapter scope and independent review still required. Worker probe ownership and Verify/release gate remain separate blockers.

- 2026-12-08 second-pass evidence: focused run 48010999078 job 147288648570 succeeded at exact SHA 1a26e7899e193957920c3ed9e26c0b4fd3725e34. PostgreSQL read 18/18, compiler arithmetic 24/24, PostgreSQL write arithmetic/rollback 18/18, worker scalar/list/record 3/3, codegen 11/11, Node SDK/harness 25/25 and Python SDK (including mypy) 55/55, total 154/154. DATA-02/03/04/10/11/12 advance to VERIFIED_PENDING_REVIEW for bounded implemented slices (distinct/null/visibility, exact sumProduct SQL oracle/precision, grouped report limits, multi-hop policies/cost, cursor complete traversal, filter tree injection/shape/cost). Not DONE: independent review and product-path scope still need confirmation. DATA-01/05/06/07/08/09/13/16/17/18/19 retain IMPLEMENTED_UNVERIFIED as broader acceptance needs additional evidence (e.g. independent SQL average oracle, timezone/DST, pagination/relationship variants, search ranking/index, broader arithmetic and five-format typed round trips). Full release gate not passed; 1a26e789 main push had 2 success, 14 cancelled, independent focused workflow survived.
- Worker ownership follow-up: e3fe4ec0 checks the live Child handle and Linux waitid(P_PID, WEXITED|WNOHANG|WNOWAIT) before explicitly signalling a saved PID/process group, treats ECHILD/unknown as unconfirmed, keeps /proc sample supplemental, and asserts actual kernel-observed exited child in the existing early-wait mutation test (mutation anchor retained). 1dc0fc6c adds direct regression for preserved exit status then ECHILD after reap. Local Python os.waitid smoke observed an exited child without reaping and ECHILD after wait; this validates kernel semantics only, not Rust compilation or complete process-tree cleanup. Isolation::None detached-orphan limitation remains. Rust worker tests and negative mutation control require CI, not yet verified. No release or DONE promotion.

- 2026-12-09 scoped DATA closure review at main d92e3245: the original acceptance criteria (not the full product support matrix) are satisfied for DATA-02/03/04/11/12 by reviewed source tests and focused PostgreSQL evidence at exact SHA 1a26e7899e193957920c3ed9e26c0b4fd3725e34, [run 48010999078](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48010999078), 154/154. Reviewed current aggregate_extended.rs (duplicate/null/distinct, empty population, hidden rows and target Ref visibility), aggregate_sum_product.rs (database numeric multiplication and independent SQL SUM oracle, exact scale/overflow), grouped_report.rs (multiple dimensions, null group, visible rows, ordered limit and rejected invalid dimensions), nullable_cursor.rs (all four mixed directions and four page sizes with ties and hidden rows, complete walk against unpaginated ordering), filter_tree.rs (nested boolean logic, malformed/empty shapes, bound injection string, leaf/cost limits and row policy). DONE means the bounded implemented PostgreSQL slice satisfies the checklist acceptance, not all possible types or adapters, release approval, or new execution at the current SHA. Outstanding broader scope: DATA-02 text/enum and multiple-field DISTINCT; DATA-03 general expressions under DATA-16; DATA-04 arbitrary timezone, richer HAVING and scan-cost evidence under DATA-05/06, multiple measures and MySQL parity; DATA-11 relation cursor/MySQL; DATA-12 broader filter combinations/MySQL. Keep DATA-10 open for fan-out and other acceptance gaps. Do not promote the remaining eleven IMPLEMENTED_UNVERIFIED tasks without their specific acceptance evidence. The current main dependency repair changes only lockfiles; normal CI must rerun.
- 2026-12-09 dependency repair: [run 48192116480](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48192116480) on diagnostic SHA b062f267fdb76cf247f393b7953305fcc26a2cab passed the existing dependency audit over all ten manifests and npm/pip. Artifact 16232351996 ZIP SHA256 4f2d6daf6eb23f88d61522aa4a2f0ecc301337bce0ccbca54f545c631b2fcad8; patch SHA256 7de28b04c4bc69bc9c9df9ff5009366c17b5325c3364fa5b5376d365d6099413. Verified original and resulting Git blob prefixes for all ten files; exact patch in 090df718e445be87af7cd7c3aa615debfdb810b9 upgrades only serde/serde_core/serde_derive 1.0.229 to 1.0.230 and their registry checksums. No advisory exception or gate change. RELEASE_BLOCKED remains until actual required checks and release decision.

- 2026-12-09 third-pass DATA acceptance: main 1e131b99580691bb8e25e7aa90e8c1eb7d74d6ee finished 15/16 workflows successfully, including Dependencies and Release Gate. [Verify core job 147929477345](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48194112862/job/147929477345) confirms aggregate_extended, aggregate_order_filter (both tests), grouped_report live monthly test passed. DATA-06 DONE for the bounded PostgreSQL aggregate filter/sort/offset and report minCount/ordered-limit contract: tests verify 10.00 sorts ahead of 2.00, stable ID ties, page offset, visible source/owner population, restrictive cost rejection and HAVING/limit. No general arbitrary HAVING, report cursor, scanned-row bound or adapter parity claim. Expanded existing aggregate_extended regression with independent SQL AVG/MIN/MAX oracle, negative half rounding, empty vs all-NULL populations and hidden rows; expanded grouped_report regression with Date vs Time day/week/month, session timezone variation, repeated DST-hour instants, nullable date, and equal-sum group tie-break under top-N. Added existing aggregate_order_filter test target to focused workflow. New tests are not yet executed; DATA-01/05/07 remain IMPLEMENTED_UNVERIFIED. The worker leader ownership normal control passed and intentionally mutated early-wait version failed as expected; do not misclassify the mutation as a remaining runtime defect. Verify failed two FaceReview browser journeys: recent open assertion and admin reissue expiry_users response body completion. Actual root cause not yet established. RELEASE_BLOCKED retained; no release or production DB change.

- 2026-12-09 fourth-pass DATA-08/09/10/13 review at baseline 8cfb96b6: relationship tests now compare actor-scoped predicates to an independent PostgreSQL join and compare both sorting directions, null/hidden targets, ties and limited pages against an independent SQL oracle (11fefb66, 873a0ec4, 9bfb25e7). Hidden target rank mutation must not alter visible filter membership or order. Cursor-enabled relation sorting remains explicitly rejected by plan_read (WIRE.CURSOR_FIELD_NOT_ALLOWED); regression pins that fail-closed boundary, not cursor support. DATA-08 remains open for to-many exists/any/all, DATA-09 for relationship cursor and wider adapter coverage. DATA-10 source review confirms the existing two/three-hop to-one allowlist, per-hop row and source-field authorization, nulls, depth and cost tests, but fan-out coverage is still missing. Full-text oracle regression (31c1cd94) covers case, punctuation, literal operator words, absent terms, NULL/empty and hidden rows under pg_catalog.simple; ranking, index strategy and multilingual configuration remain open. All additions are test-only, already included by the focused read test target list. Rust compilation and actual PostgreSQL execution of these new assertions have not yet been observed. No DONE promotion; retain 6/126 DONE and RELEASE_BLOCKED. FaceReview recent-open and admin-reissue failures remain separate unresolved blockers.

- 2026-12-09 fifth-pass: reviewed exact SHA 8cfb96b67e3dda830627b190b69311a5b70e5fbd focused recovery [run 48207923299/job 147976438267](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48207923299/job/147976438267). Checkout and job logs confirm expanded aggregate_extended and grouped_report passed; all eight read targets passed (20/20). DATA-01 DONE for bounded PostgreSQL Decimal AVG: independent SQL oracle, negative half rounding, all-NULL and empty populations, excluded unauthorized rows, output precision overflow rejection. DATA-05 advances to VERIFIED_PENDING_REVIEW for UTC day/week/month and Date semantics across UTC/New York/Seoul session zones including repeated DST hour; caller-selected bucketing timezone is not implemented. DATA-07 advances to VERIFIED_PENDING_REVIEW for Decimal row min/max and AVG; standalone aggregate type parity and wider boundary coverage still require review. Previous main d2c683ed had 14/16 workflows successful, Verify and release gate cancelled; this is not release approval.
- DATA-10 runtime fix e1bde2ae: previously the 64 to-one edge ceiling applied only to recursive calls, allowing additional shallow root siblings after the limit. Apply the same ceiling to all to-one edges and reject empty to-one projections consistently with root/to-many. Regression source 58b4f859 exercises exactly 64 edges, a 65th shallow sibling, reordered requests and empty projection. No new compilation or execution observed; retain DATA-10 VERIFIED_PENDING_REVIEW (nested to-many is still unsupported). DATA-08 to-many predicates and DATA-09 cursor require coordinated compiler/runtime/SDK contracts and remain open; no unsafe partial activation. RELEASE_BLOCKED remains.

- 2026-12-09 sixth-pass DATA-10/16–19: main a1cabf4b completed 12/16 workflows; Service semantic conformance, SDK semantic end-to-end, Verify and Release Gate failed. Service/SDK and both Verify formatting checks identify nested_traverse.rs formatting at line 116; 5371b224 applies the exact rustfmt diff from [job 147990287745](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48211995944/job/147990287745). Release Gate reported full-regression failure; independent cause beyond the known formatting failure has not been established. The worker timeout mutation failure in the log is not evidence of a normal-control regression. 8a918c28 and d16f34fe align the typed TS response validator with the runtime's nonempty to-one selection rule, covering both null and object responses. DATA-10 stays pending review.
- DATA-16 source audit confirms bounded typed arithmetic tests (five-form existing additive facts, multiplication/division assignment, invalid range, zero divisor, precision, overflow, drift NULL and rollback); exact prior focused SHA 8cfb96b6 passed compiler 24/24 and PostgreSQL write 18/18. No arbitrary expression or time-arithmetic support claimed, and no new arithmetic runtime change. DATA-17/18/19 source review confirms List/Record/Int64/Float are bounded worker output types, not general SQL field/input types; current compiler and generated bindings intentionally reject broader use. df3a4300 and 41874ece add combined TS/Python decoder regression cases over all three Id wires, safe-integer and Int64 limits, nullable versus omitted keys, unexpected fields, UTF-8 4096-byte limits, NUL and malformed surrogate text. 8e01a34b extends worker list and record tests to SafeNumber and success in both directions, including Unicode boundary values. 1271e726 adds existing worker scalar-domain unit tests to the independent focused recovery workflow. These new tests have not yet been observed running; DATA-16–19 remain IMPLEMENTED_UNVERIFIED, 7/126 DONE unchanged. Five-form structured output equivalence, actual worker-to-SDK round trip and broader arithmetic semantics remain gaps. RELEASE_BLOCKED remains; no release, schema or public numeric-domain changes.

- 2026-12-09 seventh-pass: exact SHA 1271e726 focused run [48226767623/job 148040313796](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48226767623/job/148040313796) succeeded: read 21/21, arithmetic compiler 24/24 and PostgreSQL writes 18/18, worker 10/10, codegen 11/11, Node 27/27 and Python 56/56 (167 total). DATA-05 DONE for the existing UTC day/week/month contract, Date vs Time and DST/session-zone independence; caller-defined business timezone remains an unsupported extension. DATA-16–19 VERIFIED_PENDING_REVIEW for the tested bounded slices only; five-form and live worker-to-client parity, general SQL type and time arithmetic expansion remain gaps. Main 936338b3 had 14/16 successful workflows; both Verify and Release Gate failed the historical prototype read-decoder test that expressly supports empty singular projections. Previous nonempty restriction was a compatibility regression, not a required safety feature. c5e6f3cd/faa27628 restore the runtime and SDK behavior; 37eb6042/57e67952 restore compatible tests and 1b7c0f8f adds a PostgreSQL visibility-only assertion (authorized empty object vs forbidden/absent null). The 64-edge limit is retained. No change to the existing prototype contract test. Latest fixes not yet executed.
- DATA-20 review: existing atomic preflight checks operation/target limits, create shapes, reference provenance, apply values/expect/input, and duplicate IDs per target. Do not equate this with arbitrary partial-success bulk or cross-request upsert. DATA-21: no new implicit conflict or tenant authorization behavior; declared conflict-key semantics and concurrency remain open. DATA-22: 6cd85343/949744bd prevent an earlier overlapping read that completes late from overwriting a newer resident cache entry, using fetch order independent of clock resolution and no per-key metadata map; test includes normal dependency invalidation. This does not establish global freshness across eviction/external writes; no shared server cache introduced. DATA-23/24 prior boundaries reviewed via existing checklist; no new normalization or DDL changes in this pass. 3f9d0c34 adds historical read-decoder, cache and atomic preflight tests to focused workflow without relaxing required gates. Keep DATA-20–24 IN_PROGRESS; no new CI evidence for this pass. RELEASE_BLOCKED retained.
