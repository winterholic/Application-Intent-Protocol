# FINAL-18 릴리스 후보(RC) 검증 준비

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Track L, 2026-12-27. 이 문서는 메인이 고정 SHA에서 RC를 판정하기 전의 준비 기록이다. **출시 승인이 아니다.** `release-candidate.yml`, `release.yml`, `aip-release-gate.yml`은 dispatch하지 않았고 태그와 게시도 없다. `RELEASE_BLOCKED`는 그대로다.

## 1. 요약

- RC가 `required` 집계에서 요구하는 workflow는 18개다(이 작업에서 `ops-gaps`를 더했다). 표는 2절.
- RC에 새로 편입한 것: `ops-gaps`(graceful shutdown, 요청 예산, toxiproxy, 플랫폼 4종, PostgreSQL/MySQL differential), `database-contracts`의 `migration-large`(`large_backfill`, `mid_ddl_interruption`), `tools/verify.sh`의 4개 시험(`capabilities-canonical`, `wire-error-retry-parity`, `version-input`, `final17-t1-probes`), Verify·release gate의 pyright 필수화.
- 로컬 release gate를 main에서 돌렸더니 **같은 SHA의 CI도 통과하지 못했을 결함 6건**이 나왔고 모두 고쳤다(5절). 그중 둘은 CI가 `rustup update stable`로 받는 clippy(1.101)가 로컬(1.98.1)보다 엄격해서 생기는 위험이고, 하나는 `ops-gaps`의 `cargo test | grep` 단계가 실패한 시험을 통과로 처리하던 구멍이다.
- 로컬 게이트의 최종 결과는 4절.

## 2. RC 필수 workflow와 job

`release-candidate.yml`은 (작성 시점에는 `workflow_dispatch`, `release/**` push, `v*` tag push였고 결정 반영 이후 `workflow_dispatch`뿐이다) 아래 workflow를 같은 SHA로 호출하고, `required` job이 `scripts/release-candidate-required.py`로 (a) 호출한 workflow의 `needs` 결과가 모두 `success`, (b) 이 run의 모든 job이 같은 SHA에서 `completed/success`(예외: `worker-jobs-linux / crypto-compile-repair`만 skip 허용)임을 확인한다. 발행 단계는 없고 `product/tests/test_release_candidate_required.py`가 이를 고정한다.

"마지막 run"은 `gh run list --workflow <file>`의 가장 최근 run이다. **RC는 후보 SHA 하나에서 전부 다시 돌아야 하므로 이 표의 성공은 RC 성공의 근거가 아니다.** 근거 경계는 SHA다.

| RC job | GitHub job(runner, 제한) | 검증하는 것 | 마지막 run (id, SHA, 결론) | 비고 |
| --- | --- | --- | --- | --- |
| `verify` | `head-fast`(ubuntu, 30분), `core`(ubuntu, 90분) | head-fast: 스크립트 문법, workflow 구조와 RC 판정 시험, 도구 단위 시험, 버전 일관성, fmt. core: `tools/verify.sh` 전부(fmt, clippy `-D warnings` 11단계, workspace·엔진 7개 Rust 시험, Socket.IO, Python·Node·SDK 시험, 최종 정책 거절 시험)와 Bubblewrap 격리, historical application evidence (retired; not current proof) 브라우저·MySQL worker e2e | 52084770626 `6a28382f` 진행 중. 직전 성공 52053734922 `a1251b5a` | `ed902e76`의 실패(52064687139)는 clippy였고 이후 수정됨. core는 CI 2 vCPU에서 40~60분 |
| `release-gate` | `release-gate`(ubuntu, 60분) | `scripts/release-gate.sh`: 새 clone, npm ci, **`tools/verify.sh` 재실행**, release build, 패키징, checksum, 바이너리·SDK smoke, 기준 릴리스(`4c27040c`) 빌드, 업그레이드·롤백 드릴 | 52053673549 `a1251b5a` success | 같은 `verify.sh`를 Verify와 중복 실행 |
| `database-contracts` | `postgres-runtime-role`(25분), `mysql-and-mariadb-fences`(25분), **`migration-large`(30분, 신규)** | SCRAM 인증 아래 최소 권한 역할, MySQL·MariaDB fence·drift·job·auth store, 대형 migration(2.0절) | 52083254429 `19ebdb4f` success(3 job) | `migration-large`는 이 작업에서 추가 |
| `worker-jobs-linux` | `worker-jobs`(40분), `mysql-managed-workers`(40분), `crypto-compile-repair`(skip 허용) | Bubblewrap 아래 job·workflow·파일·암호화·tenant·webhook·trigger, `abi_contract`·`abi_protocol`, `final-flow-*`·`final-authz-*`, historical application evidence (retired; not current proof) 기능, MySQL 8.4 관리형 worker(중첩 job 복구, workflow, webhook, 파일 검사, OAuth job 등) | 52067226710 `42561932` success | `mysql_managed_jobs`가 부하에서 간헐 실패(LEDGER FINAL-03 관찰, 트랙 K 조사 중) |
| `cgroup` | `startup-comparison`(matrix, 20분), `cgroup-v2`(20분) | Linux cgroup v2 자원 제한, 시작 시간 비교 | 51923080446 `92b00b93` success | 12-26 이후 코드 변경분은 다시 돌지 않았다 |
| [historical source retired] | `contracts`(35분) | historical application evidence (retired; not current proof) 잔여 계약, wire 레지스트리·재시도 정책·생성 문서, Python SDK wheel과 타입 | 52086673873 `29d54d17` success | 이 작업에서 사전 실행(12-12 이후 처음) |
| [historical source retired] | `native-order`(20분) | 고정된 historical application evidence (retired; not current proof) ORM의 PostOrder 회귀와 음성 대조 | 52086676657 `29d54d17` success | 사전 실행(12-12 이후 처음) |
| `deploy-checks` | `tls-proxy`(30분) | 실제 Caddy TLS 앞의 Origin·헤더·SSE·WebSocket, OIDC 탐색·JWKS, 실제 Keycloak 토큰 | 52081287581 `b9fcfc84` success | |
| `dependencies` | `audit`(30분) | cargo audit·deny, npm audit, pip-audit 전 lock 파일 | 50782438897 `0ed77b1c` success(schedule, 12-21) | 매주 월요일 schedule도 있다 |
| `app-packages` | `release-packages`(30분) | 단일 버전 원천, 패키징 경계, 이동한 릴리스 패키지와 설치 SDK 소비자, 배포 lifecycle | 52081282339 `b9fcfc84` success | |
| `brokers` | `kafka-rabbitmq`(25분) | 실제 Kafka·RabbitMQ 프로토콜, worker 복구, SASL_SSL·TLS | 52064086723 `da87735c` success | |
| `object-storage` | `object-storage`(30분) | MinIO 장부·ListScan, SEC-14 erase, RT-08 provider 탐침, GCS emulator. 끝에 `git diff --check` | 52064084206 `da87735c` **failure** | 실패 원인은 공백 오류(`882f8d1e`에서 수정). 재실행 52088418552 진행 중 |
| `sdk-semantic-e2e` | `sdk-postgres-17`(35분) | 생성 SDK와 정의 의미 여정, 선언 parity, author loop, 템플릿, fresh clone. 앞에 fmt·변경 crate clippy | 52064691538 `ed902e76` **failure** | clippy(`preflight.rs:681`)로 시험 전에 멈춤, 이후 수정됨. 재실행 52088415674 진행 중 |
| `semantic-conformance` | `service-flow`(25분) | Core 공유 의미 fixture, PostgreSQL 런타임 fixture, 서비스 정책 회귀, HTTP·PostgreSQL 계약 | 52064448134 `4f929d82` success | |
| `macos-platform-tests` | `macos-sandbox`(macos-15, 50분) | Seatbelt profile, 네트워크 차단 worker, operation-only 서비스, v6 worker 수명 | 52082983609 `2ee240c1` success | `b9fcfc84`의 run 52081285020은 failure였다(원인 미확인, 확인 필요) |
| `independent-consumers` | `consumers`(30분) | 후보 SHA로 빌드한 core로 독립 앱 둘을 설치·실행·migrate·롤백, 출처(SHA) 단위 시험 | 52086679669 `29d54d17` success | 사전 실행(11-22 이후 처음) |
| `concurrency-contracts` | `stable-probes`(40분) | 안정 동시성 탐침(프로세스 하나씩) | 52064445569 `4f929d82` success | |
| **`ops-gaps`**(신규) | `sdk-parity`(20분), `service-postgres-17`(45분), `service-mysql-84`(45분), `platform-matrix`(ubuntu x64·arm, macos-15, macos-15-intel, 각 60분) | SDK parity, 롤아웃 gate, 계약 공존, OPS-09 복원력·soak·toxiproxy 분단, FINAL-06/07 shutdown·요청 예산, MySQL 8.4 동등 시험과 PostgreSQL/MySQL differential, 플랫폼별 설치·업그레이드·업그레이드 드릴 | 52084194274 `57b86794` success(macos-15 job 하나를 재실행해 통과) | 이 작업에서 RC에 편입 |

동시성: RC는 약 30개 job을 한꺼번에 낸다. 호스트 러너 동시 한도(macOS 포함)를 넘으면 queued로 기다릴 뿐 실패하지는 않지만 wall time이 늘어난다(`ops-gaps` 4개 matrix가 더해졌다).

### RC 밖 workflow (호출하지 않음)

| workflow | 성격 | 마지막 run | 비고 |
| --- | --- | --- | --- |
| `release.yml` | 게시 경로(태그), main에서 dispatch하지 않음 | 44790945493 | 이 작업의 범위 밖 |
| `exec-resources`, `user-oauth` | `workflow_call`이 열려 있고 `user-oauth`의 주석은 "release-candidate may call this workflow"인데 호출되지 않는다 | 52064081676, 52064079307 `da87735c` success | **결정 필요**: RC에 더할지. 두 workflow 모두 최근 성공 |
| `long-soak` | 수 시간 부하. 수동 | 52049888310 self-test success | FINAL-15, 트랙 K |
| `focused-recovery`, `native-store-hardening`, `concurrency-exploration` | 진단 또는 정기(schedule) | 52064693642, 52064089214 success | `redis_tls`·`redis_acl_user`·`mongo_replica_set_retry`는 이 workflow에서만 돈다 |

## 3. FINAL 시험이 실행되는 곳

RC가 부르는 workflow에서 실행되는지 확인한 결과다(이 작업 이후). `product/tests/test_release_candidate_required.py`의 `FinalTestWiringTest`가 같은 목록을 고정한다(목록에 있는데 어디서도 안 돌면 실패).

| 시험 | 실행 위치 | 이전 |
| --- | --- | --- |
| `final-flow-*` 5개, `final-authz-lifecycle`, `final-authz-declarative` | `worker-jobs-linux`(Bubblewrap) | 이미 있음 |
| `abi_contract`, `abi_protocol` | `worker-jobs-linux`(`AIP_TEST_BWRAP=1`), 그리고 `verify.sh` 엔진 시험 | 이미 있음 |
| `doc-drift`, `python-type-rejection`, `adopt-existing-db`, `python_sdk_read_rows_test` | `tools/verify.sh` | 이미 있음. 단 `python-type-rejection`의 pyright 두 케이스는 pyright가 없으면 skip이었다 → **pyright 1.1.414 설치와 `AIP_REQUIRE_PYRIGHT=1`을 Verify와 release gate에 추가** |
| `preflight`, `migration_scenarios`, `deployed_facts`, `canonical_*`, `language_compat_golden`, `legacy_fingerprint_golden`, `capabilities_canonical`, `wire_value_parity`, `create_time_url_http`, `graceful_shutdown`, `db_budget`, `extension_actor_http`, `write_extension_call_limit_http`, `read_extension_diagnostics_http`, `final_object_revoke` | `tools/verify.sh`의 `cargo test --workspace`와 엔진 7개 반복 | 이미 있음(`ignore` 없음) |
| `capabilities-canonical`, `wire-error-retry-parity`, `version-input` | `tools/verify.sh`의 node 시험 목록 | **없었음 → 추가** |
| `final17-t1-probes` | `tools/verify.sh`의 node 시험 목록 | **신규**(탐침 4개를 단정으로 바꿈) |
| `ops06-graceful-shutdown`, `mysql_graceful_shutdown`, `adapter_differential`(그리고 `graceful_shutdown`·`db_budget`의 Linux 실행) | `ops-gaps` | `ops-gaps`가 RC 밖이어서 **필수가 아니었음 → RC에 편입**. `adapter_differential`은 어디에도 없었음 → `service-mysql-84` job에 PostgreSQL 서비스를 더해 추가 |
| `large_backfill`, `mid_ddl_interruption` | `database-contracts / migration-large` | **없었음 → 추가** |
| `ops09-network-partition`(toxiproxy) | `ops-gaps / service-postgres-17` | RC에 편입으로 필수가 됨 |

Track F의 T1 탐침 4개(`plan-docs/final-1.0/matrix/tools/probes/`)는 출력만 하고 사람이 SQL 대조값과 비교하던 스크립트였다. `product/tests/final17-t1-probes.test.mjs`가 같은 정의와 시드로 aggregate(`avg`·`countDistinct`·`sumProduct`, 빈 그룹), 다중 그룹 보고서(NULL 그룹·월 버킷·정렬), window, nullable cursor 순회, fullText, 중첩 filterTree, 24개 동시 upsert를 SQL oracle과 비교한다(4 passed ×4회).

### RC 밖에 남은 `#[ignore]` 시험 (참고)

[historical source retired] 9개, `mysql_external_effects`, `slice13b_host`, `redis_tls`, `redis_acl_user`, `mongo_replica_set_retry`, `ops09_mixed_soak`은 어느 필수 workflow도 부르지 않는다(historical application evidence (retired; not current proof) 포팅 시험, 수동 soak, 진단 workflow). FINAL 범위가 아니어서 편입하지 않았고 위험은 6절에 둔다.

## 4. 로컬 release gate

`scripts/release-gate.sh --baseline 4c27040c6d4a2a2931321e1980842be79512bdb0 --ref beef74ba3c6008f5980d97d8243a7b75bec76bb5`를 이 Mac(Darwin arm64, rustc 1.98.1, node 26.9, python 3.13, PostgreSQL 17.11 전용 인스턴스 55830)에서 돌렸다. 출력은 `/Volumes/Backup/projects/aip/rc-gate-local-beef74ba/`(`summary.txt`, `logs/`, `artifact/`).

최종 결과: `ALL STEPS PASSED for beef74ba3c6008f5980d97d8243a7b75bec76bb5`. `beef74ba`는 push 시점의 origin/main이었고 이 문서와 RELEASE-* 문서 수정은 그 뒤 커밋이다(문서만 바뀐다).

| 단계 | 결과 |
| --- | --- |
| clone-release, checkout-release, clone-baseline, checkout-baseline, npm-ci | PASS(각 1~2초) |
| full-regression(`tools/verify.sh`) | PASS 3125초. Rust 626 블록 2825 passed / 0 failed / 50 ignored, Node 797 pass / 0 fail / 0 skip + 2 pass, Python unittest 7개 묶음 전부 OK(367개 묶음은 skipped=1) |
| release-build | PASS 231초 |
| package, artifact-checksums, artifact-binary, artifact-smoke | PASS |
| baseline-build(`4c27040c`) | PASS 28초 |
| upgrade-drill | PASS 3초(`rollbackBinaryOnly`, `rollbackRestore` 모두 기록) |

- `python-type-rejection`의 pyright 두 케이스가 `AIP_REQUIRE_PYRIGHT=1`에서 실제로 실행됐다(`pyright strict accepts the generated decimal binding ...` ✔). pyright가 없으면 skip하던 이전 동작은 CI에서 더 이상 허용되지 않는다.
- 게이트는 5번 돌렸다. 앞 네 번(`588dc088`, `19ebdb4f`, `bedf11fd`, `6a28382f`)은 아래 5절 결함으로 멈췄거나 시험 실패를 냈다. **통과 근거는 다섯 번째(`beef74ba`)뿐이다.** 앞선 SHA의 부분 통과는 세지 않는다.
- 로컬 게이트가 하지 않는 것: Linux 전용 시험(Bubblewrap, cgroup, `AIP_TEST_BWRAP`), 서비스 컨테이너가 필요한 Kafka·RabbitMQ·MinIO·Keycloak·Caddy·toxiproxy, macOS 15 러너. 이 값은 RC의 해당 workflow가 책임진다. MySQL 8.4는 별도 컨테이너(`adapter_differential`)로, Mongo·Redis는 compose 컨테이너로 따로 확인했다.
- 로컬 rustc는 1.98.1이고 CI는 `rustup update stable`(1.101.0)이다. 이 차이로 CI에서만 실패하는 clippy가 생긴다(5절 2, 3번). 격리된 rustup으로 1.101.0에서 `verify.sh`의 모든 lint 단계를 따로 돌려 통과를 확인했다(`LINT1101 status=0`, 로그 `/private/tmp/aip-final-l-lint1101b.out`).
- 기록된 flaky: `http_blackbox`(`malformed_forged_and_hostile_requests...`)가 게이트 4번째 실행에서 `server stopped answering a legitimate caller after forged tokens: <connect failed>`로 한 번 실패했다. 이 호스트의 load average가 약 80인 상태였고, 격리 재실행 3회(23초, 26초, 16초)는 모두 통과, 게이트 5번째에서도 통과했다. 원인은 확인하지 못했다(부하로 인한 connect 실패로 추정, 확인 필요). 근거 없이 "flaky"로 닫지 말고 RC CI에서 다시 나오면 조사해야 한다.


## 5. 게이트가 찾아 고친 결함

로컬 게이트와 1.101 clippy 점검이 찾은 것이다. 모두 FINAL 트랙 또는 이전 커밋이 main에 넣은 것이고 **체크를 낮추지 않고 코드나 시험을 고쳤다.**

| # | 증상 | 원인 | 고친 곳(커밋) |
| --- | --- | --- | --- |
| 1 | MySQL all-target clippy 실패(1.98 이상) | `mysql_graceful_shutdown.rs` 머리말 doc 줄의 `doc_lazy_continuation` | `19ebdb4f` |
| 2 | workspace clippy 실패(1.101에서만. CI Ops gaps `service-postgres-17`도 같은 오류) | `extension_scan.rs`의 같은 값을 돌려주는 `if` 두 갈래(`if_same_then_else`), 트랙 I `c20bcb9c` | `bedf11fd` |
| 3 | MySQL all-target clippy 실패 | `mysql_job_retention.rs`의 `assert_eq!(cond, true)`(`bool_assert_comparison`), 트랙 K `05d03214` | `6a28382f` |
| 4 | `aip-ir codes emission_sites_per_code_are_pinned` 실패 | 발생 지점 스캐너가 `operator_codes::OPERATOR`(`aip-cli/src/registry.rs`, `6979541a`)를 `codes::` 사용으로 세었다. 경로 조각의 시작일 때만 세도록 스캐너를 고쳤다(기대값은 그대로) | `29d54d17` |
| 5 | `aip-execution outbound_boundary_tests` 2개 간헐 실패(macOS) | 시험용 loopback 서버가 accept한 소켓이 listener의 `O_NONBLOCK`을 물려받아 `EAGAIN`(os error 35) | `29d54d17`(accept 뒤 `set_nonblocking(false)`, 3회 연속 통과). 부하에 따라 달라 결정적 재현은 못 했다 |
| 6 | `spike-v4-worker write_read_in_transaction` 결정적 실패(macOS) | worker가 `python3 -P`로 뜨는데 `-P`는 Python 3.11 이상이다. 시험이 `/usr/bin/python3`(macOS 3.9.6)로 고정돼 있어 `Unknown option: -P`로 종료 → 모든 ctx 호출이 `WIRE.WORKER_FAILED` | `beef74ba`(고정 경로를 빼고 PATH의 python3 사용. Linux CI는 영향 없음) |
| 7 | `Ops gaps`의 OPS-09 복원력 단계가 시험 실패를 통과로 처리 | `cargo test ... | grep ...`를 GitHub 기본 `bash -e`(pipefail 없음)로 실행해 종료 코드가 `grep`의 것이 됨 | `19ebdb4f`: `set -euo pipefail`. `FinalTestWiringTest`가 같은 형태를 막는다 |
| 8 | `python-type-rejection`의 pyright 두 케이스가 CI에서 skip | pyright 미설치 시 skip | `19ebdb4f`: 1.1.414 설치, `AIP_REQUIRE_PYRIGHT=1` |
| 9 | `adapter_differential`, `large_backfill`, `mid_ddl_interruption`, `capabilities-canonical`, `wire-error-retry-parity`, `version-input`이 어떤 필수 job에서도 안 돎 | 위 3절 | `19ebdb4f` |

6번 관련: `product/INSTALL.md`는 Python 3.9 이상, `product/platform-matrix.json`은 Python worker와 SDK에 `>=3.10`이라고 쓰고, 코드는 실제로 `-P`(3.11)를 요구한다. 세 문서와 코드가 서로 다르다. 이 작업에서는 고치지 않았다(6절 결정 1).


## 6. 남은 위험과 결정 필요 사항

> 아래 "결정이 필요한 것" 1~4와 위험 4는 메인이 결정했고 반영했다. 결과는 문서 끝의 "결정 반영" 절이다.

### 남은 위험

1. **RC 본 실행은 하지 않았다.** 위 표의 성공은 SHA가 제각각이다. 메인이 고정 SHA를 정해 RC를 dispatch해야 판정이 된다. 사전 실행으로 새로 통과한 것: `ops-gaps`(`57b86794`, 신규 `adapter_differential` step 포함), `database-contracts/migration-large`(`19ebdb4f`), [historical source retired]·[historical source retired]·`independent-consumers`(`29d54d17`), `sdk-semantic-e2e`·`object-storage`(`beef74ba`).
2. **Verify core**는 `08c3252f`(또는 이후)에서 진행 중이다(`52089352216`). 새 verify.sh 시험과 pyright 필수화를 CI에서 처음 거치는 run이다. 결과가 나오기 전에는 "CI에서 확인됨"으로 쓰지 않는다. `core`는 CI에서 40~60분이다.
3. **RC 판정은 SHA 하나여야 한다.** 새 push가 들어오면 사전 실행 결과가 무효다. 후보를 정한 뒤 RC에 필요한 변경 외에는 막아야 한다.
4. **1.101 clippy 위험.** CI가 `rustup update stable`을 쓰는 한 새 stable이 나올 때마다 같은 종류의 실패가 새로 생긴다. rust-toolchain 고정은 RC 범위 밖이라 건드리지 않았다(결정 2).
5. **`http_blackbox` 연결 실패 한 번**(4절). 원인 미확인.
6. **RC 밖 `#[ignore]` 시험**(3절 마지막). historical application evidence (retired; not current proof) MySQL 포팅 시험, `mysql_external_effects`, `slice13b_host`, 수동 soak, `redis_tls`·`redis_acl_user`·`mongo_replica_set_retry`는 어떤 필수 workflow도 부르지 않는다. 이전부터 그랬고 FINAL 범위 밖이다.
7. **`plan-docs/backend-capability/`의 snapshot 시험**은 RC가 부르지 않으며 LEDGER M4가 말하는 기존 실패가 있다.
8. **`mysql_managed_jobs` 부하 flaky**(LEDGER FINAL-03 관찰)는 트랙 K가 조사 중이다. `worker-jobs-linux / mysql-managed-workers`에서 다시 나올 수 있다.
9. **`macos-platform-tests`**는 `b9fcfc84`에서 한 번 실패한 이력이 있다(원인 미확인, 확인 필요). `2ee240c1`에서는 통과.
10. **`cgroup`**의 마지막 성공은 `92b00b93`이고 이후 코드 변화는 거치지 않았다. RC 본 실행에서 확인된다.
11. **로컬 게이트 호스트 한계**: macOS·Python 3.13. 문서가 약속하는 Python 3.9~3.10 환경(결함 6)과 Linux 전용 항목은 이 게이트가 보증하지 않는다.
12. 이 작업 중 로컬 게이트 재시작 때 `pkill -f`를 넓은 패턴으로 쓴 적이 있다. 이 Mac은 다른 트랙과 공유라 다른 트랙의 `verify.sh`가 같이 죽었을 가능성을 배제하지 못한다(눈에 띈 영향은 없었다).

### 결정이 필요한 것

1. Python 최소 버전 문서(`INSTALL.md` 3.9+ / `platform-matrix.json` >=3.10 / 코드 `-P`=3.11+)를 하나로 맞출지. 권장: 실제 CI(Ubuntu 24.04의 3.12)와 코드 요구에 맞춰 3.11+로 문서를 고치고 시험으로 고정. 이 작업에서는 문서를 바꾸지 않았다(릴리스 약속이 바뀌는 사안이라 메인 판단 필요).
2. `exec-resources`, `user-oauth`를 RC에 편입할지. 권장: 편입(둘 다 `workflow_call`이 열려 있고 최근 성공, 비용은 job 2개).
3. Rust 툴체인을 고정할지(`rust-toolchain.toml` 또는 workflow의 버전 고정). 권장: 1.0 RC 동안은 고정하고 stable 추종은 별도 주기로.
4. RC가 `release/**` push로도 자동 실행되는 점. 12월의 `release/**` push run은 모두 실패였다. 이 브랜치를 쓰기 전에 RC를 수동으로만 돌릴지 정해야 한다.

위 어느 것도 출시 승인이 아니다. `RELEASE_BLOCKED`는 유지된다.

## 7. 결정 반영 (Track N, 2026-12-27)

메인의 결정 4개를 반영했다. 코드는 main에 push했다(아래 커밋). `release-candidate.yml`, `release.yml`, `aip-release-gate.yml`은 dispatch하지 않았고 태그·게시도 없다. **출시 승인이 아니다.** `RELEASE_BLOCKED`는 그대로다.

### 7.1 Python 버전 정합 (결정 1)

- 사실: Python SDK는 `product/python/pyproject.toml` `requires-python = ">=3.9"`(3.9와 3.14에서 wheel 설치·호출 확인, VERIFICATION.md). Python worker는 `spikes/spike-v4-worker/src/lib.rs`가 `python3 -P`로 띄우고 `-P`는 3.11부터라 3.11+다. 문서는 INSTALL.md 3.9+, `platform-matrix.json` `>=3.10`(SDK와 worker 둘 다)으로 서로 달랐다.
- 문서를 "SDK 3.9+, Python worker 3.11+"로 맞췄다: `INSTALL.md`(새 "Python 요구" 절, Python SDK 절, 빌드 표의 컴파일러 버전), `GETTING-STARTED.md`(준비 표), `SDK.md`, `SUPPORT.md` 16번 행(메인 소유 문서이나 결정이 명시한 파일이라 해당 문장만 고쳤다), `platform-matrix.json`(네 target 모두 `Python worker >=3.11 (the worker runs python3 -P); Python SDK >=3.9 (client side only)`).
- 진단: 원래는 `aip service preflight --live`와 `serve` 시작이 3.11 미만 `python3`를 못 잡았다. 런타임 probe가 `python3 --version`만 돌려 3.9도 통과했고 첫 확장 호출이 `Unknown option: -P`로 `WIRE.WORKER_FAILED`가 됐다. `spikes/spike-v4-worker/src/isolation.rs`의 `WorkerLaunchConfig::probe`가 Python일 때 버전 줄을 읽어 3.11 미만이면 `InvalidInput`으로 거부한다(감지한 버전, `python3 -P` 이유, `workers.runtime_executable` 해결책, SDK는 3.9+라는 구분을 메시지에 담는다). `serve`(`server.rs`의 두 probe 호출)와 `preflight --live`(`WORKER_LAUNCHER_UNAVAILABLE`, fix 문구에 3.11 명시)가 같은 probe를 쓰므로 기존 preflight 표 구조를 그대로 따른다. 알아볼 수 없는 출력(래퍼, 시험용 runtime)은 판단하지 않는다.
- 시험: `isolation::tests::python_runtime_older_than_the_worker_minimum_is_refused_with_its_cause`, `python_version_banner_is_judged_by_major_and_minor_only`(단위), `aip-cli/tests/preflight.rs`의 `a_python_worker_on_a_python_older_than_3_11_is_refused_with_its_cause_by_preflight_and_serve`(실제 `aip` 바이너리로 preflight와 serve가 같은 원인을 말하고 3.11 runtime은 통과하는 대조). 검사를 꺼 보니(`if false &&`) 이 통합 시험이 실패했고 되돌리자 통과했다. 문서 구성 시험은 `platform-matrix.test.mjs`의 새 시험이 SDK 최소(pyproject)와 worker 최소(`PYTHON_WORKER_MINIMUM`, `python3 -P`)를 코드에서 읽어 INSTALL·SUPPORT·GETTING-STARTED·SDK·matrix가 둘을 같게 말하는지, "둘 다 3.9/3.10 하나"라는 문장이 없는지 고정한다.
- 사전에 있던 결함: Linux [historical source retired]는 업스트림 historical application evidence (retired; not current proof) oracle용으로 `setup-python 3.8`을 PATH 맨 앞에 두는데, `beef74ba`가 `write_read_in_transaction`을 PATH의 `python3`로 바꾼 뒤 이 workflow의 두 단계가 `WIRE.WORKER_FAILED`로 실패했다(52097583902). 시험이 `AIP_TEST_WORKER_PYTHON`을 읽도록 하고 두 단계가 `/usr/bin/python3`를 지정한다. 3.11 미만 Python을 설정하는 workflow가 이를 빠뜨리면 `FinalTestWiringTest`가 실패한다.

### 7.2 exec-resources와 user-oauth를 RC에 편입 (결정 2)

`release-candidate.yml`이 `exec-resources`와 `user-oauth` job을 부르고 `required`의 `needs`에 넣었다(필수 20개). `exec-resources.yml`의 concurrency를 다른 호출 workflow와 같은 형태로 맞췄다(RC가 호출하는 workflow는 같은 lane 형식을 가져야 한다는 기존 시험 때문). `test_release_candidate_required.py`: `ReleaseCandidateCompositionTest`가 필수 집합을 이름으로 고정하고, 두 workflow가 각자 파일로 불리는지 확인한다. 기존 시험(needs 일치, workflow_call 열림, publish 패턴 없음, SHA 고정 checkout, concurrency lane)은 자동으로 두 workflow를 포함한다. `RELEASE-GATE.md`의 필수 job 목록(18개에서 20개)과 `BRANCH-PROTECTION.md`·`VALIDATION.md`의 개수, `CHANGELOG.md`를 같이 고쳤다. 두 workflow는 편입 전 dispatch에서 통과했다(7.5절).

### 7.3 Rust 툴체인 고정 (결정 3)

- 버전: **1.101.0**. 1.101.x 중 설치 가능한 것은 1.101.0뿐이다(`static.rust-lang.org/dist/channel-rust-1.101.0.toml` 200, 1.101.1·1.101.2는 404. 현재 stable도 1.101.0 `4fe83d837 2026-12-22`). 로컬 Mac에 1.101.0을 설치하고 CI와 같은 rustc로 lint를 돌렸다.
- 원천은 `rust-toolchain.toml` 하나(`channel = "1.101.0"`, minimal 프로파일, rustfmt·clippy). `scripts/rust-toolchain.sh`가 `version`·`install`·`check`를 제공하고 모든 workflow의 `rustup update stable`/`rustup default stable`/`rustup toolchain install stable`/`rustup component add ...` 35곳을 `scripts/rust-toolchain.sh install` 한 줄로 바꿨다(`dtolnay/rust-toolchain`이나 `actions-rs`는 원래 없었다). `release.yml`도 자체 `RUST_VERSION: 1.98.1`(macOS)과 `rust:1.98.1-bookworm` 컴파일러 대신 같은 스크립트를 쓴다. Linux 컨테이너 이미지 태그는 glibc 기반을 정할 뿐이고(`rust:1.101.0-bookworm` 이미지는 아직 Docker Hub에 없다) 컴파일러는 스크립트가 컨테이너 안에서 1.101.0을 설치한다. 주석과 `INSTALL.md`에 그렇게 적었다.
- 기록과 강제: `tools/verify.sh`는 시작에 `scripts/rust-toolchain.sh check`를 실행해 `rust toolchain: rustc 1.101.0 (...) (pinned 1.101.0)`를 로그에 남기고 다른 rustc이면 cargo 호출 전에 실패한다. `scripts/release-gate.sh`는 후보 SHA의 clone에서 같은 점검을 `rust-toolchain` 단계로 돌리고 `summary.txt`에 남긴다(host 줄의 rustc 기록도 그대로). 시험: `RustToolchainPinTest`(정확한 x.y.z, 어떤 workflow도 움직이는 toolchain을 고르지 않음, cargo를 쓰는 모든 job이 checkout 뒤 cargo 앞에서 설치, 가짜 rustc로 check의 성공·실패, `stable`·`1.101` 같은 떠 있는 channel 거부), `test_rust_lint_gate.py`(verify.sh가 다른 rustc에서 cargo 호출 없이 멈춤, 로그에 버전 기록), `release-gate-postgres-toolchain.test.mjs` 갱신. 변이 확인: 한 workflow에서 설치 줄을 빼면, release-candidate에 `release/**` push를 되살리면 해당 시험이 실패했다.
- 로컬 lint(1.101.0, `verify.sh`의 lint 단계와 같은 명령): `LINT status=0`(`cargo fmt --all --check`, workspace lib·bin clippy, auth·migrate·service all-target, PoC runtime, MySQL feature, 엔진 7개 clippy, aip-crypto 전 feature, 전부 `-D warnings`). 출력 `/private/tmp/aip-final-n-lint.out`.
- 깨끗한 rustup 홈에서 `scripts/rust-toolchain.sh install`이 1.101.0을 설치하고 `check`가 통과함을 확인했다(CI의 첫 설치 경로 모사). 이 작업이 일어나는 호스트는 rustup 1.29.1이다.
- 영향: 저장소에 `rust-toolchain.toml`이 생겨 이 Mac의 다른 worktree도 main을 받으면 첫 cargo에서 1.101.0을 쓴다(미설치면 rustup이 자동 설치. 이 Mac에는 설치해 두었다). target 디렉터리는 한 번 다시 빌드된다. 패키지 소스 매니페스트(`product/tools/package.mjs`의 `manifestFiles`)에는 `rust-toolchain.toml`을 넣지 않았다(`app-package.mjs`는 이미 있으면 수집한다). 소스 묶음에서 빌드하는 사람이 같은 버전을 쓰게 하려면 후속으로 넣는 것을 권한다.

### 7.4 RC 자동 실행 제거 (결정 4)

`release-candidate.yml`의 `on:`이 `workflow_dispatch`뿐이다. `release/**` push와 함께 **`v*` tag push 트리거도 제거했다**(결정의 "수동 workflow_dispatch만"을 따랐다. tag push 실행은 태그를 만든 뒤에 도는 검증이라 게이트가 되지 못한다. 되살리려면 한 줄이다). `WorkflowStructureTest`와 `ReleaseCandidateCompositionTest`가 push·pull_request·schedule·workflow_run 등 어떤 자동 trigger도 없음을 고정한다. `CONTRIBUTING.md`(릴리스 절차 1·3), `BRANCH-PROTECTION.md`, `RELEASE-GATE.md`, `CHANGELOG.md`를 고쳤다.

### 7.5 영향받은 workflow의 dispatch 결과

push한 SHA에서 RC 계열(release-candidate, release, aip-release-gate)을 제외한 workflow를 `gh workflow run <wf>.yml --ref main`으로 1회씩 돌렸다. 모든 workflow가 `scripts/rust-toolchain.sh install`을 거치므로 CI에서 설치 경로를 처음 거치는 run이다. 진단 성격(`long-soak`, `focused-recovery`, `concurrency-exploration`, `native-store-hardening`)은 같은 스크립트 호출만 바뀌었고 구조 시험이 고정하므로 돌리지 않았다(`long-soak`는 수 시간, 나머지는 필수 집합 밖).

각 workflow의 마지막 run이다. 모두 이 변경 이후 SHA에서 돈 것이고(앞의 실패 run과 수리는 아래 표), SHA가 제각각이므로 RC의 근거가 아니다.

| workflow | run id | SHA | 결론 |
| --- | --- | --- | --- |
| Extension execution resources | 52097512249 | `9179ab36` | success |
| User OAuth | 52097518698 | `9179ab36` | success |
| Verify (head-fast, core) | 52101825171 | `f97fdfb6` | success (이전 52097525269 `9179ab36`은 failure) |
| Service semantic conformance | 52097531616 | `9179ab36` | success |
| SDK semantic end-to-end | 52097538020 | `9179ab36` | success |
| Object storage | 52097544140 | `9179ab36` | success |
| App packages | 52097550457 | `9179ab36` | success |
| Deployment checks | 52097557018 | `9179ab36` | success |
| Dependencies | 52097563545 | `9179ab36` | success |
| External brokers | 52097570910 | `9179ab36` | success |
| historical application evidence (retired; not current proof) remaining contracts | 52097577212 | `9179ab36` | success |
| historical application evidence (retired; not current proof) PostOrder | 52098373190 | `f19f5031` | success (이전 52097583902 `9179ab36`은 failure) |
| Concurrency contracts | 52097590686 | `9179ab36` | success |
| Independent 1.0 consumers | 52097596839 | `9179ab36` | success |
| Database contracts | 52097603275 | `9179ab36` | success |
| Linux worker jobs | 52101033679 | `63f91a32` | success (이전 52097610107 `9179ab36`은 failure) |
| Linux cgroup v2 | 52097616562 | `9179ab36` | success |
| Operations gaps | 52097622896 | `9179ab36` | success (`platform macos-15` job은 러너를 못 받아 cancelled된 뒤 `--failed` 재실행으로 통과) |
| macOS platform tests | 52099635792 | `f19f5031` | success (이전 52097629316 `9179ab36`은 cancelled) |


실패 원인과 수리(모두 이번 변경이 만든 것이 아니라 main에 이미 있던 결함이거나 이번에 추가한 시험의 환경 가정이었다):

| run | 실패 | 원인 | 수리 |
| --- | --- | --- | --- |
| 52097583902 historical application evidence (retired; not current proof) PostOrder(`9179ab36`) | `write_read_in_transaction` 두 단계 `WIRE.WORKER_FAILED` | workflow의 `setup-python 3.8`이 PATH 앞에 있고 worker는 `python3 -P`(3.11+). `beef74ba`가 시험의 python 고정 경로를 뺀 뒤 생김 | `f19f5031`: `AIP_TEST_WORKER_PYTHON`, 두 단계에 `/usr/bin/python3`. 재실행 52098373190 success |
| 52097610107 Linux worker jobs(`9179ab36`) | SEC-09 단계의 `encryption-served.test.mjs` 4개 시험 | `c851e00d`(Kim Daeseon, 18:57)가 `service-fixture`의 `stderr`를 getter로 만들었는데 `restart()`가 `f.stderr += chunk`로 대입해 `Cannot set property stderr ... only a getter` | `63f91a32`: 대입 제거(읽는 곳이 없다). 로컬 8 pass 1 skip(Vault 시험은 로컬에서 skip). 재실행 52101033679 success |
| 52097525269 Verify core(`9179ab36`) | 새 `preflight` 시험 | Linux 격리가 runtime의 두 단계 위 디렉터리를 마운트하는데 가짜 python을 temp 디렉터리에 바로 둬서 `/tmp`가 broad directory로 거부됨(이번에 추가한 시험의 결함) | `f97fdfb6`: `<dir>/bin/python3`. 재실행 52101825171 success |
| 52097629316 macOS platform tests, ops-gaps `platform macos-15`(`9179ab36`) | cancelled, step 없음 | 호스팅 macOS 러너를 15분 넘게 못 받아 GitHub가 취소(코드와 무관, 로그 없음) | `macos-platform-tests`는 52099635792로 재dispatch(`f19f5031`), ops-gaps는 같은 run에서 실패한 job만 재실행(`gh run rerun --failed`) |

### 7.6 실행하지 못한 것과 남은 일

- `release-candidate.yml`, `release.yml`, `aip-release-gate.yml`: 금지라서 실행하지 않았다. 구성 시험(`product.tests.test_release_candidate_required` 49개)과 구조만 확인했다. 20개 필수 집합이 한 SHA에서 같이 통과하는지는 RC 본 실행에서만 확인된다.
- 위 dispatch 결과는 각 SHA에서의 개별 결과이고 RC의 근거가 아니다(근거 경계는 SHA 하나).
- `release.yml`의 새 설치 단계(컨테이너 안 `scripts/rust-toolchain.sh install`, glibc 상한 2.34 유지)는 dispatch하지 못했다. 컨테이너에서 rustup이 1.101.0을 받는 경로는 첫 릴리스 빌드에서 처음 거친다(확인 필요).
- 로컬 호스트에서 Linux 격리(bwrap)로 새 preflight 시험은 돌리지 못했다. Verify core(Linux)의 결과가 그 근거다.

