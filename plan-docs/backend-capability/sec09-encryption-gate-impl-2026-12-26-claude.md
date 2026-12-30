# SEC-09 저장 암호화 게이트·지원 범위 증거

설계: `plan-docs/decisions/SEC-09-encryption-activation-2026-12-26-claude.md`. 커밋: 91fd841d.

## 이번에 한 일
서빙 경로는 열지 않았다(설계 결정 1 참고). 실제 `aip service` 명령으로 거절을 고정하는 시험 `crates/aip-service/tests/encryption_gate_matrix.rs`를 추가했다: 암호화 정의의 `check` 통과, `init` BAD_FACTS(schema 미생성), `serve` DEF.ENCRYPTION_RUNTIME_UNAVAILABLE, 평문 배포에 대한 `migrate` plan·apply BAD_FACTS, 거절 뒤 구조 불변, 증명 없는 `rekey` 거절. `product/OPERATIONS.md`에 지원 범위 표를 추가했다.

## 라이브러리 계층 재실행 (실제 PostgreSQL, 이번 세션 로컬)
`cargo test -p aip-execution --test encryption_cells`(8 passed), `encryption_deks`(7), `encryption_fence`(2), `encryption_journal`(6, DB 없는 단위 성격), `encryption_rekey`(13), `encryption_sealer_opener`(3); `cargo test -p aip-service --test encryption_runtime_test`(25); `spikes/spike-v3-write`의 `encrypted_sealed`, `encrypted_opened`, `encrypted_delete` 각 1 passed. `encrypted_backup_restore`는 `#[ignore]`(진짜 pg_dump/pg_restore와 두 개의 빈 DB 필요)라 기본 실행에서는 시험되지 않는다. 두 DB(`aip_test_encryption_backup_src`, `aip_test_encryption_backup_restore`)를 만들고 `--ignored`로 실행해 1 passed(혼합 키 세대의 백업·복원, 보유한 KEK 없이는 복원 불가, 복원 뒤 합법 읽기). CI에는 이를 실행하는 전용 단계를 추가했다(기존 CI 줄은 ignore된 시험을 돌리지 않았음).

## 미충족
서빙 경로의 암호화 필드 CRUD·검색(blind index)·운영 rekey·권한은 연결되지 않았다. 활성화 조건 (a)~(f)와 blind index 설계는 결정 문서.
