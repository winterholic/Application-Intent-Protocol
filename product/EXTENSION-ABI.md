# 확장 ABI와 관리형 실행 수명 (FINAL-13 정본)

Node와 Python 확장이 서버와 맺는 계약을 실제 코드와 시험 기준으로 정리한 문서다. 외부 SDK와 사용자 코드가 의존해도 되는 것, 아직 바뀔 수 있는 것, 의존하면 안 되는 것을 나누어 적는다. 기능 설명과 설정은 [관리형 execution](MANAGED-EXECUTION.md)과 [동기 operation](EXECUTION.md)이 맡고, 이 문서는 그 위의 **호환 약속**만 다룬다.

상태: 2026-12-27 기준. 아래 세 등급(안정, 실험적, 내부)은 FINAL-13 조사의 **제안**이다. [지원 범위](SUPPORT.md) 16번은 확장 ABI를 아직 "확정 전"(결정 OI-X2)으로 두고 있고 이 문서는 그 표를 바꾸지 않는다. 등급을 1.0 약속으로 확정하는 일은 창시자 결정이다(10절).

## 1. 등급의 뜻

| 등급 | 약속 |
|---|---|
| 1.0 안정 | ABI major 1 안에서 이름, 인자 순서, 의미, 오류 코드가 바뀌지 않는다. 추가만 한다. 바꾸거나 없애려면 ABI 번호를 올리고(`aipAbi`/`AIP_ABI`, 3절) 이전 번호를 얼마나 받을지 그때 정한다. |
| 실험적 | 동작하고 시험이 있지만 ABI 1의 약속에 넣지 않았다. 같은 major 안에서도 바뀌거나 사라질 수 있다. 사용하려면 이 문서와 릴리스 노트를 확인한다. |
| 내부 | 서버와 worker 사이의 약속이다. 의존하지 않는다. 예고 없이 바뀌며 바뀔 때 구현 digest가 달라져 수락된 job이 `WIRE.IMPLEMENTATION_CHANGED`로 끝난다. |

## 2. 세 층

| 층 | 무엇 | 등급 |
|---|---|---|
| 확장 모듈 계약 | 파일 이름, `implementation`, 함수 시그니처, 반환값, `aipAbi`/`AIP_ABI`, `ctx` 표면, 오류 의미 | 3, 4, 5, 6절에 등급 표시 |
| 서버 보장 | 입출력 검증, 호출 예산, 취소, 정산, worker 수명 | 7, 8절 |
| worker와 서버의 frame protocol | stdin/stdout JSON 줄 4종 | **내부** (9절) |

서버는 worker 소스를 실행 파일에 포함하고 `-e`/`-c` 인자로 interpreter에 넘긴다(`spikes/spike-v4-worker/src/lib.rs`의 `NODE_WORKER`, `PYTHON_WORKER`). `workers.runtime_executable`은 interpreter만 바꾸므로 구버전 worker와 신버전 엔진이 섞이는 설정은 없다. 호환 약속이 필요한 쪽은 **확장 모듈과 서버** 사이다.

## 3. 확장 모듈 계약 (1.0 안정)

- 모듈은 `workers.directory` 아래 `<module>.mjs`(Node) 또는 `<module>.py`(Python)이고 정의의 `implementation "<module>.<function>"`이 함수를 고른다. 서버 하나는 `workers.language` 하나만 쓴다.
- 함수는 `(input, ctx)`를 받는다. Node는 동기 또는 `async`, Python은 동기 함수 또는 `async def`다. 반환값은 JSON으로 직렬화되는 값이어야 하고 선언한 `output`과 맞아야 한다(7절).
- **stdout은 frame 채널이다. 확장 코드는 stdout에 쓰지 않는다.** Node의 `console.log`, Python의 `print`는 stdout에 쓰므로 그 호출은 `WIRE.WORKER_FAILED`로 끝난다. 로그는 stderr(`console.error`, `print(..., file=sys.stderr)`)로 보낸다. 서버는 stderr 마지막 20줄을 진단용으로만 보관하고 호출자에게 보내지 않는다.
- worker는 호출마다 새로 시작해 호출이 끝나면 멈춘다(`spikes/spike-v6-transport/src/operation.rs`, `write_extension.rs`, `durable.rs`, `stream_transport.rs`의 `try_start_configured`와 `stop_checked`). 모듈 전역 상태는 한 호출 안에서만 산다. 호출 사이에 남는 상태에 의존하지 않는다.
- Python worker는 `python -P`로 시작하므로 확장 폴더가 `sys.path`에 없다. 형제 모듈은 파일 경로로 직접 읽는다([설명](MANAGED-EXECUTION.md#저장과-운영-경계)).

### ABI 선언과 호환 정책

- 모듈은 필요한 ABI major를 선언할 수 있다. Node `export const aipAbi = 1;`, Python 모듈 변수 `AIP_ABI = 1`. 선언이 없으면 1이다. 현재 서버가 구현하는 major는 1이고 `ctx.abi`로 읽는다(`EXTENSION_ABI`, `engine/aip-worker/workers/worker.mjs`, `engine/aip-worker/workers/worker.py`).
- 선언이 `1`부터 지원 major 사이의 안전한 정수가 아니면(더 큰 수, 0, 음수, 실수, 문자열, null, bool) **함수를 실행하기 전에** `WIRE.EXTENSION_ABI_UNSUPPORTED`로 끝난다. retry는 never이고 job은 한 번 시도로 `FAILED`다. 메시지는 고정 문장이며 모듈 이름과 값을 싣지 않는다. 확장이 같은 코드를 직접 던져도 `WIRE.EXTENSION_ERROR`다.
- 같은 major 안에서는 `ctx` 필드, 메서드, frame 필드를 **추가**만 한다. 기존 이름, 의미, 오류 코드의 변경과 제거는 major를 올린다. 새 major를 지원하는 서버가 낮은 major 선언을 몇 번 동안 받을지는 처음 올릴 때 정한다(10절).
- 새 기능을 쓰려는 확장이 옛 서버에서 조용히 다르게 동작하지 않게 하려면 `ctx.abi`로 감지하거나 필요한 major를 선언한다. 선언하지 않고 없는 메서드를 부르면 `WIRE.EXTENSION_ERROR`(TypeError 계열)로 끝나며 어느 서버 버전이 필요한지는 알려 주지 않는다.
- worker 소스는 구현 digest에 들어간다(`worker_abi_digest`). worker가 바뀐 서버로 올리면 이미 수락된 durable job이 한 번 `WIRE.IMPLEMENTATION_CHANGED`로 끝난다([Upgrade 주의](MANAGED-EXECUTION.md#저장과-운영-경계)).

## 4. 호출 종류별 ctx

| 종류 | 선언 | 쓸 수 있는 ctx | 수명 |
|---|---|---|---|
| 동기 operation | `operation read` | **없음.** ctx 호출은 `WIRE.ACCESS_NOT_DECLARED` | deadline 최대 30초 |
| 읽기 확장 | `extension read` | `data.aggregate`, `data.read`, Mongo와 Redis 읽기. `data.apply`는 `WIRE.ACCESS_DENIED` | deadline, ctx 호출 64회 |
| 쓰기 확장 | `extension write` | `data.apply`, `data.read`, `data.create`, Mongo와 Redis 쓰기(보상 가능) | deadline, ctx 호출 20회(기본, 서비스 설정 `limits.write_calls`로 최대 200), 호출 전체가 한 transaction |
| durable job | `operation job` | `access`에 선언한 capability만. `data.*`, `http.call`, `files.*`, `events.publish`, `messages.publish`, `jobs.run`, `webhooks.deliver`, Mongo와 Redis | deadline 최대 1시간, attempt당 managed 호출 64회, 효과마다 journal |
| stream | `operation stream` | `stream.emit`, `http.stream`, `model.stream`. 데이터 ctx와 임의 ctx 호출은 거부 | deadline 최대 10분 |

호출 종류와 맞지 않는 ctx는 `WIRE.UNSUPPORTED` 또는 `WIRE.ACCESS_NOT_DECLARED`로 거부된다. 선언하지 않은 `access`는 어느 종류에서도 SQL이나 provider에 닿기 전에 거부된다.

## 5. ctx 표면의 등급

표의 목록은 `spec/extension-abi.frames.json`의 `ctx.tiers`와 같고, worker가 실제로 내놓는 멤버와 정확히 일치하는지 `python_frame_limit.py`가 매번 비교한다. 새 멤버를 추가하면 그 시험이 실패하므로 등급을 정해야 한다. Python 이름은 snake_case이고 Node `redis.del`은 Python에서 `redis.delete`다.

| 등급 | Node | Python |
|---|---|---|
| 안정 | `abi`, `job`, `reject`, `retryLater`, `data.aggregate`, `data.apply`, `data.create`, `data.read`, `http.call`, `files.put`, `files.get`, `events.publish`, `messages.publish`, `jobs.run` | `abi`, `job`, `reject`, `retry_later`, 같은 이름의 `data.*`, `http.call`, `files.*`, `events.publish`, `messages.publish`, `jobs.run` |
| 실험적 | `actor`, `http.stream`, `model.stream`, `stream.emit`, `webhooks.deliver`, `mongo.*`, `redis.*` | 같은 기능의 snake_case |
| 내부 | `_raw` | `call`, `token` |

등급을 이렇게 나눈 근거:

- 안정: 두 worker가 같은 frame을 보내는지 `spikes/spike-v4-worker/tests/worker_ctx_types.rs`(`the_declared_calls_are_what_the_workers_send_and_return`)와 `python_frame_limit.py`의 `WorkerAbiParityTest`가 비교한다. 입력, 정산, 오류 계약이 7과 8절의 시험에 걸려 있고 타입 선언(`engine/aip-worker/workers/ctx.d.ts`, `engine/aip-worker/workers/aip_ctx.py`)이 있다.
- 실험적 `actor`(FINAL-16): `ctx.actor`는 서버가 검증한 세션의 호출자 id를 `{id}`로 준다(Node `ctx.actor.id`, Python `ctx.actor["id"]`). 값은 읽기 결과의 `Id`와 같은 id wire 표기(decimal wire는 문자열)이고 Uuid actor는 공개 uuid다. 읽기 확장과 쓰기 확장에서만 값이 있고 호출자가 없거나(익명) job·operation·stream에서는 `null`/`None`이다. 서버가 이미 아는 값을 읽기 전용으로 알려 줄 뿐 권한을 늘리지 않는다: 모든 `ctx.data` 호출은 이 호출자의 행·필드 정책으로 실행되고 확장은 다른 actor로 행동할 수 없다. 행 정책을 우회하는 상승 권한(서비스 계정으로 읽기 등)은 인가 모델 변경이라 넣지 않았다. frame 쪽은 `invoke`의 선택 필드 `actor`(additive). 시험: `spikes/spike-v6-transport/tests/extension_actor_http.rs`(두 언어, 읽기·쓰기·operation, 정책 유지).
- 실험적 `stream.*`, `http.stream`, `model.stream`: PostgreSQL 전용이고 [지원 범위](SUPPORT.md)에 항목이 없다. model 호출은 실제 provider로 증명하지 않았다([한계](MANAGED-EXECUTION.md#한계)).
- 실험적 `webhooks.deliver`: durable job 전용이고 서버 설정 `outbound_webhooks`와 묶여 있다.
- 실험적 `mongo.*`, `redis.*`: 허용 collection과 key prefix, 파생 collection 이름이 서버 설정과 구현 안의 목록에 묶여 있어 범용 약속으로 보기 이르다([관리형 Mongo·Redis](MANAGED-EXECUTION.md#서비스-설정)).
- 내부: 서버 시험용 입구이며 토큰을 직접 다룬다. 토큰은 호출마다 새로 만들어지고 호출이 끝나면 폐기된다.

두 언어의 철자 차이는 안정 계약의 일부다. Node는 효과 옵션을 마지막 인자 `true` 또는 `{compensate, key}`로, Python은 `compensate=`와 `key=`(Redis는 `effect_key=`) 이름 인자로 받는다. 이 차이를 합치는 일은 ABI 2의 후보다(10절).

## 6. 오류 계약

확장이 던진 것이 호출자에게 어떤 코드로 가는지 서버가 정한다. worker가 보낸 오류 코드는 **신뢰하지 않는다.** 아래 셋만 의미를 갖고 그 밖의 코드는 모두 `WIRE.EXTENSION_ERROR`다(`spikes/spike-v4-worker/tests/abi_protocol.rs`가 `done` frame에 위조 코드를 실어 확인한다).

| 확장이 한 일 | 서버가 보는 코드 | 호출자 | job |
|---|---|---|---|
| `throw ctx.reject(code, message)` | `WIRE.EXTENSION_REJECTED` (코드 `^[A-Z][A-Z0-9_]{0,47}$`, 메시지 200자 이하, 제어 문자 없음. 위반은 `WIRE.EXTENSION_ERROR`) | 코드와 메시지 | 즉시 `FAILED`, `run.rejection` |
| `throw ctx.retryLater(reason, {afterMs})` | `WIRE.RETRY_LATER` (**job에서만.** 다른 곳은 `WIRE.EXTENSION_ERROR`) | 해당 없음 | backoff 뒤 재시도, 대기 1초 이상 1시간 이하 |
| 모듈이 필요한 ABI major가 더 큼 | `WIRE.EXTENSION_ABI_UNSUPPORTED` (worker만 만들 수 있음) | 고정 문장 | 즉시 `FAILED` |
| 그 밖의 예외, 알 수 없는 코드, 모양이 틀린 오류 | `WIRE.EXTENSION_ERROR` | 원인 없음(내부 `cause`는 로그에만) | 즉시 `FAILED` |

호스트가 만든 오류는 확장이 `catch`로 삼켜도 되살아나지 않는 것과 삼켜도 되는 것으로 나뉜다.

| 종류 | 예 | 확장이 잡을 수 있나 | 시험 |
|---|---|---|---|
| 호출 전체를 끝냄 | `WIRE.DEADLINE_EXCEEDED`, `WIRE.CALL_LIMIT`(읽기), `WIRE.COST_EXCEEDED`(job), `WIRE.ACCESS_NOT_DECLARED`(job), `WIRE.BAD_VALUE`(job의 잘못된 호출 모양), `WIRE.EFFECT_UNKNOWN`, `WIRE.COMMIT_UNKNOWN`, `WIRE.LEASE_LOST`, `WIRE.DEPLOYMENT_CHANGED`, `WIRE.IMPLEMENTATION_CHANGED`, `WIRE.WORKER_FAILED` | 잡아도 같은 코드로 끝난다 | `tests/ctx_deadline.rs`, `abi_contract.rs`, `job_ctx_capabilities.rs`, `durable.rs` |
| 쓰기 확장의 거부된 ctx 호출 | 선언하지 않은 전이, 20회 초과, 형식 오류 | 잡을 수는 있지만 이후 성공을 반환해도 호출이 `WIRE.EXTENSION_ERROR`(`cause` 기록)로 거부된다("poison") | `abi_contract.rs`, `write_ctx_key_and_rejection.rs` |
| 분기 가능한 업무 실패 | 전이의 `WIRE.MISSING_TARGET`, `WIRE.INVARIANT_VIOLATED`, `WIRE.ALREADY_EXISTS`, 자식 job의 알려진 실패(`WIRE.STEP_FAILED`) | 잡아서 분기하거나 보상할 수 있다 | `durable.rs`, `job_data.rs` |

reply에는 코드만 실린다. 확장이 받는 오류의 `message`는 코드와 같고 서버 메시지는 worker에 가지 않는다(`abi_contract.rs`의 frame 시험).

## 7. 입출력 검증과 실행 예산

- **입력**은 worker를 시작하기 전에 선언과 대조한다. 키는 정확히 선언한 것만, nullable도 생략 불가, 타입과 범위(Text 길이는 코드 포인트, Int는 JS 안전 정수)를 검사하고 어긋나면 `WIRE.BAD_VALUE`다. 시험: `tests/operations.rs`(operation), `tests/durable.rs`(job enqueue).
- **출력**은 worker가 끝낸 뒤 선언과 대조한다. 추가 키, 빠진 키, 타입, 범위, `null`, 객체가 아닌 값은 `WIRE.OUTPUT_INVALID`다. 이때 호출자에게 확장의 값은 가지 않는다. JSON으로 쓸 수 없는 값(NaN, 무한대, 짝 없는 surrogate)은 값이 바뀌지 않고 `WIRE.EXTENSION_ERROR`다. 시험: `tests/abi_contract.rs`의 `a_job_result_must_match_its_declared_output_and_ends_at_its_deadline`(두 언어, job), `tests/operations.rs`와 `tests/write_extension_atomic.rs`.
- **기한**은 선언한 `deadline`이 worker 시작부터 종료 확인까지의 예산이다(read 30초, stream 10분, job 1시간 이내). 넘으면 서버가 기다림을 멈추고 `WIRE.DEADLINE_EXCEEDED`로 끝내며 worker와 후손, cgroup을 정리한다. 기한 뒤에 도착한 `done`과 callback은 받지 않는다. 시험: `abi_contract.rs`(job 1초 기한), `tests/ctx_deadline.rs`, `tests/extension_lifetime.rs`(실제 후손 프로세스 정리).
- **호출 수**: 읽기 확장 64회(`WIRE.CALL_LIMIT`), 쓰기 확장 기본 20회(`limits.write_calls`로 최대 200, `WIRE.CALL_LIMIT`), job은 부모와 자식을 합쳐 attempt당 64회(`WIRE.COST_EXCEEDED`)다. 중첩 job 깊이는 8이다. 시험: `tests/v4_1.rs`, `abi_contract.rs`(쓰기 20회, job 64회: 호스트가 받은 호출 수가 정확히 상한), `durable.rs`(중첩 예산).
- **frame 크기**: worker가 쓰는 한 줄은 기본 1 MiB, stderr 한 줄은 16 KiB를 넘지 못한다. 넘으면 그 worker는 폐기되고 `WIRE.WORKER_FAILED`다. 시험: `tests/frame_boundary.rs`, `python_frame_limit.py`.
- **worker 슬롯과 자원**: 동시 worker 수, 메모리, pid, CPU는 서버 설정과 Linux cgroup이 제한하고(`resource_limits`), 넘어도 이미 커밋한 효과는 정확히 한 번 남고 프로세스와 슬롯이 새지 않는다. 시험: `tests/job_resource_faults.rs`(Linux cgroup, `exec-resources.yml`).

## 8. 취소와 결과 정산

취소는 protocol 메시지가 아니다. **서버가 worker를 멈추는 것**이다. 확장은 취소를 통지받지 않으며 정리 코드가 실행된다고 기대할 수 없다.

- 호출자 연결 끊김(stream), 기한, 호스트 거부, 사용자 취소는 모두 worker 종료로 이어진다. 종료는 프로세스 그룹과 cgroup 전체를 대상으로 하고 직접 자식의 종료를 확인한다. 확인하지 못하면 성공으로 확정하지 않는다.
- durable job의 취소는 worker 종료를 확인한 뒤에만 `CANCELLED`가 된다. 확인하지 못하거나 정산되지 않은 외부 효과가 남았으면 `WIRE.CANCELLATION_UNCONFIRMED` 또는 `WIRE.EFFECT_UNKNOWN`으로 `FAILED`가 된다. 시험: `tests/durable_cancel_settlement.rs`, `tests/durable.rs`.
- **외부 효과**(HTTP, 파일, 이벤트, 메시지, Redis·Mongo 쓰기)는 안정 key를 요구하고 effect journal이 의도(PENDING)를 먼저 commit한 뒤 provider를 부르고 영수증을 기록한다. 같은 key로 재시도하면 영수증을 재생한다. 응답을 잃어 결과를 모르면 `WIRE.EFFECT_UNKNOWN`으로 멈추고 같은 mutation을 자동으로 다시 보내지 않는다. 확장이 이 오류를 잡아도 job은 성공이 되지 못한다. 시험: `tests/durable.rs`(`managed_http_jobs_broker_requests_and_never_replay_unknown_effects_in_both_languages`), `tests/job_effect_faults.rs`, `tests/job_breaker.rs`.
- **데이터 전이**(`ctx.data.apply`, `create`)는 전이, 검사, journal이 한 transaction이다. COMMIT을 보낸 뒤 응답을 잃으면 `WIRE.COMMIT_UNKNOWN`으로 끝나고 자동 재시도하지 않는다. COMMIT 전에 연결을 잃었으면 아무것도 commit되지 않았고 job은 다시 시도한다. 시험: `tests/durable_job_commit_loss.rs`, `tests/durable_nested_recovery.rs`(중첩 자식의 COMMIT 유실 포함).
- **worker가 효과 뒤에 죽은 경우**: journal에 영수증이 있으면 재시도가 그 결과를 돌려주고 효과를 반복하지 않는다. 영수증 없이 PENDING만 있으면 `WIRE.EFFECT_UNKNOWN`이다. 시험: `tests/job_resource_faults.rs`(`a_worker_killed_after_a_committed_effect_loses_nothing_and_leaks_nothing`), `tests/durable.rs`.
- **쓰기 확장**은 호출 전체가 바깥 요청의 멱등 key 아래 한 transaction이고 Mongo·Redis 효과는 saga 보상으로 되돌린다. `WIRE.COMMIT_UNKNOWN`은 되돌리지 않는다.
- 외부 provider와 PostgreSQL commit은 원자적이지 않다. end-to-end exactly-once는 약속하지 않는다([저장과 운영 경계](MANAGED-EXECUTION.md#저장과-운영-경계)).

## 9. worker frame protocol (내부)

한 줄 하나가 UTF-8 JSON 객체 하나다. 네 종류뿐이고 정본은 `spec/extension-abi.frames.json`이다. 이 절은 확장 작성자가 의존할 대상이 아니다. 서버와 worker를 함께 바꾸는 사람을 위한 기록이다.

| frame | 방향 | 필수 필드 | 선택 필드 | 비고 |
|---|---|---|---|---|
| `invoke` | 서버→worker | `type`, `invoke`(정수), `impl`, `input`, `token` | `job` | `job`은 durable job에서만 `{id, attempt}` |
| `reply` | 서버→worker | `type`, `call` | `value` 또는 `error`(정확히 하나) | `error`는 `{code}`뿐 |
| `call` | worker→서버 | `type`, `call`, `token`, `op`, `name`, `input` | 없음 | 여섯 필드만 허용. 다른 필드가 있으면 거부 |
| `done` | worker→서버 | `type`, `invoke` | `output` 또는 `error`(정확히 하나) | `error`는 `code`, `message`, `appCode`, `afterMs` |

`op`는 `aggregate`, `apply`, `create`, `read`, `http`, `http_stream`, `model_stream`, `stream`, `files`, `events`, `messages`, `jobs`, `mongo`, `redis` 중 하나다.

읽는 규칙(두 언어의 worker와 서버의 읽기·operation·job, 쓰기, stream 경로가 모두 같다):

1. 알려진 frame의 **모르는 필드는 무시한다.** 새 필드를 더하는 것이 같은 major 안의 변경 방법이다.
2. **모르는 frame은 무시하지 않고 거부한다.** 서버는 모르는 `type`, 문자열이 아닌 `type`, 정수가 아니거나 아직 시작하지 않은 호출을 가리키는 `done.invoke`를 받으면 worker를 폐기하고 `WIRE.WORKER_FAILED`로 끝낸다. worker는 `invoke`와 `reply`가 아닌 frame을 받으면 stderr에 쓰고 종료한다. 이 규칙이 없던 때는 서버가 그런 frame을 건너뛰어 기한까지 기다리거나 frame이 없었던 것처럼 성공했다(`tests/abi_protocol.rs`가 두 언어에서 재현한 5가지, 고침은 이 문서와 같은 변경).
3. 유일한 예외는 **이미 끝난 호출의 늦은 `done`**(현재 호출 번호보다 작은 정수)이며 버린다.
4. 짝이 맞는 `reply`가 `value`와 `error`를 둘 다 갖거나 둘 다 없으면 worker가 종료한다. 짝이 없는 늦은 `reply`는 무시한다.
5. JSON이 아니거나 객체가 아닌 줄은 protocol 폐기와 `WIRE.WORKER_FAILED`다.
6. 이 채널은 확장 코드도 쓸 수 있으므로 위조를 막는 장치가 아니다. 확장은 신뢰하는 서버 코드이며 `ctx`가 만드는 frame만 계약이다. 위조 방지로 보이는 것(ABI 거부 코드, `EXTENSION_REJECTED`의 `appCode`)은 `ctx`를 통한 경로에서만 보장된다.

버전 협상은 없다. 서버와 worker가 한 파일에서 나오고(2절) worker 소스가 구현 digest에 들어가므로 협상할 상대가 없다. 협상이 필요한 쪽은 모듈이며 그 수단은 3절의 `aipAbi`다.

## 10. 결정이 필요한 사항

이 항목들은 공개 ABI의 약속에 해당하므로 이번 작업에서 확정하지 않았다.

1. **등급 확정.** 5절의 안정 목록을 1.0 약속으로 선언하고 [지원 범위](SUPPORT.md) 16번의 "확정 전"을 갱신할지. 추천: 안정 14개만 선언하고 나머지는 "실험적"으로 표기.
2. **구 ABI 수용 정책.** ABI 2가 나왔을 때 1을 몇 릴리스 받을지. 추천: 최소 두 번의 minor 릴리스와 6개월 중 긴 쪽, 그동안 `ctx.abi`로 기능 감지.
3. **Node와 Python의 철자 차이**(`redis.del`/`redis.delete`, 효과 옵션 인자 모양) 통일. 추천: 1.0에서는 건드리지 않고 ABI 2에서 합친다.
4. **`mongo.*`, `redis.*`의 일반화.** 지금은 서버 구현 안의 collection 이름과 key prefix 규칙에 묶여 있다. 추천: 1.0에서 실험적으로 두고 선언형 allowlist로 바꾼 뒤 승격한다.
5. **WORKER_FAILED의 재시도.** 확장이 stdout에 써서 생기는 `WIRE.WORKER_FAILED`는 결정적 버그인데도 job에서는 시도 한도까지 재시도한다. 추천: 현상 유지. 구분하려면 새 코드가 필요하다(공개 wire 변경).

## 11. 계약을 지키는 검사

| 검사 | 무엇을 막는가 | 어디서 도는가 |
|---|---|---|
| `spec/extension-abi.frames.json` + `spikes/spike-v4-worker/tests/python_frame_limit.py` `ExtensionAbiContractTest` | worker가 쓰는 `call`/`done`이 문서의 schema와 다름, `ctx` 멤버의 추가·삭제가 등급 표에 반영되지 않음, 모르는 host frame을 건너뜀, 호스트가 더한 필드가 무시되지 않음 | `tools/verify.sh --portable`, 전체 Verify, Linux worker 워크플로 |
| `spikes/spike-v4-worker/tests/abi_contract.rs` | 서버가 쓰는 `invoke`/`reply`가 schema와 다름, job 64회·쓰기 20회 예산, 선언하지 않은 capability, job 출력 검증과 기한 | `cargo test --manifest-path spikes/spike-v4-worker/Cargo.toml` (Verify) |
| `spikes/spike-v4-worker/tests/abi_protocol.rs` | 서버가 모르는 worker frame을 조용히 건너뜀, 위조된 `done` 코드, stdout 오염 | 같은 명령. Linux는 `AIP_TEST_BWRAP=1`로 Bubblewrap 안에서 (`worker-jobs-linux.yml`) |
| `spikes/spike-v6-transport/tests/extension_abi.rs`, `python_frame_limit.py` `ExtensionAbiTest` | ABI 선언 행렬이 읽기, 쓰기, job에서 같은 결과 | Verify |
| `spikes/spike-v4-worker/tests/worker_ctx_types.rs` | 타입 선언과 worker가 실제로 보내는 호출의 불일치 | Verify |
