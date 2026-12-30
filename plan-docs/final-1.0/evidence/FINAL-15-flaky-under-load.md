# FINAL-15 부하 중 간헐 실패 원인 규명 (트랙 K)

기준: origin/main 57b86794 위(05d03214 포함). macOS arm64 18코어, MySQL 8.4(docker, 127.0.0.1:55820), PostgreSQL 17(55821). 모든 수치는 이 문서 작성 중 실제로 돌린 결과다. 원래 보고된 실패 일부는 재현하지 못했고, 아래 표에 그대로 적는다.

## 요약

| 증상 | 판정 | 근거 수준 |
| --- | --- | --- |
| PG `job_claim_order` `a_declared_high_priority_job_overtakes_older_normal_ones` | 시험 결함. 슬롯 두 개가 동시에 비면 두 job이 순서대로 claim되지만 worker 프로세스가 뜨는 순서는 호스트가 정한다. 시험은 후자(worker 이벤트 순서)를 claim 순서로 읽었다. 고정 sleep(600ms)로 "blocker 점유"를 가정한 것도 같은 계열 | 재현(부하 아래 6/12 실패), 수정 후 20/20 통과 |
| MySQL 시험 하네스의 `expire_lease`(`UPDATE aip_jobs ... WHERE state='RUNNING'`) | 시험 하네스 결함. 서비스가 같은 테이블을 claim하는 동안 InnoDB가 이 UPDATE를 교착 희생자(1213)로 골라 panic | 재현(ops09에서 1회, 원문 로그 보존), 수정 후 25/25 통과 |
| MySQL ops09, pools 시험 등의 `connection refused` | 서비스가 밖에서 SIGTERM을 받아 스스로 drain하고 listener를 닫았다. 제품 결함도 시험 타이밍도 아니다. 발신자는 미확인 | 재현(ops09 4회), 서비스 로그로 SIGTERM 수신 확정, 발신자 `확인 필요` |
| MySQL `mysql_graceful_shutdown` | 시험 가정 결함 후보: `RUNNING`은 claim이지 worker 기동이 아니다 | 재현 못함(부하 18/18 통과). 코드 분석만으로 고침 |
| MySQL `surviving_instance_reclaims_...`(원래 보고) | 재현 못함. 같은 하네스의 `expire_lease` 교착(위 2행)이 유력 후보 | `확인 필요` |
| PG managed jobs 시험(11개 바이너리) | 같은 부하에서 33/33 통과. 새 결함 없음 | 실측 |

제품(lease 인수, 기동 준비 신호, pool 초기화) 결함은 찾지 못했다. lease 인수는 부하 아래 reclaim 시험 11/11, 12개 시험 전체 3/3(통과)로 확인했다.

## 재현 방법

CPU 부하는 두 단계로 걸었다.

1. `yes > /dev/null` 36개, 이어서 136개와 `cargo build --workspace --tests` 반복(별도 target 디렉터리 3개, 매번 삭제 후 전체 빌드)을 동시에. 부하 평균 40에서 80 이상.
2. 시험 트리 전체를 `nice -n 19`로 낮추고 위 부하 유지.

macOS 스케줄러는 대기가 많은 프로세스를 우대하므로 busy loop만으로는 서비스 지연이 거의 생기지 않았다(아래 표의 MySQL 쪽 0건). 실패를 낸 것은 cargo 전체 빌드 여러 개가 겹친 구간이었다. 부하 스크립트와 반복기는 scratchpad에 두었고 저장소에는 넣지 않았다.

## 반복 횟수와 실패율

| 대상 | 조건 | 수정 전 | 수정 후 |
| --- | --- | --- | --- |
| MySQL 12개 시험 전체 | 무부하 | 12/12 통과(275s) | |
| MySQL reclaim + pools | busy loop 36 | 6/6 통과 | |
| MySQL reclaim + pools | busy loop 136 + cargo build | 6/6 통과 | |
| MySQL 12개 시험 전체 | busy loop 136 + cargo build | 2/2 통과 | 2/2 통과(12 passed, 248s와 312s) |
| MySQL 12개 시험 전체 | 위 + nice 19 | 1/1 통과(이후 중단) | |
| MySQL reclaim 단독 | cargo build 3개 병행 | 11/11 통과 | |
| MySQL ops09 | cargo build 3개 병행 | 21회 중 5회 실패(connection refused 4, 교착 1) | 29/29 통과 |
| MySQL graceful_shutdown(2개 시험) | 같은 부하 | 10/10 통과(재현 못함) | 8/8 통과 |
| PG job_claim_order | cargo build 3개 병행 | 12회 중 6회 실패 | 20/20 통과 |
| PG managed jobs 11개 바이너리 | 같은 부하, 3회 반복 | 33/33 통과 | 변경 없음 |

PG 11개: `durable`, `durable_multi_instance`, `durable_nested_recovery`, `graceful_shutdown`, `job_heartbeat`, `job_queues`, `job_quota`, `job_retention`, `job_retry`, `ops09_resilience`(instance-loss 포함), `workflow_jobs`.

ops09의 "수정 후 29/29"(25 + 최종 4)는 교착 재시도(하네스)와 SIGTERM 원인 로그를 넣은 뒤의 횟수다. 이 구간에는 외부 SIGTERM도 한 번 나오지 않았다. 수정 전 4건은 18:03에서 18:23 사이에 몰렸고 이후에는 없었다. 그래서 "SIGTERM이 사라졌다"를 수정의 효과로 주장하지 않는다. 다른 에이전트 작업이 한창일 때만 났다는 것이 관측의 전부다.

## 원인 1: PG `job_claim_order` (시험 결함)

실패 메시지 두 가지가 같은 원인을 보여 준다.

- `["slowest1", "slowest2", "n1", "urgent"]`: blocker 두 개가 6초 동안 두 슬롯을 점유하다 거의 동시에 끝난다. 슬롯 두 개가 동시에 비면 claim은 우선순위대로 urgent, n1 순으로 일어난다. 하지만 시험은 worker 본문이 시작하며 남기는 `run` 이벤트 순서를 읽었고, 두 Node 프로세스 중 어느 쪽이 먼저 뜨는지는 호스트 스케줄링이 정한다. 부하 아래에서 n1의 프로세스가 먼저 떴다.
- `["slowest1", "slowest2", "urgent", "n1", "n3", "n2"]`: 같은 방식으로 n2와 n3가 동시에 claim되어 뒤바뀌었다.

고정 `sleep(600ms)`도 같은 계열의 가정이다. blocker가 슬롯을 잡았음을 시간으로 가정했고, 증명한 것이 아니었다.

수정(`spikes/spike-v6-transport/tests/job_claim_order.rs`):

- 시간 대기를 없애고 blocker 본문 시작 이벤트를 기다린다(`started`).
- blocker 두 개를 2.5초와 6초로 엇갈리게 해 슬롯이 한 번에 하나씩 비게 한다. 동시에 비는 두 슬롯의 claim 순서는 정의가 없는 경쟁이기 때문이다.
- 순서는 worker 이벤트가 아니라 claim 자체의 시각으로 읽는다. claim은 같은 문장 안에서 `attempt_deadline = clock_timestamp() + timeout_ms`를 쓰므로 `attempt_deadline - timeout_ms`가 claim 시각이다(`claimed_in_order`).
- 공정성 시험(`a_principal_with_a_deep_backlog_...`)에도 같은 변경을 넣었다. 첫 번째로 비는 슬롯에서 소유자는 슬롯 1개, 다른 주체는 0개를 쥐므로 의도한 속성이 그대로 검사된다.

timeout 값은 늘리지 않았다.

## 원인 2: MySQL 하네스 `expire_lease` 교착 (시험 결함)

ops09 한 번이 다음으로 끝났다(원문).

```
UPDATE `aip_wkm_ops09_17823_0`.`aip_jobs` SET lease_until = UTC_TIMESTAMP(6) - INTERVAL 1 SECOND WHERE state='RUNNING':
Server error: `ERROR 1213 (40001): Deadlock found when trying to get lock; try restarting transaction'
```

서비스 인스턴스가 같은 `aip_jobs`에서 claim(`FOR UPDATE SKIP LOCKED`)과 heartbeat를 하는 동안 관리자 UPDATE가 `state` 인덱스를 훑으면 InnoDB가 둘 중 하나를 희생자로 고른다. MySQL이 문서화한 대응은 "트랜잭션 재시작"이고 문장은 완전히 롤백된다. 서비스 쪽 경로는 이미 이 오류를 재시도한다(main 05d03214가 enqueue/cancel에도 같은 처리). 시험 하네스의 `exec`만 없었다.

수정(`crates/aip-cli/tests/mysql_worker_harness/mod.rs`): `exec`가 1213만 최대 8회 재시도(대기 50ms씩 증가). 다른 오류는 그대로 panic한다. `reclaim` 시험의 `expire_lease`와 ops09 4단계가 같은 함수를 쓴다. 원래 보고된 reclaim 실패의 원인이 이것이었는지는 로그가 없어 `확인 필요`다.

## 원인 3: `connection refused`와 SIGTERM (외부 신호)

ops09에서 `post()`의 connect가 `ConnectionRefused`로 panic한 것이 4회다(2단계 직후 `after-burst` 요청, 1단계 `pool_max=1`, 4단계 직후, 5단계 메모리 구간에서 각 1회). 같은 시점의 서비스 stderr에는 항상 다음이 있었다.

```
server: {"event":"shutdown_draining","graceMs":15000,"jobLoops":1,"requests":4}
```

서비스가 스스로 drain에 들어가면 listener를 닫으므로 새 연결은 거절된다. drain 진입 원인이 로그에 없어 먼저 원인 로그를 넣었다. 이후 실패 1건에서 확정됐다.

```
server: {"cause":"SIGTERM","event":"stop_cause"}
server: {"event":"stop_cause","cause":"stop_signal"}   <- 진단용 임시 로그, 제거함
server: {"event":"shutdown_draining","graceMs":15000,"jobLoops":1,"requests":4}
```

서비스는 SIGTERM을 받았다. 시험 자신은 SIGTERM을 보내지 않는다(`crash`와 `drop`은 SIGKILL, `pkill -9 -P`는 worker만). 같은 머신에서 다른 에이전트의 정리 작업이나 도구가 보낸 신호로 보이지만 발신자는 찾지 못했다. `kill`, `pkill` 명령행 감시(30ms 간격 ps)와 신호 발신자 pid 기록(`si_pid` 핸들러)을 걸어 25회를 더 돌렸으나 그 구간에서는 신호가 오지 않았다. 발신자는 `확인 필요`.

따라서 이 증상은 제품의 lease 인수·기동 준비·pool 초기화 결함이 아니다. 서버가 기동 준비 신호(`listening` 줄) 전에 연결을 받은 경우도 아니다(실패 연결은 모두 listening 이후, 서비스가 일하는 도중에 거절됐다). 고칠 수 있는 것은 진단뿐이라 아래를 넣었다.

- `aip service serve`(MySQL 경로 `mysql_service.rs`, PostgreSQL 경로 `lib.rs`)가 SIGTERM과 SIGINT를 받으면 drain 전에 `{"event":"stop_cause","cause":"SIGTERM"}`를 stderr에 남긴다. 이 줄이 없는 `shutdown_draining`은 신호가 아니라 내부 종료(서버 task 오류 등)다. `product/OPERATIONS.md`에 한 줄 적었다.

pools 시험의 `connection refused`도 같은 계열로 본다(관측 기록의 "같은 시험의 connection refused"). 서비스 로그가 남아 있지 않아 `확인 필요`.

## 원인 4: `mysql_graceful_shutdown` (재현 못함, 분석으로 고침)

`running()`이 `aip_jobs.state='RUNNING'`을 기다렸다. 이 상태는 claim이 끝났다는 뜻이고 worker 프로세스는 그 뒤에 뜬다. `children(pid) > 0`("job이 worker 프로세스에서 돈다")과 SIGTERM 시점이 그 틈에 걸리면 실패할 수 있다. 고치기 전 부하 아래 10회에서는 틈이 관측되지 않았다.

수정(`crates/aip-cli/tests/mysql_graceful_shutdown.rs`): `RUNNING`에 더해 본문이 첫 줄에 남기는 `effect` 이벤트를 기다린다(worker가 떠서 본문이 실행 중이라는 증거). 이벤트 이후 SIGTERM까지 시간이 길어져도 "drain이 job을 기다렸다(`took >= 1.2s`)"가 유지되도록 첫 시험의 `holdMs`를 2500에서 6000으로 올렸다. 이것은 점검 timeout이 아니라 시험 대상 job의 작업 길이다.

## 바꾼 파일

- `spikes/spike-v6-transport/tests/job_claim_order.rs`
- `crates/aip-cli/tests/mysql_worker_harness/mod.rs`
- `crates/aip-cli/tests/mysql_graceful_shutdown.rs`
- `crates/aip-service/src/mysql_service.rs`, `crates/aip-service/src/lib.rs` (`stop_cause` 로그)
- `product/OPERATIONS.md` (한 줄)

## 남은 일

- 외부 SIGTERM의 발신자. 다음 번 나오면 `stop_cause` 줄과 같은 시각의 다른 에이전트 작업을 대조하면 된다.
- 원래 보고된 reclaim과 pools 실패는 재현하지 못했다. 위 두 원인이 맞는지는 같은 증상이 다시 나올 때 `stop_cause`와 1213 여부로 판별한다.
