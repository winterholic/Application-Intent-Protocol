# SEC-02/05/09/10/12 남은 수용 기준 점검 (secgap)

작성: 2026-12-27. 공유 원장(framework-completeness-checklist, remaining-acceptance-register, README, STATUS)은 수정하지 않았다. 상태 판정은 원장 소유자가 이 파일을 근거로 한다.
커밋(main): f5aacfc7, ac5f2724 (SEC-02), d72496d9 (SEC-12), c0e53e0a (SEC-05), 628242ab (SEC-10), 91fd841d (SEC-09 게이트), d3651f03 (impl 문서와 SEC-09 backup CI 단계), 2d3d326a (clippy 수정). 설계 문서: `plan-docs/decisions/SEC-{02,05,09,10,12}-*-2026-12-26-claude.md`. 구현 증거: 같은 디렉터리 `sec{02,05,09,10,12}-*-impl-2026-12-26-claude.md`.

## 요약표

| 항목 | 판정 | 요지 |
| --- | --- | --- |
| SEC-02 tenant 자동 격리 | 충족(범위 명시) | read/create/apply/bundle/compose/aggregate/job/extension/events 공격 시험 통과. tenant 바인딩된 durable job·file·object·message·rag·privacy, MySQL은 명시적 거절 |
| SEC-05 재인가 원자성 | 충족(PostgreSQL), MySQL 미충족 | 권한 변경·token revoke·배포 변경 대 읽기·effect의 실제 DB 동시성 시험 통과. MySQL worker 쓰기 lease 없음 |
| SEC-09 저장 암호화 | 미충족 | 서빙 경로 CRUD·검색·rekey 활성화는 하지 않음. 라이브러리 계층 시험, 게이트 고정 시험, 지원 범위 표, 결정 문서만 |
| SEC-10 비밀 관리 | 충족(로컬 Vault로 대체) | worker·로그 노출 차단, rotation, provider 장애 시험 통과. 실제 클라우드 KMS는 시험 못 함(허용되지 않음) |
| SEC-12 한도·quota 확장 | 충족(PostgreSQL), MySQL 미충족 | tenant/route/action, 분산, 다중 인스턴스, 경쟁, revoke, cost cap 시험 통과 |

## SEC-02

수용 기준: 교차 tenant 공격 시험(read, create, apply, bundle, compose, aggregate, job, extension, events).
- 시험: `spikes/spike-v6-transport/tests/tenancy_http.rs`(PostgreSQL, 마지막 전체 실행 21 passed), `crates/aip-service/tests/tenancy_cli.rs`, `tenancy_mysql_refusal.rs`, `product/tests/sdk-tenant.test.ts`, `product/tests/python_sdk_tenant_test.py`.
- 명령: `cd spikes/spike-v6-transport && cargo test --test tenancy_http -- --test-threads=1` -> `test result: ok. 21 passed; 0 failed`.
- 미충족/한계: 위 표. GUC를 직접 바꿀 수 있는 DB 역할은 격리를 우회할 수 있으므로 역할 분리가 전제다(`product/DATABASE-ROLES.md`).
- CI: worker-jobs-linux.yml run 51996169385 (SHA d3651f03) success, 단계 "SEC-02 tenant fence, SEC-05 reauthorization, SEC-12 policies and SDK tenant headers on PostgreSQL" success.

## SEC-05

수용 기준: 권한 변경, token revoke, 배포 변경이 읽기와 effect 중에 일어나는 실제 DB 동시성 시험.
- 시험: `spikes/spike-v3-write/tests/principal_lease.rs`(3개 격리 수준), `tenancy_http.rs`의 `a_principal_revoked_while_a_write_waits...`, `a_revocation_that_arrives_during_the_commit_phase...`, `a_worker_extension_write_is_leased_too`, `a_membership_revoked_while_a_write_waits...`, `a_deployment_change_orders_strictly_before_or_after_an_in_flight_request`, `a_read_that_waits_returns_no_rows_to_a_principal_revoked_meanwhile`. lease를 끄면 앞의 시험들이 실패함을 확인(변이 확인).
- 명령: `cd spikes/spike-v3-write && cargo test --test principal_lease` -> `1 passed`.
- 미충족: MySQL worker 쓰기 lease(기존 pre-commit 관측만), actor 자원 삭제는 lease 범위 밖.
- CI: 위와 같은 run 51996169385 success.

## SEC-09

수용 기준: 암호화 필드 CRUD, 검색, 백업, 재키, 권한(실제 DB), 미지원 조합 명시.
- 충족한 부분: 미지원 조합의 명시(`product/OPERATIONS.md` 표, 결정 문서)와 그 거절의 시험 고정(`crates/aip-service/tests/encryption_gate_matrix.rs`: check 통과, init/migrate BAD_FACTS, serve `DEF.ENCRYPTION_RUNTIME_UNAVAILABLE`, rekey 거절, 거절이 DB를 바꾸지 않음). 라이브러리 계층의 CRUD(sealer/opener/delete), 백업·복원(실제 pg_dump/pg_restore, 혼합 키 세대), rekey, 권한을 실제 PostgreSQL로 재실행해 통과(`sec09-encryption-gate-impl-...md`에 명령·수치). 기존 CI는 `#[ignore]`인 백업 시험을 실제로 돌리지 않았는데 전용 단계를 추가해 돌린다.
- **미충족**: 서빙 경로(`aip service`)에서의 암호화 필드 CRUD·동등 검색(blind index)·운영 rekey·권한 시험. 이유: 제품 활성화는 init/migrate의 암호화 컬럼 생성, serve의 KEK/DEK 연결, planner 양쪽의 sealer·opener, journal·감사 비노출, rekey inventory 증명을 한 번에 연결해야 하고, 일부만 열면 일부 경로가 평문인 상태가 생기므로 게이트를 그대로 둔다. 활성화 조건과 blind index·키 회전 설계는 결정 문서에 기록했다. 이번 세션에서는 이 연결을 끝까지 구현하지 못했다.
- CI: run 51996169385 success(단계 "SEC-09 encrypted backup and restore with real pg_dump/pg_restore", gate matrix 포함).

## SEC-10

수용 기준: worker와 로그의 비밀 노출 차단, rotation, provider 장애. 로컬 Vault 호환 컨테이너는 대체로 허용됨.
- 시험: `crates/aip-service/tests/secrets_vault.rs` 3개(실제 Vault 1.18 dev 서버; rotation, 장애·복구·응답 없음·환경 변수 대체 없음, denied/missing/invalid 코드·출력 무유출), `tenancy_http.rs::a_worker_sees_only_the_environment_the_operator_declared`, 단위 5개.
- 명령: `AIP_TEST_VAULT_ADDR=http://127.0.0.1:18201 AIP_TEST_VAULT_TOKEN=<throwaway> cargo test -p aip-service --test secrets_vault -- --ignored --test-threads=1` -> `3 passed`.
- 미충족/한계: 실제 클라우드 KMS 미시험(허용되지 않음). 시작 시 해석만 하며 실행 중 갱신 없음. 부트스트랩 token은 환경 변수 또는 파일.
- CI: run 51996169385 success(Vault service container, 단계 "SEC-10 secret provider (Vault)..." success).

## SEC-12

수용 기준: tenant/route/action, 분산 정책, 다중 인스턴스, 경쟁, revoke, cost cap. DDoS는 프록시 몫.
- 시험: `crates/aip-execution/tests/rate_limit.rs`(8 passed), `spikes/spike-v6-transport` `--lib admission`(11 passed), `tenancy_http.rs`의 정책 시험(2개 인스턴스 공유, 동시 경쟁, revoke, cost cap), `crates/aip-service/tests/rate_policy_config.rs`(2 passed).
- 미충족/한계: MySQL(`RATE_POLICY_UNSUPPORTED`), 고정 창 경계의 최대 2배 순간 허용.
- CI: run 51996169385 success.

## Linux CI 기록

| workflow | run id | SHA | 결론 |
| --- | --- | --- | --- |
| worker-jobs-linux.yml | 51996169385 | d3651f03 | success (SEC-02/05/09/10/12 단계 모두 success, Vault service와 pg_dump 백업 단계 포함) |
| worker-jobs-linux.yml | 52002290774 | 5458c5a5 | success (다른 에이전트가 dispatch, 내 코드 포함) |
| sdk-semantic-e2e.yml | 51997788020 | 2d3d326a | success |
| sdk-semantic-e2e.yml | 52002415089 | d14d52a6 | success |
| database-contracts.yml | 51995927790 | 91fd841d | success |
| verify.yml | 51995924673, 51995930619(sdk) | 91fd841d | failure: `secrets_vault.rs` 미사용 import(clippy `-D warnings`). 2d3d326a에서 수정 |
| verify.yml | 51997785026 | 2d3d326a | failure: (1) `service_boundaries` FIFO 시험: 내 SEC-10 `secrets::prepare`가 FIFO config를 블로킹으로 열어 멈춤. 같은 수정이 d14d52a6에 이미 들어와 있음(다른 에이전트가 같은 원인으로 고침). (2) `metrics.rs`의 "secret" 단어 검사: 다른 에이전트의 HTTP-12 help 문구 때문이며 34b0861b에서 고쳐짐. (3) `absence_serializable_http`: 아래 |
| verify.yml | 52002411904 | d14d52a6 | failure: 남은 실패는 `rust engine tests: spike-v6-transport`의 `absence_serializable_http::simultaneous_requests_for_one_room_over_http_confirm_exactly_one`(한 쌍이 서버 재시도로 해소되지 못하고 CONFLICT 1건 반환) 하나. 그 외 "isolation::tests::runtime_probe_timeout_keeps_leader..." FAILED는 mutation control 단계의 의도된 실패 |

`absence_serializable_http` 실패의 판단: 이 시험의 토큰은 `keys.issue(1, 120)`으로 principal grant가 없어 SEC-05 lease가 바인딩되지 않는다(`lease::bind`는 principal grant 세션에서만 호출). 즉 lease 쿼리는 이 경로에 실행되지 않는다. 로컬에서 같은 시험은 3회 통과, CPU 부하(3개 busy loop)에서 25회 중 0회 실패. CI에서는 같은 시험이 34b0861b의 verify(52000256967)에서는 통과, 2d3d326a와 d14d52a6에서는 실패해 2 vCPU 러너의 타이밍 의존 flake로 보이나, **이 SHA들에서의 재현이나 내 변경의 무관함을 격리 실험으로 증명하지는 못했다**(검증 못함). 의심되는 변경(요청 경로 `lease::scope` + `tenancy::with_request_cell` + `Box::pin` 래핑과 새 admission 단계)은 이 시험의 재시도 횟수에 영향을 주지 않는다고 판단하지만 확인하지 못한 상태로 남긴다.
