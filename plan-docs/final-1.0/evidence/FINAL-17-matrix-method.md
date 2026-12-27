# FINAL-17 기능 매트릭스 재평가: 방법, 분모 출처, 실제로 실행한 확인

평가 기준 main SHA `8eef020f`(작성 시점, 이 문서와 `matrix/` 산출물이 같은 SHA로 생성됨). main은 다른 트랙이 계속 바꾸므로 항목 근거마다 run의 head SHA를 따로 적었다. 산출물은 [feature-matrix.md](../matrix/feature-matrix.md)와 [support-proposal.md](../matrix/support-proposal.md)이고 생성 도구는 `plan-docs/final-1.0/matrix/tools/`에 있다.

## 1. 분모와 정본 경로

세 분모를 합치지 않고 각각 따로 분류했다.

| 분모 | 개수 | 정본 | 쓰는 방법 |
|---|---|---|---|
| 고도화 작업 | 126 | `plan-docs/backend-capability/framework-completeness-checklist-2026-12-06.md` | 상태는 `node plan-docs/backend-capability/status-report.mjs`(현재 DONE 119, RESOLVED_BY_DESIGN 1, IN_PROGRESS 5, BLOCKED_ENV 1)에서 읽었다. 같은 폴더의 `app11-final-tasks-126-2026-12-25.csv`는 12-25 스냅샷이라 상태가 낡았다 |
| 백엔드 기능 감사 | 107 (A01..K02) | `plan-docs/backend-capability/app11-final-capabilities-107-2026-12-25.csv` | 12-25 스냅샷이다. 각 행의 기존 분류를 최신 코드·근거로 다시 판정했고 변경된 17행을 표로 남겼다 |
| 공식 지원 후보 | 19 | `product/SUPPORT.md`(지원 11, 조건부 7, 제외 1)와 `app11-final-support-19-2026-12-25.csv` | 행별 재판정 |

## 2. 판정 규칙

분류 8종은 요청서의 정의를 따른다. 1 제품 기본 경로 실검증, 2 선택 기능 실검증, 3 특정 어댑터만 검증, 4 확장으로 구현 가능, 5 외부 애플리케이션 조합 필요, 6 구현됐으나 미검증, 7 의도적 지원 제외, 8 실제 미구현.

근거 등급은 다음과 같고 T1, T2만 제품 runtime 근거로 센다.

- T1: `aip` 바이너리(또는 설치한 SDK)가 실제 서버와 PostgreSQL 17에 붙는다. `crates/aip-cli/tests/service_flow.rs`, `product/tests/*.mjs`(`product/test-support/service-fixture.mjs`).
- T2: 제품 서버 라이브러리를 실제 HTTP 소켓과 PG로 올려 호출한다. `spikes/spike-v6-transport/tests/*`, `crates/aip-service/tests/*`.
- T3: 핸들러·엔진 함수를 직접 호출한다(`window_read`, `grouped_report_read`, `upsert_public`, v2/v3/v4 직접 시험). T3만 있으면 6이다.
- T4: 단위·mock·fixture·문서·executor 아카이브. 근거로 세지 않는다.

Store 직접 호출과 mock provider(합성 결제·모델·SMS 등)는 제품 runtime 검증으로 세지 않았다. 과거 SHA의 결과를 현재 SHA의 결과로 쓰지 않았고, 각 run의 head SHA와 평가 SHA 사이에 바뀐 비문서 파일 수를 `git diff --name-only`로 세어 표에 넣었다(`gen-matrix.py`의 `changed_since`).

DONE이어도 수용 조건 미달이거나 범위가 과장됐으면 분류를 낮췄다(37개, 표의 경고 표시와 별도 목록).

## 3. 근거를 모은 방법

1. CI: `T=$(gh auth token --user winterholic); GH_TOKEN=$T gh run list/view`로 run id, head SHA, 결론, job 목록을 읽고, `gh run view <id> --log`를 파일로 받아 `tools/index-ci-logs.py`로 `test <name> ... ok/FAILED/ignored` 줄과 expr-apps `PASS/FAIL` 줄을 색인했다. 매트릭스의 `{키/시험 이름}`은 생성기가 이 색인에서 개수를 센다(같은 이름의 중복 실행은 한 번). node 시험(`product/tests/*.mjs`)은 개별 결과를 색인하지 못해 "단계 성공"으로만 적었다.
2. 현재 main의 시험 이름과 파일: 항목마다 `rg`로 시험이 실제로 있는지, 어떤 등급(T1~T4)으로 호출하는지 소스를 읽어 확인했다.
3. 로컬 실행(아래 4)과 탐침.
4. 이 감사가 새로 띄운 CI run은 새 workflow가 아니라 기존 `workflow_dispatch` workflow 개별 실행만이다(`release-candidate.yml`, `release.yml`, `aip-release-gate.yml`은 실행하지 않았다).

## 4. 실제로 실행한 확인

PostgreSQL 17.11, `127.0.0.1:55760`(`/private/tmp/aip-final-f-pg-55760`, 끝나고 정지·삭제), 빌드 SHA `425ebfd9`. 이 빌드 이후 main에 들어온 worker frame 거절(`976b6c03`), canonical contract(`4f929d82`), Python 타입 binding(`6445fe92`), preflight(`ed902e76`) 등은 이 로컬 결과에 반영돼 있지 않다.

| 항목 | 결과 |
|---|---|
| `service_flow` 4개(SEC-01) | 4 passed |
| `tenancy_http` | 22 passed |
| `rate_limit` | 10 passed |
| `window_read`, `upsert_public`, `server_cache_none`, `rollout_http`, `delegation_http`, `principal_lease` | 각 1, 1, 1, 2, 1, 2 passed |
| `aggregate_extended`, `aggregate_sum_product`, `grouped_report` | 2, 2, 3 passed |
| `job_effect_faults`(실제 worker, 30s) | 1 passed |
| `workflow_signals`, `workflow_jobs` | 6, 3 passed |
| `event_resume`, `privacy_http`, `job_queues`, `job_claim_order`, `provider_modules` | 1, 12(+1 ignored), 2, 4, 5 passed |
| `mid_ddl_interruption --ignored`(전용 DB, 200만 행), `large_backfill --ignored` | 1 passed(처음엔 DB 이름 가드로 실패, 지정 DB로 재실행), 2 passed |
| expr-apps `node product/tests/fixtures/expr-apps/run.mjs` | PASS 92 / FAIL 0 / SKIP 0 |
| T1 탐침 4개(`matrix/tools/probes/`) | 모두 SQL oracle과 일치. avg 2.12, countDistinct 2, sumProduct 8.5750, 다중 그룹·NULL 그룹·정렬 보고서, NULL cursor 전체 순회, 중첩 filterTree, fullText, window, 24 동시 upsert가 1행(성공 16 + 재시도 가능한 `WIRE.CONFLICT` 8) |
| `node --test plan-docs/backend-capability/*.test.mjs` | check-crosswalk 5/5, status-report 5/5, coverage-evidence-report 5/6, current-capability-scope-report 0/1, g07-capability-measurement 0/1 |
| `node plan-docs/backend-capability/checklist-progress.mjs --self-test` | 24 passed |

대표 의심 항목 20개 이상을 골랐다. 선정 기준은 (a) DONE인데 근거가 엔진 직접 호출뿐인 것(DATA-01~06, 11~14, 21), (b) CI workflow에 아예 편입되지 않은 것(`large_backfill`, `mid_ddl_interruption`, 탐침), (c) 합성 provider만 있는 것(HTTP-09/10), (d) 체크리스트가 "설계 검토"로 닫은 것(JOB-05/06, EXEC-05/07/10)이다.

## 5. 이 감사가 확인하지 못한 것

- 현재 SHA의 Verify 전체 시험은 없다. `ed902e76`에서 Verify(52064687139)와 SDK semantic e2e(52064691538)가 clippy 단계에서 실패해 시험이 돌지 않았다(`preflight.rs:681` collapsible_if, `spike-v5-sdk` `canonical_contract` very_complex_type, 그 밖에 MySQL·PoC clippy 단계). 그 뒤 해당 줄이 바뀌었으나 `8eef020f`에서 clippy가 통과하는지는 이 감사가 실행하지 않았다: **확인 필요**. 최신 전체 시험 성공 근거는 Verify 52053734922 @`a1251b5a`이고, 평가 SHA까지 파일이 바뀌었다(실행 목록 표의 비문서 변경 수).
- `Object storage` run 52064084206 @`da87735c`는 시험은 통과했지만 마지막 `git diff --check`에서 `product/modules/tests/convert.test.mjs:284`와 `fixtures/convert/pdf-encrypted.pdf`의 공백 오류로 실패 결론이다(다른 트랙 영역).
- node 시험 파일은 개별 통과 여부를 색인하지 못했다. workflow 단계 성공만 근거로 썼다.
- `Operations gaps` 52053737048 @`a1251b5a`는 toxiproxy partition 단계(OPS-09)만 실패했다. 장시간 soak 52049899940(@`df441144`)은 이 문서 작성 시점에 진행 중이라 결과에 쓰지 않았다.
- Linux 전용 항목(Vault, ClamAV, Mailpit, MySQL managed worker, Kafka, RabbitMQ, MinIO, Keycloak)은 CI 결과만 인용했고 로컬에서 실행하지 않았다.
- `product/SUPPORT.md`, 체크리스트, `plan-docs/final-1.0/LEDGER.md`는 수정하지 않았다. 불일치는 support-proposal.md의 "SUPPORT.md와의 차이"에 목록으로만 남겼다.

## 6. 다시 만드는 방법

```sh
cd plan-docs/final-1.0/matrix/tools
# 1) 필요한 run 로그를 gh run view <id> --log 로 받는다
# 2) 로그를 색인한다
python3 index-ci-logs.py logidx.json <run_id>=<log> ...
# 3) 매트릭스와 지원 제안을 생성한다
python3 gen-matrix.py <repo> <logidx1.json,logidx2.json,...> <tasks.json> <csv107> <out.md> <eval-sha>
python3 gen-support.py <tasks.json> <out.md> <eval-sha>
```

`tasks.json`은 `status-report.mjs` 출력(id, status, title)에서 만든 126행 목록이다. 항목 판정 데이터는 `matrix_data_1~3.py`(126행), `matrix_data_audit.py`(107행과 19행)에 있고, 새 run이 생기면 `runs.json`에 run 키를 추가해 근거 문구의 `{키/시험 이름}`이 바뀌도록 했다. 탐침은 `AIP_BIN=<aip> AIP_TEST_DATABASE_URL=<DSN>`을 주고 `node probes/final17-*-probe.mjs`로 실행한다.
