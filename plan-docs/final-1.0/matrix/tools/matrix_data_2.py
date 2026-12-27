# FINAL-17 항목별 판정 데이터(2/3): EXEC, JOB, HTTP, RT.
from matrix_data_1 import I, ITEMS

# ---- EXEC
I("EXEC-01", 2, "{X/extension_abi}(da87735c 최신 실행), {W/extension_abi}, {M/extension_unix}",
  "옵트인(workers 구성). 프레임 ABI는 a1251b5a 이후 976b6c03(알 수 없는 frame 거절)과 spec/extension-abi.frames.json 이 바뀌었다. V2·W2 결과로 재확인 필요. SUPPORT 16행은 아직 'ABI 확정 전(OI-X2)'.")
I("EXEC-02", 2, "{F/lib}(worker 왕복), {X/job_convert_module}, product/tests/sdk-contract-semantics.test.mjs (S)", "DATA-17/18/19와 같은 범위 한정(확장 입출력).")
I("EXEC-03", 2, "{X/exec03_extension_access}(da87735c), {W/exec03_extension_access}, {W/mysql_exec_contracts}", "PostgreSQL은 ctx.data.read/apply/create. 암호화 리소스의 확장 create는 제외.")
I("EXEC-04", 1, "expr-apps orders/target-a·target-b, storefront S1~S4 (V), {V/expr_refs_http}, {V/expr_compose_bundle_http}", "backward-only typed refs, 선언 묶음 안에서만. MySQL은 {W/mysql_exec_contracts}.")
I("EXEC-05", 4, "plan-docs/backend-capability 의 option A 판정(EXEC-05)과 executor 아카이브. CI·main 시험 없음",
  "조건 분기·반복은 제품 기능이 아니라 확장(JS/Python) 코드로 쓴다는 결론으로 DONE. 선언형 분기/반복은 없다.", ov=True)
I("EXEC-06", 2, "exec06 'named rule shared paths' (worker fixture, {W/durable_nested_recovery}, executor 문서 job01-exec06-managed-acceptance)",
  "재사용 단위는 선언 술어/check/invariant와 확장 안의 named rule. 읽기·쓰기·job 세 경로에서 같은 규칙을 한 번만 쓰는 시험의 CI 위치는 확인 필요.")
I("EXEC-07", 7, "plan-docs/backend-capability/exec07-detailed-transaction-native-2026-12-25.md (executor), 기존 원자 쓰기 시험 {V/write_isolation}",
  "savepoint·전파·격리 수준 선택은 제공하지 않기로 했다(단일 원자성 원칙). DONE은 '비교 결과 제외'다.", ov=True)
I("EXEC-08", 2, "{X/exec08_error_classes}(da87735c), {W/exec08_error_classes}, {W/ctx_deadline}", "WIRE.EXTENSION_REJECTED 등 업무 거절/인프라 오류 구분. 읽기·쓰기·job 공통.")
I("EXEC-09", 2, "{W/shared_extension_module_two_apps}, {W/job_nested_module_pin}, {X/job_convert_module}", "두 앱 공유와 accepted-version 고정. 전체 의존 그래프 점검은 범위 밖.")
I("EXEC-10", 7, "plan-docs/backend-capability 의 EXEC-10 option A 판정(executor), main 시험 없음",
  "범용 middleware/interceptor는 만들지 않는다. 인증·감사·정책은 서버가 강제하므로 별도 hook 없음.", ov=True)
I("EXEC-11", 2, "{X/job_resource_faults}(cgroup v2, da87735c), {X/job_package_isolation}, {W/ctx_deadline}, macOS {M/extension_lifetime}",
  "Linux Bubblewrap/cgroup 근거는 강하다. macOS Seatbelt 한계는 M(a1251b5a)의 수명·unix 시험까지이고 CPU·메모리 한도는 Linux 전용.")
I("EXEC-12", 2, "{W/job_special_algorithm_isolation}, {W/job_convert_module}", "sandbox 안에서 설치 패키지(numpy 등) 실행. 네트워크·호스트 파일 차단 시험. 설치 단계 네트워크가 필요한 CI 의존.")

# ---- JOB
I("JOB-01", 2, "{W/durable_nested_recovery}(7), {W/durable_multi_instance}, {V/durable_commit_classification}", "PG 정식. MySQL은 {W/mysql_managed_jobs}(기능 빌드).")
I("JOB-02", 2, "L:workflow_signals 6+3 passed, {W/workflow_jobs}, {W/workflow}, {W/mysql_workflows}", "정의에 operation.workflow 선언 필요. 사이클 검출·실패 정책은 시험 이름 수준에서 확인(세부 확인 필요).")
I("JOB-03", 2, "{W/workflow_jobs}, {W/job_claim_order}, {W/job_fairness}", "bounded fan-out/fan-in, 목록 입력 한정.")
I("JOB-04", 2, "L:workflow_signals(wait 신호, 91s 6 passed), {W/workflow_signals}, {W/mysql_workflow_e2e}", "worker를 점유하지 않는 durable wait. 사람 입력 UI는 없음.")
I("JOB-05", 4, "{W/final-flow-approval-restart} (product/tests/final-flow-approval-restart.test.mjs, FINAL-09, T1: 공식 CLI 서비스 + wait 신호 + SIGKILL 재시작. FINAL-09 composed business flows 단계), plan-docs/backend-capability 의 option A 판정",
  "승인·반려·quorum·기한을 위한 제품 primitive는 없다. wait/signal·job 조합으로 앱이 구현하고 그 조합은 재시작을 넘어 실제로 이어짐이 CI에서 확인됐다(담당자 변경·재개 한 시나리오). 체크리스트의 DONE은 '설계 검토 + 패턴'이다.", ov=True)
I("JOB-06", 4, "plan-docs/backend-capability 의 JOB-06 option A 판정(executor 아카이브), main 시험 없음",
  "재사용 가능한 saga/보상 계약이나 엔진은 없다. 확장 코드로 직접 구현. 결제 실패·중복 보상 회귀는 앱 책임.", ov=True)
I("JOB-07", 2, "L:job_effect_faults 1 passed(30s, 실제 worker), {W/job_effect_faults}, {V/jobs_cli}, {W/job_breaker}", "unknown 효과는 자동 재전송 금지, 운영자 settle/redrive. 외부 provider는 loopback fake.")
I("JOB-08", 2, "{W/job_retry}, {W/jobs}, {W/outbox}, {V/jobs_cli}, {W/job_breaker}", "")
I("JOB-09", 2, "{W/triggers}(스케줄·서명 webhook이 서비스 주체로 job 실행), aip-execution events/jobs 달력 단위 시험 {V/lib}", "cron/DST 규칙은 라이브러리 단위 시험, 두 프로세스 durable Store는 executor 기록.")
I("JOB-10", 2, "{W/outbox}, {W/event_resume}, {W/stream}, executor 문서 job10-message-delivery", "at-least-once와 소비자 dedupe 한정. 순서 보장은 제외(E09).")
I("JOB-11", 3, "{K/brokers}{K/brokers_live}{K/brokers_tls_live}(da87735c 최신 실행 성공, 실제 Kafka·RabbitMQ 컨테이너)",
  "external-brokers 기능은 출시 묶음에서 제외돼 있다. 기본 설치에는 없고 기능 빌드에서만 동작.")
I("JOB-12", 2, "L:job_queues 2+4 passed, {W/job_queues}, {W/job_fairness}, {W/job_claim_order}, {W/durable_multi_instance}", "우선순위·공정 claim·queue별 worker pool. MySQL은 기능 빌드.")

# ---- HTTP
I("HTTP-01", 5, "plan-docs/backend-capability/http01-* 의 FastAPI 게이트웨이 fixture(executor), main CI 편입 없음",
  "외부 REST 라우트 매핑은 제품 기능이 아니라 게이트웨이 앱을 앞에 두는 방식으로 DONE. 제품 라우트 아님.", ov=True)
I("HTTP-02", 5, "plan-docs/backend-capability 의 응답 어댑터 fixture(executor)", "외부 응답 형태 변환은 게이트웨이 책임.", ov=True)
I("HTTP-03", 5, "executor 아카이브(python-multipart 게이트웨이), 제품 쪽 업로드는 서명 객체 경로(F07)", "multipart/binary 입력은 서버가 받지 않고 외부 게이트웨이가 변환한다.", ov=True)
I("HTTP-04", 2, "{W/integrations_stream}(9), {W/egress_limit}(5), egress_broker", "PostgreSQL 한정, 실제 외부 provider 없음(loopback fake). MySQL 스트림 미지원.")
I("HTTP-05", 2, "{W/operation_stream}(21), {W/stream_operation}, {W/stream}, {W/stream_codegen}", "PostgreSQL 한정. TS/Python SDK 소비는 FakeServer 시험이 섞여 있어 제품 경로 SDK 근거는 TS 쪽만 확인(세부 확인 필요).")
I("HTTP-06", 2, "{U/user_oauth}, {U/oauth_cli}, Keycloak 26 실제 컨테이너(da87735c 성공), {W/mysql_user_oauth_jobs}", "S256·nonce·refresh 회전·revoke. 상용 IdP 계정은 없음.")
I("HTTP-07", 5, "executor 아카이브(OpenAPI 생성 fixture), main 시험 없음", "제품이 OpenAPI를 생성하지 않는다. 외부 게이트웨이/스크립트 조합.", ov=True)
I("HTTP-08", 7, "gRPC deferred 결정(체크리스트), 시험 없음", "필요 사례가 확인되지 않아 종료. 의도적 제외.", ov=True)
I("HTTP-09", 6, "L:provider_modules 5 passed (aip-service 라이브러리, 합성 provider), {W/provider_modules}",
  "결제 모듈(checkout·콜백·환불·대사)은 합성(loopback) provider만 상대로 시험했다. 실제 PSP 어댑터와 인증 시험은 없다. 모듈은 앱이 worker 디렉터리에 복사하는 파일이다. mock provider 근거는 제품 runtime 검증으로 세지 않는다.", ov=True)
I("HTTP-10", 2, "{W/provider_modules}, {W/job_provider}, product/modules/tests/modules.test.mjs·test_modules.py (W, AIP_MAILPIT_URL 설정 시 실제 Mailpit 수신함에 전달)",
  "메일 모듈만 실제 SMTP 수신함(Mailpit)까지 확인한다. SMS·푸시 모듈은 있으나 합성 provider로만 시험했고 'product/MANAGED-EXECUTION.md'도 실제 제공자 증명이 없다고 적는다(그 부분은 6). 모듈은 제품 코어가 아니라 앱이 worker 디렉터리에 복사하는 파일이다.", ov=True)
I("HTTP-11", 2, "{W/integrations}(26), {W/integrations_dns_refresh}(6), {W/egress_limit}(5), {W/job_breaker}", "DNS 변경·redirect 비추종·응답 상한·breaker. 목적지는 loopback fake 서버이지만 시험 대상은 제품의 아웃바운드 클라이언트다.")
I("HTTP-12", 2, "{W/webhook_lifecycle}{W/webhook_rotation}{W/webhook_subscriptions}{W/outbound_webhook}, {W/mysql_webhooks}", "서명 검증·rotation·구독 폐기. provider별 차이(Stripe 등)는 확인 필요.")

# ---- RT
I("RT-01", 1, "{V/realtime}{V/data_subscription}{V/browser_websocket}, {V/socketio_transport}(실제 클라이언트는 ignored), product/tests/sdk-compatibility-reads.test.ts (F)",
  "snapshot/changed SSE·WS 읽기 구독. Python SDK SSE/WS 시험은 FakeServer 기반이라 Python 쪽 제품 경로 근거는 약하다.")
I("RT-02", 2, "L:event_resume 1 passed(6.6s, node 클라이언트), {W/event_resume}", "이벤트 cursor resume. 읽기 구독 재연결은 RT-01.")
I("RT-03", 4, "{V/data_subscription}(소유자 스트림), executor 2-서비스 fixture(option A, CI 아님)",
  "조직/방 단위 채널 ACL은 제품에 없다. 멤버십 테이블+읽기 구독을 앱이 조합. 다중 인스턴스 전달은 executor 근거.", ov=True)
I("RT-04", 4, "{V/realtime}, executor 대화 fixture", "send/receive는 create+구독으로 조합. presence/typing은 구현이 없다(수용 문구에 있음).", ov=True)
I("RT-05", 2, "{W/file_policy}, {W/file_scan}(실제 ClamAV, EICAR 거절), {W/mysql_file_scan}", "ClamAV는 선택 구성. ignored 시험이라 Verify에는 안 돈다.")
I("RT-06", 2, "{X/job_convert_module}(da87735c), {W/job_convert_module}, {X/job_resource_faults}", "libjpeg/libwebp/PDF 변환을 sandbox job으로. 실패 입력 격리.")
I("RT-07", 5, "executor 샘플(CSV/XLSX 외부 변환), 20k행 원본 기록 유실", "제품에 CSV/Excel import·export 기능은 없다. 외부 변환기+API 조합. 수용 문구(대량·formula injection)의 회귀 근거가 main에 없다.", ov=True)
I("RT-08", 3, "{B/object_ledger_scan_minio}, {B/provider_probe_minio}(MinIO), fake-gcs (object-storage run 52064084206 @da87735c: 시험은 통과, workflow는 git diff --check 공백 검사에서 실패)",
  "BLOCKED_ENV. 실제 AWS S3/GCS 없음. MinIO·fake-gcs 호환성만. 시험 다수가 #[ignore]라 object-storage workflow에서만 돈다.")
I("RT-09", 3, "{B/object_ledger}(53), {B/object_ledger_s3}, {B/object_ledger_scan_minio}", "ledger는 PG, 저장소는 MinIO 한정. hard quota 주장 금지(체크리스트).")
I("RT-10", 2, "{V/rag_engine}{V/rag_pg_store}{V/rag_providers}, {V/rag_transport}", "PG 벡터 저장소+합성 embedding provider. 실제 provider 비용·장애 근거는 없다.")
I("RT-11", 6, "{W/operation_stream}(model 모듈), 로컬 mock model provider", "mock model provider만. 실제 vendor 호출·과금 근거 없음. 사용량은 합성 값.", ov=True)
I("RT-12", 3, "{N/redis_acl_user}{N/redis_tls}{N/mongo_replica_set_retry}(da87735c 성공, ignored 시험을 해당 workflow에서만 실행)", "Redis/Mongo 실제 서비스 한정. DB 간 원자성 주장 금지. mysql 빌드와 함께만.")
I("RT-13", 3, "{D/mysql_write_http}(24){D/mysql_jobs}(32){D/mysql_auth_sessions}, {W/mysql_managed_jobs}", "MySQL 8.4 기능 빌드만, 기본 출시 묶음 밖. MariaDB 서비스 주장 없음.")
I("RT-14", 7, "other-DB adapter deferred 결정", "PostgreSQL·MySQL 외 어댑터는 의도적으로 지원하지 않는다.", ov=True)
