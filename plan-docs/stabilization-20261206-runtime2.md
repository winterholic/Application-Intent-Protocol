# 실행 안정화 패키지 2 (2026-12-06)

기준 main: e83c35aa41719b26ad0974a4bc0d21c53c0055d3. [이전 기록](stabilization-20261206-runtime1.md).

## 반영
- RUN-01/02/03 — 642b3bbe: PostgreSQL direct apply가 기존 advisory lock/lookup을 유지하면서 실제 업무 쓰기 전에 aip_idem unique key를 claim하도록 변경. extension과 같은 journal key를 업무 실행 전 선점하므로 다른 실행 경로가 이미 선점한 경우 업무 행을 변경하기 전에 대기/충돌/재조회한다. 기존 키의 정상 결과는 재생하며 요청 불일치는 거절. 같은 트랜잭션에서 성공 결과를 UPDATE하고 COMMIT; 실패 시 claim도 rollback. 직접 경로의 unique 충돌은 bounded transaction retry를 이용. callback 실행 자체를 자동 재시도하지 않음.
- RUN-03 — 642b3bbe: extension key 검사를 공통 valid_key에 맞추고 worker 시작 전 claim 교착(40P01)도 직렬화 실패와 동일한 bounded retry로 처리. 완료되지 않은 저장 결과를 성공 재생하지 않음. direct fault proxy의 결과 기록 장애 지점을 INSERT에서 final UPDATE로 이동.
- RUN-01/02 — 72c4549e: bounded update effect가 자식 ID 배열에 부모 타입을 사용하던 오류 수정. 대상 resource 타입으로 바인딩. 부모/자식의 bigint/UUID 양방향 테스트 추가.
- RUN-02/03 — 72c4549e, 299fef1c: cross-path claim 경합 시험에서 다른 요청의 uncommitted journal row를 만들고, 직접 경로의 해당 backend가 journal INSERT에서 대기하는 동안 업무 행을 NOWAIT로 잠글 수 있는지 검사. 이후 claim commit과 IDEMPOTENCY_MISMATCH 및 업무 행 미변경 확인. 실제 extension worker 대신 동일 unique-key claim을 모델링한 DB 시험.
- 299fef1c: 혼합 ID 회귀를 별도 test binary로 격리하여 process-global schema OnceLock 제약 준수. 두 방향 모두 동일 schema 이름을 순차 재생성. 경쟁 시험의 pg_stat_activity 확인을 정확한 PID로 제한.

## 검증
- 원격 main ref 갱신 성공. 이전 기준 HEAD의 16개 CI는 queued; 72c4549e 조회 시 14개 queued(워크플로 등록 중일 수 있음). 새 테스트 미실행. Rust, PostgreSQL, fmt/clippy 실측 결과 없음.
- 필수 재검증: spike-v6-transport의 audit_bd_idem_race, apply_idem_lookup_error, commit_unknown_wire, write_extension_serializable_conflict, key_validation, db_commit_lifetime 및 spike-v3-write의 mixed_identity_effects, bounded_update_effects. 특히 lookup fault view의 INSERT/UPDATE 지원 여부와 실제 extension/direct 경합은 CI에서 확인한다.
- 새로운 DDL 또는 외부 계약의 의도적인 변경 없음. journal INSERT 타이밍과 final UPDATE는 내부 실행 변경이며 fault-injection fixture에 영향을 줄 수 있음.

## 잔여
- where/effect의 동적 교착 경로 및 정책/시각 재판정 잠금 범위, nested PENDING transient recovery, HTTP unknown 조회/복구 및 MySQL parity.
- 지금까지의 코드에 대한 통합 검증과 기존 실패 수리가 우선이다. 새 설계 변경을 계속 쌓아 검증 부채를 확대하지 않는다.
- 출시/패키지 게시/운영 DB 변경 없음.
