# SEC-09 서빙 경로 암호화 증거(2026-12-27)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

설계: `plan-docs/decisions/SEC-09-served-encryption-2026-12-27-claude.md`. 지원 표: `product/OPERATIONS.md` "저장 암호화 지원 범위(SEC-09)". 이 문서는 원장(checklist, register, README, STATUS)을 고치지 않는다. 수용 판단은 원장 담당이 한다.

## 구현 커밋(main)

| SHA | 내용 |
| --- | --- |
| `23f3255a` | blind index, 경계 객체, 봉인 쓰기 배관(aip-crypto, aip-execution, spike-v2/v3/v6) |
| `93feee40` | `aip service`에 연결: 설정, init/migrate provisioning, serve, rekey 동작, MySQL 거절, 게이트 시험 전환 |
| `90a6660b` | 동시 수정으로 생긴 중복 초기화 빌드 수정 |
| `831dfc67` | 시작 시 키 readiness probe와 형식화된 거절 코드 |
| `025376c6` | 서빙 end-to-end Node 시험, CI 단계 |
| `8faac223`, `ee6dc895` | clippy/rustfmt, planner·writer 단위 시험 |
| `c238987f` | init 직후 구조 기록 유지 수정(RT-05 quarantine 테이블), Python SDK 왕복 시험 |

## 시험 목록(실제 실행한 것)

PostgreSQL 17은 로컬 클러스터(포트 55648)와 CI(5433) 양쪽이다.

- `crates/aip-execution` lib `blind_index`: 4개(정규화, tag 결정성·분리, 키 ring)
- `spikes/spike-v2-read/tests/blind_filter.rs`: `eq`/`in` tag 계획, 평문이 SQL 파라미터에 없음, 회전 중 두 컬럼 조회, 타입 오류, 그 밖의 연산·`lookup` 없는 필드 거절
- `spikes/spike-v3-write/tests/encrypted_blind_writer.rs`: 서버 id, tag 컬럼 유지(create/patch/null), 이중 기록, 호출자 id·index·프레임 거절, 봉인기 없는 평문 거절, tag 위의 유일성
- `crates/aip-service/tests/encryption_gate_matrix.rs`: 거절 매트릭스를 수락으로 뒤집고 형식화된 거절만 남김
- `crates/aip-service/tests/encryption_runtime_test.rs`: 25개(rekey 엔진, 빈 sweep 성공)
- `crates/aip-service/tests/encryption_mysql_refusal.rs`(`--features mysql`): MySQL 시작 거절
- `product/tests/encryption-served.test.mjs`(실제 `aip` 바이너리, 생성된 TS 바인딩과 `@aip/sdk`, 실제 PostgreSQL):
  1. create·읽기·blind 검색·저장 시 평문 없음
  2. 편집 재봉인·재색인, 유일성, 멱등 재생, compose, 삭제, 감사·journal에 평문 없음
  3. 호출자 id/`token__bidx`/`v2:` 거절, scope 간·같은 scope 프레임 교체, 심어 둔 평문 거부
  4. 정렬·범위·필터·집계 거절(정의 시점 DEF 코드)
  5. 키 수명주기: promote+sweep(service와 ref `*`), rewrap, index 회전(이중 기록→reindex→flip→키 이동), 옛 KEK 제거
  6. 시작 거절 5종
  7. 실제 `pg_dump -Fc`/`pg_restore`: 백업에 평문 없음, 키 출처 없음·다른 키·빠진 KEK는 시작 거절, 맞는 키는 읽기·검색·쓰기 재개
  8. Vault 키 출처(`AIP_TEST_VAULT_ADDR`일 때): KEK가 설정과 환경에 없음, 재시작, provider 불가 시 환경 대체 없이 거절
  9. Python SDK(생성된 `binding.py`)로 create·읽기·검색·patch 왕복

기존 시험 유지: `spikes/spike-v6-transport` `encryption_e2e`, `encryption_gate`, `spikes/spike-v3-write` `encrypted_sealed`/`encrypted_opened`/`encrypted_delete`/`general_update`, `cargo test -p aip-migrate`, `-p aip-execution`, `-p aip-service --lib`.

## 이번 작업 중 찾아 고친 것

RT-05(`8f3b1d97`)가 `provision_infrastructure`에 deployment schema 안의 `aip_file_scans` 테이블 생성을 넣어, init이 기록한 구조 digest가 암호화 provisioning 직후 어긋나 `WIRE.SCHEMA_MISMATCH`가 났다. 암호화 provisioning은 그 테이블을 만들지 않도록 분리했다(`c238987f`). 별도 `provision` 명령이 같은 이유로 일반 배포의 구조 기록을 어긋나게 하는지는 이 작업의 범위 밖이라 확인하지 않았다(확인 필요, RT-05 담당).

## CI

| run | workflow | SHA | 결과 |
| --- | --- | --- | --- |
| 52015454136 | Linux worker jobs | `41f793c0` | success. 단계 "SEC-09 encrypted fields on the served path ...", "SEC-09 encrypted backup and restore ...", "SEC-10 secret provider (Vault)", "SEC-02 ... encryption_gate_matrix", "Verify historical application evidence (retired; not current proof) port" 모두 success |
| 52013918149 | Database contracts | `5c4e8da9` | success. 단계 "Verify a MySQL deployment refuses an encrypted field at startup (ENCRYPTION_ADAPTER_UNSUPPORTED)" success |

실패했다가 고친 것(내 변경이 원인인 것만):
- 52012912543(`c238987f`) worker-jobs 실패: historical application evidence (retired; not current proof) 포트의 `test_encryption_contract.py` 두 시험이 옛 거절 코드(`BAD_FACTS`, `DEF.ENCRYPTION_RUNTIME_UNAVAILABLE`)를 기대. 설정 없는 암호화 정의의 거절 코드가 `ENCRYPTION_CONFIG_REQUIRED`로 구체화돼 시험 기대를 새 코드로 바꿨다(거절 자체는 약화하지 않음, `41f793c0`).
- 52012915294(`c238987f`) Database contracts 실패 중 `least_privilege`의 `WIRE.SCHEMA_MISMATCH`: `provision`이 RT-05 quarantine 테이블을 deployment schema에 무조건 만들어 init 기록이 어긋남. `file_scan` 설정 때만 만들도록 고침(`5c4e8da9`, 로컬 `cargo test -p aip-cli --test least_privilege` 통과, CI 재실행 success).
- 같은 run의 `mysql_adoption_flow` 실패는 다른 작업자의 SEC-12 기본 `rate_limit` 변경과 시험 기대의 충돌로, `366bbde8`에서 고쳐졌다.
- 52012912543의 `rate_limit.rs` `a_second_burst_inside_one_window...` 실패는 SEC-12 시험이며 52015454136에서는 통과했다(시계 경계 의존 가능성, 내 변경과 무관).
