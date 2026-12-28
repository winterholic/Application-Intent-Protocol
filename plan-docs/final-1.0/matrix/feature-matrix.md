# FINAL-17 전체 기능 매트릭스와 공식 지원 범위 재평가

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

평가 기준 main SHA: `8eef020f` (작성 시점). main은 다른 트랙이 계속 바꾸므로 항목마다 "근거 run의 head SHA"를 따로 적었고, 그 SHA 이후 바뀐 파일은 아래 실행 목록에 센다. 과거 SHA의 결과를 현재 SHA의 결과로 쓰지 않는다. 방법과 한계는 [FINAL-17-matrix-method.md](../evidence/FINAL-17-matrix-method.md), 지원 범위 제안은 [support-proposal.md](support-proposal.md).

## 1. 세 분모와 정본 경로

세 분모는 서로 다른 것이며 합치지 않는다.

| 분모 | 개수 | 정본 파일 | 비고 |
|---|---|---|---|
| 고도화 작업 | 126 | `plan-docs/backend-capability/framework-completeness-checklist-2026-12-06.md` (현재 상태는 `node plan-docs/backend-capability/status-report.mjs`) | 스냅샷 `app11-final-tasks-126-2026-12-25.csv`는 상태가 낡음 |
| 백엔드 기능 감사 항목 | 107 (A01..K02) | `plan-docs/backend-capability/app11-final-capabilities-107-2026-12-25.csv` | 12-25 스냅샷. `classification`·`level`·`currentTaskIds` 열을 쓴다. B06/B07/F02/F05/F06/G02~G04/I06/J06은 UNVERIFIED였고 일부는 이후 작업이 DONE이 됐다 |
| 공식 지원 후보 | 19 | `product/SUPPORT.md` 표(지원 11, 조건부 7, 제외 1) | 판정 근거는 2026-11-21 감사(`723fb474`)이고 12-27에 `a1251b5a`로 재정렬했지만 판정은 그대로 |

126의 현재 체크리스트 상태: DONE 119, RESOLVED_BY_DESIGN 1(DATA-22), IN_PROGRESS 5(OPS-09, OPS-10, OPS-12, DX-08, APP-10), BLOCKED_ENV 1(RT-08).

## 2. 분류 8종과 판정 규칙

| 분류 | 뜻 |
|---|---|
| 1 기본 경로 실검증 | `aip service`의 기본 경로(정의 선언만으로 켜지고 추가 서비스가 필요 없음)에서 T1/T2 근거가 있다 |
| 2 선택 기능 실검증 | 옵트인(worker, privacy, tenancy, 암호화, 스케줄, provider 등)이 필요하지만 PostgreSQL 제품 경로에서 T1/T2 근거가 있다 |
| 3 특정 어댑터만 | MySQL 기능 빌드, Redis/Mongo, MinIO/fake-gcs, Kafka/RabbitMQ, Vault처럼 한 어댑터·한 구현에서만 검증됐다 |
| 4 확장으로 구현 가능 | 제품 primitive는 없고 확장(JS/Python) 코드나 앱 조합으로 구현한다. 체크리스트가 "option A"로 닫은 항목 |
| 5 외부 앱 조합 필요 | 제품 바깥의 게이트웨이·IdP·변환기를 앞에 두어야 한다 |
| 6 구현됐으나 미검증 | 코드나 문서는 있으나 제품 경로 실행 근거가 없거나 합성(mock) provider·샘플 파일뿐이다. IN_PROGRESS 항목 포함 |
| 7 의도적 지원 제외 | 설계 결정으로 제공하지 않는다 |
| 8 실제 미구현 | 구현이 없다 |

근거 등급: **T1** `aip` 바이너리(또는 생성·설치 SDK)가 실제 서버 프로세스+실제 PostgreSQL에 붙는다. **T2** 제품 서버 라이브러리를 실제 HTTP 소켓+PG로 올려 호출한다(`spike-v6-transport` 시험, `crates/aip-service` 시험). **T3** 요청 핸들러·엔진 함수를 직접 호출한다(전송·인증 없음). **T4** 단위 시험·mock·fixture·문서·executor 아카이브(main에 없는 tarball). T1·T2만 제품 runtime 근거로 센다. T3만 있는 항목은 6이다. 다만 이 감사의 로컬 탐침(T1)이 있으면 그 사실과 "CI 미편입"을 적고 1로 둔다. Store 직접 호출과 mock provider는 근거로 세지 않았다.

표 안의 ⚠는 DONE(또는 RESOLVED)이지만 수용 조건이나 범위가 과장돼 재분류한 항목이다. 근거의 `{키}` 표기는 "시험 이름 개수 [run 키]"이며 run 키는 아래 실행 목록이다. node 시험은 개별 결과를 색인하지 못해 workflow 단계 성공으로 적었다.

## 3. 실행 목록 (CI)

모두 `workflow_dispatch` run이다(자동 트리거 없음). 이 감사가 새로 띄운 run은 평가 SHA 부근이고, 그 외는 다른 트랙·이전 작업의 run이다. "비문서 변경"은 해당 run의 head SHA와 평가 SHA 사이의 파일 수다(`plan-docs/`, `docs/`, `.md` 제외).

| 키 | run id | workflow | head SHA | 결론 | 평가 SHA까지 비문서 변경 | 메모 |
|---|---|---|---|---|---|---|
| V | 52053734922 | Verify | `a1251b5a` | success | src 14, tests 60, workflow 1, 기타 14 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | core 단계 성공(결과 줄 3575 중 ok 3522, ignored 52, FAILED 1=의도된 변이 대조), expr-apps 92 PASS. 전체 시험의 최신 성공 근거 |
| V2 | 52064687139 | Verify | `ed902e76` | failure | src 10, tests 39, workflow 1, 기타 10 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | core 단계가 clippy 5곳에서 실패해 시험이 돌지 않았다: aip-service/src/preflight.rs:681 collapsible_if, spike-v5-sdk canonical_contract very_complex_type 등. 현재 SHA 전체 시험 근거 없음 |
| W | 52029883788 | Linux worker jobs | `df1a56f9` | success | src 16, tests 65, workflow 2, 기타 16 (src: crates/aip-cli/src, crates/aip-migrate/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src) | 관리형 worker·Vault·ClamAV·Mailpit·MySQL managed 단계 전부 성공 |
| D0 | 52029886354 | Database contracts | `df1a56f9` | success | src 16, tests 65, workflow 2, 기타 16 (src: crates/aip-cli/src, crates/aip-migrate/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src) | MySQL/MariaDB 계약(D2가 대체) |
| D2 | 52064714784 | Database contracts | `1f6af235` | success | src 9, tests 37, workflow 1, 기타 10 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | MySQL 8.4/MariaDB 계약 최신 |
| F0 | 52025077742 | Focused recovery | `d64e794c` | success | src 30, tests 79, workflow 4, 기타 16 (src: crates/aip-auth/src, crates/aip-cli/src, crates/aip-migrate/src, crates/aip-service/src, spikes/spike-v3-write/src) | DATA 시리즈(F2가 대체) |
| F2 | 52064693642 | Focused recovery | `ed902e76` | success | src 10, tests 39, workflow 1, 기타 10 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | DATA-01..24 엔진·핸들러 수준 시험 최신(제품 HTTP 경로 아님) |
| S | 52048594516 | SDK semantic e2e | `d16c4b9a` | success | src 14, tests 60, workflow 2, 기타 15 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | product/tests/*.mjs 를 실제 aip 바이너리+PG17로 실행(T1) |
| S2 | 52064691538 | SDK semantic e2e | `ed902e76` | failure | src 10, tests 39, workflow 1, 기타 10 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | Check formatting and changed crate Clippy 단계에서 중단(preflight.rs:681). 시험은 돌지 않았다 |
| O | 52053737048 | Operations gaps | `a1251b5a` | failure | src 14, tests 60, workflow 1, 기타 14 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | partition(toxiproxy, OPS-09) 단계만 실패. sdk-parity·platform·service-postgres-17 나머지·service-mysql-84 성공 |
| M | 52053738974 | macOS platform tests | `a1251b5a` | success | src 14, tests 60, workflow 1, 기타 14 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | macOS 시험 |
| X | 52064081676 | Extension execution resources | `da87735c` | success | src 14, tests 54, workflow 1, 기타 13 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | exec03/exec08/extension_abi/job_resource_faults/job_package_isolation/job_convert_module |
| X0 | 52003253352 | Extension execution resources | `d1cca428` | success | src 99, tests 176, workflow 7, 기타 36 (src: crates/aip-auth/src, crates/aip-cli/src, crates/aip-crypto/src, crates/aip-execution/src, crates/aip-migrate/src) | X가 대체 |
| U | 52064079307 | User OAuth | `da87735c` | success | src 14, tests 54, workflow 1, 기타 13 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | user_oauth, oauth_cli, Keycloak 26 |
| U0 | 52011873569 | User OAuth | `8f3b1d97` | success | src 55, tests 152, workflow 6, 기타 26 (src: crates/aip-auth/src, crates/aip-cli/src, crates/aip-execution/src, crates/aip-migrate/src, crates/aip-service/src) | U가 대체 |
| B | 52064084206 | Object storage | `da87735c` | failure | src 14, tests 54, workflow 1, 기타 13 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | 시험은 모두 통과(MinIO/fake-gcs). 마지막 `git diff --check` 단계가 공백 오류로 실패: product/modules/tests/convert.test.mjs:284, fixtures/convert/pdf-encrypted.pdf 줄 끝 공백 |
| B0 | 52003263974 | Object storage | `d1cca428` | success | src 99, tests 176, workflow 7, 기타 36 (src: crates/aip-auth/src, crates/aip-cli/src, crates/aip-crypto/src, crates/aip-execution/src, crates/aip-migrate/src) | B가 대체 |
| K | 52064086723 | External brokers | `da87735c` | success | src 14, tests 54, workflow 1, 기타 13 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | 실제 Kafka·RabbitMQ 컨테이너 |
| K0 | 51933007992 | External brokers | `48b42117` | success | src 134, tests 319, workflow 12, 기타 106 (src: crates/aip-auth/src, crates/aip-cli/src, crates/aip-crypto/src, crates/aip-execution/src, crates/aip-migrate/src) | K가 대체 |
| N | 52064089214 | Native store hardening | `da87735c` | success | src 14, tests 54, workflow 1, 기타 13 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v4-worker/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | Redis ACL/TLS, Mongo replica set retry |
| N0 | 51937365107 | Native store hardening | `8b5d3db6` | success | src 125, tests 287, workflow 10, 기타 98 (src: crates/aip-auth/src, crates/aip-cli/src, crates/aip-crypto/src, crates/aip-execution/src, crates/aip-migrate/src) | N이 대체 |
| AP | 52064443338 | App packages | `4f929d82` | success | src 10, tests 43, workflow 1, 기타 10 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | 패키지 빌드·설치 시험(node 232) |
| DC | 52064441152 | Deployment checks | `4f929d82` | success | src 10, tests 43, workflow 1, 기타 10 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | aip-auth jwt, durable 등 |
| SC | 52064448134 | Service semantic conformance | `4f929d82` | success | src 10, tests 43, workflow 1, 기타 10 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | service_flow 19, core_semantic_fixture |
| CC | 52064445569 | Concurrency contracts | `4f929d82` | success | src 10, tests 43, workflow 1, 기타 10 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | concurrency_probe_http 12 등 |
| W2 | 52064689499 | Linux worker jobs | `ed902e76` | success | src 10, tests 39, workflow 1, 기타 10 (src: crates/aip-cli/src, crates/aip-service/src, spikes/spike-v5-sdk/src, spikes/spike-v6-transport/src) | worker-jobs·mysql-managed-workers 성공. FINAL-09 final-flow 5개 파일(job-events, external-effect, file-permission, approval-restart, outbox-delivery) 단계 포함, W를 대체 |

## 3-1. 로컬 실행 (L)

PostgreSQL 17.11, `127.0.0.1:55760`, 빌드 기준 `425ebfd9`(워크트리 HEAD). 그 뒤 main에 들어온 4개 commit(976b6c03 worker frame 거절, 4f929d82 canonical contract, 6445fe92 Python 타입 binding, ed902e76 preflight)은 반영돼 있지 않다.

| 항목 | 명령(요약) | 결과 |
|---|---|---|
| SEC-01 | `cargo test -p aip-cli --test service_flow -- service_policy_public_count service_check_public_count service_policy_aggregate_noninterference service_policy_caller_filter` | 4 passed, 0 failed |
| SEC-02 | `spikes/spike-v6-transport --test tenancy_http -- --test-threads=1` | 22 passed |
| SEC-12 | `-p aip-execution --test rate_limit` | 10 passed |
| DATA-14 | v6 `window_read` (핸들러 수준) | 1 passed (0.01s) |
| DATA-21 | v6 `upsert_public` | 1 passed |
| DATA-22 | v6 `server_cache_none` | 1 passed |
| OPS-01 | v6 `rollout_http` | 2 passed |
| SEC-07 | v6 `delegation_http` | 1 passed |
| SEC-05 | spike-v3-write `principal_lease` | 2 passed |
| DATA-01.. | spike-v2-read `aggregate_extended`, `aggregate_sum_product`, `grouped_report` | 2+2+3 passed |
| JOB-07 | v6 `job_effect_faults` | 1 passed (30.29s, 실제 worker) |
| JOB-04 | v6 `workflow_signals`, `workflow_jobs` | 6 passed (91.4s), 3 passed (14.0s) |
| RT-02 | v6 `event_resume` | 1 passed |
| SEC-13/14 | v6 `privacy_http -- --skip verification_paths_` | 12 passed, 1 ignored |
| JOB-12 | v6 `job_queues`, `job_claim_order` | 2 passed, 4 passed |
| HTTP-09/10 | `-p aip-service --test provider_modules` | 5 passed |
| OPS-03 | `-p aip-migrate --test mid_ddl_interruption -- --ignored` (전용 DB `aip_test_ops03_midddl`, 200만 행) | 1 passed (처음엔 DB 이름 가드로 실패, 지정 DB로 재실행) |
| OPS-03 | `-p aip-migrate --test large_backfill -- --ignored` | 2 passed |
| APP-10 | `node product/tests/fixtures/expr-apps/run.mjs` | PASS 92 / FAIL 0 / SKIP 0 |
| DATA-01~03 | `tools/probes/final17-aggregate-probe.mjs` (T1: aip 바이너리+PG+HTTP) | avg 2.12, countDistinct 2, sumProduct 8.5750 가 SQL oracle과 일치 |
| DATA-04~06 | `tools/probes/final17-report-probe.mjs` (T1) | 값+월 다중 그룹, NULL 그룹, 합계 내림차순이 oracle과 일치 |
| DATA-11~14 | `tools/probes/final17-read-probe.mjs` (T1) | NULL cursor 전체 순회, 중첩 filterTree, fullText, window, report 확인 |
| DATA-21 | `tools/probes/final17-upsert-probe.mjs` (T1) | 24 동시 upsert → 1행, hits=15(성공 수-1), 타 주체는 `WIRE.MISSING_TARGET` |
| G-07 | `node --test plan-docs/backend-capability/*.test.mjs` | check-crosswalk 5/5, status-report 5/5 통과. coverage-evidence-report 5/6, current-capability-scope-report 0/1, g07-capability-measurement 0/1 |

탐침 4개는 이 폴더의 `tools/probes/`에 두었고 CI에는 편입돼 있지 않다.

## 4. 요약

### 126개 작업

| 분류 | 개수 |
|---|---|
| 1 기본 경로 실검증 | 42 |
| 2 선택 기능 실검증 | 41 |
| 3 특정 어댑터만 | 7 |
| 4 확장으로 구현 가능 | 6 |
| 5 외부 앱 조합 필요 | 6 |
| 6 구현됐으나 미검증 | 18 |
| 7 의도적 제외 | 6 |
| 8 실제 미구현 | 0 |
| 합계 | 126 |

체크리스트 상태와 분류의 교차(119 DONE 중 몇 개가 실제로는 어디에 속하는가):

| 체크리스트 상태 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 합계 |
|---|---|---|---|---|---|---|---|---|---|
| DONE | 42 | 41 | 6 | 6 | 6 | 13 | 5 | 0 | 119 |
| RESOLVED_BY_DESIGN | 0 | 0 | 0 | 0 | 0 | 0 | 1 | 0 | 1 |
| IN_PROGRESS | 0 | 0 | 0 | 0 | 0 | 5 | 0 | 0 | 5 |
| BLOCKED_ENV | 0 | 0 | 1 | 0 | 0 | 0 | 0 | 0 | 1 |

### 107개 감사 항목 (재분류)

| 분류 | 개수 |
|---|---|
| 1 기본 경로 실검증 | 37 |
| 2 선택 기능 실검증 | 42 |
| 3 특정 어댑터만 | 8 |
| 4 확장으로 구현 가능 | 9 |
| 5 외부 앱 조합 필요 | 2 |
| 6 구현됐으나 미검증 | 6 |
| 7 의도적 제외 | 2 |
| 8 실제 미구현 | 1 |
| 합계 | 107 |

### 19개 공식 지원 후보

| 분류 | 개수 |
|---|---|
| 1 기본 경로 실검증 | 14 |
| 2 선택 기능 실검증 | 5 |
| 3 특정 어댑터만 | 0 |
| 4 확장으로 구현 가능 | 0 |
| 5 외부 앱 조합 필요 | 0 |
| 6 구현됐으나 미검증 | 0 |
| 7 의도적 제외 | 0 |
| 8 실제 미구현 | 0 |
| 합계 | 19 |

## 5. 126개 작업 표

| ID | 제목 | 체크리스트 | 분류 | 근거 | 주의·한계 |
|---|---|---|---|---|---|
| G-01 | 기준선 고정 및 기존 105개 갭 재판정 | DONE | 1 기본 경로 실검증 | plan-docs/backend-capability/check-crosswalk.test.mjs, status-report.test.mjs (CI V에서 실행, L:로컬 5/5·5/5 통과) | 프로세스 항목. 105→126 교차표 검사만 보증한다. 제품 기능 근거가 아니다. |
| G-02 | 오늘 안정화 10묶음 검증 | DONE | 1 기본 경로 실검증 | Verify run 52053734922 @a1251b5a 성공(core 단계, 결과 줄 3575 중 ok 3522 ignored 52 FAILED 1=의도된 변이 대조) | 고정 SHA a1251b5a 한정. 이후 main이 바뀌었으므로 현재 SHA 값은 V2(ed902e76) 결과를 따른다. |
| G-03 | 제품 경로와 PoC 분리 | DONE | 1 기본 경로 실검증 | product/tests/package-boundaries.test.mjs, crates/aip-cli/tests/service_boundaries.rs (CI V) | 프로세스 항목. PoC와 제품 경로 분리를 검사한다. spike-v* crate는 제품 핵심 의존이라 삭제 대상이 아니다. |
| G-04 | 기능 지원 문서 최신화 | DONE | 6 구현됐으나 미검증 ⚠ | product/SUPPORT.md 와 OPERATIONS.md/SEC-02·SEC-09 문서의 상충을 이 감사가 직접 확인 | DONE이지만 문서 간 상충이 남았다: SUPPORT 13행(tenant 제외) 대 SEC-02 구현, 암호화 행 대 OPERATIONS SEC-09, 16행 OI-X2 대 EXEC-01 DONE, 18행 대시보드 없음 대 OPS-08. support-proposal.md 차이 목록 참조. |
| G-05 | 제품 CI 검증 기준 | DONE | 1 기본 경로 실검증 | workflow 목록과 run id@SHA를 이 문서 머리에 분리 기록(실패·취소·대기는 통과로 세지 않음) | 프로세스 항목. 이 감사가 같은 규칙을 적용했다. |
| G-06 | 비교 기준선 구축 | DONE | 6 구현됐으나 미검증 ⚠ | 비교 기준선 문서(plan-docs/backend-capability 의 g06 계열)만 있다. CI·로컬 실행 근거를 찾지 못함 | 공식 문서 인용 비교표로, 비교 대상 프레임워크 코드를 실제로 돌린 근거는 확인 필요. |
| G-07 | 지원 매트릭스와 측정 자동화 | DONE | 6 구현됐으나 미검증 ⚠ | plan-docs/backend-capability/{coverage-evidence-report,current-capability-scope-report,g07-capability-measurement}.test.mjs 가 현재 main에서 실패(로컬: 5중 1, 1중 1, 1중 1 실패), CI 어느 workflow에도 편입되지 않음 | 측정 자동화가 DONE이지만 그 시험이 최신 체크리스트와 어긋나 실패한다(스냅샷이 12-25 기준). 자동 검출이 기능하지 않는다. |
| DATA-01 | AVG | DONE | 1 기본 경로 실검증 | L:final17-aggregate-probe(aip 바이너리+PG17, avg=2.12 가 SQL oracle과 일치), 엔진 `aggregate_extended` 2 ok [V], `aggregate_extended` 2 ok [F2] | groupKey가 있는 집계 한정, MySQL 미지원. 제품 경로 회귀 시험은 CI에 없다(탐침만). service_flow의 avg 거절은 groupKey 없는 정의의 거절이다. |
| DATA-02 | COUNT DISTINCT | DONE | 1 기본 경로 실검증 | L:final17-aggregate-probe(countDistinct=2, oracle 일치), `aggregate_extended` 2 ok [V], `aggregate_extended` 2 ok [F2] | CI에는 엔진 수준(T3) 시험만. 제품 HTTP 회귀는 탐침만. |
| DATA-03 | 계산 집계 | DONE | 1 기본 경로 실검증 | L:final17-aggregate-probe(sumProduct=8.5750, oracle 일치), `aggregate_sum_product` 2 ok [V], `aggregate_sum_product` 2 ok [F2] | PostgreSQL 한정(MySQL 미지원). CI에는 엔진 수준 시험만. |
| DATA-04 | 다중 GROUP BY | DONE | 1 기본 경로 실검증 | L:final17-report-probe(값+월 다중 그룹, NULL 그룹, 합계 정렬이 oracle과 일치), `grouped_report` 3 ok [V], `grouped_report_read` 1 ok [V] | 옵트인 선언(expose report), PostgreSQL 한정. CI에는 핸들러/엔진 수준 시험만(T3). |
| DATA-05 | 날짜·시간 그룹화 | DONE | 1 기본 경로 실검증 ⚠ | L:final17-report-probe(1월 31일 23:30Z 행이 1월 버킷으로 들어감), `grouped_report` 3 ok [F2] | UTC 월/주/일 버킷만 구현. 수용 문구의 '타임존 경계'는 호출자 지정 업무 타임존이 없어 미충족(체크리스트 12-09가 스스로 인정). 업무 타임존이 필요하면 확장 후처리. |
| DATA-06 | HAVING 및 집계 결과 정렬 | DONE | 1 기본 경로 실검증 | L:final17-report-probe(sumDesc 정렬·limit), `grouped_report` 3 ok [V] | 정렬은 합계 내림차순 등 허용 목록 한정, 보고서에 페이지(cursor)는 없고 limit만. HAVING은 최소 건수(minCount) 한정. |
| DATA-07 | 집계 타입 확장 | DONE | 1 기본 경로 실검증 | `semantic-definition-matrix` 단계 성공 [S]: Decimal-sum, Int-min-per-group(제품 경로, CI S 통과), `aggregate_extended` 2 ok [V] | Decimal min/max·sum 제품 경로 근거는 S(d16c4b9a). 현재 SHA 재실행은 S2 결과를 따른다. |
| DATA-08 | 관계 필드 필터 | DONE | 1 기본 경로 실검증 | product/tests/semantic-definition-matrix.test.mjs 의 relation null predicate 항목(S), spikes/spike-v2-read/tests/ref_filter_visibility.rs (V) | 숨겨진 관계가 필터 oracle이 되지 않는 검사는 엔진 수준(T3). 제품 경로는 NULL 술어까지. |
| DATA-09 | 관계 필드 정렬 | DONE | 1 기본 경로 실검증 | semantic-definition-matrix 의 relation sort + cursor 항목(S), expr-apps saas cursor-pagination-with-filter-and-sort (V) |  |
| DATA-10 | 다단계 관계 탐색 | DONE | 1 기본 경로 실검증 | expr-apps saas one-to-many-traverse-and-aggregate-count, teamdocs D7 (V); `nested_traverse` 3 ok [V] | 2~3단계 깊이의 정책 상속은 엔진 수준 시험만(T3). |
| DATA-11 | NULL cursor 페이지 | DONE | 1 기본 경로 실검증 | L:final17-read-probe(NULL 경계가 섞인 cursor 전체 순회가 정렬 oracle과 같음), `nullable_cursor` 2 ok [V], `nullable_cursor` 2 ok [F2] | nullableCursor는 정의에서 명시해야 연다. CI에는 엔진 수준 시험만(탐침은 CI 미편입). |
| DATA-12 | 복합 검색 조건 | DONE | 1 기본 경로 실검증 | L:final17-read-probe(filterTree 중첩 AND/OR/NOT 결과가 SQL oracle과 같음), `filter_tree` 3 ok [V], `filter_tree` 3 ok [F2] | booleanFilter 예산을 정의에서 열어야 한다. CI에는 엔진 수준 시험만(탐침은 CI 미편입). |
| DATA-13 | Full-text search | DONE | 1 기본 경로 실검증 | L:final17-read-probe(fullText 결과), semantic-definition-matrix 의 fullText 항목(S), `full_text` 2 ok [V] | PostgreSQL tsvector 한정. 언어·랭킹 선택은 확인 필요. |
| DATA-14 | Window function | DONE | 1 기본 경로 실검증 | L:final17-read-probe(rank/sum window 결과 확인), L:window_read(1 passed, 핸들러 수준), mysql_window_read (D) | PostgreSQL·MySQL 8. 윈도 계산은 정책 통과 행 위에서만. 일반 SQL window는 아님(선언된 projection 한정). |
| DATA-15 | 복잡한 서브쿼리·CTE | DONE | 7 의도적 제외 ⚠ | plan-docs/backend-capability/data-security-decision-review-2026-12-08.md (설계 검토). 기능 근거는 DATA-04/08의 declared report·correlated EXISTS 재사용 | 일반 서브쿼리·CTE는 제공하지 않고 두 사례를 기존 기능으로 조합하는 것으로 DONE 처리됐다. 기능이 아니라 의도적 제외다. |
| DATA-16 | 산술·표현식 | DONE | 1 기본 경로 실검증 | `expr_arith_http` 1 ok [V], `expr_arith` 45 ok [V], `expr_compose_bundle_http` 1 ok [V], expr-apps (V) | typed 산술식(0 나누기·overflow·반올림)은 엔진과 HTTP 모두 시험. 시간 산술 일반화는 아님. |
| DATA-17 | 배열 타입 | DONE | 2 선택 기능 실검증 ⚠ | `lib` 17 ok [F2](worker 왕복), product/tests/sdk-contract-semantics.test.mjs (S), python_sdk_test.py (FakeServer) | 확장 입출력·operation output의 List 한정. 저장 필드 배열은 구현하지 않았다(SUPPORT 2행: 저장 필드에 Float·Int64 없음). 수용 문장은 '배열 타입'이라 저장 타입까지 읽힌다. |
| DATA-18 | 구조화된 객체 타입 | DONE | 2 선택 기능 실검증 ⚠ | `lib` 17 ok [F2](worker 왕복), semantic-definition-matrix(S) | 확장 입출력 한정 구조화 객체. 저장 필드 중첩 객체는 Json으로만. |
| DATA-19 | Float 및 큰 정수 | DONE | 2 선택 기능 실검증 ⚠ | product/tests/sdk-contract-semantics.test.mjs (S, Float·Int64 wire), `lib` 17 ok [F2] | 확장 I/O와 operation output 한정 Float·Int64. 저장 필드 Float·Int64는 없다. 공식 지원 판정은 SUPPORT가 그대로 유지. |
| DATA-20 | Bulk 작업 | DONE | 1 기본 경로 실검증 | expr-apps orders/target-a A1~A5, storefront S1~S4 (V), `bundle_http` 1 ok [V], `expr_bundle_lock_order_http` 1 ok [V] | 원자 묶음(bundle/compose)이 전부이며 항목별 부분 성공·벡터화 create는 없다(체크리스트가 명시). |
| DATA-21 | 복합 upsert 및 uniqueness | DONE | 1 기본 경로 실검증 | L:final17-upsert-probe(24 동시 요청 → 1행, hits=15=성공-1, 타 주체는 MISSING_TARGET), L:upsert_public(1 passed, 핸들러 수준), mysql_upsert_http (D) | CI의 제품 경로 근거는 호환 공존 시험 일부뿐이고 upsert 자체의 HTTP 회귀는 핸들러 수준(T3). 탐침은 CI 미편입. 한 행에 동시 요청이 몰리면 재시도 가능한 WIRE.CONFLICT가 나온다(클라이언트 재시도 필요). |
| DATA-22 | 조회 캐시 | RESOLVED_BY_DESIGN | 7 의도적 제외 | L:server_cache_none(1 passed), `no_server_cache` 1 ok [V] | 서버 결과 캐시가 없다는 설계로 RESOLVED_BY_DESIGN. SDK 로컬 캐시는 별개. 기능이 아니라 의도적 제외. |
| DATA-23 | 검증·정규화 | DONE | 1 기본 경로 실검증 | `value_boundary` 2 ok [V], `scalar_email_date` 5 ok [V], product/tests/sdk-contract-semantics.test.mjs (S) | 공통 경계값·정규화(Time/Date/Decimal)만. 자동 trim·Unicode 정규화·이메일 정규화는 없다. |
| DATA-24 | 인덱스·쿼리 진단 | DONE | 6 구현됐으나 미검증 ⚠ | `diagnostics` 29 ok [V], [historical source retired] 3 ok [V], 정의 수준 index 조언(DX-05 dev-checks) | 수용 문장은 '실제 DB 측정'이지만 근거는 정의 기반 조언과 EXPLAIN 시험까지다(체크리스트가 '라이브 advisor 아님'이라 적음). 실 부하 측정 근거는 확인 필요. |
| SEC-01 | 공개 count 가시성 | DONE | 1 기본 경로 실검증 | L:service_flow 4 passed(service_policy_public_count, service_check_public_count, service_policy_aggregate_noninterference, service_policy_caller_filter; 실제 aip 바이너리+HTTP+PG17), `service_flow` 12 ok [V] |  |
| SEC-02 | 테넌트 자동 격리 | DONE | 2 선택 기능 실검증 | L:tenancy_http 22 passed(spike-v6, HTTP 서버+PG17), `tenancy_http` 22 ok [W2], `tenancy_surfaces_http` 17 ok [W2], product/tests/sdk-tenant.test.ts (W) | `aip service tenancy enable`(마이그레이션 역할)과 runtime 역할 BYPASSRLS 금지가 필요한 옵트인. MySQL은 `mysql_tenancy_http` 7 ok [D2](기능 빌드). SUPPORT.md 13행은 아직 '제외, 구현 없음'이라 상충. |
| SEC-03 | 재사용 RBAC/ABAC | DONE | 1 기본 경로 실검증 | expr-apps teamdocs D1~D10(멤버십 폐기·강등·다중 조직, V), saas role-negatives, community moderation-hide-restore | 범용 RBAC 엔진이 아니라 재사용 가능한 `access` 선언 술어. 근거는 대표 앱 시나리오(T1)이고 SEC-03 전용 시험 이름은 없다. |
| SEC-04 | 참조·위임 권한 | DONE | 1 기본 경로 실검증 | L:tenancy_http, expr-apps storefront S10(직접 create로 합계·상태 위조 불가), `create_ref_visibility` 1 ok [V], `foreign_key_refusal` 1 ok [V] | SEC-04 전용 HTTP 시험은 sec04 문서의 실행 기록(executor)이고 CI 편입 여부는 확인 필요. |
| SEC-05 | 재인가 원자성 | DONE | 1 기본 경로 실검증 | L:principal_lease 2 passed(spike-v3-write), L:tenancy_http, `principal_lease` 2 ok [W2], mysql_lease_http (D) | lease 예산·재인가는 쓰기 엔진 수준 시험과 HTTP 수준을 함께 확인했다. |
| SEC-06 | API Key 및 기계 인증 | DONE | 5 외부 앱 조합 필요 ⚠ | plan-docs/backend-capability/sec06-real-idp-machine-grant-2026-12-25.md, sec06-machine-jwt-native-2026-12-25.md (executor 기록물, CI 아님), crates/aip-auth/tests/jwt.rs (V) | DONE의 의미는 '외부 IdP client_credentials JWT로 기계 인증'이다. 제품이 API key를 발급·회전·폐기하는 기능은 없다(체크리스트가 '네이티브 일반 API-key 발급 아님'이라 명시). 외부 IdP 조합 필요. 실 Keycloak 증거는 executor 기록이라 현재 SHA CI 근거가 없다. |
| SEC-07 | 관리자 대리·위임 접근 | DONE | 2 선택 기능 실검증 | L:delegation_http 1 passed, `delegation_http` 1 ok [W2], `delegation_cli` 1 ok [W2], product/tests/sdk-on-behalf-of.test.ts (F) | 관리자 대리 접근은 서비스 구성 옵트인. MySQL은 읽기 경로만(mysql_read_http). |
| SEC-08 | 외부 IdP 호환 | DONE | 1 기본 경로 실검증 | crates/aip-auth/tests/jwt.rs, crates/aip-auth/tests/durable.rs (`lib` 769 ok/1 FAILED/3 ignored [V] 포함), `lib` 124 ok [W2] | 외부 IdP 호환은 JWT/JWKS 검증(issuer·audience·kid 회전·fail-closed)까지다. 실제 상용 OIDC 계정 연동은 없다. Keycloak 실제 provider 근거는 HTTP-06(U)에 있다. |
| SEC-09 | 저장 암호화 | DONE | 2 선택 기능 실검증 | `encryption_e2e` 1 ok [W2], `encryption_runtime_test` 25 ok [W2], `encryption_rekey` 13 ok [W2], product/tests/encryption-served.test.mjs (W) | 옵트인 필드 암호화. PostgreSQL 관리형 경로 한정. MySQL은 거절 시험(`encryption_mysql_refusal` 1 ok [D2]). 클라우드 KMS 어댑터 없음. owner scope·확장 create는 제외. SUPPORT 표의 '게이트 닫힘' 서술과 불일치. |
| SEC-10 | 비밀 관리 | DONE | 3 특정 어댑터만 | `secrets_vault` 3 ok [W2](실제 Vault dev server 4개, 이 중 CI V에서는 ignored) | Vault 호환 provider 한정(클라우드 KMS 범위 밖). 시험이 #[ignore]라 Verify가 아니라 Linux worker jobs에서만 돈다. |
| SEC-11 | 감사 범위 | DONE | 1 기본 경로 실검증 | `audit_scope` 1 ok [W2], `audit_trace` 2 ok [W2], `audit_cli` 1 ok [W2], `audit_create` 1 ok [V] | 감사 범위(append-only, trace id 열)는 spike-v6 서버와 CLI 시험. d64e794c 이후 spike-v6 tenancy/privacy 소스가 바뀌어 W(df1a56f9)가 재확인. |
| SEC-12 | Rate limit·quota 확장 | DONE | 1 기본 경로 실검증 | L:rate_limit 10 passed(aip-execution), `rate_limit` 10 ok [W2], `rate_policy_config` 1 ok [W2], `egress_limit` 5 ok [W2] | 속도 제한은 aip-execution 라이브러리 시험 + 설정 거절 시험. 다중 노드 공유 한도는 확인 필요. |
| SEC-13 | 본인 확인 및 계정 수명 (K01) | DONE | 2 선택 기능 실검증 | L:privacy_http 12 passed 1 ignored(--skip verification_paths_), `privacy_http` 12 ok/1 ignored [W2], privacy_cli | 옵트인(privacy 설치). 실제 SMS/메일 provider 없이 서명 gateway + Mailpit만. 타이밍 측정은 같은 호스트. MySQL은 거절. |
| SEC-14 | 동의 및 개인 데이터 수명 (K02) | DONE | 2 선택 기능 실검증 | L:privacy_http, `privacy_http` 12 ok/1 ignored [W2], `consent_gate` 1 ok [W2], `privacy_http` 1 ok [B](MinIO 객체 삭제) | 동의·삭제 옵트인. MySQL은 거절(privacy_mysql_refusal). |
| EXEC-01 | 확장 ABI 안정화 | DONE | 2 선택 기능 실검증 | `extension_abi` 1 ok [X](da87735c 최신 실행), `extension_abi` 1 ok [W2], `extension_unix` 1 ok [M] | 옵트인(workers 구성). 프레임 ABI는 a1251b5a 이후 976b6c03(알 수 없는 frame 거절)과 spec/extension-abi.frames.json 이 바뀌었다. V2·W2 결과로 재확인 필요. SUPPORT 16행은 아직 'ABI 확정 전(OI-X2)'. |
| EXEC-02 | 확장 타입 계약 | DONE | 2 선택 기능 실검증 | `lib` 17 ok [F2](worker 왕복), `job_convert_module` 1 ok [X], product/tests/sdk-contract-semantics.test.mjs (S) | DATA-17/18/19와 같은 범위 한정(확장 입출력). |
| EXEC-03 | 확장 접근 능력 | DONE | 2 선택 기능 실검증 | `exec03_extension_access` 1 ok [X](da87735c), `exec03_extension_access` 1 ok [W2], `mysql_exec_contracts` 1 ok [W2] | PostgreSQL은 ctx.data.read/apply/create. 암호화 리소스의 확장 create는 제외. |
| EXEC-04 | 중간 결과 조합 | DONE | 1 기본 경로 실검증 | expr-apps orders/target-a·target-b, storefront S1~S4 (V), `expr_refs_http` 1 ok [V], `expr_compose_bundle_http` 1 ok [V] | backward-only typed refs, 선언 묶음 안에서만. MySQL은 `mysql_exec_contracts` 1 ok [W2]. |
| EXEC-05 | 조건 분기·반복 | DONE | 4 확장으로 구현 가능 ⚠ | plan-docs/backend-capability 의 option A 판정(EXEC-05)과 executor 아카이브. CI·main 시험 없음 | 조건 분기·반복은 제품 기능이 아니라 확장(JS/Python) 코드로 쓴다는 결론으로 DONE. 선언형 분기/반복은 없다. |
| EXEC-06 | 업무 규칙 재사용 | DONE | 2 선택 기능 실검증 | exec06 'named rule shared paths' (worker fixture, `durable_nested_recovery` 7 ok [W2], executor 문서 job01-exec06-managed-acceptance) | 재사용 단위는 선언 술어/check/invariant와 확장 안의 named rule. 읽기·쓰기·job 세 경로에서 같은 규칙을 한 번만 쓰는 시험의 CI 위치는 확인 필요. |
| EXEC-07 | 트랜잭션 세부 제어 | DONE | 7 의도적 제외 ⚠ | plan-docs/backend-capability/exec07-detailed-transaction-native-2026-12-25.md (executor), 기존 원자 쓰기 시험 `write_isolation` 2 ok [V] | savepoint·전파·격리 수준 선택은 제공하지 않기로 했다(단일 원자성 원칙). DONE은 '비교 결과 제외'다. |
| EXEC-08 | 업무 오류 계약 | DONE | 2 선택 기능 실검증 | `exec08_error_classes` 1 ok [X](da87735c), `exec08_error_classes` 1 ok [W2], `ctx_deadline` 2 ok [W2] | WIRE.EXTENSION_REJECTED 등 업무 거절/인프라 오류 구분. 읽기·쓰기·job 공통. |
| EXEC-09 | 재사용 확장 모듈 | DONE | 2 선택 기능 실검증 | `shared_extension_module_two_apps` 1 ok [W2], `job_nested_module_pin` 1 ok [W2], `job_convert_module` 1 ok [X] | 두 앱 공유와 accepted-version 고정. 전체 의존 그래프 점검은 범위 밖. |
| EXEC-10 | Middleware/Interceptor 대안 | DONE | 7 의도적 제외 ⚠ | plan-docs/backend-capability 의 EXEC-10 option A 판정(executor), main 시험 없음 | 범용 middleware/interceptor는 만들지 않는다. 인증·감사·정책은 서버가 강제하므로 별도 hook 없음. |
| EXEC-11 | 확장 실행 리소스 | DONE | 2 선택 기능 실검증 | `job_resource_faults` 1 ok [X](cgroup v2, da87735c), `job_package_isolation` 1 ok [X], `ctx_deadline` 2 ok [W2], macOS `extension_lifetime` 1 ok [M] | Linux Bubblewrap/cgroup 근거는 강하다. macOS Seatbelt 한계는 M(a1251b5a)의 수명·unix 시험까지이고 CPU·메모리 한도는 Linux 전용. |
| EXEC-12 | 특수 알고리즘 escape hatch | DONE | 2 선택 기능 실검증 | `job_special_algorithm_isolation` 1 ok [W2], `job_convert_module` 1 ok [W2] | sandbox 안에서 설치 패키지(numpy 등) 실행. 네트워크·호스트 파일 차단 시험. 설치 단계 네트워크가 필요한 CI 의존. |
| JOB-01 | 중첩 Job 복구 | DONE | 2 선택 기능 실검증 | `durable_nested_recovery` 7 ok [W2](7), `durable_multi_instance` 2 ok [W2], `durable_commit_classification` 4 ok [V] | PG 정식. MySQL은 `mysql_managed_jobs` 12 ok [W2](기능 빌드). |
| JOB-02 | Job DAG 의존성 | DONE | 2 선택 기능 실검증 | L:workflow_signals 6+3 passed, `workflow_jobs` 6 ok [W2], `workflow` 4 ok [W2], `mysql_workflows` 3 ok [W2] | 정의에 operation.workflow 선언 필요. 사이클 검출·실패 정책은 시험 이름 수준에서 확인(세부 확인 필요). |
| JOB-03 | Fan-out/Fan-in | DONE | 2 선택 기능 실검증 | `workflow_jobs` 6 ok [W2], `job_claim_order` 2 ok [W2], `job_fairness` 7 ok [W2] | bounded fan-out/fan-in, 목록 입력 한정. |
| JOB-04 | 장기 지속 Workflow | DONE | 2 선택 기능 실검증 | L:workflow_signals(wait 신호, 91s 6 passed), `workflow_signals` 3 ok [W2], `mysql_workflow_e2e` 1 ok [W2] | worker를 점유하지 않는 durable wait. 사람 입력 UI는 없음. |
| JOB-05 | 승인·반려 패턴 | DONE | 4 확장으로 구현 가능 ⚠ | `final-flow-approval-restart` 단계 성공 [W2] (product/tests/final-flow-approval-restart.test.mjs, FINAL-09, T1: 공식 CLI 서비스 + wait 신호 + SIGKILL 재시작. FINAL-09 composed business flows 단계), plan-docs/backend-capability 의 option A 판정 | 승인·반려·quorum·기한을 위한 제품 primitive는 없다. wait/signal·job 조합으로 앱이 구현하고 그 조합은 재시작을 넘어 실제로 이어짐이 CI에서 확인됐다(담당자 변경·재개 한 시나리오). 체크리스트의 DONE은 '설계 검토 + 패턴'이다. |
| JOB-06 | Saga·보상 | DONE | 4 확장으로 구현 가능 ⚠ | plan-docs/backend-capability 의 JOB-06 option A 판정(executor 아카이브), main 시험 없음 | 재사용 가능한 saga/보상 계약이나 엔진은 없다. 확장 코드로 직접 구현. 결제 실패·중복 보상 회귀는 앱 책임. |
| JOB-07 | 외부 효과 대사 | DONE | 2 선택 기능 실검증 | L:job_effect_faults 1 passed(30s, 실제 worker), `job_effect_faults` 1 ok [W2], `jobs_cli` 1 ok [V], `job_breaker` 2 ok [W2] | unknown 효과는 자동 재전송 금지, 운영자 settle/redrive. 외부 provider는 loopback fake. |
| JOB-08 | Retry·DLQ 운영 | DONE | 2 선택 기능 실검증 | `job_retry` 1 ok [W2], `jobs` 30 ok [W2], `outbox` 2 ok [W2], `jobs_cli` 1 ok [V], `job_breaker` 2 ok [W2] |  |
| JOB-09 | 스케줄 고도화 | DONE | 2 선택 기능 실검증 | `triggers` 3 ok [W2](스케줄·서명 webhook이 서비스 주체로 job 실행), aip-execution events/jobs 달력 단위 시험 `lib` 769 ok/1 FAILED/3 ignored [V] | cron/DST 규칙은 라이브러리 단위 시험, 두 프로세스 durable Store는 executor 기록. |
| JOB-10 | 이벤트 전달 계약 | DONE | 2 선택 기능 실검증 | `outbox` 2 ok [W2], `event_resume` 1 ok [W2], `stream` 9 ok [W2], executor 문서 job10-message-delivery | at-least-once와 소비자 dedupe 한정. 순서 보장은 제외(E09). |
| JOB-11 | Kafka/RabbitMQ 정식 경로 | DONE | 3 특정 어댑터만 | `brokers` 7 ok [K], `brokers_live` 2 ok [K], `brokers_tls_live` 4 ok [K](da87735c 최신 실행 성공, 실제 Kafka·RabbitMQ 컨테이너) | external-brokers 기능은 출시 묶음에서 제외돼 있다. 기본 설치에는 없고 기능 빌드에서만 동작. |
| JOB-12 | 분산 Job 운영 | DONE | 2 선택 기능 실검증 | L:job_queues 2+4 passed, `job_queues` 4 ok [W2], `job_fairness` 7 ok [W2], `job_claim_order` 2 ok [W2], `durable_multi_instance` 2 ok [W2] | 우선순위·공정 claim·queue별 worker pool. MySQL은 기능 빌드. |
| HTTP-01 | Ingress adapter | DONE | 5 외부 앱 조합 필요 ⚠ | plan-docs/backend-capability/http01-* 의 FastAPI 게이트웨이 fixture(executor), main CI 편입 없음 | 외부 REST 라우트 매핑은 제품 기능이 아니라 게이트웨이 앱을 앞에 두는 방식으로 DONE. 제품 라우트 아님. |
| HTTP-02 | 응답 adapter | DONE | 5 외부 앱 조합 필요 ⚠ | plan-docs/backend-capability 의 응답 어댑터 fixture(executor) | 외부 응답 형태 변환은 게이트웨이 책임. |
| HTTP-03 | Multipart·binary 처리 | DONE | 5 외부 앱 조합 필요 ⚠ | executor 아카이브(python-multipart 게이트웨이), 제품 쪽 업로드는 서명 객체 경로(F07) | multipart/binary 입력은 서버가 받지 않고 외부 게이트웨이가 변환한다. |
| HTTP-04 | Outbound streaming | DONE | 2 선택 기능 실검증 | `integrations_stream` 9 ok [W2](9), `egress_limit` 5 ok [W2](5), egress_broker | PostgreSQL 한정, 실제 외부 provider 없음(loopback fake). MySQL 스트림 미지원. |
| HTTP-05 | Streaming operation | DONE | 2 선택 기능 실검증 | `operation_stream` 21 ok [W2](21), `stream_operation` 4 ok [W2], `stream` 9 ok [W2], `stream_codegen` 3 ok [W2] | PostgreSQL 한정. TS/Python SDK 소비는 FakeServer 시험이 섞여 있어 제품 경로 SDK 근거는 TS 쪽만 확인(세부 확인 필요). |
| HTTP-06 | 사용자 OAuth authorization code | DONE | 2 선택 기능 실검증 | `user_oauth` 2 ok [U], `oauth_cli` 1 ok [U], Keycloak 26 실제 컨테이너(da87735c 성공), `mysql_user_oauth_jobs` 1 ok [W2] | S256·nonce·refresh 회전·revoke. 상용 IdP 계정은 없음. |
| HTTP-07 | OpenAPI 호환 | DONE | 5 외부 앱 조합 필요 ⚠ | executor 아카이브(OpenAPI 생성 fixture), main 시험 없음 | 제품이 OpenAPI를 생성하지 않는다. 외부 게이트웨이/스크립트 조합. |
| HTTP-08 | gRPC/외부 protocol | DONE | 7 의도적 제외 ⚠ | gRPC deferred 결정(체크리스트), 시험 없음 | 필요 사례가 확인되지 않아 종료. 의도적 제외. |
| HTTP-09 | 결제 연동 모듈 | DONE | 6 구현됐으나 미검증 ⚠ | L:provider_modules 5 passed (aip-service 라이브러리, 합성 provider), `provider_modules` 5 ok [W2] | 결제 모듈(checkout·콜백·환불·대사)은 합성(loopback) provider만 상대로 시험했다. 실제 PSP 어댑터와 인증 시험은 없다. 모듈은 앱이 worker 디렉터리에 복사하는 파일이다. mock provider 근거는 제품 runtime 검증으로 세지 않는다. |
| HTTP-10 | 메일·SMS·Push 모듈 | DONE | 2 선택 기능 실검증 ⚠ | `provider_modules` 5 ok [W2], `job_provider` 1 ok [W2], product/modules/tests/modules.test.mjs·test_modules.py (W, AIP_MAILPIT_URL 설정 시 실제 Mailpit 수신함에 전달) | 메일 모듈만 실제 SMTP 수신함(Mailpit)까지 확인한다. SMS·푸시 모듈은 있으나 합성 provider로만 시험했고 'product/MANAGED-EXECUTION.md'도 실제 제공자 증명이 없다고 적는다(그 부분은 6). 모듈은 제품 코어가 아니라 앱이 worker 디렉터리에 복사하는 파일이다. |
| HTTP-11 | 외부 HTTP 안전성 | DONE | 2 선택 기능 실검증 | `integrations` 24 ok [W2](26), `integrations_dns_refresh` 6 ok [W2](6), `egress_limit` 5 ok [W2](5), `job_breaker` 2 ok [W2] | DNS 변경·redirect 비추종·응답 상한·breaker. 목적지는 loopback fake 서버이지만 시험 대상은 제품의 아웃바운드 클라이언트다. |
| HTTP-12 | Webhook 호환·운영 | DONE | 2 선택 기능 실검증 | `webhook_lifecycle` 1 ok [W2], `webhook_rotation` 1 ok [W2], `webhook_subscriptions` 1 ok [W2], `outbound_webhook` 1 ok [W2], `mysql_webhooks` 2 ok [W2] | 서명 검증·rotation·구독 폐기. provider별 차이(Stripe 등)는 확인 필요. |
| RT-01 | 실시간 조회 SDK | DONE | 1 기본 경로 실검증 | `realtime` 3 ok [V], `data_subscription` 4 ok [V], `browser_websocket` 4 ok [V], `socketio_transport` 5 ok/1 ignored [V](실제 클라이언트는 ignored), product/tests/sdk-compatibility-reads.test.ts (F) | snapshot/changed SSE·WS 읽기 구독. Python SDK SSE/WS 시험은 FakeServer 기반이라 Python 쪽 제품 경로 근거는 약하다. |
| RT-02 | 재연결·resume | DONE | 2 선택 기능 실검증 | L:event_resume 1 passed(6.6s, node 클라이언트), `event_resume` 1 ok [W2] | 이벤트 cursor resume. 읽기 구독 재연결은 RT-01. |
| RT-03 | 그룹·테넌트 채널 | DONE | 4 확장으로 구현 가능 ⚠ | `data_subscription` 4 ok [V](소유자 스트림), executor 2-서비스 fixture(option A, CI 아님) | 조직/방 단위 채널 ACL은 제품에 없다. 멤버십 테이블+읽기 구독을 앱이 조합. 다중 인스턴스 전달은 executor 근거. |
| RT-04 | 양방향 실시간 동작 | DONE | 4 확장으로 구현 가능 ⚠ | `realtime` 3 ok [V], executor 대화 fixture | send/receive는 create+구독으로 조합. presence/typing은 구현이 없다(수용 문구에 있음). |
| RT-05 | 파일 검증 | DONE | 2 선택 기능 실검증 | `file_policy` 1 ok [W2], `file_scan` 1 ok [W2](실제 ClamAV, EICAR 거절), `mysql_file_scan` 1 ok [W2] | ClamAV는 선택 구성. ignored 시험이라 Verify에는 안 돈다. |
| RT-06 | 이미지·문서 변환 | DONE | 2 선택 기능 실검증 | `job_convert_module` 1 ok [X](da87735c), `job_convert_module` 1 ok [W2], `job_resource_faults` 1 ok [X] | libjpeg/libwebp/PDF 변환을 sandbox job으로. 실패 입력 격리. |
| RT-07 | CSV/Excel import/export | DONE | 5 외부 앱 조합 필요 ⚠ | executor 샘플(CSV/XLSX 외부 변환), 20k행 원본 기록 유실 | 제품에 CSV/Excel import·export 기능은 없다. 외부 변환기+API 조합. 수용 문구(대량·formula injection)의 회귀 근거가 main에 없다. |
| RT-08 | S3/GCS 운영 지원 | BLOCKED_ENV | 3 특정 어댑터만 | `object_ledger_scan_minio` 8 ok [B], `provider_probe_minio` 1 ok [B](MinIO), fake-gcs (object-storage run 52064084206 @da87735c: 시험은 통과, workflow는 git diff --check 공백 검사에서 실패) | BLOCKED_ENV. 실제 AWS S3/GCS 없음. MinIO·fake-gcs 호환성만. 시험 다수가 #[ignore]라 object-storage workflow에서만 돈다. |
| RT-09 | 객체 quota·대사 | DONE | 3 특정 어댑터만 | `object_ledger` 53 ok [B](53), `object_ledger_s3` 1 ok [B], `object_ledger_scan_minio` 8 ok [B] | ledger는 PG, 저장소는 MinIO 한정. hard quota 주장 금지(체크리스트). |
| RT-10 | RAG 정식 사용 경계 | DONE | 2 선택 기능 실검증 | `rag_engine` 23 ok [V], `rag_pg_store` 3 ok [V], `rag_providers` 11 ok [V], `rag_transport` 3 ok [V] | PG 벡터 저장소+합성 embedding provider. 실제 provider 비용·장애 근거는 없다. |
| RT-11 | AI 모델 호출 공통화 | DONE | 6 구현됐으나 미검증 ⚠ | `operation_stream` 21 ok [W2](model 모듈), 로컬 mock model provider | mock model provider만. 실제 vendor 호출·과금 근거 없음. 사용량은 합성 값. |
| RT-12 | MongoDB/Redis 활용 | DONE | 3 특정 어댑터만 | `redis_acl_user` 1 ok [N], `redis_tls` 1 ok [N], `mongo_replica_set_retry` 1 ok [N](da87735c 성공, ignored 시험을 해당 workflow에서만 실행) | Redis/Mongo 실제 서비스 한정. DB 간 원자성 주장 금지. mysql 빌드와 함께만. |
| RT-13 | MySQL 제품 범위 | DONE | 3 특정 어댑터만 | `mysql_write_http` 24 ok [D2](24)`mysql_jobs` 16 ok [D2](32)`mysql_auth_sessions` 6 ok [D2], `mysql_managed_jobs` 12 ok [W2] | MySQL 8.4 기능 빌드만, 기본 출시 묶음 밖. MariaDB 서비스 주장 없음. |
| RT-14 | 기타 DB adapter | DONE | 7 의도적 제외 ⚠ | other-DB adapter deferred 결정 | PostgreSQL·MySQL 외 어댑터는 의도적으로 지원하지 않는다. |
| OPS-01 | 계약 버전 공존 | DONE | 2 선택 기능 실검증 | L:rollout_http 2 passed, `rollout_http` 2 ok [O], `rollout_cli` 1 ok [O], product/tests/compat-coexistence.test.mjs (O 성공) | 운영자 manifest(`compat-plan`)가 있어야 인접 버전 공존. MySQL은 `mysql_rollout_gates` 1 ok [O](기능 빌드). |
| OPS-02 | 문법·IR·ABI 호환 | DONE | 1 기본 경로 실검증 | spikes/spike-v5-sdk/tests/legacy_fingerprint_golden.rs·canonical_golden.rs, `conformance` 3 ok [V], product/tests/sdk-semantic-e2e (S) | a1251b5a 이후 4f929d82(FINAL-01)가 canonical contract 모델을 추가했다. golden이 바뀌었으므로 V2 결과가 현재 SHA 근거다. |
| OPS-03 | 무중단 migration | DONE | 2 선택 기능 실검증 | L:mid_ddl_interruption 1 passed(--ignored, 200만 행, 중단 후 재시도 무손실), L:large_backfill 2 passed(--ignored), `online_backfill` 4 ok [V], `backfill_chunks` 6 ok [V] | 대량·중단 시험 2개는 어느 CI workflow에도 편입되지 않고 수동 실행뿐이다(L만 근거). 무중단 범위는 PostgreSQL, 대형 테이블 보장은 SUPPORT 15행이 범위 밖으로 선언. |
| OPS-04 | Rollback 및 복구 | DONE | 2 선택 기능 실검증 | product/tests/upgrade-drill.test.mjs (V), `encrypted_backup_restore` 1 ok [W2], `execution_upgrade` 1 ok [V] | 자동 역방향 migration은 없고 복구는 백업 복원뿐(SUPPORT 15행). 복원 drill의 실DB 근거는 upgrade-drill. |
| OPS-05 | 기존 DB 채택 | DONE | 2 선택 기능 실검증 | `adopt` 1 ok [V], `adopt_cells` 3 ok [V], `adoption_flow` 1 ok [V], `mysql_adoption_flow` 2 ok [D2] | PostgreSQL 기존 DB 채택(공유 PK/UUID/drift fence). MySQL은 기능 빌드. |
| OPS-06 | TS/Python SDK 기능 동등성 | DONE | 1 기본 경로 실검증 | product/tests/sdk-parity-matrix.test.mjs·sdk-parity-wire.test.mjs (O sdk-parity job 성공), product/tests/sdk_parity_driver.py | TS/Python 모두 실제 서버 대비. Python 단위 시험 대부분은 FakeServer라 parity 전용 driver만 제품 경로. |
| OPS-07 | 관측·진단 | DONE | 2 선택 기능 실검증 | `otlp` 11 ok [W2](11), `trace_propagation` 1 ok [V], `metrics` 12 ok [W2], `audit_trace` 2 ok [W2] | OTLP는 구성해야 켜진다. 실제 collector는 소유한 mock이며 production collector 근거 없음. |
| OPS-08 | 운영 대시보드 및 SLO | DONE | 6 구현됐으나 미검증 ⚠ | plan-docs/backend-capability/ops08-operations-sample/ (대시보드·알림 JSON/YAML 샘플) | 샘플 파일만 있다. Grafana·Prometheus에 올려 지표가 나오는지 실행한 근거가 없다. SUPPORT 18행은 '대시보드와 SLO는 제공하지 않는다'. |
| OPS-09 | 장시간 부하·회복력 | IN_PROGRESS | 6 구현됐으나 미검증 | 장시간 soak run 52049899940 (@df441144, in_progress), ops-gaps 52053737048 의 toxiproxy 분할 단계 실패(A4) | IN_PROGRESS. 짧은 soak(30~150초)만 성공했고 부하·분할·누수 목표 달성 근거가 없다. |
| OPS-10 | 배포·플랫폼 | IN_PROGRESS | 6 구현됐으나 미검증 | `service_flow` 1 ok [M](macOS 성공), product/tests/platform-install-upgrade.test.mjs (O 성공) | IN_PROGRESS. 릴리스 아카이브/컨테이너 설치 근거 없음. Windows 미지원. |
| OPS-11 | 설정·Feature Flag | DONE | 1 기본 경로 실검증 | `rate_policy_config` 1 ok [W2], `secrets_vault` 3 ok [W2], encryption gate 거절 시험, `mysql_capability_gate` 4 ok [D2] | 잘못된 설정 fail-closed는 시험. Feature flag는 일반 기능이 아니라 rollout gate 한정(I06). |
| OPS-12 | 운영 문서 및 지원 게이트 | IN_PROGRESS | 6 구현됐으나 미검증 | product/SUPPORT.md 재정렬 헤더(a1251b5a), 이 감사 | IN_PROGRESS. 지원표와 실제 근거 SHA의 일치는 이 감사 이전에 입증되지 않았다. |
| DX-01 | 전체 기능 카탈로그 | DONE | 1 기본 경로 실검증 | `capabilities_declarations` 1 ok [V], `capabilities_protocol` 1 ok [V], `public_catalog` 5 ok [V], product/tests/public-declarations-parity.test.mjs (S) |  |
| DX-02 | 머신 판독 가능한 계약 | DONE | 1 기본 경로 실검증 | product/tests/public-declarations-parity.test.mjs, sdk-semantic-e2e (S): CLI/HTTP/TS/Python 공개 선언 동일 |  |
| DX-03 | 실행 설명 | DONE | 1 기본 경로 실검증 | crates/aip-cli/tests/help_commands.rs 및 binding_generation_tests 단위 시험 (V) | 정적 설명이며 실행·인가 결과가 아니다. 비용 추정은 planner 기반 추정치. |
| DX-04 | 변경 영향 분석 | DONE | 1 기본 경로 실검증 | crates/aip-cli/tests/diff.rs (V) | operator-only advisory. 실제 migration plan과의 비교는 확인 필요. |
| DX-05 | 실행 전 검증 | DONE | 1 기본 경로 실검증 | spikes/spike-v11-dev-checks/tests/* (V) | 필수 보안 검사는 끌 수 없음을 시험. 비용 추정과 실제 비용 구분. |
| DX-06 | 반복 확장 탐지 | DONE | 6 구현됐으나 미검증 ⚠ | plan-docs/backend-capability 의 dx06 분석 기록(앱 2개 비교) | 탐지 도구가 제품에 있는지 확인되지 않음. 보고서 수준(CANDIDATE_OR_TOOL_ONLY). |
| DX-07 | AI 작성·수정 루프 | DONE | 6 구현됐으나 미검증 ⚠ | product/tests/author-loop.test.mjs(S: harness), plan-docs/backend-capability/dxgap-evidence/author-loop-*.json (12회 기록) | harness는 CI에서 돌지만 에이전트 실행 12회는 기록물이다. 토큰은 Agent 도구 subagent_tokens 합계뿐(입출력 구분 없음), 정답 가림은 지시이며 강제가 아니다. |
| DX-08 | 시작 템플릿·문서 | IN_PROGRESS | 6 구현됐으나 미검증 | product/tests/templates.test.mjs, fresh-checkout.test.mjs (S) | IN_PROGRESS. 독립 사람 walkthrough 부재. 템플릿 자동 시험만. |
| APP-01 | [historical source retired] 유형 | DONE | 1 기본 경로 실검증 ⚠ | expr-apps community/ts 13, community/py 3 (V), 로컬 L:expr-apps 92 PASS 0 FAIL | 대표 fixture 수용이다. 원 historical application evidence (retired; not current proof)의 게스트 티켓·선물 점수·북마크·잠금 등은 구현하지 않았다(app01 문서가 'not a port' 명시). 수용 문구의 '기존 동작 비교'는 미충족. |
| APP-02 | historical application evidence (retired; not current proof) 유형 | DONE | 3 특정 어댑터만 | [historical source retired](10여 개, W/D), historical application evidence (retired; not current proof) 브라우저 여정 (V verify.sh) | historical application evidence (retired; not current proof) 이식은 MySQL 기능 빌드. 기존 데이터 이관·실제 범위 밖 흐름은 분리 기록. PG 기본 경로 이식 근거는 아님. |
| APP-03 | 전자상거래 | DONE | 1 기본 경로 실검증 ⚠ | expr-apps storefront/ts 16, orders/ts 9, orders/target-a 9, target-b 7 (V) | 결제는 내부 장부와 payload 일치까지이고 PSP 연동·환불·정산은 시나리오에 없다. 수용 문구(환불/정산/통계)는 일부 미충족. |
| APP-04 | 업무 승인·멀티테넌트 SaaS | DONE | 1 기본 경로 실검증 | expr-apps saas/ts 17, saas/py 7, teamdocs/ts 11 (V) | 승인 흐름(JOB-05)은 제품 primitive가 아니다. 멀티테넌트는 SEC-02 옵트인. |
| APP-05 | historical application evidence (retired; not current proof) 유형 | DONE | 6 구현됐으나 미검증 ⚠ | executor 아카이브(historical application evidence (retired; not current proof) 유형 fixture), main 시험 없음 | 주기 수집·시계열·검색 시나리오는 CI에서 돌지 않는다. 확인 필요. |
| APP-06 | historical application evidence (retired; not current proof) 유형 | DONE | 6 구현됐으나 미검증 ⚠ | executor 아카이브(historical application evidence (retired; not current proof) 유형 fixture), main 시험 없음 | AI streaming·RAG·세션은 각 항목(HTTP-05, RT-10, RT-11)의 근거를 합친 것이다. 결합 시나리오의 CI 근거 없음. |
| APP-07 | 실시간 채팅 | DONE | 4 확장으로 구현 가능 ⚠ | executor 대화 fixture, 제품 구독 `data_subscription` 4 ok [V] | presence/typing/방 권한은 제품에 없음(RT-03/04). 앱이 조합. |
| APP-08 | SQL 없는 업무 | DONE | 2 선택 기능 실검증 | `job_convert_module` 1 ok [X], `job_convert_module` 1 ok [W2], `file_scan` 1 ok [W2] | 업무 resource 없이 변환·검사 job 사용. 관리형 계약·비용·권한 유지는 job 경로 시험. |
| APP-09 | 생산성 측정 | DONE | 6 구현됐으나 미검증 ⚠ | plan-docs/backend-capability 의 app09 측정 문서 | 코드량 비교 문서. 실행으로 재현되는 시험 아님. |
| APP-10 | 통합 회귀·독립 리뷰 | IN_PROGRESS | 6 구현됐으나 미검증 | expr-apps 92 PASS(L), V의 expressiveness 단계 성공 | IN_PROGRESS. 독립 교차 리뷰 부재. |
| APP-11 | 최종 포괄성 판정 | DONE | 6 구현됐으나 미검증 ⚠ | app11-final-*-2026-12-25.csv (스냅샷) | 12-25 스냅샷이라 이후 DONE 변경(SEC-06/07 등)이 반영 안 됨. 이 문서가 대체한다. |

## 6. 107개 감사 항목 표

12-25 스냅샷의 `classification`/`level`과 이 감사의 재평가를 나란히 둔다. 열 `연결 작업`은 CSV의 `currentTaskIds`다.

| ID | 기능 | 12-25 분류·레벨 | 연결 작업 | 재평가 | 근거·주의 |
|---|---|---|---|---|---|
| A01 | CRUD | BOUNDED_EXECUTED L1 | APP-01;DATA-20;DATA-21 | 1 기본 경로 실검증 | CRUD는 service_flow·expr-apps에서 T1. 범용 upsert는 선언한 resource에 한정(DATA-21) |
| A02 | 관계 조회 | BOUNDED_EXECUTED L1;L2 | DATA-08;DATA-10 | 1 기본 경로 실검증 | to-one/to-many 읽기·필터·정렬은 T1(semantic-definition-matrix, expr-apps). 3단계 깊이는 엔진 수준만 |
| A03 | 조건·집계 | BOUNDED_EXECUTED L1;L2 | DATA-01;DATA-02;DATA-03;DATA-04;DATA-05;DATA-06;DATA-07;DATA-14;DATA-15;DATA-16 | 1 기본 경로 실검증 | 집계 7종과 윈도·보고서는 이번 로컬 탐침 T1. 일반 서브쿼리·CTE는 제외(DATA-15=7) |
| A04 | 검색·필터 | BOUNDED_EXECUTED L1 | DATA-12;DATA-13 | 1 기본 경로 실검증 | filterTree와 fullText를 탐침으로 확인(PG 한정) |
| A05 | 정렬·페이지 | BOUNDED_EXECUTED L1 | DATA-09;DATA-11 | 1 기본 경로 실검증 | 관계 정렬·NULL cursor 순회 |
| A06 | Bulk | BOUNDED_EXECUTED L2 | DATA-20 | 1 기본 경로 실검증 | 원자 묶음만. 벡터화 bulk와 부분 성공은 없음 |
| A07 | 검증·변환 | BOUNDED_EXECUTED L1 | DATA-17;DATA-18;DATA-23 | 1 기본 경로 실검증 | 스칼라 검증은 제품 경로. 배열·객체는 확장 I/O 한정(DATA-17/18) |
| A08 | 트랜잭션 | BOUNDED_EXECUTED L1;L2 | APP-03;EXEC-03;EXEC-07 | 1 기본 경로 실검증 | 원자 묶음·compose는 제품 경로. savepoint 등 세부 제어는 제외(EXEC-07=7) |
| A09 | 잠금·CAS | BOUNDED_EXECUTED L1 | DATA-21;EXEC-07 | 1 기본 경로 실검증 | optimistic lock·CAS는 expr-apps saas optimistic-lock-conflict-then-retry |
| A10 | 캐시 | BOUNDED_EXECUTED L1 | DATA-22 | 7 의도적 제외 | 서버 결과 캐시 없음(DATA-22 RESOLVED_BY_DESIGN) |
| A11 | Migration | BOUNDED_EXECUTED L1 | OPS-03;OPS-04;OPS-05 | 2 선택 기능 실검증 | PostgreSQL 한정, 대량·중단 시험은 CI 미편입(OPS-03) |
| A12 | DB별 차이 | BOUNDED_EXECUTED L1 | RT-12;RT-13;RT-14 | 3 특정 어댑터만 | MySQL·Redis·Mongo는 기능 빌드/특정 어댑터에서만 검증(RT-12/13), 기타 DB는 제외(RT-14) |
| B01 | 인증·인가 | BOUNDED_EXECUTED L1;L2 | SEC-08 | 1 기본 경로 실검증 | JWT/JWKS 검증(SEC-08). 자체 로그인 서버는 목표 아님 |
| B02 | RBAC/ABAC | BOUNDED_EXECUTED L2;L3 | SEC-03 | 1 기본 경로 실검증 | 재사용 선언 술어(SEC-03). 범용 RBAC 엔진 아님 |
| B03 | 테넌트 격리 | EXPLICITLY_EXCLUDED_GENERIC_SCOPE  | SEC-02 | 2 선택 기능 실검증 | 행 수준 tenant 격리는 구현·검증됨(SEC-02, 옵트인). 12-25 스냅샷의 '제외'는 낡음 |
| B04 | 리소스 정책 | BOUNDED_EXECUTED L2 | SEC-01;SEC-02;SEC-03;SEC-04;SEC-05 | 1 기본 경로 실검증 | 행·필드 정책, 공개 count(SEC-01/04/05) |
| B05 | 세션·토큰 | BOUNDED_EXECUTED L1 | SEC-05;SEC-08;SEC-13 | 1 기본 경로 실검증 | JWT 세션·토큰 만료·키 회전(SEC-05/08). 본인확인(SEC-13)은 옵트인 |
| B06 | API Key | UNVERIFIED  | SEC-06 | 5 외부 앱 조합 필요 | API key 발급·회전·폐기는 제품에 없음. 외부 IdP client_credentials JWT 조합(SEC-06) |
| B07 | 위임 접근 | UNVERIFIED  | SEC-07 | 2 선택 기능 실검증 | 관리자 대리 접근 옵트인(SEC-07). 스냅샷 UNVERIFIED는 낡음 |
| B08 | Rate Limiting | BOUNDED_EXECUTED L1 | SEC-12 | 1 기본 경로 실검증 | rate limit·quota는 aip-execution 라이브러리와 설정 시험(SEC-12) |
| B09 | Audit Logging | BOUNDED_EXECUTED L1 | SEC-11 | 1 기본 경로 실검증 | append-only 감사와 trace id(SEC-11) |
| B10 | 민감 정보 | CANDIDATE_OR_TOOL_ONLY  | SEC-09;SEC-14 | 2 선택 기능 실검증 | 필드 암호화·동의 옵트인, PostgreSQL 한정(SEC-09/14) |
| B11 | 비밀 관리 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L1 | SEC-10 | 3 특정 어댑터만 | Vault 호환 provider 한정. 클라우드 KMS 없음(SEC-10) |
| C01 | 분기 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L3;L4 | EXEC-05 | 4 확장으로 구현 가능 | 조건 분기는 확장 코드(EXEC-05) |
| C02 | 반복 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L4 | EXEC-05 | 4 확장으로 구현 가능 | 반복은 확장 코드 또는 bounded fan-out(JOB-03) |
| C03 | 데이터 변환 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L4 | DATA-23;EXEC-12 | 4 확장으로 구현 가능 | 데이터 변환은 확장. 공통 정규화는 DATA-23 범위만 |
| C04 | 다단계 업무 | BOUNDED_EXECUTED L2;L3 | EXEC-04;JOB-02;JOB-04 | 2 선택 기능 실검증 | operation.workflow DAG와 wait/signal(JOB-02/04) |
| C05 | 상태 머신 | BOUNDED_EXECUTED L2 | APP-04;EXEC-06 | 1 기본 경로 실검증 | transition·상태 머신은 expr-apps |
| C06 | 업무 규칙 | BOUNDED_EXECUTED L2;L3 | EXEC-06 | 1 기본 경로 실검증 | 선언 술어·invariant(EXEC-06). 읽기·쓰기·job 공통 재사용 시험의 CI 위치 확인 필요 |
| C07 | 유효성 검사 | BOUNDED_EXECUTED L1 | DATA-23 | 1 기본 경로 실검증 | 서버 검증(DATA-23) |
| C08 | 승인·반려 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L2;L3 | JOB-05 | 4 확장으로 구현 가능 | 승인·반려 primitive 없음(JOB-05). wait/signal 조합 |
| C09 | 재시도 | BOUNDED_EXECUTED L1 | JOB-08 | 2 선택 기능 실검증 | job retry/backoff(JOB-08) |
| C10 | 보상 작업 | BOUNDED_EXECUTED L3;L4 | JOB-06 | 4 확장으로 구현 가능 | 재사용 saga/보상 엔진 없음(JOB-06) |
| C11 | 멱등성 | BOUNDED_EXECUTED L1 | JOB-01;JOB-07 | 1 기본 경로 실검증 | apply 멱등 key는 T1, job 멱등은 옵트인 job 경로 |
| C12 | 복합 트랜잭션 | BOUNDED_EXECUTED L2 | EXEC-07;JOB-06;JOB-07 | 4 확장으로 구현 가능 | 단일 DB 원자성은 1이지만 외부 효과 걸친 복합 트랜잭션은 saga 직접 구현(JOB-06/07) |
| C13 | 예외 처리 | BOUNDED_EXECUTED L1;L3 | EXEC-08 | 2 선택 기능 실검증 | ctx.reject와 오류 분류(EXEC-08) |
| D01 | Job Queue | BOUNDED_EXECUTED L1;L3 | JOB-01;JOB-12 | 2 선택 기능 실검증 | job queue·공정 claim(JOB-12) |
| D02 | Scheduler | BOUNDED_EXECUTED L1;L3 | JOB-09 | 2 선택 기능 실검증 | 스케줄 트리거(JOB-09) |
| D03 | Cron | BOUNDED_EXECUTED L1 | JOB-09 | 2 선택 기능 실검증 | cron/달력 규칙(JOB-09) |
| D04 | 지연 실행 | BOUNDED_EXECUTED L1 | JOB-09 | 2 선택 기능 실검증 | 지연 실행은 job 예약 기능으로 근거는 JOB-09. 전용 시험 이름은 확인 필요 |
| D05 | 장기 실행 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L3 | JOB-04 | 2 선택 기능 실검증 | durable wait/signal(JOB-04) |
| D06 | 상태 조회 | BOUNDED_EXECUTED L1 | JOB-08;JOB-12 | 2 선택 기능 실검증 | job 상태 조회 API(JOB-08/12) |
| D07 | 취소 | BOUNDED_EXECUTED L1 | EXEC-11;JOB-04 | 2 선택 기능 실검증 | job 취소·deadline(EXEC-11, JOB-04) |
| D08 | Retry/Backoff | BOUNDED_EXECUTED L1 | JOB-08 | 2 선택 기능 실검증 | retry/backoff |
| D09 | DLQ | BOUNDED_EXECUTED L1 | JOB-08 | 2 선택 기능 실검증 | DLQ와 운영자 redrive |
| D10 | 작업 의존성 | CANDIDATE_OR_TOOL_ONLY  | JOB-02 | 2 선택 기능 실검증 | workflow job DAG(JOB-02). 스냅샷의 CANDIDATE는 낡음 |
| D11 | 병렬 실행 | CANDIDATE_OR_TOOL_ONLY  | JOB-03 | 2 선택 기능 실검증 | bounded fan-out(JOB-03) |
| D12 | 분산 작업 | BOUNDED_EXECUTED L1 | JOB-12 | 2 선택 기능 실검증 | 다중 인스턴스 claim(JOB-12) |
| E01 | Domain Event | BOUNDED_EXECUTED L1;L3 | JOB-10 | 2 선택 기능 실검증 | outbox/event 계약(JOB-10) |
| E02 | Event Handler | BOUNDED_EXECUTED L3 | JOB-10 | 2 선택 기능 실검증 | event·message handler |
| E03 | Pub/Sub | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L1 | JOB-10;RT-03;RT-04 | 4 확장으로 구현 가능 | 서버 내 topic은 2, 클라이언트 채널 ACL·방 단위 pub/sub는 앱 조합(RT-03/04) |
| E04 | 메시지 브로커 | BOUNDED_EXECUTED L1 | JOB-11 | 3 특정 어댑터만 | Kafka/RabbitMQ는 external-brokers 기능 빌드만, 출시 묶음 밖 |
| E05 | Webhook | BOUNDED_EXECUTED L3 | HTTP-12 | 2 선택 기능 실검증 | 서명 webhook 수신·발신(HTTP-12) |
| E06 | 이벤트 기반 후속 작업 | BOUNDED_EXECUTED L3 | JOB-10 | 2 선택 기능 실검증 | 이벤트 기반 후속 job |
| E07 | Outbox | BOUNDED_EXECUTED L1;L3 | JOB-10 | 2 선택 기능 실검증 | outbox 테이블과 NOTIFY 기반 전달 |
| E08 | 중복 처리 | BOUNDED_EXECUTED L1 | JOB-07;JOB-10 | 2 선택 기능 실검증 | 소비자 dedupe(at-least-once) |
| E09 | 순서 보장 | EXPLICITLY_EXCLUDED_GENERIC_SCOPE  | JOB-10 | 7 의도적 제외 | 순서 보장은 제외(JOB-10 범위 선언) |
| F01 | HTTP API 호출 | BOUNDED_EXECUTED L3;L4 | HTTP-11 | 2 선택 기능 실검증 | 아웃바운드 HTTP 안전성(HTTP-11), 목적지 fake |
| F02 | OAuth 외부 연동 | UNVERIFIED  | HTTP-06 | 2 선택 기능 실검증 | 사용자 OAuth authorization code(HTTP-06), Keycloak 실물. 스냅샷 UNVERIFIED는 낡음 |
| F03 | 결제 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L4 | HTTP-09 | 6 구현됐으나 미검증 | 결제 provider 모듈은 합성 provider만(HTTP-09) |
| F04 | 이메일 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L4 | HTTP-10 | 2 선택 기능 실검증 | 메일 모듈 + Mailpit 수신함 실물(HTTP-10). 실제 메일 발송 서비스는 아님 |
| F05 | SMS | UNVERIFIED  | HTTP-10 | 6 구현됐으나 미검증 | SMS 모듈은 있으나 합성 provider만(HTTP-10) |
| F06 | Push | UNVERIFIED  | HTTP-10 | 6 구현됐으나 미검증 | 푸시 모듈은 있으나 합성 provider만(HTTP-10) |
| F07 | 파일 업·다운로드 | BOUNDED_EXECUTED L1 | HTTP-03;RT-05 | 2 선택 기능 실검증 | 서명 객체 업·다운로드는 제품 경로. multipart 직수신은 제품에 없음(HTTP-03=5) |
| F08 | Object Storage | BOUNDED_EXECUTED L1 | RT-08;RT-09 | 3 특정 어댑터만 | S3/GCS는 MinIO·fake-gcs 한정(RT-08 BLOCKED_ENV) |
| F09 | 외부 데이터 동기화 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L3;L4 | APP-05;HTTP-11 | 4 확장으로 구현 가능 | 외부 데이터 동기화는 job+HTTP 조합으로 앱이 구성(APP-05) |
| F10 | 외부 실패 처리 | BOUNDED_EXECUTED L1;L3 | HTTP-11;JOB-07 | 2 선택 기능 실검증 | unknown 효과 보호, breaker(JOB-07/HTTP-11) |
| F11 | Timeout/Circuit Breaker | BOUNDED_EXECUTED L1 | EXEC-11;HTTP-11 | 2 선택 기능 실검증 | timeout·circuit breaker(HTTP-11) |
| G01 | 파일 검증 | BOUNDED_EXECUTED L1 | RT-05 | 2 선택 기능 실검증 | ClamAV 실물 스캔(RT-05), 선택 구성 |
| G02 | 이미지 처리 | UNVERIFIED  | RT-06 | 2 선택 기능 실검증 | 이미지 변환 job(RT-06) |
| G03 | 문서 변환 | UNVERIFIED  | RT-06 | 2 선택 기능 실검증 | 문서 변환 job(RT-06) |
| G04 | CSV/Excel | UNVERIFIED  | RT-07 | 5 외부 앱 조합 필요 | CSV/Excel은 외부 변환기 조합(RT-07) |
| G05 | 대용량 파일 | BOUNDED_EXECUTED L1 | HTTP-03;RT-08;RT-09 | 3 특정 어댑터만 | 대용량은 서명 multipart와 MinIO 한정 |
| G06 | Streaming | BOUNDED_EXECUTED L1 | HTTP-04;HTTP-05;RT-01 | 2 선택 기능 실검증 | 스트리밍 operation·아웃바운드 스트림(HTTP-04/05) PG 한정, 읽기 구독 SSE/WS는 1 |
| G07 | 파일 메타데이터 | BOUNDED_EXECUTED L1 | RT-05;RT-08 | 3 특정 어댑터만 | 파일 메타데이터 장부는 PG이지만 검증은 MinIO 한정 |
| G08 | 파일 접근 제어 | BOUNDED_EXECUTED L2 | RT-05;RT-09;SEC-02 | 2 선택 기능 실검증 | 객체 접근 제어와 서명 URL |
| G09 | 저장소 추상화 | BOUNDED_EXECUTED L1 | RT-08;RT-09 | 3 특정 어댑터만 | 저장소 추상화는 S3 호환/GCS 한정(RT-08/09) |
| H01 | WebSocket | BOUNDED_EXECUTED L1 | RT-01;RT-04 | 1 기본 경로 실검증 | 읽기 구독 WebSocket(RT-01) |
| H02 | SSE | BOUNDED_EXECUTED L1 | RT-01 | 1 기본 경로 실검증 | 읽기 구독 SSE(RT-01) |
| H03 | 실시간 알림 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L3 | RT-03;RT-04 | 4 확장으로 구현 가능 | 알림은 구독+앱 조합(RT-03/04) |
| H04 | 데이터 변경 전달 | BOUNDED_EXECUTED L1;L2 | RT-01 | 1 기본 경로 실검증 | 변경 snapshot/changed 전달(RT-01) |
| H05 | 구독·해제 | BOUNDED_EXECUTED L1 | RT-01;RT-02;RT-03 | 1 기본 경로 실검증 | 구독·해제(RT-01/02) |
| H06 | 사용자별 전달 | BOUNDED_EXECUTED L2 | RT-03 | 1 기본 경로 실검증 | 소유자 정책으로 거른 구독은 제품. 그룹·방 단위는 RT-03=4 |
| H07 | 재연결 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L1 | RT-02 | 2 선택 기능 실검증 | 이벤트 cursor resume(RT-02) |
| I01 | Logging | BOUNDED_EXECUTED L1 | OPS-07 | 1 기본 경로 실검증 | 구조 로그 |
| I02 | Metrics | BOUNDED_EXECUTED L1 | OPS-07;OPS-08 | 1 기본 경로 실검증 | metrics endpoint(OPS-07) |
| I03 | Tracing | BOUNDED_EXECUTED L1 | OPS-07 | 2 선택 기능 실검증 | OTLP는 구성해야 켜짐(OPS-07) |
| I04 | Health Check | BOUNDED_EXECUTED L1 | OPS-08;OPS-09 | 1 기본 경로 실검증 | health endpoint(spike-v6 health.rs) |
| I05 | Configuration | BOUNDED_EXECUTED L1 | OPS-11 | 1 기본 경로 실검증 | 설정 검증과 fail-closed(OPS-11) |
| I06 | Feature Flag | UNVERIFIED  | OPS-11 | 8 실제 미구현 | 일반 feature flag 기능은 없다. rollout gate만 있다(OPS-01/11) |
| I07 | 장애 복구 | BOUNDED_EXECUTED L1 | JOB-07;OPS-04;OPS-09 | 2 선택 기능 실검증 | 재시작·COMMIT_UNKNOWN 복구(JOB-07, OPS-04). 장시간 soak는 미완(OPS-09) |
| I08 | 실행 비용 제한 | BOUNDED_EXECUTED L1 | DX-05;EXEC-11 | 1 기본 경로 실검증 | 정의 budget과 비용 상한(DX-05) |
| I09 | Resource Quota | BOUNDED_EXECUTED L1 | RT-09;SEC-12 | 3 특정 어댑터만 | 속도 제한은 1이지만 객체 quota는 MinIO 한정(RT-09) |
| I10 | 운영 진단 | BOUNDED_EXECUTED L1 | DX-03;OPS-07;OPS-08 | 1 기본 경로 실검증 | explain·diagnostics(DX-03, OPS-07). 대시보드는 샘플뿐(OPS-08=6) |
| I11 | 버전·호환성 | BOUNDED_EXECUTED L1 | OPS-01;OPS-02 | 2 선택 기능 실검증 | 인접 버전 공존은 운영자 manifest 필요(OPS-01/02) |
| J01 | 계약 탐색 | BOUNDED_EXECUTED L1 | DX-01;DX-02 | 1 기본 경로 실검증 | capabilities와 공개 선언 |
| J02 | 기능 카탈로그 | BOUNDED_EXECUTED L1 | DX-01 | 1 기본 경로 실검증 | 기능 카탈로그(생성 문서) |
| J03 | 선언 메타데이터 | BOUNDED_EXECUTED L1 | DX-02 | 1 기본 경로 실검증 | 공개 선언 메타데이터 |
| J04 | 타입 호출 검증 | BOUNDED_EXECUTED L1 | DX-02;OPS-06 | 1 기본 경로 실검증 | 생성 binding 타입 호출 |
| J05 | 자동 발견 | BOUNDED_EXECUTED L1 | DX-01 | 1 기본 경로 실검증 | 자동 발견 |
| J06 | 선택 최소화 | UNVERIFIED  | DX-07;DX-08 | 6 구현됐으나 미검증 | 선택 최소화 가이드는 문서·AI 루프(DX-07/08)로 미검증 |
| J07 | 선택적 정적 분석 | BOUNDED_EXECUTED L1 | DX-05 | 1 기본 경로 실검증 | --dev-checks |
| J08 | 선언 일관성 | BOUNDED_EXECUTED L1 | DX-02;OPS-02 | 1 기본 경로 실검증 | 선언 일관성(공개 선언 parity) |
| J09 | 중복 구현 탐지 | CANDIDATE_OR_TOOL_ONLY  | DX-06 | 6 구현됐으나 미검증 | 중복 구현 탐지 도구 근거 약함(DX-06) |
| J10 | AI 생성 로직 검증 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L1 | APP-10;DX-07 | 6 구현됐으나 미검증 | AI 생성 로직 검증 harness는 있으나 실행은 기록물(DX-07, APP-10) |
| K01 | 본인 확인 및 계정 수명 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION L3;L4 | SEC-13 | 2 선택 기능 실검증 | 본인 확인은 privacy 옵트인, 실제 SMS/메일 provider 없음(SEC-13). 스냅샷 L3/L4는 낡음 |
| K02 | 동의 및 개인 데이터 수명 | EXPLICITLY_EXCLUDED_GENERIC_SCOPE  | SEC-14 | 2 선택 기능 실검증 | 동의·삭제 옵트인(SEC-14). 스냅샷 '제외'는 낡음 |

### 6-1. 12-25 스냅샷과 판정이 달라진 항목

| ID | 기능 | 12-25 분류 | 재평가 |
|---|---|---|---|
| A10 | 캐시 | BOUNDED_EXECUTED | 7 의도적 제외 |
| B03 | 테넌트 격리 | EXPLICITLY_EXCLUDED_GENERIC_SCOPE | 2 선택 기능 실검증 |
| B07 | 위임 접근 | UNVERIFIED | 2 선택 기능 실검증 |
| B10 | 민감 정보 | CANDIDATE_OR_TOOL_ONLY | 2 선택 기능 실검증 |
| B11 | 비밀 관리 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION | 3 특정 어댑터만 |
| C10 | 보상 작업 | BOUNDED_EXECUTED | 4 확장으로 구현 가능 |
| C12 | 복합 트랜잭션 | BOUNDED_EXECUTED | 4 확장으로 구현 가능 |
| D05 | 장기 실행 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION | 2 선택 기능 실검증 |
| D10 | 작업 의존성 | CANDIDATE_OR_TOOL_ONLY | 2 선택 기능 실검증 |
| D11 | 병렬 실행 | CANDIDATE_OR_TOOL_ONLY | 2 선택 기능 실검증 |
| F02 | OAuth 외부 연동 | UNVERIFIED | 2 선택 기능 실검증 |
| F04 | 이메일 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION | 2 선택 기능 실검증 |
| G02 | 이미지 처리 | UNVERIFIED | 2 선택 기능 실검증 |
| G03 | 문서 변환 | UNVERIFIED | 2 선택 기능 실검증 |
| H07 | 재연결 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION | 2 선택 기능 실검증 |
| K01 | 본인 확인 및 계정 수명 | DOCUMENTED_PATH_NOT_COMPLETE_EXECUTION | 2 선택 기능 실검증 |
| K02 | 동의 및 개인 데이터 수명 | EXPLICITLY_EXCLUDED_GENERIC_SCOPE | 2 선택 기능 실검증 |

## 7. 19개 공식 지원 후보 표

| # | 후보 | SUPPORT.md 판정 | 재평가 | 1.0 제안 | 근거 | 비고 |
|---|---|---|---|---|---|---|
| 1 | 정의 검사(`aip service check`) | 지원 | 1 기본 경로 실검증 | 지원 | crates/aip-cli 시험 `service_flow` 12 ok [V] 외 다수, 5개 작성 형식 golden |  |
| 2 | 스키마·타입 | 지원 | 1 기본 경로 실검증 | 지원 | 스키마·타입은 semantic-definition-matrix(S). 저장 Float·Int64 없음 | 확장 I/O의 Float·Int64는 선택(DATA-19) |
| 3 | resource·relation·constraint | 조건부 | 1 기본 경로 실검증 | 지원 | foreign_key_refusal, create_ref_visibility, expr-apps (V) | SUPPORT는 조건부. 관계 읽기 외 근거가 보강돼 지원으로 올릴 수 있음. 어댑터별 확인은 계속 |
| 4 | 선언형 읽기·표준 쓰기 | 지원 | 1 기본 경로 실검증 | 지원 | 읽기 집계 탐침 T1, filterTree, 윈도, 보고서, 관계 정렬 | MySQL은 일부 기능 없음(avg·sumProduct) |
| 5 | partial update(null과 누락 구분) | 지원 | 1 기본 경로 실검증 | 지원 | expr-apps saas partial-update-keeps-omitted-fields, general_update |  |
| 6 | 계약 HTTP | 지원 | 1 기본 경로 실검증 | 지원 | semantic-wire-measure(S): 헤더 오류 코드 표 |  |
| 7 | 생성 binding(TypeScript, Python) | 지원 | 1 기본 경로 실검증 | 지원 | sdk-semantic-e2e(S), 생성 binding parity | Python 단위 시험의 상당수는 FakeServer |
| 8 | JWT·principal | 지원 | 1 기본 경로 실검증 | 지원 | crates/aip-auth/tests/jwt.rs, tenancy_http | 실제 IdP 계정 연결은 운영자 확인 |
| 9 | row/field policy | 조건부 | 1 기본 경로 실검증 | 지원 | service_flow L 4 passed, expr-apps teamdocs | 공개 count 비상속 규칙을 계속 명시 |
| 10 | server validation | 지원 | 1 기본 경로 실검증 | 지원 | 서버 검증 시험(DATA-23) |  |
| 11 | 트랜잭션 | 지원 | 1 기본 경로 실검증 | 지원 | apply·bundle·compose 시험, absence_serializable_http | PostgreSQL 한정 |
| 12 | idempotency·`COMMIT_UNKNOWN` | 지원 | 1 기본 경로 실검증 | 지원 | apply_idem_*, expr-apps idempotent-replay | 단일 DB 트랜잭션 한정 |
| 13 | tenant 자동 격리 | 제외 | 2 선택 기능 실검증 | 선택 | SEC-02: tenancy_http 22 passed(L), sdk-tenant.test.ts | SUPPORT는 '제외, 구현 없음'. 구현·시험이 있으므로 선택(옵트인)으로 올리고 BYPASSRLS 금지 등 조건 명시 |
| 14 | fingerprint(계약 지문) | 지원 | 1 기본 경로 실검증 | 지원 | legacy_fingerprint_golden, CONTRACT_MISMATCH 시험(S) | canonical contract 병행(4f929d82) 이후 golden 재확인 필요 |
| 15 | 초기화·migration | 조건부 | 2 선택 기능 실검증 | 선택 | migrate/adopt 시험, 대량·중단 시험은 수동 | PostgreSQL 한정. 역방향 migration 없음 |
| 16 | Node/Python 확장 | 조건부 | 2 선택 기능 실검증 | 선택 | extension_abi, exec03, exec08 (da87735c X) | OI-X2 결정이 EXEC-01 DONE과 어긋남. ABI 동결 여부를 결정해야 지원으로 승격 |
| 17 | durable job | 조건부 | 2 선택 기능 실검증 | 선택 | worker-jobs W: jobs·workflow·queues | PostgreSQL job store만. MySQL은 실험 |
| 18 | 진단·관측 | 조건부 | 2 선택 기능 실검증 | 선택 | OTLP, audit, metrics (W) | 대시보드·SLO는 샘플뿐이므로 제외 유지 |
| 19 | 설치 SDK·패키지 | 조건부 | 1 기본 경로 실검증 | 지원 | app-packages run 52064443338 @4f929d82 success (node 단계 232 통과) | Windows 미지원 |

## 8. DONE이지만 수용 조건 미달·범위 과장으로 재분류한 항목

진행률 하락은 의도된 결과다. 126개 중 DONE 119개 가운데 아래 목록은 "DONE이라는 말이 가리키는 기능"이 제품 안에 없거나(4·5·7), 근거가 합성 provider·샘플·기록물뿐이거나(6), 수용 문구의 일부가 구현되지 않은 항목이다.

| ID | 제목 | 체크리스트 | 재평가 | 이유 |
|---|---|---|---|---|
| G-04 | 기능 지원 문서 최신화 | DONE | 6 구현됐으나 미검증 | DONE이지만 문서 간 상충이 남았다: SUPPORT 13행(tenant 제외) 대 SEC-02 구현, 암호화 행 대 OPERATIONS SEC-09, 16행 OI-X2 대 EXEC-01 DONE, 18행 대시보드 없음 대 OPS-08. support-proposal.md 차이 목록 참조. |
| G-06 | 비교 기준선 구축 | DONE | 6 구현됐으나 미검증 | 공식 문서 인용 비교표로, 비교 대상 프레임워크 코드를 실제로 돌린 근거는 확인 필요. |
| G-07 | 지원 매트릭스와 측정 자동화 | DONE | 6 구현됐으나 미검증 | 측정 자동화가 DONE이지만 그 시험이 최신 체크리스트와 어긋나 실패한다(스냅샷이 12-25 기준). 자동 검출이 기능하지 않는다. |
| DATA-05 | 날짜·시간 그룹화 | DONE | 1 기본 경로 실검증 | UTC 월/주/일 버킷만 구현. 수용 문구의 '타임존 경계'는 호출자 지정 업무 타임존이 없어 미충족(체크리스트 12-09가 스스로 인정). 업무 타임존이 필요하면 확장 후처리. |
| DATA-15 | 복잡한 서브쿼리·CTE | DONE | 7 의도적 제외 | 일반 서브쿼리·CTE는 제공하지 않고 두 사례를 기존 기능으로 조합하는 것으로 DONE 처리됐다. 기능이 아니라 의도적 제외다. |
| DATA-17 | 배열 타입 | DONE | 2 선택 기능 실검증 | 확장 입출력·operation output의 List 한정. 저장 필드 배열은 구현하지 않았다(SUPPORT 2행: 저장 필드에 Float·Int64 없음). 수용 문장은 '배열 타입'이라 저장 타입까지 읽힌다. |
| DATA-18 | 구조화된 객체 타입 | DONE | 2 선택 기능 실검증 | 확장 입출력 한정 구조화 객체. 저장 필드 중첩 객체는 Json으로만. |
| DATA-19 | Float 및 큰 정수 | DONE | 2 선택 기능 실검증 | 확장 I/O와 operation output 한정 Float·Int64. 저장 필드 Float·Int64는 없다. 공식 지원 판정은 SUPPORT가 그대로 유지. |
| DATA-24 | 인덱스·쿼리 진단 | DONE | 6 구현됐으나 미검증 | 수용 문장은 '실제 DB 측정'이지만 근거는 정의 기반 조언과 EXPLAIN 시험까지다(체크리스트가 '라이브 advisor 아님'이라 적음). 실 부하 측정 근거는 확인 필요. |
| SEC-06 | API Key 및 기계 인증 | DONE | 5 외부 앱 조합 필요 | DONE의 의미는 '외부 IdP client_credentials JWT로 기계 인증'이다. 제품이 API key를 발급·회전·폐기하는 기능은 없다(체크리스트가 '네이티브 일반 API-key 발급 아님'이라 명시). 외부 IdP 조합 필요. 실 Keycloak 증거는 executor 기록이라 현재 SHA CI 근거가 없다. |
| EXEC-05 | 조건 분기·반복 | DONE | 4 확장으로 구현 가능 | 조건 분기·반복은 제품 기능이 아니라 확장(JS/Python) 코드로 쓴다는 결론으로 DONE. 선언형 분기/반복은 없다. |
| EXEC-07 | 트랜잭션 세부 제어 | DONE | 7 의도적 제외 | savepoint·전파·격리 수준 선택은 제공하지 않기로 했다(단일 원자성 원칙). DONE은 '비교 결과 제외'다. |
| EXEC-10 | Middleware/Interceptor 대안 | DONE | 7 의도적 제외 | 범용 middleware/interceptor는 만들지 않는다. 인증·감사·정책은 서버가 강제하므로 별도 hook 없음. |
| JOB-05 | 승인·반려 패턴 | DONE | 4 확장으로 구현 가능 | 승인·반려·quorum·기한을 위한 제품 primitive는 없다. wait/signal·job 조합으로 앱이 구현하고 그 조합은 재시작을 넘어 실제로 이어짐이 CI에서 확인됐다(담당자 변경·재개 한 시나리오). 체크리스트의 DONE은 '설계 검토 + 패턴'이다. |
| JOB-06 | Saga·보상 | DONE | 4 확장으로 구현 가능 | 재사용 가능한 saga/보상 계약이나 엔진은 없다. 확장 코드로 직접 구현. 결제 실패·중복 보상 회귀는 앱 책임. |
| HTTP-01 | Ingress adapter | DONE | 5 외부 앱 조합 필요 | 외부 REST 라우트 매핑은 제품 기능이 아니라 게이트웨이 앱을 앞에 두는 방식으로 DONE. 제품 라우트 아님. |
| HTTP-02 | 응답 adapter | DONE | 5 외부 앱 조합 필요 | 외부 응답 형태 변환은 게이트웨이 책임. |
| HTTP-03 | Multipart·binary 처리 | DONE | 5 외부 앱 조합 필요 | multipart/binary 입력은 서버가 받지 않고 외부 게이트웨이가 변환한다. |
| HTTP-07 | OpenAPI 호환 | DONE | 5 외부 앱 조합 필요 | 제품이 OpenAPI를 생성하지 않는다. 외부 게이트웨이/스크립트 조합. |
| HTTP-08 | gRPC/외부 protocol | DONE | 7 의도적 제외 | 필요 사례가 확인되지 않아 종료. 의도적 제외. |
| HTTP-09 | 결제 연동 모듈 | DONE | 6 구현됐으나 미검증 | 결제 모듈(checkout·콜백·환불·대사)은 합성(loopback) provider만 상대로 시험했다. 실제 PSP 어댑터와 인증 시험은 없다. 모듈은 앱이 worker 디렉터리에 복사하는 파일이다. mock provider 근거는 제품 runtime 검증으로 세지 않는다. |
| HTTP-10 | 메일·SMS·Push 모듈 | DONE | 2 선택 기능 실검증 | 메일 모듈만 실제 SMTP 수신함(Mailpit)까지 확인한다. SMS·푸시 모듈은 있으나 합성 provider로만 시험했고 'product/MANAGED-EXECUTION.md'도 실제 제공자 증명이 없다고 적는다(그 부분은 6). 모듈은 제품 코어가 아니라 앱이 worker 디렉터리에 복사하는 파일이다. |
| RT-03 | 그룹·테넌트 채널 | DONE | 4 확장으로 구현 가능 | 조직/방 단위 채널 ACL은 제품에 없다. 멤버십 테이블+읽기 구독을 앱이 조합. 다중 인스턴스 전달은 executor 근거. |
| RT-04 | 양방향 실시간 동작 | DONE | 4 확장으로 구현 가능 | send/receive는 create+구독으로 조합. presence/typing은 구현이 없다(수용 문구에 있음). |
| RT-07 | CSV/Excel import/export | DONE | 5 외부 앱 조합 필요 | 제품에 CSV/Excel import·export 기능은 없다. 외부 변환기+API 조합. 수용 문구(대량·formula injection)의 회귀 근거가 main에 없다. |
| RT-11 | AI 모델 호출 공통화 | DONE | 6 구현됐으나 미검증 | mock model provider만. 실제 vendor 호출·과금 근거 없음. 사용량은 합성 값. |
| RT-14 | 기타 DB adapter | DONE | 7 의도적 제외 | PostgreSQL·MySQL 외 어댑터는 의도적으로 지원하지 않는다. |
| OPS-08 | 운영 대시보드 및 SLO | DONE | 6 구현됐으나 미검증 | 샘플 파일만 있다. Grafana·Prometheus에 올려 지표가 나오는지 실행한 근거가 없다. SUPPORT 18행은 '대시보드와 SLO는 제공하지 않는다'. |
| DX-06 | 반복 확장 탐지 | DONE | 6 구현됐으나 미검증 | 탐지 도구가 제품에 있는지 확인되지 않음. 보고서 수준(CANDIDATE_OR_TOOL_ONLY). |
| DX-07 | AI 작성·수정 루프 | DONE | 6 구현됐으나 미검증 | harness는 CI에서 돌지만 에이전트 실행 12회는 기록물이다. 토큰은 Agent 도구 subagent_tokens 합계뿐(입출력 구분 없음), 정답 가림은 지시이며 강제가 아니다. |
| APP-01 | [historical source retired] 유형 | DONE | 1 기본 경로 실검증 | 대표 fixture 수용이다. 원 historical application evidence (retired; not current proof)의 게스트 티켓·선물 점수·북마크·잠금 등은 구현하지 않았다(app01 문서가 'not a port' 명시). 수용 문구의 '기존 동작 비교'는 미충족. |
| APP-03 | 전자상거래 | DONE | 1 기본 경로 실검증 | 결제는 내부 장부와 payload 일치까지이고 PSP 연동·환불·정산은 시나리오에 없다. 수용 문구(환불/정산/통계)는 일부 미충족. |
| APP-05 | historical application evidence (retired; not current proof) 유형 | DONE | 6 구현됐으나 미검증 | 주기 수집·시계열·검색 시나리오는 CI에서 돌지 않는다. 확인 필요. |
| APP-06 | historical application evidence (retired; not current proof) 유형 | DONE | 6 구현됐으나 미검증 | AI streaming·RAG·세션은 각 항목(HTTP-05, RT-10, RT-11)의 근거를 합친 것이다. 결합 시나리오의 CI 근거 없음. |
| APP-07 | 실시간 채팅 | DONE | 4 확장으로 구현 가능 | presence/typing/방 권한은 제품에 없음(RT-03/04). 앱이 조합. |
| APP-09 | 생산성 측정 | DONE | 6 구현됐으나 미검증 | 코드량 비교 문서. 실행으로 재현되는 시험 아님. |
| APP-11 | 최종 포괄성 판정 | DONE | 6 구현됐으나 미검증 | 12-25 스냅샷이라 이후 DONE 변경(SEC-06/07 등)이 반영 안 됨. 이 문서가 대체한다. |

## 9. 이 감사에서 새로 확인한 결함과 근거 공백

1. **현재 main이 빨갛다.** `ed902e76`에서 Verify(run 52064687139)의 core 단계와 SDK semantic e2e(run 52064691538)가 clippy에서 멈췄다. `crates/aip-service/src/preflight.rs:681` `collapsible_if`(FINAL-04), `spikes/spike-v5-sdk` `canonical_contract` 시험의 `very_complex_type`(FINAL-01) 등이다. 그래서 현재 SHA의 전체 시험 근거는 없고, 가장 최근의 전체 성공은 `a1251b5a`다. 이 문서의 모든 "Verify 근거"는 그 SHA다. 수정 후 Verify·SDK semantic을 다시 돌려야 이 표의 1·2분류 상당수가 현재 SHA로 올라간다. 이 감사는 수정하지 않았다(다른 트랙 소유).
2. **Object storage workflow의 `git diff --check`가 실패한다**(run 52064084206 @`da87735c`). 저장소 시험은 모두 통과했고 `product/modules/tests/convert.test.mjs:284`와 `product/modules/tests/fixtures/convert/pdf-encrypted.pdf`의 줄 끝 공백이 원인이다. RT-08/09의 CI 성공 표시를 막는다.
3. **G-07의 측정 자동화 시험이 현재 main에서 실패한다.** `coverage-evidence-report`, `current-capability-scope-report`, `g07-capability-measurement` 시험이 12-25 스냅샷과 갱신된 체크리스트의 불일치로 깨지고, 어느 workflow도 이를 돌리지 않는다. `check-crosswalk`와 `status-report`만 CI에 있다.
4. **CI에 편입되지 않은 근거**: DATA-01~06·11~14·21의 제품 경로(T1) 확인(이 감사의 탐침 4개), OPS-03의 대량·중단 시험 `large_backfill`·`mid_ddl_interruption`(`--ignored`, 수동), Python SDK 단위 시험 대부분(FakeServer, `verify.sh`가 돌리지만 서버 없음). `final-authz-*` 시험의 CI 위치는 확인하지 못했다(확인 필요).
5. **`#[ignore]` 시험은 전용 workflow에서만 돈다.** Verify에서 ignored 52개: MinIO·GCS HTTPS, Vault `secrets_vault`, Redis/Mongo, Socket.IO 실제 클라이언트, `concurrency_probe_http`, `object_ledger_s3`, `ops09_mixed_soak` 등. 해당 workflow를 돌리지 않으면 근거가 없다. 12월 이후 한 번도 돌지 않은 workflow가 있다(app-packages, concurrency-contracts, deploy-checks, semantic-conformance는 이 감사가 `4f929d82`에서 처음 다시 돌렸고 모두 성공).
6. **테스트가 아니라 기록물인 근거**: EXEC-05/07/10, JOB-05/06, HTTP-01/02/03/07, RT-03/04/07, SEC-03·06의 일부는 executor 아카이브(tarball)와 해시로 적힌 영수증이다. main에 시험이 없어 재실행할 수 없다.
7. **mock·합성 provider**: HTTP-09 결제, HTTP-10 SMS·푸시, RT-11 model, SEC-13 외부 발송은 loopback fake뿐이다. 실제 provider로 증명한 것은 없다.
8. **Verify 로그의 `FAILED` 1건**은 의도된 변이 대조(`runtime_probe_timeout_keeps_leader_identity_owned_until_cleanup`을 일부러 깨뜨려 시험이 잡는지 확인)이며 실패가 아니다.
