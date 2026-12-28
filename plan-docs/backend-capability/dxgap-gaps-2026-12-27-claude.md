# DX-01, DX-02, DX-07, DX-08, APP-08: 남은 수용 기준 닫기 (2026-12-27, claude)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

창시자 승인(2026-12-26): 권고 설계를 새 공개 계약으로 구현하고 열린 선택은 담당 에이전트가 정한다. 공유 원장(framework-completeness-checklist, remaining-acceptance-register, backend-capability/README.md, STATUS.md)은 고치지 않았다. 항목 상태 변경은 원장 담당이 이 문서를 근거로 한다.

원칙 검사(docs/PRINCIPLES.md §4): 새 문법이나 wire 필드는 없다. DX-01/02는 기본 응답을 바꾸지 않는 opt-in 투영(`aip-public-declarations/1`)과 정적 레지스트리를 더했고, 기존 앱의 facts와 digest는 같다. 나머지 세 항목은 도구와 시험만 더했다.

## 요약표

| 항목 | 수용 기준 | 상태 | 핵심 증거 |
| --- | --- | --- | --- |
| DX-01 | 기능 전체 목록(2026-12-26 추가분 포함), 호출자가 읽을 수 있음 | 충족(로컬 PG+MySQL, Linux CI 아래) | `product/FEATURE-CATALOG.md`(39개 id), `aip service catalog --public`, 런타임 `/capabilities` 투영 |
| DX-02 | 기계 판독 계약 | 충족(같은 증거 + JSON Schema) | `spec/public-declarations.schema.json`, `spec/feature-catalog.schema.json`, CLI = HTTP = TS = Python 동일성 시험 |
| DX-07 | 같은 작업을 여러 에이전트가 수행, 성공·수정 횟수·토큰 측정 | 충족(측정 한계 명시) | `tools/author-loop`, 12회 실행(모델 2종, 작업 4종), 토큰은 런타임 측정값(합계만) |
| DX-08 | fresh checkout에서 사람과 AI가 예제 실행, 오래된 예제 탐지 | 부분 충족: AI와 기계 실행은 증명, 독립된 사람의 확인은 미충족 | `product/templates` 6개, 쿡북, 잠금 파일, 새 clone 실행기, 새 AI 독자 2명 |
| APP-08 | 업무 resource 없이 관리형 계약과 비용·권한 유지 | 충족(PostgreSQL, Node+Python). MySQL 서비스 경로의 같은 시험은 없음 | `job_provider.rs`, `job_convert.rs` |

## DX-01 / DX-02

설계: `plan-docs/decisions/DX-01-02-public-declarations-2026-12-26-claude.md`. 커밋 `ebb69918`.

- 단일 허용 목록 투영기 `aip-public-declarations/1`(`spikes/spike-v5-sdk/src/public_catalog.rs`)과 정적 레지스트리 `aip-feature-catalog/1`. 실행 digest, read-only fingerprint, 정책·기본값 식, `implementation` 이름, access 권한 이름, 비공개 resource, 내부 전이, report·window 계산 정의, compose 출처 맵은 구조적으로 빠진다.
- 노출 경로: `aip service catalog FILE --public`, 인증된 `POST /capabilities`에 정확히 `{"projection":"aip-public-declarations/1"}`(빈 본문 `{}`의 응답은 바이트까지 그대로, 다른 본문은 `WIRE.BAD_REQUEST`), TS `fetchDeclarations`, Python `client.declarations()`.
- 2026-12-26에 추가된 기능이 전부 레지스트리에 있고 `featuresInUse`로 정의별 사용이 보인다: operation stream, `ctx.http.stream`(`operation.stream.outbound`), `ctx.model`(`operation.stream.model`), workflow/wait/signal, priority, upsert, window, privacy(consent, delegation, identity verification, export/erase), rate limit, settle CLI(`jobs.settle`), provider 모듈, Redis TLS. 생성 문서 `product/FEATURE-CATALOG.md`는 `tools/feature_catalog_doc.py`가 최신인지 검사한다.
- 런타임이 관측하는 구성(`runtime.configured`)은 stream, job/workflow/priority/signal(durable 구성), privacy 계열이다. rate limit, provider 모듈, Redis TLS처럼 운영자 설정으로만 아는 기능은 "꺼짐"이 아니라 "관측 불가"로 문서에 적었다. 이 경계는 미충족이 아니라 계약이다.

시험과 명령(모두 로컬 실행, 출력은 커밋 본문과 아래 CI 절 참고):

| 시험 | 명령 | 결과 |
| --- | --- | --- |
| 투영기 단위·누출 오라클 | `cargo test --locked --test public_catalog` (spike-v5-sdk) | 5 passed |
| HTTP, 두 id wire | `cargo test --locked --test capabilities_declarations --test capabilities_protocol` (spike-v6-transport, PG) | 통과 |
| MySQL 8.4 | `cargo test -p aip-service --features mysql --locked --test mysql_read_http -- --ignored` | 1 passed |
| CLI = HTTP = TS = Python | `node --test --test-concurrency=1 product/tests/public-declarations-parity.test.mjs` | 3 passed |
| 스키마, 음성 누출 사례 | `python -m unittest product.tests.public_declarations_schema_test` | 5 OK |
| TS/Python 클라이언트 | `node --test spikes/spike-v6-transport/client/declarations.test.ts`, `python3 -m unittest product.tests.python_sdk_declarations_test` | 2 passed, 2 OK |
| 패키지·parity 회귀 | `node --test product/tests/sdk-package.test.mjs product/tests/sdk-type-rejection.test.mjs product/tests/sdk-parity-matrix.test.mjs` | sdk-package + sdk-type-rejection 6 pass, parity matrix 6 pass |

남은 한계: 모든 기능이 MySQL에서 같은 것은 아니다(레지스트리의 adapter 열이 정본, 지원하지 않는 DB는 `WIRE.ADAPTER_UNSUPPORTED`로 닫힘).

## DX-07

설계: `plan-docs/decisions/DX-07-author-loop-2026-12-26-claude.md`. 커밋 `0741d0c3`.

하네스: `tools/author-loop/eval.mjs`(`init`, `evaluate`, `record-usage`, `report`). 평가 한 번 = `aip service check`(진단 코드·줄·`fix:` 도움말 그대로) + 통과 시 격리 PostgreSQL의 실제 `aip service serve`에 task별 시나리오. 원장에 시도마다 시작 대비 변경 줄 수, 단계, 진단 코드, 시나리오 통과 수, 후보 sha256을 남긴다. 토큰은 런타임이 잰 값(출처 필수)만 넣고 없으면 `unavailable`이다. 하네스 시험: `product/tests/author-loop.test.mjs` 5 pass(모든 task가 시작에서 실패, 정답에서 통과, 일부러 약하게 만든 정답과 오타 정의를 거름, 요약 계산 검증).

실험(2026-12-27, 같은 작업·같은 하네스, 모델 haiku 1, sonnet 2, 작업 4종, 총 12 실행). 원장 JSON은 `plan-docs/backend-capability/dxgap-evidence/author-loop-*.json`. 토큰은 Agent 도구 결과의 `subagent_tokens`(런타임이 센 합계, 입력·출력 구분 없음)다.

| 모델 | 작업 | 성공 | 평가 횟수 | 시작 대비 변경 줄 | 재수정 줄 | 시나리오 | 토큰(측정) |
| --- | --- | --- | --- | --- | --- | --- | --- |
| haiku | notes-archive | 예 | 1 | 7 | 0 | 5/5 | 65953 |
| sonnet-a | notes-archive | 예 | 1 | 7 | 0 | 5/5 | 49525 |
| sonnet-b | notes-archive | 예 | 1 | 8 | 0 | 5/5 | 49161 |
| haiku | tickets-create | 예 | 1 | 4 | 0 | 5/5 | 64776 |
| sonnet-a | tickets-create | 예 | 1 | 1 | 0 | 5/5 | 67407 |
| sonnet-b | tickets-create | 예 | 1 | 4 | 0 | 5/5 | 45872 |
| haiku | stock-ledger | 예 | 1 | 22 | 0 | 7/7 | 69419 |
| sonnet-a | stock-ledger | 예 | 1 | 22 | 0 | 7/7 | 51759 |
| sonnet-b | stock-ledger | 예 | 1 | 22 | 0 | 7/7 | 63054 |
| haiku | stock-fix | 예 | 1 | 5 | 0 | 8/8 | 70297 |
| sonnet-a | stock-fix | 예 | 2 | 5 | 5 | 8/8 | 51031 |
| sonnet-b | stock-fix | 예 | 1 | 5 | 0 | 8/8 | 52508 |

해석(과장하지 않음): 12/12가 통과했고 11개는 첫 평가에서 통과했다. 수정 작업의 sonnet-a만 첫 평가에서 컴파일 진단(`DEF.UNKNOWN_FIELD`, "did you mean `version`?")을 받고 한 번에 고쳤다. 그래서 이 작업들은 모델 사이의 성공률 차이를 가를 만큼 어렵지 않다. 토큰 평균은 haiku 67,611, sonnet 53,790(표본 작아서 비교 주장 안 함; haiku가 더 많이 쓴 것은 관측일 뿐 원인은 `확인 필요`). 시험이 아닌 측정으로 확인된 것: (1) 하네스가 에이전트 루프를 끝까지 구동한다, (2) 토큰이 측정값으로 기록된다, (3) 진단이 한 번의 수정으로 이어진다. 에이전트가 정답 파일을 읽지 못하게 하는 것은 지시일 뿐 강제가 아니다. 모델 효과를 주장하려면 더 어려운 작업과 반복이 필요하다. 이 한계는 DX-07의 "성공률 또는 토큰 절감은 실제 비교 결과가 생긴 뒤에만 주장한다"와 일치한다.

## DX-08

설계: `plan-docs/decisions/DX-08-starter-templates-2026-12-26-claude.md`. 커밋 `c22e3837`, `1a2ab00d`.

- 템플릿 6개(`product/templates/`: private-notes, stock-ledger, visit-counter, ranked-trades, order-compose, order-extension). 각각 정의, 매니페스트, 시드, 시나리오 단계(실제 HTTP·인증·정책)를 가진다. README, `product/COOKBOOK.md`, `templates.lock.json`은 같은 입력에서 생성된다.
- 오래된 예제 탐지: (a) 잠금 파일의 execution digest와 입력 해시, README·쿡북 생성물 일치, (b) 문서 링크와 기능 id를 파일 시스템과 레지스트리에 대조, (c) 단계를 실제로 실행해 컴파일은 되지만 의미가 바뀐 정의를 잡는다. `product/tests/templates.test.mjs` 4 pass가 변형 사본으로 각각을 증명한다(예: 재고 계산식 변경은 `check`를 통과하지만 `run`에서 실패).
- fresh checkout: `tools/fresh-checkout-walkthrough.mjs`가 커밋된 HEAD를 새로 clone하고 README의 명령을 문자 그대로 실행한다(PATH에는 `aip`만). `1a2ab00d` 기준 31개 명령 모두 성공.
- AI 독자 실험: 새 clone에서 haiku(`private-notes`)와 sonnet(`stock-ledger`)이 문서만 보고 따라 했다. 둘 다 같은 결함 두 가지를 보고했다: README가 `aip`를 PATH에 있다고 가정하고, 상대 경로 `AIP_BIN=target/debug/aip`가 외부 target 디렉터리에서 틀렸다. 이 결함은 수정해 반영했다(`1a2ab00d`: PATH, 절대 경로 AIP_BIN, DB 가드 규칙, 성공 출력 안내). 수정 후 독자 재실험은 하지 않았고 새 clone 실행기로만 확인했다(`확인 필요`: 재실험).
- 커버리지: 기능 카탈로그 39개 id 중 8개 id에 실행 템플릿이 있다(`expose.read/apply/create/upsert/window/compose/extension`, `operation.access.apply`). 나머지는 외부 기반(provider, 브로커, Mongo/Redis, 모델)이 필요해 일회용 PostgreSQL로 증명할 수 없어 쿡북이 "템플릿 없음"으로 명시한다.

미충족(정직하게): 독립된 사람이 처음 보는 눈으로 따라 하는 확인. 이 환경에서는 만들 수 없는 증거다. 기계 실행과 새 AI 독자 2명이 그 대용이며 사람 확인은 남은 일이다. 형제 저장소 `aip-starter`는 변경하지 않았고 읽기만 했다.

## APP-08

설계: `plan-docs/decisions/APP-08-sql-free-provider-jobs-2026-12-26-claude.md`. 커밋 `54e2b594`.

기존 `job_convert`(변환기·파서, 마감 강제, 정리)에 더해 `spikes/spike-v6-transport/tests/job_provider.rs`가 업무 테이블 없는 앱에서 loopback 제공자 import 잡을 Node와 Python으로 증명한다.

- 재시도: 시도 1은 503이라 `retryLater`, 시도 2가 import. 제공자 호출은 시도당 1회(2회), effect journal은 시도별 http 효과 2개와 파일 효과 1개. 같은 enqueue key 재요청은 제공자도 파일도 건드리지 않는다.
- 비용: 파일은 한 개만 저장(시도 1에서 쓴 파일을 시도 2가 같은 키로 재사용), 소유 principal의 quota에만 계산, 다른 principal의 비용 0, 전체 시나리오 64 KiB 미만.
- 정리: 끝내 실패한 잡의 시도별 파일 3개는 settlement에서 지우지 않고 만료(run deadline+1일)와 collector sweep으로 회수한다. 이것이 계약이다(결정 기록 3번). 즉시 삭제는 구현하지 않았다.
- 권한: 선언 안 한 endpoint와 bucket은 `WIRE.ACCESS_NOT_DECLARED`, 제공자로 아무것도 안 나가고 저장도 없다. 업무 거절은 재시도 없이 `WIRE.EXTENSION_REJECTED`.
- 우연히 확인한 계약: 같은 키에 다른 내용은 `WIRE.IDEMPOTENCY_MISMATCH`.

명령: `cargo test --locked --test job_provider` (spikes/spike-v6-transport, PG 17 포트 55645): 1 passed, 약 14초. 미충족: MySQL 서비스 경로의 managed 파일+http 잡 시험(하네스에 http integration 구성이 없어 이번에는 만들지 않음), cgroup 자원 한도, 금액 단위 비용.

## 이번에 같이 고친 것

- `spikes/spike-v6-transport/src/tenancy.rs`: 다른 에이전트의 SEC-02 시험이 clippy `type_complexity`로 `verify.yml`을 막고 있어 타입 별칭 하나로 고쳤다(`308bcad3`). 동작 변경 없음.

## Linux CI

로컬 Linux가 없어 GitHub Actions에서 `gh workflow run <wf>.yml --ref main`으로 대상 워크플로를 실행했다. 실행은 개발 워크플로(수동 dispatch)만이며 release*.yml은 건드리지 않았다.

| 워크플로 | run id | 커밋 | 결론 | 증명한 것 |
| --- | --- | --- | --- | --- |
| SDK semantic end-to-end (PG 17) | 51999460370 | `f7e13450` | success | `public-declarations-parity`, `author-loop`, `templates`, `fresh-checkout` 시험 13개 통과(3+5+4+1), 기존 semantic 30개도 통과. DX-01/02 CLI=HTTP=TS=Python, DX-07, DX-08 |
| Database contracts | 51996033893 | `59197e60` | success | MySQL 8.4 `mysql_read_http`의 투영 단언(DX-01/02 MySQL) |
| Linux worker jobs | 51993373921 | `54e2b594` | failure(단계 하나) | `job_provider`와 `job_convert`를 포함한 "durable worker, retry, schedule, webhook and outbox jobs" 단계 success, `mysql-managed-workers` success. 실패한 단계는 "Verify isolated historical application evidence (retired; not current proof) mail delivery and connect-stage recovery"(`fetch failed ECONNREFUSED`)로 이번 변경과 무관하다. 재실행하지 않았다 |
| Verify | 51992042164 | `0741d0c3` | failure | `spike-v6-transport/src/tenancy.rs` clippy `type_complexity`(다른 에이전트의 SEC-02 시험). `308bcad3`에서 고침 |
| Verify | 51995320620 | `59197e60` | failure | 두 실패 모두 이번 변경 밖: `aip-service --test job_effects_cli` stack overflow(로컬에서는 통과, 불안정 `확인 필요`), `spike-v6-transport --test metrics`가 HTTP-12 도움말 문구 "secret"에 걸림. 후자는 `34b0861b`에서 고침. 이 로그에서 내 Node 시험 이름은 나타나지 않았다(게이트가 그 단계까지 가지 못한 것으로 보이며 `확인 필요`). 그래서 위 SDK semantic 워크플로에 같은 시험을 추가해 따로 증명했다 |
| Verify | 52000256967 | `34b0861b` | failure | 남은 실패는 모두 이번 변경 밖: `aip-execution` 격리 시험 `runtime_probe_timeout_keeps_leader_identity_owned_until_cleanup`(`src/isolation.rs:1377`), `aip-cli --test service_boundaries`의 FIFO 시험. 앞선 두 실패(clippy, metrics)는 사라졌고 spike-v6-transport 시험은 통과했다. 게이트가 첫 실패 묶음에서 멈춰 verify.sh의 Node 단계(내 시험 포함)에는 이르지 못했다. 이 시험들의 Linux 증거는 위 SDK semantic 실행이다 |

## 정리

정리 내용과 확인은 최종 보고서에 있다(PG 클러스터, MySQL 컨테이너와 볼륨, 임시 파일, node_modules).
