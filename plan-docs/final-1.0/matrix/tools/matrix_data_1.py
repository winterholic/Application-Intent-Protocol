# FINAL-17 항목별 판정 데이터(1/3): G, DATA, SEC.
# 필드: id, 분류(1~8), 근거(자리표시자 {실행키/시험이름}은 생성기가 CI 로그 색인으로 치환), 주의, 과장 여부(True면 재분류·범위 과장 목록에 오른다)
# 근거 표기: 실행키는 matrix 문서 머리의 "실행 목록"을 본다. L: 은 이 감사에서 직접 돌린 로컬 실행이다.
ITEMS = []
def I(id, cls, ev, cav="", ov=False, sub=""):
    ITEMS.append(dict(id=id, cls=cls, ev=ev, cav=cav, ov=ov, sub=sub))

# ---- G: 기준선·프로세스 항목. 런타임 기능이 아니므로 "그 문서가 말하는 검사가 지금 돌고 통과하는가"로 판정한다.
I("G-01", 1, "plan-docs/backend-capability/check-crosswalk.test.mjs, status-report.test.mjs (CI V에서 실행, L:로컬 5/5·5/5 통과)",
  "프로세스 항목. 105→126 교차표 검사만 보증한다. 제품 기능 근거가 아니다.", sub="프로세스")
I("G-02", 1, "Verify run 52053734922 @a1251b5a 성공(core 단계, 결과 줄 3575 중 ok 3522 ignored 52 FAILED 1=의도된 변이 대조)",
  "고정 SHA a1251b5a 한정. 이후 main이 바뀌었으므로 현재 SHA 값은 V2(ed902e76) 결과를 따른다.", sub="프로세스")
I("G-03", 1, "product/tests/package-boundaries.test.mjs, crates/aip-cli/tests/service_boundaries.rs (CI V)",
  "프로세스 항목. PoC와 제품 경로 분리를 검사한다. spike-v* crate는 제품 핵심 의존이라 삭제 대상이 아니다.", sub="프로세스")
I("G-04", 6, "product/SUPPORT.md 와 OPERATIONS.md/SEC-02·SEC-09 문서의 상충을 이 감사가 직접 확인",
  "DONE이지만 문서 간 상충이 남았다: SUPPORT 13행(tenant 제외) 대 SEC-02 구현, 암호화 행 대 OPERATIONS SEC-09, 16행 OI-X2 대 EXEC-01 DONE, 18행 대시보드 없음 대 OPS-08. support-proposal.md 차이 목록 참조.",
  ov=True, sub="프로세스")
I("G-05", 1, "workflow 목록과 run id@SHA를 이 문서 머리에 분리 기록(실패·취소·대기는 통과로 세지 않음)",
  "프로세스 항목. 이 감사가 같은 규칙을 적용했다.", sub="프로세스")
I("G-06", 6, "비교 기준선 문서(plan-docs/backend-capability 의 g06 계열)만 있다. CI·로컬 실행 근거를 찾지 못함",
  "공식 문서 인용 비교표로, 비교 대상 프레임워크 코드를 실제로 돌린 근거는 확인 필요.", ov=True, sub="프로세스")
I("G-07", 6, "plan-docs/backend-capability/{coverage-evidence-report,current-capability-scope-report,g07-capability-measurement}.test.mjs 가 현재 main에서 실패(로컬: 5중 1, 1중 1, 1중 1 실패), CI 어느 workflow에도 편입되지 않음",
  "측정 자동화가 DONE이지만 그 시험이 최신 체크리스트와 어긋나 실패한다(스냅샷이 12-25 기준). 자동 검출이 기능하지 않는다.", ov=True, sub="프로세스")

# ---- DATA
I("DATA-01", 1, "L:final17-aggregate-probe(aip 바이너리+PG17, avg=2.12 가 SQL oracle과 일치), 엔진 {V/aggregate_extended}{F/aggregate_extended}",
  "groupKey가 있는 집계 한정, MySQL 미지원. 제품 경로 회귀 시험은 CI에 없다(탐침만). service_flow의 avg 거절은 groupKey 없는 정의의 거절이다.")
I("DATA-02", 1, "L:final17-aggregate-probe(countDistinct=2, oracle 일치), {V/aggregate_extended}{F/aggregate_extended}",
  "CI에는 엔진 수준(T3) 시험만. 제품 HTTP 회귀는 탐침만.")
I("DATA-03", 1, "L:final17-aggregate-probe(sumProduct=8.5750, oracle 일치), {V/aggregate_sum_product}{F/aggregate_sum_product}",
  "PostgreSQL 한정(MySQL 미지원). CI에는 엔진 수준 시험만.")
I("DATA-04", 1, "L:final17-report-probe(값+월 다중 그룹, NULL 그룹, 합계 정렬이 oracle과 일치), {V/grouped_report}{V/grouped_report_read}",
  "옵트인 선언(expose report), PostgreSQL 한정. CI에는 핸들러/엔진 수준 시험만(T3).")
I("DATA-05", 1, "L:final17-report-probe(1월 31일 23:30Z 행이 1월 버킷으로 들어감), {F/grouped_report}",
  "UTC 월/주/일 버킷만 구현. 수용 문구의 '타임존 경계'는 호출자 지정 업무 타임존이 없어 미충족(체크리스트 12-09가 스스로 인정). 업무 타임존이 필요하면 확장 후처리.", ov=True)
I("DATA-06", 1, "L:final17-report-probe(sumDesc 정렬·limit), {V/grouped_report}",
  "정렬은 합계 내림차순 등 허용 목록 한정, 보고서에 페이지(cursor)는 없고 limit만. HAVING은 최소 건수(minCount) 한정.")
I("DATA-07", 1, "{S/semantic-definition-matrix}: Decimal-sum, Int-min-per-group(제품 경로, CI S 통과), {V/aggregate_extended}",
  "Decimal min/max·sum 제품 경로 근거는 S(d16c4b9a). 현재 SHA 재실행은 S2 결과를 따른다.")
I("DATA-08", 1, "product/tests/semantic-definition-matrix.test.mjs 의 relation null predicate 항목(S), spikes/spike-v2-read/tests/ref_filter_visibility.rs (V)",
  "숨겨진 관계가 필터 oracle이 되지 않는 검사는 엔진 수준(T3). 제품 경로는 NULL 술어까지.")
I("DATA-09", 1, "semantic-definition-matrix 의 relation sort + cursor 항목(S), expr-apps saas cursor-pagination-with-filter-and-sort (V)", "")
I("DATA-10", 1, "expr-apps saas one-to-many-traverse-and-aggregate-count, teamdocs D7 (V); {V/nested_traverse}",
  "2~3단계 깊이의 정책 상속은 엔진 수준 시험만(T3).")
I("DATA-11", 1, "L:final17-read-probe(NULL 경계가 섞인 cursor 전체 순회가 정렬 oracle과 같음), {V/nullable_cursor}{F/nullable_cursor}",
  "nullableCursor는 정의에서 명시해야 연다. CI에는 엔진 수준 시험만(탐침은 CI 미편입).")
I("DATA-12", 1, "L:final17-read-probe(filterTree 중첩 AND/OR/NOT 결과가 SQL oracle과 같음), {V/filter_tree}{F/filter_tree}",
  "booleanFilter 예산을 정의에서 열어야 한다. CI에는 엔진 수준 시험만(탐침은 CI 미편입).")
I("DATA-13", 1, "L:final17-read-probe(fullText 결과), semantic-definition-matrix 의 fullText 항목(S), {V/full_text}",
  "PostgreSQL tsvector 한정. 언어·랭킹 선택은 확인 필요.")
I("DATA-14", 1, "L:final17-read-probe(rank/sum window 결과 확인), L:window_read(1 passed, 핸들러 수준), mysql_window_read (D)",
  "PostgreSQL·MySQL 8. 윈도 계산은 정책 통과 행 위에서만. 일반 SQL window는 아님(선언된 projection 한정).")
I("DATA-15", 7, "plan-docs/backend-capability/data-security-decision-review-2026-12-08.md (설계 검토). 기능 근거는 DATA-04/08의 declared report·correlated EXISTS 재사용",
  "일반 서브쿼리·CTE는 제공하지 않고 두 사례를 기존 기능으로 조합하는 것으로 DONE 처리됐다. 기능이 아니라 의도적 제외다.", ov=True)
I("DATA-16", 1, "{V/expr_arith_http}{V/expr_arith}{V/expr_compose_bundle_http}, expr-apps (V)",
  "typed 산술식(0 나누기·overflow·반올림)은 엔진과 HTTP 모두 시험. 시간 산술 일반화는 아님.")
I("DATA-17", 2, "{F/lib}(worker 왕복), product/tests/sdk-contract-semantics.test.mjs (S), python_sdk_test.py (FakeServer)",
  "확장 입출력·operation output의 List 한정. 저장 필드 배열은 구현하지 않았다(SUPPORT 2행: 저장 필드에 Float·Int64 없음). 수용 문장은 '배열 타입'이라 저장 타입까지 읽힌다.", ov=True)
I("DATA-18", 2, "{F/lib}(worker 왕복), semantic-definition-matrix(S)",
  "확장 입출력 한정 구조화 객체. 저장 필드 중첩 객체는 Json으로만.", ov=True)
I("DATA-19", 2, "product/tests/sdk-contract-semantics.test.mjs (S, Float·Int64 wire), {F/lib}",
  "확장 I/O와 operation output 한정 Float·Int64. 저장 필드 Float·Int64는 없다. 공식 지원 판정은 SUPPORT가 그대로 유지.", ov=True)
I("DATA-20", 1, "expr-apps orders/target-a A1~A5, storefront S1~S4 (V), {V/bundle_http}, {V/expr_bundle_lock_order_http}",
  "원자 묶음(bundle/compose)이 전부이며 항목별 부분 성공·벡터화 create는 없다(체크리스트가 명시).")
I("DATA-21", 1, "L:final17-upsert-probe(24 동시 요청 → 1행, hits=15=성공-1, 타 주체는 MISSING_TARGET), L:upsert_public(1 passed, 핸들러 수준), mysql_upsert_http (D)",
  "CI의 제품 경로 근거는 호환 공존 시험 일부뿐이고 upsert 자체의 HTTP 회귀는 핸들러 수준(T3). 탐침은 CI 미편입. 한 행에 동시 요청이 몰리면 재시도 가능한 WIRE.CONFLICT가 나온다(클라이언트 재시도 필요).")
I("DATA-22", 7, "L:server_cache_none(1 passed), {V/no_server_cache}",
  "서버 결과 캐시가 없다는 설계로 RESOLVED_BY_DESIGN. SDK 로컬 캐시는 별개. 기능이 아니라 의도적 제외.")
I("DATA-23", 1, "{V/value_boundary}{V/scalar_email_date}, product/tests/sdk-contract-semantics.test.mjs (S)",
  "공통 경계값·정규화(Time/Date/Decimal)만. 자동 trim·Unicode 정규화·이메일 정규화는 없다.")
I("DATA-24", 6, "{V/diagnostics}historical application-specific planner trial retired, 정의 수준 index 조언(DX-05 dev-checks)",
  "수용 문장은 '실제 DB 측정'이지만 근거는 정의 기반 조언과 EXPLAIN 시험까지다(체크리스트가 '라이브 advisor 아님'이라 적음). 실 부하 측정 근거는 확인 필요.", ov=True)

# ---- SEC
I("SEC-01", 1, "L:service_flow 4 passed(service_policy_public_count, service_check_public_count, service_policy_aggregate_noninterference, service_policy_caller_filter; 실제 aip 바이너리+HTTP+PG17), {V/service_flow}", "")
I("SEC-02", 2, "L:tenancy_http 22 passed(spike-v6, HTTP 서버+PG17), {W/tenancy_http}, {W/tenancy_surfaces_http}, product/tests/sdk-tenant.test.ts (W)",
  "`aip service tenancy enable`(마이그레이션 역할)과 runtime 역할 BYPASSRLS 금지가 필요한 옵트인. MySQL은 {D/mysql_tenancy_http}(기능 빌드). SUPPORT.md 13행은 아직 '제외, 구현 없음'이라 상충.")
I("SEC-03", 1, "expr-apps teamdocs D1~D10(멤버십 폐기·강등·다중 조직, V), saas role-negatives, community moderation-hide-restore",
  "범용 RBAC 엔진이 아니라 재사용 가능한 `access` 선언 술어. 근거는 대표 앱 시나리오(T1)이고 SEC-03 전용 시험 이름은 없다.")
I("SEC-04", 1, "L:tenancy_http, expr-apps storefront S10(직접 create로 합계·상태 위조 불가), {V/create_ref_visibility}, {V/foreign_key_refusal}",
  "SEC-04 전용 HTTP 시험은 sec04 문서의 실행 기록(executor)이고 CI 편입 여부는 확인 필요.")
I("SEC-05", 1, "L:principal_lease 2 passed(spike-v3-write), L:tenancy_http, {W/principal_lease}, mysql_lease_http (D)",
  "lease 예산·재인가는 쓰기 엔진 수준 시험과 HTTP 수준을 함께 확인했다.")
I("SEC-06", 5, "plan-docs/backend-capability/sec06-real-idp-machine-grant-2026-12-25.md, sec06-machine-jwt-native-2026-12-25.md (executor 기록물, CI 아님), crates/aip-auth/tests/jwt.rs (V)",
  "DONE의 의미는 '외부 IdP client_credentials JWT로 기계 인증'이다. 제품이 API key를 발급·회전·폐기하는 기능은 없다(체크리스트가 '네이티브 일반 API-key 발급 아님'이라 명시). 외부 IdP 조합 필요. 실 Keycloak 증거는 executor 기록이라 현재 SHA CI 근거가 없다.", ov=True)
I("SEC-07", 2, "L:delegation_http 1 passed, {W/delegation_http}, {W/delegation_cli}, product/tests/sdk-on-behalf-of.test.ts (F)",
  "관리자 대리 접근은 서비스 구성 옵트인. MySQL은 읽기 경로만(mysql_read_http).")
I("SEC-08", 1, "crates/aip-auth/tests/jwt.rs, crates/aip-auth/tests/durable.rs ({V/lib} 포함), {W/lib}",
  "외부 IdP 호환은 JWT/JWKS 검증(issuer·audience·kid 회전·fail-closed)까지다. 실제 상용 OIDC 계정 연동은 없다. Keycloak 실제 provider 근거는 HTTP-06(U)에 있다.")
I("SEC-09", 2, "{W/encryption_e2e}{W/encryption_runtime_test}{W/encryption_rekey}, product/tests/encryption-served.test.mjs (W)",
  "옵트인 필드 암호화. PostgreSQL 관리형 경로 한정. MySQL은 거절 시험({D/encryption_mysql_refusal}). 클라우드 KMS 어댑터 없음. owner scope·확장 create는 제외. SUPPORT 표의 '게이트 닫힘' 서술과 불일치.")
I("SEC-10", 3, "{W/secrets_vault}(실제 Vault dev server 4개, 이 중 CI V에서는 ignored)",
  "Vault 호환 provider 한정(클라우드 KMS 범위 밖). 시험이 #[ignore]라 Verify가 아니라 Linux worker jobs에서만 돈다.")
I("SEC-11", 1, "{W/audit_scope}{W/audit_trace}{W/audit_cli}, {V/audit_create}",
  "감사 범위(append-only, trace id 열)는 spike-v6 서버와 CLI 시험. d64e794c 이후 spike-v6 tenancy/privacy 소스가 바뀌어 W(df1a56f9)가 재확인.")
I("SEC-12", 1, "L:rate_limit 10 passed(aip-execution), {W/rate_limit}, {W/rate_policy_config}, {W/egress_limit}",
  "속도 제한은 aip-execution 라이브러리 시험 + 설정 거절 시험. 다중 노드 공유 한도는 확인 필요.")
I("SEC-13", 2, "L:privacy_http 12 passed 1 ignored(--skip verification_paths_), {W/privacy_http}, privacy_cli",
  "옵트인(privacy 설치). 실제 SMS/메일 provider 없이 서명 gateway + Mailpit만. 타이밍 측정은 같은 호스트. MySQL은 거절.")
I("SEC-14", 2, "L:privacy_http, {W/privacy_http}{W/consent_gate}, {B/privacy_http}(MinIO 객체 삭제)",
  "동의·삭제 옵트인. MySQL은 거절(privacy_mysql_refusal).")
