# PHI-01/02/03 및 RC-01 — 독립 제품 방향 감사 (2026-12-28)

**수용 판정 아님.** 기준 main `09a13b7425ee620b5835b7ea8bbcbb2a2284067f` (tree `d1b833a32f6ae4063ec7b7b2054bb9105a50ce9c`), 후보 `16fac869c7c10a24052851661eb52fec6f626386` (tree `785b171b78022c1e3c24f718c264f5f1e6e72775`). 두 tree의 제품 표준 01~06, 원칙, RC-01 대응표, FINAL 장부는 blob 동일. 정본 checklist blob `86e8a226665d1eb6b901fe2b5b95d8d32f749901`, SHA256 `02da74fded56bac64eff53cb14f3ff60c1dc851a38f0a9a00d82137063f5cbf5`. 103개(P0 73/P1 27/P2 3), 98 BASELINE_REVIEW, 5 IN_PROGRESS, DONE 0. 기존 공식 지원 판정은 historical 19개 후보의 범위이며 신규 기능 수용률이 아니다.

## PHI-01 / PHI-03: 충돌·예외 지도

[FOUNDER] 요구 표현력 최대화와 반복 구현/근거 없는 선택 최소화는 동시에 만족해야 한다. 서버는 계약·권한·정합·실행 최종 책임을 유지한다. 일반·변형 요구는 UX0~3 목표, 진정한 특수 알고리즘은 UX4, 특수 독립 시스템 UX5. PostgreSQL/IdP/SMTP/queue/object storage 자체는 합당한 인프라이고 API·업무·재시도·인증을 앱별 gateway에서 재작성하면 표현력 부채다. [TARGET]은 현재 지원 주장이나 결정된 문법이 아니다.

| 기존 판정·범위 (FINAL-17, SUPPORT, LIMITS) | 신규 수용 및 독립 감사 판단 |
| --- | --- |
| SEC-06 DONE/외부 IdP client_credentials. 기본 RS256 JWT 정식 지원; native API-key 수명·공통 session 부재 | AUTH-01~05 P0. 표준 IdP 자체는 UX1 후보, 앱별 변환 gateway는 UX5. 일반 principal/수명/부분 정책을 공통화해야 한다. 새 auth 정책 승인 전 기존 계약을 변경하지 않는다. |
| HTTP-01/02/03/07 DONE/외부 앱 조합, FINAL-16 REST/응답/multi-auth/sync webhook | HTTP-01/02/04/05/06 P0, AUTH-05. 직접 gateway 코드가 기능 시험을 통과해도 UX5. 기존 wire와 의미/실행/정책 정본 공유가 목표. 일반 REST, multipart, OpenAPI는 실재하는 공백; 특수 gRPC는 P2 경계 검토. |
| EXEC-05 DONE/확장, JOB-05/06 DONE/패턴·확장 | BIZ-01/02 및 FLOW-02 P0, FLOW-03 P1. 제한된 typed 분기·반복·보상은 일반 요구, UX4 우회를 native 완료로 세지 않는다. 기존 durable graph/wait/signal을 재사용하며 외부 exactly-once 약속 금지. |
| DATA-17/18/19 확장 I/O 선택에 한정, 저장 Float/Int64/array/object 불충분; TS create Time/Url never | DATA-01/SDK-01 P0, SDK-03 호환. 저장과 extension 타입은 구분한다. 범위/표현/wire/DB migration 의미와 frozen fingerprint 결정이 필요. 이미 있는 서버/Python 동작을 근거로 TS 타입 동등성을 주장 금지. |
| DATA-15 일반 CTE 제외, EXEC-07 savepoint/자유 격리 제외, EXEC-10 임의 middleware 제외 | DATA-02/03, BIZ-04, HTTP-03는 표현력 재검토. unrestricted SQL/hook/transaction 자유를 도입하라는 뜻은 아님. 이미 지원하는 typed 조합/안전한 default를 먼저 보강하고 부족한 일반 요구를 실증한다. 기존 안전 경계에는 충돌 없음. |
| DATA-22 RESOLVED_BY_DESIGN: server result cache 없음 (2026-12-26 위임 결정), 항상 private/no-store, client opt-in | CACHE-01~03 P1 재평가. 현재 결정 보호. 실제 외부 쓰기/정책 의존/change feed/다중 instance 무효화/시간·주체 경계 및 측정된 가치가 확인된 후 새 결정. 단순 TTL 공유 캐시는 목표를 충족하지 않는다. |
| RT-03/04, APP-07 앱 멤버십 조합·presence/typing 미지원; RT-07 외부 CSV 변환 | RT-01/04 P1; FILE-01 P0/DATA-08·EXT-01. 일반 실시간/파일 경로에서 앱 코드 비용 기록. 특수 spreadsheet 처리 확장은 정상일 수 있지만 기본 import/export 우회는 부채. |
| PostgreSQL 우선, MySQL feature·실험 공급자, RT-14 기타 DB 제외 | INT/FILE/ARCH 공통 adapter 의미·교체 계약이 목표. 지원 승격은 실제 provider와 실패의 동등성 필요. 다른 DB/플랫폼 무조건 출시 필수 아님(OPS-06 P2). |
| 공개 계약 frozen legacy fingerprint, canonical 비교용, 구 client 동시 지원 없음, ABI 1 stable/experimental 경계 | SDK-03 P0, SDK-04 P1, EXT-01/02 P0. 현재 공개 계약 유지. Time/Url 교정과 native domain-bound 실험 API 정제는 기존 소비자·fingerprint·ABI 영향 분리, 명시적 좁은 결정. 기존 PoC 또는 실험을 정식 경로 승격으로 카운트 금지. |
| FINAL-16/17 독립 시험/기능 분류 및 과거 DONE | CLEAN/PHI/RC, BENCH-01~05. 기존 기능 성공과 일반 native 충족률·공수는 별개. 실제 비교·holdout·독립 반복 전 G6 UNVERIFIED. |

예외 판단: 특수 protocol·추가 DB·Windows·특수 알고리즘은 필요성 및 비용 증명으로 유예 후보. 일반 P0 미달은 release-blocking이고, 가능한 방향에서 구현을 지속한다. Cache 안전 결정, 공개 계약, 실험 경계는 임의 해제하지 않는다. 이 관찰은 설계 충돌/정책 필요성의 분류이며 승인 요청 자체가 아니다.

## PHI-02: 실제 대표 여정의 UX 분류

아래 표는 이미 실행된 대표 사례의 사후 독립 분류(benchmark 사전 등록 분모와 다름). E0 문서/소스, E1 단위·정적, E2 실제 엔진+실DB, E3 CLI/SDK+실서버+DB, E4 독립/고정 RC. 각 행의 조건 밖과 최신 변경 후 회귀는 미검증. 두 검토자가 같은 사전 등록 표본을 독립 채점하는 PHI-02 완료 조건은 아직 남음.

| 수준 | 대표 요구 / 실제 앱 작성 책임 | 근거·한계 |
| --- | --- | --- |
| UX0 | 일반 읽기 기본 sort/limit; 서버가 선언된 행 budget 및 안정 id order 적용 | native PG17.12 `ordinary_query_defaults` 3/3; omitted vs explicit ASC, tie, filtered/nested cursor, malformed ordinary request. Rust SQL 양 dialect, 실제 PG E2; MySQL live 미검증. Integrated tree `ce4ff39ab68baaaeb042620868725c0e599e5a02`. |
| UX1 | 도구 목록/등록/검토 선언; 앱은 domain fields, actor, transition만 작성, bespoke routes/repos 불필요. PostgreSQL은 인프라 | Workshop basic 실제 PG CLI/TS-Python SDK E3, source tree `b1450e05d8736395d5d77fa0cebaafa21b976581`, CLI SHA256 `65ca59e1a91d7a14d24ee7807b73afe40454eedb8b5521638deac9d520316a12`. |
| UX2 | workshop page rows 20→5 한 값 변경, 기존 read filter/standard write 유지 | 같은 source-matched service journey E3; offline field diff + generated binds. Workflow AST omission/explicit five forms E1, 2/2 integrated; 의미 정본 보존, whole workflow runtime acceptance 아님. |
| UX3 | 기존 review 전이+inspection 생성; atomic compose, 입력 참조, keyed replay/restart; 별도 업무 서버 없음 | 같은 service journey E3; 별도 측정 그룹 재배정/nullable projection/취소복원/rollback test 1/1 PG E2. 선언형 조합이 작동한 특정 사례만. |
| UX4 | 특수 label/photo catalogue scoring rubric 코드만 작성, typed managed job 선언 | Workshop offline authoring/operation input/contract E1, 실제 rubric managed worker 미실행. Candidate `adc4b691` managed job green은 다른 fixture의 historical E3 범위, 이 rubric의 UX4 실실행 근거로 전이하지 않음. |
| UX5 | FINAL-16 독립 set1/2에서 맞춤 REST, 응답·복수 인증, 동기 webhook 및 업무 규격 외부 발송을 앱 gateway/scripts로 수행 | Historical independent trial set1 30/30, set2 34/36 및 phase2 42/46(1 skip), 이전 exact receipts. App-authored external code가 필요했던 관찰은 실제 debt; 새 independent native 대비 성능/공수 및 현재 roundtrip 미검증. 해당 일반 요구를 특수로 분류하지 않는다. |

현재 source-matched CLI: `node --test product/tests/independent-authoring-contracts.test.mjs product/tests/independent-inventory-authoring.test.mjs` 11/11, offline E1. `node --test --test-concurrency=1 --test-name-pattern='baseline and narrow|compose reuses|owned catalogue substring' product/tests/independent-inventory-journey.test.mjs product/tests/independent-catalog-search.test.mjs` 3/3 actual PG/TS/Python E3, 포함된 일반 substring 검색 외 검색 전체 지원 아님. Python unchanged suite 154/154 actual current binary, mypy 2.4.0, wheel/clean venv install, Python 3.12.16; FakeServer와 runtime checks 분리, Python 3.9 source compatibility는 3.9 runtime 실행 아님. CLI build cached Rust 1.98.1 (pinned hosted 1.101 미검증). 관련 기록: `evidence/execution-checkpoint-2026-12-28.md`, stage blob `7d561a91b6b50f83039b987bdb5a88b1ed1df6c3`. 새 product source 변경 이후 이 binary는 stale.

## RC-01: FINAL 보강 대응 (기존 126표에 추가하는 증거 탐색 지도)

Old matrix `feature-matrix.md` 126 unique IDs fully mapped; historical 37개 DONE scope correction과 기존 grade 4/5/6/7은 자동 합격 금지. 기존 대응표 blob `98dcbe57081e9ffc83f25d6709d15ad440a4ccd6`; 신규 direct mapping 없는 10개 CLEAN-01/04, ARCH-02, LANG-04, DEFAULT-04, AUTH-02, FLOW-04, INT-01/05, DX-02는 신규/횡단 요구로 표시. Historical FINAL ledger blob `f99a6d074a5d84ca551cce6649282c9bd065652d`.

| FINAL | 신규 수용 근거 탐색 목적 | 남은 독립 검증 |
| --- | --- | --- |
| 01 | LANG-01, SDK-03, DX-02 | legacy/canonical 같은 source fingerprint, public contract decision |
| 02 | LANG-02/03, DATA-01, SDK-01/02 | storage/wire/SDK scalar and roundtrip, no new drift |
| 03 | ARCH-01~05, CLEAN-03 | actual default production dependency graph, native experimental isolation |
| 04 | OPS-01, DX-01/03 | exact current preflight/runtime and declared support comparison |
| 05 | SEC-01~04, AUTH-01/05, BIZ-04 | existing approved authorization contracts intact, current release evidence only |
| 06 | JOB-01, OPS-03 | current bounded shutdown / durable resume |
| 07 | DEFAULT-02, JOB-01/04, RT-03, EXT-02 | current runtime resource limits, backpressure |
| 08 | OPS-02/04, SDK-04, FLOW-04 | exact migration/current upgrade/rollback and mixed client contract |
| 09 | BIZ-01~04, FLOW-01~03, INT-02 | actual current generic combined runtime, partial coverage only |
| 10 | SDK-01~03 | current CLI Python 154/154, TS install/real-server cross-language limits remain |
| 11 | DATA-01~06, ARCH-05, OPS-05/06 | current PG/MySQL live differential and formal adapter limits |
| 12 | AI-01~04, DX-01~04 | offline catalog/check useful, current independent model-led implementation unmet |
| 13 | EXT-01~04, JOB-01 | stable ABI/runtime/worker evidence current supported platforms |
| 14 | OPS-04/05, RC-04 | actual artifacts checksums/clean install/upgrade; first-release publication excluded |
| 15 | JOB-01/04, OPS-03, RC-03 | exact candidate comparable long soak, latency/throughput/RSS/FD recovery |
| 16 | PHI-02/03, BENCH-01~05, AI-04 | historic app gateways not native; new ten-domain fixed comparison, holdout and two-model repeats |
| 17 | PHI-01/03, RC-01 | old matrix classifications not current support approval; each new P0 assertion mapped |
| 18 | RC-02/03/04/05 | historical SHA 7262182b RC 52109405033 & PG long soak 52109438384 green; new exact candidate required, owner release separate |

18/18 FINAL ledger entries are routed here; this maps purpose only, not exact per-assertion acceptance. The prior 126 mapping and new FINAL map preserve evidence and unknowns. Missing: each new ID's exact product executable assertion/result, two-reviewer classification, remaining legacy app gate equivalence, current full hosted RC (old required workflows still reference removed porting), 190-minute soak, exact current independent benchmark and release decision. Candidate run 52199483062 @adc4b691 only 3/6 passed; corrected imports and local evidence don't substitute. Main tool-only benchmark PR #40 23/23 accounting tests, actual comparison absent. No status changed: PHI-01/02 BASELINE_REVIEW; PHI-03/RC-01 IN_PROGRESS. RELEASE_BLOCKED remains.

