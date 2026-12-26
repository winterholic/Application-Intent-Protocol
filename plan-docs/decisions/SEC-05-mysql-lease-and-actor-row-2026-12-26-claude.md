# SEC-05 MySQL principal lease와 actor resource row lease 설계 결정

상태: 구현됨(PostgreSQL과 MySQL). 승인: 창시자 2026-12-26(권장 설계를 새 계약으로 구현). 선행 결정: `SEC-05-principal-lease-2026-12-26-claude.md`(PostgreSQL principal 행 lease). 구현 증거: `plan-docs/backend-capability/secmy-gaps-2026-12-27-claude.md`.

## 문제

1. MySQL 직접 `/apply`와 worker write는 principal 확인이 요청 앞뒤의 관찰뿐이라, 폐기(`enabled=0`, `min_iat` 상승)가 커밋 전에 일어나도 쓰기가 그 뒤에 커밋될 수 있었다.
2. actor가 애플리케이션 resource인 배포(uuid actor, 어댑터가 채택한 외부 actor 테이블)에서는 actor 행 삭제가 principal 행을 건드리지 않는다. 로그인 시 관찰은 삭제를 보지만 진행 중인 쓰기의 커밋은 막지 못했다. 평범한 PostgreSQL actor는 `aip_principals.actor_id`의 FK가 삭제를 막으므로 이 문제가 없다.

## 선택한 설계

1. MySQL 쓰기 transaction은 영수증(`aip_idem`) 기록 전에 `SELECT actor_id, enabled, min_iat FROM <meta>.aip_principals WHERE issuer=? AND subject=? FOR SHARE`를 실행한다. 행이 없거나 actor가 다르거나 비활성이거나 `min_iat`이 토큰과 다르거나 `issued_at < min_iat`이면 `WIRE.UNAUTHENTICATED`로 거절하고 transaction을 롤백한다. 직접 `/apply`(`attempt`)와 worker write의 `commit` 두 경로에 있다. InnoDB의 locking read는 격리 수준과 관계없이 최신 커밋 행을 읽으므로 snapshot 경우가 없고(PostgreSQL처럼 40001 분기가 필요 없다), 이후에 도착한 폐기 UPDATE는 이 transaction이 끝날 때까지 행 잠금에서 기다려 쓰기 뒤로 정렬된다.
2. lease가 영수증 앞에 있으므로 이후 문장은 모두 principal 확인 뒤에 정렬된다. 잠금은 COMMIT까지 유지되며 읽기에는 잠금을 걸지 않는다(읽기는 기존 결과 직전 재검증).
3. actor가 resource인 배포는 같은 위치에서 actor 행도 `FOR SHARE`로 잠근다. PostgreSQL은 `SELECT a.id FROM <actor> a WHERE a.id = $1 FOR SHARE`(uuid actor는 `aip_actor_identities`로 한 단계 매핑), MySQL은 같은 의미의 `SELECT 1 FROM <meta>.<view> WHERE id = ? FOR SHARE`(채택 뷰, uuid는 identity 매핑)다. 행이 없으면 `WIRE.UNAUTHENTICATED`. 이미 커밋된 삭제는 거절하고, 나중 삭제는 쓰기가 끝날 때까지 기다린다. 어떤 actor가 resource인지는 인증기와 같은 규칙(`uuid`이거나 `externalStorage`가 있고 `actorMode != "principal"`)이며 `spike_v3_write::lease::actor_resource(facts)` 한 곳에 있다.
4. `PrincipalLease`(요청 범위 task-local)에 `actor_resource: Option<ActorResource>`를 추가했다. 전송 계층이 세션 검증 직후 한 번 묶는 방식은 그대로이고, durable principal이 없는 요청(익명, 개발 토큰, 요청 밖 job)은 셀이 비어 동작이 같다.
5. wire·fingerprint·스키마 변경이 없다. 추가 비용은 쓰기 transaction당 키 조회 1~2회다. 폐기된 principal이나 삭제된 actor의 진행 중 쓰기는 이제 `WIRE.UNAUTHENTICATED`를 받는다.

## 기각한 대안

- 커밋 뒤 관찰: 이미 커밋된 쓰기를 거절로 보고하면 클라이언트가 새 key로 재전송한다(거짓 거절).
- MySQL에서 SERIALIZABLE 일괄 사용: 잠금 범위가 넓고 교착이 늘며, 필요한 것은 두 행의 shared lock이다.
- actor 행에 FK 추가: 외부 업무 DB의 스키마를 바꿀 수 없다.
- 요청 시작 시 잠금: 긴 쓰기가 운영자 폐기를 오래 막는다.

## 보안

fail closed다. 행 조회 실패, 잠금 대기 초과는 쓰기 실패이고 성공으로 바뀌지 않는다. 폐기 대 쓰기 경쟁에서 폐기가 먼저 커밋됐다면 쓰기는 반드시 거절되고, 쓰기가 먼저 잠금을 얻었다면 쓰기는 폐기보다 앞선 것으로 기록된다.

## 한계

- UUID identity 재매핑(`aip_actor_identities.resource_id` 변경)은 DB 트리거가 PostgreSQL에서 막고, MySQL의 해당 테이블은 어댑터 소유라 쓰기 경로가 바꾸지 않는다. 이 변경은 lease 밖이다.
- 요청 밖에서 실행되는 durable job은 job lease가 자기 principal 확인을 한다.
- actor 행 lease는 삭제와 uuid identity 매핑만 다룬다. actor 행의 다른 컬럼 변경은 정책 평가가 매 문장 읽는다.
