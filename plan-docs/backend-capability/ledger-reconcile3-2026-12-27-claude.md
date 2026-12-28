# 원장 정산 3차: G-02, SEC-01, RT-12 닫음, OPS-12 유지 (2026-12-27, claude)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

대상: 녹색 `Verify`를 기다리던 4행. 정산 전 116 DONE / 8 IN_PROGRESS / 1 BLOCKED_ENV, 정산 후 **119 DONE / 1 RESOLVED_BY_DESIGN / 5 IN_PROGRESS / 1 BLOCKED_ENV** (`node plan-docs/backend-capability/status-report.mjs`). RELEASE_BLOCKED 그대로.

기준은 1·2차와 같다. 행의 수용 문장만 기준이고, 조항마다 origin/main에 있는 시험과 그것을 실행해 성공한 GitHub-hosted Linux run을 요구한다. run은 `gh run view <id> -R winterholic/Application-Intent-Protocol --json conclusion,headSha,jobs`로 직접 확인했고, 이번에는 `gh run view <id> --log`로 로그까지 읽었다.

## 먼저 걸러낸 것: 어느 run이 진짜 전체 게이트인가

| run | headSha | job 결론 | 판정 |
|---|---|---|---|
| 52043760134 | d2ea5d53 | core success, head-fast success | **유일한 전체 게이트.** `Verify compiler, runtime, product, worker, transport and SDK` 단계가 success이고 로그 끝에 `AIP core verification passed.` (02:55:20) |
| 52043763140 | d2ea5d53 | core success, head-fast skipped | 진단 입력 실행. 같은 단계가 `skipped`, 소요 7분. 증거로 쓰지 않음 |
| 52038239634, 52038237358 | 2484a4ce | core success, head-fast skipped | 마찬가지로 `probe leader`, `broad gate`, `Track B` 단계 skipped. 증거로 쓰지 않음 |

`d2ea5d53`은 origin/main의 조상이다. 시험 함수 이름이 로그에 그대로 나온다.

`Verify`가 실제로 무엇을 실행하는지(`.github/workflows/verify.yml`, `tools/verify.sh`): 안전 locator 초기화, probe leader 소유권 mutation control(의도된 FAILED 후 단계는 success), bwrap 격리, native 드라이버 fixture(Mongo 7.0, Redis 7.4, UUID Mongo)와 PostgreSQL 17 서비스, 그 위에서 `cargo fmt --check`, 모든 clippy 단계(workspace, aip-auth/migrate/service, PoC, MySQL feature, 엔진 7개, crypto), `cargo test --workspace --no-fail-fast`, 엔진 7개 시험, Socket.IO 실서버 시험, Node/TS SDK 회귀 약 60개 파일, Python SDK 회귀, 제품 CLI 빌드, expr-apps PostgreSQL 소비자 앱, historical application evidence (retired; not current proof) 브라우저 여정, MySQL worker E2E.

## G-02: DONE

수용: "고정 SHA의 fmt/build/clippy 및 해당 Rust/TS/Python/PG 회귀 결과; 실패·미실행 분리."

| 조항 | 증거 |
|---|---|
| 고정 SHA | d2ea5d53, run 52043760134 |
| fmt | `verify_independent "Rust formatting"`, 단계 success |
| build | `cargo build -p aip-cli --locked` 두 번(중간, 최종), 같은 단계 success |
| clippy | 위 clippy 단계 전부, `-D warnings`. 한 단계라도 실패하면 `aip_verify_fail`로 종료하는 구조 |
| Rust 회귀 | workspace 및 엔진 시험. 로그에 `test result: ok` 619건, `FAILED`는 mutation control의 1건뿐(아래) |
| TS 회귀 | `node --test` 묶음, 같은 단계 success |
| Python 회귀 | `python3 -m unittest` 묶음과 repo tool/script 회귀, 같은 단계 success |
| PG 회귀 | `AIP_TEST_DATABASE_URL` 서비스 위 `service_flow`, `spike-v2-read` 등 |
| 실패·미실행 분리 | 실패 0. 미실행은 아래 표 |

로그의 `FAILED` 1건은 `isolation::tests::runtime_probe_timeout_keeps_leader_identity_owned_until_cleanup`이다. 이것은 `Verify probe leader ownership and early-wait mutation control` 단계가 일부러 돌리는 대조 시험이고 단계는 success다. 실패로 세지 않는다.

**미실행(ignored)이며 Verify가 실행하지 않는 것, 다른 곳의 증거:**

| 시험 | 어디서 |
|---|---|
| MinIO 계열(`minio_https_*`, `pg_minio_*`, `least_privilege_*`, `probe_passes_*` 등) | `scripts/test-minio-object-storage.sh`, Object storage workflow |
| GCS HMAC 실제 버킷 | 실 provider 없음(RT-08 BLOCKED_ENV) |
| Vault 4건 | Vault fixture 필요 |
| `mongo_replica_set_retry`, `redis_acl_user` ACL, `redis_tls` | Native store hardening (RT-12 참고) |
| 2백만 행 변환·backfill 측정, mid-DDL 종료, 암호화 백업 복원, trace upgrade 1건 | 명시 실행 전용 |
| `stop_kills_double_forked_daemon`, 시작 실험 | 문서화된 한계, 선택 실행 |
| Track B 시간대 단계 | 입력 `track_b_pg17`일 때만 실행(이번 run에서 skipped) |

이들은 G-02 수용("해당 회귀 결과, 미실행 분리")에서 분리 표기된 것이지 실패가 아니다. 판정 DONE.

잔여(수용 밖): 이 SHA 이후 main이 진행했다. 새 SHA마다 `Verify`를 다시 돌려야 한다. macOS 시험은 별도 workflow.

## SEC-01: DONE

수용(체크리스트): "숨은 행 추론 및 caller filter 반례; 기존 공개 의미 변경 승인 필요." 레지스터 잔여: "PostgreSQL `spike-v2-read aggregate_row_policy`, `aip-cli service_flow` public-count matrix, v1 advisory 시험을 녹색 Linux run에서 한 번 실행."

| 조항 | 증거 (52043760134, d2ea5d53, 로그 확인) |
|---|---|
| `spike-v2-read aggregate_row_policy` | `Running tests/aggregate_row_policy.rs` 뒤 `value_aggregates_skip_rows_the_caller_cannot_read_and_standalone_none_keeps_base ... ok` (파일의 유일한 시험 함수. 병렬 출력이 섞여 결과 줄이 다음 헤더 아래 찍힘) |
| `service_flow` public-count matrix, 숨은 행 추론 | `service_policy_public_count_counterexample_matrix_http_postgres ... ok`, `service_check_public_count_definition_matrix ... ok`, `service_policy_aggregate_noninterference_http_postgres ... ok` (12 passed, 0 ignored) |
| caller filter 반례 | `service_check_rejects_the_caller_filter_count_oracle_of_the_audit_repro`, `..._with_or_without_dev_checks`, `service_policy_caller_filter_read_and_none_boundaries`, 엔진 쪽 `a_where_that_does_not_imply_the_row_policy_is_rejected`, `caller_filter_read_without_where_is_an_error_when_source_has_row_policy` 모두 ok |
| v1 advisory | `a_count_without_where_reports_the_public_count_advisory_and_keeps_the_facts`, `count_public_is_the_same_fact_in_every_authoring_form`, spike-v11 `public_count_advisory_is_reported_without_dev_checks_and_does_not_change_facts` ok |
| 공개 의미 변경 승인 | [결정 문서](../decisions/SEC-01-public-count-visibility-2026-12-26-claude.md): 창시자의 2026-12-26 권한 위임(권장 설계 승인, 남은 선택은 자체 결정)에 근거, Compatibility 절에 응답값 변경과 픽스처 이전 기록 |
| MySQL | `mysql_read_http` count 단언 Database contracts 52014651136 |

잔여(수용 밖): 없음. 호환성 변경은 결정 문서에 문서화됨. DONE.

## RT-12: DONE

수용: "실 서비스 read/write/권한/key prefix/장애·멱등, DB 간 원자성 과장 금지." 레지스터 잔여: `native_capabilities`, `redis_fault_injection`, `mongo_fault_injection`을 녹색 workflow에서 실행.

레지스터는 "non-Verify workflow"라고 적었지만, 그것은 Verify가 빨간 동안의 우회였다. 이 세 시험은 `Verify`에서만 실행되고(다른 workflow에는 없음), 이제 그 `Verify`가 전체 게이트로 녹색이다. 요구 알맹이(실제 Redis 7.4·MongoDB 7.0 서비스 위에서 Linux 실행)는 충족하므로 같은 조항으로 본다.

| 조항 | 증거 |
|---|---|
| read/write | 52043760134: `native_capabilities` 6/6(`redis_driver_reads_every_mget_key_and_rejects_mixed_scope`, `mongo_driver_reads_fixture_and_enforces_principal_and_input_bounds`, `mongo_writes_are_bounded_private_and_undoable`, `redis_writes_expire_dedupe_and_restore` 등), `principal_uuid_mongo` 2/2 |
| 권한 | `redis_acl_user` ACL: Native store hardening 51937365107 (8b5d3db6)에서 `a_restricted_acl_user_runs_every_driver_command_and_fails_closed_outside_its_pattern ... ok`, Verify에서는 `wrong_password_and_foreign_prefix_never_reach_data ... ok` |
| key prefix | 같은 `wrong_password_and_foreign_prefix_never_reach_data`, `redis_driver_reads_every_mget_key_and_rejects_mixed_scope` |
| 장애 | `redis_fault_injection` 3/3(`lost_acknowledgement_is_unavailable_never_success_...`, `down_and_silent_endpoints_fail_within_the_budget_and_recover`), `mongo_fault_injection` 1/1(`lost_reply_down_and_silent_endpoints_are_unavailable_and_the_driver_recovers`) |
| 멱등 | `redis_writes_expire_dedupe_and_restore`; Mongo `a_lost_reply_is_deduplicated_by_the_server_only_when_retryable_writes_are_on ... ok` (51937365107, replica set fixture); 손실 응답을 드라이버가 재전송하지 않음은 fault 시험이 단언 |
| TLS | `a_trusted_ca_connects_and_every_weaker_setup_is_refused ... ok`, aip-service `redis_tls_*` 2건 ok (51937365107) |
| 원자성 과장 금지 | [rt12 fault 문서](rt12-redis-mongo-fault-and-current-head-2026-12-26-claude.md) 'Cross-store atomicity is not claimed', PostgreSQL 쓰기 확장은 Mongo/Redis를 `WIRE.UNSUPPORTED`로 거절 |

Native store hardening run(475d309e, 8b5d3db6)은 d2ea5d53보다 앞선다. 확인: 8b5d3db6..d2ea5d53 사이 `spikes/spike-v4-worker`의 변경은 `src/lib.rs`, `stream.rs`, `write.rs`, worker 스크립트뿐이고 Redis/Mongo 드라이버·capability 파일과 해당 시험 파일은 바뀌지 않았다(`git diff --name-only`). 이 세 ignored 시험은 새 SHA에서 다시 안 돌렸다.

잔여(수용 밖, 문서화된 한계): Redis Cluster·Sentinel, client 인증서(mTLS), Mongo TLS, DB 수준 제한 role을 가진 Mongo 사용자는 시험하지 않았고 주장하지 않는다. fixture는 일회용 컨테이너이며 실 운영 provider가 아니다. DONE.

## OPS-12: IN_PROGRESS 유지

수용: "기능별 제품 실행 증거, 지원/조건부/제외 구분; 출시 실행 금지." 범위: "공식 support matrix와 실제 artifact/CI SHA 일치, release blocked 유지." 레지스터 잔여: "녹색 `Verify` 더하기 release-gate 검토; 출시 금지."

- 녹색 `Verify`: 충족 (52043760134).
- release-gate 검토: 없음. `aip-release-gate.yml`의 최근 run은 `f61affe4` failure, `21cb956d`/`5a2d9574` cancelled뿐이고 d2ea5d53에서는 실행된 적 없다. `product/RELEASE-GATE.md`도 스스로 "승인이 아니다, 독립 검증 전에는 승인 대기"라고 적는다. 게이트는 release build, 패키지, checksum, 업그레이드 드릴이 필요하고 `Verify`가 대신하지 않는다.
- support matrix와 SHA 일치: `product/SUPPORT.md`는 2026-11-21 감사(`723fb474`)의 19행 판정(지원 11, 조건부 7, 제외 1)이고 현재 SHA나 artifact와 매칭되지 않는다. "일치" 조항 미충족.
- 출시 실행 금지는 지켰다(태그·릴리스 없음).

잔여: 한 후보 SHA에서 release-gate 실행과 독립 검토, 그 SHA·artifact에 맞춘 SUPPORT.md. 사람 검토가 필요하므로 이 정산에서 닫지 않는다.

## 요약

| 항목 | 이전 | 새 판정 | 잔여 |
|---|---|---|---|
| G-02 | IN_PROGRESS | DONE | 새 SHA마다 재실행 |
| SEC-01 | IN_PROGRESS | DONE | 없음 |
| RT-12 | IN_PROGRESS | DONE | Cluster/Sentinel/mTLS/Mongo TLS 미시험, 운영 provider 아님 |
| OPS-12 | IN_PROGRESS | IN_PROGRESS | release-gate 실행·독립 검토, SUPPORT.md와 후보 SHA 일치 |

범위 밖 관찰(수정 안 함): APP-10의 다음 증거 "expr-apps/run.mjs는 Verify에서만"은 이제 녹색 Verify 단계 "Run expressiveness consumer apps on PostgreSQL"(success)가 있으므로 다음 정산에서 재평가 대상이다. 독립 원시 증거 검토 조항은 별개다.
