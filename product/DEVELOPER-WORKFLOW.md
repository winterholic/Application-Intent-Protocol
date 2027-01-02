# 개발자 및 AI 에이전트 작업 루프

현재 제품 CLI의 local author tooling 사용 예시. 새 서버 기능이나 배포 허용을 뜻하지 않는다. `aip --version --verbose`로 build SHA를 확인하고 [INSTALL](INSTALL.md)의 방법으로 같은 revision의 CLI와 SDK를 준비한다.

## 작성 형식 고르기

처음 정의를 만들 때는 독립 `.aip` 파일과 [작성 카드](../spec/definition-syntax.md)부터 시작하는 것이 간단하다. 이미 TS/Python 파일 안에 선언을 두는 프로젝트라면 같은 DSL을 내장 리터럴로 표현하거나, H 형식의 정형 데이터 리터럴을 선택할 수 있다. 다섯 형식의 대표 요구별 실제 비교와 전체 실행 예제는 [작성 복잡도 감사](../plan-docs/1.0-product-standard/evidence/LANG-04-ordinary-forms/README.md)에 있다.

| 파일 | 필요한 선언 경계 |
| --- | --- |
| `.aip` | 독립 DSL, import 없이 작성 |
| `.e.ts` | `import { aip } from "@aip/define";` 뒤 `export const app = aip` 템플릿 리터럴 |
| `.e.py` | `from aip.define import aip` 뒤 `definition = aip("""...""")` |
| `.h.ts` | `import { define } from "@aip/define";` 뒤 `export const app = define({...});` |
| `.h.py` | `from aip.define import define` 뒤 `definition = define({...})` |

E의 본문은 같은 DSL이다. H는 `resources`, `fields`, `rows`, `read` 등 정형 키와 값으로 같은 의미를 쓴다. H에서 타입과 조건식은 문자열 리터럴이다. 호스트 코드를 실행하는 API나 임의 JS/Python 표현식이 아니다. 각 형식의 선언은 CLI가 직접 읽고 검사한다. 형식만 바꿀 때는 `aip service diff new.h.ts --against old.aip --wire decimal --canonical`로 실행 digest 및 계약 지문 유지 여부를 확인한다. 별도 DB 실행을 뜻하지 않는다.

### 조합과 부분 수정: 다섯 작성 형식 비교

[Parcel 작성 예제](examples/parcel-authoring/README.md)에서 같은 일반 요구를 독립 DSL과 H 리터럴로 작성하고, E·H의 TypeScript/Python 형식을 포함한 다섯 형식의 `check`·`diff`·SDK 생성을 실제 CLI로 비교한다. nullable note 부분 수정, 최대 두 행의 고정 전이 조합, 수정과 조합을 하나의 atomic 요청으로 묶는 예까지 그대로 실행할 수 있다. 사용한 형식만 달라지면 실행 digest와 계약 지문이 같아야 한다. 실제 DB 쓰기나 배포 검증은 아니다.

## 통합 로컬 작성 kit (author-kit)

반복 개발 중에는 app-package의 빌드·운영 manifest·extension 파일 요구를 갖출 필요가 없다. 같은 제품 CLI의 check/catalog/gen/explain을 연결하는 로컬 작성 명령으로, 기존 명령 각각을 수동 실행하지 않고 작성자용 JSON과 실제 생성 binding을 한 작업공간에 준비한다. 새로운 DSL, 기본값, planner 또는 SDK 생성기는 아니다.

```sh
node product/tools/author-kit.mjs product/examples/calibration-authoring/app.aip \
  --out ./calibration-kit --wire decimal --helpers aggregate,write,compose \
  --requests product/examples/author-kit/cases-decimal.json
```

- 기본 kit: 현재 check, author/public/canonical catalog, 기존 전체 TypeScript/Python binding과 각각의 CLI 결과. `--wire decimal|safe`의 default는 기존 decimal이다. `--aip PATH` 또는 `AIP_BIN`으로 같은 revision의 CLI를 선택한다. output은 부모 디렉토리가 존재하는 새 디렉토리여야 한다. 선택된 CLI 실행 파일은 호출자가 제공하는 도구이며 kit의 계약 지문 일치 검사는 설치본·정식 release provenance를 인증하지 않는다. 위 예제는 기존 수동 19개 명령(check/catalog 4 + request catalog 2 + binding/helper gen 8 + explain 5)을 하나의 진입점으로 연결한다. 내부 compiler 호출 역시 19개이며 실행 시간·토큰 절감은 실측 전 주장하지 않는다.
- `--helpers aggregate,write,compose,window`에서 필요한 것만 명시한다. Aggregate/write는 기존 request catalog와 양쪽 typed sidecar, compose는 양쪽 typed sidecar, window는 기존 Python-only sidecar다. 기존 전체 binding 및 공개 지문은 변경하지 않는다. 지원되지 않는 선택형 helper는 실패로 기록한다.
- `--requests CASES.json`은 `aip-author-kit-requests/1`의 1~32개 독립 named case를 받는다. 각 case는 `name`, `kind`(read/write/operation/extension), manifest 디렉토리 내부의 상대 `file`을 갖는다. Read에는 명시적인 `now`, operation/extension에는 기존 선언의 `member`가 필요하다. 요청 파일은 1 MiB 이하이고 원래 바이트를 기존 stdin 검사에 전달한다. 요청 값/정책을 새로 추론하지 않으며 입력 파일 자체는 복사하지 않는다.
- `index.json`은 원본 파일 SHA, execution digest, 기존 full/read-only fingerprint, wire, 파일별 bytes/SHA, 각 case의 실제 구조 검사 결과, 실패 코드/stage와 `ok`를 준다. compiler 출력과 generated binding을 복제 구현하지 않고 원래 바이트 그대로 보존한다. source 변경이나 실패가 발생하면 incomplete 및 nonzero; 기존 output을 덮어쓰지 않는다. 오류의 원문/입력값은 자동 출력하지 않으므로 자세한 진단은 해당 기존 CLI 명령에서 확인한다.
- 정의에 선언된 기능과 입력 모양의 로컬 검사만 한다. `executed/authorizationChecked/deploymentChecked/adapterChecked/costMeasured:false`; 실제 DB·worker·provider·권한·배포 검사는 기존 경로를 따른다. 운영 패키지에는 기존 app-package를 사용한다.

### 실패한 작성 사례의 정적 복구 가이드 (선택형)

기본 kit의 실패 기록은 stage와 최상위 코드만 남기므로, 정의 검사가 `DEF.INVALID_DEFINITION`으로 거부되면 개별 원인을 확인하기 위해 check를 다시 실행하고 각 코드를 explain-code로 찾아야 한다. 여러 요청이 실패할 때도 같은 코드 조회를 반복한다. `--repair-guide`를 명시하면 같은 선택된 CLI의 기존 진단 레지스트리를 이용하여 이 반복을 한 번의 kit 실행으로 연결한다.

```sh
node product/tools/author-kit.mjs app.aip --out ./repair-kit \
  --wire decimal --requests cases.json --repair-guide
```

- `repair-guide.json` (`aip-author-kit-repair-guide/1`)의 `records`는 실제 stage/refusal, 정의 하위 오류 및 check advisory의 코드와 있는 경우 줄·열을 보존한다. `entries`는 중복 코드를 한 번만 `aip explain-code CODE --json`에서 찾아 정확히 같은 코드의 정적 설명/수정 지침만 취한다. 오래된 별칭, 미등록/조회 실패, 제한에 걸린 코드는 추측하지 않는다.
- 원본 오류의 메시지·help·scope·reason, 입력값, stderr 또는 provider 응답을 새 가이드에 복사하지 않는다. `registryGuidanceOnly:true`는 레지스트리의 분류(예: retry)가 실제 요청 재시도 승인이나 권한 확인을 뜻하지 않음을 명시한다. 수정을 자동 적용하지 않는다.
- 최대 256개 기록/32개 고유 코드 조회, 개별 조회 5초 및 전체 조회 계획 30초 제한(진행 중인 마지막 호출은 개별 제한까지). `truncated:true`(제한), `malformed:true`(예상 진단 배열·항목 형식 오류) 또는 `complete:false`면 가이드에 수록되지 않은 항목을 기존 직접 CLI에서 확인한다. 가이드의 complete는 로컬 정의/요청 성공과 독립이며 `index.ok`와 종료 코드는 기존 실제 검사 결과를 유지한다. 원본 변경 시 kit는 incomplete다.
- 이 flag가 없는 기존 정상 kit의 파일 및 index 형식은 그대로다. 설치 artifact에 포함된 동일 author-kit에서도 선택 가능하다. 지정한 CLI 자체가 신뢰할 수 있는 제품 binary인지 확인하는 기존 호출자 책임은 유지하며 별도 registry나 새 public 문법은 없다.

[Calibration 실제 다섯 요청 예제 및 생성 helper 사용법](examples/author-kit/README.md)을 참고한다. `node --test product/tests/author-kit.test.mjs`는 빌드된 CLI로 decimal/safe 결과를 각각 직접 CLI 호출과 비교한다. 기존 서브커맨드·생성 및 native 검수를 대체하지 않는다.

### Worker 구현의 로컬 타입 작성 (선택형, ABI1)

일반 호출자 binding과 별개로, 이미 선언된 Worker member 하나의 입력·출력 및 선언된 접근 범위에 맞는 작성자용 TypeScript `.d.ts` 또는 Python `.pyi`를 생성할 수 있다. AI가 Worker 코드를 작성하기 전에 필요한 경우 선택한다.

```bash
private=$(mktemp -d /tmp/aip-worker-author.XXXXXX)
aip service worker-author app.aip --member EXISTING_MEMBER --wire decimal --lang ts --out "$private/member.d.ts"
```

`EXISTING_MEMBER`는 실제 선언의 operation 이름 또는 `Resource.extension`으로 바꾼다. Python에서는 `--lang python --out "$private/member.pyi"`로 선택한다. 출력은 전용 private 디렉터리(소스 checkout 및 앱 패키지 외부)의 타입 전용 파일이며 일반 author-kit 출력, 클라이언트 SDK, public catalog, 배포 artifact에 포함하지 않는다. DB/Worker를 실행하거나 권한을 늘리지 않는다. 지원 범위, type-only import 및 정확한 CLI 검증: [Worker authoring](WORKER-AUTHORING.md).

## 작은 피드백 사이클

아래는 저장소 루트에서 실행할 명령이다. 독립 [calibration 작성 예제](examples/calibration-authoring/README.md)는 실제 CLI의 선언 검사·계약 탐색·계획 및 binding 생성을 위한 예이며 worker 구현이나 운영 설정은 포함하지 않는다. 원본 정의를 변경하지 않는 확인부터 실행한다.

```sh
aip --version --verbose
app=product/examples/calibration-authoring/app.aip
aip service check "$app"
aip service catalog "$app" --wire decimal
aip service catalog "$app" --aggregate-requests --wire decimal
aip service explain-operation "$app" --name prepareInspectionDigest --wire decimal
```

`catalog`는 local-definition의 공개 read/apply/create/compose/aggregate/extension/operation 범위를 보여 준다. `readDescriptors`는 TypeScript 생성기와 같은 projector에서 가져온다. `contractFingerprint`와 `readOnlyContractFingerprint`는 서로 다른 binding scope다. 로컬 결과는 로그인한 호출자의 권한이나 실제 배포 상태를 증명하지 않는다. 실행 시 /capabilities와 고정 지문을 비교한다.

- `explain-operation`은 declared operation의 입력/출력 descriptor, 수명, 효과, 의존성, 기한과 durable key 요구 여부를 표시한다. 선택적으로 `--input INPUT.json`을 주면 선언된 수명에 따라 기존 동기 operation·stream operation·durable job 입력 검증기를 사용한다. worker와 output 검증은 실행하지 않는다.
- `explain-read`는 가상의 actor/clock을 명시하여 PostgreSQL 읽기 계획을 만든다. SQL은 별도 `--sql`로 요청할 때만 표시하고 bound parameter 값은 출력하지 않는다.
- `explain-write`는 native PostgreSQL의 공개 apply/atomic/compose 구조 검증기를 재사용한다. `--request`에는 외부 key/request envelope가 아닌 안쪽 요청 객체를 넣는다. Id wire, 대상 중복·상한, 선언된 입력, bundle created 참조, compose 단계·값 출처를 해당 검증기 범위에서 확인한다. 결과는 종류, 대상/연산/단계 개수 또는 선언된 대상 상한, 선택된 격리 수준, native 쓰기 기한 및 순서대로 나열한 atomic 연산 종류/compose 단계 종류를 설명한다. `targetRowUpperBound`는 대상 행 예산의 보수적 상한이다. 명시 ID는 개수, where는 선언된 bulk 상한, created 참조와 생성은 각 1, compose는 대상 수 × 단계 수, atomic은 엔진의 기존 예산 합계를 사용한다. 실제 일치 행, 연쇄 효과, 변경 행 수 또는 실행 비용의 상한은 아니다. `cacheInvalidationTags`는 런타임과 동일한 캐시 무효화 힌트이며 `effectsObserved: false`로 실제 행 변경, 외부 효과 또는 커밋을 관측하지 않았음을 표시한다. 전체 영향 분석이나 DB 변경의 증거가 아니다. SQL, ID 값, 입력값, 원본 오류 메시지는 표시하지 않는다.

- `explain-extension`은 SDK에 공개된 resource read/write extension만 대상으로 한다. `--name Resource.name`과 선택적 `--input INPUT.json`을 받아 실제 worker 입력 검증기를 재사용한다. 계약 descriptor, effect, 선언 기한과 write의 key 요구 및 PostgreSQL 격리 수준을 표시한다. internal extension, 미공개/미지원 kind-effect 조합은 입력 없이도 거절한다. 구현 이름·입력값·원본 검증 오류는 표시하지 않으며 worker를 실행하지 않는다. 확장의 입력 범위 검사는 생성 descriptor에 범위가 없더라도 런타임과 동일한 입력 검증기에 따른다.

네 명령은 JSON 파일 또는 명시적으로 선택한 stdin에서 EOF까지 하나의 JSON을 읽는다. `explain-read`·`explain-write`에는 `--request FILE` 또는 `--request-stdin` 중 하나가 필수이고, `explain-operation`·`explain-extension`에는 필요할 때만 `--input FILE` 또는 `--input-stdin` 중 하나를 준다. 기존 파일 인자와 stdin 옵션은 동시에 쓸 수 없으며, 파일 입력과 같은 UTF-8·1 MiB 상한·JSON parser·검증기를 사용한다. 잘못된 JSON의 원문을 오류에 포함하지 않는다. 성공은 실제 인가, DB 행 존재·가시성·제약, 암호화 등 runtime preparation, 배포/adapter 지원, 실제 비용 또는 idempotency envelope 검증을 증명하지 않는다. 특히 write preflight는 실행용 SQL을 만드는 기능이 아니며 누락된 DB 기본값/제약과 runtime 변환은 별도 검증 대상이다.

```sh
app=product/examples/calibration-authoring/app.aip
printf '%s\n' '{"read":"Calibration","select":["id"],"limit":1}' | aip service explain-read "$app" --request-stdin --wire decimal --now 2026-12-31T00:00:00Z
printf '%s\n' '{"apply":"Calibration.archive","target":{"ids":["1"]}}' | aip service explain-write "$app" --request-stdin --wire decimal
printf '%s\n' '{"aggregate":"Measurement.completedCount","input":{"stationId":"1"}}' | aip service explain-read "$app" --request-stdin --wire decimal --now 2026-12-31T00:00:00Z
```

읽기 확장과 지속 operation 입력도 파일 없이 바로 검증할 수 있다:

```sh
app=product/examples/calibration-authoring/app.aip
printf '%s\n' '{"stationId":"1"}' | aip service explain-extension "$app" --name Calibration.stationSummary --input-stdin --wire decimal
printf '%s\n' '{}' | aip service explain-operation "$app" --name prepareInspectionDigest --input-stdin --wire decimal
```

생성 계약은 출력 경로를 분리해서 생성한다(기존 파일은 교체될 수 있으므로 작업용 디렉터리를 선택한다).

```sh
out=$(mktemp -d)
app=product/examples/calibration-authoring/app.aip
aip service gen "$app" --wire decimal --lang ts --out "$out/bindings.ts"
aip service gen "$app" --wire decimal --lang python --out "$out/bindings.py"
printf 'Generated bindings: %s\n' "$out"
```

일반 standalone 집계의 입력 타입·필터를 애플리케이션에 다시 정의할 필요가 없다. 기존 전체 binding과 별도로 선택적인 local helper를 생성한다. 기존 출력 파일·공개 지문은 바뀌지 않는다. 같은 wire와 정의로 생성한 binding의 실제 import 경로를 지정한다.

```sh
out=$(mktemp -d)
app=product/examples/calibration-authoring/app.aip
aip service gen "$app" --wire decimal --lang ts --out "$out/bindings.ts"
aip service gen "$app" --wire decimal --lang ts --out "$out/aggregates.ts" --aggregate-requests --binding-import ./bindings.ts
aip service gen "$app" --wire decimal --lang python --out "$out/bindings.py"
aip service gen "$app" --wire decimal --lang python --out "$out/aggregates.py" --aggregate-requests --binding-import bindings
```

TypeScript에서는 생성된 `aggregateInteger(client, { aggregate: "Measurement.completedCount", input: { stationId: "1" } })`를, Python에서는 `aggregate_integer(client, {"aggregate": "Measurement.completedCount", "input": {"stationId": bindings.StationId("1")}})`를 사용한다. 두 helper는 기존 SDK 연결을 받으므로 서버 호출·정확한 결과 처리·오류는 계속 기존 SDK가 담당한다. [생성 sidecar의 입력/결과 타입과 제약](SDK.md#optional-typed-aggregate-request-sidecar)을 참고한다.

정의 변경 뒤 `aip service diff NEW_DEFINITION --against OLD_DEFINITION --wire decimal`을 실행한다. 실행 digest, 전체/읽기 전용 fingerprint, 변경 member 이름, row/field policy 및 exposure 변화가 표시된다. `impact=requires-review`는 호환/비호환을 결정하지 않았다는 뜻이다. `identical-definition`도 live DB 또는 구성의 일치를 증명하지 않는다. 실제 migration plan과 적용 전 승인·schema fence는 별도로 필요하다.

`--canonical`을 더하면 언어 독립 계약 모델(`aip-canonical-contract/1`)의 지문을 현재 공개 지문 옆에 보여 준다. `aip service diff NEW --against OLD --canonical`은 두 지문이 "같음/달라짐"에 동의하는지(`agreement`: `identical`·`both-changed`·`legacy-only`·`canonical-only`)와 계약 의미가 달라진 경로를 낸다. `aip service catalog FILE --canonical`은 지문 비교와 정규화된 모델을 낸다. 클라이언트가 고정하는 값은 여전히 기존 공개 지문이고 정규 지문은 비교용이다([FINAL-01 증거](../plan-docs/final-1.0/evidence/FINAL-01-canonical-contract.md)).

실제 API 실행은 [SDK](SDK.md), [EXECUTION](EXECUTION.md), [MANAGED-EXECUTION](MANAGED-EXECUTION.md)에 따라 격리된 테스트 배포에서 한다. 오류는 `aip explain-code WIRE.BAD_VALUE --json`으로 확인한다. 정의 오류(`DEF.*`)는 `check` 출력의 `diagnostics[]`가 코드, 줄·열, 범위, 고치는 방법을 주고, 설정·DB 같은 정의 밖의 실패는 `{"ok":false,"code":"BAD_CONFIG","message":...}`처럼 영역 접두가 없는 코드로 나온다. `SOURCE_IO`, `BAD_CONFIG`, `BAD_SCHEMA`, `DB_CONFIG`, `DB_CONNECT`처럼 `aip service`가 내는 이런 코드는 모두 `aip explain-code BAD_CONFIG`가 원인과 조치를 말해 준다(시험이 소스에서 내보내는 코드 전체를 대조한다)(`aip diagnostics` 목록에는 없다. 영역 코드로 등록할지는 열린 결정이다). 필수 검사를 끄거나 토큰·실제 사용자 데이터·미확정 쓰기를 새 key로 재전송하지 않는다.

## 구/신 SDK 계약 공존 후보 탐색 (compat-inspect)

새 버전이 기존 의미를 바꾸지 않고 동작을 추가하는 경우에도, 배포 전 공존할 호출을 운영자가 명시적으로 선택해야 한다. 기존 `compat-plan`은 이 선택을 입력으로 받아 manifest를 만든다. 아직 서로 공유하는 공개 호출 후보를 모르면 다음 **조회 전용** 명령을 먼저 쓴다.

```sh
aip service compat-inspect --old old.aip --new new.aip --wire decimal
```

`aip-compat-inspect/1`은 기존 additive-pair eligibility 검사를 그대로 사용한다. `eligible:true`일 때만 old/new execution digest와 해당 scope의 기존 지문, 양쪽 공개 선언에서 실제로 노출한 공유 후보(동기 effect-none reads, root reads/standalone aggregate, apply/create/compose/upsert, 공개 write extension, durable job) 및 새 read/job 이름을 돌려준다. 기존 계약에 내부적으로 존재하는 전이·미노출 resource/생성은 후보로 내보내지 않는다. `--scope apply|extensions|all-extensions`의 기본은 현재 serving scope인 all-extensions이고 좁은 legacy scope에는 해당 범위의 family만 포함한다.

정의 의미가 달라지거나 기존 동작이 삭제/변경되거나 허용 범위 밖의 동작이 추가되면 `eligible:false`와 고정 reason을 반환하고 후보 목록은 비운다. 두 정의가 각각 유효하면 지문/digest는 비교를 위해 유지하며, 잘못된 정의는 identity를 null로 남긴다. 동일한 정의는 no-addition, 선택한 scope의 지문이 동일하면 fingerprint-unchanged다. 이러한 보고서의 `ok:true`는 조회 성공이지 공존 승인/인가 또는 운영 지원 판정이 아니다.

`manifestCreated:false, allowlistSelected:false, approvalRequired:true, executed:false, authorizationChecked:false, deploymentChecked:false, adapterChecked:false`. 이 명령은 source text, private 구현명·정책, 연결 정보나 비밀 값을 출력하지 않고 manifest 파일을 쓰거나 자동으로 항목을 선택하지 않는다. 현재 배포의 계약/marker 확인과 운영자가 기존 `aip service compat-plan --allow-*` 및 호환 manifest를 명시적으로 선택하는 절차는 변하지 않는다. 후보에 이름이 있어도 호출 시점의 정책 검사와 서버·adapter 지원 검사가 필요하다.

[실제 중립 calibration 구/신 정의 예제](examples/compat-inspect/README.md)와 `node --test product/tests/compat-inspect.test.mjs`(빌드된 CLI 필요)를 참고한다. 기존 compatibility runtime/두 SDK/native 공존 검증을 대체하지 않는다.

운영자가 명시적으로 승인한 기존 호환 manifest가 있으면 `compat-client-selection`으로
클라이언트의 정확한 TS/Python 연결 인자를 만들 수 있다. 별도 허용 목록을 선택하지
않으며 실제 배포 marker digest는 운영자가 직접 명시해야 한다. 정의 지문/선언 digest와
실제 marker digest를 혼동하지 않는다. `extensions` manifest의 경우 TypeScript는 `gen --read-only`, Python 호환 생성자는 `catalog`의 `readOnlyContractFingerprint`를 사용한다(일반 Python 생성 지문과 혼동하지 않음). [두 버전 SDK 연결 예제](examples/compat-client-selection/README.md).

## 소비자 앱 검증의 계약 일치 조건

기존 `product/tests/fixtures/expr-apps/run.mjs`는 TypeScript 생성 결과와 (Python 실행 단위이면) Python 생성 결과의 fingerprint 및 decimal Id wire를 일치시킨 뒤, 실제 serve 기동 응답에서도 같은 값을 확인한다. 불일치는 해당 실행 단위의 harness 실패이며, 시나리오 호출로 넘어가지 않는다. 기동 주소는 fixture가 요청한 IPv4 loopback의 유효 포트, 인증 표시는 jwt-access-token이어야 한다. 이는 테스트 토큰을 예상하지 않은 주소로 보내거나 다른 계약으로 실행한 결과를 증거로 채택하지 않기 위한 검사다. 실제 서버 구현의 진위, 권한 검사, live DB 동작 또는 정식 지원을 입증하는 것은 아니다.

```sh
node --test product/tests/fixtures/expr-apps/lib/evidence.test.mjs product/tests/fixtures/expr-apps/lib/service-process.test.mjs
```

위 두 시험은 PostgreSQL 없이 실행 가능하며, 실행기 증거 및 자식 프로세스 기동/정리 계약만 검증한다. 전체 앱 시나리오는 별도의 disposable PostgreSQL 환경과 빌드된 CLI가 필요하다.

## AI 작성·수정 평가

동일한 시작 정의와 테스트 fixture를 두 개 이상의 에이전트에 제공한다. task별 acceptance를 고정한다: 공개 읽기 추가, 타입이 있는 수정, durable operation, 권한 실패. 각 agent는 check → catalog/explain → gen → 격리 실행 → diagnostics → 최소 수정 → 재실행 순서로 진행한다. 기록: CLI/SDK/agent revision, 최초 성공 여부, 수정 횟수, 실제 테스트 성공 수, 토큰 사용량(측정 가능한 경우), 실행 시간과 정책 실패. 성공률 또는 토큰 절감은 실제 비교 결과가 생긴 뒤에만 주장한다.

오프라인 작성 흐름은 제품 CLI를 빌드한 후 `node --test product/tests/author-workflow.test.mjs`로 확인할 수 있다. 기존 `tools/verify.sh`의 Node 시험 목록에도 포함한다. decimal/safe wire 각각에서 check/catalog/diff, read/write/operation/extension 설명, TS/Python 전체 계약 및 TS read-only 지문, 잘못된 입력의 비밀값 미출력까지 확인한다. 실행 환경은 서비스 설정과 DB URL을 상속하지 않으며 임시 출력은 삭제한다. 이 시험은 SDK 호출·실제 인가·배포·DB 실행 또는 AI 에이전트 성과 측정이 아니다. fresh-checkout 실제 실행 증거는 검증 후보의 결과를 따로 확인한다.

### 작성·수정 루프 하네스 (`tools/author-loop`)

AI(또는 사람)가 `app.aip` 하나를 고치고 같은 명령으로 평가받는 반복 루프다. 평가 한 번은 `aip service check`(실패하면 진단 코드·줄·`fix:` 도움말을 그대로 돌려준다), 통과하면 격리 PostgreSQL의 실제 `aip service serve`에 대한 task별 시나리오 실행이다. 모든 평가는 workspace의 `.author-loop/ledger.json`에 한 줄로 남는다: 시작 대비 변경 줄 수, 단계(check/scenarios), 진단 코드, 통과한 시나리오 수, 후보의 sha256.

```sh
node tools/author-loop/eval.mjs init stock-fix /absolute/new-workspace --agent my-agent
node tools/author-loop/eval.mjs evaluate /absolute/new-workspace          # 에이전트가 반복 호출한다. 통과하면 종료 코드 0
node tools/author-loop/eval.mjs record-usage /absolute/new-workspace --total 51031 --source "<측정한 곳>"
node tools/author-loop/eval.mjs report /absolute/ws-a /absolute/ws-b --markdown
```

정의 검사 단계에는 빌드한 `aip`(`AIP_BIN`)만 필요하다. 정의가 거절되면 PostgreSQL을 준비하지 않아도 진단과 check 평가가 ledger에 남는다. 정의가 통과한 뒤 실제 시나리오를 실행하려면 `AIP_TEST_DATABASE_URL`과 `psql`이 필요하며 기존 격리 DB 검증은 그대로 적용된다. DB 설정이나 서비스 초기화가 막히면 scenarios 단계의 실패로 기록하고 성공으로 처리하지 않는다. task는 `tools/author-loop/tasks/<이름>/`에 `TASK.md`(에이전트가 읽는 명세), `start/app.aip`, `reference/app.aip`(정답, 시험이 통과를 확인), `oracle.mjs`(시나리오)로 있다. 현재 task: `notes-archive`(전이+filter), `tickets-create`(create+소유자 검증), `stock-ledger`(입력 있는 전이·낙관적 동시성·멱등 key), `stock-fix`(같은 명세에 결함 세 개가 든 정의를 고치는 수정 task).

새 workspace는 명세(`TASK.md`), upstream starter(`start/app.aip`), 시나리오(`oracle.mjs`)의 파일별 SHA-256과 합성 `taskRevision`을 ledger에 기록한다. 명세·starter의 workspace 사본과 원래 task가 달라지면 다음 평가 전에 복구 또는 새 workspace 초기화를 요청한다. 실행 중 변화도 실패한 평가로 남기며 기존 시나리오 집계는 보존한다. 성공한 compiler check의 `executionDigest`는 source SHA-256과 별도로 기록하며 값이 없거나 올바른 digest 형식이 아니면 시나리오를 실행하지 않는다. oracle 자체를 읽지 못하거나 등록 시나리오가 비어 있거나 모호하면 실패 및 `0/?`(분모 미확인)로 남긴다.

`report`는 taskRevision과 상태(`pinned`, `drift-observed`, `unverified-round`, `legacy-unpinned`)를 표시한다. 이전 ledger의 원래 task를 소급해 확인하지 않으며, 동일 task 이름만으로 서로 다른 버전이나 pin 없는 과거 기록을 공정한 비교로 취급하지 않는다. 이 pin은 task 자체의 관측된 일치 여부이며 compiler binary, DB, 모델, 환경 또는 전체 비교의 동일성을 보증하지 않는다.

평가 기록을 읽거나 갱신할 때 JSON 중복 키, 후보 소스의 기록된 해시, 평가 순번·시나리오 집계·성공 상태를 확인한다. 실패한 검증 결과나 모호한 기록을 성공으로 보고하지 않는다. 이전에 기록하지 않은 측정값은 소급해 채우지 않는다.

토큰은 런타임이 잰 값만 `record-usage`로 넣을 수 있다(`--total` 또는 `--input`과 `--output`, 그리고 값을 가져온 곳 `--source`). 값이 없으면 보고서에 `unavailable`로 나오며 추정하지 않는다. 명령별 허용 인자만 받으며 중복·누락·알 수 없는 옵션은 작업공간에 접근하기 전에 거부한다. 숫자 측정값은 정확한 정수 형식만 허용하고, 런타임이 명시한 total은 다른 토큰 범주를 포함할 수 있으므로 input/output으로 덮어쓰지 않는다. 하네스 자체는 `product/tests/author-loop.test.mjs`가 검증한다: 모든 task가 시작 상태에서 실패하고 정답에서 통과하는지, 일부러 약하게 만든 정답과 오타 정의를 시나리오·진단이 거르는지, 요약이 성공·수정 횟수·토큰 없음을 정직하게 보고하는지. 2026-12-27의 에이전트 측정 결과(모델 둘, 같은 task 네 개, 열두 번의 실행)는 [dxgap 증거](../plan-docs/backend-capability/dxgap-gaps-2026-12-27-claude.md)와 `plan-docs/backend-capability/dxgap-evidence/author-loop-*.json`에 있다.

### 실행 가능한 cookbook 예제

[Cookbook](COOKBOOK.md)의 `node product/tools/templates.mjs list|check|write|run [name...]`에서 `list`, `check`, `write`는 추가 인자를 받지 않는다. `run`은 등록된 서로 다른 template 이름을 받으며 생략하면 전체를 실행한다. `template.json`의 중복 JSON key, 빈 실행 목록 또는 중복 step 이름은 성공으로 집계하지 않는다. `check`와 `write`는 구조와 step을 먼저 검사하며, 잘못된 메타데이터로 문서를 갱신하지 않는다. `run`은 잘못 작성된 step을 실패로 남기고 이후 유효한 step을 계속 실행한다. 유효한 step이 없으면 서비스를 시작하지 않는다. 하나의 template이 초기화 또는 종료에 실패해도 후속 template을 진행하고 전체 종료 코드는 실패다. 종료 실패는 원래 step 분모를 바꾸지 않는다. 새 checkout에서 README shell 명령 전체를 재현하려면 `node tools/fresh-checkout-walkthrough.mjs [--repo <path-or-url>] [--ref <ref>] [template...]`를 사용한다. 지정한 ref를 실제 commit으로 해석하고 확인하며, 등록되지 않은 이름이나 빈 template 목록을 성공으로 처리하지 않는다. README 또는 생성 파일이 없거나 `binding.ts`가 일반 비어 있지 않은 파일이 아니면 해당 예제는 실패하고 다른 예제를 계속 검증한다. 최종 cookbook check도 성공해야 한다. checkout commit 검증은 별도로 제공한 `AIP_BIN`의 build 출처나 실행 환경 전체를 증명하지는 않는다.

### 호출자에게 보이는 선언 카탈로그 (`aip-public-declarations/1`)

`aip service catalog FILE --public`은 호출자가 요청을 만들 때 필요한 선언만 출력한다: 노출한 read/apply/create/compose/upsert/aggregate/extension의 이름·타입·범위·budget, operation의 수명(`sync`/`durable`/`stream`)·입력/출력/chunk·기한·효과·`priority`·workflow 모양(step, fan-out, signal과 payload), 정의가 쓰는 기능 id(`featuresInUse`)다. 실행 digest, read-only fingerprint, 정책·기본값 식, `implementation` 이름, `access` 권한의 이름(종류만 `accessKinds`로), 노출하지 않은 resource, 내부 전이, report·window의 계산 정의, compose 출처 맵은 구조적으로 빠진다. 허용 목록으로 만들며 작성자용 전체 카탈로그에서 지우는 방식이 아니다. 스키마: [`spec/public-declarations.schema.json`](../spec/public-declarations.schema.json), [`spec/feature-catalog.schema.json`](../spec/feature-catalog.schema.json).

같은 값을 실행 중인 서비스에서 받는다. 인증된 `POST /capabilities`에 `{"projection":"aip-public-declarations/1"}`을 보내면 기존 응답에 `declarations`(CLI의 `declarations`와 바이트까지 같다)와 `runtime.configured`(이 프로세스가 관측하는 기능 설정 여부)가 더해진다. 빈 본문 `{}`의 응답은 바뀌지 않는다. 다른 member나 알 수 없는 projection 이름은 `WIRE.BAD_REQUEST`다. TypeScript는 `fetchDeclarations(base, token, {contractFingerprint})`, Python은 `client.declarations()`가 같은 검증을 한다. 선언은 권한이 아니다. 모든 호출은 호출 시점에 다시 인가한다. `runtime.configured`에 없는 기능(운영자 설정으로만 알 수 있는 rate limit, provider 모듈 등)은 꺼진 것이 아니라 관측할 수 없는 것이다.

엔진 전체 기능 목록은 [FEATURE-CATALOG](FEATURE-CATALOG.md)(레지스트리에서 생성, 오래되면 `python3 tools/feature_catalog_doc.py`가 실패한다)다. 설계 결정은 [DX-01/DX-02](../plan-docs/decisions/DX-01-02-public-declarations-2026-12-26-claude.md)에 있다.

### 단독 집계 요청 탐색 (`aip-aggregate-requests/1`)

`aip service catalog FILE --aggregate-requests --wire decimal`은 로컬 정의에서 호출할 수 있는 standalone aggregate의 이름과 요청 모양을 찾는 전용 JSON 출력이다. 기존 `catalog`, `--public`, `--canonical` 출력과 지문을 변경하지 않으며 세 옵션은 동시에 쓰지 않는다. [출력 스키마](../spec/aggregate-requests.schema.json).

일반 create에서 기존 frozen binding이 표현하지 못하는 Time/Url 또는 non-null `default database` 생략이 필요한 경우에는 `aip service catalog FILE --write-requests --wire decimal`을 사용한다([출력 스키마](../spec/ordinary-write-requests.schema.json)). 기존 선택적 write sidecar와 같은 범위의 공개 create만 표시하며, `required`, `nullable`, `databaseDefault`를 따로 확인할 수 있다. `required`는 helper의 타입상 키 존재 조건이고 실제 DB 제약의 실행 검증이 아니다. DB 기본값 문자열을 읽거나 권한/배포/adapter를 확인하지 않는다. 발견한 요청은 `aip service explain-write FILE --request-stdin --wire decimal`로 별도 structural preflight 할 수 있지만 실행/제약 검증에는 해당하지 않는다. 기존 default/public/canonical/aggregate catalog와 지문은 바뀌지 않는다. 실제 생성 및 설치 client 예는 [SDK의 ordinary write sidecar](SDK.md#opt-in-ordinary-create-request-sidecar-existing-server-domain)를 참고한다.

- `aggregateRequests["Resource.aggregate"].input`은 해당 wire의 정본 입력 타입, nullable, 선언 범위를 보여 준다. 모든 이름이 필수이며 nullable 입력도 생략하지 않고 명시적인 `null`을 보낸다. `inputRequired: false`일 때 빈 input은 생략 가능하다.
- `output`은 선언된 결과 wire 타입이다. Decimal은 정확한 문자열, integer ID는 wire에 따라 문자열이나 정수, UUID는 문자열이다. `filter.mode`는 선언한 `callerFilter`이고, `memberAllowed`는 source read 노출이 있어 filter 배열을 보낼 수 있는지를, `direct`는 해당 집계에서 사용할 수 있는 직접 필드와 연산 및 operand 타입을 보여 준다. `isNull` 값은 Bool, `in`은 배열이다. 배열 원소와 일반 비교 operand는 nullable 필드라도 null이 아닌 값이다. 관계/집계/fullText/sameChild/filterTree는 단독 집계의 filter shape에 없다. `orGroupsAllowed`와 `filterLimits`는 기존 flat planner 범위를 설명한다.
- `aggregateRequests`의 키를 실제 aggregate 요청 이름으로, 필수 input을 해당 JSON record로 사용한 뒤 `aip service explain-read FILE --request input.json --wire decimal --now 2026-12-31T00:00:00Z`로 로컬 요청을 검사할 수 있다. `memberAllowed: false`면 빈 filter 배열도 넣지 않는다.

이 view는 로컬 선언 형태만 보여 준다. 정책식, sourceAccess 이름이나 실제 데이터, 미노출 집계는 출력하지 않는다. 새 원격 capability projection이 아니며 실행·인가·adapter 지원·배포 및 실제 비용을 검사하지 않는다. 실제 필터 값 범위와 실행 가능성은 기존 planner와 서버가 최종 검사한다.

### Declaration versus deployed availability

`aip service catalog`, `explain-operation` and `explain-extension` are offline definition reports: `availabilityScope: declared-only`, `adapterChecked: false`, `dependenciesChecked: false`. Generated SDK descriptors describe declarations, not a promise that every deployment implements them. The authenticated `/capabilities` catalog uses the same operation descriptors and fingerprint, but adds `availabilityScope: configured-route`, adapter name, and per-operation `available`. PostgreSQL and configured relational adapters use their own deployment checks. A non-PostgreSQL adapter without a synchronous operation handler reports sync operations unavailable, while durable jobs require a configured provider, worker and authenticator. A true value is neither authorization nor a dependency health check, nor proof that every declared transition, expression or extension callback is supported. Use the actual route response and the adapter support documentation for those details. Existing generated SDK fingerprints are unchanged.


`node --test product/tests/failure-contract-parity.test.mjs` (빌드된 CLI 및 Python 3 필요)는 `aip diagnostics --area wire --json` 레지스트리가 제공하는 모든 선언 오류의 `code` / `retry`를 실제 TypeScript/Python SDK의 로컬 loopback HTTP 실패 응답을 통해 비교한다. 인증, 인가, 호환성, 한도, 미확정 결과의 대표 코드는 `aip explain-code --json`과도 비교한다. unknown/누락 retry는 지침을 만들지 않으며, synthetic write의 COMMIT_UNKNOWN은 양쪽에서 동일한 key와 요청 ID를 가진 미확정 오류로 유지된다. 이 시험은 레지스트리ㆍSDK 운반 계약의 회귀 검사이며, 실제 runtime 라우트의 해당 코드 발생 가능성, 권한 평가, provider/worker 실행, 배포 호환성 또는 쓰기 재시도 승인 증거가 아니다.


## 정적 설정 변경 비교

`aip service config-diff --before service.previous.json --after service.next.json`은 두 개의 완전한 설정 문서를 기존 bounded typed loader로 각각 확인한 뒤, preflight의 기존 redacted effective 설정만 비교한다. 별도 override 문법이나 병합은 하지 않는다. 예를 들어 이전 설정에서 `limits.jobs`를 생략하고 다음 설정에 `"limits":{"jobs":4}`만 추가하면 설정값·출처 및 실제 계산된 `derived.job_slots` 변경을 함께 확인할 수 있다. 이전 값과 기본값을 확인하기 위해 Rust 기본값과 파생식을 따로 읽을 필요가 없다.

`aip-effective-config-diff/1`의 `changes`는 JSON pointer로 정렬되며 추가/제거, 값 변경, 출처 변경을 구분한다. `present:false`는 기존 projection에 해당 값이 없었음을, `present:true, entry.value:null`은 실제 null을 뜻한다. list 항목은 비공개 이름을 연결하거나 공개하지 않으므로 위치(index) 단위만 비교한다. `projectionEqual:true`는 공개 가능한 정적 projection이 같다는 뜻이지 전체 설정, 비밀 값, 대상 서비스, 권한, readiness, 배포 호환성이 같다는 뜻이 아니다. 비밀/비공개 설정의 변경 여부 자체를 비교하거나 digest로 노출하지 않으며 운영 DB나 provider에 접속하지 않는다. 양쪽 문서 오류는 각각 CONFIG_DIFF_BEFORE/CONFIG_DIFF_AFTER로만 보고한다. 기존 preflight를 별도로 실행해야 한다.

## 인증 설정과 기본값 확인

`aip service preflight FILE --config service.json`은 외부 IdP 설정의 형태를 PostgreSQL·MySQL 서버의 시작 검사와 동일한 규칙으로 확인한다. 설정 오류는 `AUTH_CONFIG`이며 정적 검사가 통과해도 JWKS 파일의 존재·TLS 연결·서명 검증·principal 매핑을 증명하지 않는다. 자동 계정 provisioning은 기본적으로 꺼져 있고, 켠 경우 생략한 세부 정책은 명시한 기본값과 동일하게 해석한다(이메일 검증 요구, 활성 계정 기본값 포함). `effectiveConfig.fields`에서 인증 정책 boolean 및 시간·길이 한도를 확인할 수 있으며 실제 issuer, 키 경로, claim 이름, 계정 필드 및 메일 integration 이름은 공개하지 않는다.

선택적 MySQL `credentials`의 refresh idle/absolute 수명 정책은 공통 `SessionPolicy`에서 검사한다. 기본값은 7일/30일이며 access token의 기본 수명은 600초다. 개별 설정만 변경해도 나머지 기본값은 유지된다. 이 변경은 새 PostgreSQL password store나 API key provider를 추가하지 않으며, 로그인·가입·refresh 지원 범위는 [SUPPORT.md](SUPPORT.md)를 따른다.
