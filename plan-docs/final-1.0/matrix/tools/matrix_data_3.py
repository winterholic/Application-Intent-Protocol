# FINAL-17 항목별 판정 데이터(3/3): OPS, DX, APP.
from matrix_data_1 import I, ITEMS

# ---- OPS
I("OPS-01", 2, "L:rollout_http 2 passed, {O/rollout_http}, {O/rollout_cli}, product/tests/compat-coexistence.test.mjs (O 성공)",
  "운영자 manifest(`compat-plan`)가 있어야 인접 버전 공존. MySQL은 {O/mysql_rollout_gates}(기능 빌드).")
I("OPS-02", 1, "spikes/spike-v5-sdk/tests/legacy_fingerprint_golden.rs·canonical_golden.rs, {V/conformance}, product/tests/sdk-semantic-e2e (S)",
  "a1251b5a 이후 4f929d82(FINAL-01)가 canonical contract 모델을 추가했다. golden이 바뀌었으므로 V2 결과가 현재 SHA 근거다.")
I("OPS-03", 2, "L:mid_ddl_interruption 1 passed(--ignored, 200만 행, 중단 후 재시도 무손실), L:large_backfill 2 passed(--ignored), {V/online_backfill}{V/backfill_chunks}",
  "대량·중단 시험 2개는 어느 CI workflow에도 편입되지 않고 수동 실행뿐이다(L만 근거). 무중단 범위는 PostgreSQL, 대형 테이블 보장은 SUPPORT 15행이 범위 밖으로 선언.")
I("OPS-04", 2, "product/tests/upgrade-drill.test.mjs (V), {W/encrypted_backup_restore}, {V/execution_upgrade}",
  "자동 역방향 migration은 없고 복구는 백업 복원뿐(SUPPORT 15행). 복원 drill의 실DB 근거는 upgrade-drill.")
I("OPS-05", 2, "{V/adopt}{V/adopt_cells}{V/adoption_flow}, {D/mysql_adoption_flow}", "PostgreSQL 기존 DB 채택(공유 PK/UUID/drift fence). MySQL은 기능 빌드.")
I("OPS-06", 1, "product/tests/sdk-parity-matrix.test.mjs·sdk-parity-wire.test.mjs (O sdk-parity job 성공), product/tests/sdk_parity_driver.py", "TS/Python 모두 실제 서버 대비. Python 단위 시험 대부분은 FakeServer라 parity 전용 driver만 제품 경로.")
I("OPS-07", 2, "{W/otlp}(11), {V/trace_propagation}, {W/metrics}, {W/audit_trace}", "OTLP는 구성해야 켜진다. 실제 collector는 소유한 mock이며 production collector 근거 없음.")
I("OPS-08", 6, "plan-docs/backend-capability/ops08-operations-sample/ (대시보드·알림 JSON/YAML 샘플)", "샘플 파일만 있다. Grafana·Prometheus에 올려 지표가 나오는지 실행한 근거가 없다. SUPPORT 18행은 '대시보드와 SLO는 제공하지 않는다'.", ov=True)
I("OPS-09", 6, "장시간 soak run 52049899940 (@df441144, in_progress), ops-gaps 52053737048 의 toxiproxy 분할 단계 실패(A4)", "IN_PROGRESS. 짧은 soak(30~150초)만 성공했고 부하·분할·누수 목표 달성 근거가 없다.")
I("OPS-10", 6, "{M/service_flow}(macOS 성공), product/tests/platform-install-upgrade.test.mjs (O 성공)", "IN_PROGRESS. 릴리스 아카이브/컨테이너 설치 근거 없음. Windows 미지원.")
I("OPS-11", 1, "{W/rate_policy_config}, {W/secrets_vault}, encryption gate 거절 시험, {D/mysql_capability_gate}", "잘못된 설정 fail-closed는 시험. Feature flag는 일반 기능이 아니라 rollout gate 한정(I06).")
I("OPS-12", 6, "product/SUPPORT.md 재정렬 헤더(a1251b5a), 이 감사", "IN_PROGRESS. 지원표와 실제 근거 SHA의 일치는 이 감사 이전에 입증되지 않았다.")

# ---- DX
I("DX-01", 1, "{V/capabilities_declarations}{V/capabilities_protocol}{V/public_catalog}, product/tests/public-declarations-parity.test.mjs (S)", "")
I("DX-02", 1, "product/tests/public-declarations-parity.test.mjs, sdk-semantic-e2e (S): CLI/HTTP/TS/Python 공개 선언 동일", "")
I("DX-03", 1, "crates/aip-cli/tests/help_commands.rs 및 binding_generation_tests 단위 시험 (V)", "정적 설명이며 실행·인가 결과가 아니다. 비용 추정은 planner 기반 추정치.")
I("DX-04", 1, "crates/aip-cli/tests/diff.rs (V)", "operator-only advisory. 실제 migration plan과의 비교는 확인 필요.")
I("DX-05", 1, "spikes/spike-v11-dev-checks/tests/* (V)", "필수 보안 검사는 끌 수 없음을 시험. 비용 추정과 실제 비용 구분.")
I("DX-06", 6, "plan-docs/backend-capability 의 dx06 분석 기록(앱 2개 비교)", "탐지 도구가 제품에 있는지 확인되지 않음. 보고서 수준(CANDIDATE_OR_TOOL_ONLY).", ov=True)
I("DX-07", 6, "product/tests/author-loop.test.mjs(S: harness), plan-docs/backend-capability/dxgap-evidence/author-loop-*.json (12회 기록)",
  "harness는 CI에서 돌지만 에이전트 실행 12회는 기록물이다. 토큰은 Agent 도구 subagent_tokens 합계뿐(입출력 구분 없음), 정답 가림은 지시이며 강제가 아니다.", ov=True)
I("DX-08", 6, "product/tests/templates.test.mjs, fresh-checkout.test.mjs (S)", "IN_PROGRESS. 독립 사람 walkthrough 부재. 템플릿 자동 시험만.")

# ---- APP
I("APP-01", 1, "expr-apps community/ts 13, community/py 3 (V), 로컬 L:expr-apps 92 PASS 0 FAIL",
  "대표 fixture 수용이다. 원 Merrivoo의 게스트 티켓·선물 점수·북마크·잠금 등은 구현하지 않았다(app01 문서가 'not a port' 명시). 수용 문구의 '기존 동작 비교'는 미충족.", ov=True)
I("APP-02", 3, "crates/aip-cli/tests/mysql_facereview_*(10여 개, W/D), FaceReview 브라우저 여정 (V verify.sh)", "FaceReview 이식은 MySQL 기능 빌드. 기존 데이터 이관·실제 범위 밖 흐름은 분리 기록. PG 기본 경로 이식 근거는 아님.")
I("APP-03", 1, "expr-apps storefront/ts 16, orders/ts 9, orders/target-a 9, target-b 7 (V)", "결제는 내부 장부와 payload 일치까지이고 PSP 연동·환불·정산은 시나리오에 없다. 수용 문구(환불/정산/통계)는 일부 미충족.", ov=True)
I("APP-04", 1, "expr-apps saas/ts 17, saas/py 7, teamdocs/ts 11 (V)", "승인 흐름(JOB-05)은 제품 primitive가 아니다. 멀티테넌트는 SEC-02 옵트인.")
I("APP-05", 6, "executor 아카이브(stock-gosu 유형 fixture), main 시험 없음", "주기 수집·시계열·검색 시나리오는 CI에서 돌지 않는다. 확인 필요.", ov=True)
I("APP-06", 6, "executor 아카이브(따까리 유형 fixture), main 시험 없음", "AI streaming·RAG·세션은 각 항목(HTTP-05, RT-10, RT-11)의 근거를 합친 것이다. 결합 시나리오의 CI 근거 없음.", ov=True)
I("APP-07", 4, "executor 대화 fixture, 제품 구독 {V/data_subscription}", "presence/typing/방 권한은 제품에 없음(RT-03/04). 앱이 조합.", ov=True)
I("APP-08", 2, "{X/job_convert_module}, {W/job_convert_module}, {W/file_scan}", "업무 resource 없이 변환·검사 job 사용. 관리형 계약·비용·권한 유지는 job 경로 시험.")
I("APP-09", 6, "plan-docs/backend-capability 의 app09 측정 문서", "코드량 비교 문서. 실행으로 재현되는 시험 아님.", ov=True)
I("APP-10", 6, "expr-apps 92 PASS(L), V의 expressiveness 단계 성공", "IN_PROGRESS. 독립 교차 리뷰 부재.")
I("APP-11", 6, "app11-final-*-2026-12-25.csv (스냅샷)", "12-25 스냅샷이라 이후 DONE 변경(SEC-06/07 등)이 반영 안 됨. 이 문서가 대체한다.", ov=True)
