# SEC-05 재인가 원자성 구현 증거

설계: `plan-docs/decisions/SEC-05-principal-lease-2026-12-26-claude.md`. 커밋: c0e53e0a.

## 구현
요청마다 세션 검증 뒤 `PrincipalLease`를 한 번 묶고(`spikes/spike-v3-write/src/lease.rs`), 쓰기 COMMIT 직전에 `aip_principals`를 `FOR SHARE`로 다시 읽어 비활성·`min_iat` 이후 발급 여부를 확인한다. 거절은 `WIRE.UNAUTHENTICATED`, 직렬화 실패는 `WIRE.CONFLICT`(소유 재시도). 배포 변경은 세션 수준 공유 advisory lock으로 migrate의 배타 lock과 순서가 정해진다. 호출 위치: v6 apply 준비, v3 `commit()`, v4 worker 쓰기 `prepare`.

## 시험 (실제 PostgreSQL, 동시 실행)
- `spikes/spike-v3-write/tests/principal_lease.rs`: READ COMMITTED, REPEATABLE READ, SERIALIZABLE에서 FOR SHARE 재확인과 revoke의 순서.
- `tenancy_http.rs`: `a_principal_revoked_while_a_write_waits_is_refused_with_nothing_stored`, `a_revocation_that_arrives_during_the_commit_phase_waits_and_orders_after_the_write`, `a_worker_extension_write_is_leased_too`, `a_membership_revoked_while_a_write_waits_does_not_let_it_commit`, `a_deployment_change_orders_strictly_before_or_after_an_in_flight_request`, `a_read_that_waits_returns_no_rows_to_a_principal_revoked_meanwhile`.
- 변이 확인: lease를 끄면 첫 두 시험과 extension 2단계(COMMIT 시점 지연 trigger)가 실패한다.

## 한계
MySQL worker 쓰기 lease는 없음(기존 pre-commit 관측만). actor 자원 삭제는 lease 범위 밖.
