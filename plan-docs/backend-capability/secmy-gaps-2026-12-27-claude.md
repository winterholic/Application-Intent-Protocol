# SEC-02/05/10/12 MySQL·tenant 바인딩·슬라이딩 창·hot reload 마감 점검 (secmy)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

작성: 2026-12-27. secgap(`secgap-gaps-2026-12-27-claude.md`)이 남긴 미충족을 창시자 승인(2026-12-26)에 따라 구현한 결과다. 공유 원장(framework-completeness-checklist, remaining-acceptance-register, backend-capability/README, STATUS)은 수정하지 않았다. 상태 판정은 원장 소유자가 이 파일을 근거로 한다.
설계 문서: `plan-docs/decisions/SEC-02-mysql-tenancy-2026-12-26-claude.md`(MySQL fence와 tenant 바인딩 durable 저장소), `SEC-05-mysql-lease-and-actor-row-2026-12-26-claude.md`, `SEC-10-hot-reload-2026-12-26-claude.md`, `SEC-12-sliding-window-mysql-2026-12-26-claude.md`.

## 커밋(main)

| 항목 | SHA |
| --- | --- |
| SEC-12 PostgreSQL 슬라이딩 창 | 47916930 |
| SEC-12 MySQL 한도와 rate_policies | 9080d82a |
| SEC-10 Vault hot reload | 09944005 (빌드 수리 88a03f7a) |
| SEC-05 MySQL lease와 actor 자원 행 lease | 0592175d |
| SEC-02 MySQL tenant fence | 2473cb75 (기본 rate_limit 수용 시험 조정 366bbde8) |
| SEC-02 tenant 바인딩 job·file·event·message | ee72ad44 |
| MySQL tenant 시험 확장(rate policy, job·file·event 종단) | 8451506b |
| 시험·서식 후속(타이밍 의존 제거, clippy, rustfmt) | d1edcb0f, c5589f5f, 2c7fb9fe, a8fe7e51, 2f94bcb9 |

## 요약표

| 항목 | 판정 | 요지 |
| --- | --- | --- |
| SEC-02 MySQL | 충족 | 어댑터가 모든 문장에서 거치는 engine view에 tenant·membership 조건과 `WITH CASCADED CHECK OPTION`을 넣고 PostgreSQL과 같은 공격 행렬을 실제 MySQL 8.4에서 통과 |
| SEC-02 tenant 바인딩 durable | 부분 충족 | job(실행 포함)·managed file·event read/head·message를 PostgreSQL·MySQL에서 tenant별로 묶음. `/objects`, `/rag`, realtime, privacy, trigger, 파일 mount는 계속 `WIRE.TENANT_UNSUPPORTED` |
| SEC-05 MySQL | 충족 | direct /apply와 worker 쓰기 모두 commit 전 principal 행 lease, actor 자원 행 삭제 순서 시험(PostgreSQL·MySQL) |
| SEC-12 | 충족 | PostgreSQL·MySQL 모두 슬라이딩 창(보수적 11 부분 창), 다중 scope 원자 all-or-none, 다중 인스턴스 시험. GCRA는 택하지 않음(결정 문서) |
| SEC-10 hot reload | 충족(로컬 Vault로 대체) | 재시작 없이 회전 반영, 한계 있는 갱신, 실패 시 마지막 정상 값 유지 후 grace 뒤 fail closed. 실제 클라우드 KMS는 시험 못 함(허용되지 않음) |

## SEC-02 MySQL

수용 기준: PG와 같은 교차 tenant 공격 행렬(read, create, apply, bundle, compose, aggregate, job, events)을 MySQL에서.
- 설계: MySQL은 RLS가 없다. `aip service tenancy enable`(migration 계정)이 scoped resource의 view를 `WHERE owner = 활성 tenant AND 활성 membership [AND scoped 참조는 같은 tenant] WITH CASCADED CHECK OPTION`으로 교체한다. tenant·actor는 어댑터가 연결을 내줄 때(단순 연결과 fenced transaction 모두) 세션 변수로 싣고 stored function이 view에 전달한다. 변수가 없으면 행이 없다. 시작 때 seal(view 정의 해시)과 함수 동작 probe로 설치를 검증하고 EXECUTE·SHOW VIEW가 없으면 부족한 권한을 알려 주며 시작을 거부한다. 멱등 receipt 키는 tenant를 포함하고 `WITH CHECK OPTION` 실패(1369)는 `WIRE.TENANT_FORBIDDEN`이다.
- 시험(`crates/aip-service/tests/mysql_tenancy_http.rs`, 실제 MySQL 8.4): `reads_and_aggregates_see_only_the_active_tenant_and_every_refusal_looks_the_same`, `writes_cannot_place_move_or_reference_rows_across_tenants`(create 이중 tenant, 번들 롤백, compose, 교차 참조, 재생 분리), `hand_written_statements_on_the_runtime_account_stay_inside_the_active_tenant`(planner 없이 직접 SQL), `a_server_start_refuses_a_fence_that_is_missing_changed_or_unreadable`(view 교체, 함수 변조, EXECUTE 회수, disable), `a_tenant_header_sent_to_a_server_without_tenancy_is_refused_not_ignored`, `a_tenant_rate_policy_is_shared_by_its_members_and_not_by_other_tenants`, `jobs_files_and_events_belong_to_the_tenant_they_were_made_under`.
- 명령: `cargo test -p aip-service --features mysql --test mysql_tenancy_http -- --ignored --test-threads=1` -> `test result: ok. 7 passed; 0 failed`(마지막 실행은 jobs 시험 추가 직후 6+1). 변이 확인: `WITH CASCADED CHECK OPTION` 제거 시 4 failed, 활성 membership 조건 제거 시 `hand_written_statements...` failed, 복원 뒤 통과.
- 한계: 런타임 계정으로 임의 SQL을 실행하는 공격자는 INVOKER view 아래의 업무 테이블을 직접 읽을 수 있다(PG의 GUC와 같은 전제). 일반 SELECT는 snapshot이라 membership 폐기가 읽기에서는 다음 요청부터 보인다(잠금 읽기·쓰기는 다음 문장). 자기 참조 scoped 열은 view 하위 조회가 1093이라 계획 단계 존재 검사가 대신한다. UUID tenant id는 CHAR 열의 정확 일치(이진)로 비교하며 이 경로의 MySQL 시험은 BIGINT만 실행했다(확인 필요).
- 환경 대체: 없음(MySQL 8.4 Docker 컨테이너 `aip-claude-secmy-mysql`).

## SEC-02 tenant 바인딩 job·file·object·message·event

수용 기준: durable 저장소가 tenant에 묶이고 `WIRE.TENANT_UNSUPPORTED`를 구현된 곳에서 제거.
- 설계: 모든 저장소가 principal의 owner 문자열로 행을 구분하므로 활성 tenant가 있으면 owner에 tenant와 actor를 붙인다(`tenant_ctx::bind_owner`). 한 tenant의 id는 다른 tenant나 tenant 없는 요청에서 미지 id와 같이 `WIRE.NOT_FOUND`다. 배경 실행은 lease owner에서 tenant와 actor를 복원해(`run_as_owner`) 요청과 같은 fence 안에서 실행된다.
- 시험(PostgreSQL): `spikes/spike-v6-transport/tests/tenancy_http.rs::jobs_files_and_events_belong_to_the_tenant_they_were_made_under`(같은 key가 tenant마다 별개 run, run이 자기 tenant 노트 2건만 읽음, 타 tenant·tenant 없음의 status/result/cancel/file/event가 미지 id와 같은 답, 멤버십 폐기 뒤 거절), `routes_that_would_run_outside_the_fence_are_refused_before_any_effect`(남은 경로는 계속 거절).
- 시험(MySQL): `mysql_tenancy_http.rs::jobs_files_and_events_belong_to_the_tenant_they_were_made_under`(Node worker가 실제 실행), `mysql_jobs::tests::the_owner_of_a_principal_is_per_tenant_and_a_background_run_recovers_it`, `spike_v3_write::tenant_ctx::owner_tests`. 변이 확인: 두 DB 모두 `run_as_owner`를 빼면 run이 FAILED가 되어 시험이 실패.
- 명령: `cd spikes/spike-v6-transport && cargo test --test tenancy_http` -> `test result: ok. 22 passed`.
- 미충족: `/objects/*`(object ledger가 64자 hex owner prefix를 요구), `/rag*`, realtime(`/events/subscribe`, `/events/socket`, socket.io), `/operation/stream`, `/privacy/*`, 파일 mount, 시작 시 `privacy`·trigger(스케줄·webhook·outbox)·Mongo·Redis는 `WIRE.TENANT_UNSUPPORTED` 또는 시작 거부로 남음. `/messages/*`는 같은 owner 문자열 경로를 쓰지만 교차 tenant 메시지 전용 시험은 실행하지 않았다(미실행). tenancy를 켜기 전에 만든 행은 plain owner라 tenant 없는 요청에서만 보인다.

## SEC-05 MySQL lease

수용 기준: MySQL commit 전 principal 재확인(worker 쓰기 포함), actor 자원 삭제 사례.
- 설계: `Session::principal_lease()`가 `aip_principals` 행과 actor view 행을 `FOR SHARE`로 잡아 commit까지 유지. direct /apply는 receipt 삽입 전, worker 쓰기는 `run_checks` 뒤 receipt 전에 호출. PostgreSQL은 `lease::actor_resource`로 actor 자원 행도 lease.
- 시험: `crates/aip-service/tests/mysql_lease_http.rs`(3: 대기 중 revoke 3종, actor 자원 삭제, commit 단계 revoke 순서), `mysql_write_http.rs::a_worker_write_commits_only_while_the_principal_that_started_it_is_valid`, `spikes/spike-v3-write/tests/principal_lease.rs::the_actor_resource_row_is_leased_with_the_principal_and_its_deletion_is_ordered_against_the_write`. 변이 확인: lease 호출 제거 시 `0 passed; 3 failed`, worker 경로 호출 제거 시 해당 시험 실패, actor 행 잠금 제거 시 신규 시험 실패.
- 명령: `cargo test -p aip-service --features mysql --test mysql_lease_http -- --ignored --test-threads=1` -> `3 passed`; `--test mysql_write_http` -> `20 passed; 0 failed`.

## SEC-12 슬라이딩 창과 MySQL

수용 기준: 고정 창 경계 2배 약점 제거(슬라이딩 또는 GCRA), 두 DB, 다중 scope 원자 all-or-none, 다중 인스턴스 시험.
- 설계: 11개 부분 창의 보수적 슬라이딩 카운터(순수 `SlidingWindow::admit`, `RateStore` trait). PostgreSQL `<schema>_infra.aip_rate_limits`, MySQL meta schema `aip_rate_limits`(`adopt-external --apply`). 카운터를 읽지 못하면 닫힘. GCRA는 다중 scope 원자 결정을 한 문장으로 표현하기 어려워 택하지 않음.
- 시험: `crates/aip-execution/tests/rate_limit.rs`(10, `a_second_burst_inside_one_window_is_refused_whatever_the_clock_boundary`는 scope별 나이로 판정해 느린 러너에서도 안정), `aip-migrate/tests/mysql_rate.rs`(4), `aip-service/tests/mysql_rate_http.rs`(3: 동시 요청이 한도에 정확히 맞음, 정책 원자성, retry-after), `rate_policy_config.rs`, PostgreSQL 다중 인스턴스 `tenancy_http.rs`(tenant·global·action 정책 시험).
- 명령: `cargo test -p aip-execution --test rate_limit` -> `10 passed`; `cargo test -p aip-service --features mysql --test mysql_rate_http -- --ignored --test-threads=1` -> `3 passed`.
- 부수 수정: 이전 배포의 MySQL job·SEC-05 lease 도입 뒤 principal 행이 필요해진 `mysql_rate_http` 시험 준비, 기본 `rate_limit`이 MySQL에서 거절되던 `mysql_adoption_flow` 기대를 수용으로 조정(이 변경이 의도한 동작).

## SEC-10 hot reload

수용 기준: Vault 비밀을 재시작 없이 반영, 한계 있는 갱신, 조회 실패 시 마지막 정상 값을 한계 있는 grace 동안 유지 후 fail closed, 문서화.
- 설계: opt-in `secrets.refresh {interval_seconds 1..3600, max_stale_seconds interval..86400}`, `serve`에서만 refresher 시작, 모든 이름을 가져왔을 때만 원자 교체, 실패 시 마지막 성공 뒤 `max_stale`까지 유지하고 그 뒤 값 없음(환경 변수로 대체하지 않음). 사용 시점 읽기: integration secret_header/secret_query/oauth client_secret, metrics token, PostgreSQL 새 연결 URL. 재시작이 필요한 항목은 `product/OPERATIONS.md`와 결정 문서에 목록.
- 시험: `crates/aip-service/tests/secrets_vault.rs::a_serving_process_picks_up_a_rotated_secret_without_a_restart_and_fails_closed_after_the_grace`(실제 Vault 컨테이너, 실제 serve), `aip-execution/tests/integrations.rs`(`rotated` 2), `secrets` 단위 10, 풀 단위 시험.
- 명령: `cargo test -p aip-service --test secrets_vault -- --ignored --test-threads=1`(`AIP_TEST_VAULT_ADDR`, `AIP_TEST_VAULT_TOKEN`) -> `test result: ok. 1 passed`(신규), 기존 3 통과.

## CI(Linux)

| run | 워크플로 | SHA | 결과 |
| --- | --- | --- | --- |
| 52011700652 | Database contracts | 0592175d | failure: `mysql_adoption_flow`가 기본 rate_limit 거절을 기대(SEC-12 MySQL 의도 변경, 366bbde8로 조정) |
| 52011697767 | Linux worker jobs | 0592175d | failure: `rate_limit` 타이밍 의존 시험(d1edcb0f로 수정), historical application evidence (retired; not current proof) 시험 2건(아래) |
| 52014651136 | Database contracts | ee72ad44 | success(`mysql-and-mariadb-fences`, `postgres-runtime-role`; MySQL tenancy 이전 단계 포함) |
| 52014648422 | Linux worker jobs | ee72ad44 | worker-jobs failure는 historical application evidence (retired; not current proof) 2건만. SEC-02 tenant fence·SEC-05·SEC-12, SEC-10 Vault, SEC-09 단계 success. mysql-managed-workers success |
| 52015856353 | Verify | 2c7fb9fe | failure: Rust 서식(`tenancy_http.rs` 서식은 a8fe7e51, `job_convert_module.rs`는 2f94bcb9로 정리) |
| 52016944713 | Linux worker jobs | 2f94bcb9 | **success**(worker-jobs, mysql-managed-workers 모두. historical application evidence (retired; not current proof) 단계 포함 통과) |
| 52016933322 | Database contracts | 2f94bcb9 | failure: Node worker가 없는 job에서 `mysql_tenancy_http`의 job 시험이 FAILED(5f50ca68에서 시험을 Node가 있는 worker-jobs-linux 단계로 옮김) |
| 52017859150 | Database contracts | 5f50ca68 | **success**(`mysql-and-mariadb-fences`, `postgres-runtime-role`) |
| 52017856331 | Linux worker jobs | 5f50ca68 | worker-jobs **success**(신규 단계 "MySQL tenant-bound durable jobs, files and events with a real Node worker" success). mysql-managed-workers는 무관한 Docker 네트워킹 오류(`failed to set up container networking`, Redis 컨테이너, exit 125)로 한 번 failure, 실패한 job만 재실행해 **success**. 전체 conclusion **success** |
| 52016930329 | Verify | 2f94bcb9 | head-fast success, core failure: [historical source retired](다른 작업자의 b6bd22c7 가드)가 `mysql_compat_coexistence.rs`, `mysql_exec_contracts.rs`, `mysql_extension_abi.rs`, `mysql_ops09_resilience.rs`의 `enable_writes` 누락을 지적. 내 변경 파일이 아님 |

- 내 변경과 무관한 실패: historical application evidence (retired; not current proof) `test_runtime_init_refuses_encrypted_facts_with_bad_facts_error`, `test_runtime_serve_refuses_encrypted_facts_with_unavailable_error`는 다른 작업자의 SEC-09(암호화 `ENCRYPTION_CONFIG_REQUIRED`) 변경 이후의 기대 차이이며 main에서 이미 실패 중이다(내 SHA 이전 run 52011697767에서도 동일).
- 이전 secgap의 알려진 불안정 시험 `absence_serializable_http`는 verify.yml에서 그대로다.

## 미충족 정리

1. tenant 바인딩: `/objects`, `/rag`, realtime, privacy, trigger, 파일 mount(위 표). 메시지의 교차 tenant 전용 시험은 미실행.
2. MySQL tenancy: UUID tenant 시험 미실행, 일반 SELECT의 revocation은 다음 요청부터.
3. SEC-10: Vault 이외 실제 클라우드 KMS 시험은 허용되지 않아 못 함. 일부 비밀(webhook 서명, trigger, RAG/model 키, broker, MySQL URL 등)은 재시작이 필요.
