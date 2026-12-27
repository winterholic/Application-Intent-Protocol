# FINAL-13 확장 ABI와 관리형 실행 수명: 증거

트랙 G, 브랜치 `final-g`, 기준 main `58ea1b4a`. 정본 문서는 [`product/EXTENSION-ABI.md`](../../../product/EXTENSION-ABI.md), 기계 판독 계약은 [`spec/extension-abi.frames.json`](../../../spec/extension-abi.frames.json). 이 증거는 로컬 macOS(Darwin, Node 26.9.0, Python 3.14.7, cargo 1.98.1, PostgreSQL 17 로컬 인스턴스)에서 실행한 것과 Linux CI run을 구분해서 적는다.

## 1. 원래 문제와 재현

기존 구현에는 ABI 선언(`aipAbi`/`AIP_ABI`, EXEC-01)과 호출 종류별 오류·예산·정산 계약이 이미 있었으나 (a) 한 곳에 모은 호환 문서가 없고(지원 범위 16번은 "확정 전"), (b) 문서의 frame schema와 실제 직렬화를 비교하는 시험이 없고, (c) 서버가 worker frame을 읽는 방식에 조용한 무시가 있었다.

재현(수정 전 코드, `spikes/spike-v4-worker/tests/abi_protocol.rs`, 두 언어): 서버의 네 경로(`lib.rs` 읽기·operation·job, `write.rs` 쓰기 둘, `stream.rs`)는 `call`과 현재 `done`이 아닌 모든 frame을 `_ => continue`로 건너뛰었다. 확장이 stdout에 다음 frame을 쓰면 호출이 정상 성공(`OK {"value":"real"}`)으로 끝났다.

```
Node unknown_type: expected WIRE.WORKER_FAILED, actual OK {"value":"real"}
Node untyped: ... actual OK {"value":"real"}
Node typed_with_number: ... actual OK {"value":"real"}
Node done_string_invoke: ... actual OK {"value":"real"}
Node done_future_invoke: ... actual OK {"value":"real"}
Python (같은 다섯 행)
```

worker 쪽도 대칭이었다. 서버가 보내지 않는 frame type을 Node와 Python worker가 건너뛰었다(수정 전 worker로 `ExtensionAbiContractTest.test_the_host_never_sends_an_unknown_frame_type_and_a_worker_refuses_one` 실행: `FAILED (failures=6)`).

판정: 서버와 worker는 한 바이너리에서 나오고 worker 소스가 `-e`/`-c`로 넘어가므로(`lib.rs` `NODE_WORKER`, `PYTHON_WORKER`; `tests/worker_bootstrap.rs`) 구버전 worker와 신버전 엔진의 조합은 설정으로 만들 수 없다. 따라서 "버전 불일치"의 실제 위험은 (1) 확장 모듈이 요구하는 ABI가 서버보다 높은 경우(이미 거부, `extension_abi.rs`)와 (2) 모르는 frame을 조용히 건너뛰는 경우이며, (2)를 고쳤다.

## 2. 바꾼 것

| 커밋 | main push | 내용 |
|---|---|---|
| `976b6c03` | 예 | `stray_frame` 공통 판정(`spikes/spike-v4-worker/src/lib.rs`)과 네 경로 적용. 모르는 `type`, 문자열 아닌 `type`, 정수가 아니거나 시작하지 않은 호출을 가리키는 `done`은 worker 폐기와 `WIRE.WORKER_FAILED`. 현재 번호보다 작은 정수의 늦은 `done`만 버린다. Node·Python worker는 `invoke`/`reply` 외 frame에서 종료. `spec/extension-abi.frames.json`, `abi_protocol.rs`, `abi_contract.rs`, `python_frame_limit.py`의 `ExtensionAbiContractTest`, `tests/fixtures/frame-capture-runtime.py` |
| `1f6af235` | 예 | `product/EXTENSION-ABI.md`, `MANAGED-EXECUTION.md`·`EXECUTION.md`·`GETTING-STARTED.md` 링크와 stdout 규칙, `abi_contract.rs`에 쓰기 확장 20회 상한·job 출력 검증과 기한 시험 추가, `worker-jobs-linux.yml`에 Bubblewrap 안 frame 시험 단계, `WIRE.WORKER_FAILED` 설명 갱신(`wire_codes.rs`, 생성 파일 `spec/wire-errors.md`) |

소유 경로 밖의 변경: `spikes/spike-v6-transport/src/wire_codes.rs`와 `spec/wire-errors.md`(설명 문장 한 줄, 생성 골든 일치 확인), `.github/workflows/worker-jobs-linux.yml`(단계 하나 추가), `product/GETTING-STARTED.md`(링크 한 줄). `durable.rs`는 건드리지 않았다. worker 소스가 바뀌었으므로 구현 digest가 바뀐다. 1.0 전이라 이미 수락된 운영 job은 없다. 배포된 환경이 있으면 [Upgrade 주의](../../../product/MANAGED-EXECUTION.md#저장과-운영-경계)와 같다.

## 3. 실행한 명령과 결과

모두 `spikes/spike-v4-worker` 또는 `spikes/spike-v6-transport` 안, `CARGO_TARGET_DIR=/Volumes/Backup/projects/aip/aip-target-final-g CARGO_INCREMENTAL=0`, 로컬 PostgreSQL 17 포트 55771(작업 후 삭제).

| 명령 | 결과 |
|---|---|
| `cargo test --test abi_protocol --test abi_contract` | `abi_protocol` 1 passed(두 언어 x 16 모드), `abi_contract` 4 passed |
| `cargo test --lib` | `117 passed; 0 failed; 1 ignored` (`frame_tests`, `grant_tests`, `isolation::tests`, `write.rs` mock 포함) |
| `cargo test --test stream --test ctx_deadline --test value_boundary --test jobs --test v4_1 --test frame_boundary` | 9 + 2 + 2 + 1 + 1 + 2 passed |
| `cargo test --test v4_3_write --test write_wire --test write_ctx_key_and_rejection --test frame_write --test write_send_deadline` | 각 1 passed |
| `cargo test --test extension_abi --test operations --test job_ctx_capabilities --test exec08_error_classes --test write_extensions_http --test operation_stream --test job_retry --test extension_lifetime` (v6, 실제 PostgreSQL, 실제 Node·Python worker) | 1+1+1+1+2+21+1+1 passed, 0 failed |
| `AIP_UPDATE_GOLDEN=1 cargo test --test wire_codes` 후 재실행 | `11 passed` |
| `python3 -W error::ResourceWarning spikes/spike-v4-worker/tests/python_frame_limit.py` | `Ran 16 tests ... OK` (기존 12 + 새 4) |
| `cargo fmt -- --check` (v4, v6) | 출력 없음 |
| `python3 tools/doccheck.py` | `24 aip blocks checked, 0 finding(s)` |

## 4. 요구 항목별 시험 매핑 (문서 8절과 같음)

| 계약 | 기존 시험 | 이번에 추가한 회귀 |
|---|---|---|
| 동기 읽기 operation: 입력·출력 검증, ctx 거부 | `operations.rs` (두 worker) | `abi_protocol.rs` `call_without_host` |
| 쓰기 확장: 출력 검증, rollback, poison | `write_extension_atomic.rs`, `write_ctx_key_and_rejection.rs`, `v4_3_write.rs` | `abi_contract.rs` 20회 상한과 catch 후 성공 반환 거부 (**공백이었다**: `WIRE.CALL_LIMIT`의 쓰기 경로 시험이 없었다) |
| job: 입력 검증 | `durable.rs` (enqueue `BAD_VALUE`) | |
| job: 출력 검증 | `durable.rs` (자식의 `OUTPUT_INVALID`) | `abi_contract.rs` 추가 키·누락·타입·범위·null·NaN (**직접 job 출력 시험이 없었다**) |
| 실행 예산: deadline | `ctx_deadline.rs`, `extension_lifetime.rs` | `abi_contract.rs` job 1초 기한, 4초 확장 |
| 호출 예산: 읽기 64 | `v4_1.rs` | |
| 호출 예산: job 64 (catch 불가) | `durable.rs` 중첩 예산 | `abi_contract.rs` 직접 64회, 호스트가 받은 수가 정확히 64 |
| 취소 | `durable_cancel_settlement.rs`, `operation_stream.rs`, `extension_lifetime.rs` | |
| capability 미부여 | `jobs.rs`, `job_ctx_capabilities.rs`, `native_capabilities.rs` | `abi_contract.rs` catch 해도 `ACCESS_NOT_DECLARED` 유지, 호스트 호출 0 |
| 결과 불명(효과 뒤 크래시) | `durable.rs`, `job_effect_faults.rs`, `job_breaker.rs`, `job_resource_faults.rs`(Linux cgroup), `durable_job_commit_loss.rs`, `durable_nested_recovery.rs` | |
| ABI 선언 거부 | `extension_abi.rs`, `ExtensionAbiTest` | |
| 모르는 worker frame, 위조 `done` 코드, stdout 오염 | 없음 | `abi_protocol.rs` (고침 포함) |
| 문서 schema = 실제 직렬화 (서버 frame) | 없음 | `abi_contract.rs` + 가짜 runtime |
| 문서 schema = 실제 직렬화 (worker frame), ctx 멤버 목록 | 없음 | `ExtensionAbiContractTest` |

## 5. 실행하지 못한 검증

- Linux Bubblewrap 안의 `abi_protocol`/`abi_contract`/`ExtensionAbiContractTest`: `worker-jobs-linux.yml`에 단계를 추가했고 run `52064703001`(SHA `1f6af235`)을 dispatch했다. 결과는 6절.
- MySQL 경로(`crates/aip-service/src/mysql_jobs.rs`, `mysql_auth.rs`)는 같은 `invoke_*` 함수를 쓰지만 이번에 MySQL 시험을 돌리지 않았다. 변경은 worker crate 안에 있고 호출 시그니처는 그대로다. 컴파일은 `cargo build --tests`(v4)와 v6 시험 빌드로만 확인했다. `aip-service`는 빌드하지 않았다(`확인 필요`).
- `durable_cancel_settlement.rs`, `job_effect_faults.rs`, `job_resource_faults.rs`, `durable.rs`는 이번 로컬에서 재실행하지 않았다. 문서는 이 시험의 이름과 기존 근거를 인용한다. 이번 변경이 `invoke_job` 읽기 루프를 건드렸으므로 `durable.rs`·`job_effect_faults.rs`·`job_breaker.rs`는 Linux 워크플로(`--test job_retry --test job_breaker --test job_effect_faults ...`)가 실행한다.

## 6. Linux CI

run `52064703001`(`workflow_dispatch`, SHA `1f6af235`, `worker-jobs-linux.yml`)의 `worker-jobs` job에서 단계 13 `Prove the extension frame protocol fails closed inside Bubblewrap (FINAL-13)`가 `completed success`다(GitHub API `steps[]`, 기록 시점에 job 전체는 단계 30에서 진행 중). 이 단계는 `AIP_TEST_BWRAP=1 cargo test ... --test abi_protocol --test abi_contract`와 `python_frame_limit.py ExtensionAbiContractTest ExtensionAbiTest`를 실행한다. 원시 로그는 job이 끝나기 전에는 받을 수 없어 테스트 수 줄은 확보하지 못했다(`확인 필요`). 같은 run의 다른 단계(durable job, 스트림 등)는 이 증거의 대상이 아니다. 전체 결론은 run 종료 뒤 메인이 확인한다.

## 7. 결정이 필요한 사항

`product/EXTENSION-ABI.md` 10절과 같다.

1. 안정/실험적/내부 등급을 1.0 약속으로 확정하고 SUPPORT.md 16번을 갱신할지. 추천: 안정 14개만 선언.
2. ABI 2가 나왔을 때 ABI 1 수용 기간. 추천: 최소 두 minor 릴리스와 6개월 중 긴 쪽.
3. Node와 Python의 철자 차이(`redis.del`/`redis.delete`, 효과 옵션 모양) 통일은 ABI 2로.
4. `mongo.*`/`redis.*`는 실험적으로 두고 선언형 allowlist 전환 뒤 승격.
5. stdout 오염으로 생긴 `WIRE.WORKER_FAILED`가 job에서 시도 한도까지 재시도되는 현상 유지(구분하려면 새 wire 코드 필요).

## 8. 남은 일

- run `52064703001` 종료 뒤 전체 결론과 해당 단계 로그 확인.
- 메인이 등급을 확정하면 SUPPORT.md 16번 갱신(이 트랙은 고치지 않음).
- MySQL 경로 회귀는 메인의 통합 검증(FINAL-18)에서 확인.
