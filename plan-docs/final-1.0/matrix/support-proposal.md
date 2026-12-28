# AIP 1.0 공식 지원 범위 제안 (FINAL-17)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

평가 기준 main SHA `8eef020f`. 근거 표와 run 목록은 [feature-matrix.md](feature-matrix.md)다. `product/SUPPORT.md`와 체크리스트는 수정하지 않았다. 이 문서는 main이 채택할 제안이며 지원 범위의 승인은 아니다.

## 1. 단계 정의

| 단계 | 뜻 | 매트릭스 분류 |
|---|---|---|
| 지원 | `aip service` 기본 경로에서 T1/T2 근거가 있다. 문서에 한계를 적고 회귀가 깨지면 릴리스를 막는다 | 1 |
| 선택 | 옵트인(설정·선언·운영자 단계)으로 켜는 기능이고 PostgreSQL 제품 경로에서 T1/T2 근거가 있다. 켜는 조건 밖은 보장하지 않는다 | 2 |
| 실험 | 한 어댑터·한 구현에서만 검증됐거나(MySQL 기능 빌드, Redis, Mongo, MinIO, 브로커), 구현은 있으나 실제 근거가 합성 provider·샘플뿐이다. 광고하지 않고 문서에 "실험"이라고 적는다 | 3, 6 |
| 제외 | 제품이 제공하지 않는다. 앱이 확장으로 만들거나 외부 앱을 조합하거나, 설계로 뺐다 | 4, 5, 7, 8 |

개수(126개 작업 기준, 프로세스 항목 G-01~G-07 제외): 지원 38, 선택 41, 실험 22, 제외 18.

## 2. SUPPORT.md 19개 후보에 대한 제안

| # | 후보 | SUPPORT.md | 제안 | 이유 |
|---|---|---|---|---|
| 1 | 정의 검사 | 지원 | 지원 | 변화 없음 |
| 2 | 스키마·타입 | 지원 | 지원 | 저장 필드 Float·Int64 없음을 계속 명시. 확장 I/O의 List·Float·Int64는 선택 |
| 3 | resource·relation·constraint | 조건부 | 지원 | FK 거절·참조 가시성·위조 불가가 expr-apps(T1)와 `foreign_key_refusal`·`create_ref_visibility`에 있다. 어댑터는 PostgreSQL 한정 표기 |
| 4 | 선언형 읽기·표준 쓰기 | 지원 | 지원 | 집계 7종·윈도·보고서·filterTree·NULL cursor를 이 감사의 탐침이 T1로 확인했다. 단 CI 회귀는 엔진 수준뿐이라 탐침 편입이 조건 |
| 5 | partial update | 지원 | 지원 | 변화 없음 |
| 6 | 계약 HTTP | 지원 | 지원 | 변화 없음 |
| 7 | 생성 binding | 지원 | 지원 | Python의 단위 시험 다수가 FakeServer임을 주석으로 남긴다 |
| 8 | JWT·principal | 지원 | 지원 | RS256 at+jwt 한정 유지 |
| 9 | row/field policy | 조건부 | 지원 | 공개 count 비상속·`sum/min/max` 상속 규칙을 문서화한 채 지원으로 올릴 수 있다(`service_flow` 4개 로컬 통과, SC run 19개 성공) |
| 10 | server validation | 지원 | 지원 | 변화 없음 |
| 11 | 트랜잭션 | 지원 | 지원 | 변화 없음 |
| 12 | idempotency·COMMIT_UNKNOWN | 지원 | 지원 | 단일 DB 한정 유지 |
| 13 | tenant 자동 격리 | **제외** | **선택** | 제품 경로에 구현과 시험이 있다: `aip service tenancy enable`, PostgreSQL RLS, runtime 역할 BYPASSRLS 금지, `tenancy_http` 22개(로컬 통과), SDK tenant 헤더. SUPPORT와 `spec/definition-syntax.md:15`가 낡았다. 단 MySQL은 기능 빌드(실험) |
| 14 | fingerprint | 지원 | 지원 | `4f929d82`가 canonical contract 모델을 추가했다. golden 재확인(Verify 재실행) 전까지 "병행"을 적는다 |
| 15 | 초기화·migration | 조건부 | 선택 | PostgreSQL 한정. 대량·중단 시험은 CI 밖. 역방향 migration 없음 |
| 16 | Node/Python 확장 | 조건부 | 선택 | EXEC-01은 DONE이지만 `976b6c03`이 worker frame 계약을 바꿨고 SUPPORT는 OI-X2 미결이다. ABI 동결 결정이 먼저다 |
| 17 | durable job | 조건부 | 선택 | PostgreSQL job store만. workflow·wait·queue·settle 포함. MySQL job store는 실험 |
| 18 | 진단·관측 | 조건부 | 선택 | OTLP·감사·trace는 옵트인. 대시보드·SLO는 샘플뿐이므로 계속 제외(OPS-08 DONE 표기는 과장) |
| 19 | 설치 SDK·패키지 | 조건부 | 지원 | App packages run 52064443338 @`4f929d82` 성공(node 232). Linux/macOS 한정, Windows 미지원 |

## 3. 항목별 제안 표

### 3-1. 지원 (38)

| ID | 항목 | 분류 | 조건·한계 |
|---|---|---|---|
| DATA-01 | AVG | 1 | groupKey가 있는 집계 한정, MySQL 미지원. 제품 경로 회귀 시험은 CI에 없다(탐침만). service_flow의 avg 거절은 groupKey 없는 정의의 거절이다. |
| DATA-02 | COUNT DISTINCT | 1 | CI에는 엔진 수준(T3) 시험만. 제품 HTTP 회귀는 탐침만. |
| DATA-03 | 계산 집계 | 1 | PostgreSQL 한정(MySQL 미지원). CI에는 엔진 수준 시험만. |
| DATA-04 | 다중 GROUP BY | 1 | 옵트인 선언(expose report), PostgreSQL 한정. CI에는 핸들러/엔진 수준 시험만(T3). |
| DATA-05 | 날짜·시간 그룹화 | 1 | UTC 월/주/일 버킷만 구현. 수용 문구의 '타임존 경계'는 호출자 지정 업무 타임존이 없어 미충족(체크리스트 12-09가 스스로 인정). 업무 타임존이 필요하면 확장 후처리. |
| DATA-06 | HAVING 및 집계 결과 정렬 | 1 | 정렬은 합계 내림차순 등 허용 목록 한정, 보고서에 페이지(cursor)는 없고 limit만. HAVING은 최소 건수(minCount) 한정. |
| DATA-07 | 집계 타입 확장 | 1 | Decimal min/max·sum 제품 경로 근거는 S(d16c4b9a). 현재 SHA 재실행은 S2 결과를 따른다. |
| DATA-08 | 관계 필드 필터 | 1 | 숨겨진 관계가 필터 oracle이 되지 않는 검사는 엔진 수준(T3). 제품 경로는 NULL 술어까지. |
| DATA-09 | 관계 필드 정렬 | 1 | - |
| DATA-10 | 다단계 관계 탐색 | 1 | 2~3단계 깊이의 정책 상속은 엔진 수준 시험만(T3). |
| DATA-11 | NULL cursor 페이지 | 1 | nullableCursor는 정의에서 명시해야 연다. CI에는 엔진 수준 시험만(탐침은 CI 미편입). |
| DATA-12 | 복합 검색 조건 | 1 | booleanFilter 예산을 정의에서 열어야 한다. CI에는 엔진 수준 시험만(탐침은 CI 미편입). |
| DATA-13 | Full-text search | 1 | PostgreSQL tsvector 한정. 언어·랭킹 선택은 확인 필요. |
| DATA-14 | Window function | 1 | PostgreSQL·MySQL 8. 윈도 계산은 정책 통과 행 위에서만. 일반 SQL window는 아님(선언된 projection 한정). |
| DATA-16 | 산술·표현식 | 1 | typed 산술식(0 나누기·overflow·반올림)은 엔진과 HTTP 모두 시험. 시간 산술 일반화는 아님. |
| DATA-20 | Bulk 작업 | 1 | 원자 묶음(bundle/compose)이 전부이며 항목별 부분 성공·벡터화 create는 없다(체크리스트가 명시). |
| DATA-21 | 복합 upsert 및 uniqueness | 1 | CI의 제품 경로 근거는 호환 공존 시험 일부뿐이고 upsert 자체의 HTTP 회귀는 핸들러 수준(T3). 탐침은 CI 미편입. 한 행에 동시 요청이 몰리면 재시도 가능한 WIRE.CONFLICT가 나온다(클라이언트 재시도 필요). |
| DATA-23 | 검증·정규화 | 1 | 공통 경계값·정규화(Time/Date/Decimal)만. 자동 trim·Unicode 정규화·이메일 정규화는 없다. |
| SEC-01 | 공개 count 가시성 | 1 | - |
| SEC-03 | 재사용 RBAC/ABAC | 1 | 범용 RBAC 엔진이 아니라 재사용 가능한 `access` 선언 술어. 근거는 대표 앱 시나리오(T1)이고 SEC-03 전용 시험 이름은 없다. |
| SEC-04 | 참조·위임 권한 | 1 | SEC-04 전용 HTTP 시험은 sec04 문서의 실행 기록(executor)이고 CI 편입 여부는 확인 필요. |
| SEC-05 | 재인가 원자성 | 1 | lease 예산·재인가는 쓰기 엔진 수준 시험과 HTTP 수준을 함께 확인했다. |
| SEC-08 | 외부 IdP 호환 | 1 | 외부 IdP 호환은 JWT/JWKS 검증(issuer·audience·kid 회전·fail-closed)까지다. 실제 상용 OIDC 계정 연동은 없다. Keycloak 실제 provider 근거는 HTTP-06(U)에 있다. |
| SEC-11 | 감사 범위 | 1 | 감사 범위(append-only, trace id 열)는 spike-v6 서버와 CLI 시험. d64e794c 이후 spike-v6 tenancy/privacy 소스가 바뀌어 W(df1a56f9)가 재확인. |
| SEC-12 | Rate limit·quota 확장 | 1 | 속도 제한은 aip-execution 라이브러리 시험 + 설정 거절 시험. 다중 노드 공유 한도는 확인 필요. |
| EXEC-04 | 중간 결과 조합 | 1 | backward-only typed refs, 선언 묶음 안에서만. MySQL은 {W/mysql_exec_contracts}. |
| RT-01 | 실시간 조회 SDK | 1 | snapshot/changed SSE·WS 읽기 구독. Python SDK SSE/WS 시험은 FakeServer 기반이라 Python 쪽 제품 경로 근거는 약하다. |
| OPS-02 | 문법·IR·ABI 호환 | 1 | a1251b5a 이후 4f929d82(FINAL-01)가 canonical contract 모델을 추가했다. golden이 바뀌었으므로 V2 결과가 현재 SHA 근거다. |
| OPS-06 | TS/Python SDK 기능 동등성 | 1 | TS/Python 모두 실제 서버 대비. Python 단위 시험 대부분은 FakeServer라 parity 전용 driver만 제품 경로. |
| OPS-11 | 설정·Feature Flag | 1 | 잘못된 설정 fail-closed는 시험. Feature flag는 일반 기능이 아니라 rollout gate 한정(I06). |
| DX-01 | 전체 기능 카탈로그 | 1 | - |
| DX-02 | 머신 판독 가능한 계약 | 1 | - |
| DX-03 | 실행 설명 | 1 | 정적 설명이며 실행·인가 결과가 아니다. 비용 추정은 planner 기반 추정치. |
| DX-04 | 변경 영향 분석 | 1 | operator-only advisory. 실제 migration plan과의 비교는 확인 필요. |
| DX-05 | 실행 전 검증 | 1 | 필수 보안 검사는 끌 수 없음을 시험. 비용 추정과 실제 비용 구분. |
| APP-01 | [historical source retired] 유형 | 1 | 대표 fixture 수용이다. 원 historical application evidence (retired; not current proof)의 게스트 티켓·선물 점수·북마크·잠금 등은 구현하지 않았다(app01 문서가 'not a port' 명시). 수용 문구의 '기존 동작 비교'는 미충족. |
| APP-03 | 전자상거래 | 1 | 결제는 내부 장부와 payload 일치까지이고 PSP 연동·환불·정산은 시나리오에 없다. 수용 문구(환불/정산/통계)는 일부 미충족. |
| APP-04 | 업무 승인·멀티테넌트 SaaS | 1 | 승인 흐름(JOB-05)은 제품 primitive가 아니다. 멀티테넌트는 SEC-02 옵트인. |

### 3-2. 선택 (41)

| ID | 항목 | 분류 | 켜는 조건·한계 |
|---|---|---|---|
| DATA-17 | 배열 타입 | 2 | 확장 입출력·operation output의 List 한정. 저장 필드 배열은 구현하지 않았다(SUPPORT 2행: 저장 필드에 Float·Int64 없음). 수용 문장은 '배열 타입'이라 저장 타입까지 읽힌다. |
| DATA-18 | 구조화된 객체 타입 | 2 | 확장 입출력 한정 구조화 객체. 저장 필드 중첩 객체는 Json으로만. |
| DATA-19 | Float 및 큰 정수 | 2 | 확장 I/O와 operation output 한정 Float·Int64. 저장 필드 Float·Int64는 없다. 공식 지원 판정은 SUPPORT가 그대로 유지. |
| SEC-02 | 테넌트 자동 격리 | 2 | `aip service tenancy enable`(마이그레이션 역할)과 runtime 역할 BYPASSRLS 금지가 필요한 옵트인. MySQL은 {D/mysql_tenancy_http}(기능 빌드). SUPPORT.md 13행은 아직 '제외, 구현 없음'이라 상충. |
| SEC-07 | 관리자 대리·위임 접근 | 2 | 관리자 대리 접근은 서비스 구성 옵트인. MySQL은 읽기 경로만(mysql_read_http). |
| SEC-09 | 저장 암호화 | 2 | 옵트인 필드 암호화. PostgreSQL 관리형 경로 한정. MySQL은 거절 시험({D/encryption_mysql_refusal}). 클라우드 KMS 어댑터 없음. owner scope·확장 create는 제외. SUPPORT 표의 '게이트 닫힘' 서술과 불일치. |
| SEC-13 | 본인 확인 및 계정 수명 (K01) | 2 | 옵트인(privacy 설치). 실제 SMS/메일 provider 없이 서명 gateway + Mailpit만. 타이밍 측정은 같은 호스트. MySQL은 거절. |
| SEC-14 | 동의 및 개인 데이터 수명 (K02) | 2 | 동의·삭제 옵트인. MySQL은 거절(privacy_mysql_refusal). |
| EXEC-01 | 확장 ABI 안정화 | 2 | 옵트인(workers 구성). 프레임 ABI는 a1251b5a 이후 976b6c03(알 수 없는 frame 거절)과 spec/extension-abi.frames.json 이 바뀌었다. V2·W2 결과로 재확인 필요. SUPPORT 16행은 아직 'ABI 확정 전(OI-X2)'. |
| EXEC-02 | 확장 타입 계약 | 2 | DATA-17/18/19와 같은 범위 한정(확장 입출력). |
| EXEC-03 | 확장 접근 능력 | 2 | PostgreSQL은 ctx.data.read/apply/create. 암호화 리소스의 확장 create는 제외. |
| EXEC-06 | 업무 규칙 재사용 | 2 | 재사용 단위는 선언 술어/check/invariant와 확장 안의 named rule. 읽기·쓰기·job 세 경로에서 같은 규칙을 한 번만 쓰는 시험의 CI 위치는 확인 필요. |
| EXEC-08 | 업무 오류 계약 | 2 | WIRE.EXTENSION_REJECTED 등 업무 거절/인프라 오류 구분. 읽기·쓰기·job 공통. |
| EXEC-09 | 재사용 확장 모듈 | 2 | 두 앱 공유와 accepted-version 고정. 전체 의존 그래프 점검은 범위 밖. |
| EXEC-11 | 확장 실행 리소스 | 2 | Linux Bubblewrap/cgroup 근거는 강하다. macOS Seatbelt 한계는 M(a1251b5a)의 수명·unix 시험까지이고 CPU·메모리 한도는 Linux 전용. |
| EXEC-12 | 특수 알고리즘 escape hatch | 2 | sandbox 안에서 설치 패키지(numpy 등) 실행. 네트워크·호스트 파일 차단 시험. 설치 단계 네트워크가 필요한 CI 의존. |
| JOB-01 | 중첩 Job 복구 | 2 | PG 정식. MySQL은 {W/mysql_managed_jobs}(기능 빌드). |
| JOB-02 | Job DAG 의존성 | 2 | 정의에 operation.workflow 선언 필요. 사이클 검출·실패 정책은 시험 이름 수준에서 확인(세부 확인 필요). |
| JOB-03 | Fan-out/Fan-in | 2 | bounded fan-out/fan-in, 목록 입력 한정. |
| JOB-04 | 장기 지속 Workflow | 2 | worker를 점유하지 않는 durable wait. 사람 입력 UI는 없음. |
| JOB-07 | 외부 효과 대사 | 2 | unknown 효과는 자동 재전송 금지, 운영자 settle/redrive. 외부 provider는 loopback fake. |
| JOB-08 | Retry·DLQ 운영 | 2 | - |
| JOB-09 | 스케줄 고도화 | 2 | cron/DST 규칙은 라이브러리 단위 시험, 두 프로세스 durable Store는 executor 기록. |
| JOB-10 | 이벤트 전달 계약 | 2 | at-least-once와 소비자 dedupe 한정. 순서 보장은 제외(E09). |
| JOB-12 | 분산 Job 운영 | 2 | 우선순위·공정 claim·queue별 worker pool. MySQL은 기능 빌드. |
| HTTP-04 | Outbound streaming | 2 | PostgreSQL 한정, 실제 외부 provider 없음(loopback fake). MySQL 스트림 미지원. |
| HTTP-05 | Streaming operation | 2 | PostgreSQL 한정. TS/Python SDK 소비는 FakeServer 시험이 섞여 있어 제품 경로 SDK 근거는 TS 쪽만 확인(세부 확인 필요). |
| HTTP-06 | 사용자 OAuth authorization code | 2 | S256·nonce·refresh 회전·revoke. 상용 IdP 계정은 없음. |
| HTTP-10 | 메일·SMS·Push 모듈 | 2 | 메일 모듈만 실제 SMTP 수신함(Mailpit)까지 확인한다. SMS·푸시 모듈은 있으나 합성 provider로만 시험했고 'product/MANAGED-EXECUTION.md'도 실제 제공자 증명이 없다고 적는다(그 부분은 6). 모듈은 제품 코어가 아니라 앱이 worker 디렉터리에 복사하는 파일이다. |
| HTTP-11 | 외부 HTTP 안전성 | 2 | DNS 변경·redirect 비추종·응답 상한·breaker. 목적지는 loopback fake 서버이지만 시험 대상은 제품의 아웃바운드 클라이언트다. |
| HTTP-12 | Webhook 호환·운영 | 2 | 서명 검증·rotation·구독 폐기. provider별 차이(Stripe 등)는 확인 필요. |
| RT-02 | 재연결·resume | 2 | 이벤트 cursor resume. 읽기 구독 재연결은 RT-01. |
| RT-05 | 파일 검증 | 2 | ClamAV는 선택 구성. ignored 시험이라 Verify에는 안 돈다. |
| RT-06 | 이미지·문서 변환 | 2 | libjpeg/libwebp/PDF 변환을 sandbox job으로. 실패 입력 격리. |
| RT-10 | RAG 정식 사용 경계 | 2 | PG 벡터 저장소+합성 embedding provider. 실제 provider 비용·장애 근거는 없다. |
| OPS-01 | 계약 버전 공존 | 2 | 운영자 manifest(`compat-plan`)가 있어야 인접 버전 공존. MySQL은 {O/mysql_rollout_gates}(기능 빌드). |
| OPS-03 | 무중단 migration | 2 | 대량·중단 시험 2개는 어느 CI workflow에도 편입되지 않고 수동 실행뿐이다(L만 근거). 무중단 범위는 PostgreSQL, 대형 테이블 보장은 SUPPORT 15행이 범위 밖으로 선언. |
| OPS-04 | Rollback 및 복구 | 2 | 자동 역방향 migration은 없고 복구는 백업 복원뿐(SUPPORT 15행). 복원 drill의 실DB 근거는 upgrade-drill. |
| OPS-05 | 기존 DB 채택 | 2 | PostgreSQL 기존 DB 채택(공유 PK/UUID/drift fence). MySQL은 기능 빌드. |
| OPS-07 | 관측·진단 | 2 | OTLP는 구성해야 켜진다. 실제 collector는 소유한 mock이며 production collector 근거 없음. |
| APP-08 | SQL 없는 업무 | 2 | 업무 resource 없이 변환·검사 job 사용. 관리형 계약·비용·권한 유지는 job 경로 시험. |

### 3-3. 실험 (22)

| ID | 항목 | 분류 | 실험인 이유 |
|---|---|---|---|
| DATA-24 | 인덱스·쿼리 진단 | 6 | 수용 문장은 '실제 DB 측정'이지만 근거는 정의 기반 조언과 EXPLAIN 시험까지다(체크리스트가 '라이브 advisor 아님'이라 적음). 실 부하 측정 근거는 확인 필요. |
| SEC-10 | 비밀 관리 | 3 | Vault 호환 provider 한정(클라우드 KMS 범위 밖). 시험이 #[ignore]라 Verify가 아니라 Linux worker jobs에서만 돈다. |
| JOB-11 | Kafka/RabbitMQ 정식 경로 | 3 | external-brokers 기능은 출시 묶음에서 제외돼 있다. 기본 설치에는 없고 기능 빌드에서만 동작. |
| HTTP-09 | 결제 연동 모듈 | 6 | 결제 모듈(checkout·콜백·환불·대사)은 합성(loopback) provider만 상대로 시험했다. 실제 PSP 어댑터와 인증 시험은 없다. 모듈은 앱이 worker 디렉터리에 복사하는 파일이다. mock provider 근거는 제품 runtime 검증으로 세지 않는다. |
| RT-08 | S3/GCS 운영 지원 | 3 | BLOCKED_ENV. 실제 AWS S3/GCS 없음. MinIO·fake-gcs 호환성만. 시험 다수가 #[ignore]라 object-storage workflow에서만 돈다. |
| RT-09 | 객체 quota·대사 | 3 | ledger는 PG, 저장소는 MinIO 한정. hard quota 주장 금지(체크리스트). |
| RT-11 | AI 모델 호출 공통화 | 6 | mock model provider만. 실제 vendor 호출·과금 근거 없음. 사용량은 합성 값. |
| RT-12 | MongoDB/Redis 활용 | 3 | Redis/Mongo 실제 서비스 한정. DB 간 원자성 주장 금지. mysql 빌드와 함께만. |
| RT-13 | MySQL 제품 범위 | 3 | MySQL 8.4 기능 빌드만, 기본 출시 묶음 밖. MariaDB 서비스 주장 없음. |
| OPS-08 | 운영 대시보드 및 SLO | 6 | 샘플 파일만 있다. Grafana·Prometheus에 올려 지표가 나오는지 실행한 근거가 없다. SUPPORT 18행은 '대시보드와 SLO는 제공하지 않는다'. |
| OPS-09 | 장시간 부하·회복력 | 6 | IN_PROGRESS. 짧은 soak(30~150초)만 성공했고 부하·분할·누수 목표 달성 근거가 없다. |
| OPS-10 | 배포·플랫폼 | 6 | IN_PROGRESS. 릴리스 아카이브/컨테이너 설치 근거 없음. Windows 미지원. |
| OPS-12 | 운영 문서 및 지원 게이트 | 6 | IN_PROGRESS. 지원표와 실제 근거 SHA의 일치는 이 감사 이전에 입증되지 않았다. |
| DX-06 | 반복 확장 탐지 | 6 | 탐지 도구가 제품에 있는지 확인되지 않음. 보고서 수준(CANDIDATE_OR_TOOL_ONLY). |
| DX-07 | AI 작성·수정 루프 | 6 | harness는 CI에서 돌지만 에이전트 실행 12회는 기록물이다. 토큰은 Agent 도구 subagent_tokens 합계뿐(입출력 구분 없음), 정답 가림은 지시이며 강제가 아니다. |
| DX-08 | 시작 템플릿·문서 | 6 | IN_PROGRESS. 독립 사람 walkthrough 부재. 템플릿 자동 시험만. |
| APP-02 | historical application evidence (retired; not current proof) 유형 | 3 | historical application evidence (retired; not current proof) 이식은 MySQL 기능 빌드. 기존 데이터 이관·실제 범위 밖 흐름은 분리 기록. PG 기본 경로 이식 근거는 아님. |
| APP-05 | historical application evidence (retired; not current proof) 유형 | 6 | 주기 수집·시계열·검색 시나리오는 CI에서 돌지 않는다. 확인 필요. |
| APP-06 | historical application evidence (retired; not current proof) 유형 | 6 | AI streaming·RAG·세션은 각 항목(HTTP-05, RT-10, RT-11)의 근거를 합친 것이다. 결합 시나리오의 CI 근거 없음. |
| APP-09 | 생산성 측정 | 6 | 코드량 비교 문서. 실행으로 재현되는 시험 아님. |
| APP-10 | 통합 회귀·독립 리뷰 | 6 | IN_PROGRESS. 독립 교차 리뷰 부재. |
| APP-11 | 최종 포괄성 판정 | 6 | 12-25 스냅샷이라 이후 DONE 변경(SEC-06/07 등)이 반영 안 됨. 이 문서가 대체한다. |

### 3-4. 제외 (18)

제외는 "제품이 안 한다"는 뜻이다. 앱이 확장으로 만들 수 있는 것(4)과 외부 앱을 조합해야 하는 것(5)은 1.0 광고 문구에서 빼야 한다.

| ID | 항목 | 분류 | 제외인 이유 |
|---|---|---|---|
| DATA-15 | 복잡한 서브쿼리·CTE | 7 | 일반 서브쿼리·CTE는 제공하지 않고 두 사례를 기존 기능으로 조합하는 것으로 DONE 처리됐다. 기능이 아니라 의도적 제외다. |
| DATA-22 | 조회 캐시 | 7 | 서버 결과 캐시가 없다는 설계로 RESOLVED_BY_DESIGN. SDK 로컬 캐시는 별개. 기능이 아니라 의도적 제외. |
| SEC-06 | API Key 및 기계 인증 | 5 | DONE의 의미는 '외부 IdP client_credentials JWT로 기계 인증'이다. 제품이 API key를 발급·회전·폐기하는 기능은 없다(체크리스트가 '네이티브 일반 API-key 발급 아님'이라 명시). 외부 IdP 조합 필요. 실 Keycloak 증거는 executor 기록이라 현재 SHA CI 근거가 없다. |
| EXEC-05 | 조건 분기·반복 | 4 | 조건 분기·반복은 제품 기능이 아니라 확장(JS/Python) 코드로 쓴다는 결론으로 DONE. 선언형 분기/반복은 없다. |
| EXEC-07 | 트랜잭션 세부 제어 | 7 | savepoint·전파·격리 수준 선택은 제공하지 않기로 했다(단일 원자성 원칙). DONE은 '비교 결과 제외'다. |
| EXEC-10 | Middleware/Interceptor 대안 | 7 | 범용 middleware/interceptor는 만들지 않는다. 인증·감사·정책은 서버가 강제하므로 별도 hook 없음. |
| JOB-05 | 승인·반려 패턴 | 4 | 승인·반려·quorum·기한을 위한 제품 primitive는 없다. wait/signal·job 조합으로 앱이 구현하고 그 조합은 재시작을 넘어 실제로 이어짐이 CI에서 확인됐다(담당자 변경·재개 한 시나리오). 체크리스트의 DONE은 '설계 검토 + 패턴'이다. |
| JOB-06 | Saga·보상 | 4 | 재사용 가능한 saga/보상 계약이나 엔진은 없다. 확장 코드로 직접 구현. 결제 실패·중복 보상 회귀는 앱 책임. |
| HTTP-01 | Ingress adapter | 5 | 외부 REST 라우트 매핑은 제품 기능이 아니라 게이트웨이 앱을 앞에 두는 방식으로 DONE. 제품 라우트 아님. |
| HTTP-02 | 응답 adapter | 5 | 외부 응답 형태 변환은 게이트웨이 책임. |
| HTTP-03 | Multipart·binary 처리 | 5 | multipart/binary 입력은 서버가 받지 않고 외부 게이트웨이가 변환한다. |
| HTTP-07 | OpenAPI 호환 | 5 | 제품이 OpenAPI를 생성하지 않는다. 외부 게이트웨이/스크립트 조합. |
| HTTP-08 | gRPC/외부 protocol | 7 | 필요 사례가 확인되지 않아 종료. 의도적 제외. |
| RT-03 | 그룹·테넌트 채널 | 4 | 조직/방 단위 채널 ACL은 제품에 없다. 멤버십 테이블+읽기 구독을 앱이 조합. 다중 인스턴스 전달은 executor 근거. |
| RT-04 | 양방향 실시간 동작 | 4 | send/receive는 create+구독으로 조합. presence/typing은 구현이 없다(수용 문구에 있음). |
| RT-07 | CSV/Excel import/export | 5 | 제품에 CSV/Excel import·export 기능은 없다. 외부 변환기+API 조합. 수용 문구(대량·formula injection)의 회귀 근거가 main에 없다. |
| RT-14 | 기타 DB adapter | 7 | PostgreSQL·MySQL 외 어댑터는 의도적으로 지원하지 않는다. |
| APP-07 | 실시간 채팅 | 4 | presence/typing/방 권한은 제품에 없음(RT-03/04). 앱이 조합. |

## 4. SUPPORT.md·관련 문서와의 차이 목록

| # | 위치 | 현재 서술 | 근거가 말하는 것 | 제안 |
|---|---|---|---|---|
| D1 | SUPPORT.md 13행, `spec/definition-syntax.md:15` | 제품 경로에 tenant 자동 격리 구현 없음, 제외 | SEC-02가 PostgreSQL RLS로 구현. `tenancy_http` 22개 로컬 통과, 서버 시작 거절 규칙까지 `OPERATIONS.md`, `DATABASE-ROLES.md`에 있음 | 선택으로 올리고 두 문서를 고친다 |
| D2 | SUPPORT.md 56행 (암호화) | 제품 활성화와 운영 rekey gate가 닫혀 있다 | `OPERATIONS.md` SEC-09: PostgreSQL 관리형 경로가 암호화 필드를 서빙(`encryption_e2e`, `encryption-served.test.mjs`). 클라우드 KMS·MySQL·owner scope는 제외 | 선택(옵트인)으로 올리고 위 제외 조건을 표에 적는다 |
| D3 | SUPPORT.md 16행 | 확장 ABI 확정 전(OI-X2) | EXEC-01은 DONE이지만 `976b6c03`이 frame 계약을 바꿈. 무엇이 "확정"인지 결정이 없다 | OI-X2 결정 후 지원 승격. 그 전엔 선택 |
| D4 | SUPPORT.md 18행 | 대시보드와 SLO는 제공하지 않는다 | 체크리스트는 OPS-08 DONE. 실제로는 샘플 파일뿐 | SUPPORT가 맞다. OPS-08을 6으로 내리는 쪽이 정합 |
| D5 | SUPPORT.md 3·9행 | 조건부 | 근거가 보강됐다 | 지원으로 승격(조건은 유지) |
| D6 | SUPPORT.md 17행 | PostgreSQL job store만 정식 | 일치. 단 workflow·wait·queue·fan-out 선언은 이 표에 명시돼 있지 않다 | 행에 선언 목록을 적는다 |
| D7 | SUPPORT.md 머리 | 판정 근거는 2026-11-21 감사 | 이후 126개 작업 중 119가 DONE이 됐다고 표기, 이 감사는 그중 37개의 범위가 과장이라고 본다 | 126개 작업 완료율을 지원 근거로 쓰지 않는다는 문구를 유지하고, 이 문서의 단계를 표에 옮긴다 |
| D8 | SUPPORT.md 에 없는 항목 | (표에 없음) | 윈도·보고서·upsert·workflow·stream·provider 모듈·user OAuth·delegation·privacy·file scan·convert·brokers·MinIO·Redis·Mongo·MySQL이 19행에 들어 있지 않다 | 선택·실험 표를 SUPPORT에 넣는다 |
| D9 | 107 CSV (12-25 스냅샷) | B03 제외, B06·B07·F02·K02 등 UNVERIFIED/제외 | 이후 작업으로 상태가 바뀜 | 스냅샷을 이 매트릭스로 대체 |
| D10 | 체크리스트 126행 상태 | DONE 119 | feature-matrix §8의 재분류 표(37개)가 과장 | DONE 문구를 "범위 한정"으로 바꾸거나 상태를 낮춘다(결정 필요) |

## 5. 승격 조건

| 대상 | 조건 |
|---|---|
| 실험 → 선택 | 실제 provider·실제 서비스 하나로 T1/T2 근거(HTTP-09 결제, SMS·푸시, RT-11 model, RT-08 실제 S3/GCS), 또는 기능 빌드를 출시 묶음에 포함(MySQL, 브로커) |
| 선택 → 지원 | 기본 설치에서 켜짐(옵트인 제거) 또는 Verify 같은 PR 게이트에 편입, 그리고 현재 SHA 성공 run |
| 제외 → 실험 | 제품 primitive를 만든다(승인 primitive, saga, 채널 ACL, API key 발급, CSV/Excel import) |
| 탐침 편입 | `tools/probes/*.mjs`를 sdk-semantic-e2e에 넣어 DATA-01~06·11~14·21의 CI 회귀로 만든다 |

## 6. 결정이 필요한 것

1. OI-X2 확장 ABI를 동결할 것인가(D3). 추천: 동결 후 지원.
2. 체크리스트 DONE 중 과장 37개의 상태 문구(D10). 추천: 상태는 두고 "범위"를 수용 문장에 못박아 과장을 막는다.
3. 탐침을 CI에 편입하는 트랙 지정(DATA 제품 경로 회귀).
4. main이 clippy로 빨갛다(feature-matrix §9-1). 고쳐진 SHA에서 Verify·SDK semantic을 다시 돌려 이 문서의 1·2분류 근거를 현재 SHA로 올릴 것.
