# FINAL-01 언어 독립 공개 계약 정본과 Fingerprint

Track A, 2026-12-27. 공개 계약 지문 값은 바꾸지 않았다. 정본 모델과 정본 지문을 **나란히 계산**하고, 두 값을 비교하는 도구와 호환 시험, 이행 전략을 더했다. 지문을 정본 값으로 바꾸는 일은 설계 승인 항목이라 `BLOCKED_DECISION`으로 남긴다(아래 "결정 필요").

## 1. 원래 문제와 재현

`fingerprint_of(ts_module_text)`는 생성된 TypeScript 모듈 **문자열**의 SHA-256이다(`spikes/spike-v5-sdk/src/lib.rs`). 계약의 의미가 아니라 TS 생성기의 출력 표현이 지문의 입력이다. 그래서 의미가 같아도 값이 달라지고, 의미가 달라도 값이 같아지는 곳이 있다. 아래 표는 `aip service diff <후> --against <전> --canonical`로 재현한 것이다(fixture `spikes/spike-v5-sdk/tests/fixtures/contract/wire-types.aip`, 지문은 all-extensions 범위, 이 명령은 이 문서의 `--canonical` 옵션이다).

| 변경 | 기존 지문 | 정본 지문 | 실행 digest | 판정 |
| --- | --- | --- | --- | --- |
| 호출 입력(operation·확장)의 필드 **선언 순서만** 바꿈 | 바뀜 | 같음 | 바뀜 | 기존 지문의 거짓 양성(legacy-only) |
| 필드 `Int(0..9)`를 `Int(0..19)`로 넓힘 | **같음** | 바뀜 | 바뀜 | 기존 지문의 거짓 음성(canonical-only) |
| workflow signal 페이로드에 필드 추가 | **같음** | 바뀜 | 바뀜 | 거짓 음성(canonical-only) |
| 생성 전용 필드의 Text 범위 변경 | 같음(다른 곳에 안 쓰일 때) | 바뀜 | 바뀜 | 거짓 음성 |
| `Email`을 `Text`로 | 바뀜 | 바뀜 | 바뀜 | 일치 |
| nullable을 non-null로 | 바뀜 | 바뀜 | 바뀜 | 일치 |
| operation 추가 | 바뀜 | 바뀜 | 바뀜 | 일치 |
| enum 값 추가 | 바뀜 | 바뀜 | 바뀜 | 일치 |
| 전이 `patch`·`expect`·`input` 범위 변경 | 바뀜 | 바뀜 | 바뀜 | 일치 |
| 읽기 `budget rows`, operation `deadline` | 바뀜 | 바뀜 | 바뀜 | 일치(호출자가 보는 한도로 계약에 둔다) |
| 행 읽기 정책, 전이 `allow`·`from`, operation `allow` | 같음 | 같음 | 바뀜 | 일치(정책은 지문이 아니라 digest가 지킨다) |
| operation `implementation` 이름, 확장 `deadline`, 읽기 `budget deadline·cost` | 같음 | 같음 | 바뀜 | 일치(구현 세부) |
| job `queue`·`priority`, `release count public`, access grant 이름 | 같음 | 같음 | 바뀜 | 일치 |
| 문서 주석, 설명(docs) | 같음 | 같음 | 같음 | 일치 |

같은 표를 시험이 매번 확인한다(`tests/canonical_contract.rs`, 아래 3절). 이 값들은 명령을 실제로 실행해 얻은 것이다(2026-12-27, 이 브랜치의 빌드).

기존 지문이 호출자가 볼 수 없는 것에도 반응하는 곳도 있다. 각각 정본에서는 제외했다.

- 확장 `dependencies`의 `nativePlan`
- 쓰기 확장의 `access` 목록
- 호출 입력 필드의 선언 순서(위 표 첫 줄)

## 2. 식별자별 책임표

한 정의에 지문처럼 쓰이는 값이 여럿 있다. 코드에서 확인한 입력과 쓰이는 곳은 다음과 같다.

| 식별자 | 만드는 곳 | 입력(들어가는 것) | 들어가지 않는 것 | 쓰이는 곳 | 바뀌면 |
| --- | --- | --- | --- | --- | --- |
| **계약 지문(기존, 고정 값)** | `contract_fingerprint_with_apply` / `_with_extensions` / `_with_all_extensions` (`compatibility.rs` `Scope`) | 생성된 TS 모듈 문자열의 SHA-256. 범위 셋: apply, extensions(읽기 전용 값), all-extensions | 정책, 구현 이름, 문서, 행 읽기 정책 | `x-aip-contract` 헤더, `/capabilities.contractFingerprint`, 생성 binding과 Python `CONTRACT_FINGERPRINT`(all-extensions), 호환 manifest의 `oldFingerprint`·`newFingerprint`, 장기 job의 `contract_digest`, workflow의 `contract` | 호출자의 binding이 서버와 달라져 `WIRE.CONTRACT_MISMATCH`(retry never), 이미 큐에 있는 job은 `WIRE.DEPLOYMENT_CHANGED` |
| **계약 지문(정본, 병행)** | `canonical::fingerprint(facts, wire, scope)` | `aip-canonical-contract/1\n` + 정본 JSON(키 정렬, 집합 정렬, I/O는 이름 키, 타입은 wire 의미) | 위와 같고, 호출 입력 선언 순서, `nativePlan`, 쓰기 확장 `access`, workflow 단계 그래프 | 지금은 `aip service catalog --canonical`, `diff --canonical`에서만. 어디에도 저장하지 않는다 | 계약 의미 변경만 |
| **배포(실행) digest** | `spike_v1_fixture::digest(&facts)` | 정규화된 facts 전체. 정책, 구현 이름, 한도, 순서 있는 배열을 포함 | docs(문서) | `<schema>.aip_migrate_meta.facts_digest`, 배포 fence `WIRE.DEPLOYMENT_CHANGED`(`check_deployment_fence`), job의 `deployment_digest`, 이관 계획·저널(`plan_digest`·`old_digest`·`new_digest`) | 서버가 시작한 정의와 DB에 적용된 정의가 다르면 `/ready` 503, 작업 거부 |
| **물리 digest** | `aip-migrate` | `ddl_digest`(생성 DDL), `structure_digest`(실제 catalog) | 계약 | `aip_migrate_meta`, drift 검증 | 수동 DDL 변경 감지 |
| **metadata digest** | docs 투영 | 문서·설명 | 계약, 실행 | 문서 갱신 판단 | 문서 변경만. 지문과 실행 digest는 움직이지 않는다(시험으로 확인) |
| **정책 변경** | 별도 식별자 없음 | 정책(`rows read`, 전이 `allow`·`from`, operation `allow`)은 계약 지문에 들어가지 않고 실행 digest에 들어간다 | | 이관 계획의 `SecurityReview` 표시(`crates/aip-migrate/src/lib.rs`) | 지문은 그대로고 digest가 바뀌므로 배포 fence가 막고, 계획이 사람의 검토를 요구한다 |

COMPATIBILITY.md의 "같은 지문이 같은 정책을 뜻하지 않는다"는 위 표와 시험으로 확인됐다. 정책을 바꾼 변경은 기존 지문도 정본 지문도 바꾸지 않고 실행 digest만 바꾼다. 따라서 **지문만 맞추는 호출자는 정책이 바뀐 서버와도 호환으로 보인다.** 이 분리는 의도된 것이다. 정책 변경의 안전은 지문이 아니라 digest fence와 이관 계획의 `SecurityReview`가 맡는다. 정본 모델도 정책을 넣지 않아 이 책임을 흐리지 않는다.

## 3. 정본 모델 설계

- 코드: `spikes/spike-v5-sdk/src/canonical.rs`. 버전 표지 `aip-canonical-contract/1`.
- **코드 생성 표현과 계약 의미를 분리했다.** 타입은 먼저 와이어 의미 하나(`Base`: Text, Email, Url, Int, Int64, Float, Bool, Decimal(p,s), Id, Uuid, Date, Time, Json, Enum, List, Record와 nullable)로 파싱된다. `ts_type`과 Python 타입 생성기가 같은 파서를 거쳐 나오므로 **TS와 Python 생성기가 같은 정본에서 파생된다.** 생성기 출력 바이트는 바뀌지 않았다(아래 증거).
- 모델의 구성: resource마다 `read`, `apply`, `create`, `compose`, `upsert`, `aggregates`, `readExtensions`, `writeExtensions`와 최상위 `operations`. 집합은 정렬하고 호출 입력·출력은 이름 키로 둔다. 값 범위는 호출자가 넣는 값과 operation 입출력에 포함한다.
- 범위(Scope) 투영: apply는 확장과 operation이 없고, extensions는 읽기 확장·operation·집계·report/window 정의를 더하고, all-extensions는 쓰기 확장까지 더한다. 기존 지문의 세 범위와 같은 경계다.
- 정본 지문은 `"aip-canonical-contract/1\n" + 정본 JSON`의 SHA-256이다.
- 정본에서 **뺀 것**(정책과 구현): 행·필드 읽기 정책, 전이 `allow`·`from`·effects, access grant, 구현 이름, queue, priority, 확장 `deadline`, 읽기 `budget deadline·cost`, `dependencies`, 쓰기 확장 `access`, workflow 단계 그래프.
- 기존 지문이 보지 못하는 것을 **더했다**: 생성·확장 입출력의 값 범위, Text와 Email과 Url의 구분, Int64와 Decimal의 구분, report·window 정의, workflow signal과 페이로드, upsert 키.
- TS `create` 타입은 Time·Url을 `never`로 만든다. 모델은 이를 `acceptsValue:false`로 그대로 옮겨 TS 생성기와 대조한다(FINAL-02의 조사 대상. 별도 문서).

## 4. 병행 계산과 비교 도구

새 명령을 만들지 않고 기존 명령의 옵션으로 노출했다(`product/DEVELOPER-WORKFLOW.md`에 한 단락).

- `aip service catalog <정의> --canonical`은 범위별 기존 지문과 정본 지문, 실행 digest, 정본 모델을 출력한다. `catalogVersion`은 `aip-canonical-catalog/1`, `pinnedFingerprint`는 `legacy`로 표시해 어느 값이 계약인지 헷갈리지 않게 한다. `--public`과 함께 쓰지 않는다.
- `aip service diff <후> --against <전> --canonical`은 기본 보고에 `canonicalContract`를 더한다. `allExtensions`와 `readOnly` 두 값에 기존 지문의 전후, 정본 지문의 전후, `agreement`(`identical`, `both-changed`, `legacy-only`, `canonical-only`)와 의미가 달라진 경로 목록(최대 200개)을 담는다.
- 옵션이 없을 때 두 명령의 출력은 이전과 같다(`crates/aip-service` 단위 시험이 확인).

## 5. 호환 시험

요구 항목과 시험의 대응이다. 모두 실행했다.

| 요구 | 시험 |
| --- | --- |
| 선언 순서만 바뀌면 정본 같음 | `canonical_contract.rs`의 declaration order 시험. 같은 정의를 순서만 바꾼 `wire-types.reordered.aip`는 정본이 같고, 기존 지문과 실행 digest는 움직인다 |
| 코드 생성 표현만 바뀌면 정본 같음 | 표현만 바꾼 텍스트 변경 시험(주석·공백)은 기존 지문이 움직이는 경우에도 정본은 같다. 5가지 작성 형식도 이 경로를 쓴다 |
| 실제 의미 변경(필드 추가, 타입, nullable, operation 추가·삭제)은 정본이 달라진다 | 의미 변경 약 21종 표. 기존 지문이 못 보는 것은 "Int 범위 확대" 하나이고, 정본은 전부 본다 |
| 같은 의미의 5가지 작성 형식은 정본이 같다 | `five_authoring_forms_share_one_canonical_contract`: `wire-types`와 `recruitment`를 `.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`로, 2개 wire와 3개 범위에서 비교 |
| 기존 공개 지문이 변하지 않았다 | `legacy_fingerprint_golden.rs`: 저장소의 모든 `.aip` 141개 정의 × 3 wire × 3 범위의 기존 지문과 생성된 TS 모듈 해시. 정의 실행 digest를 키로 고정한다 |
| 정본 값 고정 | `canonical_golden.rs`와 `tests/golden/canonical/*.json`(검토 가능한 모델 2개) |

기존 지문 골든은 **옛 코드로 먼저 만들고**(기준), 별도 worktree에서 다시 만들어 바이트가 같음을 확인한 뒤, 리팩터링한 코드(생성기가 정본 파서를 쓰는)가 같은 값을 내는지 확인했다. 이후 다른 트랙의 변경(Python 생성기 등)이 합쳐진 현재 main에서도 141개 정의의 지문과 TS 모듈 해시는 한 건도 바뀌지 않았다.

한 가지 시험 설계를 고쳤다. 첫 골든은 Python 모듈 해시와 "저장소의 정의 집합 개수"까지 고정해서, 다른 트랙이 Python 생성기를 바꾸거나 fixture를 추가하면 이 시험이 깨졌다(실제로 main에서 깨져 `62891509`로 고쳤다). 지금은 **실행 digest(같은 facts)를 키로** 지문과 TS 모듈만 고정하고, Python 해시는 뺐다(Python의 `CONTRACT_FINGERPRINT`는 이미 지문으로 덮인다). 정의가 바뀌거나 새로 생기면 비교하지 않는다. 같은 정의가 같은 facts로 다른 지문을 내면 실패한다.

## 6. 이행 전략: 기존 지문, SDK, 배포 데이터

원칙은 **병행 → 비교 → 선택적 추가 → 이중 허용 → 전환(승인 후)** 순서이고, 각 단계를 되돌릴 수 있어야 한다.

### 지금 지문이 박혀 있는 곳

| 위치 | 값 | 저장·고정 여부 |
| --- | --- | --- |
| 생성 TS binding의 `fingerprint`, Python `CONTRACT_FINGERPRINT` | all-extensions | 호출자 코드에 **고정**(재생성 필요) |
| `x-aip-contract` 요청 헤더 | 호출자의 binding 값 | 매 요청. 서버 값과 다르면 `WIRE.CONTRACT_MISMATCH` |
| `/capabilities.contractFingerprint`, `listening` 이벤트 | 서버 값 | 응답 |
| 호환 manifest `aip-operation-compatibility/1,2`의 `oldFingerprint`·`newFingerprint` | 운영자가 만든 파일 | 파일에 **고정** |
| 골든 계약·골든 client·예제 binding, `product/sdk/compatibility.ts`, Python `aip_sdk`, 도구(`smoke.mjs`, `upgrade-drill.mjs`, `proxy-check.mjs`) | 같음 | 저장소 안 고정 |
| **장기 job** `aip_jobs.contract_digest`(PostgreSQL `text`, MySQL `VARCHAR(64) ascii`), 멱등 유일 키 `UNIQUE(owner, operation, contract_digest, deployment_digest, idempotency_key)`, workflow `contract` | all-extensions | **DB에 저장**. lease, 상태 조회, 재생에서 현재 서버 값과 비교하고 다르면 `WIRE.DEPLOYMENT_CHANGED`(`durable.rs`의 세 곳) |

마지막 줄이 이행에서 가장 위험하다. 지문의 계산식만 바꾸면 facts가 그대로여도 **큐에 있는 job이 전부 `WIRE.DEPLOYMENT_CHANGED`로 막히고**, 같은 멱등 키의 재시도가 새 유일 키 튜플을 만들어 **중복 실행**될 수 있다. 정본 지문으로 바꾸더라도 이 열의 값은 건드리지 않거나, 새 값을 쓰는 시점에 job을 비우는 단계가 필요하다. MySQL 열은 64자라 접두사가 붙은 토큰을 담지 못한다(MySQL은 1.0 지원 범위 밖이지만 코드는 있다).

### 단계

1. **병행 계산(완료)**: `canonical::fingerprint`와 `--canonical` 옵션. 저장하지도 보내지도 않는다. 위험 없음.
2. **비교 운영(완료, 도구)**: 릴리스 전에 `diff --canonical`로 `legacy-only`와 `canonical-only` 사례를 조사한다. 현재 저장소 141개 정의 사이에서 정본 지문이 기존 지문과 다른 변화를 내는 경우는 위 표의 범주뿐이다.
3. **선택 추가(완료, 2026-12-27 소유자 승인)**: `/capabilities`에 `canonicalFingerprint` 필드를 **추가**한다. 같은 protocol major 안의 선택 필드 추가라 COMPATIBILITY.md의 규칙 안이다. 헤더와 job 저장 값은 그대로 둔다. 구현: `spikes/spike-v6-transport/src/lib.rs`의 `add_canonical_fingerprint`(서버가 고정한 범위의 기존 지문에서 같은 범위를 찾아 그 범위의 정본 지문을 더한다. 요청 처리와 `/capabilities` 응답 조립 두 곳에서 한 줄씩 호출). `server.rs`는 건드리지 않았다. 필드 이름은 `canonicalContractFingerprint`, 값은 소문자 hex 64자다. 생성 binding에는 넣지 않는다(넣으면 기존 지문이 움직인다). 시험: `spikes/spike-v6-transport/tests/capabilities_canonical.rs`(두 wire, 기존 필드 불변, 같은 범위의 정본 값)와 `product/tests/capabilities-canonical.test.mjs`(실제 서비스에서 `catalog --canonical`과 같은 값, 정본 값은 헤더 핀으로 거부됨, Python `discover()`와 TS 읽기는 새 필드가 있어도 동작).
4. **이중 허용(승인 필요)**: 서버가 `x-aip-contract`에 기존 값 또는 정본 값을 모두 허용한다. 새 SDK는 정본 값을 보낸다. 오래된 SDK와 binding은 계속 동작한다. 이 기간에 호환 manifest는 `oldFingerprint`와 `newFingerprint`에 어느 쪽이든 담을 수 있게 `aip-operation-compatibility/3`으로 올려야 한다(`확인 필요`: manifest 해석 코드가 알 수 없는 값 형식을 거부하는지).
5. **전환(승인 필요, protocol 결정)**: 고정값을 정본으로 바꾼다. 그 전에 (a) job과 workflow의 저장 열은 계속 기존 지문(또는 별도 `contractId` 열)으로 두거나 큐를 비운다, (b) 모든 골든을 한 번에 다시 만든다(한 커밋에서 같은 이유로), (c) 이전 SDK는 이중 허용 기간이 끝나기 전까지 지원한다. protocol major를 올릴지는 소유자 결정이다.

### 배포 데이터

- `facts_digest`(실행 digest)는 정본과 무관하게 그대로다. 이 작업은 어떤 DB 열도 바꾸지 않았고 DDL도 없다.
- 기존 지문은 DB에서 job과 workflow에만 저장된다(위 표). `확인 필요`: `mysql_jobs.rs`와 `mysql_service.rs`가 같은 값을 쓰는지는 코드 읽기만 했고 MySQL을 실행하지 않았다.
- 롤백: 병행 계산 단계는 코드 삭제만으로 되돌린다. 3단계의 추가 필드는 무시하면 된다. 5단계는 백업 복원이다(역방향 이관 없음, COMPATIBILITY.md).

## 7. 결정 필요(BLOCKED_DECISION)

모두 현재 공개 계약 지문 값을 바꾸는 결정이라 진행하지 않았다. 권고안을 함께 적는다.

1. **지문을 정본으로 교체할지.** 결정(2026-12-27): 1.x 동안 기존 지문을 유지하고 교체는 protocol 2.0 후보로 둔다. 원 권고: 1.0 GA에서는 **교체하지 않는다.** 이유는 현재 값이 이미 배포된 binding, manifest, 큐의 job에 박혀 있고, 거짓 양성(선언 순서)과 거짓 음성(범위 확대, signal 페이로드)이 모두 문서화되어 도구로 탐지되며, 정책 변경은 digest fence가 막기 때문이다. 정본은 1.x에서 3단계(선택 필드)까지 더하고, 5단계는 protocol 2.0 후보로 둔다.
2. **wire 토큰 형식.** 접두사(`c1:<64hex>`)와 64자 소문자 hex 중 무엇인가. 서버가 `x-aip-contract`를 소문자 hex 정확히 64자로만 받고(`spikes/spike-v6-transport/src/lib.rs`의 헤더 파싱) MySQL 열이 64자다. 권고: 64자 hex를 유지하고, 정본임은 별도 필드 이름(`canonicalFingerprint`)으로 표시한다.
3. **`/capabilities`와 생성 binding에 정본 지문을 노출할지.** 결정: `/capabilities` 선택 필드만 추가(완료), binding에는 넣지 않는다. 원 권고: `/capabilities`에는 3단계로 추가, binding 본문(지문 입력)에는 넣지 않는다.
4. **계약의 범위.** 정본에서 `nativePlan`, 쓰기 확장 `access`, 호출 입력 선언 순서를 뺐고 범위·Text 종류·report 정의·signal·upsert 키를 넣었다. `budget deadline·cost`, 확장 `deadline`, operation `deadline`은 호출자가 체감하는 한도라서 operation `deadline`과 `budget rows`는 넣고 나머지는 뺐다. 이 경계가 맞는지 소유자 확인이 필요하다.
5. **job·workflow 저장 열**의 장기 정체성(기존 지문 유지, 별도 열, 또는 비우기)은 5단계의 선행 조건이다.

## 8. 실행한 명령과 결과

환경: `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/aip-target-final-a`, PostgreSQL 17 포트 55710.

- `cargo test`(`spikes/spike-v5-sdk`, 전체): 모든 시험 파일 ok, 실패 0. `canonical_contract` 14 passed, `canonical_golden` 2 passed, `legacy_fingerprint_golden` 1 passed.
- `cargo test -p aip-service --lib canonical_catalog`: 1 passed.
- `aip service catalog wire-types.aip --canonical`와 `diff ... --canonical` 실행으로 1절 표를 얻었다(예: 선언 순서만 바꾼 쌍은 `agreement: legacy-only`, `changes: []`).
- 커밋(모두 main에 push): `425ebfd9`(기존 지문 골든 기준선), `4f929d82`(정본 모듈, 시험, 생성기 리팩터링), `cd0a021f`(`--canonical` 옵션), `62891509`(기존 지문 골든을 실행 digest 키로 안정화, Python 해시 제외), 정본 골든 안정화와 이 문서.

## 9. 다른 트랙 파일을 건드린 것

- `spikes/spike-v5-sdk/src/python.rs`(Track D 소유): `try_value_type`이 타입 문자열을 `canonical::parse(...).python(facts)`로 만들게 한 최소 변경 하나. 생성된 Python 바이트는 변하지 않음을 골든으로 확인했다.
- 그 외 Track B·E 소유 파일은 건드리지 않았다.

## 10. 남은 일

- 3단계 이후는 승인 대기다.
- 정본 모델 1.x의 변경 규칙(`aip-canonical-contract/1`에 필드를 더하면 지문이 움직이는 점)은 정본을 실제로 쓰기 시작하기 전에 정해야 한다.
