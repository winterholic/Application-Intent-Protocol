# 운영 지표와 장애 대응

이 문서는 현재 AIP 지표를 사용하는 운영 샘플이다. 실제 운영 SLO, 장시간 성능 또는 가용성 인증이 아니다. 별도 대시보드 서버를 AIP에 내장하지 않고 Prometheus/Grafana 또는 OTLP collector를 활용한다.

## 수집과 대시보드

`/metrics`는 운영자가 설정한 전용 Bearer token을 요구한다. 외부 노출을 제한하고 토큰은 환경 변수 또는 접근 제한된 secret 파일에서 관리한다. trace/metric exporter의 HTTP collector는 신뢰한 내부 네트워크에 두고 외부 연결은 HTTPS를 사용한다. exporter 실패를 서비스의 데이터 처리 성공으로 해석하지 않는다. OTLP trace와 metric resource에는 같은 프로세스별 임의 `service.instance.id`가 포함된다. 복제본 및 재시작의 누적 시계열을 구분하며, hostname·PID·tenant 값은 포함하지 않는다. 서비스 전체 집계는 instance를 구분해 rate를 계산한 뒤 합산한다. trace/metric 전송은 신호별 최대 한 건씩 독립적으로 진행하므로 한쪽의 HTTP 지연이 다른 쪽의 전송을 직렬로 막지 않는다. trace 큐 용량과 HTTP timeout은 기존과 같으며, 종료 시 남은 trace는 flush를 시도하고 진행 중 metric snapshot은 취소될 수 있다. 영속 저장·전송 재시도·완전한 종료 전달을 보장하지 않는다. `traces`/`metrics`별 실패 횟수와 기존 전체 실패 횟수는 같은 카운터 표본에서 계산한다. 실패는 HTTP 배치 기준이며 손실 span/point 개수 또는 미전달 데이터의 정확한 수가 아니다. 종료 중 취소된 metric snapshot은 HTTP 실패로 세지 않는다.

아래 PromQL은 현재 metric 이름에 맞춘 예시다. scrape 간격에 맞춰 rate window를 조정한다. 트래픽이 없는 구간의 비율은 성공률 100%로 간주하지 않는다.

| 패널 | PromQL |
|---|---|
| 요청 처리량 | `sum(rate(aip_requests_total[5m]))` |
| route별 처리량 | `sum by (route)(rate(aip_requests_total[5m]))` |
| HTTP 5xx 비율 | `sum(rate(aip_requests_total{status=~"5.."}[5m])) / sum(rate(aip_requests_total[5m]))` |
| 연결 중단 | `sum(rate(aip_requests_total{status="0",route!="overflow"}[5m]))` |
| AIP 오류 종류 | `sum by (code)(rate(aip_requests_total{code!=""}[5m]))` |
| route별 p50 | `histogram_quantile(0.50,sum by (route,le)(rate(aip_request_duration_seconds_bucket[5m])))` |
| route별 p95 | `histogram_quantile(0.95,sum by (route,le)(rate(aip_request_duration_seconds_bucket[5m])))` |
| route별 p99 | `histogram_quantile(0.99,sum by (route,le)(rate(aip_request_duration_seconds_bucket[5m])))` |
| job 실패/재시도 | `sum by (operation,state)(rate(aip_jobs_total{state=~"FAILED|RETRY"}[5m]))` |
| job 실행 p95 | `histogram_quantile(0.95,sum by (operation,le)(rate(aip_job_duration_seconds_bucket[5m])))` |
| OTLP 큐 손실 | `sum(increase(aip_otlp_spans_dropped_total[5m]))` |
| OTLP 배치 실패 | `sum(increase(aip_otlp_export_failures_total[5m]))` |
| OTLP 신호별 배치 실패 | `sum by (signal)(increase(aip_otlp_signal_export_failures_total[5m]))` |
| PostgreSQL 연결 획득·반납 진행 중 | `sum by (phase)(aip_db_pool_in_flight)` |
| PostgreSQL 풀 획득·반납 p95 | `histogram_quantile(0.95,sum by (phase,le)(rate(aip_db_pool_operation_duration_seconds_bucket[5m])))` |
| PostgreSQL 풀 오류·취소 | `sum by (phase,result)(rate(aip_db_pool_operations_total{result!="ok"}[5m]))` |
| MySQL 연결·트랜잭션 획득 진행 중 | `sum by (kind)(aip_mysql_pool_in_flight)` |
| MySQL 연결·트랜잭션 획득 p95 | `histogram_quantile(0.95,sum by (kind,le)(rate(aip_mysql_pool_acquisition_duration_seconds_bucket[5m])))` |
| MySQL 연결·트랜잭션 획득 오류 | `sum by (kind,result)(rate(aip_mysql_pool_acquisitions_total{result!="ok"}[5m]))` |
| job supervisor 오류·timeout | `sum by (backend,lane,outcome)(rate(aip_job_supervisor_waits_total{outcome=~"error|timeout|cancelled"}[5m]))` |
| job settlement 미확정 | `sum by (backend,event)(increase(aip_job_settlement_events_total{event=~"ack_unknown|abandoned_unknown"}[5m]))` |
| 요청 로그 큐 손실 | `sum(increase(aip_request_log_dropped_total[5m]))` |

히스토그램은 bucket 추정값이며 job attempt duration은 queue wait 또는 사용자 완료 지연과 다르다. HTTP 200에 AIP 오류가 포함될 수 있어 HTTP 상태와 wire code를 함께 본다. `overflow` 또는 `unknown` label은 지표 세분화 손실의 신호다. PostgreSQL 풀 gauge는 현재 poll되어 종료되지 않은 acquire/release 작업 수의 프로세스 단위 합계이고, 연결 점유율 또는 대기열 길이가 아니다. acquire 소요 시간은 semaphore 대기, idle 연결 선택 및 필요 시 새 연결 생성을 모두 포함하고 release는 세션 reset을 포함한다. histogram은 성공·실패·취소 모두 포함하며 poll 전 drop된 future 및 명시적 release 없이 버려진 lease는 duration 표본에 포함하지 않는다. 30초 초과 표본은 +Inf bucket에 포함된다. scrape와 OTLP는 같은 phase snapshot을 사용하나 outcome counter와 원자적 일치를 보장하지 않는다. MySQL/MariaDB 계열은 기존 bounded checkout 및 transaction-start wrapper에 한해 `connection`/`transaction`별 elapsed histogram과 poll 중 gauge를 제공한다. 성공·오류·timeout·poll 후 취소를 모두 포함하며 poll 전 drop은 제외한다. transaction 획득은 driver의 트랜잭션 시작까지 포함한다. 순수 대기 시간, pool occupancy, lease 전체 수명, 반납/reset 시간이나 모든 driver 내부 작업을 측정하는 것은 아니다. scrape와 OTLP의 gauge/histogram은 동일 snapshot 형식이며 별도 outcome counter와 원자적으로 일치하지 않을 수 있다. queue depth, oldest job age, 실제 pool occupancy, 순수 semaphore 대기 시간, RSS, cgroup pressure, DB lock wait 및 실제 provider usage는 위 지표만으로 추정할 수 없다. 별도 인프라 exporter를 사용하거나 검증된 gauge를 추가해야 한다.

알림 예시(초기 조사 신호이며 SLO가 아님): 5분 동안 export failure 증가, span drop 증가, 배포 후 반복되는 CONTRACT_MISMATCH/SCHEMA_MISMATCH/COMMIT_UNKNOWN, scrape 자체의 실패. 실제 latency/error alert threshold는 기준 부하 결과와 운영 요구를 확보한 후 결정한다.

## 장애별 대응

| 신호 | 대응 |
|---|---|
| OTLP 전송 실패/큐 손실 | collector 상태, TLS, 네트워크와 timeout 확인. 요청 처리 성공률은 별도로 확인. 손실 배치가 자동 복구된다고 가정하지 않는다. |
| WORKER_BUSY/기한 초과 | 동시성 한계, worker runtime 시작, sandbox, pool wait와 cgroup pressure를 분리 확인. PostgreSQL acquire p95/in-flight와 timeout/connect outcome을 함께 보고, release p95/in-flight와 reset/cancelled outcome으로 정리 경합을 구분한다. MySQL은 kind별 획득 p95/in-flight와 outcome을 별도 DB exporter와 함께 본다. 제한을 무조건 높이지 않는다. |
| COMMIT_UNKNOWN | 같은 key/body와 원래 fingerprint를 유지하여 결과를 확인한다. 새 key로 무조건 재실행하지 않는다. |
| SCHEMA_MISMATCH/DEPLOYMENT_CHANGED | 추가 migration을 멈추고 배포 marker, schema drift와 승인한 digest를 비교한다. |
| 의존성 보안 실패 | 실제 lockfile 재생성 및 보안 검사 재실행. 취약점 무시나 yanked 버전 강제 허용으로 gate를 통과시키지 않는다. |

## 부하 및 회복력 측정 계획

격리된 테스트 DB와 provider fixture를 사용한다. commit SHA, binary SHA, SDK/binding, engine version, worker limits, hardware/OS와 dataset seed를 기록한다. 같은 baseline과 candidate를 동일 조건에서 비교한다.

1. 단일 사용자 warmup 이후 read/write/aggregate/job/file/event 혼합 workload를 실행한다. 분포는 실제 서비스 사용 패턴에서 결정한다.
2. concurrency 단계별 p50/p95/p99, 처리량, 오류 code, RSS/CPU, pool wait, job age, DB lock wait를 기록한다. overload 시 reject/backpressure와 recovery를 분리 측정한다.
3. 고정 부하 soak에서 메모리·FD·worker·connection 수의 추세를 관찰한다. 기준 시간과 pass threshold는 사전 승인한다.
4. DB 연결 손실, commit 응답 유실, provider timeout, collector 503, worker crash, queue backlog 및 slow consumer를 격리 환경에서 주입한다. 이후 원래 workload가 회복되는지 확인한다.
5. 결과에는 실제 표본 수, 실패, 제외 조건, 재현 명령, CI run 및 artifact SHA를 남긴다. 미실행 칸은 미실행으로 표시한다.

## 배포·설정·지원 gate

Linux/macOS의 실제 설치 artifact와 architecture를 분리 검증한다. fresh install, upgrade, rollback/restore, worker sandbox, Node/Python 의존성, PostgreSQL/MySQL engine 및 optional feature를 각 환경에서 확인한다. Windows 또는 새 DB 지원은 검증 없이 추가하지 않는다.

설정 변경은 새 프로세스의 검증/기동으로 반영한다. 운영 중 임의 설정 변경이나 feature flag로 기존 권한·schema fence·fingerprint를 우회하지 않는다. secret은 로그와 지표에서 제외하고 변경 시 restart/readiness 및 기존 작업의 recovery를 점검한다. Release gate와 지원 범위 판단은 정확한 artifact/CI SHA에 묶는다. 소스 반영, 역사적 CI 통과, 현재 head 통과, 실제 운영 검증은 서로 다른 상태다.
