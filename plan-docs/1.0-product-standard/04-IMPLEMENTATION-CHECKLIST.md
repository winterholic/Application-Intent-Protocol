# 04 — AIP 1.0 고도화 실행 체크리스트

기준선: bab925771de8d0088ebbcdbfa86faaeadef09972 (문서화 시작), RC 7262182b. 신규 정본에는 103개 초기 수용 단위(P0 73, P1 27, P2 3)를 등록한다. 숫자를 목표로 채운 것이 아니라 [기능 표준](03-CAPABILITY-STANDARD.md)의 범위별 수용 결과를 추적하기 위한 초기 분해다. 모두 BASELINE_REVIEW로 시작한다. 이는 미구현 103개라는 뜻이 아니다. 실제 현행 코드와 증거를 대조한 후 충족된 항목은 재사용하고 부족한 부분만 구현한다.

## 완료 규칙과 상태

BASELINE_REVIEW → TODO / IN_PROGRESS / IMPLEMENTED_UNVERIFIED / VERIFIED_PENDING_REVIEW → DONE. 별도 BLOCKED_DECISION, BLOCKED_ENV, STALE, DEFERRED_APPROVED를 사용한다. DONE은 개별 수용 조건 충족, 실제 제품 실행 증거, 독립 검토, 현재 SHA와 지원 문서 일치가 필요하다. DEFERRED_APPROVED는 승인 근거·사용자 비용·개선 계획을 기록하고 구현/검증 완료율에 포함하지 않는다. P0 미달은 출시 차단이다. 새 문법·권한·ABI·공개 계약·운영 변경의 승인이 필요하면 해당 결정만 분리하고 독립 작업을 계속한다.

공통 수용 조건: 일반/변형/특수 요구 중 해당 UX 단계 확인, 기본값과 부분 변경, 다른 기능과 조합, 기존 엔진/정본 재사용, 공개 문서 사용 가능, 보안·정합성·성능 및 기존 회귀 유지. 각 항목의 아래 조건에 추가 적용한다. 특정 앱 포팅 또는 확장/외부 앱을 통해 가능하다는 이유만으로 DONE 금지.

## 실행 묶음 및 의존성

| 묶음 | 항목 그룹 | 선행 및 병렬화 |
| --- | --- | --- |
| A 정제 및 정렬 | PHI, CLEAN, ARCH, RC-01 | 즉시; 독립 fixture·문서 조사와 graph 분석 병렬, 공유 파일 소유자 지정 |
| B 공통 의미 및 기반 | LANG, DEFAULT, SEC, SDK | A의 관련 경계 확정 후 수직 구현; 기존 계약 검토는 병행 |
| C 기본 백엔드 표현력 | AUTH, HTTP, DATA, BIZ | B의 해당 의미·정책·실행 경계 사용, 독립 기능 병렬 |
| D 지속 실행 및 연동 | FLOW, JOB, INT, FILE, CACHE, RT, EXT | C/B의 관련 계약 재사용; 기능 간 조합 포함 |
| E 사용 경험 및 운영 | AI, DX, OPS | B~D 진행 중 지속 병행, 최종 실제 제품에서 재검증 |
| F 독립 비교 | BENCH | 키트는 A부터 독립 작성; baseline 측정 후 구현→holdout 반복 |
| G 통합·출시 | RC | 변경 확정 및 관련 수용 조건 충족 후 fixed SHA |

A 완료까지 모든 독립 검증이나 설계를 중단하라는 뜻은 아니다. feature별로 compiler/facts/runtime/SDK/doc/test를 수직으로 처리한다. 단계가 아닌 의존성과 공유 파일 충돌을 기준으로 병렬화한다. 기존 수동 CI, 소규모 내부 commit, 지속 main 반영, force-push 금지 원칙 유지.

## 작업 목록

### PHI — 제품 철학 및 목표

기존 근거 탐색 키: 기존 10월 원문, FINAL-17. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| PHI-01 | P0 | 정본 원칙 정렬 | 기존 설계 결정과 새 비전의 충돌 지도 작성; 원칙·제안·미결정 구분 | 전 영역 설계 결정 샘플 독립 감사 | DONE |
| PHI-02 | P0 | UX 단계별 기준 | 대표 일반/변형/특수 요구를 UX0~5로 분류하고 외부 인프라와 외부 앱을 구분 | 동일 사례 두 검토자의 분류 대조 | DONE |
| PHI-03 | P0 | 목표 이탈 통제 | 이전 DONE·지원 제외 중 창시자 철학과 충돌하는 항목 재개 또는 근거 있는 예외 | 126 항목 및 FINAL 장부 crosswalk, 누락 0 | DONE |

### CLEAN — 저장소 정제

기존 근거 탐색 키: APP, G, FINAL-03/16. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| CLEAN-01 | P0 | 전수 inventory | 개인·특정 앱 코드, 파생 fixture, overlay, 도구, 문서, CI와 의존 경로 식별 | 최신 tree 및 내용 검사, 범위 목록 | IN_PROGRESS |
| CLEAN-02 | P0 | 독립 fixture 대체 | 기존 보안·동시성·업무 패턴을 독립 설계 fixture로 치환; 이름 변경 복제 금지 | 이전/신규 assertion 매핑 및 부정 대조 | IN_PROGRESS |
| CLEAN-03 | P0 | 포팅 의존 제거 | 제품·패키지·CI에서 특정 앱 필요성 제거; 미해결 참조 없음 | clean checkout 실제 빌드·테스트 | IN_PROGRESS |
| CLEAN-04 | P0 | 문서·라이선스 정리 | 개인 정보나 내부 식별자를 노출하지 않고 검사; 사용자 문서 제품 중심 | 잔존 참조 검사 및 라이선스 검토; 이력은 변경하지 않음 | BASELINE_REVIEW |

### ARCH — 제품 아키텍처

기존 근거 탐색 키: FINAL-03, CORE, RUN. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| ARCH-01 | P0 | 실제 제품 그래프 | Rust/SDK 빌드·feature/import closure, spike/PoC/제품 책임 지도 | cargo tree 등 실제 그래프, 빌드 경계 | IN_PROGRESS |
| ARCH-02 | P0 | Spike 정식 모듈화 | 제품 의존 7개 조사; 책임 중복·임시 구현·불필요 결합 해결 | 정제 전후 의존 그래프 및 회귀 | IN_PROGRESS |
| ARCH-03 | P0 | 공통 실행 관문 | authn/authz, type, budget, lifecycle, errors 공유; transport별 의미 분기 최소화 | 해당 경로 동등성, 부정 회귀 | IN_PROGRESS |
| ARCH-04 | P0 | PoC 분리 | 실험용 엔진이 정식 실행에 불필요하게 링크되지 않게 정리; CLI 혼동 방지 | release closure/CLI 검사, 호환 결정 | BASELINE_REVIEW |
| ARCH-05 | P0 | 어댑터 책임 | DB/provider/transport의 경계와 공통 계약 확립; 불필요한 중복 제거 | 독립 adapter 변경이 타 기능에 영향 없는 시험 | IN_PROGRESS |

### LANG — 문법·정본 의미

기존 근거 탐색 키: FINAL-01/02, DATA-16. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| LANG-01 | P0 | 작성 표면 의미 동등성 | 다섯 형식의 유효·거부 의미 및 canonical facts/contract 일치 | 언어 간 golden 및 differential | IN_PROGRESS |
| LANG-02 | P0 | 타입·오류 정본 | 서버/SDK/worker의 타입과 오류를 공통 정의에서 파생 | roundtrip/negative/golden | BASELINE_REVIEW |
| LANG-03 | P0 | 선언 조합 의미 | 참조·순서·타입·권한·예산의 정적 의미, 실패 의미 통일 | 정상/무효/경계 실행 | IN_PROGRESS |
| LANG-04 | P1 | 문법 복잡도 감사 | 동일 의도를 표현하는 중복 문법과 임시 특례 제거 또는 호환 근거 | 대표 요구별 최소 표현 비교 | IN_PROGRESS |

### DEFAULT — 기본값·부분 변경·재사용

기존 근거 탐색 키: FINAL-04, EXEC-06. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| DEFAULT-01 | P0 | 공통 해석 모델 | 생략/명시/null, 병합/교체/상속, 보안 하한을 명시 | 기본/부분 변경/충돌/알 수 없는 키 시험 | IN_PROGRESS |
| DEFAULT-02 | P0 | 정책 재사용 | 동일 정책을 리소스·동작 간 참조, 불필요한 복제 방지 | 두 도메인 및 다경로 조합 시험 | IN_PROGRESS |
| DEFAULT-03 | P0 | 최종 설정 가시성 | default와 override의 최종 의미/출처 조회, 비밀 redaction | CLI machine output 및 docs parity | IN_PROGRESS |
| DEFAULT-04 | P0 | 기본값 변경 호환 | 기본값의 버전·변경 영향·보안 정책을 검증 | 구·신 설정 동작 차이 및 거부 시험 | IN_PROGRESS |

### DATA — 데이터·영속성

기존 근거 탐색 키: DATA-01~24, FINAL-02/11. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| DATA-01 | P0 | 저장·wire 타입 일치 | 저장 Int64/Float/배열/객체의 필요 범위와 의미 확정; 안전한 직렬화, 검증 | 실DB/HTTP/TS/Python 경계 roundtrip | BASELINE_REVIEW |
| DATA-02 | P0 | 관계 및 복합 조회 | 다단계 관계, 조건·정렬·페이지 조합의 일반 사례; 정책 가시성 유지 | SQL oracle 및 숨은 데이터 부정 대조 | IN_PROGRESS |
| DATA-03 | P0 | 계산과 집계 | 조건부 집계, 계산 필드 및 그룹화의 대표 실제 요구 충족 | 값·null·overflow·권한·DB oracle | IN_PROGRESS |
| DATA-04 | P0 | 내부 전용 create | 공개 create 없이 허용된 업무/extension에서 생성, 공개 경로 거부 | 각 applicable ingress/SDK/job/worker 경로 검증 | BASELINE_REVIEW |
| DATA-05 | P0 | 참조 사용 정책 | 참조 가능성·읽기 가시성의 의미를 분리하거나 안전한 대안 확정 | 권한 변화, 비가시 대상, 다중 tenant 시험 | BASELINE_REVIEW |
| DATA-06 | P0 | 복합 원자 쓰기 | bundle/compose/upsert의 typed 결과·잠금·멱등·실패 계약 | 동시성·rollback·실DB | IN_PROGRESS |
| DATA-07 | P1 | 시간 및 검색 | 업무 timezone, 기간, 검색 언어·랭킹 등 선언 요구 | DST/경계·검색 oracle | BASELINE_REVIEW |
| DATA-08 | P1 | bulk 처리 선택 | 원자와 부분 성공의 명시적 계약, 제한·오류·회복 | 실DB 혼합 성공·실패·재시도 | BASELINE_REVIEW |

### AUTH — 인증·사용자 관리

기존 근거 탐색 키: SEC-06/08/13, HTTP-06, FINAL-16. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| AUTH-01 | P0 | 공통 principal 계약 | JWT/session/API key/IdP의 검증 결과가 동일 업무 주체와 수명·인가에 연결 | 실제 서버 정상/만료/폐기/역할 변경 | IN_PROGRESS |
| AUTH-02 | P0 | 세션 기본 및 변형 | 최소 선언으로 선택; 만료·sliding·저장소·폐기 등 부분 변경; 안전 기본값 | 실제 브라우저/SDK·동시성·보안 정책 회귀 | IN_PROGRESS |
| AUTH-03 | P0 | 토큰·계정 수명 | 가입·로그인·로그아웃·refresh·검증·복구를 공통 처리, 정책만 변경 | 실제 인증 흐름/수명/오류 및 기존 JWT 회귀 | IN_PROGRESS |
| AUTH-04 | P0 | 기계 인증 | API key scope·만료·회전·폐기 또는 공통 provider 계약 | 실제 machine principal 정책 검증 | IN_PROGRESS |
| AUTH-05 | P0 | 외부 IdP 및 복합 인증 | 명시적 선택/경로 정책·principal mapping; 앱별 인증 서버 불필요 | 통제된 실제 IdP 및 경로별 인가 동등성 | IN_PROGRESS |

### SEC — 공통 안전성

기존 근거 탐색 키: SEC-01~15, FINAL-05/06. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| SEC-01 | P0 | 권한·역할 재사용 | row/field/operation·RBAC/ABAC 공통 조건 및 fail closed | 전체 applicable 경로의 허용/거부 | IN_PROGRESS |
| SEC-02 | P0 | tenant 및 주체 수명 | tenant 격리, revoke/위임, 정책 변경 시 모든 surface 일관성 | 실DB 및 다경로 격리 회귀 | IN_PROGRESS |
| SEC-03 | P0 | 감사·budget·rate limit | 선언형 제한 및 운영 trace, 보안상 민감정보 최소화 | 한도·동시성·감사 로그 검사 | IN_PROGRESS |
| SEC-04 | P1 | privacy·secret·crypto | 암호화/비밀/데이터 수명 기존 기능의 지원 범위와 provider 경계 확장 | 실제 provider 또는 제한 명시, 데이터 수명 회귀 | IN_PROGRESS |

### HTTP — HTTP 및 통신

기존 근거 탐색 키: HTTP-01~08/12, FINAL-16. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| HTTP-01 | P0 | REST ingress | method/path와 기존 operation 연결; 별도 앱 업무 코드 없이 처리 | native wire/REST 의미 동등성 | IN_PROGRESS |
| HTTP-02 | P0 | typed mapping·response | path/query/body/result/status/header 및 표준 오류의 선언 변경 | 실제 HTTP 정상/거부/경계 | IN_PROGRESS |
| HTTP-03 | P0 | 공통 요청 정책 | CORS/rate limit/trace/검증 및 필요한 제한 hook 재사용 | 교차 route의 정책 차이·우회 없음 | IN_PROGRESS |
| HTTP-04 | P0 | webhook 응답 모델 | 기존 async 유지, 필요한 sync 응답·실패·중복 정책 선택 | 실제 HTTP 및 durable 경계 | BASELINE_REVIEW |
| HTTP-05 | P0 | multipart/binary | 파일 입력·메타데이터·제한을 typed contract에 연결 | 실제 streaming/크기/거부 시험 | IN_PROGRESS |
| HTTP-06 | P0 | OpenAPI | REST 선언에서 schema 생성하고 실제 wire와 일치 | 계약 검증 및 독립 client 소비 | IN_PROGRESS |
| HTTP-07 | P2 | 특수 프로토콜 경계 | gRPC 등 별도 요구를 adapter로 수용 가능한 구조 검토 | 설계 및 대표 feasibility, 미지원 명시 | BASELINE_REVIEW |

### BIZ — 비즈니스 선언

기존 근거 탐색 키: EXEC-04~10, DATA-20. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| BIZ-01 | P0 | 조건·분기 | 기존 동작을 typed 조건과 중간 결과로 재사용; 일반 분기에 extension 강제하지 않음 | 두 도메인 및 오류/권한·정적 거부 | IN_PROGRESS |
| BIZ-02 | P0 | bounded 반복 | 목록·일괄 처리에 실행 상한 및 실패 의미 | 경계/부분 실패/동시성 검증 | IN_PROGRESS |
| BIZ-03 | P0 | 재사용 업무 규칙 | 읽기·쓰기·job에서 하나의 규칙과 typed 업무 오류 | 규칙 변경 1곳 및 다경로 회귀 | IN_PROGRESS |
| BIZ-04 | P0 | transaction 경계 | 일반 원자 조합·격리·충돌·재시도 의미 통일; 특수 제어의 필요성 재평가 | 실DB 복합 업무 및 rollback | IN_PROGRESS |

### FLOW — 업무 워크플로

기존 근거 탐색 키: JOB-02~07, FINAL-09/16. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| FLOW-01 | P0 | 선언형 지속 조합 | 기존 graph·wait·signal을 업무 동작·조건과 결합 | 재시작 후 지속 실행/실패 | IN_PROGRESS |
| FLOW-02 | P0 | 보상·Saga | 재사용 가능한 실패·보상 계약; 외부 효과의 불확실성 보존 | 중단·중복·부분 완료·대사 | IN_PROGRESS |
| FLOW-03 | P1 | 승인 패턴 | quorum·반려·기한·재할당을 재사용 가능한 조합으로 표현 | 담당 변경·동시 승인·재시작 | BASELINE_REVIEW |
| FLOW-04 | P1 | 업무 변경 | 진행 중 workflow 정의 변경의 호환·버전·운영 처리 | 구/신 실행 및 migration 시나리오 | BASELINE_REVIEW |

### JOB — 비동기 실행

기존 근거 탐색 키: JOB-01~12, FINAL-06/07/15. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| JOB-01 | P0 | Job 수명 및 공정성 | queue/priority/lease/cancel/budget/recovery 통합 | 부하·재시작·취소·동시 실행 | IN_PROGRESS |
| JOB-02 | P0 | 재시도·DLQ | 조건·backoff·횟수·오류 분류 및 대사; 기존 UNKNOWN 보장 유지 | 실패/재시도·중복·미확정 효과 | IN_PROGRESS |
| JOB-03 | P1 | Scheduler | cron/timezone/misfire/동시 실행 정책 및 시간 기반 전이 | DST·다중 인스턴스·재시작 | IN_PROGRESS |
| JOB-04 | P1 | 장기 운영 비용 | retention/cleanup/index·queue depth·메모리/FD 안정성 | 대량 데이터 및 soak | BASELINE_REVIEW |

### CACHE — 캐싱

기존 근거 탐색 키: DATA-22, SDK cache. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| CACHE-01 | P1 | 안전한 cache 계약 | 서버 캐시 기존 제외 재검토; scope·TTL·정책·비공개 기본값 명시 | 설계 결정 및 사용자/tenant/공개 범위 대조 | BASELINE_REVIEW |
| CACHE-02 | P1 | 선언형 cache·무효화 | 선택된 provider와 commit·권한 변화·버전 무효화 | 실제 cache+DB/HTTP/SDK 동등성 | BASELINE_REVIEW |
| CACHE-03 | P1 | 장애·운영 | cache 장애·동시 갱신·상한·관측 및 fallback 의미 | 부하·실패·변경 시험 | BASELINE_REVIEW |

### RT — 실시간

기존 근거 탐색 키: RT-01~14, FINAL-05. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| RT-01 | P1 | 구독 및 채널 정책 | room/group/tenant/멤버십 및 데이터 가시성 재사용 | 실제 다주체 SSE/WS, 권한 변화 | IN_PROGRESS |
| RT-02 | P1 | 재연결·전달 | resume/cursor/중복/순서/종료의 명시 계약 | 재시작·단절·재연결 | BASELINE_REVIEW |
| RT-03 | P1 | backpressure·stream | 느린 소비자·budget·취소·오류 처리 | 실제 다클라이언트 시험 | IN_PROGRESS |
| RT-04 | P1 | 이벤트와 업무 조합 | 전이·job·파일·구독이 같은 계약·권한 정책 이용 | 복합 서비스 E2E | BASELINE_REVIEW |

### FILE — 파일 및 객체

기존 근거 탐색 키: RT/HTTP-03, object-storage. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| FILE-01 | P0 | 파일 계약 | 업로드/다운로드·metadata·크기·권한·lifecycle | 실제 저장소 및 HTTP/SDK | IN_PROGRESS |
| FILE-02 | P0 | 저장소 선택 | local/object provider 경계, 동일 업무 계약 유지 | provider 선택/오류·권한 대조 | IN_PROGRESS |
| FILE-03 | P1 | 운영 수명 | scan·quota·cleanup·부분 실패의 정책 및 복구 | 실제 provider 또는 명시한 환경 한계 | IN_PROGRESS |

### INT — 외부 연동

기존 근거 탐색 키: HTTP-09~12, JOB-07, RT-12. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| INT-01 | P0 | 공통 capability/provider | 비밀 참조·typed input/output·timeout·error·budget 분리 | 서로 다른 adapter 및 교체 시 계약 유지 | BASELINE_REVIEW |
| INT-02 | P0 | HTTP 및 effect | 재시도·멱등·UNKNOWN 대사·취소의 공통 모델 | 실제 통제 provider 및 장애 회복 | BASELINE_REVIEW |
| INT-03 | P1 | 알림·결제 | 공통 SMTP/알림 및 결제 수명 계약，실제 provider 근거 | mock과 실환경 분리, 실패 및 중복 시험 | BASELINE_REVIEW |
| INT-04 | P1 | broker·model·secret | 메시지/AI/비밀 provider 연결과 제한·비용·실패 의미 | 대표 실provider, 문서·설치 | BASELINE_REVIEW |
| INT-05 | P2 | 추가 공급자 | 새 공급자를 core 수정 최소화로 추가하는 경계 | adapter conformance 및 비용 평가 | BASELINE_REVIEW |

### EXT — 관리형 확장

기존 근거 탐색 키: EXEC-01~12, FINAL-13. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| EXT-01 | P0 | 안정 ABI·typed ctx | JS/TS/Python 확장 계약·허용 capability·로그·오류 일관성 | 실제 worker/HTTP/SDK 및 negative | IN_PROGRESS |
| EXT-02 | P0 | 격리 및 수명 | 취소·deadline·자원·데이터 경계 및 실패 시 회수 | 지원 플랫폼 실제 worker 시험 | BASELINE_REVIEW |
| EXT-03 | P1 | 확장 성능 | 호출당 startup 비용 분석; pool 등 대안은 격리 동등성 전제 | latency/메모리/취소·교차 호출 회귀 | BASELINE_REVIEW |
| EXT-04 | P1 | 모듈 의존 및 배포 | 패키지 설치·재사용·ABI 업그레이드·지속 job 호환 | clean install 및 구/신 모듈 시험 | IN_PROGRESS |

### SDK — SDK·계약

기존 근거 탐색 키: FINAL-01/02/10, SDK. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| SDK-01 | P0 | 생성 타입 수정 | Time/Url never 등 알려진 서버/TS/Python 불일치 해소 | 실제 설치 SDK roundtrip·negative typecheck | IN_PROGRESS |
| SDK-02 | P0 | 언어 간 의미 동등 | read/write/job/file/event/stream의 적용 범위와 오류·재시도 일치 | 실서버 TS/Python 대조 | IN_PROGRESS |
| SDK-03 | P0 | 기존 계약과 지문 | canonical/legacy fingerprint 호환 및 의미 변화 분석 | golden, replay, upgrade 검증 | IN_PROGRESS |
| SDK-04 | P1 | 구/신 client 공존 | 계약 버전 정책과 점진적 배포의 안전한 대안 확정 | 두 버전 실제 호출·권한/변경 시험 | IN_PROGRESS |

### AI — AI-native 경험

기존 근거 탐색 키: DX-01~08, FINAL-12/16. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| AI-01 | P0 | 기능 탐색 | 지원/선택/실험 여부·문법·기본값·필요 인프라의 기계 판독 탐색 | 새 agent가 없는 문법을 발명하지 않고 사용 | IN_PROGRESS |
| AI-02 | P0 | 진단 및 수정 | parse/semantic/preflight/runtime 오류의 원인·수정 안내 | 대표 잘못된 선언과 독립 agent 수정 | IN_PROGRESS |
| AI-03 | P1 | 의미 diff·실행 계획 | 변경 영향·최종 권한·비용·호환의 조회 가능성 | 변경 시나리오 및 redaction | IN_PROGRESS |
| AI-04 | P0 | 독립 AI 구현 일관성 | 서로 다른 모델 계열 및 세션에서 같은 요구의 의미 수렴 | 고정 조건 반복·raw evidence | BASELINE_REVIEW |

### DX — 개발자 경험

기존 근거 탐색 키: FINAL-04/10/14, DX. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| DX-01 | P0 | 최초 설치·실행 | 빈 환경에서 공식 문서로 제품 시작·인증·SDK 호출 | 독립 소비자 clean install | IN_PROGRESS |
| DX-02 | P1 | 개발 테스트 | 시드·격리·시간 제어·reset의 개발 전용 계약 | 운영 접근 거부 및 재현 시험 | IN_PROGRESS |
| DX-03 | P0 | 문서 정본 | 지원/문법/SDK/CLI·예제가 actual behavior와 일치 | 문서 snippet·schema·catalog 대조 | IN_PROGRESS |
| DX-04 | P1 | 작은 사용 예 | 기본→변형→조합→확장을 일관된 범용 예제로 설명 | 독립 사용자 최초 구현 및 변경 | IN_PROGRESS |

### OPS — 운영 및 이행

기존 근거 탐색 키: OPS, FINAL-08/14/15/18. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| OPS-01 | P0 | 배포 및 preflight | 환경·기능·adapter·지원 표·실행 구성 일치 | clean deploy 및 거부 조건 | BASELINE_REVIEW |
| OPS-02 | P1 | migration 데이터 안전 | 범위 축소·기존 행 검사, backfill·대형 변경·복원 정책 | 실DB interruption/rollback/데이터 대조 | IN_PROGRESS |
| OPS-03 | P1 | 운영 관측 | 건강·ready·trace·audit·queue·budget·로그와 비밀 경계 | 실제 장애 진단 및 복구 | IN_PROGRESS |
| OPS-04 | P0 | 패키징·업그레이드 | 지원 target의 source/CLI/SDK archive·checksum·provenance/설치 | 비게시 artifact, clean install/upgrade/rollback | IN_PROGRESS |
| OPS-05 | P1 | 운영 환경 재현 | 독립 Linux 배포·TLS·지원 macOS sandbox 및 최신 MySQL 실험 범위 검증 | 외부 환경 및 fixed SHA 실행 | BASELINE_REVIEW |
| OPS-06 | P2 | 추가 DB·플랫폼 | MySQL 확대/Windows 등 요구에 따른 지원 결정 | 별도 호환·격리 검증 | BASELINE_REVIEW |

### BENCH — 비교 검증

기존 근거 탐색 키: FINAL-16/17. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| BENCH-01 | P0 | 독립 도메인 키트 | 10개 대표 도메인 요구/변경/hidden tests, 참조 구현·변이 검증 | 키트 자체 오류 검사·분모 고정 | IN_PROGRESS |
| BENCH-02 | P0 | native/integration 실험 | AIP 고유 wire와 외부 계약 필요 사례 분리 | 공식 설치 제품으로 실제 수용 시험 | IN_PROGRESS |
| BENCH-03 | P0 | 기존 프레임워크 대조 | 공정한 Spring/FastAPI/NestJS 표본 및 baseline 확정 | 동일 요구/환경/품질·토큰/시간/코드 원자료 | BASELINE_REVIEW |
| BENCH-04 | P0 | 공수·표현력 분석 | 전체 직접 코드·gateway·확장·변경량, UX 등급 및 실패 분류 | 표본/중앙값/분산·독립 재검토 | IN_PROGRESS |
| BENCH-05 | P0 | holdout 및 재검증 | 공통 우회를 프레임워크로 흡수 후 새로운 holdout 검증 | 기존 regression + 미노출 요구 결과 | IN_PROGRESS |

### RC — 출시 통합

기존 근거 탐색 키: FINAL-18, RELEASE-GATE. 개별 ID의 정확한 crosswalk는 RC-01에서 기록한다.

| ID | 우선 | 작업 | 구체적 수용 조건 | 검증 | 상태 |
| --- | --- | --- | --- | --- | --- |
| RC-01 | P0 | 근거 crosswalk 및 상태 | 126개/FINAL-18 기존 증거와 신규 ID 매핑, 누락/중복/미검증 식별 | 독립 감사 및 상태 보고 | IN_PROGRESS |
| RC-02 | P0 | 고정 SHA 전체 RC | 필수 workflow·full regression·허용 skip 근거; 테스트 의미 유지 | Actions 원본 및 후보 diff | BASELINE_REVIEW |
| RC-03 | P0 | 성능·장시간 장애 회복 | 이전 PG soak 수준 및 새 기능의 부하·장애·데이터 보장 | 고정 조건 비교·실제 run | BASELINE_REVIEW |
| RC-04 | P0 | 지원·배포·독립 소비자 | 설치 artifact, 지원표, 실제 실행·업그레이드 일치 | clean environment, 독립 audit | BASELINE_REVIEW |
| RC-05 | P0 | 최종 gate 및 승인 | 미해결 위험/결정/예외·공개 범위·패키지 이름과 출시 승인 분리 | G1~G9 증거; 승인 전 RELEASE_BLOCKED | BASELINE_REVIEW |

## 초기 수용 의존성 지도 (2026-12-28)

아래는 103개 현행 ID를 변경하지 않고 작성한 **초기 의미·수용 의존성 후보**다. 선행 ID의 관련 계약 및 증거가 필요한 시점을 표시하며, 작업 시작을 직렬화하거나 모든 선행 항목이 DONE일 때까지 독립 구현·설계·검증을 금지하지 않는다. RC-01에서 최신 소스와 기존 증거에 대조해 확정한다. 선행 조건의 추가·변경은 이유를 기록하고 순환 및 P0→P1/P2 강제 의존 여부를 검사한다. 최종 RC-05에는 아래 그래프뿐 아니라 **모든 활성 P0의 실제 수용**이 별도로 필요하다.

~~~text
PHI-01:
PHI-02: PHI-01
PHI-03: PHI-01 PHI-02 RC-01
CLEAN-01:
CLEAN-02: CLEAN-01
CLEAN-03: CLEAN-02
CLEAN-04: CLEAN-03
ARCH-01:
ARCH-02: ARCH-01
ARCH-03: ARCH-01
ARCH-04: ARCH-01 ARCH-02
ARCH-05: ARCH-01 ARCH-03
LANG-01: ARCH-01
LANG-02: LANG-01
LANG-03: LANG-01 ARCH-03
LANG-04: LANG-01 LANG-03
DEFAULT-01: LANG-01
DEFAULT-02: DEFAULT-01
DEFAULT-03: DEFAULT-01
DEFAULT-04: DEFAULT-01 LANG-01
DATA-01: LANG-02
DATA-02: DATA-01 ARCH-03
DATA-03: DATA-01 LANG-03
DATA-04: ARCH-03 LANG-02
DATA-05: ARCH-03 SEC-01
DATA-06: DATA-04 LANG-03 BIZ-04
DATA-07: DATA-02 DATA-03
DATA-08: DATA-06
AUTH-01: ARCH-03 DEFAULT-01
AUTH-02: AUTH-01 DEFAULT-02
AUTH-03: AUTH-01 DEFAULT-02
AUTH-04: AUTH-01
AUTH-05: AUTH-01 AUTH-02 AUTH-03 AUTH-04
SEC-01: ARCH-03 AUTH-01
SEC-02: SEC-01
SEC-03: SEC-01 DEFAULT-01
SEC-04: SEC-01 SEC-03
HTTP-01: ARCH-03 LANG-02 AUTH-01
HTTP-02: HTTP-01
HTTP-03: HTTP-01 SEC-03
HTTP-04: HTTP-02 INT-02
HTTP-05: HTTP-01 FILE-01
HTTP-06: HTTP-01 HTTP-02
HTTP-07: HTTP-01 ARCH-05
BIZ-01: LANG-03 ARCH-03
BIZ-02: BIZ-01
BIZ-03: BIZ-01 SEC-01
BIZ-04: ARCH-03 BIZ-01
FLOW-01: BIZ-01 BIZ-02 JOB-01
FLOW-02: FLOW-01 INT-02 JOB-02
FLOW-03: FLOW-01 SEC-01
FLOW-04: FLOW-01 FLOW-02
JOB-01: ARCH-03
JOB-02: JOB-01 DEFAULT-02
JOB-03: JOB-01 JOB-02
JOB-04: JOB-01 JOB-02
CACHE-01: DEFAULT-01 SEC-01 DATA-02
CACHE-02: CACHE-01 DEFAULT-02
CACHE-03: CACHE-02 ARCH-05
RT-01: SEC-02 ARCH-03
RT-02: RT-01
RT-03: RT-01 RT-02
RT-04: RT-01 FLOW-01
FILE-01: ARCH-03 DEFAULT-02 SEC-01
FILE-02: FILE-01 ARCH-05
FILE-03: FILE-01 FILE-02
INT-01: ARCH-05 DEFAULT-01
INT-02: INT-01 JOB-01
INT-03: INT-02 FLOW-02
INT-04: INT-01
INT-05: INT-01
EXT-01: LANG-02 ARCH-03
EXT-02: EXT-01
EXT-03: EXT-02
EXT-04: EXT-01
SDK-01: LANG-02 DATA-01
SDK-02: SDK-01 LANG-01
SDK-03: SDK-01 LANG-01
SDK-04: SDK-03 EXT-01
AI-01: LANG-01 DEFAULT-03
AI-02: LANG-02 AI-01
AI-03: AI-01 DEFAULT-03
AI-04: AI-01 AI-02 BENCH-02
DX-01: SDK-01
DX-02: ARCH-03
DX-03: AI-01 DX-01
DX-04: DX-03
OPS-01: ARCH-01
OPS-02: DATA-01 SDK-03
OPS-03: SEC-03 JOB-01
OPS-04: SDK-02 OPS-01 ARCH-04
OPS-05: OPS-01 OPS-04
OPS-06: ARCH-05
BENCH-01: PHI-02
BENCH-02: BENCH-01
BENCH-03: BENCH-01
BENCH-04: BENCH-02 BENCH-03
BENCH-05: BENCH-04
RC-01:
RC-02: CLEAN-03 ARCH-02 ARCH-04 SEC-02 SDK-03
RC-03: RC-02
RC-04: OPS-04 CLEAN-04 RC-02
RC-05: RC-01 RC-02 RC-03 RC-04 BENCH-05 AI-04
~~~

### 첫 실행에서 남겨야 할 기준선

- RC-01: 이전 126개 ID와 FINAL-01~18의 증거를 신규 ID에 연결한다. 1:N/N:1, 미대응, 기존 제외, 우회, 실행되지 않은 검증을 허용하되 명시한다. 이전 ID 전부가 대응 또는 근거 있는 미대응 사유를 가져야 한다. 신규 ID 전부가 현재 제품 경로 및 증거 또는 실제 누락의 기록을 가져야 한다.
- CLEAN-01 / ARCH-01: 실제 HEAD, tree, product build/SDK/package closure를 스냅샷으로 남긴다. 기존 정제 작업을 찾아 충돌 없이 재사용한다. 신규 fixture의 수용 assertion은 원본 개인 프로젝트 구현 없이 독립 설계한다.
- PHI-02: 일반/변형/특수 요구의 표본과 UX 수준을 사전에 정의한다. 일반 요구를 특수 요구로 재분류해 선언형 충족률을 올리지 않는다.
- 각 수용 항목의 증거는 해당 기능의 안전한 기본값, 최소 부분 변경, 조합, 특수 확장 중 적용 가능한 층위를 별도 판정한다. 해당 없음은 이유를 기록한다. 외부 인프라와 앱별 외부 구현을 혼동하지 않는다.
- P1/P2는 신규 개선의 출시 우선순위다. 기존에 제공되는 기능의 보안·정합성·호환·회귀 검증을 P1/P2로 낮추거나 제거하는 근거가 아니다.

### 항목별 완료 보고

현재 실제 사용자가 작성해야 할 선언·설정·확장·외부 코드(전/후), 변경한 한 정책 외 나머지 의미의 유지 여부, 조합 가능성, 적용 경로별 권한·실패 의미, 검증 환경 및 SHA, 독립 검토의 결과를 남긴다. 예외는 미충족 부분·사용자 공수·안전한 대안·책임자·다음 조치를 적는다. 구현자 스스로 수용 조건을 축소할 수 없다.

## 초기 감사 증거 (2026-12-28)

- [CLEAN-01/CLEAN-02/ARCH-01 초기 inventory](evidence/CLEAN-01-baseline.md)
- [RC-01/PHI-03 기존 126개 → 신규 ID 대응표](evidence/RC-01-crosswalk.md)

위 5개 항목은 조사 진행 상태이지 수용 완료가 아니다. 남은 검증을 수행해 독립 review 후에만 DONE으로 바꾼다.

## 2027-01-02 통합 기능 증거

- [선언형 복합 쓰기·DB 기본값·예약 워크플로·네이티브 REST·AI 작성 도구 통합 검증](evidence/PRODUCT-capability-batch-2027-01-02.md): 실제 제품 경로의 부분 수용 증거. 관련 12개 항목은 구현 및 검증 진행 중(IN_PROGRESS)이며, 전체 수용 조건/선행 계약/출시 게이트가 남아 있다. 기존 DONE, 103개 분모와 P0 우선순위는 변경하지 않는다.

- [두 번째 제품 기능 통합 검증](evidence/PRODUCT-capability-batch-2-2027-01-02.md): 단일 atomic 신규 생성 대상 조합, 예약 catch-up, 네이티브 REST OpenAPI, 실제 workload 기본값·부분 변경 조회, 공개 호환 후보 조회의 부분 수용 증거. DEFAULT-03, JOB-03, HTTP-06, AI-03, SDK-04는 IN_PROGRESS로 이동한다. 전체 수용·RC 미완료이며 DONE 및 정본 분모를 변경하지 않는다.

- [설치형 작성 도구 및 Node 의존성 배포 실제 검증](evidence/PRODUCT-installed-delivery-2027-01-02.md): EXT-04 부분 수용 증거, IN_PROGRESS. 기본 배포 및 격리/출시 기준은 유지한다.

- [네이티브 multipart 파일 ingress 실제 검증](evidence/PRODUCT-native-multipart-2027-01-02.md): HTTP-05/FILE-01 부분 수용 증거, IN_PROGRESS. 지원 격리 worker 및 전체 streaming/출시 기준은 유지한다.

- [스트림 입력 검증 및 명시적 compose 작성 카탈로그](evidence/PRODUCT-stream-compose-discovery-2027-01-02.md): 기존 Stream 입력 오류 수정과 현재 선언형 compose 작성 정보의 실제 검증. AI-01/02, SDK/DX의 추가 부분 증거로, DONE 및 정본 분모는 변경하지 않는다.

- [독립 로컬 개발 fixture 실제 검증](evidence/PRODUCT-owned-dev-fixture-2027-01-02.md): DX-02 부분 수용 증거, IN_PROGRESS. 운영 DB reset 및 출시 권한 아님.

- [기존 compose 권한·동의 관문 통합 검증](evidence/PRODUCT-compose-operator-authority-candidate-2027-01-02.md): 기존 위임·동의 누락을 실제 두 wire에서 재현 후 수정. SEC-01은 IN_PROGRESS, SEC-02/ARCH-03/BIZ-04의 추가 부분 증거. 전체 경로/Worker/출시 조건은 미완료.

- [현지 소유자 기본 계정 인증 및 budget preset 검증](evidence/CL-AUTH-WP1-native-verification-2027-01-02.md): 현지 감독이 실제 PostgreSQL HTTP 계정 흐름 및 preset/동등성 검증을 기록했다. AUTH-01~04·DEFAULT-02는 IN_PROGRESS의 부분 증거이며, 외부 IdP, 브라우저, opaque session, 전체 보안/운영/RC 게이트와 독립 최종 판정이 남는다. 기존 DONE·정본 분모 유지.

- [로컬 Worker 작성용 타입 실제 검증](evidence/PRODUCT-local-worker-author-contract-WIP-2027-01-02.md): EXT-01·AI-01/02·DX-03 부분 증거. 동일 구현 본문에서 TS 타입 glue13→1, Python28→4, 엄격 타입 검사와 기존 기본 생성 결과 90개 비교에서 차이 없음. 실제 격리 Worker 실행, 전체 ABI/RC는 미완료이며 EXT-01은 IN_PROGRESS.

- [현지 소유자 typed 업무 거부](ACTIVE-PACKAGES.md): 현지 WP4 명세와 구현, 현지 감독 native2/2 및 fixture/golden 근거가 기록되어 BIZ-03은 IN_PROGRESS. Dot의 현재 Auto host 재실행은 설정 단계 제약으로 NOT_RUN, 실제 사용자 정의 rule의 전체 다경로 수용 및 RC 남음.

- [현지 소유자 effect/workflow `when` 구현](ACTIVE-PACKAGES.md): 현지 감독이 effect guard PostgreSQL HTTP2/2와 workflow38 및 native 분기3/3, 기존 fixture 통과를 기록했다. BIZ-01은 IN_PROGRESS, FLOW-01 추가 부분 증거. 조건·분기의 전체 일반 도메인/재시작/실패, 실제 MySQL 및 RC 미완료.

- [관리형 잠금 기반 입장 제한 실제 검증](evidence/PRODUCT-lock-based-admission-isolation-candidate-2027-01-02.md): 기존 제한 초과 및 storage 오류 실제 재현 후 요청 경쟁에서도 정해진 file/job/message/object/rate 한도·재생 의미를 보존. SEC-03 IN_PROGRESS, ARCH-03·FILE/JOB 추가 부분 증거. 실제 trigger RR/전체 provider/Worker/MySQL/RC는 별도이다.

- [승인된 작업 재시도 설정](evidence/PRODUCT-job-config-backoff-candidate-2027-01-02.md), [운영자 명시적 외부 효과 일괄 상태 조회](evidence/PRODUCT-JOB-02-D8A-operator-bulk-lookup-candidate-2027-01-02.md): 기존 default/UNKNOWN/권한 유지, 실제 PostgreSQL·설정·운영자 CLI 및 MySQL 컴파일의 부분 증거. JOB-02 및 OPS-03은 IN_PROGRESS, 실제 Worker/외부 provider/live MySQL/RC 남음.

- [현지 소유자 신규 승인 범위 및 부분 구현](evidence/NEXT-AREAS-founder-decisions-2027-01-02.md), [현지 진행 기록](ACTIVE-PACKAGES.md): AUTH-05의 실제 issuer/principal 충돌 방지와 인증 동등성 검증, BIZ-02의 opt-in 실패 대상 보고, [FLOW-02 보상 store/host의 Worker-free 부분 검증](evidence/CL-SAGA-P1-P2-2027-01-02.md). 해당 세 항목 IN_PROGRESS, 다중 IdP 전체/실제 IdP, saga 최종 공개 문법 및 실제 Worker/외부 효과, 전체 MySQL/RC 수용은 남는다. 새 DONE 없음.

## 증거 장부 양식

항목별 증거를 이 문서 또는 evidence/<ID>.md에 기록하고 상태 행에서 링크한다. 아래 필드는 누락하면 DONE 금지.

~~~yaml
id: AUTH-02
status: BASELINE_REVIEW
owner: unassigned
dependencies: [ARCH-03, DEFAULT-01, AUTH-01]
previous_ids: []
baseline_sha: null
implementation_sha: null
evidence_sha: null
acceptance_results: []
commands_and_run_urls: []
ux_before_after: null
external_app_or_provider: null
unverified_and_limitations: []
independent_review: null
decision_reference: null
next_action: inspect-current-main
~~~

위는 양식이지 실행 기록이 아니다. 각 ID의 dependencies/previous_ids는 최초 baseline audit에서 정확히 확정한다. 신규 ID는 근거를 남기고 추가; 기존 ID 삭제·재번호·분모 은폐 금지. 목적 충돌/중복 발견 시 관련 ID를 매핑하고 변경 이력을 보존한다.

## 진행 보고 양식

- 고정 분모와 상태별 수, P0 상태 및 현재 막힌 결정.
- 구현·실행·독립 리뷰를 분리한 증거, 최신 main 및 후보 SHA.
- [검증 표준](05-VALIDATION-STANDARD.md)의 8개 분리 지표; 미측정은 N/A.
- 기능의 실제 UX 단계 변화, 앱별 반복 코드 또는 외부 우회 변화.
- 다음 실행 묶음, 충돌/환경/결정 차단 및 정확한 재개 지점.
- RELEASE_BLOCKED 유지 여부와 [출시 gate](06-RELEASE-GATE.md)별 상태.

중간 체크포인트로 작업을 종료하지 않는다. 새로운 체크리스트가 기존 기능을 무조건 다시 구현하라는 의미는 아니다.
