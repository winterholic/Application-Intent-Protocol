# FINAL-07: Pool, deadline, backpressure

## 재현

### A2. `tenancy::apply_to`가 checkout deadline 밖

`pool.rs` `acquire_inner`는 checkout과 connect에 `timeout_at(deadline)`을 쓰지만, 연결을 내주기 직전의 `tenancy::apply_to`(DB 왕복 1회)는
deadline 밖이라, 멈춘 연결에서는 제한 없이 기다렸다.

`pool.rs` 테스트에 바이트를 삼키는 TCP proxy를 두고 재현했다(`tenant_context_on_a_reused_connection_...`, `..._new_connection_...`).

```
the checkout was still waiting for the tenant context after 4 s     (수정 전, 두 테스트 모두 FAILED)
```

수정: `apply_tenancy_within(connection, deadline)`이 `timeout_at(deadline, apply_to)`로 감싼다. 시간 초과는 `PoolError::Timeout`,
오류는 `Connect`. 중간에 끊긴 연결은 프로토콜 상태를 알 수 없으므로 반환하지 않고 drop한다(재사용 금지). 수정 뒤 두 테스트 통과,
같은 연결이 아닌 다른 backend pid로 다음 checkout이 성공하는 것까지 단정한다.

### 중첩된 독립 timeout이 REQUEST_TIMEOUT(5초) 전체를 넘는가

`tests/db_budget.rs`: DB 앞에 모든 서버->클라이언트 chunk를 `delay`만큼 늦추는 proxy를 두어 왕복마다 비용을 만든다. 각 경로를 connect부터
마지막 바이트까지 재서, REQUEST_TIMEOUT + 600ms를 넘는지 본다. 수정 전(warm pool, 왕복 1.2초):

| 경로 | 수정 전 | 수정 후 |
|---|---|---|
| `/apply` | 5616 ms | 5001 ms |
| `/apply` (write extension) | 9221 ms | 5002 ms |
| `/status` | 7222 ms | 5001 ms |
| `/read` | 3407 ms | 3411 ms |

(왕복 0.7초에서 write extension은 6231 -> 5002 ms. cold pool도 같은 모양.) 원인은 경로 안의 단계들이 각자 새 상대 timeout을 쓰거나(5초
`DB_PREFLIGHT_TIMEOUT`, 직접 쓰기 2초, write extension 선언 deadline, release reset 2초) 아예 제한이 없어서, 합이 요청 예산을 넘는 것이다.
`/status`는 단계 하나하나가 기한 안인데도 왕복 6회가 쌓여 7.2초가 걸렸다.

## 수정

새 모듈 `src/budget.rs`: 요청 단위 task-local cell에 요청 끝 시각을 두고, 각 단계가 `min(자기 제한, 요청 남은 시간)`을 쓴다.
cell은 연결 task마다 만들고, 제한된 요청이 확정되는 지점(SSE, WebSocket, operation stream, object 전송이 갈라져 나간 뒤)에서 `budget::set(deadline)`을 한다.
operation stream은 `clear()`한다. 요청 밖(job, 라이브러리 호출, 테스트)에는 cell이 없어 모든 단계가 이전 제한 그대로다.

적용한 지점(재현으로 확인된 경로와 같은 모양의 단계):
- 직접 쓰기 `handle_sql_write`의 2초 상수, `/status` 조회, 실행 전 `clock_timestamp()`, relational `backend.now()`, operation 권한 조회.
- `release`의 reset(ROLLBACK, DISCARD ALL): 예산이 끝났으면 기다리지 않고 연결을 폐기한다(DB는 스스로 롤백한다).
- 선언된 deadline(read budget, operation, extension, write extension): `budget::declared` 규칙. 선언값이 `REQUEST_TIMEOUT` 이하이면 남은 예산으로
  자르고, 더 길게 선언한 것(sema가 read operation에 최대 30초까지 허용한다)은 계약이므로 시작 시점부터 그대로 존중한다.

하지 않은 것: timeout을 늘려 가리지 않았다. job 경로와 stream의 setup deadline(`stream_transport.rs`), MySQL relational adapter 내부는 같은 방식으로 훑지 않았다
(db_budget이 재현한 경로만 고쳤다. 확인 필요).

## DB 단절 뒤 회복, readiness와 liveness

`db_budget`의 두 번째 단계: proxy가 모든 연결을 한꺼번에 끊고 새 연결을 거부한다.
- `/ready`: 503 `{"status":"unready","code":"WIRE.DB_UNAVAILABLE"}`, 2.6초 안에 응답.
- `/health`: 계속 `live` (DB에 의존하지 않음).
- 단절 중 `/read`: `WIRE.DB_UNAVAILABLE`, 요청 예산 안에 끝남.
- DB가 돌아오면 재시작 없이 pool이 새 연결을 열어 `/read`가 성공하고 `/ready`가 `ready`로 돌아온다.

## 검증

```
cargo test --locked --features test-db --test db_budget
test result: ok. 1 passed (79 s)
cargo test --locked --features test-db --lib pool::
test result: ok. 16 passed
```

전체 `spikes/spike-v6-transport` 테스트(`--features test-db --no-fail-fast`): 581 passed 이후 spike-0-ts에 `npm ci`로 tsc를 설치해 v12-v16 5건도 통과(로컬 PostgreSQL 17).
`db_query_lifetime`, `db_connect_lifetime`, `db_commit_lifetime`(기존 침묵 SQL/connect/commit 사례)도 통과.

CI: ops-gaps.yml run 52069125883 (e3bf1a35, workflow_dispatch on main), 전 job success. `service-postgres-17`의 `db_budget` 단계 success.

커밋: e3bf1a35 (main).

## 후속 감사: 남은 독립 timeout 경로 (기계 정지 뒤 재개)

`db_budget`이 다룬 직접 route 밖에서 요청마다 자기 timeout을 따로 쓰던 경로를 감사했다. 지연 proxy(모든 DB 응답 700 ms, 1200 ms)로 각 route를 접속부터 마지막 바이트까지 쟀다.

| 경로 | 결과 | 조치 |
|---|---|---|
| durable job (`/jobs/enqueue`, `status`, `result`, `cancel`) | 5.00 s에 typed `WIRE.DB_UNAVAILABLE`, 예산 안 (바깥 5 s 한도가 이미 있음) | 회귀 `db_budget_jobs`만 추가 |
| object control (`/objects/sign` 등) | 재현: 5.0 s에 **빈 응답으로 연결이 닫힘**. 이 route는 `budget::set` 이전에 분기하고, 단계마다(validate, register, ledger, validate) 자기 한도를 가진다. private object 응답은 ingress deadline 이후에는 쓰지 않으므로, deadline까지 간 요청은 typed 코드를 못 쓴다 | `budget::set(deadline - 400 ms)`로 예산을 응답 쓰기 여유만큼 앞당기고, `validate_owner`를 `budget::timeout`으로, `Pool::acquire()`를 남은 예산으로 제한. 수정 뒤 4.60 s에 typed `WIRE.DB_UNAVAILABLE` |
| operation stream setup (`stream_transport.rs`) | 코드 검토: setup의 pool 획득, fence, 시계 조회가 하나의 `setup_deadline`(5 s)을 공유하므로 합쳐서 5 s. 스트림 본문은 선언된 deadline을 따르는 계약이므로 예산을 `clear()`한 현재 설계 유지. 재현 실패 | 변경 없음 |
| object transfer (`/objects/put`, GET) | 전송은 `transfer_budget`(세션 잔여 시간)이 한도인 설계. DB 단계는 `validate_owner` 하나이고 위 수정에 포함 | 변경 없음 |
| MySQL relational/job adapter | 요청마다 `begin()`에서 `innodb_lock_wait_timeout=2`, `max_execution_time=5000`을 건다. 예산 합산 수정은 PostgreSQL 경로만 있고 MySQL 경로의 단계별 합산은 측정하지 못했다 | 확인 필요: MySQL 지연 proxy 시험은 이번에 만들지 않았다 |

회귀: `spikes/spike-v6-transport/tests/db_budget_jobs.rs`, `db_budget_objects.rs`. 둘 다 typed 코드가 없는 닫힘(`TEST.NO_BODY`)과 예산 초과를 실패로 본다. object 시험은 수정 전 코드에서 `TEST.NO_BODY`(빈 응답)를 관측했고, 수정 뒤에는 typed 코드를 받는다.
