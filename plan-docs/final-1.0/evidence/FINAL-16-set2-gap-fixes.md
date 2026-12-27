# FINAL-16 세트 2 후속 결함 처리 (Track M)

원천: [FINAL-16-independent-set2.md](FINAL-16-independent-set2.md)의 "구현자가 보고한 AIP 결함·공백(세트 2에서 새로 나온 것)" 1~7. 구현자의 요구사항·수용 시험·구현은 읽지 않고 이 문서의 결함 설명만 근거로 삼았다. 각 항목을 코드와 실행으로 먼저 재현·확인한 뒤 처리했다. 환경: macOS arm64, PostgreSQL 17(임시, 포트 55840), `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/aip-target-final-d`.

커밋: `c851e00d`(항목 5·6, 항목 1·5의 코드 측), `05665b0a`(항목 2, 문서·항목 1·4·7, 게이트웨이 절). 둘 다 main에 push했다.

| # | 항목 | 판정 | 근거 |
| --- | --- | --- | --- |
| 1 | 바인딩 안 된 subject의 `/capabilities`가 `WIRE.UNAUTHENTICATED` | **의도된 동작**, 문서에 없던 것을 문서화 | 실제 서비스에서 같은 토큰이 `/read`와 `/capabilities`에서 같은 응답이고, 토큰 없는 `/capabilities`는 별개 메시지("capability 탐색은 검증된 세션이 필요함")임을 확인. 호출자는 서명이 맞아도 서버 DB의 `bind`가 정한 actor로만 정해진다(익명으로 낮추지 않음). 문서: `OPERATIONS.md` "인증이 거절될 때", `GETTING-STARTED.md` 3절, `SDK.md` wire 표, `EXECUTION.md`는 기존 서술 유지. 원인 구분은 항목 5로 해결. `05665b0a`, `c851e00d` |
| 2 | window의 Ref partition 미지원 | **추가(additive) 구현**, 지문 불변 | 아래 상세. `05665b0a` |
| 3 | `expose create`에 `internal` 없음 | **구현하지 않음, 결정 필요** | 아래 상세와 "결정이 필요한 것" 1 |
| 4 | guard가 막은 집계는 오류가 아니라 `null` | **의도된 동작**, 문서화 | 행별 집계는 출력 타입이 nullable이고(`CASE WHEN guard THEN 집계 END`) 막히면 `null`, 단독 집계(`/read {aggregate}`)는 `WIRE.ACCESS_DENIED "집계 접근 권한 없음"`. 필드 정책이 가린 값이 `null`인 것과 같은 규칙. 문서: 문법 카드(`access`)와 `spec/definition-syntax.md` 재생성, `SDK.md` "Aggregate authorization contract". 시험 `item 4`. `05665b0a` |
| 5 | 인증 실패 원인 구분 불가 | **구현** | 응답은 계속 일반형(`WIRE.UNAUTHENTICATED "토큰 검증 실패"`, 만료만 `TOKEN_EXPIRED`). 원인 분류 `auth.*`(서명, issuer, audience, 모르는 kid, 헤더 알고리즘·typ·kid, claim 프로필, 만료, 미바인딩, 폐기된 principal, 폐기 이전 발급 토큰, actor 행 없음, 이메일 미검증 등)를 요청 로그 `cause`에 항상 남기고 `developer_diagnostics`에서만 응답에 `cause`+고정 문장 `detail`을 붙인다. 토큰·issuer·subject 값은 로그와 응답에 없다. PostgreSQL·MySQL 경로 모두. 시험 `items 1 and 5`(토큰 9종 × 2 경로 × 운영/개발). `c851e00d` |
| 6 | `ctx.create.bad_value` 메시지에 필드 이름 없음 | **구현** | 범위·길이 초과(`필드 `qty`: 선언한 값 범위 초과(값 1..100)`), 타입 오류, Time 형식, 전이 입력, where 대상 값, 필터·cursor 경계·집계 입력, 쓰기 결과의 범위 검사(검사한 필드 목록), NOT NULL 위반(열 이름) 모두 필드를 말한다. 호출자 값은 메시지에 싣지 않는다. 확장의 `ctx.data.create`도 같은 메시지(`cause: ctx.create.bad_value`, `detail`에 필드). 시험 `item 6`. `c851e00d` |
| 7 | 문서 공백 | **문서화 + 시험** | 아래 상세. `05665b0a` |
| 게이트웨이 | "AIP 앞에 게이트웨이를 두는 경우" | **문서 추가** | `OPERATIONS.md` 같은 이름의 절, `GETTING-STARTED.md` "요구사항에서 기능 찾기" 표에 행 추가. `05665b0a` |

## 항목 2: window의 참조 partition

- **정의 언어.** partition 필드는 `spikes/spike-v1-fixture/src/sema.rs`가 "노출된 비보호 Int·Bool·Text·Date·enum"으로 제한했다. 참조(`Ref`)는 목록에 없었다.
- **생성 SQL.** 계획기(`spikes/spike-v2-read/src/plan/window.rs`)는 partition 필드를 원본 열 그대로 `PARTITION BY`에 쓴다. 참조의 원본 열은 외래 키 id다.
- **위험.** 참조를 `select`로 직접 노출하면 대상 행이 안 보일 때 `null`이 되는 보호 참조다(창시자 결정 O-01). 이를 id로 묶으면 같은 묶음에 속한 행이 같은(숨은) 대상을 가리킨다는 사실이 순번·누적값의 묶음으로 드러난다. 그래서 막혀 있던 것은 우연이 아니라 보호 규칙의 귀결이다.
- **추가한 것.** `expose read`가 `refIds`로 원시 id를 이미 공개한 참조만 partition에 쓸 수 있다. 이미 공개된 값으로 묶는 것이라 새로 드러나는 정보가 없다. 공개하지 않은 참조는 계속 `DEF.UNSUPPORTED`이고 메시지가 `refIds`로 고치는 법을 말한다.
- **지문.** 이 정의 언어 변경은 받아들이는 정의를 늘릴 뿐이다. 기존 정의의 facts, 계약 지문, canonical은 바뀌지 않는다. 확인: `legacy_fingerprint_golden` 1 passed, `canonical_contract` 14 passed(변경 없이).
- **시험.** `product/tests/final16-set2-gaps.test.mjs` `item 2`: refIds 없으면 check 실패, 있으면 실제 서비스에서 프로젝트별 `rowNumber`·누적 `sum`, 다른 사용자 행이 순번·합계에 영향 없음, `partition: {project: "1"}` 동등 조건, 잘못된 id는 필드 이름이 있는 `WIRE.BAD_VALUE`, TS binding의 partition 타입이 `Id<"Project">`. `spike-v2-read` `window` 2 passed.
- **MySQL과 Python.** MySQL planner는 같은 코드 경로(`Dialect::MySql`)를 쓰지만 MySQL 라이브 시험(`crates/aip-service/tests/mysql_window_read.rs`는 `--ignored`, 실행 중인 MySQL이 필요)은 실행하지 않았다. 확인 필요. Python binding은 생성만 확인(partition 값을 `Any`로 받고 `Ref` 타입 설명자 생성)했고 Python 호출 시험은 하지 않았다.

## 항목 3: `expose create`의 `internal` (구현하지 않음)

- **현재.** `expose apply`와 쓰기 `extension`에는 `internal`이 있다. `expose create`에는 없어서, 확장·job만 만들 행(이력, 알림)을 만들려면 `expose create`를 선언해야 하고, 그 `allow`는 호출자가 만족할 수 있는 조건이어야 한다(확장의 `ctx.data.create`도 호출자 정책으로 실행된다). 즉 그 행의 공개 create 경로가 함께 열린다. 우회로는 전이의 `create` 효과(`expose create` 없이 같은 transaction에서 행을 만든다)다.
- **판단.** 가능은 하지만 작은 변경이 아니다. 접점이 파서, sema facts(`exposeCreate.internal`, 참일 때만 내보내면 기존 지문은 불변), v3-write의 create·bundle·compose·upsert 경로 다섯 곳(`WIRE.NOT_EXPOSED`로 공개 호출 거절 + 확장·job만 허용하는 `Knobs.internal`), MySQL 쓰기 어댑터(`crates/aip-migrate/src/mysql_write.rs`), v5-sdk binding·python·canonical·공개 카탈로그의 제외 필터, `crates/aip-service`, 문법 카드다. 한 곳이라도 빠지면 "내부"라고 표시한 create가 공개 wire에서 열리는 보안 결함이 된다. 이는 공개 DSL 확장이면서 인가 모델 경계를 건드리므로, 승인 없이 넣지 않았다(COMMON-BRIEF: 공개 DSL·인가 모델 변경은 설계·시험까지만 진행하고 결정 요청).
- **권고.** 1.0에는 넣지 않고 "1.0 밖 후보"로 둔다. 필요하면 별도 설계 문서에서 PostgreSQL·MySQL·binding·canonical 접점을 한 번에 시험하는 형태(예: `expose create ... internal`)로 시작한다. 1.0 사용자에게는 전이 `create` 효과 우회를 안내한다(`LIMITS.md`의 해당 절은 이번에 건드리지 않았다. 확인 필요: 효과 create가 모든 어댑터에서 같은 allow 규칙을 쓰는지).

## 항목 7: 문서

- `developer_diagnostics`: `service.json`의 **최상위** 키이며 `workers` 안에 쓰면 알 수 없는 키로 거절된다(`Workers`가 `deny_unknown_fields`). `MANAGED-EXECUTION.md` "서비스 설정"에 위치를 보이는 예제를 추가하고, 인증 거절에도 적용됨을 적었다. 코드 주석(`crates/aip-service/src/lib.rs`)도 맞췄다.
- `ctx.data.read`와 `id.eq`: `MANAGED-EXECUTION.md`에 id로 찾으려면 `expose read ... filter id.eq`가 필요하다는 항, 실패 시 `WIRE.FILTER_NOT_ALLOWED`와 `cause ctx.read.filter_not_exposed`.
- `after` 커서 형식: 키는 요청 `sort`의 필드 전부와 `id`. 모자라거나 남으면 `WIRE.BAD_CURSOR`. `SDK.md`와 `MANAGED-EXECUTION.md`. 시험 `item 7`(sort+`after`로 다음 쪽, 키 불일치 거절).
- `limit` > `budget rows`: `WIRE.ROWS_EXCEEDED`("limit 4 > budget rows 3"), 생략하면 `rows`. 문법 카드 `budget rows`와 `SDK.md`. 같은 시험.
- 사용자마다 토큰 만들기: `GETTING-STARTED.md` "시험에서 사용자마다 토큰 만들기". `dev-jwt.mjs`를 같은 `--dir`로 여러 번 부르는 방법과, Node 내장 모듈만 쓰는 서명 예제(키 생성, JWKS 파일, `at+jwt` 헤더, claim). 시험 `item 7`이 이 예제를 **문서에서 꺼내 그대로 실행**하고, 그 JWKS와 토큰으로 실제 서비스에서 사용자별 행이 나뉘는지, 만료 토큰이 `TOKEN_EXPIRED`인지 본다(문서가 바뀌면 시험이 깨진다).
- 게이트웨이 절: 기능 매트릭스가 HTTP-01·02·03·07을 "5 외부 앱 조합 필요"로 분류한 것과 어긋나지 않게 "제품 기능이 아니라 조합 방법"으로 썼다. 게이트웨이가 맡는 것(경로·오류 모양 변환, 다중 인증→사용자별 베어러 토큰, 동기 webhook 응답, 업무 규격 외부 발송)과 AIP가 맡는 것(정의의 규칙·정책·멱등·outbox·job), 권장 구조, 멱등 key·`x-aip-contract`·`retry` 처리, 하지 않는 것(OpenAPI 생성 등 제품이 제공하지 않음)을 적었다. `SUPPORT.md`와 `LEDGER.md`는 수정하지 않았다(`SUPPORT.md`에는 이 분류가 없고 분류는 `plan-docs/final-1.0/matrix/feature-matrix.md`에 있다).

## 실행한 검증

| 명령 | 결과 |
| --- | --- |
| `node --test product/tests/final16-set2-gaps.test.mjs` (`AIP_BIN`=새 binary, PG17) | tests 7, pass 7, fail 0 |
| `node --test product/tests/doc-drift.test.mjs` | tests 7, pass 7, fail 0 |
| `node --test product/tests/doc-aip-examples.test.mjs` | tests 5, pass 5, fail 0 |
| `python3 tools/doccheck.py` | 24 aip blocks checked, 0 finding(s) |
| `python3 tools/feature_catalog_doc.py current` | `product/FEATURE-CATALOG.md is current` |
| `cargo test` spike-v1-fixture(전체) / spike-v2-read(전체) / spike-v3-write(전체) / spike-v5-sdk(전체, `legacy_fingerprint_golden`·`canonical_contract` 포함) | 334 / 196 / 148 / 124 passed, 0 failed |
| spike-v6-transport `wire_codes`, `error_body`, `product_auth`, `v8_auth` | 17 passed(합계), 0 failed. 전체 lib는 이전 단계에서 230 passed |
| `cargo test -p aip-auth` | 46 passed(33+2+11), 0 failed |
| `cargo test -p aip-service --lib` | 108 passed |
| `cargo check -p aip-service --features mysql` | Finished(컴파일만) |
| `cargo fmt --check` (aip-auth, aip-service, spike-v1-fixture, spike-v6-transport) | 차이 없음 |

지문 golden은 파일을 갱신하지 않고 그대로 통과했다. `spec/wire-errors.md`(`WIRE.UNAUTHENTICATED` 설명)와 `spec/definition-syntax.md`(문법 카드)만 생성기로 재생성했고, 변경은 해당 문장뿐이다.

## 실행하지 않은 검증

- MySQL 라이브 시험(window 참조 partition, MySQL 인증 `auth.*` 원인, MySQL 쓰기 필드명 메시지): 실행 중인 MySQL 8.4가 필요해 돌리지 않았다. 다른 트랙의 컨테이너는 쓰지 않았다. MySQL 경로는 컴파일만 확인했다.
- 전체 workspace 시험과 금지된 워크플로(`release-candidate.yml` 등): 실행하지 않았다.
- Python SDK로 참조 partition window 호출, Linux 경로: 실행하지 않았다. 확인 필요.
- `spike-v6-transport` 전체 통합 시험은 일부(위 4개 + 이전 단계의 `read_extension_diagnostics_http`, `write_extension_dx_http`, `v6_e2e`)만 실행했다.

## 결정이 필요한 것(권고 포함)

1. **`expose create ... internal`(항목 3).** 위 판단대로 1.0 밖 후보를 권고한다. 넣기로 하면 PostgreSQL·MySQL·binding·canonical·카탈로그 접점을 한 번에 다루는 별도 작업이 필요하다. 참일 때만 facts에 내보내면 기존 지문은 불변이다.
2. **참조 partition(항목 2)의 공개 DSL 확장 승인.** 받아들이는 정의만 늘고 기존 지문은 불변이라 구현까지 했다. 공개 DSL 확장으로 보아 승인이 필요하면 `sema.rs`의 한 분기(`Ty::Ref(_)` 허용)와 시험·문서를 되돌리면 된다. 권고: 유지.
3. **SUPPORT.md·LEDGER.md 갱신 제안(수정하지 않음).** LEDGER의 M 행은 처리 완료로 바꾸고 비고에 위 결정 1을 적는다. SUPPORT의 지원 범위 표에 "AIP 앞 게이트웨이 조합(`OPERATIONS.md`)" 링크와 "윈도우 참조 partition은 `refIds` 공개 참조만"을 한 줄씩 더하는 것을 권한다.

## 남은 일

- 항목 3의 결정 뒤 구현 여부.
- MySQL 라이브 시험 한 번(`mysql_window_read`, MySQL 인증 `auth.*` 원인).
