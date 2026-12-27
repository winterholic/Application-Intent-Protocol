# FINAL-15 (toxiproxy 부분): ops-gaps `service-postgres-17`의 bind 충돌

## 증상

ops-gaps.yml run 52053737048 (a1251b5a), job `service-postgres-17`에서 `product/tests/ops09-network-partition.test.mjs`의 5개 테스트가 모두
`toxiproxy POST /proxies: 500 listen tcp 127.0.0.1:55660: bind: address already in use`로 실패했다. 다른 job은 성공했다.

## 원인

워크플로가 toxiproxy의 listen 주소(`127.0.0.1:55660`)를 `--network host`로 띄웠고, 55660은 Linux의 임시(ephemeral) 포트 범위
`32768-60999` 안에 있다. 앞선 soak 단계들이 만든 클라이언트 연결이 55660을 자기 출발 포트로 쥐고 있으면, 커널은 그 포트를 listen 용도로
bind 하지 못하게 한다. 즉 포트가 "다른 서버가 쓰는 중"이 아니라 "다른 연결의 출발 포트"여서 생기는 우연한 충돌이다.

### 재현 (Linux, 로컬 docker)

임시 포트 범위를 55660 한 개로 좁히면 결정적으로 재현된다. Go 프로그램이 로컬 listener에 접속한 뒤, 자기 출발 포트에 `net.Listen`을 한다.

```
docker run --sysctl net.ipv4.ip_local_port_range="55660 55660" golang:alpine ...
client source 127.0.0.1:55660
listen on the client's source port: listen tcp 127.0.0.1:55660: bind: address already in use
```

CI의 오류 메시지와 같은 `bind: address already in use`다.

## 수정 (원인 제거, 테스트를 느슨하게 하지 않음)

- `.github/workflows/ops-gaps.yml`: BIND와 LISTEN을 `127.0.0.1:25660`으로 옮긴다. 25660은 임시 범위(Linux 32768-60999, macOS 49152-65535) 밖이다.
- `.github/workflows/long-soak.yml`: 같은 이유로 55660을 25660, MySQL soak의 55661을 25661로 옮긴다.
- `product/tests/ops09-network-partition.test.mjs`: 기본값을 25660으로 바꾸고, 시작할 때 bind/listen 포트가 이 호스트의 임시 범위
  (Linux `/proc/sys/net/ipv4/ip_local_port_range`, macOS `sysctl net.inet.ip.portrange.first/last`) 안이면 이유를 적은 메시지로 즉시 실패시킨다.
  같은 실수가 다시 들어오면 CI에서 무작위로 터지는 대신 첫 줄에서 설명과 함께 실패한다.

## 검증

- 로컬: docker toxiproxy 컨테이너(`-p 127.0.0.1:25660:25660`), 업스트림 PostgreSQL 17.

```
node --test product/tests/ops09-network-partition.test.mjs
ℹ pass 5 / fail 0
OPS09_PARTITION: blackhole slowest 5006 ms, reset 7 ms, closed 4 ms
```

- CI 재검증: ops-gaps.yml run 52069125883 (e3bf1a35, workflow_dispatch on main), 전 job success. `service-postgres-17`의 toxiproxy 단계
  "Network partition between the service and PostgreSQL through toxiproxy (OPS-09)"가 success (이전 run 52053737048은 5건 모두 EADDRINUSE).

커밋: b98e35ef (main).

## 후속: 장기 soak의 principal 분할, retained job 상한, MySQL enqueue 교착

### 1. 10,000 상한은 장기 운영에 맞지 않았다 (계산과 실측)

기존 soak는 job principal을 5개로 나눠 `principal당 10,000` 상한을 피했다(첫 run이 약 80분 뒤 상한에 걸렸다). 이를 시험 조건의 문제로만 보지 않고 상한의 의미를 계산했다.

- 결과 TTL 24시간 뒤 collector가 payload를 비우고, 행은 멱등 key만 남은 tombstone으로 30일 뒤 삭제된다. 이전 상한은 `COUNT(*)`로 tombstone까지 세었으므로 정상 상태 한계가 `10,000 / 31 = 약 322 job/일/principal`이었다. 서비스 계정 하나가 하루 수만 job을 만드는 운영은 불가능했다. (service/trigger principal은 상한 제외라서 이 경우에만 영향이 없었다.)
- 재현: `spikes/spike-v6-transport/tests/job_retention.rs`의 tombstone 시험은 수정 전 `WIRE.QUOTA_EXCEEDED`로 실패(10,000개 만료 행 뒤 enqueue 거부).
- 수정: 상한이 "결과를 아직 가진 job"(active 이거나 결과 TTL 안)만 세고, 값은 `limits.jobs_retained`(기본 10,000, 1 이상 10,000,000 이하)로 설정한다. PostgreSQL 수락의 3개 질의를 1개로 합쳤다. 기본 10,000은 유지하므로 비service principal의 지속 처리량은 약 10,000 job/일이고 그 이상은 설정을 올려야 한다(결정 사항으로 보고).
- 실측(PG 17, 로컬): 수락 시 principal 행 계수 비용은 행 수에 선형(1,000행당 약 0.1 ms). 30만 행 53 -> 37 ms, 100만 행 120 -> 89 ms. collector의 payload 비우기는 테이블 전체를 훑어 100만 행에서 631 ms/분. 상세 표는 `product/MANAGED-EXECUTION.md`의 "작업 보존과 처리량".
- 남은 한계(문서화): payload 비우기는 분당 1,000건(전체 합 약 144만 job/일), 정리 훑기는 `state`나 `result_expires_at` 인덱스가 없어 O(테이블). 수백만 행 이후 인덱스를 권장하며 스키마 변경은 하지 않았다.
- soak는 principal 1개로 줄이고 `limits.jobs_retained: 50000`을 설정한다(2 job/s x 270분 = 32,400 보유). 단일 서비스 계정 부하를 그대로 시험하며 시험 조건을 느슨하게 한 것이 아니다.

### 2. MySQL enqueue 교착: healthy DB에서 `WIRE.DB_UNAVAILABLE`

run 52049899940(df441144, 수정 전)의 MySQL job이 `no_unexpected_error_codes`로 실패했다. 장애 창 밖에서 enqueue `WIRE.DB_UNAVAILABLE`가 342건(P 151, N 191), 서버 로그는 `errno 1213`(InnoDB deadlock victim).

- 원인: `aip_jobs`에 `owner` 인덱스가 없어 수락의 `COUNT/SUM`이 SERIALIZABLE 트랜잭션 안에서 전체 테이블을 훑고 모든 principal 행에 공유 잠금을 걸었다. 동시 insert가 서로 교착.
- 재현(로컬 MySQL 8.4): 5 principal, 24 동시 lane 시험 `concurrent_enqueues_of_several_principals_never_answer_db_unavailable_on_a_healthy_database`가 수정 전 960건 중 709건 `DB_UNAVAILABLE`.
- 수정: (a) `aip_jobs_owner (owner)` 인덱스(새 배포는 생성, 기존 배포는 `adopt-external --apply` 재실행; 없어도 동작은 하나 느리고 교착이 재발), (b) 교착 희생자가 된 enqueue/cancel은 전체 롤백되고 멱등이므로 요청 안에서 최대 5번 재시도. 수정 뒤 같은 시험(lane당 15건)이 3회 연속 360/360 ok. 서버 로그에는 1213이 17~24건 남지만 모두 재시도로 흡수되어 클라이언트에는 보이지 않는다. 즉 재시도가 없으면 교착은 여전히 일어나므로 인덱스는 줄이는 수단이고 재시도가 보장 수단이다.
- 재채용 시험 `readopting_adds_the_owner_index_to_an_older_job_table_on_mysql` 통과.

### 3. run 52049899940 (수정 전, 190분, df441144)

| | PostgreSQL | MySQL |
|---|---|---|
| 판정 | PASS | FAIL (`no_unexpected_error_codes`) |
| 시도 / 장애 | 286,012 / 37 | 269,834 (논리 실패 2건: 확인 못한 enqueue, 허용) |
| read p50/p95/p99 | 19/34/53 ms | p99 64 ms |
| write p50/p95/p99 | 23/42/62 ms | p99 94 ms |
| bundle p50/p95/p99 | 25/45/64 ms | p99 100 ms |
| enqueue p50/p95/p99 | 35/56/196 ms | 33/53/161 ms |
| job | 22,934 enqueue, 전부 성공, settle p50 674 / p99 3,933 ms | 22,929 enqueue, 22,927 성공 |
| RSS 증가 | +420 KiB / -144 KiB | +996 KiB |
| DB 연결 최대 | 23 | 확인 필요 (결과 파일 소실) |
| 중복 효과 | 0 | 0 |

(PG 쪽 backlog: 큐 깊이 최대 33, 중앙값 1. 정상 종료 18-19 ms.) 기계 정지로 원본 결과 파일(`/private/tmp`)이 지워져, 위 값은 판독 당시 기록을 옮긴 것이다.

### 4. long-soak.yml 재실행 (수정 뒤): run 52083262543 (b674298f, 190분, both)

두 backend 모두 190분 부하, 37개 fault(worker kill 13, db kill 8, partition 8, graceful restart 4, crash restart 4)를 주입했다. 처리량은 부하 하네스가 정한 값(API lane 4개, job 2/s)이며 한계 시험이 아니다.

| | PostgreSQL 17 | MySQL 8.4 |
|---|---|---|
| 판정 | **FAIL** (1건, 아래) | **PASS** |
| 시도 / 처리량 | 286,625 / 25.1 시도/s | 270,846 / 23.8 시도/s |
| 정상 | 286,484 | 270,709 |
| 장애 창 안 실패 | 141 / 22,211 (0.63%, 상한 5%) | 137 / 20,953 (0.65%) |
| 장애 창 밖 논리 실패 | 0 / 286,485 | 0 / 270,709 |
| 오류 코드 | `DB_UNAVAILABLE` 138, `COMMIT_UNKNOWN` 1, transport 1 (모두 창 안), **`WIRE.INTERNAL` 1** | `DB_UNAVAILABLE` 136, transport 1 (모두 창 안) |
| read p50/p95/p99 | 18 / 33 / 52 ms | 25 / 41 / 54 ms |
| write p50/p95/p99 | 22 / 41 / 60 ms | 41 / 65 / 81 ms |
| bundle p50/p95/p99 | 24 / 43 / 63 ms | 44 / 70 / 87 ms |
| enqueue p50/p95/p99 | 35 / 56 / 210 ms | 45 / 74 / 240 ms |
| events_read p50/p95/p99 | 17 / 32 / 52 ms | 25 / 41 / 53 ms |
| 지연 drift (처음 1/3 대 마지막 1/3 중앙값) | read 18 -> 19, write 22 -> 23, enqueue 29 -> 45 ms | read 25 -> 25, write 35 -> 48, enqueue 36 -> 59 ms |
| job | 22,931 enqueue, 22,931 성공, 실패 0, settle p50 674 / p99 3,922 ms | 22,927 enqueue, 22,927 성공, 실패 0, settle p50 661 / p99 3,915 ms |
| backlog (대기+실행 job) | 최대 17, 중앙값 1 | 최대 14, 중앙값 1 |
| DB 연결 (runtime 역할) | 최대 22 (상한 48), 종료 시 20 | 최대 18, 종료 시 3 |
| RSS 증가 (warmup 뒤, A / C) | +80 KiB / -188 KiB (상한 64 MiB), B는 epoch 9개 모두 +-300 KiB 안 | +476 KiB / +292 KiB |
| fd 증가 | A -3, C 0 | A -2, C 0 |
| 정확히 한 번 | stamp 중복 0, bundle 중복 0, event 중복 0, 행 없는 ack 0 | 동일하게 0 |
| 장애 뒤 회복 | 재시작 8회 뒤 orphan 0, DB kill 148 연결 종료 뒤 pool이 재연결, 종료 시 worker/연결/process 잔존 0 | orphan 0, 24 연결 종료 뒤 재연결, 잔존 0 |
| graceful 종료 | A/B/C SIGTERM 66 ms, code 0 | 44 ms, code 0 |

이전 run(52049899940, 수정 전) 대비: MySQL의 장애 창 밖 enqueue `DB_UNAVAILABLE` 342건이 0건이 되었고, 판정이 FAIL에서 PASS로 바뀌었다. 단일 job principal(alice) 22.9k job이 `limits.jobs_retained: 50000` 아래에서 거부 없이 처리됐다(이전에는 약 80분 뒤 상한에 걸렸다).

#### PostgreSQL의 FAIL 1건: 죽은 연결의 SQLSTATE 57P01이 `WIRE.INTERNAL`

`write@N`의 멱등 조회 한 건이 `{"code":"WIRE.INTERNAL","msg":"멱등 조회 실패(sqlstate 57P01)","retry":"later"}`를 받았다. 57P01은 `pg_terminate_backend`(db kill fault)로 backend가 끊긴 연결에서 나오는 `admin_shutdown`이다. 쓰기 경로의 `db_err`와 읽기 경로 `rows_of`가 연결 끊김 SQLSTATE(57P01-03, 클래스 08)와 SQLSTATE 없는 소켓 닫힘을 `WIRE.INTERNAL`로 분류했고, 클라이언트는 재시도 가능한 `DB_UNAVAILABLE`을 받아야 한다. 커밋 전이라 아무것도 커밋되지 않았다. 하네스는 이를 장애 창 안에서도 허용하지 않는다(`INTERNAL`은 창 코드가 아님). 이전 run의 PG는 같은 fault로 이 경우를 만나지 않았다. 확률이 낮은 경합이다.

- 재현: `spikes/spike-v3-write/tests/connection_loss.rs`. 다른 연결에서 `pg_terminate_backend`로 끊은 연결에 `classify_write_error`를 적용하면 수정 전 `WIRE.INTERNAL`, 수정 뒤 `WIRE.DB_UNAVAILABLE`.
- 수정: `spike_v2_read::connection_lost`(57P01/02/03, 08xxx, SQLSTATE 없는 closed)를 만들고 `db_err`(커밋 단계 `"커밋"`은 제외, 그쪽은 `send_commit`이 COMMIT_UNKNOWN을 유지)와 `rows_of`가 `WIRE.DB_UNAVAILABLE`을 돌려준다.
- 이 수정은 soak 이후에 들어갔으므로 위 PostgreSQL FAIL은 수정 전 코드의 결과이고, 수정 뒤 soak는 다시 돌리지 않았다(지시된 1회를 썼다). 확인 필요: 수정 뒤 PG soak 1회.
