# FINAL-12 개발자 경험과 AI 친화 인터페이스

Track D, 2026-12-27. 구현 커밋 `fd59e043`(main에 push됨). 새 CLI 명령은 추가하지 않았고 `crates/aip-cli/src/main.rs`는 건드리지 않았다.

## 걸어 본 흐름

빈 디렉터리에서 release 묶음(`node product/tools/package.mjs --out <dir> --profile release`)의 `aip`로 GETTING-STARTED 1~5단계를 그대로 실행했다. 프로젝트 생성(`example.aip` 복사) → 정의 검사 → 오류 원인 → SDK 생성 → 로컬 실행(`init`, `principal bind`, `serve`) → 호출 → TS·Python SDK 호출 → 변경 영향(`diff`, `explain-read`) 순서다. 각 도구가 낸 것은 아래와 같다.

| 단계 | 도구 | 확인한 출력 |
|---|---|---|
| 정의 오류 | `service check` | 오타가 난 정의에서 `{"code":"DEF.INVALID_DEFINITION","diagnostics":[{"code":"DEF.UNKNOWN_FIELD","line":7,"column":28,"anchor":"line:7:col:28","scopePath":["resource Item","expose read"],"help":"did you mean `titel` or `title`? fix: ...","explain":"aip explain-code DEF.UNKNOWN_FIELD"}]}`. 한 번에 오류 2개를 각각 위치와 함께 낸다. 구문 오류는 `DEF.PARSE_EXPECTED`(줄 4, 열 1), budget 누락은 `DEF.MISSING_ITEM`(해당 블록의 열) |
| 코드 설명 | `explain-code CODE [--json]` | 의미, 고치는 방법, 예제 정의 |
| 정의 밖 실패 | `init`, `serve`, `check` | `{"ok":false,"code":"BAD_CONFIG","message":"제품 설정 형식 오류: missing field `auth` (줄 1, 열 23)"}` 등. 원인과 위치는 메시지에 있다 |
| 변경 영향 | `catalog`, `diff`, `explain-read`, `preflight` | DB 없이 JSON. `preflight`는 `aip-preflight/1`로 막는 항목과 조치(`blocking[].fix`)를 준다 |

## 막힌 곳과 처리

1. **정의 밖 실패 코드의 설명이 틀렸다(고침).** `init`이 `BAD_CONFIG`를 내면 개발자가 `aip explain-code BAD_CONFIG`를 실행하는데, 변경 전에는 "`BAD_CONFIG` is the old name of WIRE.BAD_CONFIG"와 함께 Mongo/Redis 어댑터 설정의 설명을 보여 줬다(영역 코드로 되돌리는 휴리스틱). `SOURCE_IO`, `DB_CONNECT` 같은 다른 코드는 "unknown code"였다. 첫 실행에서 만나는 12개(`SOURCE_IO`, `UNSUPPORTED_FORM`, `BAD_CONFIG`, `BAD_SCHEMA`, `SCHEMA_EXISTS`, `DB_CONFIG`, `DB_CONNECT`, `EXTERNAL_DEFAULT_REQUIRED`, `EXTERNAL_MAPPING_REQUIRED`, `WORKERS_REQUIRED`, `OUTPUT_IO`, `BAD_ARGUMENT`)에 원인과 조치를 `explain-code`가 말하도록 했다(`crates/aip-cli/src/registry.rs`). 출력되는 코드는 바꾸지 않았고 `aip diagnostics` 목록도 그대로다. 시험: `crates/aip-cli/tests/error_codes.rs`의 두 개(설명이 영역 코드로 오인되지 않음, 표의 모든 코드를 실제로 어느 crate가 내보냄).
2. **예제가 preflight와 맞지 않았다(문서에 명시).** GETTING-STARTED의 `example.aip`는 worker 확장과 job을 선언하는데 그 문서의 `service.json`에는 `workers`가 없다. 흐름은 동작하지만 `aip service preflight app.aip --config service.json`은 `WORKERS_REQUIRED`(blocking)를 낸다. 2단계에 이 사실과 조치를 적었다.
3. **기존 DB 채택 절차가 문서에 없었다(추가).** `introspect`, `adopt-external`은 OPERATIONS의 문장 몇 개뿐이었다. 초안이 `actor principal`과 `rows read when false`로 나오고 사람이 정책을 정해야 한다는 점, `--apply <digest>` 순서를 GETTING-STARTED에 절로 썼고 `product/examples/adopt-legacy-shop/`와 `product/tests/adopt-existing-db.test.mjs`로 실제 PostgreSQL에서 실행한다.
4. **문서가 낡았음을 자동으로 잡는 장치가 없었다(추가).** `product/tests/doc-drift.test.mjs`(FINAL-14 문서).

## 구조화된 진단의 현황

- `DEF.*`는 `code`, `severity`, `line`, `column`, `located`, `anchor`, `scope`, `scopePath`, `message`, `help`(가까운 철자와 `fix:`), `explain`을 준다. 필드 분류는 `plan-docs/stabilization-20261122/diagnostics-fields.md`.
- 종료 코드는 0 수용, 1 보고된 실패(JSON이 stderr), 2 사용법 오류(clap 평문). 사용법 오류만 JSON이 아니다.
- 정의 밖 실패는 `code`, `message`, 선택 `reason`만 있고 고치는 방법 필드가 없다. 위 1번이 `explain-code`로 보완한다.

## 실행한 명령과 결과

- `cargo test -p aip-cli`(PG17 포트 55740, `AIP_TEST_*` 설정): 모든 시험 binary `test result: ok`, FAILED 0. 그중 `error_codes` 6 passed(새 2개 포함).
- 직접 실행: `aip service check`(오타·구문·budget 누락·없는 파일·`.txt`), `init`(잘못된 `schema`, 없는 DB 변수, 닫힌 포트, 이미 있는 schema)의 출력이 위 표와 `explain-code` 설명과 일치함을 확인했다.
- `node --test product/tests/doc-drift.test.mjs product/tests/doc-aip-examples.test.mjs`: 통과.

## 미실행·열린 결정

- **AI가 공식 카탈로그·문법·예제만으로 개발할 수 있는지는 이번에 측정하지 않았다**(실제 AI 실행 없음). 기존 `tools/author-loop`(DX-07)가 스크립트된 작성자로 첫 검사 실패 → 수정 → 서비스 통과를 재고, `author-workflow`, `author-loop` 시험은 통과했다(이 문서의 batch에서 실행). 실제 모델로 재는 일은 확인 필요.
- 결정 필요(D-E5 재확인): 정의 밖 실패 코드 120여 종(`aip-service`의 `error("...")` 호출, 이전 조사는 62종)을 영역 코드(예: `CLI.`)로 등록해 `aip diagnostics`에 싣고 코드 문자열을 바꿀지. 이번에는 설명만 더했고 코드는 그대로다. 추천: 1.0 뒤로 미루되 지금 12개 표를 유지. 코드 문자열을 바꾸면 이를 매칭하는 소비자가 깨진다.
- 설명 표는 첫 실행의 12개만 있다. 나머지(`JOBS_FAILED`, `PRINCIPAL_FAILED` 등 운영자 명령 코드)는 `explain-code`가 아직 모른다.
