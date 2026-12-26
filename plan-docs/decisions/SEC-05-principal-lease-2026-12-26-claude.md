# SEC-05 쓰기 transaction의 principal lease 설계 결정

상태: 구현됨(PostgreSQL 직접 `/apply`와 PostgreSQL worker write extension). 승인: 창시자 2026-12-26(새 계약 승인, 열린 선택은 담당 에이전트가 결정). 사전 설계: `plan-docs/backend-capability/sec05-direct-write-lease-design-2026-12-25.md`. 구현 증거: `plan-docs/backend-capability/sec05-principal-lease-impl-2026-12-26-claude.md`.

## 문제

완료된 receipt의 재생과 읽기 결과 직전에는 principal을 다시 확인했다. 새 쓰기는 요청 처음에만 principal을 확인하고, 사업 SQL과 receipt를 쓴 뒤 COMMIT한다. 그 사이에 운영자가 principal을 비활성화하거나 `min_iat`을 올려 토큰을 폐기하면, 폐기가 먼저 커밋됐는데도 쓰기가 그 뒤에 커밋될 수 있다. 커밋 뒤의 관찰은 이미 일어난 쓰기를 되돌리지 못한다.

## 선택한 설계

1. 인증된 durable principal(`issuer`, `subject`, `actor_id`, `issued_at`, `min_iat`)을 요청 범위의 task-local 셀(`spike_v3_write::lease`)에 한 번만 묶는다(두 번째 bind는 거절). 전송 계층이 세션 검증 직후 묶는다. durable principal이 없는 요청(익명, 개발 토큰)과 요청 밖(job worker)은 셀이 비어 이전 동작 그대로다.
2. 쓰기 transaction이 COMMIT 직전, 같은 transaction 안에서 `SELECT actor_id, enabled, min_iat FROM aip_principals WHERE issuer=$1 AND subject=$2 FOR SHARE`를 실행한다. 행이 없거나 actor가 다르거나 비활성이거나 `min_iat`이 토큰과 다르거나 `issued_at < min_iat`이면 `WIRE.UNAUTHENTICATED`로 거절하고 transaction을 롤백한다(business 행, receipt, 감사 모두 남지 않음).
3. 선형화: 폐기가 먼저 커밋됐으면 READ COMMITTED의 `FOR SHARE`가 그 행을 읽어 거절한다. 폐기가 나중이면 운영자의 UPDATE가 이 transaction이 끝날 때까지 행 잠금에서 기다리므로 쓰기가 폐기보다 앞선 것으로 정렬된다. REPEATABLE READ·SERIALIZABLE에서는 snapshot 이후의 폐기가 직렬화 실패(40001)로 나오고, 기존 owned retry가 `WIRE.CONFLICT`로 분류해 새 snapshot으로 다시 시도해 거절을 본다.
4. 적용 위치: 직접 `/apply`(전이·create·묶음·compose·upsert), PostgreSQL worker write extension(`ctx.data.apply`가 같은 transaction), 그리고 `spike-v3-write`의 공용 commit 함수. 각 곳에서 statement timeout을 갱신한 뒤 호출하므로 기한과 `WIRE.DEADLINE_EXCEEDED`, 연결 유실 분류는 그대로다. 커밋 이후에 거짓 거절을 만들지 않는다.
5. 배포 변경과 정책 행 경쟁은 새 잠금이 필요 없다는 것을 시험으로 고정했다. 배포 fence는 연결에 건 shared advisory lock이라 `migrate`의 exclusive lock은 진행 중인 요청 뒤로 정렬되고, 먼저 커밋된 변경은 다음 요청이 `WIRE.DEPLOYMENT_CHANGED`로 거절한다. 정책 근거 행(tenant membership 등)은 RLS 정책이 문장마다 읽으므로 대기하던 쓰기가 깨어난 뒤에도 폐기를 본다.

## 기각한 대안

- 커밋 뒤 principal 재확인: 이미 커밋된 쓰기를 거절로 보고하면 클라이언트가 같은 요청을 새 key로 재전송한다(거짓 거절). 커밋 전 잠금만이 순서를 준다.
- 요청 시작 시의 `FOR SHARE`: 사업 SQL이 오래 걸릴수록 운영자 폐기를 오래 막는다. 잠금은 COMMIT 직전에만 잡는다.
- 모든 요청의 principal 행 잠금: 읽기에는 필요 없다(읽기는 결과 반환 직전 재검증을 이미 한다).

## 호환성

wire·fingerprint·SQL 스키마 변경 없음. 같은 요청의 정상 경로는 쿼리 하나가 늘어난다(PK 조회 + 행 공유 잠금). 폐기된 principal이 진행 중이던 쓰기는 이제 `WIRE.UNAUTHENTICATED`(재시도 불가, 재인증)를 받는다.

## 한계

- principal 행만 잠근다. actor resource 행 삭제나 UUID 재매핑은 이 잠금으로 덮이지 않는다(제품 FK와 정책 검토 필요).
- MySQL adapter의 worker write는 별도 backend 계약이 필요하다. 지금은 기존 커밋 직전 관찰(`recheck_principal`)만 있고 lease가 아니다. PostgreSQL 결과로 MySQL을 주장하지 않는다.
- 요청 밖에서 실행되는 durable job의 쓰기는 job lease가 자기 principal 확인을 한다(범위 밖).
