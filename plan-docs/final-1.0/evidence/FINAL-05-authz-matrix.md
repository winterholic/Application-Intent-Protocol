# FINAL-05 모든 실행 경로의 권한 불변 조건

Track C, 2026-12-27. 새 시험 커밋 `a623df6a`, `47039243`, `31a81c12`, `be42f894`, `e470ec63`(모두 main에 push됨).

## 결론

실행 경로 열 개와 시나리오 네 개를 교차한 표에서 **재현된 우회는 없었다.** 제품 코드는 고치지 않았다. 기존 시험이 다루지 않던 칸에 회귀 시험을 추가했고, 시험이 없던 구현 경로(Socket.IO 프레임, 진행 중인 객체 다운로드)는 시험을 만들어 현재 구현이 불변 조건을 지키는 것을 확인했다. `product/SUPPORT.md`와 구현이 어긋난 곳이 네 군데 있다(아래 "SUPPORT.md 차이"). SUPPORT.md는 고치지 않았다.

시나리오 약칭: **P** 권한(데이터 정책) 변경, **D** 사용자 비활성(principal revoke, 계정 SUSPENDED), **M** membership 폐기, **T** tenant 교차.

## 방법

1. 경로마다 "요청이 들어온 뒤, 결과를 돌려주거나 부수 효과를 남기기 전에 권한을 다시 묻는 지점"을 구현에서 찾았다. 요청 시작 때만 묻는 경로는 오래 걸리는 작업을 진행 중에 바꿔서 확인했다.
2. 이미 시험이 있는 칸은 시험을 읽고 이번 세션에서 다시 실행했다.
3. 시험이 없는 칸은 합성 데이터와 격리된 DB(로컬 PostgreSQL 17, 포트 55730)로 회귀 시험을 만들었다. 각 시험에는 권한이 살아 있을 때 같은 동작이 성공하는 대조군이 있다(대조군 없이 거절만 확인하면 오류와 구분되지 않는다).

## 경로 x 시나리오 표

칸의 표기는 시험 이름이고, 새로 만든 시험은 **굵게** 적었다. "-"는 그 시나리오가 그 경로에 의미가 없다는 뜻이다.

| 경로 | P 권한 변경 | D 사용자 비활성 | M membership 폐기 | T tenant 교차 |
|---|---|---|---|---|
| 선언형 read, 관계 읽기, 한 건 조회 | **`final-authz-declarative`**: 정지된 member의 다음 요청부터 빈 결과 | **`final-authz-lifecycle`** 경로 훑기: 폐기·가짜·없는 토큰이 모든 인증 경로에서 `UNAUTHENTICATED`(익명이 허용되는 데이터 경로는 빈 결과) | `tenancy_http::revocation_is_seen_by_the_very_next_statement_of_an_open_transaction`, `a_read_that_waits_returns_no_rows_to_a_principal_revoked_meanwhile` | `tenancy_http::reads_see_only_the_active_tenant_even_for_a_member_of_both` |
| 선언형 write(create, apply, atomic, upsert, compose) | **`final-authz-declarative`**: create, apply, upsert(삽입과 갱신), atomic, compose 모두 `FORBIDDEN`/`MISSING_TARGET`, 저장된 것 없음, 복권 뒤 같은 key 재전송은 새로 평가됨 | `tenancy_http::a_principal_revoked_while_a_write_waits_is_refused_with_nothing_stored`, v3 `principal_lease`(SEC-05 COMMIT 시 FOR SHARE 재확인) | `tenancy_http::a_membership_revoked_while_a_write_waits_does_not_let_it_commit`, `a_revocation_that_arrives_during_the_commit_phase_waits_and_orders_after_the_write` | `tenancy_http::writes_cannot_place_move_or_reference_rows_across_tenants`, `upsert_public::public_upsert_is_atomic_authorized_and_tenant_safe` |
| aggregate, window, report | **`final-authz-declarative`**: aggregate는 `ACCESS_DENIED`, window와 report는 빈 결과, 다른 member의 행이 합계에 섞이지 않음 | 위와 같음 | - | `tenancy_http::aggregates_count_only_the_active_tenant_and_do_not_move_when_the_other_tenant_changes` |
| Node/Python 확장(동기 read·write 확장, `/operation`) | **`final-authz-lifecycle`**: 쓰기 확장이 도는 중에 member가 정지되면 확장의 다음 데이터 호출이 `WIRE.EXTENSION_ERROR`로 끝나고 아무것도 commit되지 않음(대조군: 정상 member는 commit). 선언 범위는 `exec03_extension_access` | **`final-authz-lifecycle`**: 진행 중인 `/operation`과 쓰기 확장이 폐기되면 `UNAUTHENTICATED`, 아무것도 commit되지 않음. `write_extensions_http`(internal 확장은 HTTP로 부를 수 없음, payload 플래그가 신뢰를 주지 않음) | `tenancy_http::a_worker_extension_write_is_leased_too`, `a_worker_extension_reads_and_writes_only_inside_the_active_tenant` | 위 두 시험 |
| durable job, workflow, signal, 이벤트 발행 | **`final-authz-lifecycle`**: 정지된 member의 job은 claim에서(대기 중) 그리고 실행 중 다음 호출에서 `ACCESS_DENIED` | **`final-authz-lifecycle`**: 실행 중 폐기되면 data apply, http, event, file, message, read 여섯 호출 모두 `UNAUTHENTICATED`, 제공자 호출 0, 표시된 행 0(대조군: 폐기 전에는 모두 성공). 대기 중인 workflow도 다른 사람이 signal해도 요청자 권한으로 움직이지 않음. **account-state SUSPENDED**도 같은 결과(운영자 CLI) | `tenancy_surfaces_http::a_message_handler_consumes_only_its_tenants_messages_and_waits_out_a_revoked_membership`, `a_schedule_runs_inside_its_tenant_and_only_while_the_service_principal_is_a_member` | `tenancy_http::jobs_files_and_events_belong_to_the_tenant_they_were_made_under`, `tenancy_surfaces_http::outbox_rows_are_routed_to_the_handler_of_the_tenant_that_wrote_them` |
| 이벤트 구독(SSE, WebSocket, Socket.IO) | 이벤트와 파일 ACL은 owner와 revocation generation을 따르므로 역할 변경만으로는 접근이 사라지지 않는다(문서화된 한계, 아래) | **`final-authz-lifecycle`**: 폐기되면 SSE와 read-결과 구독이 `UNAUTHENTICATED` 오류로 끝나고 다른 사용자의 구독은 계속됨. `realtime`, `browser_websocket`(WebSocket), `event_resume`(두 SDK가 폐기에서 멈추고 재연결로 되살아나지 않음). **`socketio_transport::a_frame_sent_after_the_principal_was_revoked_is_refused_and_ends_the_connection`**: CONNECT 뒤에 폐기하면 다음 프레임이 `UNAUTHENTICATED`로 거절되고 연결이 닫힘(대조군: 폐기 전 프레임은 핸들러까지 감) | `tenancy_surfaces_http::an_event_subscription_follows_only_the_active_tenant_and_ends_when_the_member_leaves`, `websocket_subscriptions_bind_a_tenant_in_the_header_or_the_auth_frame_and_stop_on_revocation`, `a_data_subscription_shows_only_the_active_tenants_rows_and_ends_when_the_member_leaves`, `a_socketio_connect_binds_its_tenant_in_the_auth_packet_and_refuses_a_stranger` | 위와 같음 |
| 파일, 객체 | `file_mount`(mount가 폐기를 재확인) | **`final-authz-lifecycle`**: 폐기 뒤 `files.get`이 `UNAUTHENTICATED`, 재바인드해도 옛 토큰은 `min_iat` 때문에 되살아나지 않음. **`final_object_revoke::a_download_in_flight_stops_when_its_principal_is_revoked`**: 64MiB 다운로드 중 폐기하면 본문이 잘리고 종료 chunk가 없음(대조군은 전체 수신). `file_mount`, `object_transport` | `tenancy_surfaces_http::a_managed_file_mount_serves_a_file_only_to_the_tenant_that_stored_it`, `durable_objects_belong_to_the_tenant_that_stored_them` | 위 두 시험과 `jobs_files_and_events_belong_to_the_tenant_they_were_made_under` |
| RAG | - | `rag_transport::real_http_rag_rechecks_principal_after_provider_work` | `tenancy_surfaces_http::a_rag_call_whose_member_leaves_while_it_runs_delivers_no_result` | `rag_corpora_are_per_tenant_for_index_search_and_delete` |
| 외부 효과(HTTP, 메시지, webhook, outbox) | **`final-authz-lifecycle`**: 정지된 member의 job은 제공자를 호출하지 않음 | **`final-authz-lifecycle`**: 폐기된 principal의 job은 제공자 호출 0. `operation_stream`(스트림이 폐기로 끝나고 제공자 요청도 닫힘), `delegation_http`(폐기된 위임 grant는 효과 0) | `tenancy_surfaces_http::a_signed_webhook_runs_as_its_tenants_member_and_stops_when_the_membership_is_revoked` | `tenancy_surfaces_http::outbox_rows_are_routed_to_the_handler_of_the_tenant_that_wrote_them` |
| SDK cache와 재연결 | **`final-authz-lifecycle` SDK 시험**: 같은 client는 다른 사용자 토큰으로 바꿀 수 없고(`CLIENT.SCOPE_CONFLICT`), client끼리 cache를 공유하지 않으며, 폐기된 토큰의 cache는 서버가 선언한 `maxAgeMs`(최대 1초) 안에 만료되어 `UNAUTHENTICATED`가 됨 | 위와 같음, `event_resume`(재연결이 폐기를 일시 오류로 오해하지 않음) | - | - |
| tenant 격리 일반, 사용자 수명 | - | `privacy_cli`(account-state SUSPENDED와 CLOSED는 principal을 끄고 `min_iat`을 올림), **`final-authz-lifecycle`**(같은 명령을 실제 서비스에 적용), `privacy_http` | `tenancy_surfaces_http::a_privacy_erase_reaches_every_tenant_of_the_account_and_says_so_when_it_cannot` | `tenancy_http::every_route_names_its_tenant_the_same_way_and_none_answers_unsupported`, `a_header_sent_to_a_server_without_tenancy_is_refused_not_ignored` |

추가로 `final-authz-lifecycle`은 **다른 principal의 key 격리**를 확인한다. 같은 apply key와 job key를 다른 principal이 보내면 재생이 아니라 새 요청이고, 다른 소유자의 job은 status와 cancel이 `NOT_FOUND`이며, 다른 사람의 행을 대상으로 한 job은 FAILED가 된다(`apply_idem_principal_scope`).

## 이번 세션에서 실행한 명령과 결과

```
node --test product/tests/final-authz-lifecycle.test.mjs      pass 10, fail 0
node --test product/tests/final-authz-declarative.test.mjs    pass 1, fail 0
cargo test --test socketio_transport -- --test-threads=1      5 passed, 1 ignored(외부 npm client 필요), 0 failed
cargo test --test final_object_revoke                         1 passed
cargo test --test object_transport                            2 passed
cargo test --test tenancy_http --test tenancy_surfaces_http -- --test-threads=1    22 passed, 17 passed
cargo test --test realtime                                    3 passed
cargo test --test delegation_http                             1 passed
cargo test --test file_mount                                  2 passed
cargo test --test rag_transport                               3 passed
cargo test --test operation_stream                            21 passed
cargo test --test event_resume                                1 passed
cargo test --test durable                                     5 passed
cargo test --test privacy_http                                13 passed, 1 ignored
cargo test --test apply_idem_principal_scope                  1 passed
cargo test --test exec03_extension_access                     1 passed
cargo test --test write_extensions_http                       2 passed
cargo test --test job_ctx_capabilities                        1 passed
```

Rust 시험은 `spikes/spike-v6-transport`에서 실행했고, `tenancy_http`는 BYPASSRLS가 없는 runtime 역할이 필요해 로컬 DB에서 `runner`를 superuser로 만들고 시험이 `user=runner`를 runtime 역할로 치환하게 했다(`AIP_TEST_DATABASE_URL`의 사용자 이름). CI 환경과 같은 방식이다.

Linux에서의 Node 시험 실행은 FINAL-09 문서의 "Linux" 절에 있다.

## 시험으로 확인한 불변 조건 (이번에 새로 만든 것)

1. **폐기는 진행 중인 작업도 멈춘다.** job, workflow, 동기 operation, 쓰기 확장, SSE, 객체 다운로드, Socket.IO 프레임이 요청 시작 후에도 principal을 다시 묻는다. 폐기 뒤 부수 효과(제공자 호출, 행 변경, 이벤트, 파일, 메시지)는 0이었다.
2. **정지(data-level)도 같다.** 정책이 `not actor.suspended` 같은 데이터 조건을 읽는 경우 정지는 다음 요청과 job의 다음 호출부터 적용된다. 복권도 다음 요청부터 적용되며 거절된 key는 거절 결과가 저장되지 않아 새로 평가된다.
3. **account-state SUSPENDED는 principal 폐기와 같은 효과**이고 ACTIVE로 되돌려도 옛 토큰은 되살아나지 않는다(운영자가 다시 bind해야 한다). 이것이 의도인지 SUPPORT/OPERATIONS에 명시돼 있지 않다.
4. **익명 호출은 의도된 예외다.** 데이터 경로에서 토큰이 없으면 `actor = null`로 처리되어 `rows read when owner = actor` 정책이 빈 결과를 낸다. 관리형 경로(jobs, files, events, messages)는 익명을 거절한다. 이는 SDK.md의 "익명 호출"과 같다.

## 문서화된 한계와 열린 칸

- **이벤트, 파일, job의 접근은 owner 문자열(+revocation generation)을 따른다.** 역할이나 정책이 바뀌어도 이미 저장된 이벤트와 파일의 접근은 사라지지 않는다. 구독 단위 ACL은 없다. SEC-02 문서가 같은 한계를 적고 있고, 구현이 문서와 일치한다. 이 모델을 바꾸는 것은 승인 사항이다(결정 필요 1).
- **TS SDK 읽기 cache는 서버 선언 `maxAgeMs`(최대 1초) 동안 폐기·정지를 가릴 수 있다.** 서버 쪽은 즉시 반영한다. SDK.md에 이 한계가 있는지 확인 필요.
- **Socket.IO 연결은 CONNECT에서 한 번 인증하고 토큰 만료까지 열려 있다.** 폐기된 principal은 다음 프레임에서 거절되고 연결이 닫히지만, 프레임을 보내지 않으면 서버가 능동적으로 끊지는 않는다. 이 경로는 프레임 처리기가 있는 특정 제품 용도(`watch_frame`)이고 PostgreSQL 경로에서는 `ADAPTER_UNSUPPORTED`다. 능동 종료가 필요한지는 결정 사항이다(결정 필요 2).
- **GUC 우회**: tenancy의 `aip.tenant` GUC는 raw SQL을 실행할 수 있는 역할이면 바꿀 수 있다(OPERATIONS 한계 절). 응용 경로 버그와 cross-tenant 요청을 막을 뿐 runtime 역할을 가진 공격자의 SQL은 막지 않는다.
- **MySQL**: tenancy와 principal lease 시험(`mysql_tenancy_http`, `mysql_lease_http`)은 이번에 실행하지 않았다(MySQL 컨테이너 미기동). 이 열은 이번 증거에 포함하지 않는다.
- **이번에 만들지 않은 시험**: tenant 교차를 공식 CLI 서비스(`aip service tenancy enable`)로 끝에서 끝까지 확인하는 Node 시험. Rust 시험(`tenancy_http` 22개, `tenancy_surfaces_http` 17개)이 실제 HTTP 서버와 PostgreSQL RLS로 같은 경로를 덮고 있어, 같은 사실을 한 번 더 만드는 이득이 작다고 판단했다. 다만 CLI 설치 순서(enable 뒤 재시작, runtime 역할 조건)는 `tenancy_cli`만 확인한다.

## SUPPORT.md 차이와 제안 (SUPPORT.md는 수정하지 않았다)

| # | SUPPORT.md | 구현 | 제안 |
|---|---|---|---|
| 1 | 13행 "tenant 자동 격리: **제외**, 제품 경로에 구현이 없다(Core PoC에만 있다)". 15행도 "Core의 자동 tenant 격리 ... 제품 `.aip`의 지원 근거가 아니다" | SEC-02: `aip service tenancy enable/status/disable`, PostgreSQL RLS, `x-aip-tenant`, trigger와 구독의 `recheck_tenant`가 제품 경로에 있고 jobs, files, events, messages, objects, RAG, privacy, 파일 mount, trigger까지 묶인다(PostgreSQL). MySQL은 일부(jobs, files, events, messages, trigger). 시험은 위 표 | 13행을 "조건부, 운영자 opt-in, PostgreSQL 한정(MySQL은 OPERATIONS 범위)"으로 바꾸고 근거로 `tenancy_http`, `tenancy_surfaces_http`, OPERATIONS "자동 tenant 격리(SEC-02)"를 단다. 15행의 "Core의 자동 tenant 격리"는 "Core PoC의 선언 방식"으로 구분한다. 선언된 한계(GUC, 업무 unique 제약은 tenant 열 포함 필요)를 같이 적는다 |
| 2 | 56행 "암호화 필드 ... 제품 활성화와 운영 rekey gate는 닫혀 있다" | SEC-09: PostgreSQL 관리형 경로가 암호화 필드를 서빙한다(`init/migrate/serve/rekey`, blind index, 백업 복원, Vault 키 출처). `product/tests/encryption-served.test.mjs` 9개 시나리오, OPERATIONS "저장 암호화 지원 범위(SEC-09)" | 56행을 "PostgreSQL 한정으로 지원(MySQL 서빙은 시작 거절, owner scope 미지원, durable job과 worker 쓰기 확장은 암호화 resource에 평문 쓰기 거절, 클라우드 KMS 없음)"으로 바꾸고 새 행을 추가한다. 이번 세션에서 `encryption-served`는 실행하지 않았다 |
| 3 | 15행 "consent ... 제품 `.aip`의 지원 근거가 아니다" | SEC-14: 운영자가 선언하는 consent 요구(`aip service privacy require-consent`, 쓰기가 `WIRE.CONSENT_REQUIRED`로 거절), 동의 기록(append-only), 개인정보 내보내기·삭제, 계정 상태. `privacy_http`와 `privacy_cli`로 시험됨 | "Core 전용 consent 선언"과 "제품의 운영자 선언형 consent 게이트"를 구분해 적는다. 프라이버시 기능 행을 새로 만들지 판단은 원장 담당 |
| 4 | 12행 "idempotency·`COMMIT_UNKNOWN`: 단일 DB 트랜잭션 한정. 외부 효과(메일, 결제 호출)는 멱등이 보장되지 않는다" | 관리형 job의 `ctx.http.call(name, input, key)`는 effect journal로 key마다 한 번만 보내고, 응답을 잃으면 `UNKNOWN`으로 멈추며 자동 재전송을 하지 않는다. 운영자 `jobs effects settle` 뒤에만 재시도된다. FINAL-09 시나리오 2와 5(제공자 호출 수 1) | "동기 경로와 확장 코드의 외부 호출은 보장 없음. 관리형 job의 효과 journal은 key 단위로 중복 전송을 막고 불확실하면 멈춘다. 5xx도 key에 확정되므로 재시도는 앱이 새 key를 만들어야 한다"로 구분한다 |

추가 관찰(차이는 아니나 표기 제안): 8행(JWT·principal)에 principal 폐기(`min_iat`)와 진행 중 작업에의 즉시 효과(SEC-05 lease)를, 17행(durable job)에 "폐기·정지는 claim과 다음 호출에서 적용"을 근거로 달 수 있다. OPERATIONS의 tenancy 절은 "PostgreSQL과 MySQL을 지원한다"고 쓰지만 SUPPORT 15·17행은 PostgreSQL만 공식 지원이라, 두 문서의 MySQL 범위 표현이 다르다.

## 결정이 필요한 항목

1. 이벤트와 파일 접근을 역할 변경에도 즉시 닫으려면(현재는 owner와 revocation generation만 본다) 구독 단위 ACL이 필요하다. 권한 모델 변경이므로 승인 사항이다. 추천: 1.0에서는 현재 모델을 유지하고 한계를 SUPPORT/SDK에 명시한다.
2. Socket.IO 연결을 폐기 즉시 능동 종료할지(현재는 다음 프레임에서 거절). 추천: 이 경로가 특정 용도이므로 현 동작을 문서화만 한다.
3. SUPPORT.md 수정(위 네 행). 추천: 1, 2행은 1.0 문서와 구현이 직접 모순이므로 출시 전에 고친다.
