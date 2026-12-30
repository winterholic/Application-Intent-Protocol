# FINAL-06: Graceful shutdown

## 결함 (재현)

감사 항목 A3: 서버 task가 종료 신호에서 `drop(listener)` 직후 `requests.shutdown(); background.shutdown()`을 불러 진행 중인 요청과
worker를 즉시 abort했다. `/ready` 전환, 새 job claim 중지, drain이 없었다.

먼저 재현 테스트(`spikes/spike-v6-transport/tests/graceful_shutdown.rs`)를 쓰고 수정 전 코드에서 실패하는 것을 확인했다.

```
an_in_flight_request_finishes_during_shutdown   -> FAILED  no reply: ""            (연결이 그냥 닫힘)
a_running_job_finishes_inside_the_grace         -> FAILED  {"attempt":1,"leased":true,"state":"RUNNING"}  (job이 중단됨)
```

## 수정

종료 순서(`Server::shutdown`, PostgreSQL 서비스와 MySQL 서비스가 같은 경로를 쓴다).

1. `/ready`가 503 `{"ok":false,"status":"draining"}`. `/health`는 200 유지. wire 오류 코드는 추가하지 않았다.
2. 새 연결 수락을 멈춘다. 이미 커널 대기열에 있던 연결은 받아서 처리하고, 한 바이트도 보내지 않은 연결은 바로 닫는다.
3. 새 job claim 중지: `durable::supervisor`(PostgreSQL)와 `relational_jobs.supervise()`(MySQL `begin_drain`)가 claim과 maintenance를 멈춘다.
4. 진행 중인 요청과 job이 `limits.shutdown_grace_ms`(기본 15000, 최대 300000, 0이면 즉시 중단) 안에 끝나기를 기다린다.
5. 제한을 넘으면 중단한다. job은 RUNNING과 lease를 쥔 채 남고 worker process는 정리된다(Worker `Drop`이 process group을 죽인다).
   lease(30초)가 끝나면 다른 인스턴스가 다음 attempt로 인수한다. effect journal 키가 같은 효과의 중복을 막는다. exactly-once는 주장하지 않는다.
6. DB pool을 닫는다. 결과를 `shutdown_draining` / `shutdown_complete`(drained, abortedRequests, abortedJobLoops, elapsedMs) 로그로 남긴다.
7. 장기 연결(SSE, WebSocket, Socket.IO)은 종료 신호에서 닫는다. SSE는 `: close: server shutdown`, WebSocket과 Socket.IO는 1001(going away).

바뀐 파일: `src/{shutdown.rs(new),server.rs,lib.rs,infrastructure.rs,health.rs,durable.rs,relational_jobs.rs,realtime.rs,socketio.rs}`,
`crates/aip-service/src/{infrastructure.rs,mysql_jobs.rs}`. 설정 키 `limits.shutdown_grace_ms`는 additive(기존 설정은 그대로 유효).

## 검증

PostgreSQL 17 (로컬), `spikes/spike-v6-transport`:

| 테스트 | 확인하는 것 |
|---|---|
| `graceful_shutdown::an_in_flight_request_finishes_during_shutdown` | 종료 중에도 진행 중 요청이 응답을 받는다 |
| `a_running_job_finishes_inside_the_grace` | 실행 중 job이 grace 안에 끝나 정산된다 |
| `a_draining_server_is_not_ready_accepts_nothing_and_claims_nothing` | `/ready` 503 draining, 새 연결 없음, 새 job은 QUEUED attempt 0으로 남고 다른 인스턴스가 처리 |
| `a_job_past_the_grace_is_aborted_and_taken_over_without_repeating_its_effect` | grace 초과 시 RUNNING+lease, worker 소멸, lease 만료 뒤 인수(attempt 2), 효과 event 1건 |
| `a_server_sent_event_stream_is_closed_for_reconnect_on_shutdown` | SSE가 `: close: server shutdown`으로 닫힘 |
| `realtime::tests::a_server_drain_closes_sse_and_websocket_streams_for_reconnect` | SSE와 WebSocket close 프레임 |

네이티브 서비스 경로: `product/tests/ops06-graceful-shutdown.test.mjs` (SIGTERM 중 요청 응답, job 정산, exit 0, grace 초과 시 RUNNING|1|true).
MySQL 경로: `crates/aip-cli/tests/mysql_graceful_shutdown.rs` (로컬 MySQL 8.4 컨테이너, 2 passed).

기존 테스트 두 개가 옛 의미(종료하면 즉시 abort)를 고정하고 있어 새 의미로 바꿨다.
- `configured_server.rs::chosen_port_conflict_and_shutdown_close_listener_and_incomplete_request`: 반쯤 받은 요청은 자기 5초 제한까지 drain되어
  `WIRE.REQUEST_TIMEOUT` 응답을 받는다. 성공 응답이 아니어야 한다는 단정은 유지.
- `extension_lifetime.rs::shutdown_case`: 응답 없는 worker 요청은 5초 extension deadline까지 drain되고 worker가 정리된다.

## 보장 범위

`product/OPERATIONS.md`의 "종료(graceful shutdown, FINAL-06)" 절에 정상 종료, 제한 시간 초과, 비정상 종료(SIGKILL, crash)별 보장 표를 적었다.
비정상 종료에는 drain이 없고, 복구는 lease 만료 뒤 인수와 effect journal에 의존한다.

## 하지 않은 것

- lease 반납(grace 초과 시 lease를 즉시 풀어 인수를 앞당기는 것). 현재는 lease 만료(최대 30초)를 기다린다.
- 두 번째 신호로 즉시 강제 종료.
- operation stream은 grace 안에서 끝까지 drain하며 신호에서 먼저 닫지 않는다.

## Linux, MySQL 검증 (CI)

ops-gaps.yml run 52069125883 (e3bf1a35, workflow_dispatch on main), 전 job success.
- `service-postgres-17` 단계 "Graceful shutdown and the request time budget ... (FINAL-06, FINAL-07)": `graceful_shutdown`, `db_budget`, `ops06-graceful-shutdown.test.mjs` success.
- `service-mysql-84` 단계 "Graceful shutdown on MySQL ..." (Bubblewrap 아래 Node worker, 실제 `aip service serve` 프로세스 SIGTERM): `mysql_graceful_shutdown` 2건 success.
- managed worker의 Linux 전용 경로(별도 managed-worker workflow)는 이 변경으로 직접 dispatch하지 않았다(확인 필요: 해당 workflow가 종료 경로를 다루는지).

커밋: b98e35ef(FINAL-15), f2a81b38(FINAL-06), e3bf1a35(FINAL-07). 모두 main에 push됨.
