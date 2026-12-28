# 원장 정산 2차: SEC-11, SEC-13, JOB-12 (2026-12-27, claude)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

대상: 1차 정산([ledger-reconcile-2026-12-27-claude.md](ledger-reconcile-2026-12-27-claude.md)) 뒤에도 IN_PROGRESS였던 11행 중 새 증거(`5c25ce59`, `828dc5f9`, `d64e794c`, 증거 문서 `a48f058f`의 [res3-gaps](res3-gaps-2026-12-27-claude.md))가 생긴 3행, 그리고 SEC-02 tenant 작업([ten2-gaps](ten2-gaps-2026-12-27-claude.md), `35826a04`..`7f529790`)이 열린 행을 바꾸는지 여부. 정산 전 113 DONE / 11 IN_PROGRESS, 정산 후 **116 DONE / 1 RESOLVED_BY_DESIGN / 8 IN_PROGRESS / 1 BLOCKED_ENV** (`node plan-docs/backend-capability/status-report.mjs`). RELEASE_BLOCKED 그대로.

기준은 1차와 같다. 행의 수용 문장만 기준이고, 조항마다 main에 있는 시험과 그것을 실행해 성공한 GitHub-hosted Linux run을 요구한다. `Verify`는 증거로 쓰지 않는다. 확인한 것: 인용한 커밋 4개와 `7f529790`이 모두 origin/main의 조상이다. run은 `gh run view <id> -R winterholic/Application-Intent-Protocol --json conclusion,headSha`로 직접 확인했다. 인용한 시험 함수 이름이 모두 main 소스에 존재함도 grep으로 확인했다.

## 사용한 CI run

| run id | 워크플로 | headSha | 결론 |
|---|---|---|---|
| 52025037837 | Linux worker jobs | d64e794c | success (`worker-jobs`, `mysql-managed-workers` 전 단계) |
| 52025040428 | Database contracts | d64e794c | success |
| 52025074642 | SDK semantic end-to-end | d64e794c | success |
| 52025077742 | Focused recovery evidence | d64e794c | success |
| 52029883788, 52029886354 | Linux worker jobs, Database contracts | df1a56f9 (ten2) | success |

단계 단위로 확인한 52025037837: "Upgrade an actual pre-trace durable job schema with the product CLI", "Run durable worker, retry, schedule, webhook and outbox jobs", "Run managed workflows ... claim fairness and priority", "SEC-07 delegated access, SEC-13 verification and SEC-14 consent/erase on PostgreSQL", "SEC-13 enumeration timing measurement with slowed control, and delivery through a signed gateway and SMTP into Mailpit", "Upload SEC-13 timing evidence" 및 `mysql-managed-workers`의 MySQL 단계 전부 success.

## 요약

| 항목 | 이전 | 새 판정 | 잔여(수용 밖, 문서화) |
|---|---|---|---|
| SEC-11 | IN_PROGRESS | DONE | MySQL에는 operator 쓰기 명령 자체가 없음 |
| SEC-13 | IN_PROGRESS | DONE | 실제 SMS/e-mail provider 미시험, 같은 호스트 측정 |
| JOB-12 | IN_PROGRESS | DONE | 대기 깊이는 2초 표본 gauge, 클러스터 전체 cap 없음 |
| 나머지 8행 | IN_PROGRESS/BLOCKED_ENV | 변경 없음 | 아래 참조 |

## SEC-11 감사 범위: DONE

수용: 민감 값 redaction, actor/trace/key, rollback 후 허위 기록 방지. 설명: 전이, 확장, job, 보상, 관리자, 외부 효과의 audit 연결. 1차 정산에서 남은 단 하나의 잔여는 "감사 행에 trace 열이 없음"이었다.

- [x] 민감 값 redaction: 1차 증거 `audit_scope`, `audit_create` 유지(52015454136)
- [x] actor, request key: 같은 증거
- [x] rollback 뒤 허위 기록 없음: 같은 증거
- [x] trace id가 감사 행의 열이며 요청/job trace를 담고 OTLP span과 일치: `spikes/spike-v6-transport/tests/audit_trace.rs`(유효 `traceparent` 기록, 생성, 위조·중복 헤더 불신, extension·job 행), 열 변경은 42501로 거절(append-only), 기존 테이블은 제자리 업그레이드. 실행: 52025037837 단계 "SEC-07 ... SEC-13 ... SEC-14 ... on PostgreSQL"과 "Upgrade an actual pre-trace durable job schema", success
- [x] MySQL: `crates/aip-service/tests/mysql_write_http.rs::mysql_audit_rows_carry_the_trace_of_the_request_that_wrote_them`, `crates/aip-migrate/tests/mysql_jobs.rs::mysql_audit_table_made_before_the_trace_column_gains_it_on_adopt`. 실행: Database contracts 52025040428, success
- [x] 관리자 경로: `rekey`, `backfill`이 `via='operator'` 행을 쓴다(`crates/aip-cli/tests/operator_audit_cli.rs` 2개, 감사 테이블 없는 구형이면 `AUDIT_FAILED`로 닫히고 롤백). CI 실행은 worker-jobs 단계(52025037837, success)
- [x] CLI 필터 `audit list --trace-id`, `--via operator`

잔여(수용 밖): MySQL은 `rekey`/`backfill`을 제공하지 않으므로 감사할 operator 쓰기가 없다. 감사 테이블이 없는 배포의 `rekey`는 거절 대신 `audited:false`를 보고한다. operator 이름은 선언값이고 검증된 신원은 함께 기록되는 `dbRole`이다. 결정: `plan-docs/decisions/SEC-11-audit-trace-operator-2026-12-26-claude.md`.

## SEC-13 본인 확인 및 계정 수명: DONE

수용: 목적/주체/대상 바인딩, 만료, 단일 소진, 재전송, 실패 시도 보존, 계정 열거 방지, 외부 발송의 효과 경계 검증, 자체 IdP를 전제하지 않음.

- [x] 바인딩, 만료, 단일 소진, 재전송 예산, 실패 시도 보존, 같은 본문의 열거 방지 응답: 1차 증거 `privacy_http`(52015454136), 이번에도 52025037837에서 success
- [x] 계정 열거 방지의 타이밍 채널 측정(1차의 잔여): CI 전용 단계에서 200 라운드, 쌍별 중앙값 차이의 99% bootstrap 구간(2000 재표본, 고정 seed)이 허용 대역 `max(12 ms, 35%)` 안. 측정값: start 최대 차이 0.10 ms, confirm 0.15 ms. 느려진 실제 경로 대조군(80 ms 주입)은 같은 측정이 81.42 ms 차이로 잡아내고, 주입을 제거하면 통과(`a_slowed_real_path_is_flagged_by_the_same_measurement_and_clears_when_the_slowdown_is_removed`). 증거 artifact `sec13-timing-evidence-52025037837`. 수치는 run의 단계 결과에서 가져온 것이 아니라 res3 문서가 기록한 값이다(artifact 원본은 이번 정산에서 내려받지 않았다, 단계 success만 직접 확인)
- [x] 외부 발송의 효과 경계: 서명된 webhook, 게이트웨이의 서명 검증, SMTP로 Mailpit에 도달, 메일의 코드로 `/verify/confirm` 성공(`a_verification_code_reaches_a_mailbox_over_smtp_and_confirms_and_a_refusing_relay_is_not_a_delivery`). 거절하는 relay는 `UNKNOWN`을 남기고 start 응답은 불변. CI는 `AIP_REQUIRE_MAILPIT=1`이라 Mailpit 부재가 skip이 아니라 실패. 52025037837 success
- [x] 자체 IdP를 전제하지 않음: 기존 JWT/IdP 경로 유지(1차와 동일)

판단 근거: 수용 문장은 "외부 발송의 효과 경계"를 요구하고 실제 provider 계정을 요구하지 않는다. register가 1차에 적은 "authorized real gateway delivery evidence"는 수용 문장 밖의 추가 기대였다. 실제 provider는 금지된 외부/과금 계정이라 시험하지 않았으며, 이것이 수용 문장 자체의 요구였다면 닫지 않았을 것이다(RT-08과 달리 아니다).

잔여(수용 밖): 실제 SMS/e-mail provider의 지연, 율 제한, `webhook-id` 중복 제거, bounce는 증명되지 않았다. 타이밍은 같은 호스트 측정이라 원격 호출자의 네트워크 jitter 해상도는 보이지 않는다(운영 완화는 `min_response_ms` 기본 150). MySQL은 `/verify/*` 어댑터 거절(SEC-14와 같은 경계). 결정: `plan-docs/decisions/SEC-13-timing-delivery-2026-12-26-claude.md`.

## JOB-12 분산 Job 운영: DONE

수용: 다중 worker lease 경쟁/고장/자원 고갈 및 지표. 1차 잔여: 대기 깊이와 lease 경쟁 지표 없음, queue 라우팅과 worker pool 미구현.

- [x] lease 경쟁, 고장(죽은 instance 회수), 자원 고갈(합산 job cap, 우선순위, owner 공정성): 1차 증거 `durable_multi_instance`, `job_claim_order`, `job_fairness`, PostgreSQL과 MySQL 유지
- [x] 지표: `aip_job_queue_depth{queue,state}`, `aip_job_queue_oldest_ready_seconds{queue}`, `aip_job_claims_total{pool,outcome=contended}`, `aip_job_lease_events_total{queue,event=reclaimed|lost}`. 시험: `contended_claims_and_reclaimed_leases_are_reported`(`crates/aip-execution/tests/job_fairness.rs`), `a_lapsed_lease_is_counted_as_lost_for_the_worker_and_reclaimed_by_the_next_claim`(PostgreSQL `job_queues.rs`, MySQL `mysql_managed_jobs.rs`), 서비스 시험이 scrape에서 backlog와 노화를 관찰
- [x] queue 라우팅과 worker pool: `queue` 선언이 다섯 작성 형식에서 하나의 계약(`queue_has_one_contract_in_all_five_forms`, queue 미선언 정의의 digest/facts 불변), 서비스 `job_pools`로 instance를 queue와 cap에 제한(`pools_confine_each_instance_to_its_queue_and_cap_and_the_metrics_say_so`, 두 instance, 최대 동시 수 = cap, 초과 없음), 미선언 queue나 합계 초과 pool은 시작 거절, queue 안에서 우선순위와 공정성 유지(`priority_holds_inside_a_queue`)
- [x] PostgreSQL과 MySQL 양쪽: 위 시험의 MySQL 쌍(`mysql-managed-workers`)
- 실행: Linux worker jobs 52025037837 success(PostgreSQL job, MySQL 단계 전부), 공개 카탈로그와 FEATURE-CATALOG 검사는 SDK semantic 52025074642 success

잔여(수용 밖, 문서화): 깊이는 2초 표본 gauge이고 instance마다 같은 테이블을 표본하므로 대시보드는 `max`로 합산한다. `contended`는 휴리스틱이다. 아무도 서비스하지 않는 queue는 의도적으로 무기한 대기하며 경보 임계값은 부하 측정 전이라 제공하지 않는다. cap은 instance 단위이고 클러스터 전체 cap은 없다. queue 사이 가중치/선점 없음. 결정: `plan-docs/decisions/JOB-12-queue-pools-metrics-2026-12-26-claude.md`.

## SEC-02 tenant 작업(ten2)이 열린 행을 바꾸는가: 아니오

SEC-02는 이미 DONE이다. ten2는 objects, RAG, 실시간, stream, privacy, 파일 mount, trigger의 tenant 결속(PostgreSQL `tenancy_surfaces_http` 17 passed, Linux worker jobs 52029883788)과 MySQL 메시지/trigger/UUID tenant(`mysql_tenancy_uuid_http` 3, Database contracts 52029886354)를 추가해 SEC-02를 강화했을 뿐이다. 열린 8행의 어느 수용 문장도 tenant 경로를 요구하지 않으며 register에도 tenant 잔여가 없다. 같은 SHA의 `Verify` 52029889067은 failure([historical source retired]의 한 단계)이고, 이는 G-02를 계속 열어 둔다. ten2 문서가 스스로 적은 미확인(기존 MySQL UUID 배포의 view 재정의, 정수 tenant `EXISTS`)은 SEC-02 보강 사항이며 열린 행의 근거가 아니다.

## 변경 없는 행

| 행 | 상태 | 이유 |
|---|---|---|
| G-02 | IN_PROGRESS | 어떤 SHA에서도 green `Verify` 없음(df1a56f9의 52029889067도 failure) |
| SEC-01 | IN_PROGRESS | PostgreSQL 숨은 행/caller filter 시험이 green Linux run에서 실행된 증거 없음 |
| RT-12 | IN_PROGRESS | 장애 주입 시험이 green 워크플로에서 실행된 증거 없음 |
| OPS-09 | IN_PROGRESS | 장시간 soak 하니스(`15b544d2`, `d603520e`)는 추가됐으나 수 시간 실행과 누수 추세 run이 인용되지 않음 |
| OPS-10 | IN_PROGRESS | 릴리스 아카이브/컨테이너 설치 증거 없음 |
| OPS-12 | IN_PROGRESS | green `Verify`와 릴리스 게이트 검토 없음 |
| DX-08 | IN_PROGRESS | 독립된 사람의 fresh checkout 확인 없음 |
| APP-10 | IN_PROGRESS | 같은 SHA 전체 매트릭스와 독립 리뷰 없음 |
| RT-08 | BLOCKED_ENV | 실제 AWS S3/GCS 증거 없음 |
