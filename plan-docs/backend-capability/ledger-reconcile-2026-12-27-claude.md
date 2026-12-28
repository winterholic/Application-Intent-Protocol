# 원장 정산: 2026-12-26/27 증거 대 수용 기준 (2026-12-27, claude)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

대상: `framework-completeness-checklist-2026-12-06.md`의 비 DONE 44행. 정산 전 82 DONE / 40 IN_PROGRESS / 4 BLOCKED_DECISION, 정산 후 **113 DONE / 1 RESOLVED_BY_DESIGN / 11 IN_PROGRESS / 1 BLOCKED_ENV / 0 BLOCKED_DECISION** (`node plan-docs/backend-capability/status-report.mjs`). 출시 상태는 RELEASE_BLOCKED 그대로다.

## 판정 규칙

- 행의 **수용** 문장만 기준이다. 설명 문장은 맥락이다. 실제 provider, 실제 클라우드 계정, 실제 릴리스, 독립된 사람의 검토를 수용 문장 자체가 요구하면 로컬 대체물로 닫지 않는다.
- 조항마다 main에 있는 시험 이름과, 그 시험을 실행해 성공한 GitHub-hosted Linux run을 요구했다. run은 `gh run view <id> --json conclusion,headSha`로 확인했고(모든 SHA가 main의 조상), 워크플로 전체 결론이 failure인 run은 단계 단위 결과만 인용했다.
- `Verify`(verify.yml)는 어떤 SHA에서도 green이 없다(약 40회 연속 실패, 최신 52015460179 / 41f793c0도 failure). 그래서 Verify에서만 돈 시험은 증거로 쓰지 않았다. 수동 dispatch 워크플로(worker-jobs-linux, database-contracts, focused-recovery, exec-resources, ops-gaps, user-oauth, object-storage, brokers, native-store-hardening, sdk-semantic)가 증거다.
- 2026-12-26 날짜의 `plan-docs/decisions/*` 문서는 창시자 결정으로 본다(그날 창시자가 계약 결정을 Claude에 위임했다). 이 결정이 기준을 좁히면 좁힌 기준으로 판정하고, 좁힌 내용을 행별로 적었다.
- 애매하면 DONE이 아니다.

## 사용한 CI run

| 약칭 | run id | 워크플로 | SHA | 결론 |
|---|---|---|---|---|
| W1 | 52015454136 | Linux worker jobs | 41f793c0 | success (worker-jobs, mysql-managed-workers 전 단계, historical application evidence (retired; not current proof) 포함) |
| W2 | 52014648422 | Linux worker jobs | ee72ad44 | failure, historical application evidence (retired; not current proof) 단계만. SEC-09 served, tenancy_http 22, rate_limit 10 단계 success |
| W3 | 52011876177 | Linux worker jobs | 8f3b1d97 | failure, historical application evidence (retired; not current proof) 단계만. 나머지 SEC/RT/HTTP 단계 success |
| W4 | 52003236399, 52002290774, 51996169385 | Linux worker jobs | d1cca428, 5458c5a5, d3651f03 | success |
| D1 | 52014651136, 52013918149, 52004144453 | Database contracts | ee72ad44, 5c4e8da9, 7fd214f8 | success |
| F1 | 51999103343 | Focused recovery evidence | 3ba22bab | success |
| X1 | 52003253352 | Extension execution resources | d1cca428 | success (packages-bubblewrap, cgroup-managed) |
| O1 | 52014163319 | Operations gaps | 376c0777 | failure: macos-15 cancelled. service-postgres-17, service-mysql-84, sdk-parity, ubuntu-24.04, ubuntu-24.04-arm, macos-15-intel success |
| O2 | 52003308338 | Operations gaps | 52de0605 | macos-15 arm64 단계 success (전체는 다른 job 때문에 failure) |
| U1 | 52011873569, 52003260537 | User OAuth | 8f3b1d97, d1cca428 | success (실제 Keycloak 26) |
| S1 | 52003263974 | Object storage | d1cca428 | success (MinIO) |
| B1 | 51920212794, 51933007992 | External brokers | e1546e9a, 48b42117 | success (Kafka, RabbitMQ 컨테이너) |
| N1 | 51930988190, 51937365107 | Native store hardening | 475d309e, 8b5d3db6 | success (Redis ACL/TLS, Mongo replica set) |
| K1 | 51999460370, 52012730740 | SDK semantic end-to-end | f7e13450, a545163f | success (30 + 13 시험 pass, fail 0) |

W1에서 SEC-02/05/12 단계가 처음으로 green이 됐다. 그 전 ee72ad44(52014630003)에서는 `rate_limit`의 `a_second_burst_inside_one_window_is_refused_whatever_the_clock_boundary`가 흔들렸고 `d1edcb0f`가 고쳤다. 같은 날 SDK semantic run 52015456817(41f793c0)은 `sdk-postgres-17`의 "Check formatting and changed crate Clippy" 단계에서 실패했고(시험 단계 이전), `2f94bcb9`가 main에서 서식을 맞췄다. 이 run은 증거로 쓰지 않았다.

## 요약

| 항목 | 새 상태 | 가장 큰 잔여 |
|---|---|---|
| DATA-14 | DONE | 없음(문서의 비지원 범위만) |
| DATA-21 | DONE | 없음 |
| DATA-22 | RESOLVED_BY_DESIGN | 없음 |
| SEC-02 | DONE | 없음 |
| SEC-05 | DONE | 없음 |
| SEC-07 | DONE | 없음 |
| SEC-09 | DONE | 비지원 조합(MySQL, owner scope, 클라우드 KMS) 명시됨 |
| SEC-10 | DONE | 클라우드 KMS 어댑터 없음(결정으로 범위 밖) |
| SEC-12 | DONE | DDoS는 proxy 책임(수용 문장 그대로) |
| SEC-14 | DONE | 법률 적합성 주장 금지(수용 문장 그대로), MySQL 미지원 |
| EXEC-01, 03, 08, 11, 12 | DONE | macOS Seatbelt 자원 시험은 CI에 없음(EXEC-11) |
| JOB-04, 07, 11 | DONE | `external-brokers`는 SUPPORT.md에서 계속 제외(JOB-11) |
| HTTP-06, 09, 11, 12 | DONE | 실제 사용자 IdP 계정(HTTP-06), 실제 결제 어댑터(HTTP-09)는 없음 |
| RT-02, 05, 06 | DONE | 없음 |
| OPS-01, 06, 11 | DONE | 없음 |
| DX-01, 02, 07 | DONE | 없음 |
| APP-08 | DONE | MySQL 서비스 경로 시험 없음 |
| RT-08 | BLOCKED_ENV | 실제 AWS S3/GCS 계정과 IAM/CORS/만료 영수증 |
| G-02 | IN_PROGRESS | 어떤 SHA에서도 green Verify 없음 |
| SEC-01 | IN_PROGRESS | PostgreSQL 숨은 행/caller filter 시험이 green Linux run에서 실행되지 않음 |
| SEC-11 | IN_PROGRESS | trace id가 감사 행의 열이 아님(마이그레이션 필요) |
| SEC-13 | IN_PROGRESS | 열거 방지의 지연 시간 측정 없음, 실제 외부 발송 없음 |
| JOB-12 | IN_PROGRESS | 대기 깊이와 lease 경쟁 지표 없음, queue 라우팅과 worker pool 미구현 |
| RT-12 | IN_PROGRESS | 장애 주입 시험이 green 워크플로에서 실행되지 않음 |
| OPS-09 | IN_PROGRESS | 30 s에서 150 s 부하뿐, 수 시간 시험 없음 |
| OPS-10 | IN_PROGRESS | 릴리스 아카이브/컨테이너 설치 검증 불가(릴리스 없음) |
| OPS-12 | IN_PROGRESS | green Verify와 릴리스 게이트 검토 |
| DX-08 | IN_PROGRESS | 독립된 사람의 fresh checkout 확인 |
| APP-10 | IN_PROGRESS | 같은 SHA 전체 매트릭스와 독립 리뷰 |

## 항목별 근거

### DONE

**DATA-14 Window function.** 수용: partition/order/frame 결과 및 비용 oracle. 결정: `decisions/DATA-14-window-projection-2026-12-26-claude.md`(서버 선언 window만, caller SQL 없음). 충족: `windows_match_the_oracle_and_ignore_hidden_rows`, `window_read`, 다섯 작성 형식 시험(F1 51999103343), MySQL `mysql_window_read`(D1 52014651136). 잔여: 없음.

**DATA-21 복합 upsert.** 수용: 동시 요청, 타 테넌트 충돌, 중복 생성 방지. 결정: `decisions/DATA-21-composite-upsert-2026-12-26-claude.md`. 충족: `public_upsert_is_atomic_authorized_and_tenant_safe`, `internal_upsert_journal...`(F1), MySQL `mysql_upsert_http`(D1). 잔여: MySQL에는 내부 upsert 삽입 경로 없음(문서화).

**DATA-22 조회 캐시.** 수용: 쓰기/권한 변경/배포 이후 stale 및 다른 actor 유출 방지. 결정(`decisions/DATA-22-server-query-cache-2026-12-26-claude.md`): 서버는 결과 캐시를 두지 않는다. 캐시가 없으므로 stale과 유출이 구조적으로 없다. 충족: `the_server_keeps_no_result_cache`, `cache_declarations_are_refused_instead_of_ignored`(F1), 모든 JSON 응답 `private, no-store`. 이 저장소의 첫 RESOLVED_BY_DESIGN이며, 승인 링크는 위 결정 문서다. 구현 지원 수에는 합산하지 않는다.

**SEC-02 테넌트 격리.** 수용: read/create/apply/bundle/compose/aggregate/job/extension/events 전 경로의 교차 tenant 공격 테스트. 충족: `tenancy_http` 22 passed(jobs, files, events는 `jobs_files_and_events_belong_to_the_tenant_they_were_made_under`)와 `tenancy_cli`, `rate_limit`(W1 52015454136, W2 52014648422), MySQL `mysql_tenancy_http` 5(D1 52014651136, 52013918149). 잔여: 없음. 결정: `decisions/SEC-02-*-2026-12-26-claude.md`(PG, MySQL).

**SEC-05 재인가 원자성.** 수용: 권한 변경, token revoke, deploy 변경 중 조회/효과 실DB 동시 시험. 충족: `principal_lease` 2(주체 행 lease와 삭제 순서), tenancy와 `rate_limit` 동시 시험(W1), MySQL lease 시험(D1). 잔여: 없음.

**SEC-07 관리자 대리·위임.** 수용: actor/subject 구분, 권한 상승 방지, 만료, 추적. 충족: `delegation`, `delegation_http`, `delegation_owner`(W1), 감사 행에 actor와 subject 기록. 결정: SEC-07 두 문서. 잔여: 위 근거에 MySQL 경로는 없다. 결정 문서가 적은 한계는 이미 커밋된 `/apply` key의 멱등 재생이 새 grant 검사 없이 저장된 영수증을 돌려준다는 점(새 효과 없음)과, 서로 다른 IdP subject 둘이 한 actor에 매핑되면 구분되지 않는다는 점이다.

**SEC-09 저장 암호화.** 수용: 암호화 필드 CRUD/검색/백업/재키/권한 및 실제 DB, 미지원 조합 명시. 충족: `product/tests/encryption-served.test.mjs` 서빙 경로 전체(실제 바이너리, TypeScript SDK, rekey, 실제 pg_dump/pg_restore, Vault 키 출처, W1과 W2에서 9 시험 pass), `encrypted_backup_restore`, `encryption_gate`. 미지원 조합은 `product/OPERATIONS.md` 표에 명시(MySQL과 채택 DB는 `ENCRYPTION_ADAPTER_UNSUPPORTED`, owner scope, 범위·정렬·집계, 클라우드 KMS 없음). 잔여: 위 비지원 목록.

**SEC-10 비밀 관리.** 수용: worker와 로그의 비밀 노출 차단, rotation과 provider 장애. 충족: 실제 Vault dev server `secrets_vault` 4(W1), 비밀 redaction. 결정: `decisions/SEC-10-secret-provider-2026-12-26-claude.md`가 클라우드 KMS 대신 Vault 호환 provider를 지원 범위로 정했다. 잔여: 클라우드 KMS 어댑터(범위 밖). historical application evidence (retired; not current proof) 단계는 W1에서 처음으로 success.

**SEC-12 Rate limit·quota.** 수용: 다중 instance·race·revoke, 비용 상한, DDoS는 proxy 책임. 충족: `separate_connections_share_an_atomic_limit_and_expired_windows_reset`, `check_all_counts_every_scope_or_none_and_serializes_racing_connections`, `weighted_spend_is_atomic_across_scopes_and_an_oversized_weight_never_touches_a_window`, `a_second_burst_inside_one_window_is_refused_whatever_the_clock_boundary`(`rate_limit` 10/10, W1), `mysql_rate_http` 3(D1), revoke는 `principal_lease`. 잔여: 없음. `rate_limit`이 흔들린 이력이 있어 W1(수정 후 첫 run)을 근거로 삼았다.

**SEC-14 동의·개인 데이터 수명.** 수용: 대리·tenant 접근 차단, export 만료, erase 참조/감사 충돌, 외부 저장소 부분 실패와 복구, 법률 적합성 주장 금지. 충족: `privacy_http` 11 passed(export 만료 purge, 대리 거부, object ledger 부분 실패와 재시도, 실제 MinIO 삭제), `consent_gate`, `privacy_cli`(W1). 잔여: MySQL 미지원(`PRIVACY_UNSUPPORTED`). 법률 적합성은 주장하지 않는다.

**EXEC-01 확장 ABI.** 수용: 동일 fixture 양 언어 실행, 구버전 호환, 부정 호출. 충족: `extension_abi`와 legacy 호환, `mysql_extension_abi`(W1, X1). 잔여: 없음.

**EXEC-03 확장 접근 능력.** 수용: 공개와 internal grant 및 actor 정책 보존, 트랜잭션 중 실패 rollback. 충족: `an_extension_reaches_data_only_through_its_grant_and_the_actor_policy_and_keeps_or_loses_effects_by_its_kind`(`exec03_extension_access`, X1과 W1). 잔여: 없음.

**EXEC-08 업무 오류 계약.** 수용: 거절/worker 오류/인프라 오류 구분, 내부 정보 비노출. 충족: `exec08_error_classes`, `mysql_exec_contracts`(W1). 잔여: 없음.

**EXEC-11 확장 실행 리소스.** 수용: 장애 주입 시 orphan/connection/slot leak과 committed outcome 손실 없음. 충족: `job_resource_faults`를 cgroup v2 강제 하에서 실행(X1의 `cgroup-managed`, 52003253352 d1cca428)과 Bubblewrap(`packages-bubblewrap`). 잔여: macOS Seatbelt 경로의 같은 시험은 CI에 없다.

**EXEC-12 특수 알고리즘 escape hatch.** 수용: 대표 패키지 실행, 비용/파일/네트워크 권한, 무제한 호스트 접근 금지. 충족: `an_installed_package_runs_in_the_sandbox_without_host_files_network_environment_or_write_access`(실제 설치한 numpy, simple-statistics), `reusable_convert_module_converts_real_files_in_both_languages_and_contains_hostile_inputs`(X1, W1). 잔여: 없음.

**JOB-04 장기 Workflow.** 수용: 수일 승인/결제 모사, 재배포/재시작 후 재개, 기존 1h 경계 보존. 충족: `wait approve timeout 1 days` fixture, `workflow_signals` 3, `workflow_jobs` 6, `mysql_workflow_e2e`(W1). 결정: `decisions/JOB-04-*-2026-12-26-claude.md`. 잔여: 실제 수일 경과는 시계 조작으로 모사(수용 문장이 "모사").

**JOB-07 외부 효과 대사.** 수용: 전송 전후 disconnect/ACK 유실, 불명 mutation 자동 재전송 금지. 충족: `job_effect_faults`(`a_mutation_whose_response_is_unusable_stays_unknown_and_is_never_sent_again`), `job_effects_cli`(운영자 settle), `mysql_effects_cli`(W1, D1). 잔여: 없음.

**JOB-11 Kafka/RabbitMQ.** 수용: 실 broker 및 restart/redelivery/DLQ, 지원 범위 승인 전 표기 구분. 충족: `brokers_live`, `brokers_restart_live`, `brokers_tls_live` 4(실제 Kafka와 RabbitMQ 컨테이너, B1). 표기 구분: `product/SUPPORT.md`가 `external-brokers`를 출시 묶음 밖으로 둔다. 잔여: 지원 확대는 별도 결정.

**HTTP-06 사용자 OAuth.** 수용: 사용자별 동시 연동, CSRF, 만료, provider 장애. 충족: `user_oauth`와 실제 Keycloak 26 컨테이너(S256, nonce, RS256, refresh 회전, revoke, U1 52011873569와 52003260537), `mysql_user_oauth_jobs`. 잔여: 실제 상용 IdP 계정은 없음(수용 문장이 요구하지 않음).

**HTTP-09 결제 연동 모듈.** 수용: 중복 결제 방지 및 timeout/unknown/환불 장애 시나리오. 결정: `decisions/HTTP-09-10-provider-modules-2026-12-26-claude.md`(`product/modules/payment`, 창시자 승인). 충족: `payment_module_checkout_callback_refund_and_unknown_outcome_node`와 `_python`(`provider_modules` 5, W1과 W2를 포함한 여러 Linux run): 주문당 provider 세션 1개(같은 주문을 다른 job key로 다시 시작해도 `/pay` POST 1회), 서명 없는 callback과 위조 callback은 job을 만들지 않음, 같은 event 재전달은 같은 job, 금액 불일치는 paid 거절, 환불은 권한 검사가 provider 호출보다 먼저이고 두 번 환불하지 않으며 provider의 pending 응답은 `REFUND_PENDING` 뒤 재시도로 완료, `Stall`로 만든 checkout 응답 유실은 `WIRE.EFFECT_UNKNOWN`이고 운영자 settle 뒤 redrive가 두 번째 세션을 만들지 않음. 같은 기준으로 앞서 HTTP-10이 닫혔다. 잔여: synthetic provider만 썼고 실제 결제 어댑터는 출하하지 않았다(결정 문서가 명시). 실제 결제 대행사 증거는 이 행의 수용 기준이 아니며 지원 주장에도 쓰지 않는다.

**HTTP-11 외부 HTTP 안전성.** 수용: DNS 변경, redirect, 악성 응답, rate limit, 장애 시 journal 일관성. 충족: `integrations_dns_refresh` 6, `integrations` 2(`an_unbounded_response_header_block_is_refused_without_hanging`, `a_slow_drip_response_is_cut_by_the_total_request_timeout`, `endpoint_response_over_limit_is_rejected`, 서킷 브레이커), `egress_limit` 5(W1), redirect 비추종은 `actual_pinned_loopback_response_does_not_follow_redirect`(lib 시험, S1 52003263974). 잔여: 없음.

**HTTP-12 Webhook 호환·운영.** 수용: replay, rotation, signature mismatch, 중복 전달, subscription 폐기. 충족: `webhook_rotation`, `webhook_lifecycle`, `mysql_webhooks` 2(W1, W3). 잔여: 없음.

**RT-02 재연결·resume.** 수용: disconnect/중복/보존 만료/권한 폐기 후 상태 일치. 충족: `event_resume`(TypeScript와 Python SDK, 실제 서비스, W1). 잔여: 없음.

**RT-05 파일 검증.** 수용: 위조 확장자, 경로 순회, 압축 폭탄 제한과 권한. 충족: `file_policy`, `file_scan`(실제 ClamAV, PENDING에서 ACCEPTED, EICAR 거절, 스캐너 중단 시 fail closed), `mysql_file_scan`(W1, D1). 잔여: 없음.

**RT-06 이미지·문서 변환.** 수용: 실제 fixture 변환, sandbox와 CPU/메모리/파일 제한. 충족: `job_convert_module`(libjpeg, libwebp, PDF 기준 대조, 악성 입력, Node/Python 픽셀 동일, W1과 X1), 자원 제한은 `job_resource_faults`(X1 cgroup). 잔여: 없음.

**OPS-01 계약 버전 공존.** 수용: 구 SDK+신 서버, 신 SDK+구 서버, breaking 변경 거부, policy downgrade 방지. 충족: `rollout_http` 2, `rollout_cli`, compat-routing과 coexistence node 시험, PostgreSQL 17과 MySQL 8.4(O1의 두 service job success), 범위는 공유 sync 읽기, 쓰기, job. 잔여: O1 전체 결론은 macos-15 취소로 failure(다른 플랫폼 단계와 무관, OPS-10에서 다룸).

**OPS-06 TS/Python parity.** 수용: 동일 fixture, 오류, 응답, pending recovery 양 언어 parity. 충족: sdk-parity 45 pass(O1), `public-declarations-parity`(K1). 잔여: 없음.

**OPS-11 설정·Feature Flag.** 수용: 비밀 분리, 잘못된 설정 fail-closed, 정책 우회 없음. 충족: 시작 전 거절 시험(`ENCRYPTION_CONFIG_REQUIRED` 등), `rate_policy_config`, `secrets_vault`, MySQL 쪽 설정 거절(`DB_ADAPTER_FEATURE_DISABLED`, D1과 W1). 잔여: 없음.

**DX-01 기능 카탈로그.** 수용: internal/권한 민감 metadata 누출 없이 SDK·계약과 일치. 충족: `public-declarations-parity`와 누출 oracle(K1 52012730740, 51999460370), `product/FEATURE-CATALOG.md` 39 id. 잔여: 운영자 설정으로만 아는 기능은 "관측 불가"로 문서화(계약).

**DX-02 머신 판독 계약.** 수용: CLI/HTTP/TS/Python semantic parity. 충족: 같은 `public declarations are identical across CLI, HTTP, TypeScript and Python`(decimal wire, safe wire 두 가지, K1). 잔여: 없음.

**DX-07 AI 작성·수정 루프.** 수용: 동일 과제를 여러 에이전트로 실행, 성공/수정 횟수/토큰 측정. 충족: `tools/author-loop` 12회 실행(모델 2종, 작업 4종, `dxgap-evidence/`), 측정 계약 시험 3개(토큰은 측정값만, 추정 금지)와 "모든 과제는 처음에 실패하고 참조 해법이 통과" 시험(K1). 잔여: 토큰은 합계만 기록(측정 한계, 문서화).

**APP-08 SQL 없는 업무.** 수용: 업무 resource가 없어도 관리형 계약과 비용·권한 유지. 충족: `job_provider`(업무 테이블 없는 앱의 loopback 제공자 import 잡, Node와 Python, 시도당 1회 호출, quota 정산, 선언 안 한 endpoint는 `WIRE.ACCESS_NOT_DECLARED`), `job_convert`(W1). 잔여: MySQL 서비스 경로의 같은 시험 없음.

### BLOCKED_ENV

**RT-08 S3/GCS 운영 지원.** 수용: 실 provider 증거, 만료/실패/중단 처리, 계정 없으면 검증 대기. 있는 증거: MinIO와 fake-gcs 시험(S1 52003263974, 만료/중단/정리 포함). 미충족: 실제 AWS S3와 GCS 계정의 IAM/CORS/만료/멀티파트 중단/정리 영수증. 수용 문장이 "계정 없으면 검증 대기"를 직접 말하므로 BLOCKED_ENV이며 DONE이 아니다. `product/SUPPORT.md`는 객체 저장소를 계속 보장 밖으로 둔다.

### IN_PROGRESS

**G-02 오늘 안정화 10묶음 검증.** 수용: 고정 SHA의 fmt/build/clippy 및 해당 Rust/TS/Python/PG 회귀 결과, 실패와 미실행 분리. 충족: 개별 회귀는 위 run들에서 green. 미충족: 고정 SHA 하나에서 fmt/build/clippy를 포함한 전체가 green인 run이 없다. Verify 최신 52015460179(41f793c0)는 core와 head-fast가 failure이고 SDK semantic 52015456817도 fmt/clippy에서 실패했다(main의 `2f94bcb9`가 서식을 고쳤으나 그 SHA의 전체 run은 아직 없다). 잔여: 한 SHA의 green Verify.

**SEC-01 공개 count 가시성.** 수용: 숨은 행 추론과 caller filter 반례, 공개 의미 변경 승인. 결정: `decisions/SEC-01-public-count-visibility-2026-12-26-claude.md`(기본 fail-closed, 명시 `release count public`), 창시자 승인 기록 있음. 충족: MySQL `mysql_read_http` 단언(D1). 미충족: PostgreSQL `spike-v2-read aggregate_row_policy`, `aip-cli service_flow` public count 행렬, v1 advisory 시험이 green Linux run에서 실행된 증거가 없다. BLOCKED_DECISION에서 IN_PROGRESS로 옮겼다. 잔여: 그 시험들을 Linux CI(수동 dispatch 포함)에서 한 번 실행.

**SEC-11 감사 범위.** 수용: 민감 값 redaction, actor/trace/key, rollback 후 허위 기록 방지. 충족: redaction, actor, 멱등 key(`request_key`), rollback 시 감사 행 없음, MySQL create 감사(`mysql_created_rows_are_audited_and_refused_or_rolled_back_creates_are_not`, D1), `audit_scope`, `audit_create`(W1). 미충족: **trace**. 감사 테이블(`aip_audit`, `_aip_audit`, MySQL)에 trace id 열이 없어 trace와 감사 행의 지속 상관이 불가능하다(`sec-07-10-11-13-14-audit-...-claude.md`가 마이그레이션 필요로 기록). 잔여: 감사 열 추가와 상관 시험.

**SEC-13 본인 확인·계정 수명.** 수용: 목적/주체/대상 바인딩, 만료, 단일 소진, 재전송, 실패 시도 보존, 계정 열거 방지, 외부 발송 효과 경계. 충족: `privacy_http`의 verify 시험(응답 본문 동일, 틀린 시도 별도 트랜잭션 보존, 재전송이 시도 예산을 채우지 못함), gateway 503의 `UNKNOWN` 효과 경계와 자동 재전송 금지(W1). 미충족: 결정 문서가 스스로 "지연 시간 차이는 측정하지 않았다(한계)"라고 적었고, 열거 방지는 본문뿐 아니라 시간 채널도 포함한다. 실제 외부 발송(SMTP/SMS)은 설계상 서버 밖 게이트웨이 계약이며 실제 게이트웨이 증거가 없다. 애매하므로 DONE이 아니다. 잔여: 시간 채널 측정 시험, 승인된 실제 게이트웨이 전달 증거.

**JOB-12 분산 Job 운영.** 수용: 다중 worker lease 경쟁/고장/자원 고갈 및 지표. 충족: lease 경쟁 `two_instances_share_one_queue_within_their_summed_job_caps`와 `job_claim_order` 2, `job_fairness` 4, 고장 `surviving_instance_reclaims_jobs_leased_by_a_dead_instance`(`durable_multi_instance` 2, W1), 우선순위와 소유자 공정 claim은 `decisions/JOB-12-fair-claim-priority-2026-12-26-claude.md`가 구현해 PostgreSQL과 MySQL에서 시험됨. 미충족: 지표. 있는 것은 완료된 run을 세는 `aip_jobs_total` 카운터뿐이고, 대기 깊이와 lease 경쟁을 보여주는 지표가 없다. 다중 instance 시험 문서가 스스로 "metrics scrape 아님"을 한계로 적었다. 행 설명의 queue 라우팅과 worker pool은 결정이 범위에서 뺐고 구현되지 않았다. 애매하므로 DONE이 아니다. 잔여: 대기 깊이와 lease 경쟁 지표와 시험, queue 라우팅은 별도 결정.

**RT-12 MongoDB/Redis.** 수용: 실 서비스 read/write/권한/key prefix/장애·멱등. 충족: Redis ACL과 TLS, Mongo replica set 재시도(N1 51930988190, 51937365107). 미충족: 장애 주입과 `native_capabilities` 계열 시험이 Verify에서만 실행됐고 green 수동 워크플로에는 없다. 잔여: 해당 시험을 green 워크플로에서 실행.

**OPS-09 장시간 부하·회복력.** 수용: 기준 대비 p50/p95/p99, throughput, 자원, 누수 결과. 충족: 30 s에서 150 s soak와 toxiproxy partition, `ops09 resilience`(O1). 수용 문장의 측정 항목(p50/p99, throughput, 메모리 증가 12 KiB/2000 요청, 남은 연결과 worker 0)은 CI에서 측정되어 있다(`opsgap-gaps-2026-12-27-claude.md`의 run 51998009952). 미충족: 행 제목과 설명이 요구하는 장시간 soak. 가장 긴 시험이 30 s에서 150 s이고 수 시간 시험이 없어 누수 추세를 말할 수 없다. 잔여: 수 시간 soak와 누수 추세.

**OPS-10 배포·플랫폼.** 수용: fresh install, upgrade, sandbox와 dependency 매트릭스, 지원 정책 분리. 충족: ubuntu-24.04, ubuntu-24.04-arm, macos-15-intel(O1), macos-15 arm64(O2). 미충족: 릴리스 아카이브나 컨테이너 설치(릴리스가 없고 이번 작업에서 만들지 않는다), 최신 O1에서 macos-15가 취소됨, Windows 정책. 잔여: 릴리스 산출물 설치 시험.

**OPS-12 운영 문서·지원 게이트.** 수용: 기능별 제품 실행 증거, 지원/조건부/제외 구분, 출시 실행 금지. 지원 구분은 `SUPPORT.md`에 있다. 미충족: "기능별 제품 실행 증거"의 기반인 green Verify와 릴리스 게이트 검토가 없다(`ops12-scoped-evidence-2026-12-26.md`도 IN_PROGRESS로 남김). 잔여: green Verify, 릴리스 게이트 독립 검토.

**DX-08 시작 템플릿·문서.** 수용: fresh checkout에서 사람이 및 AI가 예제 실행, stale 예제 탐지. 충족: 새 clone 실행기가 모든 템플릿의 문서화된 명령을 실행(`a fresh clone runs the documented commands of every template`), stale 탐지 시험, 새 AI 독자 2명(K1). 미충족: 독립된 사람의 fresh checkout 확인. 이는 로컬 대체물로 닫을 수 없다.

**APP-10 통합 회귀·독립 리뷰.** 수용: 실행 SHA/명령/결과/환경/한계, 부정 테스트, 기존 지원 기능 회귀. 충족: 85개 시나리오의 정적 crosswalk(`app10-current-fixture-crosswalk-2026-12-26-dot.md`, 모두 `CURRENT_EXPR_RUN_NOT_OBSERVED`). 미충족: 같은 SHA에서 전체 매트릭스 실행(`expr-apps/run.mjs`는 verify.yml에서만 실행되고 Verify는 red)과 독립 리뷰.

## 이 정산이 하지 않은 것

제품 지원 범위, 릴리스, 태그를 바꾸지 않았다. Rust 빌드를 실행하지 않았다(문서와 증거 감사). `current-capability-scope-report.test.mjs`와 `g07-capability-measurement.test.mjs`는 정산 이전부터 실패한다(체크리스트 blob을 정확히 핀으로 고정한 과거 보고서의 시험이고, 앞선 reconcile 커밋들이 체크리스트를 바꿀 때마다 깨졌다). 이 정산의 증거가 아니므로 핀은 건드리지 않았다.
