# FINAL-10 TypeScript·Python SDK 완결성

Track D, 2026-12-27. 구현 커밋 `6445fe92`, `ca8bc487`, `04e24840`(모두 main에 push됨).

## 원래 문제와 재현

TypeScript binding은 읽기 질의·행·쓰기 결과를 계약 타입으로 주고 읽은 행을 descriptor로 검사한다. 생성 Python 모듈은 같은 정의에서 타입이 거의 없었다.

- 저장소의 `.aip` 153개 중 139개가 Python 생성에 성공한다(나머지 14개는 변경 전후 똑같이 생성이 거부된다). 변경 전 생성기의 모듈 139개를 설치한 wheel에 대해 `mypy --strict`로 검사하면 **826개 오류**였다(`dict`에 타입 인자가 없는 `type-arg`가 822개, `ranked-trades`·`public-catalog`의 window helper 추론 오류 2개 등).
- `read_<resource>(client, query: dict) -> list[<Resource>Row]`는 질의의 select·filter·sort를 타입으로 막지 못했고, 돌려받은 행은 검사 없이 `Row`로 단언됐다. TypeScript는 `validateReadRows`가 선택 키 집합, null 허용, 관계 행, 한도를 검사한다.
- 쓰기는 `dict`를 돌려줘 `ok` 분기로 좁혀지지 않았고, `enqueue_*`는 `dict`, job 상태·거절은 타입이 없었다.

## 변경

Python 출력만 바꿨다. TS 생성 출력과 `fingerprint_of`(TS 문자열의 SHA-256)는 그대로다. sem.aip의 `CONTRACT_FINGERPRINT`가 변경 전후 같은 것을 확인했고(`5a7d6be6...`), FINAL-01의 legacy golden은 이 변경으로 값이 바뀌지 않는다(`04e24840`의 diff에 golden 없음).

- `spikes/spike-v5-sdk/src/python.rs`: 자원마다 `<R>Field`(Literal), `<R>Select_<rel>`, `<R>Filter_<field>_<op>`와 `<R>FilterItem`, `<R>Sort`, `<R>Cursor`, `<R>Query`, 관계 행 `<R><Rel>Row`, `<R>Row`, `<R>ReadResult`. 쓰기는 `<R>ApplyOk|Result`, `<R>CreateOk|Result`, `<R>Upsert{Values,Expect,Input,Update,Created,Updated,Result}`, `<Prefix>WriteOk|Result`, 공통 실패 `WriteFailure`. 작업은 `enqueue_*`가 `JobRun`을 돌려주고 `job_result_<op>`이 `validate_operation_output`으로 검사한 출력을 준다. import는 모듈 본문이 쓰는 이름만 만든다(`uses()`).
- `product/python/aip_sdk/__init__.py`: `JobState`, `JobRun`, `JobRejection`, `RetryGuidance`, `WriteFailure`와 읽기 행 검사기 `validate_read_rows`. 공개 메서드의 요청 인자는 `Mapping[str, Any]`, 반환은 `dict[str, Any]`/`list[Any]`. 생성 `read_<resource>`는 `READ_DESCRIPTORS`(TS `readDescriptors`의 행 검사에 필요한 부분)로 행을 검사하고, 어긋나면 값이 없는 `CLIENT.PROTOCOL_ERROR`를 올린다.
- 생성 Python 모듈은 Python 3.9에서 `typing.get_type_hints`가 풀리도록 `Union`/`Optional`만 쓰고 `from __future__ import annotations`를 둔다.
- 시험: `product/tests/python-type-rejection.test.mjs`(설치한 wheel, mypy strict, 가능하면 pyright strict 3.9 대상, 잘못된 호출 16개가 각자의 줄에서만 오류), `product/tests/python_sdk_read_rows_test.py`(5), `sdk-parity-matrix.json`에 행 3개(`read-row-validation`, `write-result-types`, `job-types`, 모두 `idiom`).
- 문서: `product/SDK.md`(읽기 질의·결과·좁히기 규칙), `product/python/README.md`(타입 예제. GETTING-STARTED 앱에 실제로 실행해 확인).

## TS·Python 의미 대조

| 항목 | TypeScript | Python | 판정 |
|---|---|---|---|
| 읽기 select·filter·sort 타입 | binding 계약 타입 | `<R>Query`와 `Literal`·TypedDict | 이번에 맞춤 |
| 관계 결과(to-one null, to-many 목록) | typed | `<R><Rel>Row`, `Optional`/`list` | 이번에 맞춤 |
| 읽기 행 검사 | `validateReadRows` | `validate_read_rows` | 이번에 맞춤 |
| 쓰기·create·upsert·bundle 결과 | 합집합 타입 | `Ok` TypedDict와 `WriteFailure`, `result["ok"] is True`로 좁힘 | 이번에 맞춤 |
| nullable·누락 | optional 필드 | `NotRequired`(3.9/3.10은 typing_extensions) + `Optional` | 맞춤 |
| 집계·Decimal | 문자열 | 문자열, `aggregate_decimal` | 기존. PG17 시험으로 확인 |
| Operation·Job·Stream | typed client | `JobRun`, `job_result_<op>`, 기존 stream | 이번에 맞춤 |
| 서버 오류·재시도 | code·retry | `WriteFailure.retry`, `AipError` | 기존. `failure-contract-parity` 통과 |
| 읽기 cache | tag 무효화 cache(`replaceSession`이 비움) | 없음(의도) | idiom, 매트릭스 `read-cache` |
| 설치한 패키지 | `sdk-package`, `sdk-type-rejection` | wheel 설치 + mypy/pyright | Python 쪽을 이번에 추가 |

## 실행한 명령과 결과

환경: macOS arm64, PostgreSQL 17(포트 55740), Python 3.14와 3.9.6, mypy 2.5와 CI 고정 버전 2.4.0, pyright 1.1.414.

- `mypy --strict`(2.4.0, 설치한 wheel)로 생성 모듈 141개: `Success: no issues found in 141 source files`(2.5도 같다). 변경 전 826 오류.
- `node --test product/tests/python-type-rejection.test.mjs`: pass 2, fail 0(decimal·safe wire). pyright strict(3.9 대상)는 같은 모듈과 소비자에서 오류 0.
- Python 3.9.6에서 `python_sdk_test` + `python_sdk_read_rows_test`: `Ran 159 tests ... OK`.
- `node --test product/tests/sdk-semantic-e2e.test.mjs`(PG17): pass 4, fail 0. `sdk-contract-semantics` 5/5, `public-declarations-parity` 3/3, `sdk-parity-wire` 34/34, `failure-contract-parity` 2/2, `sdk-parity-matrix` 6/6.
- `sdk-package`, `sdk-type-rejection`(TS, npm pack과 strict 소비자): 통과.
- `cargo test`(spike-v5-sdk): `python_create_write_helpers` 3/3, `legacy_fingerprint_golden` 1/1. `v5_2_read_deps_are_sound`는 `AIP_TEST_DATABASE_URL`이 없으면 실패하며 변경 전에도 같다(git stash로 확인).

## 미실행·한계

- Linux에서 실행하지 않았다. 새 시험은 `tools/verify.sh`에 들어 있어 `verify.yml`이 돌릴 때 실행된다(그 CI는 mypy 2.4.0을 설치한다. macOS에서 2.4.0으로 같은 시험을 통과시켰다).
- `aip_sdk` 라이브러리 자체의 `mypy --strict` 오류는 20개 그대로다(변경 전 20). 생성 모듈과 소비자의 타입에는 영향이 없고 내부 narrowing 소음이다. 고치지 않았다.
- pyright는 생성 모듈과 소비자만 검사한다. 라이브러리 전체는 하지 않았다.
- 결정 필요: 생성 Python 모듈의 공개 표면이 바뀌었다(타입, `enqueue_*` 반환, `read_*`의 행 검사). 지문에는 영향이 없다. 서버가 선택하지 않은 키를 돌려주거나 선언과 다른 타입을 주면 `read_*`가 이제 `CLIENT.PROTOCOL_ERROR`를 올린다(TypeScript와 같은 동작). 추천: 그대로 승인. 근거는 TS와 같은 계약이고 정상 서버는 선택한 키만 주기 때문이다.
