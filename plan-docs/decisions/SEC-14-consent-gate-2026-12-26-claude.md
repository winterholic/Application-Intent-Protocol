# SEC-14 후속: 동의 요구 gate, DB 수준 보호, 외부 object 삭제 설계 결정

상태: 구현됨(PostgreSQL). 승인: 창시자 2026-12-26(권장 설계 구현 승인, 열린 선택은 담당 에이전트가 결정). 원 결정: `SEC-14-consent-personal-data-2026-12-26-claude.md`. 증거: `plan-docs/backend-capability/sec-followups-2026-12-26-claude.md`. 법적 준수를 주장하지 않는다.

## 닫은 간극과 선택

1. 동의를 요구하는 방식: 정의 언어의 정책 술어(`consent(marketing)`)가 아니라 **운영자 선언 gate**로 했다.
   - 술어는 파서·sema·hmap·모든 작성 형식(코드 DSL, TS, Python, H)·read/write/job SQL planner·MySQL 거절·fingerprint 변경을 함께 건드린다. 동의 기록은 인프라 schema에 있고 업무 정의는 그것을 모른다. 모든 정책 평가 경로(읽기 행 필터 포함)에 인프라 JOIN을 넣으면 기존 앱의 SQL과 digest 의미가 달라질 위험이 크다.
   - 운영자 gate는 `aip_consent_required(resource, operation, purpose, version)` 표와 `aip service privacy require-consent`다. 쓰기 transaction이 위임 gate 다음, 전이 판정 전에 행위 계정의 마지막 동의 사건을 읽는다(`spike-v3-write/src/consent_gate.rs`). 정의·fingerprint·생성 바인딩·기존 앱의 facts는 변하지 않는다(선언이 없으면 한 번의 표 조회만 한다).
   - 실패는 닫힌다: actor 없음(서비스 principal, job), 위임 요청(대상 본인의 동의를 grantee 계정으로 확인할 수 없음), 동의 기록 읽기 오류(`WIRE.DB_UNAVAILABLE`, "요구 없음"으로 취급하지 않음), 철회, 다른 버전, 다른 purpose는 모두 거절이다. 코드는 `WIRE.CONSENT_REQUIRED`(authorization, 재시도 없음).
   - 범위 밖(기각 아님, 후속 결정): 읽기 gate, 정의 언어 술어, 동의 만료 기간, 서비스 principal이 대신 동의를 확인하는 방식.
2. DB 수준 보호: `aip_consent_events`의 DELETE·TRUNCATE는 trigger가 `aip.privacy_erase=on`과 그 계정의 열린 erase 요청이 모두 있을 때만 허용한다. 감사 마스킹과 동의 삭제는 `SECURITY DEFINER` 함수(`aip_privacy_erase_consent`, `aip_privacy_redact_audit`, `search_path` 고정, PUBLIC 실행 권한 회수, 열린 요청 id와 actor 일치 필수)가 한다. 문서화된 least-privilege 역할은 `aip_audit`의 UPDATE를 갖지 않으므로 함수 없이는 마스킹이 불가능했는데, 이제 함수 EXECUTE만으로 된다. 가이드 갱신: `product/DATABASE-ROLES.md`.
   - 정직한 한계: 소유자·superuser는 두 조건을 직접 맞출 수 있다. runtime 역할은 자기 계정의 erase 요청을 만들 수 있다(erase route가 본인에게 허용하는 것과 같다). **업무 resource 테이블은 보호하지 않는다.** 응용이 자기 전이로 삭제하고 엔진은 그 테이블의 소유자가 아니므로 "erase 경로만 삭제"는 동의 기록과 감사 행에만 성립한다. 이것이 요청한 보장 중 강제할 수 있는 가장 강한 형태다.
   - 서버는 erase 함수와 `aip_consent_required` 표가 없으면 시작을 거부한다(`privacy enable` 재실행).
3. 외부 object 삭제: 기존 어댑터를 그대로 쓴다. local은 소유 namespace 전체(객체와 staging)를 지우고(`LocalStore::erase_owner`), S3·GCS(HMAC)는 소유 prefix를 나열해 `delete_object`로 지우고 원장의 multipart를 중단한다. 서명 업로드가 아직 유효하면(PENDING PUT, 만료 전) 삭제 뒤에도 객체가 생길 수 있으므로 target을 FAILED(`WIRE.ERASE_UPLOADS_IN_FLIGHT`)로 두고 만료 뒤 재시도로 끝낸다. 객체를 못 찾는데 원장이 있으면 `WIRE.ERASE_EXTERNAL_OBJECTS_UNSUPPORTED`.
4. 시간 기반 열거 방지(SEC-13 후속): `issue()`가 모든 경로에서 같은 문장을 savepoint 안에서 실행하고(숨겨야 하면 롤백), `redeem()`은 부재·잠김·틀림에서 같은 쓰기를 하며, 응답은 `min_response_ms`(기본 150, 최대 2000) 전에 반환하지 않는다. 측정은 교차 배치한 중앙값 비교(허용 오차 max(12ms, 35%))와 일부러 느리게 만든 음성 대조군으로 한다. 한계: 네트워크 지터와 부하가 큰 환경에서는 통계 시험이 불안정할 수 있어 허용 오차를 두었고, 하한이 응답 시간 상한이 아니라 하한임을 문서화했다.
5. MySQL: `privacy` 설정은 MySQL 인프라 gate(`serve`, `adopt`, `principal`)에서 다른 어떤 검사보다 먼저 `PRIVACY_UNSUPPORTED`로 거절한다. 이전에는 PostgreSQL 경로에서만 막혀 MySQL 경로에서는 설정이 무시됐다.

## 호환성

`privacy` 설정이 없거나 요구를 선언하지 않으면 요청 동작이 같다. 이미 `privacy enable`을 한 DB는 서버를 올리기 전에 다시 `enable`해야 한다(함수와 `aip_consent_required`). 새 wire code 하나(`WIRE.CONSENT_REQUIRED`)와 `ERASE_*` 4개가 `spec/wire-errors.md`에 추가됐다. 정의 digest·fingerprint는 바뀌지 않는다.
