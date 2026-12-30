# 1.0 지원 범위

AIP 1.0이 무엇을 지원하고 무엇을 조건부로, 무엇을 지원하지 않는지 한 곳에 적은 문서다. README와 [시작 가이드](GETTING-STARTED.md)는 이 표를 가리킨다. 표의 근거는 2026-11-21 출시 감사(기준 커밋 `723fb474`)이며, 2026-12-27에 현재 SHA `a1251b5a`에 대해 다시 대조했다(아래 "2026-12-27 재대조"). 재평가에서 tenant 격리 한 항목만 조건부로 변경했고 나머지 판정은 유지했다. 이후 반영된 변경(공개 count 오류와 경고, `actor` 중복 거부)은 아래에 맞춰 고쳤다. 감사는 제품 경로의 테스트와 실제 PostgreSQL 실행으로 판정했다. PoC 경로의 결과는 제품 지원 근거로 쓰지 않았다.

## 1.0의 정식 경로

| | 제품 `aip service` (**1.0 정식 경로**) | Core `.aipoc` (PoC) |
| --- | --- | --- |
| 정의 파일 | `.aip`(`resource`·`expose`·`transition`) | `.aipoc`(`entity`·`command`·`query`) |
| 문법 | [`spec/definition-syntax.md`](../spec/definition-syntax.md) | [`spec/grammar.md`](../spec/grammar.md) |
| 명령 | `aip service check / gen / init / migrate / serve / principal …` | `aip check / core / ddl / ir / explain / contract / gen-ts` |
| 1.0 출시 묶음 | 포함. `bin/aip`가 이 경로다 | **포함되지 않는다.** `run`, `migrate`, `rekey`, `token`은 `--features poc-runtime` 빌드에서만 동작하고, 출시 묶음은 이 feature 없이 빌드된다 |
| 지원 | 아래 표 | 지원하지 않는다. `aip --help` 루트에는 PoC 명령(`parse`, `check`, `ddl`, `run`, `migrate`, `token`, `gen-ts` 등)도 나열되지만 1.0 명령은 `aip service`, `explain-code`, `diagnostics`다 |

Core PoC의 선언형 tenant 격리·consent 선언과 Core 전용 publishable/search/subscribe 선언은 제품 `.aip`의 지원 근거가 아니다. 제품의 tenant 격리(13번)와 운영자 선언형 consent 게이트(`aip service privacy require-consent`)는 별도 기능이다. 제품에는 별도 full-text 검색 후보와 조회·이벤트 구독 경로가 존재하며, Core의 동일 이름 기능과 같은 계약으로 보지 않는다. 1.0 사용자 문서의 기능은 모두 제품 경로 기준이다.

## 지원 범위 표

11월 21일 감사의 19개 후보 기능을 **지원 11, 조건부 7, 제외 1**로 판정했고, 2026-12-27 재평가([FINAL-17 매트릭스](../plan-docs/final-1.0/matrix/support-proposal.md))에서 13번(tenant)을 실행 근거와 함께 조건부로 바꿨다. 현재 **지원 11, 조건부 8, 제외 0**이다. 이 판정은 126개 고도화 작업의 완료율이나 최신 main의 전체 기능 통과율이 아니다. 소스 후보와 검증 경계는 [제품 경로 검토](../plan-docs/backend-capability/product-path-review-2026-12-08.md)를 참조한다. 모든 데이터베이스 근거는 PostgreSQL 17이다.

- **지원**: 제품 경로(`aip service`와 실제 PostgreSQL, HTTP 또는 설치 SDK)에서 확인했고, 알려진 한계가 [표현력 한계](LIMITS.md)처럼 문서화돼 있다.
- **조건부**: 지원하되 표의 조건 안에서만 그렇다. 조건 밖의 사용은 1.0이 보장하지 않는다.
- **제외**: 1.0 지원 범위 밖이다. 동작하더라도 보장하지 않고 광고하지 않는다.

| # | 기능 | 판정 | 조건과 한계 |
| --- | --- | --- | --- |
| 1 | 정의 검사(`aip service check`) | 지원 | 다섯 작성 형식(`.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`). 기본 검사는 정의를 검증하고 대상 초기화는 선택하지 않는다. PostgreSQL 관리형 init 호환성은 `--for-postgres-init`으로 DB 연결 없이 검사한다. 외부 PostgreSQL 채택과 MySQL은 각 대상 경로에서 별도 확인한다. 선택적 개발 조언 `--dev-checks`는 조건부 배포 전 사전 검사 `aip service preflight`는 정의와 설정을 함께 보고 기능별 선언·빌드 포함·어댑터·필요 설정·지원 행·해결 방향을 JSON으로 낸다. `--live`는 PostgreSQL에서만 DB를 읽는다 |
| 2 | 스키마·타입 | 지원 | Int, Text, Bool, Id/Uuid, Decimal(p,s), Time, Date, Email, Url, enum, Json. **저장 필드에 Float·Int64 없음.** 제한된 확장 I/O 및 operation output의 Float·Int64는 별도 main 후보 계약이며, 실제 Node/Python worker와 HTTP/generated SDK 회귀에서 확인했다([DATA-17/18/19 실제 SDK 회귀](https://github.com/winterholic/Application-Intent-Protocol/actions/jobs/149592303744)). 정식 지원 판정은 그대로다. |
| 3 | resource·relation·constraint | 조건부 | 11월 21일 감사 시 관계 읽기만 제품 HTTP 시험이 있었고 FK 거부, unique, limit, invariant의 실DB 근거는 엔진 단위 시험이었다. 이후 제한된 참조 경로/FK·권한 부정 대조의 실제 PostgreSQL 및 HTTP 회귀는 [SEC-04 검증](../plan-docs/backend-capability/sec04-native-transport-acceptance-2026-12-25.md)을 참조한다. 전체 제약·어댑터의 지원 판정은 확대하지 않는다 |
| 4 | 선언형 읽기·표준 쓰기 | 지원 | 필터 허용 목록, 정렬, cursor·offset 페이지, to-one·to-many 관계, `count`/`sum`/`min`/`max`. PostgreSQL의 `sum`은 단일 Decimal 필드를 지원한다. 결과의 scale은 원본과 같고 precision은 원본 이상이어야 한다. 2026-12-06 main에 행별 `avg`, `countDistinct`, Decimal `min`/`max`, 두 필드 계산 집계 `sumProduct` 구현을 추가했다. 12월 8일 집중 PG 회귀에서 countDistinct/sumProduct 및 별도 opt-in `report`/`reportSum`의 다중 차원 보고서가 통과했다([고정 SHA 증거](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48010999078)). 제한된 구현 범위의 체크리스트 검토를 종결했으나 정식 지원 판정은 변경하지 않는다. 명시된 PostgreSQL 루트 read의 제한된 to-one scalar 필터·정렬과 opt-in nullable 관계 cursor, to-many 가시 자식 eq/명시적 sameChild AND는 실제 인증 HTTP 및 generated SDK 회귀 통과([DATA-08/09 실제 SDK 회귀](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/48724889768/job/149779914437)). 단독 nullable 평균, 일반 to-many 정렬·중첩 또는 all/negation 관계 조건, MySQL 관계 필터·정렬, 다중 `groupKey`는 미지원; 다중 차원 report는 별도 opt-in 경로다([표현력 한계](LIMITS.md)). 2026-12-26: 선언형 window 프로젝션(`window` + `windowRows`, rank/denseRank/rowNumber/running sum/moving avg, PostgreSQL·MySQL 8)이 별도 opt-in 읽기 경로로 추가됐다. 또한 `expose upsert` 자연키 쓰기(PostgreSQL 관리형, MySQL 채택 DB)가 별도 opt-in 쓰기 경로로 추가됐다. 서버 조회 결과 캐시는 제공하지 않으며(DATA-22 결정, 모든 JSON 응답 `private, no-store`), 캐시는 SDK 클라이언트의 호출별 opt-in이다. 정식 지원 판정은 변경하지 않는다 |
| 5 | partial update(null과 누락 구분) | 지원 | `patch`와 `expect`. 선언한 필드만 고칠 수 있다 |
| 6 | 계약 HTTP | 지원 | `/read`, `/apply`, `/status`, `/capabilities`, 오류 코드 [`spec/wire-errors.md`](../spec/wire-errors.md). 헤더 오류 코드는 아래 "계약 헤더 오류 코드" |
| 7 | 생성 binding(TypeScript, Python) | 지원 | `aip service gen`. Python 생성 모듈은 읽기 질의(select·filter·sort)·결과·관계, 쓰기·upsert 입력과 결과, job 타입을 갖고 `mypy --strict`를 통과한다. 생성 `read_*`는 TypeScript와 같은 규칙으로 돌려받은 행을 검사한다. TypeScript create 타입은 `Time`·`Url` 필드를 `never`로 만든다(서버와 Python은 받는다, [SDK](SDK.md)) |
| 8 | JWT·principal | 지원 | **RS256 `at+jwt` 프로필 한정.** 실제 외부 IdP 계정과의 연결은 조건부(운영자가 확인한다) |
| 9 | row/field policy | 조건부 | `rows read`, `field … read`, 전이 `allow`. **기본 `count`는 `rows read`를 적용하며 `release count public`은 명시적 예외다**(`sum`·`min`·`max`도 원본 행 정책 적용; 신규 `avg`·`countDistinct`·`sumProduct`도 같은 계약, 집중 PG 회귀 통과). 아래 "공개 count" |
| 10 | server validation | 지원 | 입력 타입·범위·필터 허용 목록을 서버가 매 요청 검사한다 |
| 11 | 트랜잭션 | 지원 | PostgreSQL. 부재(absence)에 의존하는 쓰기는 SERIALIZABLE. 서버가 소유하는 선언형 SQL 트랜잭션은 안전하게 다시 실행할 수 있는 직렬화 실패·교착을 최대 3회 재시도한다. 동기 쓰기 확장은 호출자가 같은 key로 다시 보낸다 |
| 12 | idempotency·`COMMIT_UNKNOWN` | 지원 | **DB 트랜잭션은 단일 트랜잭션 한정.** 동기 경로와 확장 코드가 직접 하는 외부 호출은 멱등을 보장하지 않는다. 관리형 job의 `ctx.http.call(name, input, key)`는 effect journal이 key마다 한 번만 보내고, 응답을 잃으면 `UNKNOWN`으로 멈춰 자동 재전송하지 않는다(운영자 `aip service jobs effects settle` 뒤에만 재시도). 5xx 응답도 그 key에 확정되므로 재시도하려면 앱이 새 key를 만든다. 정확히 한 번 전달은 보장하지 않는다 |
| 13 | tenant 격리 | 조건부 | **운영자 opt-in, PostgreSQL 한정.** `service.json`의 `tenancy` 선언과 `aip service tenancy enable`이 PostgreSQL RLS 정책과 owner 불변 trigger를 설치하고, 호출자는 `x-aip-tenant`로 활성 tenant를 밝힌다(서버가 활성 membership을 확인, 실패는 모두 `WIRE.TENANT_FORBIDDEN`). 선언형 읽기·쓰기, durable job, 관리 파일, event stream, 메시지, 객체, RAG, privacy, 파일 mount, trigger가 같은 tenant에 묶인다. 근거: `spikes/spike-v6-transport/tests/tenancy_http.rs`(22), `tenancy_surfaces_http.rs`(17), `product/tests/final-authz-*.test.mjs`(2026-12-27 main `0b847b96`, PostgreSQL 17). 한계: 업무 `unique` 제약은 tenant 열을 포함해야 하고, tenancy를 켜기 전에 만든 job·파일은 tenant 없는 요청에서만 보인다. tenancy를 켜지 않은 배포의 조직 경계는 `rows read when org = actor.org`처럼 정의에 직접 쓴다. MySQL 경로는 [OPERATIONS](OPERATIONS.md#자동-tenant-격리sec-02)에 있으나 정식 지원 범위 밖이다. Core PoC의 선언형 tenant와는 다른 기능이다 |
| 14 | fingerprint(계약 지문) | 지원 | 지문이 다르면 `WIRE.CONTRACT_MISMATCH`. 구버전 클라이언트 동시 지원은 없다 `/capabilities`의 `canonicalContractFingerprint`는 언어 독립 정본 지문을 알려 주는 선택 필드이며 비교 도구(`aip service catalog --canonical`, `aip service diff --canonical`)용이다. 1.x 동안 `x-aip-contract`와 생성 binding의 지문 값과 계산식은 바뀌지 않는다([FINAL-01](../plan-docs/final-1.0/evidence/FINAL-01-canonical-contract.md)) |
| 15 | 초기화·migration | 조건부 | **PostgreSQL 한정.** 롤백은 백업 복원뿐이며 역방향 migration은 없다. 대형 테이블 무중단 변경은 범위 밖 |
| 16 | Node/Python 확장 | 조건부 | Python 확장은 서버 호스트의 `python3`가 3.11 이상일 때만 지원한다(worker가 `python3 -P`로 뜬다. Python SDK는 3.9 이상이며 별개다, [Python 요구](INSTALL.md#python-요구)). 1.0이 보장하는 확장 표면은 [EXTENSION-ABI](EXTENSION-ABI.md)의 **안정** 등급(`aipAbi`/`AIP_ABI` 1, `job`, `reject`, `retryLater`, `ctx.data.*` 4개, `http.call`, `files.put/get`, `events.publish`, `messages.publish`, `jobs.run`)뿐이다. `stream`, `model`, `webhooks`, `mongo`, `redis`는 실험적, `_raw`·`call`·`token`은 내부다. 다음 ABI가 나와도 ABI 1은 두 번의 minor 릴리스와 6개월 중 긴 기간 동안 받는다. 서버는 모르는 worker frame을 받으면 worker를 폐기하고 `WIRE.WORKER_FAILED`로 끝낸다(조용히 건너뛰지 않는다). Linux Bubblewrap과 macOS Seatbelt 격리는 각각 전용 GitHub Actions workflow가 있다. macOS workflow는 Seatbelt profile, Node/Python 네트워크 차단, operation-only service, v6 worker lifetime/sandbox 시험을 실행한다. Run `44985825145`의 `macos-sandbox` job은 main SHA `c86d69021284d19ebf769d8f53ad41e2d2f89bb3`에서 성공했다. 2026-11-21 감사는 당시 기록대로 CI 미실행을 남겼으며, 이 run은 후보 `c781dbf7`이나 최종 Core SHA를 검증하지 않았다. PostgreSQL 쓰기 확장은 허용 목록 안에서 `ctx.data.read`, `ctx.data.apply`, `ctx.data.create`를 지원한다. 암호화 리소스의 확장 create는 제외다 |
| 17 | durable job | 조건부 | **정식 지원 판정은 PostgreSQL job store만.** MySQL 8.4 feature 빌드에는 별도 job store 및 관리형 실행 경로(workflow 그래프·`/jobs/signal`·공정 claim 포함)가 있으나 기본 출시 묶음과 정식 지원 범위에는 없다 |
| 18 | 진단·관측 | 조건부 | OTLP, 감사 기록, trace는 엔진 시험까지 확인했다. 대시보드와 SLO는 제공하지 않는다 |
| 19 | 설치 SDK·패키지 | 조건부 | 버전은 Cargo workspace 한 곳에서 파생해 CLI·TypeScript SDK·Python SDK가 같다(`1.0.0`). 이름은 `product/release.config.json`을 따른다. Windows는 지원하지 않는다([플랫폼](INSTALL.md#지원-플랫폼과-최소-요구)) |

요약: 지원은 1, 2, 4, 5, 6, 7, 8, 10, 11, 12, 14. 조건부는 3, 9, 13, 15, 16, 17, 18, 19. 제외는 없다.

## PostgreSQL 17 한정

1.0의 모든 지원 판정은 **PostgreSQL 17**에서 확인했다. 다른 버전은 확인하지 않았다.

- MySQL과 MariaDB는 1.0 지원 범위 밖이다. 출시 묶음(`bin/aip`)은 `--features mysql` 없이 빌드된다. MySQL 연결 문자열이나 어댑터 설정으로 기동하면 `aip service init`과 `serve`가 `DB_ADAPTER_FEATURE_DISABLED`로 거부한다(`MySQL/MariaDB adapter를 사용하려면 mysql feature로 빌드해야 함`). 이 문구는 소스 빌드 안내이며 출시 묶음에서 해결할 수 없다. MariaDB는 제한된 catalog/fence 및 job/auth store 별도 시험이 있고 전체 serve/adopt와 제품 업무 읽기·쓰기는 거부된다. MySQL 8.4 feature의 제한된 실DB 경로와 MariaDB store 시험은 [adapter 범위표](../plan-docs/porting/MYSQL-ADAPTER-CONTRACT.md)에서 따로 확인한다.
- 외부 broker(Kafka, RabbitMQ)는 `external-brokers` feature가 필요해 출시 묶음에 없다.
- 객체 저장소(S3·GCS)와 quota는 MinIO에서만 확인했다. 1.0이 보장하는 기능으로 쓰지 않는다.
- 저장 필드 암호화는 **PostgreSQL 관리형 경로에서 조건부로** 동작한다: `aip service init/migrate/serve/rekey`, blind index 동등 검색과 unique, 데이터 키 승격, KEK rewrap, 키 출처와 함께 재시작, 키 없이 `pg_dump`/`pg_restore`. 근거: `product/tests/encryption-served.test.mjs`(2026-12-27 main `0b847b96`, PostgreSQL 17, 8 pass, Vault 키 출처 1건은 Vault가 있는 CI에서만 실행). 제외: MySQL 서빙(시작 거절), owner scope, 클라우드 KMS, 암호화 resource에 대한 durable job과 worker 쓰기 확장의 평문 쓰기(거절). 운영 절차는 [OPERATIONS](OPERATIONS.md)의 SEC-09 절이다.
- FaceReview, FlaskBB, Infisical 전체 포팅의 동등성은 1.0 조건이 아니다. 일부 시나리오만 CI 근거가 있다.

## 공개 count

`release count`는 `sourceAccess`와 `where`가 고른 모집단 중 호출자가 읽을 수 있는 행(원본 `rows read`)만 센다. `sum`·`min`·`max`와 같은 규칙이며 숨은 행이 늘어도 값이 변하지 않는다(fail-closed 기본). `sourceAccess`가 허용한 모든 행을 세려면 `release count public`을 명시해야 한다.

| 상황 | 결과 |
| --- | --- |
| 기본 `count` | 원본 `rows read`를 적용한다. 숨은 행 추가·호출자 `callerFilter`·`input` 탐침으로 숨은 값을 알 수 없다 |
| 원본에 `rows read`가 없는 기본 `count` | 읽을 수 있는 행이 없어 항상 0이다. `DEF.ADVISORY_COUNT_SOURCE_UNREADABLE` **경고** |
| `release count public`, `where` 없음 | `DEF.ADVISORY_PUBLIC_COUNT` **경고**(`--dev-checks` 없이도). 값은 호출자가 읽을 수 없는 행도 센다 |
| `release count public`, `where`가 호출자 `input`을 씀 | `DEF.ADVISORY_PUBLIC_COUNT_INPUT` **경고** |
| 원본에 `rows read`가 있고 `callerFilter read`인 공개 count(또는 다른 집계)에서 `where`가 그 정책을 함의하지 않음 | `DEF.CALLER_FILTER_POLICY_REQUIRED` **오류**. 호출자의 필터로 숨은 행의 값을 한 값씩 셀 수 있기 때문이다 |

기존 정의가 `release count`로 숨은 행까지 세던 값은 이제 읽을 수 있는 행만 센다. 의도한 공개 값은 `release count public`으로 바꾼다. 계약 전문과 이행은 [SDK의 공개 count 계약](SDK.md#public-count-contract-공개-count-계약)에 있다. facts에는 공개 count만 `countScope: "public"`이 더해져 기본 count의 계약 지문은 그대로다.

## 계약 헤더 오류 코드

`x-aip-contract` 헤더가 없거나 맞지 않을 때의 코드는 경로마다 다르다.

| 요청 | 코드 | 확인 |
| --- | --- | --- |
| `/read`, `/apply`(전이·묶음·조합), `/status`에서 헤더 없음 | `WIRE.CONTRACT_REQUIRED` | 실행 |
| 같은 경로에서 소문자 16진수 64자리가 아닌 값(대문자 16진수 포함) | `WIRE.BAD_REQUEST` | 실행 |
| 같은 경로에서 형식은 맞고 서버와 다른 지문 | `WIRE.CONTRACT_MISMATCH` | 실행 |
| object API(`/objects/*`), RAG API(`/rag/*`), 관리형 `/jobs/*`·`/files/*`·`/events/*`·`/messages/*`에서 헤더 없음 | `WIRE.CONTRACT_MISMATCH`(`CONTRACT_REQUIRED`가 아니다) | 실행(인프라가 설정되지 않은 서버에서 헤더를 맞게 주면 `WIRE.NOT_AVAILABLE`이라 헤더 검사가 먼저 실행된다) |
| 쓰기 확장 `/apply`에서 헤더 없음 | `WIRE.CONTRACT_MISMATCH`(`CONTRACT_REQUIRED`가 아니다. 지문을 줬는데 다른 경우도 메시지는 "계약 지문이 필요함"이다) | 실행(`product/tests/semantic-wire-measure.test.mjs`) |

직접 HTTP를 호출하는 클라이언트는 두 코드를 같은 방식으로 처리하면 된다. 서버의 지문을 얻어 헤더에 넣거나 binding을 다시 생성한다. 생성 binding과 SDK는 헤더를 자동으로 보낸다. 이 문서는 1.0의 현재 동작을 기록하며 코드는 바꾸지 않았다.

## 지원하지 않는 것

| 항목 | 상태 |
| --- | --- |
| Windows | Windows는 지원하지 않는다. 지원 target은 Linux x86_64·arm64(glibc 2.34 이상)와 macOS arm64·x86_64 네 개뿐이고, 각 target은 자기 runner에서 설치·업그레이드·sandbox·의존성 검사가 통과하는 동안만 지원이다. 이 목록은 기계가 검사하는 [`platform-matrix.json`](platform-matrix.json)이 원본이며 `product/tests/platform-matrix.test.mjs`가 release 빌드 matrix, INSTALL.md, CI runner와 같은지 확인한다. Windows는 별도 층(`unsupported`)이다. Worker 격리는 Bubblewrap(Linux)과 Seatbelt(macOS)뿐이라 Windows에는 격리 구현이 없고, WSL2에서 Linux 바이너리를 돌리는 것도 검증하지 않았다. 지원 층을 바꾸려면 Windows worker 격리 설계를 정한 창립자 결정과 같은 검사를 통과하는 Windows runner가 필요하다. 요구나 이슈만으로는 바뀌지 않는다 |
| 구버전 클라이언트 동시 지원 | 없다. 정의를 바꿔 배포하면 이전 binding의 호출은 `WIRE.CONTRACT_MISMATCH`로 거부된다([OPERATIONS](OPERATIONS.md#변경-배포와-기존-데이터-이관)) |
| 자동 역방향 migration, 자동 롤백 | 없다. 롤백은 백업 복원이다([릴리스 업그레이드와 롤백](OPERATIONS.md#릴리스-업그레이드와-롤백)) |
| 로그인, 가입, refresh | 기본 출시 묶음의 정식 경로에서는 외부 IdP가 처리한다. 별도 MySQL feature에는 선택적 password/mailbox 기반 `/auth/*` 경로와 auth store 회귀가 있으나, 이 표의 정식 지원 범위 밖이다. [RC33 실제 MySQL/MariaDB auth-store 회귀](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/51580236477/job/159420232866)는 digest·single use 및 refresh 회전을 검증했으며, 실제 외부 mailbox delivery 또는 범용 인증 서버 지원을 뜻하지 않는다 |
| 공개 Docker 이미지 | 없다. 앱 단위로 직접 빌드한다([DOCKER](DOCKER.md)) |

## 2026-12-27 재대조 (`a1251b5a`)

- 이 SHA에서 `AIP 1.0 release gate`(run `52053673549`), `Verify`(`52053734922`), `Operations gaps`(`52053737048`)를 dispatch했다. 결과는 증거 문서 `plan-docs/backend-capability/gate-gaps-2026-12-27-claude.md`에 기록한다. 녹색이 확인되기 전에는 이 표를 현재 SHA의 승인으로 읽지 않는다.
- `macOS platform tests`는 이 SHA에서 성공했다(run `52053738974`). 16행의 macOS 격리 근거는 이전 run `44985825145`(`c86d6902`)에서 이 run으로 갱신된다.
- 마지막 release-gate 실패 원인은 gate workflow가 `jsonschema`를 설치하지 않은 것이었고(`public_declarations_schema_test.py`), `a1251b5a`에서 고쳤다. 제품 코드의 결함이 아니다.
- 독립 검토는 없다. 이 문서는 출시 승인이 아니며 후보 SHA와 artifact 일치는 release-gate 녹색과 독립 검토 후에만 주장한다.

## 이 표의 한계

- 표는 2026-11-21 감사 시점의 근거를 따른다. 이후 코드가 바뀌면 [COMPATIBILITY](../COMPATIBILITY.md)와 [CHANGELOG](../CHANGELOG.md)로 변경을 확인한다.
- 외부 IdP 실계정, 실제 AWS·GCS, macOS Seatbelt 격리는 2026-11-21 감사에서 실행하지 않았다. 이후 Run `44985825145`가 원격 main `c86d69021284d19ebf769d8f53ad41e2d2f89bb3`에서 macOS workflow를 통과했지만, 후보 `c781dbf7`과 최종 Core SHA는 아직 실행 검증하지 않았다. 2026-12-27에는 `a1251b5a`에서 macOS workflow가 다시 성공했다(`52053738974`).
- 1.0 이후의 문법 추가가 기존 `.aip`를 깨지 않는다는 자동 보장 장치(문법 버전 필드, 호환 골든)는 감사에서 확인하지 못했다. 업그레이드 전에는 새 binary로 `aip service check`를 먼저 실행한다.
