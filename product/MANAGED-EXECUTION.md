# 관리형 durable execution

`operation job`을 호출하면 PostgreSQL에 수락된 작업이 요청 연결과 분리되어 실행된다. 기존 `operation read`, read/apply 및 SQL 동기 경로는 그대로 유지된다. 이 문서는 현재 구현된 durable job, 관리 파일, 이벤트 스트림, 이름 기반 outbound HTTP broker의 경계와 호출법을 설명한다.

정적 디렉터리 hosting, 대용량 local/S3 객체, SSE/WebSocket, 메시지 큐, Linux 격리와 의존성 설정은 [서버 인프라](INFRASTRUCTURE.md)를 함께 따른다.

## 선언과 worker context

작업 전용 앱은 기존 `operation read`에 더해 `operation job`을 선언할 수 있다. job에는 입력·출력 계약, `allow`, deadline, `effect none` 또는 `effect managed`, 그리고 필요할 때 `access` capability 목록을 선언한다.

읽기 확장과 job의 서버 ctx 호출이 `WIRE.DEADLINE_EXCEEDED`를 반환하면 서버는 그 코드로 호출을 끝낸다. 확장이 예외를 잡아 성공을 반환해도 서버의 기한 실패를 지울 수 없다. worker가 직접 같은 이름의 오류 코드를 보낸 경우는 신뢰하지 않고 `WIRE.EXTENSION_ERROR`로 처리한다. 검증 경로는 `spikes/spike-v4-worker/tests/ctx_deadline.rs`(실제 Node/Python IPC, 결정적 host 오류)와 `tests/v4_1.rs`(실제 PostgreSQL 잠금 대기)다.

```aip
actor principal
operation job report {
  input { text: Text(1..1000) }
  output { summary: Text(1..1000) }
  allow actor != null
  access jobs.length, files.reports, events.notifications, http.echo
  effect managed
  deadline 10s
  implementation "reports.create"
}
operation read length {
  input { text: Text }
  output { length: Int }
  allow actor != null
  effect none
  deadline 2s
  implementation "reports.length"
}
```

아래 문법과 context API는 구현된 기능이다. Node 예제는 `reports.mjs`, Python 예제는 `reports.py`에 저장한다. HTTP endpoint는 실제 provider 설정으로 교체해야 한다. 서버 확장은 trusted code다. Node와 Python worker 모두 같은 host broker를 통해 다음 context를 받는다.

```js
export function length(input) { return { length: [...input.text].length }; }

export async function create(input, ctx) {
  const measured = await ctx.jobs.run("length", input, "measure-v1");
  const file = await ctx.files.put("reports", {
    name: "report.txt", mediaType: "text/plain", base64: "aGVsbG8="
  }, "summary-file-v1");
  await ctx.events.publish("notifications", "report-created", { fileId: file.id, length: measured.length });
  const remote = await ctx.http.call("echo", { text: input.text }, "send-report-v1");
  return { summary: remote.body.text };
}
```

```python
def length(input):
    return {"length": len(input["text"])}

async def create(input, ctx):
    measured = await ctx.jobs.run("length", input, "measure-v1")
    file = await ctx.files.put("reports", {
        "name": "report.txt", "mediaType": "text/plain", "base64": "aGVsbG8="
    }, "summary-file-v1")
    await ctx.events.publish("notifications", "report-created", {"fileId": file["id"], "length": measured["length"]})
    remote = await ctx.http.call("echo", {"text": input["text"]}, "send-report-v1")
    return {"summary": remote["body"]["text"]}
```

확장 입력은 URL·HTTP method·header·파일 경로·owner를 정하지 못한다. 외부 HTTP와 worker file write에는 안정된 idempotency key를 명시해야 하며, 재시작 후 같은 key에 다른 input을 주면 conflict다. Worker effect key는 ASCII 영숫자와 `_`, `-`, `.`, `:`로 구성한 1바이트 이상 100바이트 이하 문자열이다. 호출마다 현재 durable operation의 선언 capability와 principal, deployment, lease를 다시 검사한다. 결과 반환 직전에도 인증 신원과 operation 권한을 다시 확인한다. 각 managed file/event effect와 해당 effect journal 기록은 자체 PostgreSQL transaction에서 함께 commit되며, Job 최종 output과 한 transaction으로 묶이지는 않는다. HTTP 요청은 먼저 PENDING intent를 commit한 뒤 전송하고 응답 뒤 결과를 journal에 기록하므로 provider 호출과 DB commit은 원자적이지 않다. 자식 `ctx.jobs.run`은 선언된 operation을 같은 worker attempt 안에서 실행하며 별도 queue submission이 아니다. 자식 접근은 부모가 선언한 capability subset으로 제한한다. 중첩 depth는 8, 부모와 자식을 합한 attempt당 broker call은 최대 64회다. 재시도 attempt는 새 예산을 사용하며 최대 시도 횟수로 전체 실행 비용을 제한한다. 자식의 알려진 출력 계약 오류는 최초 응답과 재생 모두 `WIRE.STEP_FAILED`로 전달하며, 검증된 명시적 업무 거절은 `WIRE.EXTENSION_REJECTED`를 유지한다. 실패 journal에는 원래 플랫폼 코드만 남고 업무 메시지는 남지 않는다. 확장에서 이 알려진 실패를 분기·보상할 수 있고, capability 선언 위반·비용·lease·불확실한 효과 오류는 잡아서 성공으로 바꿀 수 없다.

## 업무 데이터 읽기와 전이

Job은 선언한 resource에 한해 업무 데이터를 읽고 공개 전이를 실행할 수 있다. 예약 작업·웹훅 처리·후속 정산처럼 요청 연결과 분리된 로직이 Spring의 `@Transactional` service 호출과 같은 일을 하되, 호출자가 직접 할 수 있는 범위를 넘지 않게 하는 경로다.

```aip
resource Order {
 fields { id: Id; member: Member; paid: Bool }
 rows read when member = actor
 transition pay { allow member = actor; from paid = false; to paid = true }
 expose read { select id, paid; sort id; budget { rows 10; depth 1; deadline 1s; cost 100 } }
 expose apply pay { target id; bulk maxRows 5 }
}
operation job settle {
  input { other: Order.Id }
  output { paid: Int }
  allow actor != null
  access read.Order, Order.pay
  effect managed
  deadline 10s
  implementation "data.settle"
}
```

```js
export async function settle(input, ctx) {
  const page = await ctx.data.read({ read: "Order", select: ["id", "paid"] });
  let paid = 0;
  for (const row of page.rows.filter((row) => !row.paid)) {
    const result = await ctx.data.apply("Order", "pay", [row.id], `pay-${row.id}`);
    paid += result.changed.length;
  }
  return { paid };
}
```

Python은 `await ctx.data.read({...})`, `await ctx.data.apply("Order", "pay", [id], key)`다.

| capability | 선언 | ctx 호출 | 실행 계약 |
|---|---|---|---|
| 읽기 | `read.<Resource>` | `ctx.data.read(query)`, `ctx.data.aggregate(resource, name, input)` | `/read`와 같은 planner·행/필드 정책·budget을 job 주체로 실행한다. 효과 journal은 남기지 않는다 |
| 전이 | `<Resource>.<transition>` (`expose apply` 및 명시된 job grant) | `ctx.data.apply(resource, transition, ids, key, values?, expect?, input?)` | 전이, deferred 검사, effect journal 기록이 **하나의 transaction**에서 commit된다. MySQL은 values/expect 및 제한된 Int·Decimal 산술 input을 지원하며 지원 범위 밖의 산술은 거절한다. |

- 권한은 job을 수락한 principal의 것이다. 행 정책에서 보이지 않는 행에 대한 전이는 동기 `/apply`와 같은 `WIRE.MISSING_TARGET`으로 끝나 행 존재 여부를 알리지 않는다. 선언하지 않은 전이는 job 전체가 `WIRE.ACCESS_NOT_DECLARED`로 실패한다.
- `apply`에는 다른 managed effect처럼 안정 key가 필요하다. 같은 run에서 같은 key를 다시 부르거나 worker가 commit 뒤에 죽어 재시도되면, 전이를 다시 실행하지 않고 journal의 결과를 그대로 돌려준다. 외부 HTTP와 달리 `WIRE.EFFECT_UNKNOWN`은 없다. 다만 COMMIT을 보낸 뒤 응답을 잃거나 해석하지 못하면 전이가 커밋됐는지 이 연결로는 알 수 없다. 이때 job은 확장 오류가 아니라 `WIRE.COMMIT_UNKNOWN`으로 끝나고 자동으로 다시 실행하지 않는다. 커밋됐다면 journal 행도 함께 남아 있으므로 데이터 상태를 먼저 확인한다. COMMIT을 보내기 전에 연결을 잃은 경우는 아무것도 커밋되지 않았고 `WIRE.DB_UNAVAILABLE`로 job이 다시 시도된다.
- 전이가 `WIRE.MISSING_TARGET`, `WIRE.ACCESS_DENIED`, `WIRE.INVARIANT_VIOLATED`처럼 업무 규칙으로 거부되면 그 결과를 journal에 남겨 재시도에서도 같은 오류를 재생한다. 확장은 이 오류를 잡아 분기·보상할 수 있다. `WIRE.CONFLICT`(교착·직렬화)와 DB 장애는 아무것도 commit하지 않았으므로 기록하지 않고 다시 시도할 수 있다.
- 각 `apply`는 자체 transaction이다. job 전체를 한 transaction으로 묶지 않으므로 여러 전이 사이의 원자성이 필요하면 하나의 전이 effects나 동기 쓰기 확장으로 표현한다. attempt당 managed 호출 64회 상한과 `expose apply`의 bulk 상한이 함께 적용된다.
- `ctx.data.read`의 질의 키는 `/read`와 같다. `limit`은 budget의 `rows` 이하여야 하고(초과는 `WIRE.ROWS_EXCEEDED`, 예: `limit 4 > budget rows 3`. `limit`을 생략하면 `rows`가 쓰인다), `offset`과 `after`는 `expose read` budget에 `offset N`, `cursor`를 선언한 resource에서만 열린다. 응답은 `rows`만 담고 다음 쪽 표지는 없다. 다음 쪽은 마지막 행의 정렬 필드와 `id`로 `after`를 직접 만들어 요청한다. `after`는 객체이고 키는 **요청의 `sort`에 쓴 필드 전부와 `id`**여야 한다(`sort: [{"field":"rank","dir":"ASC"}]`이면 `after: {"rank": 30, "id": "3"}`, `sort`를 생략하면 `after: {"id": "3"}`). 키가 모자라거나 남으면 `WIRE.BAD_CURSOR`다.
- **`id`로 행 하나를 찾으려면 `id.eq`를 열어야 한다.** `ctx.data.read({ read: "Member", filter: [{ field: "id", op: "eq", value: id }] })`는 필터 규칙이 `/read`와 똑같아서, `expose read`에 `filter id.eq`가 없으면 `WIRE.FILTER_NOT_ALLOWED`(`cause`는 `ctx.read.filter_not_exposed`, 메시지는 "`id.eq` 필터는 계약에 없음(선택 가능 여부와 별개). 허용: ...")다. `select`에 `id`가 있다는 것은 필터가 열렸다는 뜻이 아니다. 필터 선언은 resource 단위라서 확장에서만 쓰려고 열어도 공개 `/read`에서 같은 필터가 열린다(행 정책은 그대로 적용된다). 노출되지 않은 필드는 `WIRE.FIELD_NOT_EXPOSED`로 거절되고 확장이 잡을 수 있다. `ctx.data.aggregate`는 같은 resource의 `read.<Resource>` 선언으로 열리며 `{ "value": 값 }` 하나를 돌려준다(빈 집합의 sum은 `null`). 같은 `rows read` 정책과 aggregate의 `sourceAccess`가 job 주체에 적용된다.
- 호스트가 소유한 거절은 확장이 `catch`로 삼켜도 run 전체를 끝낸다. 선언하지 않은 resource·전이 호출은 `WIRE.ACCESS_NOT_DECLARED`, 읽기 grant 안에서 aggregate/report 진입점을 섞거나 안정 key 규칙(1~100자, 영숫자와 `_-.:`)을 어긴 호출은 `WIRE.BAD_VALUE`다. 이때 effect journal에는 아무것도 남지 않는다. 검증은 `spikes/spike-v6-transport/tests/job_ctx_capabilities.rs`(Node·Python, 실제 PostgreSQL)다.
- 이 capability가 있는 job의 descriptor는 `dependencies.worker`에 `database`를 표시한다.

## SDK 사용

Durable job descriptor가 생성 binding에 있을 때 `connect`가 `jobs`, `files`, `events` client를 노출한다.

```ts
if (!client.jobs || !client.files || !client.events) throw new Error("durable binding이 필요합니다");
const queued = await client.jobs.enqueue("report", { text: "hello" }, { key: "report-42" });
const receipt = await client.jobs.status(queued.id);
if (receipt.status === "SUCCEEDED") {
  const result = await client.jobs.result(queued.id, "report");
}

const file = await client.files.put("reports", "report.txt", bytes, "text/plain");
const downloaded = await client.files.get(file.id);

for await (const event of client.events.watch("notifications", { after: "0", intervalMs: 1000, signal })) {
  console.log(event.cursor, event.payload);
}
```

`jobs.enqueue(operation,input,{key,delayMs?})`는 id와 상태를 반환한다. 영수증에는 선택적 `error`가 포함될 수 있으며 FAILED job의 원인을 확인할 때 사용한다. 같은 owner·operation·contract·deployment·key의 같은 입력은 기존 job을 재사용하며 다른 입력이나 실행 조건은 idempotency conflict다. owner는 issuer·subject·관리형 actor(활성 tenant가 있으면 tenant 포함)를 묶은 안정적인 인증 principal scope다. 폐기 기준(`min_iat`)은 현재 토큰과 저장 grant를 검증하지만 owner ID에 포함되지 않는다. 같은 주체와 actor를 재바인드해도 owner는 유지된다([S-36/O-07 보안 감사](../plan-docs/reviews/2026-10-13-security-audit.md)). 이전 자격증명·실행 grant나 중단된 작업이 자동 복구된다는 뜻은 아니다. `status`, `cancel`, `result`는 호출자의 소유 job만 조회한다. `result`는 typed output 검증을 수행한다. Job id와 file handle은 접근 권한 자체가 아니다. 이 owner 격리는 일반적인 tenant/organization model을 대신하지 않는다. 결과는 완료 후 기본 24시간 보존된다.

등록 응답이 유실되거나 `WIRE.COMMIT_UNKNOWN`을 받으면 새 key를 생성하지 않는다. 호출자는 동일 owner·operation·contract·deployment에서 같은 key·input·delayMs로 명시적으로 다시 enqueue하여 기존 receipt를 복구한다. 배포 변경·보존 기간 만료·인가 변경 이후까지 중복 제거를 보장하지는 않는다. 복구된 Job은 저장된 grant의 actor와 owner가 실행 레코드에 함께 일치해야 하며, PostgreSQL과 MySQL에서 배포 및 계약 지문이 현재 실행 계약과 다르면 worker를 시작하지 않는다. 이는 저장 레코드의 정합성 검사이며 임의 DB 쓰기 권한을 가진 공격자에 대한 암호학적 인증을 제공하지 않는다. SDK는 Job 등록/취소를 자동 재시도하지 않으며 `/apply`의 pending/retryPending과 별개다. 취소 결과가 불명확하면 같은 job id의 상태를 확인한다. TypeScript SDK는 등록·취소 응답의 통신 실패, 서버 거절 또는 잘못된 상태를 받으면 해당 세션의 기존 읽기 캐시를 보수적으로 비운다. 이는 효과가 확정되었거나 이후 조회가 항상 최신이라는 보장이 아니다. 정상적인 비종료 상태 응답은 기존 캐시 정책을 유지한다.

완료 job의 영속 보존과 새 배포에서의 결과 접근은 별개다. PostgreSQL의 `jobs/result`는 job 수락 당시의 deployment digest와 contract digest가 현재 정의와 모두 같아야 결과를 반환한다. 둘 중 하나가 바뀌면 저장된 결과를 삭제하거나 새 계약으로 재해석하지 않고 `WIRE.DEPLOYMENT_CHANGED`로 거부한다. `jobs/status`에서 완료 상태를 확인할 수 있어도 결과 접근이 허용됐다는 뜻은 아니다. 업그레이드 검증은 저장된 job·입력·출력·지문의 보존, 지문 변경 시 결과 비노출, 새 배포 job 결과 조회, 백업 복원 뒤 이전 결과 조회를 구분한다.

Job dispatcher와 유지보수는 분리되어 있다. PostgreSQL·MySQL 모두 schedule, outbox, message relay, retention/GC 순회를 서로 독립적으로 진행하며 한 순회는 최대 12초의 로컬 대기를 사용한다. 순회가 지연되거나 실패하면 다음 순회는 시작 handler를 회전한다. 한 종류의 순회가 다른 종류나 새 job claim을 직접 막지 않으며 같은 종류의 순회는 중첩하지 않는다. Job claim도 최대 12초의 로컬 대기로 제한하고, PostgreSQL의 확인된 claim은 pool reset 전에 실행 task로 전달한다. MySQL의 만료 run 복구는 claim당 최대 128행을 갱신한다. 이 기한은 DB transaction이 실제로 취소되었다는 뜻이 아니다. 확인되지 않은 claim/trigger는 기존 lease·idempotency·receipt로 복구하고, 실제 DB 장애나 공유 pool 고갈까지 격리하지 않는다. 지연 중 misfire grace를 넘은 schedule slot은 기존 coalescing 규칙에 따라 건너뛸 수 있다. 서버 소유 background supervisor가 예기치 않게 종료되면 서비스 실패로 표시하고 소유한 task를 종료한다(일시적인 DB 오류는 순회에서 처리). 운영자는 pool·job 동시성 한도와 DB lock 지연을 함께 관측한다.

대기 중인 작업 취소는 `CANCELLED`가 되고, 실행 중 취소 요청은 우선 `CANCEL_REQUESTED`가 된다. 실행 중 HTTP effect 결과가 PENDING/UNKNOWN이면 취소 요청은 안전한 취소로 확정하지 않고 `FAILED`와 `WIRE.CANCELLATION_UNCONFIRMED`로 끝난다. 다른 실패나 worker 종료 뒤 unresolved effect가 남아도 `jobs.status()`/`cancel()` 응답의 선택적 `error`는 `WIRE.EFFECT_UNKNOWN`을 우선 표시한다. 이 상태는 외부 provider가 작업을 처리했는지 모른다는 뜻이다.

`events.read(stream,{after?,limit?})`는 decimal string cursor와 최대 100개 이벤트를 반환한다. `events.watch`는 read를 주기적으로 polling하는 async iterator다. TypeScript/Python 모두 허용된 일시 오류만 최대 5회 backoff 재시도하며, 서버가 `never`, `check-first`, `reauthenticate`를 명시하면 일시 오류 코드라도 즉시 호출자에게 반환한다. `later`는 기존 허용 목록 밖의 오류를 재시도하도록 허용하지 않는다. Job/파일 mutation은 자동 재시도하지 않으며, 성공 envelope의 Job·이벤트·파일 응답 검증 실패에서도 유효한 요청 ID(본문 또는 헤더)를 보존한다. 이전 descriptor-less Python Job 영수증 호환 정책과 opaque polling cursor 계약은 그대로 유지한다. 기본 간격은 1초, 허용 범위는 50ms에서 30초이며 AbortSignal로 끝낼 수 있다. 같은 cursor를 사용하는 SSE/WebSocket 전송도 제공하며 연결·인증 경계는 [서버 인프라](INFRASTRUCTURE.md)에 설명한다. 보존 범위보다 오래된 cursor는 `WIRE.CURSOR_EXPIRED`를 반환한다. Event ACL도 현재 인증된 enabled principal의 안정적인 owner에 기반하며, publisher operation의 `allow`를 reader에게 재평가하지 않는다. role 변경만으로 저장 event에 대한 접근이 회수되지 않는다. principal 폐기 뒤에는 옛 자격증명을 거절하며 저장된 데이터를 즉시 삭제하지 않는다. 같은 주체·actor가 새 유효한 자격증명으로 재바인드되면 동일 owner의 접근 경계를 유지한다. 사용자별 record subscription이나 일반 tenant/organization ACL은 제공하지 않는다.

`files.put(bucket,name,Uint8Array,mediaType)`는 handle metadata를 반환하고, `get(id)`는 바이트를 `Uint8Array`로 돌려준다. 제품 호출 상한은 767KiB다. 다운로드와 삭제는 현재 인증된 enabled principal의 안정적인 owner에 한해 가능하다. ACL은 producer operation의 동적 `allow`를 재평가하지 않는다. role 변경만으로 owner의 파일 접근이 회수되지 않는다. principal 폐기 뒤 옛 자격증명은 거절되며 bytes는 삭제 또는 만료 때까지 남는다. 같은 주체·actor가 새 유효한 자격증명으로 재바인드되면 동일 owner의 파일에 대한 접근 경계를 유지한다.

## 서비스 설정

기존 설정은 `workers`를 생략할 수 있으며 그 경우 worker, outbound endpoint, SDK 직접 업로드는 꺼져 있다. `workers`를 둘 때 directory와 language가 필요하다. `integrations`의 URL과 method는 서버 설정에만 두며 worker 입력에서 선택할 수 있는 것은 endpoint name이다. `enable_file_uploads`는 SDK의 직접 업로드 route 설정이며 worker의 `ctx.files`는 선언된 `files.<bucket>` capability로 제한한다.

```json
{
  "workers": {
    "directory": "./extensions",
    "language": "node",
    "enable_writes": false,
    "enable_file_uploads": false,
    "integrations": [{
      "name": "echo",
      "url": "https://api.example.com/echo",
      "method": "POST",
      "timeout_ms": 5000,
      "max_request_bytes": 65536,
      "max_response_bytes": 65536,
      "secret_header_env": { "name": "x-api-key", "env": "REPORTS_API_KEY" }
    }]
  }
}
```

`developer_diagnostics`(기본 `false`)는 개발용이다. **`service.json`의 최상위 키**이며 `workers` 안이 아니다(`workers` 안에 쓰면 알 수 없는 키로 거절된다).

```json
{
  "schema": "aip_my_app",
  "database_url_env": "AIP_DATABASE_URL",
  "auth": { "issuer": "https://issuer.example.com", "audience": "aip-api", "jwks": { "kind": "file", "path": "./jwks.json" } },
  "developer_diagnostics": true,
  "workers": { "directory": "./extensions", "language": "node", "enable_writes": true }
}
```

켜면 실패한 쓰기 확장과 읽기 확장(`/extension`)의 응답에 원인 분류 `cause`와 `detail`이 붙고, 거절된 토큰(`WIRE.UNAUTHENTICATED`)의 응답에도 `auth.*` 분류가 붙는다([인증이 거절될 때](OPERATIONS.md)). 운영 설정에는 켜지 않는다. 요청 로그 줄의 `cause`는 이 설정과 무관하게 항상 남는다("확장 실패의 원인" 절).

secret은 명시한 process environment variable에서만 읽고 `.env`는 불러오지 않는다. startup은 DNS를 최대 2초 동안 조회하고 결과 주소를 고정한다. 호스트 이름 endpoint는 `dns_refresh_seconds`(기본 300, 0은 끔, 최대 86400)마다 다시 조회하며, 새 답은 startup과 똑같이 검증한다(공개 주소 아니면 거부, `allow_private_networks`·`allow_loopback`은 endpoint 설정 그대로, 주소 1~32개, URL 포트 일치). 한 주소라도 규칙을 어기면 그 답 전체를 버리고 직전에 검증한 주소 집합을 유지하며, 조회 실패·2초 초과도 같다. 갱신은 이후 호출에만 적용되고 진행 중인 호출은 시작할 때의 주소 집합을 끝까지 쓴다. IP literal URL은 조회 대상이 아니다. OAuth token endpoint도 같은 주기와 규칙이다. HTTPS를 사용하며 기본적으로 private/special-use 주소와 redirect, proxy를 차단한다. 서버 endpoint별 `allow_private_networks:true`는 사설 unicast HTTPS 연동을 허용하지만 link-local 등 특수 주소는 계속 거부한다. 명시적으로 `allow_loopback:true`인 개발 설정만 loopback HTTP를 쓸 수 있다. endpoint URL(호스트 이름 포함), method, 제한값, secret의 digest가 implementation bundle fingerprint에 포함되고(2026-12-26부터 broker ABI `aip-http-broker-v2`, 해석된 주소는 제외: DNS 갱신이나 provider 이전이 진행 중인 job을 막지 않는다. 이 변경으로 업그레이드 시점에 이미 수락된 durable job은 EXEC-09 digest 변경과 함께 한 번 `WIRE.IMPLEMENTATION_CHANGED`가 된다) 값이 바뀐 worker 설정으로 기존 job을 이어 실행하지 않는다. 설정 오류 출력은 endpoint URL이나 secret 값을 노출하지 않는다.

MySQL read extensions can also use server-owned MongoDB and Redis read adapters. Configure `workers.mongo` and/or `workers.redis` with environment variable **names**; the service reads URI values in its own process and never adds them to the worker subprocess environment. Mongo uses the Rust driver's bounded connection pool (1–64) and readiness ping. Redis uses a reconnecting connection manager with a bounded in-flight semaphore (1–256) and readiness ping. Timeouts are 1–30,000 ms. If an adapter is absent, the corresponding capability call fails with `WIRE.ADAPTER_UNAVAILABLE`; an empty in-memory result is never substituted.

MySQL 8.4 also supports the explicitly enabled `extension write ... effect db` worker action when `workers.enable_writes` is `true`. Its declared `access` entries are the only transitions that `ctx.data.apply` can call. The server derives the actor from the verified principal, applies each transition's existing policy and contract, and keeps all callback writes, audit rows and the idempotency result in one catalog-fenced MySQL transaction. The validated worker output is committed with those writes; worker failure, invalid output, callback rejection or deadline expiry rolls the transaction back. Read extensions continue to reject `ctx.data.apply`.

A write extension may carry the declaration-only `internal` marker when only trusted server code should invoke it. Such an extension is omitted from generated client descriptors and rejected at public HTTP entry points; request JSON cannot grant this status. The trusted caller still uses the normal extension runner, verified principal, declared `access`, row policy, deadline, fence and transaction/saga checks. Without the marker, write extensions keep their existing public contract.

**Reading and creating inside a write extension (WBS 7.2.8, MySQL).** A write extension may also declare `access read.<Resource>` and `access create.<Resource>` (the resource needs an `expose create`). `ctx.data.read(query)` runs the public read under the caller's row and field policies inside the extension's own transaction, so the extension sees the row that its next transition is checked against. `ctx.data.create(res, {id: ...})` is a one-operation atomic bundle of the exposed create under the caller's `allow` rule. `ctx.data.apply(res, name, ids, key, values, expect)` passes the caller values and the expected current values of a `patch ... expect` transition (GENERAL-UPDATE), which is how an extension keeps an optimistic lock: when the row changed after the extension read it, the `expect` fails with `WIRE.CONFLICT`, the whole transaction rolls back, and an extension that lets the error out unchanged answers `WIRE.CONFLICT` to the caller, who may send the request again. Any refused ctx call poisons the invocation: an extension that swallows the error and returns normally is refused instead of committing. The Mongo and Redis read commands of the declared grants (`access mongo.<collection>`) are plain reads: they run at once and leave no step or saga log. The transition stays public (`expose apply`), so a caller can also call it directly; use it only for data that nothing else reads.

**PostgreSQL write extensions.** The PostgreSQL `/apply` write-extension path supports declared transitions, reads with `access read.<Resource>`, and creates with `access create.<Resource>`. Every operation uses the same transaction and caller. `ctx.data.read(query)` uses the public read's row and field policies and budgets, and sees preceding writes in the transaction. Set `read: "<Resource>"` in the query and declare the corresponding access grant. The operation rejects a missing grant with `WIRE.ACCESS_NOT_DECLARED` and a mismatching name with `WIRE.BAD_VALUE`.

`ctx.data.create(resource, values, key?)` requires `expose create`. It runs the resource's public field, allow, and readable-reference checks, creates one row, and returns its ID. The optional inner key is validated. Two calls with the same inner key in one invocation can create two rows. The outer `/apply` key covers the whole transaction and its response.

A refused ctx call invalidates the transaction. Returning normally after catching one yields `WIRE.EXTENSION_ERROR`. If the extension lets `WIRE.CONFLICT` or `WIRE.ALREADY_EXISTS` escape unchanged, the server returns that code. The server does not rerun the synchronous extension after a serialization failure or deadlock. The caller can resubmit with the same outer key after `WIRE.CONFLICT`. A PostgreSQL create error can leave the transaction aborted, so subsequent ctx operations cannot continue the write.

A ctx handle from an earlier invocation yields `WIRE.TOKEN_EXPIRED`. PostgreSQL write-extension reads that require encrypted output and creates of a resource with any encrypted field yield `WIRE.UNSUPPORTED`. The PostgreSQL write-extension path also rejects aggregate, Mongo, and Redis calls with `WIRE.UNSUPPORTED`.

### 쓰기 확장의 `ctx.data.apply`와 key

쓰기 확장(PostgreSQL·MySQL)의 시그니처는 `ctx.data.apply(resource, transition, ids, key, values, expect)`다. PostgreSQL은 전이의 `input` 객체를 마지막 선택 인자로 받는다. Python에서는 `await ctx.data.apply(res, name, ids, input={"qty": qty})`처럼 전달한다. 선택 인자는 Node의 `undefined` 또는 Python의 `None`으로 생략할 수 있다.

**key는 받아서 검사하고 버린다.** 문자열 key를 주면 동작한다. 길이 1~100바이트이고 제어 문자·보이지 않는 서식 문자가 없어야 하며, 그 밖의 값은 `WIRE.BAD_VALUE`(원인 분류 `ctx.apply.key_format`)다. `null`/`undefined`는 key가 없는 것과 같다. 이 호출은 전에 문자열 key를 `WIRE.UNKNOWN_KEY`로 거부했다(재현: 독립 소비자 검증 D1·C1). 서버가 key를 전이 대상(`target`)에 그대로 넘겼고 대상 검사가 모르는 키로 본 것이 원인이다.

key를 지원하되 쓰지 않는 이유(선택과 근거):

- 쓰기 확장 호출 전체가 바깥 요청의 멱등 key 아래 하나의 transaction에서 커밋된다. 같은 바깥 key로 다시 보내면 저장된 결과를 그대로 돌려주고(`replayed: true`) **확장을 다시 실행하지 않으므로** 안쪽 전이가 두 번 실행될 길이 없다. 안쪽 key가 따로 맡을 중복 제거가 없다.
- 반대로 안쪽 key를 장부로 쓰면 같은 호출 안에서 key 충돌 규칙을 새로 정해야 하고, 바깥 key와 이중 장부가 된다. 같은 확장 코드가 durable job(안쪽 key가 journal key다)과 쓰기 확장 사이에서 그대로 움직이도록 시그니처만 맞춘다.
- 결과적으로 한 호출 안에서 같은 key로 `ctx.data.apply`를 두 번 불러도 둘 다 실행된다. 중복을 막으려면 key가 아니라 전이의 `from` 조건이나 `expect`를 쓴다. 안쪽 key는 durable job의 `apply`에서만 journal에 남는다.
- 동기 쓰기 확장의 `ctx.data.create`도 안쪽 key를 멱등 장부에 기록하지 않는다. job 경로는 별도의 effect 장부 계약을 따른다.

`ctx.data.apply`가 거부되어도 확장이 오류를 잡고 성공을 반환하면 위 규칙대로 호출이 거부된다(poison). 이때 호출자에게는 `WIRE.EXTENSION_ERROR`만 가고, 원인은 아래 절에서 확인한다.

### 확장 실패의 원인

호출자가 보는 `WIRE.EXTENSION_ERROR`는 원인에 따라 다른 내용을 가질 수 없다(내부 정보와 비밀을 응답에 싣지 않기 위해서다). 그래서 서버가 첫 실패의 **원인 분류 코드** `cause`를 정해 두 곳에 남긴다.

| `cause` | 뜻 | 고칠 곳 |
|---|---|---|
| `ctx.apply.access_not_declared` / `ctx.read.access_not_declared` / `ctx.create.access_not_declared` | 확장 계약의 `access`에 없는 전이·읽기·create를 불렀다 | 확장의 `access` 목록 |
| `ctx.read.filter_not_exposed` | `ctx.data.read`의 필터가 해당 resource의 `expose read ... filter`에 열려 있지 않다(`id.eq`가 없는데 `id` 필터를 쓰는 경우 등) | 정의의 `filter` 선언 |
| `ctx.read.field_not_exposed` | 열리지 않은 필드를 `select`했다 | 정의의 `expose read select` |
| `ctx.apply.key_format` | `ctx.data.apply`의 key가 위 형식이 아니다 | 확장 코드 |
| `ctx.apply.unknown_key`·`ctx.read.unknown_key` | 요청에 알 수 없는 키가 있다 | 확장 코드 |
| `ctx.<op>.unsupported` | 이 어댑터가 지원하지 않는 ctx 호출(PostgreSQL의 `create`·`aggregate` 등) | 설계 |
| `ctx.<op>.stale_ctx` | 끝난 호출의 `ctx`를 붙들고 썼다 | 확장 코드 |
| `ctx.<op>.<코드 이름>` | 그 밖의 거부(`forbidden`, `missing_target`, `conflict` 등, 서버의 `WIRE.` 코드 이름을 소문자로) | 해당 코드의 설명 |
| `extension.exception` | 확장 코드가 예외를 던졌다(ctx 거부가 먼저 없었다) | 확장 코드 |
| `extension.reject_invalid` | `ctx.reject`의 코드나 메시지가 제한을 넘었다 | 확장 코드 |

- **서버 로그(항상).** 요청당 한 줄의 JSON 로그에 `cause` 필드가 붙는다: `{"event":"request","requestId":"req_...","route":"apply","status":200,"code":"WIRE.EXTENSION_ERROR","cause":"ctx.read.filter_not_exposed","ms":12}`. 신고에 적힌 `x-request-id`로 줄을 찾는다. 로그에는 분류 코드만 있고 확장이 던진 예외 문장, 필터 값, 토큰은 없다.
- **개발 모드 호출자 응답(선택).** 서비스 설정 `"developer_diagnostics": true`이면 응답에 `cause`와 `detail`이 더 붙는다. `detail`은 거부된 ctx 호출이 한 말(예: member.eq 필터는 계약에 없음, 허용: id.eq) 또는 확장이 던진 예외 문장이고 200자까지 잘린다. 기본값은 `false`이며 **운영 설정에 켜지 않는다**. 켜지 않으면 응답은 `{"ok":false,"code":"WIRE.EXTENSION_ERROR","msg":"공식 WRITE 확장 호출 거부","retry":"never","requestId":"..."}`뿐이다.

`ctx` 거부 하나 뒤 확장이 계속 진행해 다른 예외를 던져도 첫 거부가 원인이다(뒤의 예외는 증상이다). 재현·회귀: `spikes/spike-v4-worker/tests/write_ctx_key_and_rejection.rs`, `spikes/spike-v6-transport/tests/write_extension_dx_http.rs`.

읽기 확장(`extension read`, `/extension`)도 같은 `cause` 분류를 쓴다(FINAL-16). 응답의 `msg`는 `공식 읽기 확장 호출 거부`다. 읽기 확장은 트랜잭션이 없어서 ctx 호출이 거부된 뒤 확장이 오류를 잡고 정상 값을 돌려주면 호출은 성공이고(쓰기 확장의 poison 규칙이 없다), 거부된 호출을 던진 채 끝낸 경우에만 `cause`가 붙는다. 읽기 확장의 `ctx.read.access_not_declared`는 확장이 `access read.<Resource>`를 하나라도 선언했는데 목록에 없는 resource를 읽을 때다(하나도 선언하지 않으면 `expose read`가 있는 resource는 모두 읽힌다). 재현·회귀: `spikes/spike-v6-transport/tests/read_extension_diagnostics_http.rs`. operation(`operation read`)은 ctx 호출이 없어 분류하지 않는다.

### 업무 거절: `ctx.reject`

확장이 업무 규칙으로 호출을 거절할 때(재고 부족, 마감 지남 등)는 예외가 아니라 `ctx.reject`를 던진다.

```js
export async function place(input, ctx) {
  const stock = /* ... ctx.data.read로 재고를 읽는다 ... */ 0;
  if (stock < input.qty) throw ctx.reject("INSUFFICIENT_STOCK", "재고가 부족합니다");
  // ...
}
```

```python
async def place(input, ctx):
    if stock < input["qty"]:
        raise ctx.reject("INSUFFICIENT_STOCK", "재고가 부족합니다")
```

- 호출자는 `{"ok": false, "code": "WIRE.EXTENSION_REJECTED", "appCode": "INSUFFICIENT_STOCK", "msg": "재고가 부족합니다", "retry": "never"}`를 받는다. SDK의 읽는 법은 [SDK](SDK.md)의 "쓰기 확장과 create 호출, 업무 거절"이다.
- **제한(서버가 검사한다).** `appCode`는 대문자 영문으로 시작하는 대문자·숫자·밑줄 48바이트 이하(`^[A-Z][A-Z0-9_]{0,47}$`)다. `.`을 허용하지 않으므로 `WIRE.FORBIDDEN` 같은 플랫폼 코드를 흉내 낼 수 없다. 메시지는 공백만이 아닌 200자 이하이고 제어 문자(줄바꿈 포함)와 보이지 않는 서식 문자가 없다. 제한을 넘으면 거절이 아니라 확장의 버그로 보고 `WIRE.EXTENSION_ERROR`(`cause` `extension.reject_invalid`)가 된다. 메시지는 호출자 화면에 그대로 보일 수 있으니 내부 정보나 비밀을 넣지 않는다.
- Node/Python worker의 `ctx.reject`는 native string 코드/메시지만 수용한다. 메시지 생략 또는 null/None은 코드 자체를 사용한다. 비문자열을 자동 변환하거나 잘못된 거절 메타데이터를 업무 거절로 전송하지 않고 일반 확장 오류로 처리한다. 문자열 형식·길이·제어 문자 및 실행/롤백 정책은 기존 서버 검사에 따른다.
- **롤백.** 거절을 던지기 전까지 이 호출이 쓴 모든 것(`ctx.data.apply`, MySQL의 `create`, Mongo·Redis의 보상 가능한 효과)이 되돌려진다. 확장이 부른 ctx 호출이 이미 거부된 뒤(poison)에 `ctx.reject`로 끝나면 첫 거부가 원인이므로 `WIRE.EXTENSION_ERROR`다(업무 거절로 가장하지 못한다).
- **멱등 기록.** 거절은 멱등 기록을 남기지 않는다. 다른 롤백형 실패(`WIRE.FORBIDDEN`, 불변식 위반 등)와 같다. 같은 key로 같은 요청을 다시 보내면 확장이 새로 실행되어 그때의 상태로 다시 판단한다(재고를 채운 뒤 같은 key가 성공할 수 있다). 거절 결과를 재생하지 않는 이유는 업무 판단이 시간에 따라 바뀌는 것이 정상인 경우(재고, 마감)를 거절 결과 하나가 영구히 고정하면 안 되기 때문이다. 성공만 key에 묶여 재생된다. 같은 요청을 거절된 채로 두고 싶은 앱은 호출자가 거절을 기억해야 한다.
- 코드 버그는 이 경로가 아니다. 예외를 던지면 그대로 `WIRE.EXTENSION_ERROR`이고 응답은 원인을 말하지 않는다(위 절).
- 범위(2026-12-27 확인): 쓰기 확장(PostgreSQL·MySQL의 `/apply` 확장)과 PostgreSQL의 읽기 operation(`/operation`)은 `WIRE.EXTENSION_REJECTED`와 `appCode`·`msg`를 호출자에게 전달한다. durable job에서는 run이 한 번에 `FAILED`가 되고(재시도 없음) `run.error`가 `WIRE.EXTENSION_REJECTED`다. job의 업무 사유는 status의 `run.rejection`(`{"appCode": "INSUFFICIENT_STOCK", "message": "재고가 부족합니다"}`)으로 전달한다. `run.error`는 계속 플랫폼 코드 `WIRE.EXTENSION_REJECTED`이고, `rejection`은 그 코드로 실패한 run에만, 그리고 결과 보관 기간(`result_ttl`) 안에서만 나타난다. 코드와 문장은 동기 거절과 같은 한도(코드 48바이트 이하, 문장 1~200자, 제어·비가시 서식 문자 없음)를 통과한 값이고, 한도를 벗어난 `ctx.reject`는 `WIRE.EXTENSION_ERROR`가 되며 사유가 없다. 예외 문장, 스택, 경로, worker 출력은 어떤 경로로도 status에 실리지 않는다. 불확실한 effect가 남아 `WIRE.EFFECT_UNKNOWN`으로 바뀐 run, 취소된 run, 중첩 job의 부모 journal에는 사유가 없다. 사유는 `aip_jobs.reject_code`·`reject_message`(PostgreSQL `text`, MySQL `VARCHAR`)에 저장하고 payload 만료와 operator redrive에서 지운다. 이전 릴리스가 만든 PostgreSQL schema는 `aip service migrate`가 두 열을 `ADD COLUMN IF NOT EXISTS`로 더하고, MySQL은 `aip service adopt-external --apply`를 다시 실행하면 더한다([결정 기록](../plan-docs/decisions/EXEC-08-job-rejection-status-2026-12-27-claude.md)). MySQL 어댑터는 동기 읽기 operation(`/operation`)을 아직 지원하지 않고 `WIRE.ADAPTER_UNSUPPORTED`로 거부한다.

**정의가 선언한 거절(`WIRE.RULE_REFUSED`).** 확장 코드 없이 정의의 `error NAME "문장"`과 전이·operation의 `require 조건 else NAME`으로도 같은 업무 거절을 낸다(BIZ-03). 호출자는 `{"ok": false, "code": "WIRE.RULE_REFUSED", "appCode": "NOT_READY", "msg": "문장", "retry": "never"}`를 받는다. 모양은 `WIRE.EXTENSION_REJECTED`와 같고 거절의 출처만 다르다. 평가 순서는 `allow`, `from`, `require`(선언 순서, 처음 거짓인 항목)이다. `allow`를 통과하지 못한 호출자는 기존 `WIRE.FORBIDDEN`·`WIRE.ACCESS_DENIED`·`WIRE.MISSING_TARGET`을 받고 선언한 오류를 볼 수 없다. `from` 실패는 `WIRE.INVALID_STATE`로 남는다. 조건이 거짓이거나 NULL이면 거절한다(닫힌 쪽으로 실패). 거절은 쓴 것을 모두 되돌리고 멱등 기록을 남기지 않는다.

- **job.** enqueue 때 operation의 `require`를 검사하며, 거절되면 run이 만들어지지 않는다. job 안의 확장이 `ctx.data.apply`에서 선언된 거절을 받고 잡지 않으면 run은 `FAILED`, `run.error`는 `WIRE.EXTENSION_REJECTED`이고 `run.rejection`에 선언한 `appCode`와 문장이 남는다(기존 `reject_code`·`reject_message` 열을 쓰며 schema는 바뀌지 않는다). 확장이 `catch`하면 `err.code`가 `WIRE.RULE_REFUSED`이고 `appCode`와 문장은 worker에 전달하지 않는다(worker 스크립트 바이트가 job 구현 digest에 들어가므로 바꾸지 않았다).
- **확장 안의 `ctx.data.apply`가 받는 거절은 호출자 쓰기 확장 경로에서도 `WIRE.EXTENSION_REJECTED`와 같은 `appCode`로 나온다.**
- `require`는 `operation ... read|job`과 전이에만 쓴다. stream·workflow·native 키 쓰기·resource 확장에는 쓰지 못하고 정의 검사에서 거부한다. 항목당 8개, 정의당 오류 64개까지다. operation의 `require`는 호출(또는 enqueue) 시점에 한 번 평가하며 job 실행 중 재인가 지점에서는 다시 평가하지 않는다. 멱등 key로 다시 보낸 enqueue는 이미 만든 run을 재생하며 `require`를 다시 평가하지 않는다(run이 아직 없을 때만 평가한다).
- **자식 admission.** `ctx.jobs.run`으로 시작하는 자식과 workflow step의 자식도 부모 주체의 요청처럼 자식 operation의 `allow` 다음에 자기 `require`를 평가한다. `ctx.jobs.run`은 선언 거절을 받으면 `err.code === "WIRE.RULE_REFUSED"`로 잡을 수 있고(선언 거절은 effect journal에 `appCode`와 문장까지 남아 같은 effect key의 재생이 같은 거절을 낸다), 잡지 않으면 부모 run은 `WIRE.EXTENSION_REJECTED`와 `rejection`으로 끝난다. workflow step은 `WIRE.RULE_REFUSED <NAME>`(step 오류)으로 실패하고 workflow run의 `error`는 코드 `WIRE.RULE_REFUSED`다. 자식 run은 만들어지지 않는다. 웹훅이 받은 배달을 operation의 `require`가 거절하면 공급자에게 `422`로 답하고 재시도 대기는 요구하지 않는다.
- 타입이 있는 SDK는 [SDK](SDK.md)의 "정의가 선언한 업무 거절"을 본다.

세 부류는 모든 경로에서 서로 다른 결과다. 호출자 응답의 `code`와 `retry`로 구분한다.

| 부류 | 예 | code | retry(동기) | durable job |
| --- | --- | --- | --- | --- |
| 업무 거절 | `ctx.reject` | `WIRE.EXTENSION_REJECTED` | `never` | 즉시 `FAILED`, 1회 시도 |
| 확장 결함 | 잡지 않은 예외, 거부된 ctx 호출 | `WIRE.EXTENSION_ERROR` | `never` | 즉시 `FAILED`(`retry_uncaught_errors`를 켠 job만 재시도) |
| worker 소멸 | 비정상 종료, 메모리·pid 제한 초과 | `WIRE.WORKER_FAILED` | `later` | 시도 한도까지 재시도 후 `FAILED` |
| 인프라 | DB 연결 끊김 | `WIRE.DB_UNAVAILABLE` | `later` | 시도 하나만 소모하고 재시도, 성공할 수 있다 |

응답과 job 결과에는 확장이 던진 예외 문장, 경로, 스택이 없다. 동기 응답에는 `requestId`가 있어 서버 로그의 `request` 줄을 찾을 수 있다. job은 시도마다 `job_attempt_finished`(PostgreSQL) 또는 `mysql_job_attempt_finished` 줄이 run id, 시도 번호, 상태, 플랫폼 코드만 남긴다. 검증: `spikes/spike-v6-transport/tests/exec08_error_classes.rs`(Node/Python, 서버 로그 대조, 개인 표식 누출 검사), MySQL은 `crates/aip-cli/tests/mysql_exec_contracts.rs`.


MySQL durable HTTP jobs now connect enqueue/status/result/cancel to the lease store and an adapter-owned worker supervisor. Managed data reads, aggregates, transitions and nested jobs use declared capabilities. Each data effect commits its business change, audit and receipt together; a retry replays the receipt. Status hides output, and result access rechecks the current principal and operation policy. Existing deployments install the additive effect journal by reapplying `adopt-external --apply` with the migration role; runtime startup checks its InnoDB engine, primary key and columns and performs no DDL. Real Node/Python asynchronous execution passed Linux CI. Configured schedules, signed webhooks and outbox handlers start jobs in the same store as the bound service principal; a user cannot enqueue the operations they feed or use their reserved keys. Subsequent MySQL slices connect journaled named HTTP effects, owner event publishing and `/events/read`, message queues and handlers, and managed file job/client routes (client uploads require `workers.enable_file_uploads`). These are separate from realtime SSE/WebSocket subscriptions, object storage and file mounts, which remain unsupported in the MySQL service. See the corresponding implementation commits `bb6cc094`, `1d2efaa6`, `2caa96098`, `fbe8e794` and `a0daf811`; historical Linux CI evidence does not establish full PostgreSQL parity.

The existing `POST /capabilities` infrastructure catalog and MySQL `service serve` listening event report each adapter's `configured` flag and `status` (`ready` or `unavailable`). An absent optional adapter remains unavailable only for calls that use it; it does not prevent the service or unrelated reads from starting. If an adapter is configured but its connection/readiness check fails, startup still fails before the listening event is emitted. These status fields contain no URI, environment-variable value, credential or data.

### Existing optional MongoDB and Redis compatibility capabilities

The optional MongoDB/Redis adapter surfaces are historical, explicitly scoped
capabilities rather than a general independent database API. Declaring the
adapter configuration does not itself grant access; the individual extension
or job must declare the existing supported capability, and the running
service applies its established checks.

The exact configuration and capability names, scope restrictions, TLS,
command/size bounds, write and retry behavior are preserved separately in
the [legacy MongoDB and Redis capability reference](LEGACY-MONGO-REDIS-CAPABILITIES.md).
Those compatibility details do not establish new generic provider semantics
or release-artifact support. Do not substitute arbitrary new collection/key
capabilities. Product support and release criteria remain in [SUPPORT](SUPPORT.md)
and [RELEASE-GATE](RELEASE-GATE.md).

**Creating rows from a job (PostgreSQL and MySQL).** `access create.<Resource>` (the resource must have an `expose create`) lets a job call `ctx.data.create(res, values, key)`, which returns the id of the new row. The server runs it as a one-operation atomic bundle in the same fenced transaction as the effect journal row, under the job principal's own `allow` rule, so the create contract (field allowlist, defaults, unique constraints) is the one a client meets. A unique violation is recorded as `WIRE.ALREADY_EXISTS` and replays as that error, which the extension may catch and skip. Job apply with patch/expect uses the declared field and optimistic-lock contract; conflicts leave no committed effect receipt. PostgreSQL accepts its declared arithmetic input forms. MySQL accepts non-null Int and Decimal (precision ≤35, scale ≤18) transition targets, positive literal or declared input terms, single +/−/*/division and 2–4 term additive chains. Multiplication/division use Int terms; Int division truncates toward zero, Decimal division requires exact scale, and every intermediate must fit the target numeric domain. These expressions read the locked pre-update audit snapshot and use bound results, not floating point or implicit DB rounding. At most 10,000 computed field/row assignments per transition; row-field arithmetic terms remain unsupported. MySQL update effects can now use the same literal/declared-input arithmetic against locked child values. Guarded update effects evaluate when before the parent transition, preserve direct scalar pre-state values, and match children after the parent transition. Related/latest guarded assignments and unsupported scalar types remain refused; non-update parameterized effects remain refused. Child matches are bounded, ambiguous matches refused, and update-effect audits and result ranges participate in the same transaction. New adapter coverage is pending live verification. The new PostgreSQL create and parameterized apply paths fail closed on deployments with encrypted fields until the job host can reuse the transport's sealing pipeline. This does not remove the current adapter restrictions or promise whole-job rollback.

**Query-string endpoints (WBS 7.2.7).** An integration with `"method": "GET"` and `"query_params": ["part", "pageToken", ...]` is called with `ctx.http.call(name, {part: "snippet", pageToken: "..."}, key)`: the extension supplies scalar values for the listed names only (percent-encoded into the query, no body); the URL, the method and the secret stay the server's. `"secret_query_env": {"name": "key", "env": "YOUTUBE_API_KEY"}` adds a query parameter whose value comes from the service environment, so an API key never reaches the worker. Names, secret and allowed parameters are part of the endpoint fingerprint. A query endpoint only reads, so a call whose answer was lost is not recorded as unknown: the digest-bound intent retains a retryable failure receipt (`WIRE.DELIVERY_FAILED`) and the same key and input may ask again.

The relational transaction cannot include these writes, so they follow the original's saga (`common/saga`). Every external effect happens before the relational commit. A call that passes `compensate=True` keeps a way back (insert: delete it; upsert: delete the new row or restore the old document; delete: insert it back; Redis `set_ex`/`set_nx_ex`/`delete`/`getdel`: restore the old value and remaining life, or delete). If the extension fails, the relational checks fail or the commit is refused, the server undoes the compensable steps newest first; one failing undo does not stop the others and the call answers `WIRE.COMPENSATION_FAILED` naming the steps. A commit whose result is unknown (`WIRE.COMMIT_UNKNOWN`) is **not** undone, because the transaction may have committed. Calls without `compensate` (frame upserts, counters, lists) are not undone. The saga log is the original's `saga_transaction_log` document (`transaction_id`, `status` `in_progress`/`completed`/`compensating`/`compensated`/`failed`, `steps[]` with `compensation_data`); it is written before the first compensable effect and rewritten as the saga advances, and its extra status `unknown` marks a lost commit answer. If Mongo cannot take the log entry, the compensable effect does not happen. Without Mongo the log does not exist and compensation still runs from memory. The server is the only writer of the log collection: no extension grant reaches it.

### 확장 ABI

기존 ABI1 Worker를 작성하는 개발자·AI는 실제 선언 member 하나의 타입과 capability 이름을 private local declaration-only artifact로 선택적으로 생성할 수 있다. 제품 runtime/ABI 또는 공개 SDK가 바뀌지 않으며, 설치·접근 권한이나 기능 지원 검증은 별도다. 정확한 명령과 지원 범위는 [Worker authoring](WORKER-AUTHORING.md)을 참고한다.

등급(안정·실험적·내부), 오류와 예산·취소·정산 계약, worker frame protocol의 정본은 [확장 ABI](EXTENSION-ABI.md)다. 아래는 ABI 선언의 동작이다.

확장 모듈은 자신이 기대하는 worker ABI 버전을 선언할 수 있다. Node는 `export const aipAbi = 1;`, Python은 모듈 변수 `AIP_ABI = 1`이다. 선언하지 않은 확장은 ABI 1로 본다(기존 확장은 수정 없이 계속 동작한다). 현재 worker가 지원하는 ABI는 1이며 `ctx.abi`로 확인할 수 있다(`ctx.d.ts`, `aip_ctx.py`).

- 선언이 1부터 지원 버전 사이의 정수가 아니면(더 높은 ABI, 0, 음수, 실수, 문자열, null, bool, 안전하지 않은 큰 정수) 확장 함수는 **실행되지 않고** `WIRE.EXTENSION_ABI_UNSUPPORTED`로 끝난다. retry는 `never`이고 durable job은 시도 1회로 `FAILED`가 된다. 메시지는 고정 문장이며 모듈 이름, 값, 원인을 싣지 않는다.
- worker가 직접 이 코드를 만들어 보내도 신뢰하지 않는다. 확장이 `AipError`로 같은 코드를 위조하면 일반 `WIRE.EXTENSION_ERROR`로 처리한다.
- 호환 정책: 같은 ABI 번호 안에서는 `ctx` 필드와 메서드를 추가만 한다. 기존 필드의 의미, 이름, 오류 코드를 바꾸거나 제거하는 변경은 ABI 번호를 올린다. 새 ABI를 지원하는 worker도 낮은 ABI 선언을 계속 받아들이는 것이 목표이며, 어느 버전을 몇 번 동안 받아들일지는 ABI를 처음 올릴 때 정한다.
- worker 소스는 구현 digest에 들어가므로(`worker_abi_digest`) worker가 바뀐 서버로 업그레이드하면 이미 수락된 durable job이 한 번 `WIRE.IMPLEMENTATION_CHANGED`로 끝난다. 아래 Upgrade 주의와 같다.
- 확장 코드는 stdout에 쓰지 않는다(`console.log`, `print`). stdout은 worker frame 채널이라 JSON frame이 아닌 줄과 모르는 frame type은 건너뛰지 않고 `WIRE.WORKER_FAILED`로 끝낸다. 로그는 stderr로 보낸다.
- 검증: `spikes/spike-v4-worker/tests/python_frame_limit.py`의 `ExtensionAbiTest`(같은 선언 행렬을 Node와 Python에 적용), `spikes/spike-v6-transport/tests/extension_abi.rs`(읽기 operation, 쓰기 확장, job; 두 언어의 결과가 같음).
- 결정 기록: [EXEC-01](../plan-docs/decisions/EXEC-01-extension-abi-2026-12-26-claude.md).

### 확장 접근 범위

`access` 선언에 없는 ctx 호출은 SQL 전에 `WIRE.ACCESS_NOT_DECLARED`로 거부된다. `internal` 전이는 호출자가 `/apply`로 직접 적용할 수 없고(`WIRE.NOT_EXPOSED`) 해당 전이를 `access`에 적은 쓰기 확장과 job만 적용한다. 확장의 모든 ctx 읽기와 적용은 호출자의 정책(`rows read when`, `allow`, 명명된 규칙)을 그대로 따라서 다른 행위자의 행이나 정지된 행위자의 행에는 닿지 못한다. 동기 쓰기 확장이 나중에 실패하면 그 전에 적용한 전이도 모두 롤백된다. durable job은 효과마다 따로 커밋하므로 이후 실패해도 커밋한 효과는 정확히 한 번 남고, 재시도는 journal 영수증을 재생한다. 확장 안의 `ctx.data.read` 페이지는 호출자 자신의 행만 선언된 정렬로 돌려준다. 검증: `spikes/spike-v6-transport/tests/exec03_extension_access.rs`(PostgreSQL, Node/Python), `crates/aip-cli/tests/mysql_exec_contracts.rs`(MySQL). 결정 기록: [EXEC-03](../plan-docs/decisions/EXEC-03-extension-access-contract-2026-12-27-claude.md).

### 패키지와 자원 제한 운영

- 서드파티 패키지(예: numpy, simple-statistics)는 `workers.runtime_executable`(venv의 python), `read_only_paths`, `environment`로 지정한다. 격리 아래에서 패키지 트리는 읽기 전용이고 호스트 환경 변수와 비밀 파일은 보이지 않으며 네트워크 연결은 막힌다. 검증: `spikes/spike-v6-transport/tests/job_package_isolation.rs`(Linux Bubblewrap CI 실행 포함).
- Linux에서 `cgroup_root`와 `resource_limits`를 설정하면 메모리 폭주(Python/Node), 스레드 폭탄, 비정상 종료 후에도 이미 커밋한 효과가 정확히 한 번 남고, worker 프로세스·cgroup 하위 디렉터리·DB 연결이 남지 않고, 오류가 반복돼도 worker 슬롯이 새지 않는다. 검증: `spikes/spike-v6-transport/tests/job_resource_faults.rs`, 실제 cgroup v2는 `.github/workflows/exec-resources.yml`의 `cgroup-managed`가 systemd 위임 scope에서 실행한다.
- 패키지 내용은 구현 digest에 들어가지 않으므로(위 digest 설명) 배포자가 lockfile과 immutable 배포로 고정한다. 내용 digest 검증은 도입하지 않았다([EXEC-12 결정](../plan-docs/decisions/EXEC-12-package-isolation-2026-12-27-claude.md)).

### 외부 HTTP 호출의 HTTPS, 멱등 key, 재시도

`ctx.http.call`이 실제로 하는 일과 하지 않는 일이다. 일부는 설정으로 바꿀 수 없는 의도된 고정값이다(FINAL-16 독립 구현에서 처음 막혔던 점이라 한곳에 적는다).

- **HTTPS는 필수이고 기본값을 낮추는 설정은 없다.** integration `url`은 `https`여야 한다. 예외는 `allow_loopback: true`인 endpoint가 loopback 주소(`localhost`, `127.0.0.1`, `::1`)로 향할 때의 `http`뿐이며 개발용이다. 사설 주소는 `allow_private_networks`를 따로 켜지 않으면 막힌다. 사내 평문 HTTP 서비스를 부르려면 그 앞에 TLS를 두거나 loopback 중계를 둔다.
- **`ctx.http.call`은 스스로 재시도하지 않는다.** 한 번 보내고 결과(또는 `WIRE.EFFECT_UNKNOWN` 등)를 돌려준다. 재시도는 job 단위다. 확장이 `throw ctx.retryLater(...)`하거나 job이 인프라 실패로 끝나면 같은 run이 다시 돌고, 이미 기록된 HTTP 효과는 재생된다. 대기는 [재시도 정책](#재시도-정책)의 job backoff(생략 시 1초에서 두 배씩 최대 30초)이거나 확장이 고른 `afterMs`(1초 이상 1시간 이하)다. job 단위 설정만 있고 호출 단위 backoff 설정은 없다.
- **`Idempotency-Key` 헤더는 서버가 만든다.** 값은 `sha256("aip-effect:<endpoint 이름>:<run id>:<effect key>")`의 16진수이며 확장이 값을 고르지 못한다(헤더 이름도 `Idempotency-Key`로 고정이다). 같은 run의 재시도는 같은 값을 보내므로 provider가 이 헤더로 중복을 걸러 주면 한 번만 처리된다. provider가 자기 쪽 id(원본 메시지 id 등)를 요구하면 그 id는 요청 본문이나 header 설정이 아니라 **업무 데이터 안의 키**로 넣는다. 값 계산은 `provider_idempotency_key`(`crates/aip-execution/src/integrations.rs`)이고 운영자가 이 값으로 provider 쪽 기록을 찾을 수 있다([운영: effects settle](OPERATIONS.md#실패-job-조회와-재처리)).

### Circuit breaker

endpoint마다 `circuit_breaker`를 설정하면 Resilience4j·opossum과 같은 방식으로 장애 provider에 요청을 계속 보내지 않는다.

```json
{"name":"crm","url":"https://crm.example/v1/tickets","method":"POST","timeout_ms":5000,
 "max_request_bytes":65536,"max_response_bytes":65536,
 "circuit_breaker":{"failure_threshold":5,"open_ms":30000}}
```

- 연속 `failure_threshold`회(1회에서 1000회) 연결 실패나 5xx 응답이 나면 `open_ms`(최대 1시간) 동안 그 endpoint로 요청을 보내지 않는다. 5xx 응답 자체는 지금처럼 확장에 status로 돌려준다.
- 열린 동안의 `ctx.http.call`은 `WIRE.CIRCUIT_OPEN`을 던진다. 요청을 보내지 않은 것이 확실하므로 effect journal에 동일 요청 digest를 보존한 재시도 가능 실패를 기록하며, `WIRE.EFFECT_UNKNOWN`과 달리 확장이 잡아서 분기하거나 `throw ctx.retryLater()`로 같은 key를 나중에 다시 보낼 수 있다. 이미 journal에 기록된 같은 key 호출은 circuit과 무관하게 재생된다.
- `open_ms`가 지나면 요청 하나만 시험으로 보낸다(half-open). 성공하면 닫고, 실패하면 다시 연다. 시험의 만료는 `open_ms`와 OAuth+API 요청 기한(`timeout_ms`의 두 배) 중 큰 값이다. 전송 전 취소·토큰 발급 실패는 해당 시험을 해제하고, 전송 후 취소는 반개방 회로를 다시 연다. 이미 이전 세대로 넘어간 시험의 결과는 새 상태를 덮지 않는다. 취소는 원격 부작용의 취소를 보장하지 않는다.
- 상태는 서버 process마다 따로 둔다. 여러 instance가 상태를 공유하지 않는다. 설정값은 요청의 의미를 바꾸지 않으므로 implementation fingerprint에 넣지 않는다.

### Outbound rate limit

provider가 허용하는 호출 수를 넘기지 않도록 endpoint마다 `rate_limit`(endpoint 전체)과 `principal_rate_limit`(호출을 일으킨 principal별)을 설정할 수 있다. 둘 다 선택이고 함께 써도 된다.

```json
{"name":"crm","url":"https://crm.example/v1/tickets","method":"POST","timeout_ms":5000,
 "max_request_bytes":65536,"max_response_bytes":65536,
 "rate_limit":{"limit":600,"window_ms":60000,"burst":20,"burst_window_ms":1000},
 "principal_rate_limit":{"limit":30,"window_ms":60000}}
```

- `limit`(1에서 1000000)회를 `window_ms`(100에서 86400000) 동안 보낼 수 있다. 고정 창이며 첫 호출에서 시작한다. `burst`는 더 짧은 창(`burst_window_ms`, 기본 1000)의 추가 상한이다. `limit` 이하, `window_ms` 이하여야 하며 짧은 순간에 한도를 한꺼번에 쓰는 것을 막는다.
- `rate_limit`은 이 endpoint를 부르는 모든 호출이 한 통을 나눠 쓴다. `principal_rate_limit`은 job을 만든 principal마다 따로 센다. 메일처럼 principal이 없는 서버 호출은 `(system)` 한 통을 함께 쓴다. 한 호출의 모든 창은 한 트랜잭션에서 함께 통과하거나 함께 거절되므로, 거절된 호출은 어느 통에서도 한도를 쓰지 않는다.
- 카운터는 데이터베이스가 가진다. PostgreSQL은 inbound 한도와 같은 `aip_rate_limits`(데이터베이스 시각과 행 잠금)를, MySQL은 `aip_egress_limits`(`adopt-external --apply`가 만든다)를 쓰므로 여러 server instance가 같은 한도를 나눈다. 서버 인스턴스가 늘어도 호출 수의 합이 한도를 넘지 않는다. 카운터 이름은 integration 이름과 principal의 단방향 digest이며 둘 다 담지 않는다.
- 한도를 넘은 `ctx.http.call`은 요청을 보내지 않고 `WIRE.INTEGRATION_RATE_LIMITED`를 던진다. `WIRE.CIRCUIT_OPEN`처럼 확정 미전송이므로 effect journal에 같은 요청 digest를 보존한 재시도 가능 실패(`FAILED`, `retryableHttp`)로 남고 `UNKNOWN`이나 적용됨으로 표시되지 않는다. 같은 key와 입력으로 다시 보낼 수 있고, 확장은 잡아서 분기하거나 `throw ctx.retryLater(reason, {afterMs})`로 job을 미룰 수 있다. 이미 journal에 있는 같은 key의 호출은 한도와 무관하게 재생된다. 제한이 풀리는 시각은 서버 내부 판단에만 쓰이며 확장에는 전달하지 않는다.
- 카운터를 읽지 못하면(저장소 장애, 표 없음, 5초 안에 결정하지 못함) 서버는 닫힌 채로 실패한다. 요청을 보내지 않고 `WIRE.INTEGRATION_LIMIT_UNAVAILABLE`을 던지며, 이것도 확정 미전송이다. 한도를 선언했는데 카운터를 둘 수 없는 서비스(배포 fence 없음, MySQL에서 `aip_egress_limits`가 없음)는 시작을 거절한다.
- 열린 circuit은 한도를 쓰지 않는다(circuit을 먼저 본다). 한도 거절은 provider 실패가 아니므로 circuit의 연속 실패에 세지 않는다. 한도는 OAuth 토큰 요청보다 먼저 확인한다.
- 대상은 이름이 붙은 HTTP integration이다. 구독자 URL로 보내는 outbound webhook은 대상이 아니다. 운영자가 `aip service jobs effects settle --lookup`으로 직접 보내는 한 번의 조회는 카운터를 보지도 쓰지도 않는다.
- 이 설정은 요청의 의미를 바꾸지 않으므로 integration fingerprint에 넣지 않는다. 설정이 없는 기존 서비스는 동작도 fingerprint도 그대로다. 창은 고정 창이라 창 경계에서 최대 두 배까지 지나갈 수 있다. principal별 카운터는 PostgreSQL에서 10만 개 scope를 넘으면 가장 먼저 끝나는 창부터 밀려난다(inbound 한도와 같은 규칙).

### 제공자 응답 상태로 재시도 (`retry`)

기본 동작에서 provider가 준 429나 503은 확장이 읽는 정상 응답이고, effect journal은 이를 성공으로 기록해 이후 모든 시도에서 그대로 재생한다. 그래서 확장이 `retryLater`를 던져도 같은 key의 호출은 provider에 다시 가지 않는다. 이 고정 동작이 필요 없는 integration은 `retry`를 선언해 바꿀 수 있다. 선언하지 않은 integration은 journal 행, 코드, digest, 설정 해석이 모두 이전과 같다(옵트인 전용).

```json
{"workers":{"integrations":[{"name":"billing","url":"https://billing.example/charge","method":"POST","timeout_ms":5000,
  "max_request_bytes":4096,"max_response_bytes":65536,"retry":{"statuses":[429,503],"honor_retry_after":true}}]}}
```

- `statuses`는 필수이고 425·429·503 중 서로 다른 값 1개 이상이다. 세 값은 provider가 "처리하지 않았으니 나중에 다시 오라"고 말하는 상태라서만 허용한다. 408·500·502·504는 요청이 처리되지 않았음을 말해 주지 않으므로(게이트웨이가 provider의 처리 뒤에 시간 초과를 낼 수 있다) 허용하지 않는다. 그 밖의 값, 빈 목록, 중복은 `INTEGRATION_CONFIG`로 시작을 거절한다. `honor_retry_after`의 기본은 `true`다. `stream` endpoint에는 쓸 수 없다. 이 설정은 integration fingerprint와 job digest에 들어가지 않는다.
- **provider가 실제로 응답했을 때만 적용한다.** 나열한 status를 받으면 서버는 본문을 읽지 않고(HTML 오류 페이지, 빈 본문, 제한을 넘는 본문이어도 같다) 상태 줄과 헤더만으로 그 호출을 성공으로 기록하지 않고, 같은 요청 digest를 보존한 재시도 가능 실패(`FAILED {"code":"WIRE.INTEGRATION_RETRY_STATUS","retryableHttp":true}`)로 남긴다. 응답을 받지 못한 호출(시간 초과, 연결 끊김)은 이전처럼 `UNKNOWN`이고 자동으로 다시 보내지 않는다. 응답을 받고 기록하기 직전에 서버가 죽은 경우도 같은 `PENDING`→`UNKNOWN` 경로다. 나열하지 않은 status(200, 404 등)는 정상 응답이다.
- **재시도는 같은 provider `Idempotency-Key`로 다시 보낸다.** 같은 run의 effect key는 시도마다 같은 헤더를 만든다. provider가 그 헤더로 중복을 걸러 주면 부수 효과는 한 번이다. 재시도가 안전한 이유는 같은 key를 다시 쓰고 이 상태들이 요청이 처리되지 않았음을 알리기 때문이다. 다만 서버는 처리되지 않았음을 검증하지 못한다. `Idempotency-Key`를 무시하는 provider라면 425·429·503 응답이 실제로 처리되지 않았음을 provider가 보증하는 경우에만 이 설정을 쓴다.
- **확장에는 `ctx.http.call`의 오류로 전달한다.** `error.code`가 `WIRE.INTEGRATION_RETRY_STATUS`다. 확장이 잡으면 확장이 정하고(job은 재시도하지 않는다. journal에는 재시도 가능 표시가 남는다), 잡지 않고 그대로 끝내면 그 시도가 이 코드로 실패해 job 정책이 재시도한다. 확장이 다른 오류로 바꿔 던지면 평소처럼 `WIRE.EXTENSION_ERROR`다. 성공 응답의 모양은 바뀌지 않는다. 자식 `ctx.jobs` 단계 안의 `ctx.http.call`이 나열한 상태를 받고 자식이 잡지 않으면, 자식 단계의 journal 행도 재시도 표시(`{"code":"WIRE.INTEGRATION_RETRY_STATUS","retryableChild":true}`)로 남고 부모 시도가 같은 코드로 실패한다. 다음 시도에서 부모의 `ctx.jobs` 행이 다시 열리고 자식은 처음부터 다시 돌며, 이미 끝난 자식의 effect는 journal에서 재생되고 provider 호출만 같은 key로 다시 나간다자식 journal이 종결 실패로 남아 부모가 `WIRE.STEP_FAILED`로 끝나는 일은 이 경로에서 없다.
- **시도 횟수와 대기는 job 정책이 정한다.** `job_policies[].max_attempts`와 `backoff`를 그대로 쓰고, 이 코드를 위한 별도 횟수나 대기 설정은 없다. `honor_retry_after`가 `true`이고 provider가 `Retry-After`(초 또는 HTTP-date)를 보냈다면 다음 대기는 job backoff의 그 시도 대기와 `Retry-After` 중 긴 쪽이다. 즉 provider의 값은 대기를 늘리기만 하고 backoff를 대신하지 않는다. `jitter: full`이면 무작위로 뽑은 값과 provider 값 중 큰 쪽으로 기다린다. 뽑는 것과 비교는 같은 SQL 문장에서 하므로 provider 값보다 짧아지지 않고, provider 값이 backoff 상한 안이면 뽑은 값의 분산도 그대로 남는다. `Retry-After`는 **300초에서 자른다**(더 긴 요구는 300초로 취급하고 시도 상한이 run을 끝낸다). 더 긴 대기는 응용이 `retryLater`로 정한다(1시간까지). 늘어난 대기만큼 run 기한도 `retryLater`와 같은 방식으로 늘어난다. 여러 값이 섞인 `Retry-After`나 해석할 수 없는 값은 없는 것으로 본다. `retryLater(afterMs)`는 여전히 우선이다(이때 `Retry-After`는 보지 않는다). run 기한이 남은 시간에 평소 대기가 들어가지 않으면 힌트가 있어도 run은 `FAILED`로 끝난다.
- **범위.** 이 설정은 durable job(PostgreSQL)에서 일하는 `ctx.http.call`에만 적용한다. 같은 integration을 부르는 다른 호출(메일, 운영자 조회, 동기 경로)은 이전처럼 provider의 429·503을 정상 응답으로 받는다. 확장이 오류를 잡아 **같은 시도 안에서** 같은 key로 다시 호출하면 journal 행이 다시 열려 바로 재전송되고, 이때 `Retry-After`는 쓰이지 않는다(호출 예산과 시도 기한이 그 재호출을 제한한다). 대기를 지키려면 오류를 잡지 말고 그대로 끝내거나 `retryLater`를 던진다.
- 시도를 다 쓰면 run은 `FAILED`이고 `error`는 `WIRE.INTEGRATION_RETRY_STATUS`다. 운영자가 `aip service jobs retry`로 다시 올리면 같은 key로 다시 보낸다([운영](OPERATIONS.md#실패-job-조회와-재처리)).
- PostgreSQL만 지원한다. MySQL/MariaDB 배포에 `retry`가 있으면 시작 전에 `INTEGRATION_RETRY_UNSUPPORTED`로 거절한다(`aip service preflight`도 같은 코드로 보고한다). MySQL에서는 확장이 status를 읽고 `retryLater`를 던지는 기존 방식을 쓴다.
- 근거 테스트: `spikes/spike-v6-transport/tests/job_status_retry.rs`(실제 Node·Python worker와 로컬 가짜 provider: 429+`Retry-After` 뒤 200에서 요청 2건·같은 key·대기 준수, HTTP-date, 503 소진, HTML·빈 본문·큰 본문의 나열한 status, 여러 `Retry-After`·과거 날짜, full jitter, 중첩 자식 단계의 재시도와 소진, 나열하지 않은 status, `retry` 없음의 journal 동일성, 잡은 오류, 응답 유실은 `UNKNOWN`). 대기 계산은 `crates/aip-execution/tests/job_backoff_policy.rs`가 PostgreSQL로 확인한다.

### 알림과 결제 모듈

메일·SMS·푸시 알림과 결제(checkout, 콜백 확인, 환불, 대사)는 `product/modules/`의 Node·Python 모듈로 제공한다. 위 named HTTP integration, effect journal, 서명 웹훅 수신, `ctx.data.read/apply`만 쓰므로 DSL·wire·fingerprint는 바뀌지 않는다. 앱이 파일을 worker 디렉터리(`lib/`)에 복사하면 재귀 digest가 고정한다. 수신자와 주문은 호출자가 주소나 금액으로 넘기지 않고 행 id로 넘기며, job 주체의 `rows read` 정책이 소유권 검사다. 응답을 잃은 호출은 `WIRE.EFFECT_UNKNOWN`으로 끝나고 운영자가 `jobs effects settle`로 해소한다. 사용법과 증명 범위는 [modules/README.md](modules/README.md)에 있다. 실제 SMS·푸시·결제 제공자로 증명한 것은 없다.

### OAuth client credentials

endpoint가 OAuth 2.0 access token을 요구하면 `oauth2`를 설정한다. Spring OAuth2 Client의 `client_credentials` 등록, authlib `OAuth2Session`에 해당한다. 서버가 token을 받아 캐시하고 `Authorization: Bearer` header로 붙인다. 확장은 token을 보지 못한다.

```json
{"name":"crm","url":"https://api.crm.example/v1/tickets","method":"POST","timeout_ms":5000,
 "max_request_bytes":65536,"max_response_bytes":65536,
 "oauth2":{"token_url":"https://auth.crm.example/oauth/token","client_id_env":"CRM_CLIENT_ID",
           "client_secret_env":"CRM_CLIENT_SECRET","scope":"tickets.write","auth_method":"client_secret_basic"}}
```

- client id와 secret은 지정한 환경 변수에서만 읽는다. `auth_method`는 `client_secret_basic`(기본, HTTP Basic)이나 `client_secret_post`(form 필드)다.
- token endpoint도 API endpoint와 같은 규칙을 거친다. 시작할 때 DNS를 고정하고(주기적 재조회와 검증은 위와 같다), HTTPS여야 하며, 사설 주소는 `allow_private_networks`가 있을 때만 허용한다. redirect와 proxy는 따르지 않는다.
- token 응답은 Bearer token 문법을 검사한다. `token_type`이 있으면 대소문자 무관 Bearer여야 하고, `expires_in`이 있으면 양의 정수 초여야 한다. 생략 시 기존 기본값(5분)을 유지하며 최대 24시간으로 제한한다. 만료 전 최대 30초(짧은 수명은 절반)에 갱신한다. 수명은 토큰 요청 시작 시점부터 보수적으로 계산하여 늦게 도착한 토큰이 사용 가능 시간을 늘리지 못하게 한다. 잘못된 token 응답은 API 전송 전 `WIRE.INTEGRATION_AUTH_FAILED`로 거부한다. API의 401 응답 헤더를 받으면 본문 읽기 전 해당 발급 세대의 token만 캐시에서 버린다. 동일 token 문자열을 다시 발급받았더라도 이전 요청의 지연된 401이 새 발급 세대를 제거하지 않는다. 정상적으로 해석된 401 응답 자체는 확장에 그대로 돌려준다. client_secret_basic은 OAuth form encoding 후 HTTP Basic으로 전송한다.
- token을 받지 못하면 API 요청을 보내지 않고 `WIRE.INTEGRATION_AUTH_FAILED`를 던진다. `WIRE.CIRCUIT_OPEN`처럼 확정 미전송이므로 동일 digest를 보존하는 재시도 가능 실패로 기록하고 같은 key 및 입력으로 다시 보낼 수 있다.
- `oauth2`를 쓰는 endpoint는 `secret_header_env`로 `authorization` header를 설정할 수 없다. token endpoint·client id·secret digest·scope는 implementation fingerprint에 들어간다. 어느 계정으로 호출하는지가 바뀌기 때문이다.
- 사용자별 token(authorization code)은 아래 "사용자 OAuth"를 쓴다. `oauth2`는 서버 전체가 한 계정으로 호출하는 client credentials 전용이다.

### 사용자 OAuth (authorization code + PKCE)

Gmail, Google Drive, GitHub처럼 사용자 본인의 계정으로 외부 API를 호출해야 하면 `user_oauth`를 설정한다. Spring Security OAuth2 Client의 `authorization_code` 등록과 `OAuth2AuthorizedClientService`, authlib `OAuth2Session`의 `fetch_token`·`refresh_token`에 해당하는 일을 제품이 맡는다. 앱이 token을 업무 데이터로 저장하거나 확장에 token을 넘기지 않는다. 지원하는 저장소는 PostgreSQL과 MySQL이다. PostgreSQL의 계정 연결·상태 확인·해제는 `user_oauth`를 설정하면 별도의 job 선언이나 `workers` 없이 사용한다. 외부 API를 호출하는 job은 기존 실행 요건을 그대로 따른다. MySQL은 job 서비스(`workers`)가 켜져 있어야 `/oauth/*` 경로가 열린다.

```json
{"user_oauth":{"encryption_key_env":"AIP_USER_OAUTH_KEY",
  "providers":[{"name":"google","authorize_url":"https://accounts.google.com/o/oauth2/v2/auth",
    "token_url":"https://oauth2.googleapis.com/token","revoke_url":"https://oauth2.googleapis.com/revoke",
    "client_id_env":"GOOGLE_CLIENT_ID","client_secret_env":"GOOGLE_CLIENT_SECRET",
    "scopes":["https://www.googleapis.com/auth/drive.readonly"],
    "redirect_uri":"https://app.example/oauth/callback"}]},
 "workers":{"integrations":[{"name":"drive","url":"https://www.googleapis.com/drive/v3/about","method":"POST",
    "timeout_ms":5000,"max_request_bytes":4096,"max_response_bytes":65536,"user_oauth":"google"}]}}
```

흐름은 로그인한 사용자(principal 세션 + 계약 fingerprint)가 부르는 네 경로다. SDK는 TypeScript `client.oauth.begin/complete/status/unlink`, Python `client.oauth.begin/complete/status/unlink`다.

1. `oauth.begin(provider)`는 `{authorizeUrl, expiresInSeconds}`를 준다. 앱은 사용자의 브라우저를 `authorizeUrl`로 보낸다. 서버가 32바이트 난수 `state`와 PKCE S256 verifier를 만들고, state의 SHA-256과 암호화한 verifier만 저장한다. state는 이 principal과 provider에 묶이고 `flow_ttl_seconds`(기본 600, 30~3600) 동안만 유효하며 한 번만 쓸 수 있다. 한 principal은 동시에 최대 10개까지 진행할 수 있고 넘으면 `WIRE.QUOTA_EXCEEDED`다.
2. provider가 `redirect_uri`로 돌려보낸 페이지는 받은 `state`와 `code`로 같은 로그인 세션에서 `oauth.complete(state, code)`를 부른다. state가 없거나 이미 쓰였거나 만료됐거나 다른 principal의 것이거나 모양이 틀리면 토큰 교환 전에 `WIRE.OAUTH_STATE_INVALID`로 거부하고 provider에 요청하지 않는다(이유는 구분해서 알려주지 않는다). 다른 principal이 시도해도 원래 principal의 state는 소모되지 않는다. provider가 code를 거절하면 `WIRE.OAUTH_EXCHANGE_FAILED`, provider가 응답하지 않거나 5xx/429/잘못된 응답이면 `WIRE.OAUTH_PROVIDER_UNAVAILABLE`이며 둘 다 아무 link도 만들지 않는다.
3. 이후 이 principal의 job이 `user_oauth`를 지정한 integration을 `ctx.http.call`로 부르면 서버가 그 사용자의 access token을 `Authorization: Bearer`로 붙인다. 호출자 principal이 없거나(서비스 주체) link가 없으면 보내지 않고 `WIRE.USER_AUTHORIZATION_REQUIRED`를 던진다. 서버 credential로 대신 호출하지 않는다. 확정 미전송이므로 같은 key로 다시 보낼 수 있다.
4. `oauth.status(provider)`는 `{provider, scopes, expiresAt, needsReauthorization}` 또는 null이다(token은 없다). `oauth.unlink(provider)`는 로컬 token을 먼저 지우고 `revoke_url`이 있으면 RFC 7009로 refresh token을 폐기한다. `{unlinked, revoked}`에서 revoked는 provider가 확인했으면 true, 폐기에 실패했으면 false, 폐기 endpoint가 없으면 null이다. 로컬 삭제는 revoke 결과와 무관하게 끝난다.

보장과 한계:

- provider, client secret, 정확한 redirect URI, endpoint는 모두 서버 설정이다. 요청으로 바꿀 수 없고(추가 필드는 `WIRE.BAD_REQUEST`), `x-aip-on-behalf-of` 위임은 `WIRE.FORBIDDEN`으로 거부한다. authorize URL과 redirect URI는 https여야 한다(`allow_loopback`일 때만 loopback http). token·revoke endpoint는 integration과 같은 목적지 규칙(HTTPS, 시작 시 DNS 고정, 사설 주소 금지, redirect 불가)을 거친다. token·revoke·JWKS endpoint의 DNS는 `dns_refresh_seconds`(기본 300, 0이면 끔, 최대 86400)마다 다시 조회한다. 새 답은 시작 때와 같은 규칙으로 검사하고, 거부되거나 조회가 실패하면 마지막으로 검사를 통과한 주소를 계속 쓴다(integration의 `dns_refresh_seconds`와 같은 방식).
- token은 AES-256-GCM 프레임으로 저장한다. associated data가 배포 schema, principal, provider를 묶어서 행을 다른 principal로 복사해도 열리지 않는다. 키는 `encryption_key_env`(base64 32바이트)이고 `key_id`·`key_version`은 프레임 헤더에 들어간다. 키를 돌릴 때는 새 키를 `encryption_key_env`(`key_version`을 올린다)에 두고 옛 키를 `previous_keys`(`encryption_key_env`, `key_id`, `key_version`, 최대 8개)로 옮긴다. 옛 키는 열기만 하고 새로 봉인하지 않는다. 프레임 헤더가 어느 키로 봉인됐는지 알려주므로 재시작 즉시 사용자 재연동 없이 기존 link가 계속 동작하고, `aip service oauth rekey`가 모든 행을 새 키로 다시 봉인한다. 이 도구는 행 값이 바뀌지 않았을 때만 쓰는 compare-and-set이라 서버가 도는 중에 실행해도 안전하다. 열 수 없는 행(설정에 없는 키)은 건드리지 않고 `unreadable`로 세며 종료 코드가 0이 아니다. `rekey`가 `unreadable 0, raced 0`을 보고하고 `list`에 옛 키가 안 보이면 `previous_keys`에서 지운다.
- access token이 60초 안에 만료되면 호출 전에 refresh한다. 같은 link의 refresh는 DB 행 잠금 아래에서 한 번만 일어난다(서버 인스턴스가 여러 개여도 동시 호출 8개가 provider 요청 1개). 잠금을 얻은 뒤 행을 다시 읽어 다른 인스턴스가 이미 갱신했으면 provider를 부르지 않는다. provider가 새 refresh token을 주면(rotation) 바꿔 저장하고 안 주면 기존 것을 유지한다.
- refresh가 거절되면(`invalid_grant` 등) token을 지우고 link를 `needsReauthorization`로 표시한다. 이후 호출은 provider에 묻지 않고 `WIRE.USER_AUTHORIZATION_REQUIRED`이며, 사용자가 다시 `begin`/`complete`하면 풀린다. provider 장애는 저장된 값을 바꾸지 않고 `WIRE.INTEGRATION_AUTH_FAILED`(확정 미전송, 재시도 가능)다.
- 응답, 오류, 로그, `Debug` 출력에는 token, code, state, verifier, client secret, provider 응답 본문이 나오지 않는다.
- `user_oauth`는 고정 endpoint에만 쓴다. `oauth2`, stream, `authorization` secret header와 함께 쓸 수 없고(시작 시 거부), 지정한 provider가 `user_oauth.providers`에 없으면 서버가 시작하지 않는다. integration fingerprint에 들어간다.
- OpenID Connect: provider에 `id_token`(`issuer`, `jwks_url`, `algorithms` 기본 `["RS256"]`·`ES256` 허용, `leeway_seconds` 기본 60, `max_age_seconds` 기본 600)을 주면 `scopes`에 `openid`가 있어야 하고, `begin`이 `nonce`를 authorize URL에 넣는다. nonce는 일회용 `state`에서 `base64url(sha256("aip-user-oauth-nonce\0" + state))`로 만들므로 저장 스키마가 늘지 않는다. `complete`는 token 응답의 `id_token`을 JWKS 서명(`kid` 필수, RS256/ES256만, HMAC·none·`jku`/`jwk`/`x5u`/`x5c`/`crit`/`zip` 헤더 거부), `iss`, `aud`(여러 개면 `azp`가 client), `exp`/`nbf`/`iat`(leeway와 max_age), `nonce`(상수 시간 비교), `at_hash`로 검증하고 `sub`를 link 정보로 쓴다. 하나라도 틀리거나 `id_token`이 없으면 아무것도 저장하지 않고 방금 받은 token을 provider에서 폐기하며(best effort) `WIRE.OAUTH_EXCHANGE_FAILED`다. JWKS는 고정 주소 클라이언트로 받고(64 KiB 상한, 1시간 캐시, 모르는 `kid`가 와도 최소 간격 안에서는 다시 받지 않아 위조 `kid`로 요청을 만들 수 없다), 키 회전은 재시작 없이 따라간다.
- 운영 도구 `aip service oauth --config service.json`(PostgreSQL과 MySQL 모두): `list [--provider P] [--owner DIGEST | --subject S --actor A [--issuer I]] [--limit N] [--after-owner O --after-provider P]`는 owner digest, provider, scopes, 만료, `needsReauthorization`, refresh token 유무, 봉인 키(`key_id:version`), 읽을 수 있는지만 보여주고 token·프레임은 출력하지 않는다. `unlink --provider P (--owner DIGEST | --subject S --actor A) [--no-revoke]`는 한 사용자의 link를 지우고 기본으로 provider에 폐기를 요청한다. `rekey [--dry-run]`은 위 키 회전 도구다.
- 증명 범위: loopback provider fixture(단일 사용 code, S256, 정확한 redirect, Basic 인증, rotation, 장애 주입, 서명한 ID token과 nonce 위조 20여 가지), 실제 Keycloak 26.0 컨테이너(로그인 페이지, S256 강제, nonce가 든 RS256 ID token 검증, rotation하는 refresh token, 폐기), MySQL 8.4에서 실제 `aip service serve`와 Node·Python worker로 두 사용자가 연동해 job이 각자의 token으로 호출하는 흐름과 `oauth list/rekey/unlink`다. Google·GitHub 같은 실제 SaaS provider, device code 흐름, 사용자 동의 화면 UX는 증명하지 않았고 제공하지 않는다.

## 스트리밍 operation, outbound stream, model 호출

### 스트리밍 operation (`operation stream`)

```aip
operation stream answer {
  input { prompt: Text(1..2000); key: Text(1..50) }
  chunk { type: Text(1..10); text: Text(0..2000) }
  output { chars: Int(0..1000000) }
  allow actor != null
  access model.assistant      // 또는 http.<name>; effect managed가 필요하다
  effect managed
  deadline 20s
  maxChunks 1000              // 기본 1024, 상한 100000
  maxBytes 1000000            // 기본 1MiB, 상한 16MiB
  implementation "streams.answer"
}
```

- 호출은 `POST /operation/stream`이다. 계약·세션·입력·정책·용량 거절은 첫 바이트 전에 일반 JSON으로 답한다. 시작 후에는 `event: chunk`(`{"seq","chunk"}`)가 0개 이상, 그 뒤에 `event: done`(`{"ok":true,"output","chunks","bytes","contractFingerprint"}`) 또는 `event: error`(`{"ok":false,"code","msg"}`) 하나로 끝난다. 유휴 연결은 `: keepalive` 주석으로 유지한다.
- 확장은 `ctx.stream.emit(chunk)`로 chunk를 보낸다. emit은 호출자의 연결이 frame을 받아 flush한 뒤에야 돌아오므로 느린 호출자는 확장을 멈춰 세운다(backpressure). chunk는 선언한 타입으로 검증하고 어긋나면 `WIRE.STREAM_CHUNK_INVALID`, 개수와 바이트 상한을 넘으면 `WIRE.STREAM_LIMIT`, 호출자가 끊었거나 느려서 write timeout(5초)에 걸리면 worker를 중단하고 `WIRE.STREAM_CANCELLED`다. deadline은 `WIRE.DEADLINE_EXCEEDED`다.
- 권한은 시작할 때 `allow`로 검사하고, 실행 중에는 `recheck_interval`(기본 1초)마다 그리고 종료 frame 직전에 주체와 정책을 다시 평가한다. 철회된 주체나 거짓이 된 정책은 `error` frame으로 끝나며, 접근을 잃은 호출자에게 `done`을 보내지 않는다.
- 동시 stream은 principal별 worker 슬롯을 쓴다. 한 연결이 끝나면 worker를 정지하고 슬롯을 돌려준다.

### outbound stream (`ctx.http.stream`)

`access http.<name>`을 가진 `effect managed` stream의 확장은 서버가 설정한 streaming integration의 응답을 frame 단위로 읽는다.

```js
const frames = ctx.http.stream("provider", { prompt }, input.key);   // key는 필수, 호출자가 정한 안정적인 값
for await (const frame of frames) await ctx.stream.emit({ text: frame.t });
frames.summary                                                         // {status, frames, bytes}
```

서버 설정은 기존 integration에 `stream`을 더한다(`workers.integrations[]`).

```json
{"name":"provider","url":"https://api.example/v1/stream","method":"POST","timeout_ms":5000,"max_request_bytes":65536,
 "max_response_bytes":8388608,"secret_header_env":{"name":"x-api-key","env":"PROVIDER_KEY"},
 "stream":{"format":"sse","max_frame_bytes":65536,"max_frames":10000,"timeout_ms":120000}}
```

- `format`은 `sse`(`data:` event, `[DONE]` 종료) 또는 `ndjson`이다. `timeout_ms`는 연결과 응답 헤더, `stream.timeout_ms`(최대 600초)는 응답 전체, `max_response_bytes`는 모든 frame 합계(stream은 최대 64MiB)다. 목적지 allowlist, DNS 고정, secret header, OAuth, circuit breaker는 고정 endpoint와 같은 코드 경로를 쓰고 설정 값은 integration fingerprint에 들어간다.
- 읽기는 pull 방식이다. 확장이 다음 frame을 요청할 때만 소켓을 읽으므로 호출자가 느리면 TCP 흐름 제어가 provider를 늦추고 서버에 버퍼가 쌓이지 않는다. 호출자 취소, 철회, deadline은 provider 요청을 닫는다.
- 모든 outbound stream은 provider를 호출하기 전에 `aip_stream_effects`(infrastructure schema)에 `PENDING`을 커밋한다. 응답이 끝까지 정상이면 `SUCCEEDED`, 요청이 나가지 않았음이 확실하면(`FAILED`: not_sent, circuit_open, token_unavailable, bad_request) 같은 key로 다시 쓸 수 있다. 응답이 끊기거나 취소되거나 회수되면 `UNKNOWN`이고, `SUCCEEDED`/`UNKNOWN`/crash로 남은 `PENDING` key는 다시 보내지 않는다(`WIRE.STREAM_EFFECT_SETTLED`, `WIRE.EFFECT_UNKNOWN`). 같은 key를 다른 요청에 쓰면 `WIRE.IDEMPOTENCY_MISMATCH`다. journal key는 `(actor, operation, endpoint, key)`로 범위를 정하고 원본 key는 저장하지 않는다. 한 stream이 동시에 열 수 있는 outbound stream은 4개다.
- 기동 시 `access http.<name>`은 stream endpoint여야 하고(고정 endpoint와 섞이면 거부), stream operation의 outbound access는 `effect managed`여야 한다. journal 설치에는 deployment fence가 필요하다.
- durable job의 `ctx.http.call`은 그대로 버퍼 방식이다. 진행 상황을 전달해야 하는 job은 기존 `ctx.events.publish`와 `client.events.watch`(재개 가능한 cursor, 구독자별 권한 재검사)를 쓴다. job 안의 `ctx.http.stream`은 지원하지 않는다.

### model 호출 (`ctx.model.stream`)

`access model.<name>`을 가진 `effect managed` stream은 provider 중립 typed model 호출을 쓴다. 서버 설정(`workers.models[]`):

```json
{"name":"assistant","integration":"llm","provider_model":"gpt-x","max_input_bytes":65536,"max_output_tokens":1024,
 "allow_system_messages":false,"budget":{"tokens":200000,"window_seconds":86400}}
```

```js
const reply = ctx.model.stream("assistant", { messages: [{ role: "user", content: prompt }], maxTokens: 512 }, input.key);
for await (const part of reply) await ctx.stream.emit(part);   // part = {type:"text", text}
reply.summary  // {status, frames, bytes, finishReason, usage:{inputTokens, outputTokens, chargedTokens, reported}}
```

- credential scope: `integration`은 `stream.format`이 `sse`인 streaming integration이고 model 하나 전용이다. 그 integration의 URL과 secret은 서버 설정과 환경 변수에만 있고 확장·호출자에게 가지 않으며, `http.<integration>`으로는 접근할 수 없다(기동 시 거부).
- data scope: 확장은 `messages`(`user`/`assistant`, `allow_system_messages`일 때 `system`, 텍스트만, 최대 64개), `maxTokens`(≤ `max_output_tokens`), `temperature`(0~2)만 줄 수 있다. 다른 키(도구, provider 파라미터, 모델 이름 변경)는 `WIRE.BAD_VALUE`, system 메시지는 `WIRE.ACCESS_DENIED`, 입력 바이트가 `max_input_bytes`를 넘으면 `WIRE.STREAM_LIMIT`이며 어느 경우도 provider와 예산에 닿지 않는다. 호출자 토큰과 key는 provider로 가지 않는다(provider 멱등 key는 서버가 만든다).
- 프로토콜은 chat-completions 호환 SSE(`choices[0].delta.content`, `finish_reason`, `include_usage`의 마지막 `usage`)다. provider가 stream 안에 `error`를 보내거나 형식이 어긋나면 호출은 `UNKNOWN`(`WIRE.EFFECT_UNKNOWN`)이다.
- 사용량: provider 호출 전에 최악의 비용(입력 바이트 + 출력 한도)을 actor·model·고정 window 단위로 원자적으로 예약한다(`aip_model_usage`). 예산을 넘으면 `WIRE.COST_EXCEEDED`이고 provider를 부르지 않으며 journal 행은 `FAILED`(budget)라 같은 key를 다시 쓸 수 있다. 정상 종료하면 예약을 provider가 보고한 사용량으로 바꿔 차액을 돌려준다. 사용량 보고가 없거나, 취소·철회·끊김·crash면 예약 전액을 청구된 것으로 남긴다(fail closed). 예산 설정이 없으면 하루 단위로 기록만 하고 제한하지 않는다. 사용량은 actor 단위이며 principal(토큰)별이 아니다.
- 실제 provider 증명은 아직 없다. 이 경로는 local synthetic chat-completions provider로만 검증했다.

### 한계

stream과 `/operation`은 PostgreSQL 전용이다(MySQL은 `WIRE.ADAPTER_UNSUPPORTED`). WebSocket wire는 만들지 않았다(SSE만). stream 호출은 재개하지 않는다. 끊긴 호출은 새 호출이고 outbound journal key가 중복 provider 호출을 막는다.

## 스케줄과 웹훅 수신

요청한 사용자가 없는 작업(정기 정산, 외부 서비스 webhook 처리)은 서비스 설정의 `schedules`, `webhooks`로 선언한다. 둘 다 별도 controller 없이 durable job을 수락하며, 운영자가 `aip service principal bind`로 등록한 **서비스 주체**로 실행한다. job은 사용자가 수락한 job과 같은 배포 fence, 주체 활성 검사, operation `allow`, capability 선언, 비용 상한을 거친다. 서비스 주체를 `revoke`하거나 비활성화하면 다음 trigger부터 수락하지 않는다.

```json
{
  "schedules": [
    {"name":"nightly-sweep","operation":"sweep","cron":"0 3 * * *","timezone":"Asia/Seoul","input":{},"principal":"svc-scheduler","misfire_grace_ms":60000}
  ],
  "webhooks": [
    {"name":"stripe","path":"/hooks/stripe","operation":"receive","principal":"svc-webhooks","secret_env":"STRIPE_WEBHOOK_SECRET",
     "signature":{"kind":"stripe","tolerance_seconds":300},"max_body_bytes":262144},
    {"name":"github","path":"/hooks/github","operation":"receive","principal":"svc-webhooks","secret_env":"GITHUB_WEBHOOK_SECRET",
     "signature":{"kind":"hmac-sha256","header":"x-hub-signature-256","prefix":"sha256="}}
  ]
}
```

`principal`은 설정한 `auth.issuer` 아래의 subject다. 서비스 주체가 수락한 job은 owner당 active 100개 상한을 그대로 받지만, 보존 job 10,000개 상한은 적용하지 않는다. trigger는 시간이 지나면 끝없이 쌓이므로 보존 상한이 있으면 한 달 뒤 모든 trigger가 멈추기 때문이다. 서버 시작 시 operation 존재, 입력 계약, cron·시간대, 경로 충돌, secret을 검사하고 문제가 있으면 `TRIGGER_CONFIG`로 시작을 거부한다. trigger는 durable job·worker·인증이 설정된 서버에서만 켤 수 있다.

**스케줄**

- cron은 5필드(`분 시 일 월 요일`)와 `@hourly`·`@daily`·`@weekly`·`@monthly`·`@yearly`를 지원한다. 목록·범위·step·영문 월/요일 이름을 쓸 수 있고, 일과 요일을 모두 제한하면 둘 중 하나만 맞아도 실행한다(Vixie cron 규칙). 시간대는 IANA 이름이다. DST로 건너뛴 지역 시각은 실행하지 않는다. 두 번 나타나는 시간대에서 시(hour)를 지정한 스케줄은 첫 번째만, 시가 `*`인 스케줄은 두 번 모두 실행해 주기를 유지한다.
- 각 instance는 5초마다 가장 최근 slot 하나를 확인한다. slot마다 `schedule:<name>:<unix초>` job key를 쓰므로 여러 instance와 재시작이 있어도 한 slot은 job 하나로 수렴한다. 다운타임 동안 놓친 slot 중 `misfire_grace_ms`(기본 60초, 10초 이상 24시간 이하) 안의 가장 최근 것만 실행하고 이전 slot을 몰아서 실행하지 않는다(APScheduler의 coalesce와 같은 선택). DST로 현지 날짜가 전날로 되돌아가더라도 이미 발생한 slot은 UTC 시각으로 비교하며, 미래 UTC slot을 미리 실행하지 않는다.
- job 입력은 설정의 고정 `input`이며 job 입력 계약으로 검사한다.

**웹훅 수신**

- 서버 route는 설정한 `path`의 POST만 받는다. job 입력 계약은 정확히 `{ body: Text }`여야 하며 원문 UTF-8 본문이 그대로 전달된다. 파싱과 업무 분기는 확장에서 한다.
- 서명은 받은 바이트 그대로 검증한다. `hmac-sha256`(GitHub·Shopify 계열, hex 또는 `base64:true`), `stripe`(`t=`/`v1=`, 회전 중 여러 v1 허용), `standard-webhooks`(`webhook-id`·`webhook-timestamp`·`webhook-signature`, `whsec_` secret)를 지원한다. 비교는 constant-time이고, 시간 기반 방식은 허용 오차를 넘는 timestamp를 거부한다. 같은 서명 header가 중복되면 거부한다. 서명 header는 최대 8192바이트, Stripe·Standard Webhooks의 서명 후보는 최대 32개로 제한한다. Standard Webhooks ID는 1~256바이트이며 제어 문자를 허용하지 않는다.
- job key는 서명된 값에서만 만든다. Standard Webhooks는 `webhook-id`, `stripe`와 `hmac-sha256`은 본문 SHA-256이다. 서명 범위 밖의 delivery header로 key를 만들면 가로챈 요청의 header만 바꿔 job을 복제할 수 있기 때문이다. provider 재전송은 같은 job을 돌려주고, 같은 `webhook-id`에 다른 본문은 `409`로 거부한다.
- `hmac-sha256`에는 timestamp가 없어 재전송 시간 창이 없다. 같은 본문의 재전송은 job metadata가 남아 있는 동안(결과 만료 후 30일) 같은 job으로 수렴하지만 그 뒤에는 새 job이 된다. 재전송 방어가 중요하면 timestamp를 서명하는 `stripe`·`standard-webhooks` 방식을 쓰거나 handler에서 업무 키로 중복을 막는다.
- 응답은 provider 재시도 관례를 따른다. 수락 `202`(`{"ok":true,"id":...}`), 서명 실패 `401`, 형식·입력 오류 `400`, 본문 상한 초과 `413`, quota 초과 `429`, DB·주체·배포 문제는 `503`과 `Retry-After`다.
- 이 route는 세션 rate limit 대상이 아니다. 서명 검증은 DB 접근 전에 끝나지만 provider IP 제한과 본문·연결 상한은 TLS proxy에서 함께 설정한다. 서명 secret은 환경 변수로만 읽고 출력하지 않는다.

**웹훅 발신 (구독자 URL로 전달)**

`workers.outbound_webhooks`에 `{"name":"subscribers","signing_secret_env":"...","timeout_ms":5000,"max_request_bytes":65536}`을 두고 job에 `access http.subscribers`를 선언하면 `ctx.webhooks.deliver(name, url, payload, key)`로 업무 데이터에 저장된 구독자 URL에 보낸다. 요청은 Standard Webhooks 형식(`webhook-id`·`webhook-timestamp`·`webhook-signature: v1,<base64>`)으로 서명하고, 송수신 모두 ID는 1~256바이트의 printable ASCII이며 양끝 공백을 허용하지 않는다(HTTP 헤더 정규화로 서명과 실제 ID가 달라지는 것을 방지). `webhook-id`는 run과 effect key에서 만들어 재시도에도 같다. URL은 매번 DNS를 해석해 공개 주소만 허용하며 사설 주소는 설정으로도 열 수 없다(`allow_loopback`은 개발용). DNS 전에 URL의 scheme·userinfo·fragment 및 payload 크기를 검사한다. DNS 결과가 32개를 초과하면 일부만 선택하지 않고 거부한다. HTTP 전송 오류 상세에는 원본 URL, secret query 또는 caller query를 포함하지 않는다. 로컬 HTTP client/request 준비 단계 실패는 확정 미전송으로 분류하고, 전송 이후 응답 유실과 구분한다. 등록 endpoint도 같은 request 준비/전송 분류를 사용한다. 2xx 상태 헤더는 응답 본문을 기다리지 않고 journal에 기록하며 같은 key는 재전송하지 않는다. 거부(`WIRE.DESTINATION_REJECTED`)·비2xx·확정 미전송(`WIRE.DELIVERY_FAILED`)은 동일 요청 digest를 보존한 재시도 가능 실패로 기록하고 오류를 돌려주므로 확장이 잡거나 `ctx.retryLater()`로 같은 key 및 입력을 다시 보낼 수 있다. 응답을 받지 못한 전송은 `WIRE.EFFECT_UNKNOWN`이며 자동 재시도로 무조건 반복하지 않는다. 이전 전송 결과가 불확실한 intent는 후속 실패만으로 확정하지 않으며 `WIRE.EFFECT_UNKNOWN`을 유지한다. 수신자는 `webhook-id`로 중복을 걸러야 한다. 구독 관리 resource와 자동 비활성화 정책은 앱 선언으로 두고, 아래 정책 예제를 따른다.

### 웹훅 secret 회전, 상호 운용 검증, 지표

**수신 회전.** `webhooks[].previous_secret_envs`(최대 2개)에 이전 secret의 환경 변수 이름을 두면 현재 secret을 먼저, 이전 secret을 뒤에 시도한다. provider가 새 secret으로 전환하는 동안의 재전송과 아직 옛 secret으로 서명하는 전송이 모두 통과한다. job key는 secret이 아니라 본문 SHA-256 또는 `webhook-id`에서 만들므로 같은 delivery가 두 secret으로 도착해도 같은 job으로 수렴한다. 이전 secret의 환경 변수가 없거나 형식이 틀리면 시작을 거부한다. 오타로 옛 secret이 조용히 빠져 회전 중 전송이 거부되는 일을 막기 위해서다. 이전 secret은 16바이트 이상이어야 하고 현재 secret 및 서로와 달라야 한다. 폐기는 설정에서 항목을 지우는 것이며 만료 시각 같은 암묵 규칙은 없다. 지우면 그 secret의 서명은 즉시 401이다.

**발신 회전.** `outbound_webhooks[].previous_signing_secret_envs`(최대 2개)를 두면 모든 전달이 새 secret의 `v1,<서명>` 뒤에 이전 secret마다 `v1,<서명>`을 공백으로 이어 붙인 `webhook-signature`를 보낸다(Standard Webhooks 규격의 다중 서명). 새 secret만 아는 구독자와 옛 secret만 아는 구독자가 같은 전달을 검증한다. 이전 secret이 설정에 있는 동안 sender 설정 지문에 포함되므로 job fence가 회전 시작과 종료에 한 번씩 갱신된다. 이전 secret이 없으면 지문은 기존과 같다. 모든 구독자의 전환을 확인한 뒤 항목을 지운다. 지운 뒤에도 옛 secret만 쥔 구독자는 검증에 실패하고 `failed` 지표로 드러난다.

**상호 운용.** GitHub 문서의 공개 시험 벡터(`It's a Secret to Everybody` / `Hello, World!`)와 Standard Webhooks 규격의 참조 데이터가 단위 시험에서 수신 검증기와 발신 서명기 양쪽을 통과한다. 통합 시험 `webhook_rotation`은 Node `crypto`와 Python `hmac`이 만든 서명을 실제 HTTP 경로로 받는다(공유 코드 없음).

**지표.** `/metrics`에 두 계열이 추가된다. `aip_webhook_inbound_total{webhook,outcome}`의 outcome은 `accepted`(처음 도착한 delivery), `redelivered`(같은 delivery key로 이미 job이 있어 같은 job으로 수렴한 반복), `bad_signature`, `stale`, `conflict`, `too_large`, `bad_request`, `quota`, `unavailable`이고, 인증에 쓰인 secret을 `secret_current`·`secret_previous`로 센다. `secret_previous`가 0으로 가라앉으면 회전을 마쳐도 된다는 신호다. `redelivered`는 PostgreSQL과 MySQL 모두 job 저장소의 멱등 키 충돌로 판정하므로 인스턴스가 여러 개여도 정확하다. 응답이 유실되어 공급자가 다시 보낸 경우처럼 저장소에는 이미 job이 있는데 공급자는 수락 응답을 못 받은 경우도 `redelivered`로 센다. 같은 job으로 수렴하므로 job 지표에는 한 번만 나타난다. `aip_webhook_outbound_total{outcome}`은 `delivered`(2xx), `failed`(알려진 거부·비 2xx), `unknown`(응답 유실)이다. 목적지 URL, delivery id, 본문, secret은 label이나 값으로 나오지 않는다. 계열 수는 설정한 webhook 이름과 고정 outcome으로 제한된다.

**구독 해제와 전송의 경합.** 목록을 한 번 읽고 보내는 fan-out(`fanoutListed`)은 목록을 읽은 뒤 커밋된 비활성화를 보지 못해 해제 직후 한 번 더 보낼 수 있다. 보내기 직전에 그 행을 다시 읽는 방식(`fanoutChecked`)은 그 창을 재읽기와 전송 사이로 줄이고, 이미 나간 전송은 어느 쪽도 회수하지 못한다. 구독자는 `webhook-id`로 중복을 거른다. 두 방식과 해제된 구독자가 이후 이벤트를 받지 않는 것을 `webhook_lifecycle` 시험이 Node·Python worker로 고정한다. 플랫폼이 전송 시점 검사를 강제하지 않는 이유는 구독 정책이 앱 소유이기 때문이다(아래 절).

### 구독 관리와 연속 실패 자동 비활성화

구독자 URL은 업무 데이터이고 실패를 어떻게 셀지는 업무 판단이라 플랫폼이 비활성화를 대신하지 않는다. 대신 이미 있는 것(전이, `ctx.data`, `ctx.webhooks.deliver`의 오류 코드)만으로 같은 정책을 쓰는 방법을 정하고 시험으로 고정했다. 정의에 구독 행이 연속 실패 수를 세고, 확장이 전달 결과에 따라 전이를 부른다.

```
resource Subscription {
 fields { id: Id; member: Member; url: Text; active: Bool; failures: Int }
 rows read when member = actor
 transition failed    { allow member = actor; from active = true; to failures = failures + 1 }
 transition recovered { allow member = actor; from failures > 0;  to failures = 0 }
 transition disable   { allow member = actor; from active = true; to active = false }
 expose apply failed { target id; bulk maxRows 5 }  // recovered, disable도 같게
}
operation job fanout { input { event: Text } access read.Subscription, Subscription.failed, Subscription.recovered, Subscription.disable, http.subscribers  ... }
```

| 전달 결과 | 정책 | 이유 |
|---|---|---|
| 2xx | 연속 실패 수가 0보다 크면 `recovered`로 0으로 되돌린다 | 한 번의 성공이 연속 실패를 끊는다 |
| `WIRE.DELIVERY_FAILED`(비2xx·전송 실패) | `failed`로 센다. 연속 N번째면 `disable`한다 | 수신자 장애는 잠깐일 수 있어 몇 번은 기다린다 |
| `WIRE.DESTINATION_REJECTED`(공개 주소가 아니거나 URL이 틀림) | 한 번에 `disable`한다 | 기다려도 유효해지지 않는다 |
| 그 밖의 오류(`WIRE.EFFECT_UNKNOWN` 등) | 잡지 않고 던진다 | 결과를 모르는 전달을 실패로 세면 안 된다 |

`active`가 거짓인 구독은 다음 전달부터 건너뛴다. N은 확장의 상수이고 예제는 3이다(운영에서는 5~10처럼 수신자의 복구 시간을 보고 고른다). 다시 켜는 전이(`from active = false; to active = true`와 `failures = 0`)와 소유자에게 알리는 일(`disable` 직후 같은 확장에서 `ctx.messages.publish`나 `ctx.events.publish`)은 앱이 필요에 따라 더한다. 예제에는 없고 시험하지 않았다. 구독 행의 전이는 모두 job 주체의 정책으로 실행되고 감사 행에도 남는다. 근거 테스트는 `spikes/spike-v6-transport/tests/webhook_subscriptions.rs`(Node·Python)이고 예제 정의와 확장은 `spikes/spike-v6-transport/tests/fixtures/webhook-subscriptions*`에 있다.

**전이 commit 뒤 후속 job (outbox 릴레이)**

전이 선언의 `notify <수신자> "<topic>"` 효과는 전이와 같은 transaction에서 `aip_outbox` 행을 남긴다. 전이가 rollback되면 행도 없다. `outbox_handlers`는 이 행을 durable job으로 넘긴다. Spring의 `@TransactionalEventListener(AFTER_COMMIT)`, Django의 `transaction.on_commit`, Rails의 `after_commit` + ActiveJob에 해당하지만, commit 직후 process가 죽어도 행이 남아 있으므로 후속 작업을 잃지 않는다.

```aip
resource Order {
 fields { id: Id; member: Member; paid: Bool; shipped: Bool }
 transition pay { allow member = actor; from paid = false; to paid = true; notify member "order.paid" }
 transition ship { allow member = actor; from shipped = false; to shipped = true }
 expose apply pay { target id; bulk maxRows 5 }
 expose apply ship { target id; bulk maxRows 5 }
}
operation job fulfil {
  input { event: Text(1..4096) }
  output { shipped: Int }
  allow actor != null
  access Order.ship
  effect managed
  deadline 10s
  implementation "orders.fulfil"
}
```

```json
{"outbox_handlers":[{"topic":"order.paid","operation":"fulfil","principal":"svc-relay"}]}
```

```js
export async function fulfil(input, ctx) {
  const event = JSON.parse(input.event); // {id, topic, source, sourceId, recipientId, createdAt}
  const result = await ctx.data.apply("Order", "ship", [event.sourceId], `ship-${event.id}`);
  return { shipped: result.changed.length };
}
```

- 각 instance가 1초마다 topic별로 처리하지 않은 행을 id 순으로 최대 50개 읽고 `outbox:<행 id>:<생성 시각>` key로 job을 수락한다. 같은 transaction에서 dispatch 표시를 남기므로 표시만 있고 job이 없는 상태는 생기지 않는다. 여러 instance가 경쟁해도 행당 job은 하나다. 이 표시 테이블은 앱 migration 지문을 바꾸지 않도록 `aip_infra_<digest>` schema에 둔다.
- 전달은 at-least-once 수락, 실행은 job 계약(재시도·journal)을 따른다. 행 사이의 실행 순서는 보장하지 않는다. topic의 job 수락이 실패하면(주체 비활성 등) 그 tick에서 해당 topic의 나머지 행만 미루고 다른 topic은 계속 처리한다. 같은 행이 계속 실패하면 그 topic은 운영자가 원인을 고칠 때까지 진행하지 않는다(dead 표시는 아직 없고 전달 방식은 그대로다). 멈춘 topic은 두 가지로 보인다. 지표 `aip_outbox_route_failures_total{topic,code}`는 relay tick에서 그 topic이 행을 job으로 만들지 못할 때마다 늘고(topic은 설정한 이름, code는 서버 오류 코드만 label이 된다), `aip service jobs --config <file> outbox [--stalled-after-seconds 300]`는 설정한 topic마다 아직 dispatch 기록이 없는 행 수와 가장 오래된 행의 나이를 읽기 전용으로 보여 주고 나이가 기준 이상이면 `stalled: true`로 표시한다. 명령은 행을 옮기거나 지우지 않는다. MySQL 배포는 이 명령을 아직 지원하지 않고(`OUTBOX_UNSUPPORTED`) 지표만 쓴다. dispatch 기록은 행의 생성 시각까지 묶으므로 앱 schema를 다시 만들어 sequence가 처음부터 시작해도 옛 기록과 섞이지 않는다.
- 설정한 topic은 정의의 `notify` 효과가 실제로 내보내는 것이어야 하고, job 입력은 정확히 `{ event: Text }`여야 한다.
- 처리 대상 조회는 미처리 행 anti-join이다. relay가 넘긴 행과 dispatch 기록은 `retention.outbox_dispatched_days`(기본 30일) 뒤에 지운다. handler가 없는 topic의 행은 기본으로 보존하며 `retention.outbox_unhandled_days`를 정하면 그 기간 뒤에 지운다. handler가 있는 topic의 미전달 행은 지우지 않는다. 설정과 한계는 [서버 인프라](INFRASTRUCTURE.md#기록-보존-정리retention)를 따른다.

### 메시지 큐 소비 job

`message_handlers`는 관리 메시지 큐의 메시지 하나를 durable job 하나로 넘긴다. Spring `@KafkaListener`·`@RabbitListener`, NestJS `@MessagePattern`, Celery consumer에 해당한다. 별도 consumer 프로세스나 ack 코드를 쓰지 않는다.

```json
{"messaging":{"enabled":true},
 "message_handlers":[
   {"queue":"orders","operation":"handleOrder","principal":"svc-orders"},
   {"queue":"partner_events","operation":"handlePartner","principal":"svc-partner","owner":"principal-owner-key"}
 ]}
```

```js
export async function handleOrder(input, ctx) {
  const message = JSON.parse(input.message); // {id, queue, payload, deliveries}
  const result = await ctx.data.apply("Order", "pay", [message.payload.order], `pay-${message.id}`);
  return { paid: result.changed.length };
}
```

- 메시지는 owner 범위로 나뉜다. `owner`를 생략하면 서비스 주체 자신의 범위를 소비한다. 그 주체로 실행되는 job이 `ctx.messages.publish`로 보낸 메시지가 여기에 들어간다. Kafka·RabbitMQ inbound route([BROKERS](BROKERS.md))로 들어온 메시지는 route에 적은 owner key를 같이 적는다.
- 각 instance가 1초마다 handler별로 메시지를 최대 50개 lease하고 `message:<메시지 id>` key로 job을 수락한다. job 수락과 메시지 ack가 한 transaction이다. 수락 뒤 ack 전에 process가 죽으면 lease가 만료되어 다시 전달되지만 같은 key라 job은 하나다. 여러 instance가 경쟁해도 메시지당 job은 하나다. `message:` key는 사용자가 쓸 수 없다.
- 수락이 실패하면(서비스 주체 비활성, quota 초과 등) 메시지를 nack한다. 메시지 큐의 backoff를 거쳐 `max_deliveries`를 넘으면 DLQ(`DEAD`)로 옮기고 `last_error`에 이유를 남긴다. DLQ 조회와 redrive는 기존 메시지 API를 쓴다.
- 이전 구현에서 job만 수락하고 ack하지 못한 레거시 메시지는 PostgreSQL/MySQL 모두 현재 주체·operation·contract·deployment의 기존 job 입력을 확인한다. 메시지 id·queue·payload가 같고 이전 배달 횟수가 유효하며 현재 권한과 lease를 검증한 경우에만 ack한다. 배달 횟수 차이만으로 다시 job을 만들지 않으며 다른 payload 또는 이미 지워진 입력은 수락 증거가 아니다.
- tenancy(SEC-02)를 켠 배포에서는 `schedules`·`webhooks`·`outbox_handlers`·`message_handlers` 각 항목에 `"tenant":"<id>"`를 쓴다. 서비스 주체가 그 tenant의 활성 member일 때만 실행하고(아니면 메시지·행은 그대로 남고 다음 주기에 다시 확인한다), job은 그 tenant의 owner·fence 안에서 돈다. tenancy가 켜졌는데 `tenant`가 없거나 형식이 틀리면, 꺼져 있는데 `tenant`가 있으면 시작을 거절한다. 같은 topic·queue를 여러 tenant가 처리하려면 tenant마다 항목을 따로 둔다(outbox 항목의 고유 키는 topic과 tenant). 자세한 내용은 [OPERATIONS](OPERATIONS.md)의 자동 tenant 격리.
- 이벤트 재생 페이지는 보존 범위 내 커서가 연속인지 확인한다. PostgreSQL/MySQL에서 중간 커서 누락, 중복, head를 넘는 이벤트, head 이전의 비정상 빈 페이지를 성공으로 반환하지 않는다. 정상 보존 기간 만료는 기존 `CursorExpired` 경로를 유지한다.
- 메시지 처리 실패(확장 예외)는 메시지가 아니라 job의 재시도 정책을 따른다. 메시지는 job 수락 시점에 ack된다.
- 시작 시 `messaging.enabled`, 정의의 `messages.<queue>` 선언, job 입력이 정확히 `{ message: Text }`인지를 확인한다. 같은 queue·owner·주체 조합은 한 번만 쓸 수 있다.
- 메시지 사이의 실행 순서는 보장하지 않는다(E09).

## 워크플로: job 그래프, fan-out/fan-in, 신호 대기

operation job이 `workflow { ... }`를 선언하면 서버가 그래프를 소유한다. 각 step은 독립 durable job이거나 신호를 기다리는 wait다. Airflow DAG, Temporal workflow, Step Functions에 해당하지만 별도 엔진 없이 같은 job store 위에서 돈다. 선언 문법은 [definition-syntax](../spec/definition-syntax.md)의 `workflow`·`workflow step`을 따르고 `.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py` 다섯 형식이 같은 facts를 낸다.

```aip
operation job fetchPage {
  input { url: Text(1..100); tag: Text(1..20) }
  output { length: Int }
  allow actor != null
  effect none
  deadline 60s
  implementation "wf.fetchPage"
}
operation job mergePages {
  input { lengths: List(Int,16) }
  output { total: Int }
  allow actor != null
  effect none
  deadline 30s
  implementation "wf.merge"
}
operation job summarize {
  input { urls: List(Text,8); tag: Text(1..20); approver: Member.Id }
  output { total: Int; failed: Int; approved: Bool }
  allow actor != null
  effect none
  workflow {
    expire 1 days
    failure collect
    step fetch { each input.urls as url max 4; operation fetchPage; with { url: url; tag: input.tag } }
    step merge { after fetch; operation mergePages; with { lengths: fetch.length } }
    step approval {
      after merge
      wait approve timeout 1 days
      payload { approved: Bool }
      allow actor != null and actor.id = input.approver
    }
    result { total: merge.total; failed: fetch.failed; approved: approval.approved }
  }
}
```

- **그래프와 값 전달.** `after`로 의존을 적고 의존이 모두 끝난 step만 시작한다. step 입력은 `input.x`, 앞 step의 출력 `step.field`, `each` 변수, 상수에서 온다. `each`가 있는 step은 목록 크기만큼 job을 만들고(동시 실행 `max` 1~16) 뒤 step은 그 출력 필드를 성공한 항목의 목록(index 순서)으로 받는다. `step.failed`·`step.succeeded`는 Int다. 입력 목록의 상한은 선언한 List 크기이며 한 workflow는 step 32개, 인스턴스 256개를 넘을 수 없다.
- **자식 job의 정체.** 자식은 보통 job이다. key는 서버가 정한 `wf:<run id>:<step>:<index>`라 사용자가 쓸 수 없고(예약 접두사) 같은 인스턴스를 두 번 만들 수 없다. 부모와 같은 owner·actor·grant·contract·deployment로 수락되고 retry·deadline은 자식 operation 자신의 선언과 `job_policies`를 따른다. 효과는 자식 안에서 기존 effect journal로 한 번만 일어나므로 재시도·재시작·orchestrator 재실행이 외부 효과를 반복하지 않는다.
- **인가.** 자식은 부모 principal이 직접 그 operation을 enqueue한 것과 같은 검사를 거친다: 자식의 입력 계약, 자식의 `allow`, trigger 전용 operation 금지, 부모 grant의 활성 여부. workflow 부모의 `allow`가 자식의 `allow`를 대신하지 않는다. 거절되면 그 인스턴스가 해당 코드(`WIRE.ACCESS_DENIED` 등)로 실패하고 job은 만들어지지 않는다. principal이 회수되면 새로 시작하는 step이 없고 workflow가 `WIRE.UNAUTHENTICATED`로 끝난다.
- **실패 정책.** `failure failFast`는 첫 실패(취소·결과 불명 포함)가 나면 아직 시작하지 않은 step을 건너뛰고(SKIPPED) 실행 중인 자식을 취소한 뒤 workflow를 실패시킨다. run의 오류 코드는 실패한 instance의 코드다(중지 때문에 취소된 형제가 선언 순서에서 앞서도 실패한 쪽이 우선이며, 결과 불명이 있으면 `WIRE.EFFECT_UNKNOWN`이 먼저다). 실패한 instance가 없고 취소만 있을 때만 `WIRE.JOB_FAILED`다. `failure collect`는 실패한 항목을 빼고 계속하며 `step.failed`로 개수를 알려 준다. `step.failures`는 실패한 항목을 `"<항목 번호>:<코드>"` 문자열의 목록(`List(Text, 상한)`)으로 준다. 선언한 거절은 이름이 붙어 `"3:WIRE.RULE_REFUSED:NOT_READY"`, 그 밖의 실패는 자식이 기록한 코드(`"1:WIRE.EXTENSION_REJECTED"`), 코드가 없으면 `"2:WIRE.JOB_FAILED"`다. 이름은 저장된 형식(`WIRE.RULE_REFUSED 이름`)일 때만 붙는다. 밖에서 취소된 항목과 실행되지 않은 항목에는 그 뜻의 wire 코드가 없어 상태 단어로 적는다(`"4:CANCELLED"`, `"5:SKIPPED"`). 항목 번호 순서이고, 모두 step 행에 저장된 값에서 계산하므로 재시작 뒤에도 같다. 쓸 수 있는 곳은 `failure collect`인 workflow의 `each` step뿐이다(failFast workflow와 `each`가 없는 step은 `DEF.UNSUPPORTED`). 자식 operation에 `failures`라는 출력이 있으면 그 이름은 예전 뜻(성공한 항목의 그 출력 목록)을 유지한다. `step.failures`를 읽지 않는 정의의 facts와 지문은 그대로다. 단일 job step의 실패는 어느 정책에서도 그 step에 의존하는 step을 건너뛰게 한다. 자식이 `WIRE.EFFECT_UNKNOWN` 상태(미확정 효과가 남은 FAILED/CANCELLED)면 그 step은 UNKNOWN이고 의존 step은 시작하지 않으며 workflow는 `WIRE.EFFECT_UNKNOWN`으로 끝난다. 자식 출력은 64KiB까지 step 행으로 복사하고 더 크면 `WIRE.OUTPUT_TOO_LARGE`, 결과 보존이 끝났으면 `WIRE.RESULT_EXPIRED`다.
- **취소.** `/jobs/cancel`은 부모를 `CANCEL_REQUESTED`로 만들고 orchestrator를 깨운다. 실행 중 자식에 취소를 보내고 시작하지 않은 step은 시작하지 않으며, 자식이 모두 끝난 뒤에야 부모가 `CANCELLED`가 된다. 자식에 미확정 효과가 있으면 취소 확인 대신 실패로 기록한다.
- **만료.** `expire`(기본 1일, 최대 7일)는 workflow 전체 기한이다. 지나면 자식을 취소하고 `deadline_exceeded`로 끝난다. workflow 부모는 worker가 claim하지 않으며(lease owner `aip-workflow`) 운영자 redrive 대상도 아니다. 다시 하려면 새 key로 새로 제출한다.
- **재배포.** 인스턴스는 수락될 때의 contract·deployment에 고정된다. 정의가 바뀐 배포에서는 인스턴스가 멈춘다. 이미 도는 자식은 끝나서 기록되고 새 step은 시작하지 않으며, 취소와 만료는 그대로 적용된다. 원래 배포로 돌아오면 이어서 진행한다.
- **재시작.** 상태는 모두 DB에 있다. 서비스가 죽어도 다른 instance 또는 재시작한 instance가 `FOR UPDATE SKIP LOCKED`(MySQL은 같은 의미)로 기한이 된 인스턴스를 잡아 이어 간다. 한 번에 한 instance만 한 workflow를 진행한다. 완료된 자식을 다시 만들지 않고, 도는 자식은 lease 만료 뒤 자기 retry 정책으로 복구된다.

### 실패 후 보상(saga compensation)

> 상태: 런타임·저장·운영자 명령·SDK 타입까지 있다. **정의 문법(`compensate <operation> with {…}`)은 아직 없다**(P4). 그 전에는 어떤 정의도 보상을 만들지 않으며 보상 테이블도 생기지 않는다. 이 절은 창시자 결정 D-5·D-6(OI-X1)으로 확정한 동작이다. 설계와 증거는 `plan-docs/1.0-product-standard/evidence/CL-SAGA-*.md`. MySQL 8.4 twin은 아직 없다. MySQL의 workflow는 보상을 선언하면 시작을 `WIRE.NOT_AVAILABLE`로 거절하고(보상 없이 조용히 도는 일이 없도록), 정의 단계의 기능 게이트는 P4에서 들어온다.

job step은 자기 효과를 되돌리는 operation을 step마다 하나 선언할 수 있다(`compensate <operation> with {…}`; `with`는 `input`·앞 step·자기 자신의 출력만 읽는다). workflow가 성공하지 못하고 끝나면(실패·취소·만료) **성공한 step의 보상을 선언의 역순으로, 한 번에 하나씩, 일반 job으로** 실행한다.

- **부모는 그대로 끝난다.** 보상은 부모가 끝난 뒤의 단계다. 부모의 `state`·`error`(`WIRE.JOB_FAILED`, `WIRE.EFFECT_UNKNOWN`, `deadline_exceeded`)와 step 행은 보상이 없을 때와 같고, 보상은 별도 테이블(`aip_workflow_compensations`)에 있다. 보상이 끝나지 않은 동안 부모의 입력·grant·step 출력은 남는다(결과 보존 기한을 잠시 멈추고 끝나면 원래 기한을 준다).
- **수락할 때 고정한다.** 선언은 수락 시 행으로 얼려 두므로 그 뒤 재배포해도 보상은 원래 선언대로 간다. 보상 job은 부모와 같은 owner·grant로 수락되고 일반 자식과 같은 검사(계약·`allow`·principal 활성)를 거치며 key는 `wf:<run id>:<step>:c`, 결과는 7일 보존한다.
- **무엇을 되돌리나.** 성공한 step만 되돌린다. `when`으로 건너뛴 step, 실패·취소·미도달 step은 `SKIPPED`(이유 기록)다. `each` step의 보상은 첫 슬라이스에서 선언할 수 없고(`DEF.UNSUPPORTED`, 알려진 제품 한계), `wait` step은 효과가 없어 보상 대상이 아니다.
- **불확실한 것은 자동으로 다루지 않는다.** step의 결과를 모르면(미확정 효과가 남은 `UNKNOWN`) 그 뒤에 있는 모든 보상이 멈춘다. 보상 job 자신이 모르는 결과로 끝나도 같다. 서버는 재전송하지도, 추측하지도 않는다. 운영자가 provider에서 확인해 `effects settle`로 기록해야 이어진다.
- **실패하면 멈춘다.** 보상 job이 끝내 실패하면(자기 `job_policies` 재시도 뒤) 그 자리에서 멈추고 뒤의 보상은 시작하지 않는다(뒤 보상이 앞 보상에 의존할 수 있다). 자동 재개는 없다.
- **회수된 principal은 덮어쓰지 않는다.** 부모 owner의 principal이 회수되면 보상은 `WIRE.UNAUTHENTICATED`로 보류(hold)된다. 운영자 권한으로 대신 실행하는 경로는 없다(인가 모델 변경이라 별도 결정). 원래 주체를 복구하고 `resume`하거나, 손으로 처리하고 `waive`한다.
- **사용자가 보상을 취소할 수는 없다.** 보상은 결정 D-5의 안전망이다. owner가 `/jobs/cancel`로 보상 job(key `wf:<run>:<step>:c`)을 취소하려 하면 볼 수 없는 job과 같은 `WIRE.NOT_FOUND`로 거절하고 job은 그대로다. 보상 job이 다른 경로(운영자 SQL 등)로 취소되면 그 단계는 `FAILED`(`cancelled`)로 멈추고, 운영자의 `waive`가 감사되는 유일한 출구다.
- **보상이 없는 step의 불확실한 결과도 멈춘다.** `compensate`가 없는 step(또는 `each` 인스턴스)의 결과를 모르면(`UNKNOWN`이거나 끝났는데 미확정 효과가 남음) 그 뒤에 있는 보상을 하나도 보내기 전에 멈춘다. 상태에는 그 step이 `UNKNOWN`(`unknown: step`)으로 나오고 풀 때는 `STEP_UNKNOWN`과 같은 정산 근거가 필요하다. 보상이 선언되지 않았으므로 `applied`로 정산해도 되돌릴 것이 없어 `SKIPPED(settled_applied_no_undo)`로 끝나고, 그 step의 `jobs retry`는 거절된다(되돌릴 수단이 없는 효과를 다시 만들 수 있다).
- **불확실함의 기준은 result 보존 기한과 무관하다.** 보상 판단(워크플로가 끝날 때, 보상 job 정산, 운영자 명령)에서 journal에 `WIRE.EFFECT_UNKNOWN`·`WIRE.COMMIT_UNKNOWN`·`WIRE.CANCELLATION_UNCONFIRMED`로 남은 결과는 job의 결과 기한이 지나도 불확실로 센다. 기한이 지나면 잊어 주는 것은 일반 `jobs retry`의 기준이고 보상에는 쓰지 않는다. 기한이 지나 영수증이 정리된 기록(결과 없음)만 예외로 남는다.
- **`each` step은 보상하지 않는다.** `each` step에 `compensate`를 선언하면 정의 단계에서 `DEF.UNSUPPORTED`다. 선언하지 않은 `each`의 성공한 인스턴스는 되돌려지지 않으며(기록만 남고 컴파일러 경고는 없다), 결과를 모르는 인스턴스는 위 규칙대로 보상 전체를 멈춘다.
- **알려진 한계.** 실패한 step의 job이 효과를 여러 개 내다가 일부만 적용하고 끝났다면 그 step은 보상 대상이 아니다(결과가 확정된 실패로 보고 `SKIPPED(step_failed)`). 실패한 step 안의 부분 적용은 그 step의 job이 자기 안에서 정리해야 한다.

**상태 보기.** `/jobs/status`·`/jobs/cancel`의 `run.compensation`(owner에게만, 끝난 `FAILED`/`CANCELLED` workflow에만, 보상 행이 있을 때만)은 `state`(`RUNNING`·`HALTED`·`COMPLETED`)와 step별 `PENDING`·`RUNNING`·`SUCCEEDED`·`FAILED`(`error`)·`UNKNOWN`(`unknown`: `step` 또는 `compensation`)·`SKIPPED`(`reason`)·`WAIVED`를 실행 순서로 준다. 멈췄다면 `reason`(`UNKNOWN`·`FAILED`·`HELD`)과 `code`(`WIRE.EFFECT_UNKNOWN`·`WIRE.COMPENSATION_FAILED`·`WIRE.UNAUTHENTICATED`)가 있다. 코드와 id만 있고 입력·출력은 없다. 클라이언트의 `wait`는 부모가 끝나면 돌아오므로 보상을 따라가려면 `status`를 계속 읽는다. TypeScript `JobReceipt.compensation`(`JobCompensation`), Python `run["compensation"]`은 받은 값을 다시 검사하며 모르는 키·상태는 `CLIENT.PROTOCOL_ERROR`다.

**재배포 뒤 보상 job 다시 고정.** 보상 job은 만들어진 배포에 고정돼 있어 재배포하면 같은 job을 그냥 `resume`으로 다시 큐에 넣을 수 없다(`WIRE.DEPLOYMENT_CHANGED`). 보상 operation을 고쳐 배포했다면 `compensation resume --id <run> --repin`(감사됨)이 **같은 job**을 현재 배포의 구현·계약·배포 digest로 다시 고정해 큐에 넣는다. 보상 operation이 현재 배포에 (workflow가 아닌) job으로 남아 있고 보존된 입력이 그 입력 계약에 맞을 때만 되고, 아니면 `COMPENSATION_NOT_REDRIVABLE`(입력 기한이 지났으면 `JOB_EXPIRED`)로 거절하며 `waive`가 출구다. 운영자 명령은 행만 `PENDING`으로 돌리고 실제 고정은 sweeper가 한다(새 job을 만들지 않고 effect journal은 그대로 재생).

**마이그레이션.** 열린 보상 행(`ARMED`·`PENDING`·`DISPATCHED`·`FAILED`·`UNKNOWN`·`STEP_UNKNOWN`)이 남아 있는 동안 마지막 `compensate` 선언을 지우거나, 열린 행이 쓰는 보상 operation을 지우거나 job이 아니게 바꾸는 마이그레이션은 `plan`에서 `blocked`(`Unsupported`)다. 열린 행이 없으면 선언 제거는 보상 테이블을 `DROP`하는 `Destructive` 검토 단계를 계획에 넣고(끝난 기록이 사라짐), 다시 선언하면 테이블을 새로 만든다.

**운영자 명령.** 멈춘 보상은 `aip service jobs compensation`으로 본다(`docs`: `product/OPERATIONS.md`). `list`·`show`는 읽기 전용이고 `resume`·`waive`는 감사된다. 서버는 어떤 명령에서도 provider를 호출하거나 같은 step에 두 번째 보상 job을 만들지 않는다.

### 신호 대기 (`wait`)

wait step은 worker를 잡지 않고 DB에 열린 상태로 남는다. 신호는 `POST /jobs/signal`이다.

```json
{"id":"<workflow run id>","signal":"approve","key":"approve-2026-12-26","payload":{"approved":true}}
```

SDK는 `client.jobs.signal(id, "approve", {approved: true}, {key})`(TypeScript), `client.jobs.signal(id, "approve", {"approved": True}, key=...)`(Python)이다. 응답은 `{"ok":true,"accepted":true,"replayed":false}`다.

- **서명자 인가는 fail closed.** 신호를 보내는 호출자는 workflow 소유자일 필요가 없다. 호출자가 `actor`이고 workflow 입력에 payload 필드를 합친 값이 `input.*`인 환경에서 wait step의 `allow`가 참이어야 한다. 선언한 `allow`가 없으면 정의 오류라 누구도 보낼 수 없다. 거절, 없는 id, 모르는 signal 이름, 이미 끝난 workflow는 모두 `WIRE.NOT_FOUND`이며 구분되지 않는다(존재 탐지 방지). payload가 선언한 필드와 다르면(없는 필드, 타입 오류, 입력 필드 덮어쓰기) `WIRE.BAD_VALUE`다.
- **멱등.** 같은 key와 같은 payload의 재전송은 `replayed:true`다. 같은 key에 다른 payload는 `WIRE.IDEMPOTENCY_MISMATCH`, 이미 다른 key로 신호를 받았거나 대기가 끝난 step은 `WIRE.CONFLICT`, 아직 대기 상태가 아닌 step(앞 step 진행 중)은 `WIRE.JOB_NOT_READY`다. 재시도하는 호출자는 key를 직접 정해야 한다.
- **timeout.** `wait ... timeout`은 step이 열린 시점부터이고 workflow `expire`를 넘을 수 없다. 기한 판정은 DB 시계로 행 잠금 안에서 하므로 기한과 겹친 신호는 둘 중 하나만 이긴다. timeout이면 step이 `WIRE.DEADLINE_EXCEEDED`로 실패하고 이후는 실패 정책을 따른다.
- **재배포.** 인스턴스가 고정된 배포와 현재 배포가 다르면 신호는 `WIRE.DEPLOYMENT_CHANGED`다. 현재 정의가 인스턴스를 만든 정의가 아니면 서명자 정책을 평가할 근거가 없어 인가보다 먼저 판정한다. run id는 추측할 수 없는 UUID이고 이 응답은 id 존재만 드러낸다(소유자·상태·payload는 아님).
- 신호 payload는 workflow 결과 보존 기간(24시간)이 끝나면 지워진다.

### 우선순위와 공정 claim

worker가 실행하는 job의 claim 순서는 (1) 선언한 `priority`(`low`<`normal`(기본)<`high`)가 높은 것이 엄격하게 먼저, (2) 같은 단계에서는 지금 lease를 쥐고 있는 job 수가 적은 owner가 먼저, (3) 그다음 오래된 것이 먼저다. 한 owner가 깊은 backlog를 쌓아도 다른 owner의 job은 빈 slot에서 번갈아 실행된다. 이 판정은 상태를 저장하지 않고 claim 시점의 읽기로 정하는 선호이며 정합성의 방어선은 여전히 행 잠금과 lease epoch다. 동시 claim이 같은 owner를 고를 수 있다. 낮은 단계는 높은 단계가 비어야 돌므로 기한을 놓치면 `deadline_exceeded`가 된다. worker slot이 하나뿐이면 비교할 점유 수가 없어 먼저 들어온 순서다(공정 분배는 slot 2개 이상에서 의미가 있다). workflow 부모는 이 점유 수에 세지 않는다.

### queue와 worker pool

`operation job`은 `queue 이름`으로 이름 있는 queue에 속한다. 선언하지 않은 job은 `default` queue다. 이름은 소문자로 시작하는 소문자·숫자·밑줄 32자 이하이고 `default`는 선언할 수 없다(같은 뜻을 두 가지로 쓰지 않는다). read·stream과 workflow 부모에는 쓸 수 없고, 단계가 되는 job이 자기 queue를 가진다. 다섯 작성 형식(Form A, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`)이 같은 facts(`operations.<name>.queue`)를 만든다. 선언하지 않으면 facts도 digest도 그대로다. queue 이름은 호출자에게 보이는 공개 선언(`aip-public-declarations/1`)에는 싣지 않는다. 배포를 어떻게 나누는지 알리는 값이라서다.

```aip
operation job charge {
  input { order: Int }
  output { ok: Bool }
  allow actor != null
  effect none
  deadline 30s
  implementation "pay.charge"
  priority high
  queue payments
}
```

어떤 인스턴스가 어떤 queue를 몇 개까지 동시에 실행할지는 정의가 아니라 서비스 설정이 정한다.

```json
{"job_pools": {"payments": 4, "default": 2}}
```

- `job_pools`가 없으면 인스턴스는 모든 queue를 하나의 pool로 `limits.jobs`(기본 2)개까지 실행한다. 지금까지와 같다.
- 있으면 그 인스턴스는 나열한 queue의 job만 claim하고 queue마다 자기 상한을 가진다(`limits.jobs`는 쓰지 않는다). 상한은 1 이상 32 이하이고 합이 32를 넘을 수 없다. 정의가 선언하지 않았고 `default`도 아닌 queue 이름, 0, 형식에 맞지 않는 이름은 서버 시작을 거부한다. 오타 하나로 queue가 조용히 서빙되지 않는 일을 막기 위해서다.
- 어느 인스턴스도 서빙하지 않는 queue의 job은 `QUEUED`로 기다린다. 그 상태는 `aip_job_queue_depth`와 `aip_job_queue_oldest_ready_seconds`로 보인다.
- queue는 run에 저장하지 않고 operation 이름과 facts에서 claim 때 구한다. 그래서 스키마 변경이 없고 이미 쌓인 run에도 바로 적용된다.
- 우선순위와 공정 claim은 queue 안에서 성립한다. claim 후보와 owner별 점유 수 둘 다 그 queue의 operation만 본다. 한 owner가 다른 queue에서 slot을 쥐고 있어도 이 queue의 순서에는 영향이 없다.
- 두 backend(PostgreSQL, MySQL 8.4) 모두 같은 계약이다. 정합성의 방어선은 그대로 행 잠금과 lease epoch다.

metrics(`/metrics`, 이름과 의미는 [OPERATIONS.md](OPERATIONS.md#job-queue-metricsjob-12))는 queue별 깊이와 가장 오래 기다린 run의 나이, pool별 claim 결과(`claimed`/`empty`/`contended`/`error`)와 점유, 그리고 lease 경합(`reclaimed`, `lost`)을 낸다. 근거 테스트는 `crates/aip-execution/tests/job_fairness.rs`, `crates/aip-migrate/tests/mysql_jobs.rs`, `spikes/spike-v6-transport/tests/job_queues.rs`, `crates/aip-cli/tests/mysql_managed_jobs.rs`, `spikes/spike-v1-fixture/tests/job_queue.rs`다. 결정 기록은 `plan-docs/decisions/JOB-12-queue-pools-metrics-2026-12-26-claude.md`다.

### 저장소와 운영

- 테이블은 `aip_workflows`(인스턴스), `aip_workflow_steps`(step·항목별 상태와 출력), `aip_workflow_signals`(받은 신호)다. PostgreSQL은 정의가 workflow를 선언할 때만 만들고 MySQL은 다른 meta 테이블과 함께(additive) 만든다. 기존 앱의 facts와 digest는 바뀌지 않는다.
- orchestrator는 maintenance lane `workflow`(0.5초 주기, 틱당 최대 16개 인스턴스, 인스턴스당 transaction 하나)이고 `aip_maintenance_*` metrics에 같은 이름으로 나온다. 한 pass가 실패하면 롤백하고 해당 인스턴스를 5초 뒤로 미룬다.
- 자식 job은 owner의 active job 100개 quota를 우회하지만 workflow당 동시 16개로 묶인다. 정의 하나가 만드는 총량은 위 한도로 정해진다.
- MySQL 8.4(조건부 지원 범위)도 같은 계약이다. 신호 요청은 서명자의 fenced transaction, orchestrator는 인스턴스당 read-committed fenced transaction으로 돈다. 저장소 계약은 MySQL 8.4와 MariaDB 11.4에서, 서비스 종단은 MySQL 8.4에서 검증했다.
- 근거 테스트: `spikes/spike-v6-transport/tests/workflow_jobs.rs`·`workflow_signals.rs`·`job_claim_order.rs`, `crates/aip-execution/tests/workflow_store.rs`·`job_fairness.rs`, `crates/aip-migrate/tests/mysql_workflows.rs`, `crates/aip-cli/tests/mysql_workflow_e2e.rs`. 결정 기록은 `plan-docs/decisions/JOB-02-03-workflow-graph-2026-12-26-claude.md`, `JOB-04-wait-signal-2026-12-26-claude.md`, `JOB-12-fair-claim-priority-2026-12-26-claude.md`.

### 작업 보존과 처리량

한 principal이 오래 쓰는 서비스(예: 하루 수만 job을 만드는 서비스 계정)에서 job 행이 어떻게 쌓이고 치워지는지, 그리고 어디서 한계가 생기는지다.

**보존 기간(고정).** job이 끝나면 결과(output)와 입력이 24시간 남는다. 이 기간이 지나면 collector가 입력·출력·grant를 비우고(분당 최대 1,000건), 행은 멱등 key만 기억하는 빈 기록으로 30일 더 남은 뒤 삭제된다(분당 최대 10,000건). 보존 기간은 설정으로 바꾸지 않는다.

**상한 세 가지(owner, 곧 principal별).**

| 상한 | 값 | 무엇을 세는가 |
|---|---|---|
| active | 100 | 대기·실행·취소 요청 중인 job |
| 결과 보유 job | `limits.jobs_retained`, 기본 10,000, 최대 10,000,000 | active 이거나 결과 보존 24시간 안에 끝난 job. 만료된 빈 기록은 세지 않는다. 설정된 service 주체(trigger)는 제외 |
| 보존 payload | 64 MiB | 위 job의 입력과 출력 JSON 바이트 합 (설정 불가) |

따라서 한 principal이 지속할 수 있는 처리량은 하루에 `min(jobs_retained, 64 MiB / (job당 입력+출력 바이트))`개다. 예를 들어 job당 입력·출력이 합쳐 2 KiB이면 하루 약 32,000개가 바이트 상한이고, 200 B이면 `jobs_retained`가 먼저 닿는다. 하루 수만 건을 넘기는 principal은 `jobs_retained`를 그 값 이상으로 올린다. 이전에는 빈 기록 30일치까지 같은 10,000개에 세어서 지속 한계가 하루 약 320개(10,000 / 31)였다. 이 점이 바뀌었다(`job_retention` 테스트가 재현).

**행 수와 비용.** 결과 보유 job 하루치에 빈 기록 30일치가 더해져 principal당 행은 정상 상태에서 `일일 job 수 x 31`개다(하루 10,000개이면 약 31만 행). job을 받을 때마다 principal별 잠금 안에서 그 principal의 행을 한 번 훑는다. PostgreSQL 17(로컬, 캐시 데운 상태)에서 잰 값이다.

| 한 principal의 행 수 | 수락 시 계수 (이전, 3문장) | 수락 시 계수 (지금, 1문장) | 분당 collector 훑기 (payload 비우기 / 만료 삭제) |
|---|---|---|---|
| 3만 | 15 ms | 12 ms | 8 ms / 7 ms |
| 30만 | 53 ms | 37 ms | 51 ms / 43 ms |
| 100만 | 120 ms | 89 ms | 631 ms / 258 ms |

principal 한 명의 수락은 직렬이므로 30만 행에서 대략 초당 25건(37 ms에 1건)이 한 principal의 상한이다. 계수 비용은 행 수에 거의 선형이다(1,000행당 약 0.1 ms). 표의 마지막 열은 테이블 전체를 훑는 비용이라 principal 수가 아니라 전체 행 수에 비례한다. 수백만 행을 넘기면 인덱스(`state, result_expires_at`)가 필요하고, 현재는 이를 더하지 않았다(스키마 변경이 필요하다).

**MySQL.** `aip_jobs`에 `owner` 인덱스(`aip_jobs_owner`)가 없었고 수락이 SERIALIZABLE 안에서 전체 테이블을 훑으며 모든 principal의 행에 공유 잠금을 걸었다. 동시 수락이 서로 교착(errno 1213)해 healthy한 DB에서 `WIRE.DB_UNAVAILABLE`을 돌려줬다(24개 동시 클라이언트, 5 principal, 960건 중 709건). 지금은 인덱스를 쓰고, 교착 희생자가 된 enqueue와 cancel은(전체 롤백되고 멱등이다) 요청 안에서 최대 5번 다시 시도한다. 인덱스는 새 배포가 만들고, 이전 배포는 `aip service adopt-external --apply`를 다시 실행해야 생긴다. 실행하지 않아도 동작은 하지만 느리고 교착이 다시 난다.

## 재시도 정책

job은 다음 경우에만 같은 run을 다시 시도한다. 시도 사이는 1초부터 두 배씩 늘려 최대 30초를 기다린다(exponential backoff).

| 실패 | 재시도 | 이유 |
|---|---|---|
| worker 비정상 종료(`WIRE.WORKER_FAILED`), DB 장애(`WIRE.DB_UNAVAILABLE`) | 항상 | 인프라 실패라 다시 하면 결과가 달라질 수 있다 |
| 확장이 `throw ctx.retryLater("이유")`(Python `raise ctx.retry_later("이유")`)로 요청 | 항상 | 외부 서비스 준비 대기, rate limit 같은 일시 실패를 확장이 알고 있다. Celery `self.retry()`, ActiveJob `retry_job`에 해당한다 |
| integration의 `retry`에 나열한 provider 응답 status를 확장이 잡지 않음(`WIRE.INTEGRATION_RETRY_STATUS`) | 옵트인한 integration만 | provider가 "지금은 안 된다"고 답했고 응답을 받았으므로 같은 key로 다시 보내도 된다. [제공자 응답 상태로 재시도](#제공자-응답-상태로-재시도-retry) |
| 잡지 않은 확장 예외(`WIRE.EXTENSION_ERROR`) | 설정한 job만 | Sidekiq처럼 모든 예외를 재시도하면 코드 버그가 비용만 늘린다. 운영자가 `retry_uncaught_errors`로 고른다 |
| 계약·권한·비용·`WIRE.EFFECT_UNKNOWN`·배포 변경 | 안 함 | 다시 시도해도 결과가 같거나, 외부 효과를 반복할 위험이 있다 |

재시도는 effect journal을 재생하므로 이미 기록된 파일·이벤트·메시지·HTTP·데이터 전이를 반복하지 않는다. 확장은 `ctx.job`(`{id, attempt}`, attempt는 1부터)으로 몇 번째 시도인지 알 수 있다. 시도 횟수는 서비스 설정으로 job마다 정한다. 기본은 3회, 최대 10회다.

```json
{"job_policies":[{"operation":"syncOrders","max_attempts":6,"retry_uncaught_errors":true}]}
```

대상은 `operation`(단일 job) 또는 `operations`(명시적인 job 목록) 중 정확히 하나를 지정한다. 예를 들어 `{"job_policies":[{"operations":["syncOrders","syncInvoices"],"max_attempts":6}]}`은 동일 정책을 두 job에 재사용한다. 빈 대상 목록·두 대상 키의 동시 지정·그룹 내부 또는 선언 간 중복은 거부한다. preflight의 `effectiveConfig.jobPolicy.overrides`는 대상 이름을 출력하지 않고 `targetCount`로 대상 개수를 보여 준다. `max_attempts`와 `retry_uncaught_errors`는 각각 기존 공통 job 기본값(총 3회, 잡지 않은 예외 재시도 안 함)을 상속하므로 한 항목만 재정의해도 된다. 예를 들어 `{"job_policies":[{"operation":"syncOrders","max_attempts":6}]}`은 나머지 기본 정책을 유지한다. 동일 operation 중복, 필드의 null 및 알 수 없는 키는 거부한다. 기존 retry 및 effect journal 규칙은 바뀌지 않는다.

선택적 `backoff` 객체는 운영 설정으로 같은 job 또는 그룹의 재시도 대기만 바꾼다. 예: `{"job_policies":[{"operations":["syncOrders","syncInvoices"],"backoff":{"initial_ms":2000,"max_ms":60000,"multiplier":2,"jitter":"full"}}]}`. 생략 또는 빈 객체는 기존 1000ms, 최대 30000ms, 두 배, jitter 없음과 같다. `initial_ms` 100..60000, `max_ms`는 initial_ms 이상 3600000 이하, 정수 `multiplier` 1..4, `jitter`는 "none" 또는 "full" (기본 none). 각 키는 부분 변경할 수 있다. full jitter는 각 실제 재시도에서 0부터 해당 단계의 cap까지 한 번 DB에서 표본을 뽑는다. `retryLater(afterMs)`는 여전히 우선이며 1초..1시간으로 제한되고 jitter를 적용하지 않는다. 신규 수락·명시적 redrive의 전체 기한은 최대 시도 수에 따른 비-jitter 최악 대기 합을 포함한다. 이미 수락한 run의 횟수와 절대 기한은 보존하고, 이후 시도 대기에는 실행 인스턴스의 현재 설정을 사용한다. 더 느린 설정으로 바꿔도 기존 기한을 연장하지 않는다. 해당 대기가 남은 기한에 맞지 않으면 재시도하지 않거나 기존 만료 경계에서 실패한다. 기존 `retryLater`의 명시적 추가 대기만 기존 방식대로 기한을 늘릴 수 있다. 불명 효과의 자동 재전송·분류·시도 조건은 바뀌지 않는다. preflight는 실제 명시된 backoff의 각 값과 default/explicit 출처만 보여 준다. PostgreSQL과 MySQL 구현 경로를 공유하되 live MySQL 및 실제 Worker 검증은 별도 게이트다.


- 시도를 다 쓰면 `FAILED`가 되고 `error`에 마지막 실패 코드(`WIRE.RETRY_LATER` 등)가 남는다.
- 확장이 대기 시간을 정할 수 있다: `throw ctx.retryLater("rate limited", { afterMs: 60000 })`(Python `raise ctx.retry_later("rate limited", after_ms=60000)`). 외부 서비스가 `Retry-After`를 알려 준 경우처럼 확장이 다음 시도 시점을 더 잘 안다. 이 값은 기본 backoff를 대신하고, 서버가 1초 이상 1시간 이하로 맞춘다(그보다 짧거나 긴 값은 각각 1초로 올리거나 1시간으로 자른다). 음수, 정수가 아닌 값, 2^53−1을 넘는 값은 worker(Node·Python)와 서버의 worker 경계에서 버려져 서버에는 요청이 없는 것으로 전달되므로 기본 backoff를 쓴다. 저장소 API(`Store::retry_after`)를 직접 부르면 음수는 1초로 올라간다. 제품 경로(worker 경유)에서는 이 경우가 생기지 않는다. 늘어난 대기만큼 run의 전체 기한도 늘려 재시도가 시작도 전에 만료되지 않게 한다. 시도 횟수 상한은 그대로 적용된다. 근거 테스트는 `spikes/spike-v6-transport/tests/job_retry.rs`(Node·Python, 3초 요청이 기본 1초가 아닌 3초 뒤에 다시 실행됨)와 `crates/aip-execution/tests/jobs.rs`의 `an_extension_can_choose_the_wait_before_the_next_attempt`다.
- 정책은 job을 수락할 때 run에 기록한다. 운영자가 정책을 바꿔도 이미 수락한 run은 원래 횟수를 쓰고, 같은 key 재요청은 기존 run을 돌려준다(충돌이 아니다).
- 정의에 없는 operation이나 job이 아닌 operation, 1회 미만·10회 초과는 서버 시작 시 거부한다. 같은 operation을 두 번 적어도 거부한다.
- 자식 `ctx.jobs.run`이 `retryLater`를 던지면 부모는 `WIRE.STEP_FAILED`를 받는다. 부모가 다시 `ctx.retryLater()`를 던져야 run 전체가 재시도된다.
- 시도 횟수를 정의 문법이 아니라 서비스 설정에 둔 이유: 재시도 횟수는 업무 의미가 아니라 운영 조정값이고 환경마다 다를 수 있다. 스케줄·webhook과 같은 위치에 두어 정의 문법을 늘리지 않았다. 재시도 여부를 고르는 판단(`retryLater`)은 업무 코드가 하므로 확장 코드에 둔다.

## 저장과 운영 경계

- Job 수락, 상태, lease, 실행 결과와 effect journal은 PostgreSQL에 영속화된다. 입력·출력 JSON은 각각 최대 1MiB, 선언 deadline은 최대 1시간, 요청 지연은 최대 24시간이다. 기본 최대 시도는 3회(설정으로 1회에서 10회, [재시도 정책](#재시도-정책))이고 시도별 lease는 30초 단위 heartbeat를 사용한다. 선언 deadline과 전체 run deadline을 넘긴 실행은 완료로 기록할 수 없다. active job은 owner당 100개로 제한된다. 결과를 아직 가진 job(실행 중이거나 24시간 결과 보존 기간 안에 끝난 job)은 owner당 `limits.jobs_retained`개(기본 10,000, 최대 10,000,000)로 제한되고, 넘으면 `WIRE.QUOTA_EXCEEDED`다. 결과가 만료된 job은 멱등 key만 기억하는 빈 기록으로 30일 더 남지만 이 상한에 세지 않는다(세면 owner당 하루 약 320개가 지속 한계가 된다). 한 owner가 하루에 N개를 지속하려면 `jobs_retained`는 N 이상이어야 하고, owner 한 명의 admission은 행 수에 비례해 느려진다(아래 표). 설정된 service 주체(trigger)에는 이 상한이 없다.
- 성공/실패 결과와 effect result는 완료 후 24시간 보존한다. 60초마다 collector가 advisory lock을 얻은 한 인스턴스만 GC를 실행한다. 만료 job payload·effect result·파일을 종류별 최대 1,000개씩, 완료 job metadata는 최대 100개씩 지우며 해당 job의 effect metadata도 함께 정리한다. 결과 만료 30일 뒤 metadata를 제거하며 그 후 같은 Job key는 새 수락에 재사용될 수 있다.
- 기존 `/files/*` 관리 파일 bytes는 PostgreSQL `bytea`에 보관한다. 별도 `/objects/*` 대용량 저장은 [서버 인프라](INFRASTRUCTURE.md)를 따른다. owner당 live object 최대 100개·총 10MiB, object 상한 767KiB다. 같은 effect의 재실행은 안정 key, run/effect scope와 이름을 이용해 같은 content를 복구한다. 만료 시각은 실행 중 생성 파일의 경우 run deadline + 24시간, 직접 SDK 업로드의 경우 생성 시각 + 24시간이다. 이 기능은 대용량 업로드 저장소를 대체하지 않는다.
- Event는 owner+stream 순서의 append-only cursor를 제공하고 payload는 최대 64KiB, page aggregate는 최대 1MiB다. stream당 최근 1,000개 payload만 재생할 수 있으며 key ledger는 재생 구간 밖의 추가 10,000 cursor까지 중복 발행을 막는다(기본값, 100 event마다 정리). 더 오래된 key가 정리되면 같은 key로 새 event가 생성될 수 있다. 시간만으로 key를 만료시키지는 않으며 비활성 stream은 정리 시점이 도래하지 않을 수 있다. 만료된 cursor에 대해 빈 성공을 반환하지 않는다. 손상된 stream head/floor는 일반적인 cursor 만료와 구분해 거절한다. SSE/WebSocket 전송을 지원한다. 외부 broker relay와 일반 webhook delivery는 아직 없다.
- Outbound HTTP는 등록 이름으로만 호출한다. 설정 endpoint는 최대 64개다. 요청과 응답은 JSON, 각각 최대 1MiB 및 endpoint별 더 작은 제한을 적용하며 timeout은 최대 30초다. status와 최대 1시간으로 제한한 `Retry-After`를 반환하고 redirect와 HTTP 자동 retry는 하지 않는다. `Retry-After`는 단일 ASCII 숫자 초 값만 사용하며, 중복·잘못된 값·HTTP-date는 힌트 없이 반환한다. 비밀 header는 출력하지 않는다.
- 외부 provider 요청과 PostgreSQL commit은 하나의 원자적 transaction이 아니다. provider가 처리한 뒤 응답이 유실될 수 있어 결과를 모르는 상태에서는 `WIRE.EFFECT_UNKNOWN`으로 멈추며 다음 자동 재시도로 같은 외부 mutation을 반복하지 않는다. 설정한 provider가 idempotency header를 올바르게 지원하는 경우에도 end-to-end exactly-once를 보장한다고 주장하지 않는다. 앱은 provider의 idempotency·조회 기능에 맞춘 복구 절차를 정해야 한다. PostgreSQL/MySQL 효과 재생 시 완료 상태의 SQL NULL 영수증, 코드가 누락된 실패 영수증, `FAILED` 상태에 `WIRE.EFFECT_UNKNOWN`·`WIRE.COMMIT_UNKNOWN`·`WIRE.CANCELLATION_UNCONFIRMED`가 저장된 모순 영수증은 `WIRE.EFFECT_UNKNOWN`으로 거부한다. 정상적으로 저장된 JSON `null` 출력과는 구별한다. 보존 기한 안의 완료 영수증이 손상되면 worker가 오류를 잡고 성공을 반환하더라도 최종 확정·취소 확인·자동 재시도에서 미확정 효과로 취급한다. MySQL의 제한된 native 재시도 예외는 모든 미확정 행이 허용된 UNKNOWN marker일 때만 적용하며 손상된 완료 영수증은 예외가 아니다. 정상적인 보존 만료로 제거된 정확한 완료 상태(SUCCEEDED/FAILED)의 영수증은 새 손상으로 분류하지 않는다. 알 수 없는 상태(대소문자·공백 변형 포함)는 만료 여부와 무관하게 미확정으로 취급한다. 손상된 영수증을 근거로 provider를 다시 호출하거나 성공으로 확정하지 않으며, 운영자의 원인 조사 및 provider 대사가 필요하다.
- Node/Python worker의 기본 `auto`는 macOS에서 `MacSandbox`(네트워크·파일 쓰기·사용자 디렉터리 읽기·프로세스 생성 거부), Linux에서 Bubblewrap을 선택한다. macOS 프로파일은 deny 목록 방식이라 시스템 경로 읽기는 열려 있다. 이전의 네트워크 전용 동작은 `isolation: "mac_net_deny"`다. Linux mount·의존성·검증 경계는 [서버 인프라](INFRASTRUCTURE.md)를 따른다. bundle fingerprint(구현 digest)는 확장 폴더 아래 모든 깊이의 `.mjs`/`.js`/`.cjs`/`.json`/`.py` 파일을 폴더 상대 경로와 함께 해시한다(salt `aip-managed-execution/2`, MySQL `aip-mysql-managed-execution/2`). 한도는 합계 32 MiB, 4096 파일, 16단계 깊이이고 넘으면 `WIRE.COST_EXCEEDED`다. 폴더 밖을 가리키는 심볼릭 링크는 `WIRE.IMPLEMENTATION_CHANGED`이고 폴더 심볼릭 링크는 따라가지 않는다. `node_modules`, `__pycache__`, 점(.)으로 시작하는 폴더와 다른 확장자 파일은 포함하지 않는다. 설치된 package dependency(`node_modules`, site-packages)는 여전히 해시하지 않으므로 배포자가 신뢰하고 immutable하게 고정해야 한다. 수락 시점과 실행 시점의 구현 digest가 다르면 job은 같은 bytes로 실행되지 않고 `WIRE.IMPLEMENTATION_CHANGED`로 끝난다.

**Upgrade 주의(2026-12-26, salt `/1`에서 `/2`).** digest 계산식이 바뀌므로 업그레이드 시점에 이미 수락된(QUEUED·재시도 대기·RUNNING) durable job은 저장된 구현 digest가 옛 계산식이라 한 번 `WIRE.IMPLEMENTATION_CHANGED`로 FAILED가 된다. 확장 파일이 실제로 바뀌지 않았어도 마찬가지다. 효과 journal은 그대로이므로 operator는 업그레이드 전에 job queue를 비우거나, 업그레이드 뒤 FAILED가 된 job을 `aip service jobs retry`가 아니라 새 idempotency key의 새 job으로 다시 제출한다(같은 key는 저장된 옛 digest와 `WIRE.IDEMPOTENCY_MISMATCH`가 난다)(retry는 같은 run을 같은 저장 digest로 다시 큐에 넣으므로 새 digest와 다시 어긋난다). 이후에는 nested helper 한 줄만 바뀌어도 이미 수락된 job이 다른 코드로 재시도되지 않는다. 검증: `spikes/spike-v6-transport/tests/job_nested_module_pin.rs`(Node, Python).

**Python 형제 모듈 import.** worker는 `python -P`로 실행되므로 확장 폴더가 `sys.path`에 들어가지 않는다. `from helpers import x` 형태는 `EXTENSION_ERROR`로 실패한다. 지원하는 방식은 파일 경로로 직접 로드하는 것이다.

```python
import importlib.util, os
_here = os.path.dirname(os.path.abspath(__file__))
def _load(name, relative):
    spec = importlib.util.spec_from_file_location(name, os.path.join(_here, relative))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module
_helpers = _load("my_ext_helpers", os.path.join("pylib", "helpers.py"))
```

이 helper 파일은 위 digest에 포함되므로 변경이 detect된다. 폴더를 `sys.path`에 추가하는 방식은 worker ABI를 바꾸므로 도입하지 않았다. 예: `spikes/spike-v6-transport/tests/fixtures/shared-module/shared.py`.
- Job/file/event/effect 테이블은 durable capability가 있는 정의를 init/migrate할 때 생성된다. SQL 동기 read/write의 기존 요청·transaction 경로는 바뀌지 않는다.
- Job 실행 관측성과 trace 연결: W3C `traceparent`로 인그레스된 요청의 trace는 job enqueue 시 `aip_jobs.trace_id` 컬럼(text)에 `<32자 trace id>-<16자 span id>` 형식으로 보존된다. 뒤의 span id는 enqueue를 받은 HTTP 요청의 span이며, `traceparent`가 없던 요청은 서버가 새로 시작한 trace와 그 요청의 span을 적는다. 컬럼 구조는 바뀌지 않았고 span 없이 trace id만 적힌 기존 행도 그대로 읽힌다. job 실행의 `JOB <operation>` span은 이 span을 부모(`parentSpanId`)로 내보낸다. 값이 형식에 맞지 않으면 새 trace를 시작한다. worker 실행 시 이 trace 컨텍스트를 복원하여 outbound HTTP 호출 및 후속 자식 job으로 trace가 계속 연결된다. job attempt·retry·완료 시 동일 trace_id의 `JOB <operation>` span을 OTLP exporter로 내보내며, 내부 metrics(`aip_jobs_total`, `aip_job_duration_seconds`)가 상태별·코드별로 기록된다. span 속성에는 `job.operation`, `job.id`, `job.epoch`, `job.state`, `aip.code`만 들어가며 입력/출력 payload나 토큰 등 민감값은 포함하지 않는다.

선언, capability mapping, 오류 응답과 실제 worker 예제는 [EXECUTION](EXECUTION.md), 서비스 시작과 운영 절차는 [OPERATIONS](OPERATIONS.md), SDK 패키지 API는 [SDK](SDK.md), 검증 결과는 [VALIDATION](VALIDATION.md)과 [VERIFICATION](VERIFICATION.md)을 함께 본다.

**MySQL compose (candidate, pending live verification).** The adopted-DB write adapter shares the PostgreSQL compose request planner (declared steps and sources, typed constants and row/step caps). It supports target transitions and creates using direct scalar/Ref item fields, top-level or inside an atomic bundle. It locks visible targets, rechecks source visibility and literal/copied reference permissions, checks sameScope after step authorization, and uses the existing write transaction, deferred checks and idempotency journal. Bundle response spans and cache tags include compose steps. selfRow, multi-hop/unsupported source types and encrypted creates remain refused; patch/expect/input must use bundle.apply. A compose result is not a single earlier create reference.

**PostgreSQL encrypted relational reads (prototype contract, pending verification).** HTTP /read, durable job ctx.data.read and subscription reads share one read key-ring snapshot, blind-index request preparation, ID encoding and authenticated decryption. Missing keys or corrupted frames fail closed; encryption errors remain distinguishable to job workers. Aggregate encrypted projections remain refused. Subscriptions recheck token expiry and durable deployment/principal grant before delivery; the query and recheck are not one policy snapshot. Durable job writes still lack the product cell sealer: create/parameterized apply on encryption-bearing deployments and legacy apply touching an encrypted resource or create/update/delete effect target are refused. Unrelated legacy apply remains available. This does not enable the product encryption runtime, extend write-extension encrypted read support, or establish encrypted job-result storage.

**Durable effect settlement parity (candidate).** PostgreSQL and MySQL share nested retry-marker generation and HTTP/nested marker validation. MySQL ordinary Redis/Mongo commands must be recognized reads or writes; the existing derived Mongo read-only capability still validates its own commands. MySQL event, file and message success must update exactly one digest-bound PENDING receipt in the same transaction. External/HTTP success must settle exactly one digest-bound unresolved receipt; unknown outcomes cannot overwrite terminal receipts. Repeated native UNKNOWN verifies the stored unresolved row, rather than treating an idempotent zero affected-row update as proof of settlement. Exact nested grant delegation and Redis convergence policy are unchanged; Mongo uncertain replay now requires an exact immutable document target.

**Attempt deadline (candidate).** Both relational adapters sample the remaining database attempt/run budget after admission checks, using a local monotonic timestamp taken before the sample query. Time spent waiting for that query, admission COMMIT, connection release and worker startup cannot restart the execution budget. Worker invocation has an independent local timeout in addition to the heartbeat and SQL lease checks; an expired invocation cannot publish a successful result or admit another buffered callback. Worker teardown is still required after timeout. The direct child wait and configured cgroup cleanup now overlap after the existing unreaped process-tree signal, with separate five-second asynchronous wait limits; synchronous process enumeration and remote effect/DB completion are not bounded by that claim. Dropping a local future does not undo remote side effects or prove nested-worker cleanup, and the database's lease and journal remain authoritative for recovery.

**Worker teardown and settlement (candidate).** Durable PostgreSQL/MySQL jobs observe direct child exit via a bounded asynchronous wait and, when configured, require successful cgroup cleanup before publishing success, retrying or acknowledging a cancellation. The existing process-tree walk remains best effort without cgroups; this is not a hard deadline for synchronous OS process enumeration. Unconfirmed stops preserve COMMIT_UNKNOWN, otherwise fail as CANCELLATION_UNCONFIRMED (or EFFECT_UNKNOWN if an unresolved effect exists); nested intents remain unresolved on failed cleanup. Cancellation with unresolved effects or unconfirmed exit fails rather than acknowledging CANCELLED. MySQL retries also recheck the principal/operation and captured identity where available; refused retries do not schedule another attempt. Ordinary non-durable worker callers retain the logging stop wrapper.

Redis compensation bounds string pre-image reads to 1 MiB and validates the value/PTTL pair before dispatch. A PTTL of zero restores absence, not persistence; only -1 represents a persistent string. Invalid records fail without issuing a restore/delete. Compensation shares the configured Redis in-flight limit. These checks do not provide compare-and-swap against unrelated writers or account for elapsed wall time between capture and restoration.
