# EXEC-01/03/08/11/12 간극 종결 증거 (2026-12-27)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

원칙: 아래 "met"은 이 문서의 테스트가 실제로 실행되어 통과한 것만이다. 공유 원장(checklist, register, STATUS)은 수정하지 않았다. 결정 기록은 `plan-docs/decisions/EXEC-{01,03,08,11,12}-*`다.

체크포인트 SHA: a0ba57e2 (패키지 격리, cgroup 결함 주입), fa02c521 (ABI), f17e8721 (접근, 오류 부류, job 로그 줄), 37a44af9 (MySQL 쌍둥이). 문서와 결정 기록 커밋은 이어서 push했다.

## 항목별 기준과 상태

### EXEC-01 확장 ABI 안정화

| 기준 | 상태 | 테스트 |
| --- | --- | --- |
| 확장이 ABI를 선언하고 worker가 범위 밖이면 함수 실행 전에 거부 | met | `python_frame_limit.py::ExtensionAbiTest`(선언 행렬 10종, 표식 파일로 미실행 증명), `extension_abi.rs` |
| 같은 확장이 Node와 Python에서 같은 결과 | met | `extension_abi.rs`(두 언어 관찰 결과 동일), `ExtensionAbiTest` |
| 옛 확장(선언 없음)이 그대로 동작 | met | `extension_abi.rs` legacy 변형(읽기, 쓰기, job) |
| 거부가 고정 코드, 재시도 없음, 비밀 비노출, 위조 불가 | met | 위 두 테스트(spoof/forge), `wire_codes.rs` |
| 호환 정책 문서 | met | `product/MANAGED-EXECUTION.md` "확장 ABI" |
| MySQL 실행 증거 | unmet(잔여) | MySQL 경로는 같은 `spike_v4_worker::invoke`와 host 판정을 쓰지만 전용 MySQL 테스트는 쓰지 않았다 |

### EXEC-03 확장 접근 범위

| 기준 | 상태 | 테스트 |
| --- | --- | --- |
| internal 전이는 직접 호출 불가, grant가 있는 쓰기 확장과 job만 적용 | met | `exec03_extension_access.rs`, `mysql_exec_contracts.rs` |
| grant 없는 ctx 호출은 SQL 전에 거부, 변경 없음 | met | 같은 테스트(`noInternal`) |
| 다른 행위자, 정지된 행위자 정책 유지 | met | 같은 테스트(a2, a3) |
| 동기 쓰기 확장 실패 시 앞선 효과 롤백, job은 효과별 커밋 정확히 한 번 | met | 같은 테스트(throw, reject, foreign, exit, check) |
| 확장 안 페이지 읽기는 자기 행만 | met | 같은 테스트(`pages`) |
| 두 언어, PostgreSQL과 MySQL | met | Node/Python 모두, MySQL은 로컬 Docker 8.4 |

### EXEC-08 업무 오류 계약

| 기준 | 상태 | 테스트 |
| --- | --- | --- |
| 업무 거절, 확장 결함, worker 소멸, 인프라 장애가 읽기, 쓰기, job에서 서로 다른 코드 | met(PG), 쓰기·job만 MySQL | `exec08_error_classes.rs`, `mysql_exec_contracts.rs` |
| 재시도 동작(거절·결함 1회, worker 소멸 반복, 인프라 한 시도) | met | 같은 테스트 |
| requestId, 서버 로그와 응답 코드 일치, 개인 표식 비노출 | met(PG) | `exec08_error_classes.rs`(자식 프로세스 로그 대조) |
| job 호출자에게 `appCode`/`msg` 전달 | unmet(의도) | 스키마 변경이 필요한 결정으로 남김(EXEC-08 결정 기록) |
| MySQL 동기 읽기 operation | unmet(어댑터 미지원) | `/operation`이 `WIRE.ADAPTER_UNSUPPORTED`로 닫힌 실패(테스트가 고정) |

### EXEC-11 확장 실행 자원

| 기준 | 상태 | 테스트 |
| --- | --- | --- |
| 실제 cgroup v2에서 메모리·pid 제한, 폭주 후 효과 보존 | met(Linux CI) | `job_resource_faults.rs`, `job-cgroup-v2-ci.sh` |
| 오류 반복 뒤 슬롯, 프로세스, cgroup 디렉터리, DB 연결 누수 없음 | met | 같은 테스트(burst, 종료 뒤 기준선 비교) |
| Bubblewrap 아래 같은 동작 | met(Linux CI) | `exec-resources.yml` `cgroup-managed`(기본 격리 + cgroup) |
| CPU 시간 공정성 | unmet(주장 안 함) | 설정만 검증 |

### EXEC-12 특수 알고리즘(패키지)

| 기준 | 상태 | 테스트 |
| --- | --- | --- |
| 실제 numpy와 simple-statistics로 정확한 값 | met | `job_package_isolation.rs` |
| 격리: 비밀, 네트워크, 패키지 쓰기, 호스트 env 차단, 프로세스 정리 | met(macOS 로컬, Linux CI) | 같은 테스트, 변형 실험으로 격리 해제 시 실패 확인 |
| 패키지 없는 런타임은 정보 없이 닫힌 실패 | met | 같은 테스트(음성 대조군) |
| 패키지 내용 무결성 digest | unmet(의도) | EXEC-12 결정 기록 |

## 실행한 명령과 결과 (로컬 macOS, PostgreSQL 17 포트 55642, MySQL 8.4 Docker)

- `cargo test --test job_package_isolation` -> `test result: ok. 1 passed`
- `cargo test --test job_resource_faults` -> `ok. 1 passed; finished in 17.95s`(cgroup 사례는 Linux에서만)
- `cargo test --test extension_abi` -> `ok. 1 passed`
- `cargo test --test exec03_extension_access` -> `ok. 1 passed; finished in 13.18s`
- `cargo test --test exec08_error_classes` -> `ok. 1 passed; finished in 14.46s`
- `python3 spikes/spike-v4-worker/tests/python_frame_limit.py` -> `Ran 12 tests ... OK`
- `cargo test -p aip-cli --features mysql --test mysql_exec_contracts -- --ignored --nocapture --test-threads=1` -> `ok. 1 passed; finished in 20.98s`
- `AIP_UPDATE_GOLDEN=1 cargo test --test wire_codes` -> 11 passed (`WIRE.EXTENSION_ABI_UNSUPPORTED` 등록)

## Linux CI

- `exec-resources.yml`: 51990179015(실패, 스레드 폭탄에서 Node가 Worker 생성 예외, 픽스처 수정), 51990752138(실패, Node 스레드 폭탄 기대 수정 필요), 51991714865 success(`packages-bubblewrap` success, `cgroup-managed` success; 이 실행은 SHA f17e8721로 extension_abi, exec03, exec08도 포함).
- `worker-jobs-linux.yml` 51992337593(SHA 37a44af9): 결과는 아래 "최종" 절.

## 변형 실험(테스트가 실제로 검증하는지)

`Isolation::None`으로 바꾸면 `job_package_isolation`이 호스트 비밀 노출로 실패, worker.py `ABI = 5`로 바꾸면 `ExtensionAbiTest` 실패. 둘 다 복구했다.

## 알려진 환경 한계

`worker_ctx_types::typed_extensions_pass_tsc...`는 로컬에 `tsc`가 없어 실패하고 CI가 검사한다(이번 변경과 무관한 기존 환경 문제).

## 최종: worker-jobs-linux.yml 51992337593 (SHA 37a44af9)

- `mysql-managed-workers`: success. 새 단계 `mysql_exec_contracts`(MySQL 8.4 서비스 컨테이너, 실제 Node/Python worker, Bubblewrap)를 포함한다.
- `worker-jobs`: 전체 conclusion은 failure다. "Run extension capability, shared-module and failure-shape tests under Bubblewrap" 단계(여기에 `extension_abi`, `exec03_extension_access`, `exec08_error_classes`를 추가했다)는 success다. 실패한 단계는 "Verify isolated historical application evidence (retired; not current proof) mail delivery and connect-stage recovery" 하나이고 로그가 `TypeError: fetch failed`다. 이번 변경과 무관한 historical application evidence (retired; not current proof) 외부 fetch 단계이며 수정하지 않았다.
