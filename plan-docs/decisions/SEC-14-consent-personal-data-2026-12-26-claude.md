# SEC-14 동의와 개인정보 수명주기 (K02) 설계 결정

상태: 구현됨(PostgreSQL). 승인: 창시자 2026-12-26. 증거: `plan-docs/backend-capability/sec14-consent-personal-data-impl-2026-12-26-claude.md`. 이 문서는 법적 준수를 주장하지 않는다. 응용이 자기 정책을 구현할 메커니즘이다.

## 문제

동의 이력, 본인 데이터 내보내기, 삭제 요청이 제품 경로에 없다. 삭제는 특히 업무 행, durable job, 파일, 감사 로그에 흩어져 있어 한 번에 지우면 부분 실패를 숨기기 쉽다.

## 선택한 설계

- 동의: `aip_consent_events`는 append-only다(UPDATE는 trigger가 42501로 거부한다. DELETE는 DB 수준에서 막지 않고 erase 엔진의 `consent` target만 수행한다. 서버 역할이 직접 지우는 것까지는 막지 못하는 한계다). `POST /privacy/consent {purpose, version, action: give|withdraw}`는 설정에 선언된 purpose와 version만 받는다. `POST /privacy/consents`는 호출자 본인의 purpose별 최신 상태를 준다. actor는 요청 본문에서 받지 않고 세션에서만 얻는다.
- 내보내기: `POST /privacy/export`가 호출자 자신의 동의 이력과, 설정된 `export.reads`를 호출자 권한(기존 read 정책, 호출자 actor)으로 실행한 결과를 한 artifact로 저장한다. `POST /privacy/export/get {id}`는 만든 계정만 받을 수 있고, 다른 계정·형식 오류·만료는 모두 `WIRE.NOT_FOUND`다. artifact는 `ttl_secs` 뒤 만료되고 purge가 지운다. 계정당 살아 있는 export는 3개(초과 `WIRE.RATE_LIMITED`).
- 삭제: `POST /privacy/erase {confirm:"erase-my-data"}`는 요청 행과 target 행을 만들고 target마다 순서대로 실행한다. target은 `resource:<Name>`(설정한 disposition: delete, anonymize, retain), `jobs`, `files`, `objects`, `exports`, `verification`, `consent`, `audit`, `account`다. 각 target은 PENDING/DONE/FAILED와 시도 횟수, 안정적인 오류 코드를 가진다. 한 target이 실패하면 나머지는 계속 실행하고, 요청 상태는 FAILED이며 응답은 `complete:false`로 어느 target이 실패했는지 말한다. `aip service privacy erase-retry --request N`은 DONE이 아닌 target만 다시 실행한다. 계정은 성공 여부와 무관하게 요청 시점에 CLOSED가 되어 세션이 끊긴다.
- 정직한 실패: 진행 중인 job이 있으면 `jobs`가 `WIRE.ERASE_JOBS_ACTIVE`로 실패한다(지웠다고 주장하지 않음). 참조 때문에 지울 수 없으면 `WIRE.ERASE_BLOCKED_BY_REFERENCE`. 외부 object store에 원장이 있으면 `WIRE.ERASE_EXTERNAL_OBJECTS_UNSUPPORTED`(원격 삭제는 이번 범위에서 하지 않음). anonymize 대상이 nullable이 아니면 `WIRE.ERASE_ANONYMIZE_INVALID`.
- 감사 로그: 이벤트 뼈대(id, 시각, via, resource, transition, target_id, request_key)는 남기고 before/after 스냅샷을 `{"$erased":{"request":N,"fields":[...]}}`로 대체하며 지운 사람의 actor_id/subject_id를 NULL로 한다(`redacted_at`, `redaction_request` 기록). 이를 위해 audit trigger는 `aip.audit_redaction='on'`일 때에 한해, 뼈대 열이 그대로이고 `redacted_at`이 새로 채워지는 UPDATE만 허용한다. 그 외 UPDATE/DELETE는 기존대로 42501이다.
- 지우는 사람의 numeric actor id는 CLOSED 계정 표지로 `aip_account_state`에 남는다(가명 식별자, 식별 정보 아님, 재사용 방지용).

## 대안과 기각 사유

1. 감사 행 삭제: 감사의 연속성을 깨고 부분 삭제를 감지할 수 없다. 기각. 대신 tombstone으로 사건 존재만 남긴다.
2. 스냅샷 전체 유지: 삭제 요청의 목적을 무력화. 기각.
3. 단일 트랜잭션 삭제: 외부 객체·진행 중 job 때문에 원자적일 수 없고 실패 사유가 사라진다. target별 기록을 선택.
4. 동의를 정책 조건(`require consent`)으로 평가: 새 정책 의미와 fingerprint 변경이 필요. 이번 범위에서 하지 않음(후속 결정 필요).

## 호환성

`privacy` 설정이 없으면 아무것도 바뀌지 않는다. audit 테이블은 `redacted_at`, `redaction_request` 열을 추가로 갖는다(새 DDL과 `ADD COLUMN IF NOT EXISTS` 이행). 이행 전 테이블은 읽기가 계속 되고, `aip service privacy enable`이 열과 trigger를 갱신한다. 기존 정의·digest는 변하지 않는다.

## 보안 고려와 한계

- 모든 route는 호출자 본인에게만 동작하고 위임을 거부한다. export는 호출자의 read 정책을 우회하지 않는다.
- 법적 보존 의무가 있는 데이터는 `retain`으로 선언해야 하며, 선언하지 않은 resource는 erase 대상이 아니다(설정 누락은 운영 책임, 문서화).
- 백업, 로그, 외부 시스템에 복제된 데이터는 범위 밖이다.
- MySQL은 구현하지 않았다(`PRIVACY_UNSUPPORTED`로 시작 거부). 필요하면 별도 결정과 구현이 필요하다.
