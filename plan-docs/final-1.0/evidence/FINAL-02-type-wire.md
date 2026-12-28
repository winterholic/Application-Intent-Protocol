# FINAL-02 선언 언어, 타입, Wire 호환성

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Track A, 2026-12-27. 세 층(서버 검증, 생성 TypeScript client, 생성 Python client)이 같은 타입을 같은 의미로 읽는지 같은 값 표로 대조했다. 값 검증에서는 **실제 불일치를 찾지 못했다.** 실제로 확인된 불일치는 타입 표기 하나(Time·Url 생성)이고 지문 값을 바꿔야 해서 `BLOCKED_DECISION`으로 남긴다. 호환성 장치가 없던 두 곳(1.x 선언 언어 호환 골든, 오류 레지스트리의 의미 고정)에는 시험을 더했다.

## 1. 다섯 작성 형식의 의미 동등성

`.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`가 같은 의미를 내는지를 기존 골든을 재사용해 확인하고, 모든 타입을 쓰는 새 fixture로 보강했다.

| 근거 | 내용 | 결과 |
| --- | --- | --- |
| 기존 `spikes/spike-v1-fixture/tests/{v1.rs, string_literals.rs, scalar_types.rs}` | 다섯 형식의 facts digest를 서로 비교 | 기존 시험 그대로 통과(전체 `cargo test`) |
| 새 fixture `spikes/spike-v5-sdk/tests/fixtures/contract/wire-types.{aip,e.ts,e.py,h.ts,h.py}` | Uuid, Date, Time, Email, Url, Int(범위), Decimal(12,2)와 (6,4)?, Bool, enum, Text?, Int64, Float, `List(Text,4)`, `List(Bool,2)?`, `Record(...)`, Json?를 모두 쓴다 | 다섯 형식의 실행 digest가 같다(`25b2f0ff…`) |
| `five_authoring_forms_share_one_canonical_contract` | `wire-types`와 `recruitment`를 다섯 형식으로 읽어 정본 계약을 비교. 2개 wire, 3개 범위 | 모두 같음 |

설계 메모: 호출 입력의 필드 **선언 순서**는 지금 facts 배열 순서라서 실행 digest에 들어간다(순서만 다른 정의는 다른 배포로 읽힌다). 다섯 형식은 같은 순서로 써야 같다. 정본 계약은 순서와 무관하다(FINAL-01).

## 2. 타입 의미 대조: DSL, facts, planner, runtime, SDK

### 방법

`spikes/spike-v6-transport/tests/wire_value_parity.rs`가 값 169개를 세 판정기에 같은 JSON **텍스트**로 넣는다. 각 언어가 자기 파서로 읽으므로 파서 차이도 잡힌다.

- 서버: `spike_v4_worker::validate_record`(입력)와 `validate_output_record`(출력). 이 함수들이 operation과 확장의 입출력 값을 검사한다.
- TypeScript: 생성 client가 쓰는 `validScalar`(`spikes/spike-v6-transport/client/transport.ts`), node로 실행.
- Python: 생성 client가 쓰는 `aip_sdk._operation_scalar`, python3로 실행.

세 판정기가 받는 descriptor는 생성기가 binding에 쓰는 `operation_descriptors(facts)`와 같다. 그래서 불일치가 있다면 DSL → facts → descriptor → SDK 사이의 진짜 어긋남이다. 입력이 허용되지 않는 타입(Int64, Float)은 출력만 비교한다.

대상: Bool, Int(범위 포함), Int64, Float, Decimal(정밀도·소수 자릿수 경계), Text(NUL, 짝 없는 surrogate, 범위를 스칼라 값 수로 셈), Url, Email(유니코드 공백 포함), Date(윤년, 0000년), Time(윤초, 소문자 `t`·`z`, 빈 소수부), Uuid(대문자, 괄호), Id(두 wire, 선행 0, 전각·아랍 숫자), enum, Json(큰 정수, `1e400`), `List`, `Record`(선택 키 생략, null, 추가 키), 각 타입의 nullable.

### 결과

169개 중 **불일치 0**(서버 입력, 서버 출력, TS, Python이 모두 기대와 같다). 예외 하나만 있다.

| 값 | 서버 | TS | Python | 설명 |
| --- | --- | --- | --- | --- |
| Id(safe-number wire)에 `5.0` | 거부 | 수용 | 거부 | JavaScript의 `JSON.parse`는 `5.0`을 `5`와 구분하지 못한다. 서버는 `5`만 보내고 `JSON.stringify`는 `5.0`을 쓰지 않으므로 실제 교환에서는 이 철자가 오지 않는다. 시험에 `JsNumberForm`으로 고정했다 |

### 질문별 답

- **Int64는 JS number로 정밀도를 잃는가.** 아니다. Int64는 정규 10진 문자열이다(선행 0, `-0`, `+1`, 공백, 소수점, 범위 밖 `9223372036854775808` 모두 세 판정기가 거부, 숫자로 보낸 `5`와 `9007199254740993`도 거부).
- **Int는 큰 값에서 어떻게 되나.** `Int`는 안전 정수 범위(±(2^53−1))를 넘으면 **서버도** 입출력에서 거부한다(`9007199254740992`, `9223372036854775807`, `List(Int,8)`의 큰 원소). TS와 Python과 서버가 같은 경계다. 범위를 쓰지 않은 resource 필드의 `Int`는 DB의 int64를 서버가 정확히 돌려주고 TS가 `CLIENT.PROTOCOL_ERROR`로 거부하는 문서화된 한계(`product/LIMITS.md` E11, `DEF.ADVISORY_INT_JS_PRECISION`)가 따로 있다. 이 한계는 손실을 조용히 넘기지 않고 닫힌 채 실패한다. `JSON.parse`가 `9007199254740993`을 `9007199254740992`로 바꿔도 결과는 항상 안전 정수가 아니므로 거부된다.
- **Decimal 문자열 표현.** 정규 형식만 받는다. 소수 자릿수가 선언보다 길면(`"1.500"`) 거부, 짧으면(`"1.5"`) 수용, 지수·선행 점·끝 점·`+`·선행 0·공백·JSON 숫자는 거부한다. 정수부는 `precision - scale`자리까지다(`"10000000000.00"`은 `Decimal(12,2)`에서 거부). 정밀도 38까지 확인했다. 세 판정기가 같다.
- **Float.** 유한한 binary64 JSON 숫자만. `1e400`, `NaN`, `Infinity`는 세 판정기 모두 거부, 문자열 `"1.5"`도 거부.
- **nullable과 missing.** 입력과 출력 모두 선언된 키가 전부 있어야 한다. nullable은 `null`로 표현하고 키를 빼면 거부된다(서버 `선언된 키가 없음`, TS의 키 개수·존재 검사, Python의 `value.keys() != fields.keys()`). Record의 `note?:`처럼 선택 키(`optional`)만 생략할 수 있고 `null`도 허용된다. 쓰기의 patch는 생략(유지)과 `null`(비움)을 구분한다(`product/tests/sdk-contract-semantics.test.mjs`의 n01–n08, 이번에 PG17에서 다시 실행해 통과).
- **UUID.** 소문자 정규형만. 대문자, 하이픈 없음, 중괄호, 짧은 값, 숫자는 세 판정기가 거부한다.
- **List.** 상한 초과, null 원소, 다른 타입 원소, 배열 아님, null 모두 같은 판정. 원소 `Text`의 NUL도 거부한다.
- **Record.** 필수 키 누락, 추가 키, null 멤버, 타입이 다른 멤버, null Record(non-null), 빈 객체, 배열을 같게 판정한다. 중첩 깊이 상한은 descriptor 검증이 지킨다.
- **Text 범위.** 길이는 유니코드 스칼라 값 수이고 바이트나 UTF-16 단위가 아니다(`Text(1..1)`에 이모지 하나는 통과, `e` + 결합 부호는 두 개로 세어 거부). 세 판정기가 같다.

### 실제로 확인한 불일치: 생성 타입의 Time·Url

| 층 | 생성(create)에서 Time·Url 필드 |
| --- | --- |
| 서버 | **수용한다.** `spikes/spike-v6-transport/tests/create_time_url_http.rs`가 실제 HTTP와 PG17에서 `expose create`의 Url과 Time(`+09:00` 오프셋은 UTC로 저장)을 받고, 불가능한 시각 `2026-02-30T00:00:00Z`는 `WIRE.BAD_VALUE`로 거부함을 확인했다 |
| 생성 Python 타입 | `str`로 받는다 |
| 생성 TypeScript 타입 | `never`(`create_value_type`, 커밋 `01767f55`부터). `product/SDK.md`가 "create는 Url·Time 필드를 받지 않는다"고 적어 두었지만 서버는 받는다 |

TS 쪽을 서버와 맞추려면 `create_value_type`의 `never` 분기를 지워야 하고, 그러면 **Time·Url 필드를 create에 노출한 정의의 TS 모듈 텍스트, 곧 기존 공개 지문이 바뀐다.** 이 작업의 제한(공개 지문 값 불변)과 충돌하므로 고치지 않았다. 영향 범위는 그 분기를 임시로 지우고 지문 골든을 다시 만들어 세었다(커밋하지 않고 되돌렸다). 저장소의 정의 142개 중 8개의 공개 지문이 바뀐다. 이 시험용 fixture 2개를 빼면 6개이고, 그중에는 `verification/1.0-consumers/apps/taskshare/app.aip`와 [historical source retired]가 있다. 현재 시험은 서버의 실제 동작(`create_time_url_http`)과 정본 모델의 `acceptsValue:false`로 이 차이를 사실로 고정한다.

## 3. 오류 코드 레지스트리와 재시도·복구 의미

`spec/wire-errors.md`는 `wire_codes.rs`에서 생성되고 기존 시험(`tests/wire_codes.rs`)이 "발생하는 모든 코드가 항목을 가진다", "죽은 항목이 없다", 글자 형식을 고정한다. 부족했던 것은 **클라이언트와 job 엔진이 코드를 어떻게 다루는지가 레지스트리와 맞는지**였다. `product/tests/wire-error-retry-parity.test.mjs`(DB 없음)가 이를 고정한다.

| 확인 | 결과 |
| --- | --- |
| TS와 Python SDK의 "미확정 쓰기"(`UNSETTLED`: `COMMIT_UNKNOWN`, `INTERNAL`, `ENCRYPTION_CORRUPTED`)와 "실행 전 거부"(`NOT_EXECUTED`, 20개) 집합이 같다 | 같다 |
| SDK가 분류하는 코드는 모두 레지스트리에 있다 | 있다 |
| "실행 전 거부"로 다루는 코드는 레지스트리의 `retry`가 `check-first`(결과 불명)가 아니다 | 맞다. `WIRE.CONFLICT`는 class가 `outcome`이지만 트랜잭션 전체가 롤백되므로 `retry later`로 정당하다(class 표는 "불명이거나 충돌"을 함께 담는다) |
| 미확정 쓰기 코드의 항목은 멱등 키를 유지하라고 적었다 | 적었다. `ENCRYPTION_CORRUPTED`는 `retry never`이지만 SDK는 미확정으로 취급(키 유지)하며, 항목이 "원래 키와 요청을 보존하고 결과가 정리되기 전에 대체 요청을 보내지 말라"고 적어 일치한다 |
| job 엔진이 스스로 재시도하는 코드(`WORKER_FAILED`, `DB_UNAVAILABLE`, `RETRY_LATER`)는 레지스트리에서 `later`다. `EXTENSION_ERROR`는 운영자가 켠 job만 재시도하고 레지스트리는 `never`다 | 맞다 |
| 1.0 레지스트리는 늘기만 한다(COMPATIBILITY.md: 삭제와 의미 변경은 protocol major) | 시험이 없었다. 142개 코드의 class와 retry를 `product/tests/fixtures/wire-error-codes-1.0.json`에 고정하고, 삭제 또는 class·retry 변경이면 실패하게 했다(추가는 허용) |

불일치는 찾지 못했다. 미확정·실행 전 분류는 두 SDK가 코드에 각자 복사해 갖고 있으므로 한쪽만 고치면 어긋난다. 위 시험이 그 복사본의 일치를 지키는 유일한 장치다. 서버가 같은 분류를 단일 원천에서 내려주는 설계는 이번 범위 밖이다.

## 4. 선언 언어 버전과 1.x 호환 정책 검토(COMPATIBILITY.md)

| 항목 | 확인한 것 | 결과 |
| --- | --- | --- |
| 선언 언어의 버전 표지 | 정의 문법에는 버전 필드가 없다. 표지는 protocol(`aip-protocol/1.0`), Core IR(`aip-core/0.11`), 앱 매니페스트, 패키지 형식, 계약 지문뿐이다. 제품 경로(`aip service`)는 Core IR이 아니라 facts digest로 배포를 구분한다 | 문법 버전 필드는 없다 |
| 1.x에서 문법 추가가 기존 정의를 깨지 않는다는 장치 | `product/SUPPORT.md`가 "자동 보장 장치(문법 버전 필드, 호환 골든)는 확인하지 못했다"고 적었다 | **호환 골든을 더했다.** `spikes/spike-v5-sdk/tests/language_compat_golden.rs`: 저장소의 `.aip` 142개를 소스 텍스트 SHA-256을 키로 실행 digest를 고정한다. 소스가 같은데 digest가 달라지면 실패한다(배포된 모든 복사본이 "변경됨"으로 읽히는 변경). 소스가 바뀌거나 새 정의가 생기면 비교하지 않으므로 다른 트랙의 fixture 변경은 막지 않는다 |
| "같은 지문이 같은 정책을 뜻하지 않는다" | 정책 변경이 지문과 정본 모두 그대로이고 실행 digest만 바꾸는지 | 맞다(FINAL-01 1절) |
| "전이의 수정 허용 목록·기대 조건·입력 타입·nullable·range는 지문에 들어간다" | `patch`·`expect`·`input` 범위 변경의 지문 이동 | 맞다. 단 `to` 식, `allow`·`from`은 지문에 없다(실행 digest만). 문서의 "range"는 전이 입력과 호출 입력에 한하고, **생성 전용 필드의 범위와 확장 입출력의 범위, 일부 signal 페이로드는 지문에 없다**(FINAL-01의 거짓 음성). 문서 문장을 이렇게 좁혀 읽어야 한다 |
| "계약 지문은 `aip-protocol/1.0` 문자열에서 만들어지지 않는다" | 지문 입력(생성 TS 모듈)에 protocol 문자열이 있는지 | 없다. `spike-v5-sdk/src`에 `aip-protocol` 문자열이 없고 골든 141개가 protocol 변경 뒤에도 같다 |
| "오류 코드 추가는 minor, 삭제는 major" | 자동 장치 | 위 3절의 새 고정 시험 |
| "같은 major 안에서는 선택 필드 추가만" | 응답 필드 | 이번 범위에서는 계약 문서 필드를 바꾼 것이 없다 |

결정 후보(진행하지 않음): 문법 버전 필드를 정의에 도입할지. 도입하면 facts와 실행 digest가 바뀌므로 호환 골든의 대상이다. 권고: 1.0에서는 도입하지 않고 위 골든이 "같은 소스는 같은 digest"를 지키게 한다. 새 문법은 지금처럼 기존 정의의 출력이 불변인 추가만 허용하고, 필요해지면 `1.1` 표지를 별도 결정으로 둔다.

## 5. 실행한 명령과 결과

환경: `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/aip-target-final-a`, PostgreSQL 17 포트 55710, node v26.9.0.

- `cargo test --test wire_value_parity`(`spikes/spike-v6-transport`): 1 passed(169개 값, 서버·TS·Python).
- `cargo test --features test-db --test create_time_url_http`: 1 passed.
- `node --test product/tests/wire-error-retry-parity.test.mjs`: 8 pass, 0 fail.
- `cargo test --test language_compat_golden --test canonical_golden --test legacy_fingerprint_golden`(`spikes/spike-v5-sdk`): 각 1·2·1 passed.
- `node --test --test-concurrency=1 product/tests/sdk-contract-semantics.test.mjs`(`aip-cli` 빌드 뒤, PG17): 5 pass, 0 fail(nullable, Decimal, Uuid, 입력 산술, refs, compose, 쓰기 확장, 응답 유실 복구, 계약 지문 불일치를 TS와 Python에서 같은 순서로 실행).

## 5.1 Time·Url 생성 타입: 결정과 1.x에서 고칠 때의 영향

결정(2026-12-27): 지문 불변을 우선해 **고치지 않는다.** `product/SDK.md`의 한계 행을 정확한 문장으로 고쳤다(TS create 값 타입은 `never`, 서버와 Python은 받음, 타입 표기일 뿐 런타임 검사가 아님, `as never` 필요).

1.x에서 고칠 경우의 영향: `create_value_type`의 `never` 분기를 지우면 정의 8개의 공개 지문이 바뀐다(저장소 `.aip` 142개를 기준으로 분기를 임시로 지우고 지문 골든을 다시 만들어 센 값. 되돌렸다).

- `plan-docs/backend-capability/app01-computed-native-seam/seam.aip`
- `plan-docs/backend-capability/app01-dynamic-native-mint-reference/fixture.aip`
- [historical source retired]
- [historical source retired]
- [historical source retired]
- `verification/1.0-consumers/apps/taskshare/app.aip`
- 이 작업의 시험 fixture 2개(`wire-types.aip`, `wire-types.reordered.aip`)

영향받는 정의의 배포 데이터에서는 `aip_jobs.contract_digest`가 all-extensions 지문이라(FINAL-01 6절) 지문이 바뀌면 큐의 job과 멱등 키가 같은 문제를 겪는다. 고치려면 해당 정의를 쓰는 배포에서 큐를 비우고 binding을 다시 만들어야 한다.

## 6. 결정 필요

1. (결정 완료, 위 5.1: 고치지 않음) **TS create 타입의 Time·Url `never`**를 서버와 Python에 맞출지(`create_value_type`의 `never` 분기 삭제). 맞추면 해당 정의의 공개 지문이 바뀐다. 권고: 지문이 바뀌는 정의가 거의 없는 지금(GA 전) 한 번에 바꾸고 골든을 다시 만들거나, 바꾸지 않고 `product/SDK.md`의 "create는 Url·Time 필드를 받지 않는다"를 "TS 타입이 `never`이며 서버는 받는다. 값은 `as never` 변환 없이는 쓸 수 없다"로 고친다. 지문 불변 원칙이 우선이면 후자.
2. **문법 버전 필드 도입 여부**(위 4절). 권고: 도입하지 않음.

## 7. 다른 트랙 파일

이번 FINAL-02 변경은 시험, fixture, 문서만이다. `spikes/spike-v6-transport/tests/` 아래에 새 시험 파일 둘을 더했고(`src/`는 건드리지 않았다), `product/tests/` 아래에 시험과 고정 fixture를 더했다.

## 8. 남은 일

- Time·Url 생성 타입 결정 후 수정.
- `legacy` Id wire의 TS(number)와 Python(str) 표기 차이는 제품 CLI에서 닿지 않아(`Wire`는 `safe`, `decimal`만) 조사하지 않았다(`확인 필요`).
- MySQL 경로의 값 대조는 하지 않았다(1.0 지원 범위 밖).
