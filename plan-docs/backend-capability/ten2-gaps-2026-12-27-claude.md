# ten2: SEC-02 tenant 격리의 나머지 경로 증거 (2026-12-27)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

범위: `secmy-gaps-2026-12-27-claude.md`의 "미충족 정리" 1, 2번(tenant 바인딩 미완 경로, MySQL UUID tenant, 메시지 교차 tenant 시험). 설계: `plan-docs/decisions/SEC-02-tenant-surfaces-2026-12-27-claude.md`. 원장(checklist, register, README, STATUS)은 수정하지 않았다.

구현 SHA: `35826a04`(구현과 첫 시험), `f2b53a0b`(공격 행렬, MySQL 시험, UUID fence 수정, CI 단계), `cadc2a92`(RAG 처리 중 폐기 시험), `df1a56f9`(문서). 환경: PostgreSQL 17 로컬 클러스터(포트 55662, 55652는 다른 작업자가 사용 중), MySQL 8.4.11 컨테이너(호스트 포트 55672), Node, macOS 로컬과 Linux CI.

## 항목별 결과

### 1. `/objects/*`, `/rag*`, 실시간, `/operation/stream`, `/privacy/*`, 파일 mount, trigger의 tenant 바인딩 (PostgreSQL)

수용 기준: 각 경로가 `WIRE.TENANT_UNSUPPORTED` 대신 활성 tenant에 묶이고, 다른 tenant·tenant 없음·타인에게 읽기/쓰기/목록/구독이 닿지 않으며, 진행 중 membership 폐기에서 끝난다. 결과: 충족(PostgreSQL).

| 경로 | 시험(`spikes/spike-v6-transport/tests/tenancy_surfaces_http.rs`) |
| --- | --- |
| 모든 경로의 tenant 지정 방식 | `tenancy_http::every_route_names_its_tenant_the_same_way_and_none_answers_unsupported` |
| `/messages/*` 교차 tenant 공격 | `messages_published_in_one_tenant_are_invisible_to_every_other_tenant_and_to_no_tenant` |
| event 구독(SSE) | `an_event_subscription_follows_only_the_active_tenant_and_ends_when_the_member_leaves` |
| data 구독 | `a_data_subscription_shows_only_the_active_tenants_rows_and_ends_when_the_member_leaves` |
| WebSocket(헤더, 인증 프레임) | `websocket_subscriptions_bind_a_tenant_in_the_header_or_the_auth_frame_and_stop_on_revocation` |
| socket.io CONNECT | `a_socketio_connect_binds_its_tenant_in_the_auth_packet_and_refuses_a_stranger` |
| `/operation/stream` | `an_operation_stream_runs_for_a_member_and_ends_with_the_refusal_when_the_member_leaves` |
| `/objects/*` | `durable_objects_belong_to_the_tenant_that_stored_them` |
| `/rag/*` | `rag_corpora_are_per_tenant_for_index_search_and_delete`, `a_rag_call_whose_member_leaves_while_it_runs_delivers_no_result` |
| 파일 mount | `a_managed_file_mount_serves_a_file_only_to_the_tenant_that_stored_it` |
| `/privacy/export` | `a_privacy_export_collects_the_accounts_rows_per_active_tenant_and_never_a_tenant_it_left` |
| `/privacy/erase` | `a_privacy_erase_reaches_every_tenant_of_the_account_and_says_so_when_it_cannot` |
| schedule | `a_schedule_runs_inside_its_tenant_and_only_while_the_service_principal_is_a_member` |
| webhook | `a_signed_webhook_runs_as_its_tenants_member_and_stops_when_the_membership_is_revoked` |
| outbox handler | `outbox_rows_are_routed_to_the_handler_of_the_tenant_that_wrote_them` |
| message handler | `a_message_handler_consumes_only_its_tenants_messages_and_waits_out_a_revoked_membership` |
| 시작 검증 | `a_trigger_must_name_a_tenant_that_exists_in_the_deployments_own_terms` |

단위: `crates/aip-service/src/triggers.rs::every_trigger_kind_carries_the_tenant_it_acts_for_into_its_service_principal`.

명령(PostgreSQL, 로컬): `cargo test --test tenancy_surfaces_http` -> `test result: ok. 17 passed; 0 failed`(Linux CI의 같은 단계도 `17 passed`, 아래 run).
회귀(로컬): `cargo test --test tenancy_http --test privacy_http --test triggers --test message_handlers --test outbox --test trigger_guard`와 `--lib`(220), realtime, browser_websocket, data_subscription, operation_stream, object_transport, file_mount, rag_transport, socketio_transport, event_resume, wire_codes 모두 `test result: ok`.

### 2. MySQL: 메시지 교차 tenant 시험, trigger, 어댑터 거절

수용 기준: MySQL이 제공하는 경로(메시지, trigger)는 tenant에 묶이고, 제공하지 않는 경로는 기존 어댑터 거절을 유지. 결과: 충족.

`crates/aip-service/tests/mysql_tenancy_http.rs`(MySQL 8.4, 총 10개 통과):
- `messages_published_in_one_tenant_are_invisible_to_every_other_tenant_and_to_no_tenant`: 같은 key가 tenant마다 별개 메시지, 다른 tenant·tenant 없음의 claim 없음, 타 tenant lease의 ack·nack 무효, 타인과 폐기된 member의 `WIRE.TENANT_FORBIDDEN`.
- `triggers_run_in_their_tenant_and_fail_closed_without_the_membership`: schedule, outbox, message handler가 tenant별로 자기 행·메시지만 처리하고 job owner에 tenant가 붙으며, 폐기 뒤 해당 tenant의 메시지는 배달되지 않는다.
- `surfaces_a_mysql_deployment_does_not_have_keep_their_adapter_refusal_under_tenancy`: `/objects/sign`, `/rag/*`, `/privacy/*`, `/verify/start`, `/operation/stream`, `/events/subscribe`가 `WIRE.TENANT_UNSUPPORTED`가 아니며 tenant 유무와 무관하게 같은 어댑터 거절.

명령: `AIP_TEST_MYSQL_URL=mysql://...@127.0.0.1:55672/... cargo test -p aip-service --features mysql --test mysql_tenancy_http --test mysql_tenancy_uuid_http -- --include-ignored --test-threads=1` -> `test result: ok. 10 passed`, `test result: ok. 3 passed`.

### 3. MySQL UUID tenant id

수용 기준: UUID tenant에서 읽기·쓰기·참조·폐기 공격 행렬. 결과: 충족. 시험은 결함을 찾아냈다.

`crates/aip-service/tests/mysql_tenancy_uuid_http.rs`(3개): `reads_see_only_the_active_uuid_tenant_and_every_refusal_looks_the_same`, `writes_cannot_place_or_move_rows_across_uuid_tenants`, `scoped_references_stay_inside_their_uuid_tenant`. 형식이 틀린 헤더(대문자, 길이, 수 id, SQL 조각)는 `WIRE.BAD_REQUEST`다.

발견한 결함: fence view의 membership `EXISTS` 하위 조회가 MySQL 8.4.11에서 UUID tenant 중 첫 tenant가 아닌 쪽에 대해 멤버가 있어도 빈 결과를 돌려줬다(리터럴·세션 변수 비교, `semijoin=off`, 정수 tenant에서는 정상). 조사 쿼리 예: tenant `...0002`/actor `2`의 view 조회가 0행, 같은 조건의 `IN`·스칼라 count는 정상. 수정(`crates/aip-migrate/src/mysql_external.rs`): UUID tenant의 membership 검사를 행 생성자 `IN`으로 변경. 수정 전 같은 시험은 `left: [] right: ["...0021", "...0022"]`로 실패했고 수정 뒤 통과한다(변이 확인 겸함).

### 4. 변이 확인

각 변이는 소스를 한 곳 바꾸고 해당 시험 파일을 실행한 뒤 `git checkout`으로 복구했다(작업 트리 깨끗).

| 변이 | 위치 | 실패한 시험 |
| --- | --- | --- |
| `validate_principal`의 `recheck_tenant` 제거 | `durable.rs` | 처음에는 통과(시험 공백). `a_rag_call_whose_member_leaves_while_it_runs_delivers_no_result` 추가 뒤 이 시험이 실패 |
| `poll_events`의 `recheck_tenant` 제거 | `realtime.rs` | `a_data_subscription_...`, `an_event_subscription_...`, `websocket_subscriptions_...` |
| stream `still_authorized`의 `recheck_tenant` 제거 | `stream_transport.rs` | `an_operation_stream_runs_for_a_member_...` |
| `in_trigger_tenant`의 membership 확인 제거 | `durable.rs` | `a_message_handler_...`, `a_schedule_runs_...`, `a_signed_webhook_runs_...` |
| `outbox_visibility` 무력화 | `durable.rs` | `outbox_rows_are_routed_to_the_handler_of_the_tenant_that_wrote_them` |
| erase target의 `is_member` 확인 제거 | `privacy.rs` | `a_privacy_erase_reaches_every_tenant_of_the_account_and_says_so_when_it_cannot` |
| trigger가 tenant 칸 없이 실행 | `durable.rs` | 위 trigger 시험 4개(message, schedule, webhook, outbox) |
| MySQL `in_trigger_tenant`가 비멤버를 허용 | `mysql_jobs.rs` | `triggers_run_in_their_tenant_and_fail_closed_without_the_membership`(`a message of the tenant the handler's principal left was not delivered to a job`, `left: 0`) |
| MySQL `outbox_visibility` 무력화 | `mysql_jobs.rs` | 같은 시험(`no 1 event(s) for actor 3 in tenant 2`) |
| MySQL UUID membership를 `EXISTS`로 되돌림 | `mysql_external.rs` | `reads_see_only_the_active_uuid_tenant_...`, `writes_cannot_place_or_move_rows_across_uuid_tenants`(수정 전 실행 기록) |

## CI(Linux)

SHA `df1a56f9`(main)에서 수동 실행.

| run | 워크플로 | 결과 |
| --- | --- | --- |
| 52029886354 | Database contracts | success(`mysql_tenancy_uuid_http` 3개, 갱신된 `mysql_tenancy_http` 포함) |
| 52029883788 | Linux worker jobs | success(`worker-jobs`: `tenancy_surfaces_http` `17 passed`; `mysql-managed-workers`: 메시지·trigger 시험 `ok`) |
| 52029889067 | Verify | failure: `head-fast` success, `core`의 한 단계 "Verify real HTTP to Node and Python workers to MySQL"만 실패([historical source retired]의 `member_profile_returns_after_expired_save`, [historical source retired]). 같은 단언이 이 작업 이전 SHA `f16f6bf2`의 run 51990070391에서도 실패했다(`independent member journeys failed: member reissue browser journey failed`). 내 변경과 무관한 기존 실패이며 수정하지 않았다 |

## 미충족 / 한계

- MySQL에는 객체, RAG, privacy, 파일 mount, 실시간, `/operation/stream` 어댑터가 없다. 어댑터 거절을 유지하고 시험으로 고정했다(구현한 것이 아님).
- socket.io의 watch 프레임은 PostgreSQL 배포에서 `WIRE.ADAPTER_UNSUPPORTED`라 PostgreSQL에서는 CONNECT의 tenant 결속과 타인 거절만 시험했다. 관계형 배포의 watch 프레임 tenant 시험은 하지 않았다.
- MySQL UUID tenant의 기존 배포가 `aip service tenancy enable` 재실행 없이 새 view 정의를 받는지는 확인 필요(시험은 view를 새로 만드는 경로).
- 정수 tenant의 MySQL `EXISTS` 형태는 그대로다. 같은 optimizer 문제가 다른 데이터 분포에서 정수 tenant에도 나타나는지는 확인하지 못했다(시험한 분포에서는 정상, 확인 필요).
