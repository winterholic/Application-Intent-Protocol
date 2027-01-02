# 제품 서비스 실행

root의 `aip service`는 caller 정의와 공통 Rust 실행 엔진, 설치형 TypeScript SDK를 연결한다. 기존 `aip run/gen-ts` Core IR 경로와 `aip-prototype` 개발 토큰 경로는 이전 구현이다. `aip run/migrate/rekey/token`은 `cargo build -p aip-cli --features poc-runtime`으로 만든 바이너리에서만 동작하며, 기본 빌드에서는 `RUNTIME_FEATURE_DISABLED`로 거부한다. 제품에서 개발 토큰을 발급하지 않는다.

## 설정

```json
{
  "schema": "aip_my_app",
  "database_url_env": "AIP_DATABASE_URL",
  "listen": "127.0.0.1:8080",
  "wire": "decimal",
  "allowed_origins": ["https://app.example.com"],
  "auth": {
    "issuer": "https://issuer.example.com",
    "audience": "aip-api",
    "jwks": {"kind": "https", "url": "https://issuer.example.com/.well-known/jwks.json"}
  }
}
```

issuer·audience·JWKS URL은 실제 제공자에 맞춰 설정한다. 인증 프로필은 RS256, `typ=at+jwt`, 정확한 API audience와 issuer, `sub/iat/exp`(`nbf`는 선택, 있으면 강제), 최대 900초 수명이다. 이 프로필을 발급하도록 제공자를 설정해야 한다. 로그인·refresh token은 제공자와 앱이 담당한다. 외부 제공자 없이 MySQL 업무 DB의 계정으로 서비스가 직접 로그인시키려면 `credentials`를 설정한다(MySQL adapter만, `workers` 필요). 서버가 `/auth/check-email·signup·login·reissue·logout`을 제공하고 비밀번호를 공식 Python 확장(`product/providers/password_auth.py`를 workers 디렉터리에 복사하고 `operation read`로 선언)으로 확인하며, 자체 RSA 키로 같은 `at+jwt` 프로필의 접근 토큰을 서명한다. 서명 키의 공개 키는 `auth.jwks`에 있어야 하고 없으면 시작이 실패한다. 자세한 동작과 한계는 [제품 검증](VERIFICATION.md)의 WBS 7.2.2 절을 따른다. 토큰의 role이나 actorId는 AIP 권한으로 사용하지 않는다.

Durable job이나 서버 확장이 필요한 경우에만 선택적으로 `workers`를 추가한다. 생략하면 worker와 HTTP integration이 비활성화되고 SDK 직접 파일 업로드도 사용할 수 없다. `enable_file_uploads`는 SDK route 설정이며 worker의 `ctx.files`는 선언된 capability로 제한된다. 전체 설정 필드와 outbound 제한은 [관리형 durable execution](MANAGED-EXECUTION.md)을 따른다.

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
      "secret_header_env": {"name": "x-api-key", "env": "REPORTS_API_KEY"}
    }]
  }
}
```

`secret_header_env.env`는 서비스 process environment에서 명시적으로 읽는다. 서비스는 `.env`를 자동 로드하지 않는다. endpoint는 startup에서 DNS 검증·고정하고 `dns_refresh_seconds`(기본 300초)마다 재조회해 같은 규칙으로 다시 검증하며(규칙을 어긴 답은 버리고 이전 주소를 유지), 설정 불일치는 generic `INTEGRATION_CONFIG` 오류로 보고한다. secret이나 URL은 startup 오류에 기록하지 않는다.

provider의 호출 한도를 넘지 않으려면 integration에 `rate_limit`(endpoint 전체)과 `principal_rate_limit`(호출을 일으킨 principal별)을 추가한다. 예: `"rate_limit":{"limit":600,"window_ms":60000,"burst":20,"burst_window_ms":1000}`. 카운터는 데이터베이스에 있어 모든 server instance가 한 한도를 나눈다(PostgreSQL은 `<schema>_infra.aip_rate_limits`, MySQL은 meta schema의 `aip_egress_limits`로 `adopt-external --apply`를 다시 실행해야 생긴다). 한도를 넘은 호출은 보내지 않고 `WIRE.INTEGRATION_RATE_LIMITED`, 카운터를 읽지 못하면 닫힌 채 `WIRE.INTEGRATION_LIMIT_UNAVAILABLE`이며 둘 다 job에서 같은 key로 다시 보낼 수 있다. 자세한 동작은 [Outbound rate limit](MANAGED-EXECUTION.md#outbound-rate-limit).

provider가 429·503 같은 상태로 "지금은 안 된다"고 답할 때 job이 스스로 재시도하게 하려면 그 integration에만 `retry`를 더한다. 예: `"retry":{"statuses":[429,503],"honor_retry_after":true}`. `statuses`는 425·429·503 중 서로 다른 값이고(처리하지 않았다고 알리는 상태만 허용), 나열한 상태를 받은 호출은 성공이 아니라 재시도 가능 실패(`WIRE.INTEGRATION_RETRY_STATUS`)로 기록되어 같은 `Idempotency-Key`로 다시 보낸다. 횟수와 대기는 `job_policies`의 `max_attempts`와 `backoff`이고, provider의 `Retry-After`(초 또는 HTTP-date, 300초에서 자름)는 그 대기를 늘리기만 한다. 응답이 유실된 호출은 계속 `UNKNOWN`이다. 설정하지 않은 integration은 동작이 같고, MySQL/MariaDB에서는 `INTEGRATION_RETRY_UNSUPPORTED`로 시작을 거절한다. 자세한 동작은 [제공자 응답 상태로 재시도](MANAGED-EXECUTION.md#제공자-응답-상태로-재시도-retry).

운영 환경에서는 마이그레이션 역할과 서버 실행 역할을 나눈다. `migrate_database_url_env`를 추가하고 `aip service provision`으로 인프라 테이블을 미리 만든다. 서버 역할에 줄 권한은 [DB 역할 분리와 최소 권한](DATABASE-ROLES.md)에 있다. 생략하면 역할 하나가 둘 다 맡으며 그 역할은 앱 schema의 소유자다.

DB 연결 문자열은 설정의 환경 변수로 전달한다. 서비스는 `.env`를 자동으로 읽지 않는다. PostgreSQL URI와 keyword DSN(`host=... user=... dbname=...`)은 같은 adapter 계열로 판정한다. MySQL/MariaDB URL을 PostgreSQL runtime 또는 migration DSN과 섞으면 연결 전에 `DB_ADAPTER_MISMATCH`로 거절한다. 지원하지 않는 URI 방식이나 해석할 수 없는 keyword DSN은 `DB_CONFIG`이며 오류에 연결 문자열·비밀번호를 포함하지 않는다. 이는 연결 방식의 사전 검증이며 실제 DB 접속·권한·TLS·schema 확인을 대신하지 않는다. 원격 DB는 `sslmode=require`와 인증서·호스트명 검증이 필요하다. 사설 DB CA는 `database_ca_file`로 설정하며 설정 파일 기준 상대 경로와 최대 64KiB 인증서 PEM만 허용한다. 공개 JWKS 파일을 사용할 때는 `{"kind":"file","path":"./jwks.json"}`이며 역시 설정 파일 기준 경로다.

listener는 loopback HTTP에 한정된다. 외부 HTTPS는 reverse proxy를 구성한다. `allowed_origins`는 정규화된 정확한 HTTPS origin 또는 로컬 HTTP origin만 받는다. 알려지지 않은 설정 키는 오류다. 토큰·개인키·실제 DB 비밀번호를 설정 예제나 로그에 남기지 않는다.

## 기본 한도와 자주 만나는 함정

흩어져 있는 기본값과, 독립 구현에서 처음 막혔던 점을 한 곳에 모았다. 값은 서비스 설정(`service.json`)에서 바꾸고, 자세한 의미는 각 항목의 링크를 따른다.

### 기본 한도

| 한도 | 기본값 | 설정 | 초과하면 |
| --- | --- | --- | --- |
| HTTP 연결(프로세스별) | 64 | `limits.connections` | `WIRE.SERVER_BUSY` |
| 동기 worker 동시 실행 | 4 | `limits.workers` | `WIRE.WORKER_BUSY` |
| 한 principal의 동기 worker 동시 실행 | 2 | `limits.per_principal_workers` | `WIRE.WORKER_BUSY` |
| durable job 동시 실행 | 2 | `limits.jobs`(또는 `job_pools`) | 큐에서 기다린다 |
| principal당 활성 job | 100 | 고정 | `WIRE.QUOTA_EXCEEDED` |
| principal당 결과를 가진 job(실행 중이거나 24시간 안에 끝난 것) | 10,000 | `limits.jobs_retained`(최대 10,000,000, [작업 보존과 처리량](MANAGED-EXECUTION.md#작업-보존과-처리량)) | `WIRE.QUOTA_EXCEEDED` |
| 실시간 연결, 한 principal | 전체 32(`realtime.max_connections`), principal당 4 | `limits.per_principal_realtime` | `WIRE.SERVER_BUSY` |
| 업로드·object 전송 | 4, principal당 2 | `limits.uploads`, `limits.per_principal_uploads` | `WIRE.OBJECT_CAPACITY` |
| 인바운드 요청 속도 | principal·route class별 **분당 600회** | `rate_limit`(`null`이면 끔) | `429 WIRE.RATE_LIMITED`와 `Retry-After` |
| DB pool | 16 | `db_pool.max_size` | 대기 후 거부 |
| 읽기 확장 한 호출의 ctx 호출 | 64 | 고정 | `WIRE.CALL_LIMIT` |
| 쓰기 확장 한 호출의 ctx 호출 | 20 | `limits.write_calls`(1 이상 200 이하) | `WIRE.CALL_LIMIT`, `cause` `ctx.apply.call_limit` |
| durable job 한 attempt의 ctx 호출 | 64 | `limits.job_calls`(1 이상 2000 이하) | `WIRE.COST_EXCEEDED` |
| job 시도 횟수 | 3(최대 10), 사이 대기 1초에서 두 배씩 최대 30초 | `job_policies[].max_attempts` | `FAILED` |

연결·동시 실행 슬롯·DB pool처럼 프로세스별로 적용되는 한도는 instance가 늘면 합계가 늘어난다. 인바운드 요청 속도 한도는 같은 PostgreSQL 배포의 instance 사이에서 principal·route class별 데이터베이스 창을 공유하므로 instance 수로 늘어나지 않는다. 인바운드 `rate_limit`은 outbound integration 한도(`workers.integrations[].rate_limit`)와 독립이다. 설정 항목의 전체 모양은 [서버 인프라](INFRASTRUCTURE.md#기본값과-서버-설정), 읽기·쓰기 확장의 호출 수는 [확장 ABI](EXTENSION-ABI.md)를 본다.

### 확장 호출 한 번의 지연 구조

확장 호출마다 새 Node 또는 Python worker 프로세스를 띄우고 끝나면 없앤다. 호출자 사이에 모듈 전역 상태가 넘어가지 않게 하려는 **격리 요구**라서 worker를 호출 사이에 재사용하지 않는다. 한 호출의 지연(개발 머신 macOS arm64, Node 26.9, Python 3.14, 부하가 있는 상태의 중앙값, `python3 tools/measure_worker_boot.py`)은 거의 전부 런타임 부팅이다.

| 구간 | 시간 | 설명 |
| --- | --- | --- |
| Node 런타임 기본 부팅(`node -e ''`) | 약 100 ms | worker 부트스트랩(`worker.mjs`)을 더해도 약 102 ms. 우리 코드가 더하는 시간은 몇 ms다 |
| Python 기본 부팅 | 약 26 ms | worker 부트스트랩이 약 69 ms. 차이 대부분이 `import asyncio`(약 67 ms)다 |
| 샌드박스(`sandbox-exec`) | 약 5 ms(Node), 약 10 ms(Python) | 격리는 지연의 작은 부분이다 |

서버는 읽기 확장(`/extension`)에서 worker를 DB 사전 조회(`now()`, 배포 fence)보다 **먼저** 띄워 둘을 겹친다. 쓰기 확장은 멱등 key 확인 뒤에 띄우는데, 그 확인은 몇 ms라 앞당겨도 얻는 시간이 작고 재생 응답일 때 worker를 버려야 해서 하지 않았다. `node --no-experimental-fetch` 같은 부팅 단축 flag는 Node 26에서 거부되어(실제로 worker가 뜨지 않는다) 쓰지 못했다. 안전하게 더 줄일 방법은 호출 **전에** 미리 띄워 두는 대기용 worker 풀뿐인데, 호출에 배정되기 전까지 어떤 호출자의 상태도 갖지 않게 만들 수 있지만 프로세스 수와 메모리(`limits.workers`와의 관계)를 정해야 해서 운영자 결정 사항으로 남겼다. 지연이 중요한 경로는 읽기 확장 대신 선언 읽기·집계로 풀면 worker를 아예 거치지 않는다.

### 함정 1: ctx 오류를 잡아 업무 거절로 바꾸면 `WIRE.EXTENSION_ERROR`가 된다

쓰기 확장에서 `ctx.data.apply`·`read`·`create`가 한 번 거부되면(권한, 선언하지 않은 `access`, 충돌 등) 그 transaction은 이미 무효다. 확장이 그 오류를 `catch`로 잡고 `throw ctx.reject("OUT_OF_STOCK", ...)`로 바꾸거나 정상 값을 돌려줘도 호출자는 업무 거절이 아니라 `WIRE.EXTENSION_ERROR`를 받는다(첫 거부가 원인이다). 업무 거절로 가장하지 못하게 한 서버 규칙이다.

```js
// 잘못: apply가 거부된 뒤 거절로 바꿔 던지면 EXTENSION_ERROR가 된다
try { await ctx.data.apply("Item", "take", [input.id]); }
catch { throw ctx.reject("OUT_OF_STOCK", "재고가 없습니다"); }

// 바른 방법: ctx를 부르기 전에 업무 조건을 읽어 판단해 거절한다
const { rows } = await ctx.data.read({ read: "Item", select: ["qty"], filter: [{ field: "id", op: "eq", value: input.id }] });
if (rows[0].qty < 1) throw ctx.reject("OUT_OF_STOCK", "재고가 없습니다");
await ctx.data.apply("Item", "take", [input.id]);
```

충돌(`WIRE.CONFLICT`)이나 중복(`WIRE.ALREADY_EXISTS`)은 잡지 않고 그대로 내보내면 서버가 그 코드로 호출자에게 돌려준다. 호출자가 어떤 거부였는지는 서버 로그의 `cause`와 개발 모드 응답(`developer_diagnostics`)으로 본다([확장 실패의 원인](MANAGED-EXECUTION.md#확장-실패의-원인)). durable job은 호스트가 소유한 거절을 `catch`로 삼켜도 run 전체를 끝낸다. 업무 거절은 [`ctx.reject`](MANAGED-EXECUTION.md#업무-거절-ctxreject)의 규칙을 따른다.

### 함정 2: 웹훅 수신 응답의 모양은 고정이다

`webhooks`로 받은 요청의 응답은 처리 결과가 아니라 **접수 영수증**이다. job은 응답 뒤에 따로 돈다. 응답을 handler가 정할 수 없다.

| 결과 | 상태 | 본문 |
| --- | --- | --- |
| 접수(처음 받은 delivery) | `202` | `{"ok":true,"id":"<job run id>","state":"QUEUED"}` |
| 같은 delivery의 재전송 | `202` | 같은 `id`(job이 하나로 수렴한다) |
| 서명 실패, 허용 시간 초과 | `401` | `{"ok":false,"code":"WIRE.SIGNATURE_INVALID"}`, `WIRE.SIGNATURE_EXPIRED` |
| 같은 `webhook-id`에 다른 본문 | `409` | `WIRE.IDEMPOTENCY_MISMATCH` |
| 형식·입력 오류, 본문 상한 초과, quota 초과 | `400`, `413`, `429` | `WIRE.BAD_VALUE` 등 |
| DB·주체·배포 문제 | `503` | `Retry-After` 포함 |

`state`는 접수 시점의 job 상태다(재전송이면 그 시점의 현재 상태일 수 있다). 처리 결과가 필요하면 job 상태 조회나 업무 데이터에서 읽는다. provider가 응답 본문을 요구하면 AIP 앞의 proxy에서 맞춘다. 근거: `spikes/spike-v6-transport/tests/triggers.rs`, 설명은 [웹훅 수신](MANAGED-EXECUTION.md#스케줄과-웹훅-수신).

### 함정 3: 확장의 `access`는 실행할 때만 검사되었다

선언하지 않은 `access`로 `ctx.data.*`를 부르면 첫 요청이 `WIRE.EXTENSION_ERROR`(`cause: ctx.<op>.access_not_declared`)로 끝난다. `aip service preflight FILE --config service.json`은 worker 디렉터리의 모듈을 읽어, 함수 본문에 문자열 상수로 쓴 `ctx.data.read({ read: "X" })`, `ctx.data.apply("R", "t", ...)`, `ctx.data.create("R", ...)`가 정의의 `access`에 없으면 `EXTENSION_ACCESS_UNDECLARED` **경고**를 낸다. 확실한 호출만 보고한다. 이름을 변수로 만들거나 헬퍼 함수에서 부르는 호출, 주석과 문자열 안의 글은 보지 않으므로 경고가 없다는 말이 모든 호출이 선언되었다는 뜻은 아니다. 읽기 확장은 `access read.X`를 하나라도 선언했을 때만 목록 밖 읽기를 거부하므로 그때만 검사한다.

## 초기 배포와 호출

저장소 루트에서 다음 순서로 실행한다. 아래 예시는 인증 제공자와 DB 연결 환경 변수를 구성한 뒤 사용한다.

```sh
cargo build -p aip-cli
./target/debug/aip service check app.aip
./target/debug/aip service init app.aip --config service.json
./target/debug/aip service principal --config service.json bind --subject user-42 --actor 42
./target/debug/aip service gen app.aip --wire decimal --out app.binding.ts
./target/debug/aip service serve app.aip --config service.json
```

`service check`는 정의의 문법·의미를 검사하며 초기화 대상은 선택하지 않는다. PostgreSQL 관리형 신규 스키마 초기화까지 사전 검사하려면 `aip service check app.aip --for-postgres-init`을 사용한다. DB에 연결하지 않고 `service init`과 같은 PostgreSQL DDL 생성 검사를 실행하므로, `default database` 선언은 `EXTERNAL_DEFAULT_REQUIRED`로 거절된다. 외부 PostgreSQL 스키마는 `adopt-external` 경로에서 실제 DB 기본값을 확인한다. 이 옵션은 MySQL 초기화 검사가 아니다.

actor 행은 실제 앱의 사용자 데이터가 먼저 존재해야 한다. `bind`는 이미 존재하는 actor와 제공자 subject를 연결한다. 같은 subject의 actor 재배정은 거부한다. `revoke --subject user-42`는 연결을 비활성화하고 해당 시각까지 발급한 토큰을 무효화한다. 같은 actor를 다시 활성화해도 폐기 토큰은 살아나지 않는다. 폐기와 같은 초에 발급한 토큰도 제외하므로 다음 초 이후 새 토큰을 사용한다. 없는 subject의 폐기는 `PRINCIPAL_NOT_FOUND`로 실패한다. `bind --not-before <epoch seconds>`로 기준을 높일 수 있고, 기준을 낮추지는 못한다.

SDK는 `npm install --offline <aip-sdk.tgz>`로 별도 소비자에 설치한다. `connect(baseUrl, accessToken, generatedBinding)`는 기존 typed transport·캐시·미확정 쓰기 복구를 사용한다. `wire` 설정과 binding 생성의 `--wire`를 맞춘다. 배포의 wire는 최초 연결 시 영속 고정하며 이후 설정만 바꿔 전환하지 않는다. 이 제한은 멱등 principal namespace가 바뀌어 이미 커밋한 쓰기가 재실행되는 것을 막는다.

PostgreSQL 읽기의 선언 기한이 2초 이하이면 해당 읽기 트랜잭션에서만 `jit=off`를 설정한다. 복잡한 행 정책이 한 행 조회에도 LLVM 함수 수백 개를 만들 수 있어 짧은 응답 예산을 컴파일에 쓰지 않도록 한다. `SET LOCAL`이라 성공·오류 뒤 연결의 기존 설정으로 돌아가고, 더 긴 읽기는 운영자가 정한 JIT 설정을 따른다. 읽기 전용·행 정책·statement timeout은 유지한다. [PostgreSQL의 JIT 적용 기준](https://www.postgresql.org/docs/17/jit-decision.html)과 같은 짧은 질의의 컴파일 비용을 고려한 실행 설정이다.

### 인증이 거절될 때: 같은 응답, 다른 원인 (FINAL-16)

토큰이 있는데 검증되지 않으면 호출은 익명으로 낮아지지 않고 거절된다. 호출자가 받는 응답은 원인과 상관없이 같다: `WIRE.UNAUTHENTICATED`("토큰 검증 실패"), 만료만 `WIRE.TOKEN_EXPIRED`다. 서명·issuer·audience·모르는 키·바인딩 여부를 응답에서 가려야 위조 토큰을 만드는 쪽이 어느 검사에서 막혔는지 알 수 없다. 원인은 서버가 두 곳에 남긴다.

- **서버 로그(항상).** 요청당 한 줄의 JSON 로그에 `cause`가 붙는다: `{"event":"request","requestId":"req_...","route":"read","status":200,"code":"WIRE.UNAUTHENTICATED","cause":"auth.principal_unbound","ms":3}`. 신고에 적힌 `x-request-id`로 줄을 찾는다. 토큰 값, issuer 문자열, subject는 로그에 없고 분류 코드만 있다.
- **개발 모드 응답(선택).** `service.json` **최상위**의 `"developer_diagnostics": true`(`workers` 아래가 아니다)이면 `WIRE.UNAUTHENTICATED` 응답에 `cause`와 정해진 문장 `detail`이 붙는다. 확장 실패의 `cause`·`detail`과 같은 설정이다. 운영 설정에는 켜지 않는다.

| `cause` | 뜻 | 고칠 곳 |
|---|---|---|
| `auth.principal_unbound` | 토큰은 올바르지만 그 issuer·subject에 연결된 principal이 없다 | `aip service principal bind --subject <sub> --actor <id>` |
| `auth.principal_revoked` | 연결된 principal이 `revoke`로 비활성이다 | 운영자가 다시 `bind`한다 |
| `auth.token_revoked` | 토큰이 principal의 `not-before`(폐기·`bind --not-before`) 이전에 발급됐다 | 새 토큰을 받는다 |
| `auth.actor_missing` | principal이 가리키는 actor 행이 없다 | actor 행을 만들거나 다시 `bind`한다 |
| `auth.bad_signature` | JWKS의 해당 `kid` 키로 서명이 맞지 않는다 | 토큰을 발급한 키와 `auth.jwks`가 같은 쌍인지 확인한다 |
| `auth.unknown_kid` | 토큰의 `kid`가 JWKS에 없다(키 회전, 다른 발급자) | `auth.jwks`와 발급자를 확인한다 |
| `auth.issuer_mismatch` | `iss`가 `auth.issuer`와 다르다 | 설정의 issuer를 토큰과 글자 단위로 맞춘다(끝 슬래시 포함) |
| `auth.audience_mismatch` | `aud`에 `auth.audience`가 없다 | 발급 쪽 audience 설정 |
| `auth.algorithm`, `auth.token_type`, `auth.kid_missing`, `auth.header_rejected` | 헤더가 프로필(RS256, `typ=at+jwt`, `kid` 있음, `jku`·`jwk`·`x5u`·`x5c`·`crit`·`zip`·`cty` 없음)과 다르다 | 발급 쪽 토큰 형식 |
| `auth.claims_invalid`, `auth.claim_missing`, `auth.not_yet_valid` | `sub`·`iat`·`exp`가 프로필 밖이거나(수명 1~900초, `iat`가 미래) 필수 claim이 없거나 `nbf`가 미래다 | 발급 쪽 claim과 시계 |
| `auth.malformed` | JWT 모양이 아니다(빈 값, 크기 초과, 헤더 해독 불가) | 호출하는 쪽이 `Bearer` 뒤에 토큰만 보내는지 |
| `auth.expired` | 토큰이 만료됐다(응답은 `WIRE.TOKEN_EXPIRED`) | 새 토큰 |
| `auth.credential_not_allowed` | 토큰은 올바르거나 없는데, 이 경로의 `auth.route_policies`가 그 credential 종류(또는 credential 없음)를 허용하지 않는다. 호출자에게는 위와 같은 `WIRE.UNAUTHENTICATED`이고 어떤 종류가 허용되는지 알려 주지 않는다 | `auth.route_policies`의 `credentials`·`anonymous`, [IDP-RUNBOOK](IDP-RUNBOOK.md#경로별-credential-정책-authroute_policies) |
| `auth.email_unverified`, `auth.provision_claims` | 자동 provisioning을 켠 서비스에서 `email_verified`가 true가 아니거나 username·email claim이 없거나 모양이 틀리다 | IdP claim 설정 |

**바인딩되지 않은 subject는 `/capabilities`도 거절한다.** 의도된 동작이다. AIP는 서명이 맞는 토큰만으로 호출자를 정하지 않고 서버 DB의 `bind`가 정한 actor로만 호출자를 정한다(토큰의 role이나 actor id는 권한이 아니다). 그래서 `bind`하기 전의 사용자는 `/read`·`/apply`·`/capabilities` 어디서든 `WIRE.UNAUTHENTICATED`이고, 서명이 맞다고 익명으로 낮춰 주지도 않는다. 토큰이 없는 `/capabilities`는 별개의 거절이다("capability 탐색은 검증된 세션이 필요함"): 이 경로는 익명을 받지 않는다. 가입 직후 사용자의 첫 호출이 실패한다면 먼저 `bind`했는지, 앱이 가입 시 `bind`를 부르는지(또는 `auth.provisioning`을 쓰는지)를 확인한다.

재현·회귀: `product/tests/final16-set2-gaps.test.mjs`(실제 서비스, 토큰 9종 × `/capabilities`·`/read` × 운영·개발 모드).

### 상태 확인 probe

`GET /health`와 `GET /ready`는 인증 없이 응답한다(HEAD도 허용). load balancer·Kubernetes probe에 쓴다.

| 경로 | 200 조건 | 503 조건 |
|---|---|---|
| `/health` | listener가 요청을 처리함. DB를 확인하지 않음 | 없음 |
| `/ready` | pool에서 DB 연결을 얻고, 저장된 배포 digest가 이 process의 정의와 같음 | `WIRE.DB_UNAVAILABLE`, 다른 배포가 migration한 뒤의 `WIRE.DEPLOYMENT_CHANGED` |

응답은 `cache-control: no-store`이며 digest·버전·DB 주소·오류 원문을 포함하지 않는다. readiness 검사는 2초로 제한한다. 인증 없는 probe가 요청 pool을 고갈시키지 않도록 process당 동시에 하나의 readiness 검사만 DB 연결을 사용한다. 검사가 진행 중일 때 들어온 probe는 줄을 서지 않고 직전 응답(최대 10초 전까지)을 바로 돌려받으므로 probe flood가 load balancer의 probe를 막지 못한다. 한가할 때는 매번 새로 검사한다. 공개 proxy에 두지 않고 내부 listener에서만 probe를 열려면 proxy에서 `/health`·`/ready` 경로를 외부로 노출하지 않는다. probe 경로는 webhook 경로로 설정할 수 없다. readiness가 worker 확장 import나 외부 provider 연결까지 보증하지는 않는다.

### 종료(graceful shutdown, FINAL-06)

`aip service serve`는 SIGTERM이나 Ctrl-C를 받으면 바로 끊지 않고 제한 시간 안에서 비운다(drain). 순서와 보장은 다음과 같다.

1. `/ready`가 503 `{"ok":false,"status":"draining"}`로 바뀐다. `/health`는 계속 200이다(프로세스는 살아 있다).
2. 새 연결 수락을 멈춘다. 이미 커널 대기열에 있던 연결은 받아서 처리하고, 아직 한 바이트도 보내지 않은 연결은 바로 닫는다.
3. 새 job을 claim하지 않고 schedule·outbox·message 발사도 멈춘다(PostgreSQL과 MySQL 모두). 이미 시작한 job은 계속 돈다.
4. 이미 시작한 요청은 끝까지 처리한다. 요청 하나의 상한은 원래 5초이므로 한 번 시작한 요청은 대부분 그 안에 끝난다. 실행 중인 job은 자기 deadline까지 걸릴 수 있어 아래 제한 시간이 상한이다.
5. 장기 SSE·WebSocket·Socket.IO 연결은 즉시 닫는다. SSE는 `: close: server shutdown` 주석 줄 뒤에 끝나고, WebSocket·Socket.IO는 close code 1001(going away)이다. 클라이언트는 마지막 cursor로 다른 인스턴스에 다시 연결하면 된다.
6. 제한 시간이 지나도 끝나지 않은 요청과 job은 중단하고 worker process를 정리한 뒤 DB pool을 닫고 프로세스가 끝난다.

제한 시간은 `limits.shutdown_grace_ms`(기본 15000, 0이면 바로 중단, 최대 300000)이다. 오케스트레이터의 강제 종료 시간(Kubernetes `terminationGracePeriodSeconds` 기본 30초)보다 짧게 둔다. 종료 신호가 SIGTERM이나 SIGINT면 그 직전에 `{"event":"stop_cause","cause":"SIGTERM"}` 줄이 남아, 서비스가 스스로 멈춘 것이 아니라 밖에서 신호를 받았음을 구분할 수 있다. drain 상태와 결과는 stderr JSON 줄 `shutdown_draining`(남은 요청 수, job loop 수, 제한 시간)과 `shutdown_complete`(`drained`, 중단한 요청·job loop 수, 걸린 시간)로 남는다. 연결이 하나도 없으면 바로 끝난다.

정상 종료와 비정상 종료의 보장 범위는 다르다.

| | 정상 종료(SIGTERM, 제한 시간 안) | 제한 시간 초과 | 비정상 종료(SIGKILL, crash, 전원 차단) |
|---|---|---|---|
| 진행 중 요청 | 끝까지 처리하고 응답을 보낸다 | 연결이 끊긴다. 클라이언트는 응답을 받지 못한다 | 연결이 끊긴다 |
| 쓰기 요청 | 응답과 커밋이 일치한다 | 커밋됐는지 알 수 없다. 같은 key로 다시 보내면 한 번만 적용된다(`WIRE.COMMIT_UNKNOWN` 계약 그대로) | 같다 |
| 실행 중 job | 끝나고 정산된다 | run은 RUNNING·lease를 쥔 채 남고 worker process는 정리된다. lease(30초)가 끝나면 다른 인스턴스가 다음 attempt로 인수한다 | lease가 끝나면 다른 인스턴스가 인수한다. Linux bubblewrap worker는 `--die-with-parent`로 같이 끝나지만, 다른 격리 모드의 worker process가 남는지는 이 문서의 보장이 아니다 |
| 외부 효과 | 완료한 효과는 journal에 확정된다 | journal에 의도만 있고 결과가 없는 효과는 인수한 attempt가 기존 journal 규칙대로 다룬다(재시도 가능한 것만 다시 보내고, 불확실한 것은 `WIRE.EFFECT_UNKNOWN`으로 남는다) | 같다 |

이 설계는 외부 효과를 정확히 한 번 실행한다고 주장하지 않는다. 같은 effect key의 journal이 중복을 막고, 응답을 받지 못한 호출은 provider가 같은 key를 지원할 때만 안전하게 다시 보낼 수 있다. 중단된 job의 attempt는 crash와 똑같이 소모된다(`max_attempts`를 넘기면 `attempts_exhausted`). 배포 때문에 잦게 중단되는 긴 job은 attempt 수를 넉넉히 두거나 제한 시간을 job 길이에 맞춘다. 인수는 lease가 끝난 뒤이므로 중단된 job의 지연은 최대 lease 시간(30초)이다.

Redis를 TLS로 연결하려면 `workers.redis.uri_env`의 값을 `rediss://` 주소로 두고, 사설 CA는 `workers.redis.tls_ca_file`(설정 파일 기준 상대 경로, 최대 64KiB PEM)로 준다. 인증서와 호스트명을 항상 검증하며 끌 수 없다(`#insecure`는 `REDIS_CAPABILITY_CONFIG`). CA를 읽을 수 없으면 `REDIS_CA_IO`, 신뢰할 수 없는 인증서·호스트명 불일치·연결 실패는 listening 전에 `REDIS_CAPABILITY_UNAVAILABLE`이다. 평문으로 내려가지 않는다. 선택형 Mongo/Redis read adapter 상태는 MySQL `service serve`의 `listening` JSON과 `POST /capabilities`의 infrastructure catalog에서 확인한다. `configured:false, status:"unavailable"`은 해당 adapter가 설정되지 않았음을 뜻하며 서비스 전체를 unready로 만들지 않는다. 설정된 adapter의 연결/readiness 실패는 listening 전에 startup 오류로 반환된다. 전체 probe 의미는 위 `/ready` 계약 그대로다.

### 서비스 주체와 trigger

스케줄과 webhook은 요청 사용자가 없으므로 운영자가 별도 subject를 bind해 서비스 주체로 쓴다. 예: `aip service principal --config service.json bind --subject svc-scheduler --actor 9000`. 이 주체의 actor에 필요한 행 정책·`allow` 권한만 주고, 사용자 subject와 공유하지 않는다. 설정 형식과 실행 경계는 [관리형 execution의 스케줄과 웹훅 수신](MANAGED-EXECUTION.md#스케줄과-웹훅-수신)을 따른다.

## 변경 배포와 기존 데이터 이관

```sh
./target/debug/aip service migrate next.aip --config service.json
./target/debug/aip service migrate next.aip --config service.json --apply <reviewed-plan-digest>
```

첫 명령은 읽기 전용 계획이다. 변경 분류·SQL·데이터 영향을 검토하고 반환된 digest를 적용 명령에 전달한다. 필요한 경우 `--migration migration.json`을 양쪽에 똑같이 전달한다. backfill/convert는 [마이그레이션 계약](../crates/aip-migrate/README.md)의 정형 JSON만 받으며 임의 SQL은 받지 않는다. 적용 실패는 DDL·데이터·저널을 같은 트랜잭션에서 되돌린다. 커밋 응답이 불명확하면 같은 digest를 재시도해 최신 저널과 catalog로 확인한다.

요청의 실제 SQL 연결은 배포 shared advisory lock을 유지한다. 마이그레이션은 같은 키의 exclusive lock을 사용하므로 진행 중 요청과 직렬화한다. 적용 뒤 이전 정의를 가진 listener는 `WIRE.DEPLOYMENT_CHANGED`로 작업을 거부한다. 새 정의로 서버를 재시작하고 생성 binding을 갱신한다. 구버전 클라이언트를 동시에 지원하는 프로토콜은 이번 구현에 포함하지 않는다.

### 정의 변경의 지원 범위와 거부 범위 (PostgreSQL 17)

`aip service preflight FILE --config service.json --live`는 `migrate`가 만들 계획(digest, 단계 수, 차단 여부)을 읽기 전용으로 미리 보여 주고, `migrate`의 digest와 같다. 아래 표는 실제 PostgreSQL 17과 공식 CLI로 시험한 결과다(`crates/aip-cli/tests/migration_scenarios.rs`, `crates/aip-migrate/tests`).

| 변경 | 처리 | 거부·실패 코드 |
|---|---|---|
| nullable 필드 추가 | 검토 후 적용, 기존 행은 NULL | |
| required 필드 추가 | `--migration`의 `backfill` 값을 검토해야 적용된다. 값이 없으면 계획이 `blocked` | 적용 시 `MIGRATION_BLOCKED` |
| 필드 타입 변경 | `--migration`의 `convert`를 명시해야 적용된다. 변환 불가 행이 있으면 적용 전체가 되돌아간다 | 변환 없음: `blocked`, 값 실패: `MIGRATION_FAILED` |
| 필드·resource 삭제 | Destructive로 분류되고 검토가 필요하다. AIP가 만든 table만 지운다. 데이터는 돌아오지 않으므로 먼저 백업한다 | |
| Text 길이·enum·unique 추가 | 데이터베이스 CHECK·index로 적용. 기존 행이 어기면 DDL과 저널이 함께 되돌아가고, 데이터를 고친 뒤 같은 digest로 다시 적용된다 | `MIGRATION_FAILED` |
| 정원(`limit`) 추가 | 기존 행이 어기면 계획 단계에서 `blocked` | |
| Int·Decimal 범위 추가 | 새 쓰기에 적용되는 계약이다. 데이터베이스 제약이 아니므로 이미 범위를 벗어난 행은 남고 계획도 막지 않는다(검토 대상). `aip service preflight --live`가 새 범위 밖에 있는 기존 행 수를 읽기 전용(`statement_timeout` 3초)으로 세어 `RANGE_EXISTING_ROWS` 경고로 알린다. 너무 커서 3초 안에 못 세면 `outOfRange: null`이다 | |
| actor 변경 | 계획이 `blocked`(적용 시 `MIGRATION_BLOCKED`) | |
| principal의 actor 재배정 | 거부 | `PRINCIPAL_CONFLICT` |
| 임의 SQL, down migration | 받지 않는다. 되돌림은 백업 복원이다 | |

같은 digest를 다시 적용하면 저널이 판정한다(`alreadyApplied: true`, 아무것도 다시 실행하지 않음). PostgreSQL의 승인 적용, wire 고정, 외부/기존 prototype 채택, 제한된 청크 backfill 시작·step은 기존 직렬화 잠금 이후의 최신 journal·marker·receipt를 보도록 트랜잭션 격리 수준을 명시적으로 READ COMMITTED로 고정한다. DSN이나 세션의 기본 REPEATABLE READ가 잠금 대기 이전 snapshot을 남기지 않는다. 읽기 전용 계획 및 상태 snapshot은 기존 REPEATABLE READ를 유지한다. 응답이 유실됐거나 커밋 결과를 모를 때 쓰는 절차다. 계획을 검토한 뒤 DB가 바뀌었으면 `PLAN_CHANGED`로 거부되므로 계획을 다시 만든다. 적용이 도중에 실패하면 DDL, 데이터, 저널이 한 트랜잭션이라 모두 되돌아가고, 같은 정의를 시작하면 이전 배포 그대로다.

**버전 공존.** 적용된 뒤 이전 정의의 서버는 `/ready`가 503(`WIRE.DEPLOYMENT_CHANGED`)이 되고 요청도 같은 코드로 거부한다(`/health`는 200). 이전 정의를 새 schema에서 시작하면 `WIRE.SCHEMA_MISMATCH`로 끝난다. 새 서버는 이전 SDK가 보낸 계약 지문을 `WIRE.CONTRACT_MISMATCH`로 거부하고 데이터를 돌려주지 않는다. 이전 SDK와 새 서버를 함께 받는 경로는 `compat-plan` manifest의 좁은 범위(기존 operation을 그대로 두고 읽기 operation·durable job만 더한 쌍)뿐이고 [계약 버전 공존(OPS-01)](#계약-버전-공존ops-01)에 있다.

**롤백.** 되돌림은 변경 전에 받은 백업의 복원이다([릴리스 업그레이드와 롤백](#릴리스-업그레이드와-롤백)의 `pg_dump`와 복원 절차를 정의 변경에도 똑같이 쓴다). 복원하면 이전 정의가 다시 시작되고 같은 정의는 같은 계약 지문을 내므로 이전 SDK도 다시 동작한다. 백업 이후의 쓰기는 함께 사라진다. 시험은 앱 schema 하나를 `pg_dump -n`으로 받고 복원하는 경우이며, 인프라 schema(`aip_infra_<52hex>`)는 위 절차대로 함께 받아야 한다(이 시험은 인프라 table이 없는 배포다).

지원하지 않는 것: 두 정의가 한 schema를 동시에 쓰는 무중단 이행, 자동 역방향 이행, MySQL의 정의 이행(MySQL은 `adopt-external`로 기존 업무 DB를 채택하는 경로뿐이다), 대형 table의 lock 시간 보장(`large_backfill`은 측정용 ignore 시험이다).

### 기존 nullable Int의 제한된 청크 backfill (OPS-03 v1)

먼저 기존 `migrate`로 소유 PostgreSQL schema를 nullable 필드까지 확장한 다음 새 정의를 기동한다. 현재 정의와 migration 역할을 사용하여 다음을 실행한다.

```sh
aip service backfill-plan expanded.aip --config service.json --resource Member --field score --value 7 --max-rows 100
# phase=provision인 경우 정확한 progress schema DDL 검토 및 인프라 승인 (job 생성 없음)
aip service backfill-start expanded.aip --config service.json --resource Member --field score --value 7 --max-rows 100 --apply <provision-digest>
# phase=execution인 실제 sidecar generation의 별도 계획/승인
aip service backfill-plan expanded.aip --config service.json --resource Member --field score --value 7 --max-rows 100
aip service backfill-start expanded.aip --config service.json --resource Member --field score --value 7 --max-rows 100 --apply <execution-digest>
aip service backfill-step expanded.aip --config service.json --apply <execution-digest> --step-key batch-0001
aip service backfill-status expanded.aip --config service.json --apply <execution-digest> --step-key batch-0001
```

이미 안전하게 provision된 경우 첫 승인은 생략된다. execution digest는 실제 sidecar OID와 PostgreSQL 생성 무작위 UUID generation에 묶인다. progress schema를 분실하면 이전 execution digest/key로 복구하거나 재실행할 수 없다. 원본 영수증 복구를 검토하고 별도 새 generation 계획/승인을 해야 한다. 반환된 영수증을 확인하고 실제 다음 batch에 새 고유 key를 사용한다. 동일 key 재시도 시 동일 `--max-rows`(생략이면 승인 상한)를 사용한다. 커밋 응답 유실 시 우선 status, 같은 key replay로 판정한다. `remainingNullsObserved:false`나 0행 결과가 완료 증명은 아니다. 늦은 NULL 쓰기를 정리·재탐색한 뒤 기존 `migrate contract.aip` 계획과 승인으로 NOT NULL 적용을 결정한다. 일반 SQL DML과 shared runtime 요청을 허용하되, migration/start와 배타인 shared advisory lock 및 2초 lock/5초 statement/15초 step 한도가 적용된다. 기존 AIP 정의 fingerprint fence와 보안 정책은 변경되지 않는다.

지원 대상/제약과 영수증 형식은 [마이그레이션 계약](../crates/aip-migrate/README.md#제한된-운영자용-nullable-int-청크-backfill-ops-03-v1)를 참고한다. 이 제한된 경로는 일반 batch conversion, dual-version AIP 호환 window, 장시간 대형 fixture/성능을 대체하지 않는다. 자동 역변환이나 cleanup을 하지 않는다. 백업/보관 정책에는 반환되는 private `progressSchema`도 포함하되 runtime 역할에 권한을 주지 않는다. 논리 dump/복구로 namespace나 table OID가 바뀌면 기존 진행 기록을 자동 채택하지 않으며 별도 복구 검토가 필요하다.

현재 prototype의 구조 지문 marker가 있는 schema는 다음처럼 명시적으로 이관한다.

```sh
./target/debug/aip service adopt app.aip --config service.json
./target/debug/aip service adopt app.aip --config service.json --apply <reviewed-plan-digest>
```

먼저 기존 prototype을 중지한다. 기존 앱 행과 커밋된 멱등 결과는 유지하고 제품 저널·principal 연결을 만든다. 정의의 DDL과 기존 catalog marker가 다르면 이관을 거부한다. 원래 marker에는 정책 본문이 없으므로 제출한 정의의 execution digest가 새 정책 정본이다. 개발 토큰은 이관하지 않는다. 이전 wire와 같은 제품 설정을 사용한다. 구조 지문 없는 구형 marker나 임의 운영 schema를 자동으로 채택하지 않는다.

## 릴리스 업그레이드와 롤백

새 실행 파일로 바꿀 때는 정의 변경이 없어도 AIP가 만든 schema(durable job, 인프라 테이블)가 달라질 수 있다. 아래 순서를 따른다. 이 순서는 `product/tools/upgrade-drill.mjs`로 이전 릴리스의 실제 binary가 만든 schema를 새 binary로 올리고 되돌리는 것까지 실행해 확인했다([릴리스 게이트](RELEASE-GATE.md)).

1. 서비스를 중지하고 백업한다. 앱 schema와 인프라 schema를 함께 받는다. 인프라 schema 이름은 `aip_infra_` 뒤에 앱 schema 이름의 SHA-256 앞 52자를 붙인 것이다(`printf %s aip_my_app | shasum -a 256 | cut -c1-52`).

   ```sh
   pg_dump -Fc --no-owner --schema aip_my_app --schema aip_infra_<52hex> --file pre-upgrade.dump "$AIP_DATABASE_URL"
   ```

2. 새 binary로 계획을 보고 digest를 적용한다. 계획에는 DROP·TRUNCATE·DELETE가 없어야 하고 `blocked`가 `false`여야 한다. 적용은 저널에 한 행을 더한다.

   ```sh
   ./aip service migrate app.aip --config service.json
   ./aip service migrate app.aip --config service.json --apply <reviewed-plan-digest>
   ./aip service provision --config service.json
   ```

3. 서비스를 시작하고 `/ready`가 200인지 확인한다. 이전 binary가 쓴 행, 멱등 기록, 끝난 job은 그대로 읽힌다.

**적용 전에는 새 binary가 이전 schema를 서빙하지 않는다.** 계획을 적용하지 않고 `serve`를 시작하면 `WIRE.SCHEMA_MISMATCH`로 끝난다. 일부만 올라간 상태로 요청을 받는 일이 없다.

**롤백은 이전 binary로 되돌리는 것만으로 되지 않는다.** 업그레이드를 적용한 schema에 이전 binary를 시작하면 같은 `WIRE.SCHEMA_MISMATCH`로 끝난다(역방향 migration은 없다). 되돌릴 때는 1번의 백업을 복원한다.

```sh
psql "$AIP_DATABASE_URL" -c 'DROP SCHEMA aip_my_app CASCADE' -c 'DROP SCHEMA aip_infra_<52hex> CASCADE'
pg_restore --no-owner --dbname "$AIP_DATABASE_URL" pre-upgrade.dump
```

복원하면 백업 이후 커밋된 쓰기도 사라진다. 클라이언트가 같은 키로 다시 보내면 새 쓰기로 실행되므로(멱등 기록도 함께 되돌아간다) 업그레이드 뒤 트래픽을 받았다면 롤백 전에 그 쓰기를 별도로 확인한다. 이전 binary와 새 schema를 섞어 쓰는 구성은 지원하지 않는다.

2026-12-23 [RC31 app-package drill](https://github.com/winterholic/Application-Intent-Protocol/actions/runs/51270011602/job/158372294396) (`d55d1bb93ab454ea32329a04e129662ad705ca86`)에서 실제 PostgreSQL migration 후 row/idempotency 보존, 이전 정의 거부, pre-upgrade dump 복원 후 이전 package read/idempotency 성공을 다시 확인했다. 이 결과는 전용 DB의 package/schema 복구 시험이다. 실제 운영 복원 전에 서비스 정지, 대상 DB/schema와 복원 가능한 백업 확인, 백업 이후 쓰기·외부 효과 대사 및 별도 운영 승인 필요. 이전 릴리스 binary 전체 upgrade gate, MySQL 운영 복구, RPO/RTO 보장은 별도다.

## 업무 감사 기록

배포 schema로 시작한 서버(`aip service run`)는 commit된 전이마다, 그리고 새로 만들어진 행마다 감사 행을 하나 남긴다. 정의에 따로 쓸 것은 없다. 전이 UPDATE와 같은 SQL 문장에서 기록하므로 전이가 rollback되면 감사 행도 없고, 감사 기록이 실패하면 전이도 commit되지 않는다. Hibernate Envers·django-auditlog·PaperTrail이 엔티티 변경을 남기는 것과 같은 역할이다.

| 열 | 뜻 |
|---|---|
| `recorded_at` | 전이 transaction 시각 |
| `actor_id` | 전이를 실행한 주체의 actor. job은 job 주체, schedule·webhook은 서비스 주체 |
| `via` | `apply`(호출자 `/apply`), `extension`(쓰기 확장 `ctx.data.apply`), `job`(durable job `ctx.data.apply`), `operator`(운영자 유지보수 명령: `aip service rekey`, `backfill-start`·`backfill-step`) |
| `trace_id` | 그 변경을 만든 요청이나 job의 W3C trace id(32자리 소문자 16진수). 호출자가 유효한 `traceparent`를 하나 보냈으면 그 trace id, 아니면 서버가 요청마다 시작한 trace다(잘못되거나 둘 이상인 헤더는 믿지 않는다). durable job은 enqueue한 요청의 trace를 이어받는다. 같은 id가 요청 로그 줄의 `traceId`와 OTLP span의 `traceId`이므로 span에서 감사 행으로, 감사 행에서 span으로 id 하나로 건너간다. 이 열이 생기기 전에 쓴 행은 `NULL`이다(PostgreSQL과 MySQL 모두 `aip service provision`·adopt 재실행이 열을 추가하며, 서버는 열이 없고 테이블을 바꿀 권한도 없으면 시작을 거부한다) |
| `operator` | `via = operator` 행만 있다. `AIP_OPERATOR`(없으면 로그인 이름)가 선언한 운영자 이름이다. 선언은 인증이 아니므로 DB가 인증한 역할은 `after.dbRole`에 함께 남는다. 이 행들은 `actor_id`와 `target_id`가 `NULL`이다(운영자는 응용의 주체가 아니고 행 하나를 바꾸지 않는다) |
| `request_key` | `apply`는 호출자의 멱등 key, `job`은 `<run id>:<effect key>`로 `aip_effects`와 조인된다. `extension`은 그 쓰기 확장을 실행한 `/apply`의 멱등 key다(PostgreSQL. 이전에는 비어 있었다) |
| `resource`, `transition`, `target_id` | 바뀐 행 하나 |
| 생성 행 | `transition`이 `$create`이고 `before`는 JSON `null`, `after`는 새 행의 모든 필드다(암호화 필드는 값 대신 `$encrypted` 표지와 키 버전만). `/apply`의 create·묶음·compose, 쓰기 확장과 job의 `ctx.data.create`, 내부 upsert의 삽입이 같은 문장에서 기록하고, 거절·rollback·키 충돌로 삽입되지 않은 행은 기록하지 않는다. `id` 열이 없는 비공개 관계 테이블 행은 대상 이름이 없어 기록하지 않는다. MySQL 어댑터(기존 업무 DB 채택 배포의 create)도 같은 형태로 기록한다. 삽입과 정책 검사를 통과한 뒤 같은 transaction의 `aip_audit`에 쓰므로 거절·rollback된 create는 행도 감사 행도 없다. 암호화 필드는 설정 여부만 `$encrypted` 표지로 남기고 `keyVersion`은 `null`이다. MySQL에는 내부 upsert 삽입 경로가 없고 전이 효과가 만든 행(`create` 효과)은 PostgreSQL과 같이 기록하지 않는다. 근거 테스트는 `crates/aip-service/tests/mysql_write_http.rs`의 `mysql_created_rows_are_audited_and_refused_or_rolled_back_creates_are_not`다 |
| `before`, `after` | 전이의 `to`가 바꾸는 필드만 `{필드: 값}`으로. 다른 필드는 남기지 않는다 |

테이블은 배포 schema가 아니라 서버가 시작할 때 만드는 infra schema(`aip_infra_<hash>.aip_audit`)에 있어 기존 배포를 migrate하지 않아도 된다. `UPDATE`는 trigger가 거부한다. 보존 기한 정리는 운영자가 `DELETE`로 한다. 이 trigger는 실수 방지이지 변조 방지가 아니다. 테이블 소유 role은 trigger를 끄거나 행을 지울 수 있으므로, 규제 감사에는 서비스 실행 role과 소유 role을 나누고 외부 보관소로 복제한다. `target_id`와 Ref 값은 내부 bigint id이며 `wire: decimal` 같은 API 표현으로 바꾸지 않는다. 멱등 재생, 안 보이는 대상, 일부 대상 실패로 전체가 취소된 bulk는 아무것도 바꾸지 않았으므로 기록하지 않는다. 전이의 선언 효과(`update`·`create` 효과가 바꾼 다른 행, `notify` outbox 행)는 따로 기록하지 않는다. 호출자가 쓰는 조회 API는 없다. 운영자는 CLI로 읽는다. 근거 테스트는 `spikes/spike-v6-transport/tests/audit.rs`와 `crates/aip-service/tests/audit_cli.rs`다.

```sh
aip service audit --config service.json list --resource Order --target-id 11   # 한 행의 이력
aip service audit --config service.json list --actor 2 --since 2026-10-01T00:00:00Z --limit 100
aip service audit --config service.json list --request-key 'k-1'               # 멱등 key 또는 <run id>:<effect key>
aip service audit --config service.json list --before-id 3411                  # 이전 쪽의 nextBeforeId부터 이어서
```


필터는 `--resource`, `--target-id`, `--actor`, `--via apply|extension|job|operator`, `--trace-id`, `--request-key`, `--subject`, `--since`(RFC 3339), `--before-id`이고 모두 AND다. 최신 id 순이며 `--limit`은 1~500(기본 50)이다. 출력은 `{"ok":true,"audit":[{id, recordedAt, actorId, via, requestKey, resource, transition, targetId, before, after, subjectId, delegationId, traceId, operator}],"nextBeforeId":다음 쪽이 있으면 그 커서, 없으면 null}`이다. 읽기 전용이고 DB 접근 권한이 있는 운영자 도구라 호출자 인증이 없으며, 값이 bind 매개변수로만 들어가 SQL을 조립하지 않는다. 서버가 한 번도 시작되지 않아 테이블이 없으면 `AUDIT_UNAVAILABLE`, 필터 값이 틀리면 `BAD_AUDIT_QUERY`다.

#### 운영자 유지보수 쓰기의 감사와 trace(SEC-11)

`aip service rekey`와 `backfill-start`·`backfill-step`은 요청 밖에서 migration role로 돌지만 감사에 남는다. `rekey`는 실행 전에 `$rekey.begin`, 끝난 뒤(실패해도) `$rekey.end` 행을 쓴다. 시작 행을 쓸 수 없으면(테이블은 있는데 운영자 열이 없다) 배포를 건드리지 않고 `AUDIT_FAILED`로 멈춘다. `backfill`은 provisioning(`$backfill.provision`), 실행 시작(`$backfill.start`, 이미 시작된 같은 승인 재실행은 기록하지 않는다), 각 chunk(`$backfill.step`, `request_key`는 step key, 영수증 재생은 기록하지 않는다)를 데이터를 바꾸는 같은 transaction에서 기록한다. rollback된 chunk는 감사 행도 없다. `after`에는 개수·digest·scope 종류만 있고 키, 비밀, 행 값은 없다. 명령의 trace id는 환경 변수 `TRACEPARENT`가 유효하면 그것, 아니면 새로 만든 id이고 `rekey` 출력의 `traceId`로 나온다. 감사 테이블이 아직 없는 배포(서버가 한 번도 시작되지 않았고 `provision`도 안 한 배포)에서는 기록할 곳이 없으므로 명령이 그대로 실행되고 `rekey` 출력은 `"audited": false`다. MySQL은 `rekey`와 `backfill`을 지원하지 않으므로 운영자 행이 없다. MySQL의 감사 행은 요청·job의 `trace_id`만 갖는다. 근거 테스트: `spikes/spike-v6-transport/tests/audit_trace.rs`, `crates/aip-cli/tests/operator_audit_cli.rs`, `product/tests/encryption-served.test.mjs`(rekey), MySQL `mysql_audit_rows_carry_the_trace_of_the_request_that_wrote_them`와 `mysql_audit_table_made_before_the_trace_column_gains_it_on_adopt`.

#### 위임 접근(SEC-07)

관리자가 사용자 대신 일할 때를 위한 서버 소유 grant다. 요청은 계속 로그인한 관리자(grantee)의 정책으로 실행되고 grant는 권한을 더하지 않는다. 대신 (1) 대상을 밝힌 요청은 grantee·subject·audience·resource·operation이 정확히 맞는 유효한 grant가 있어야 하고, (2) 운영자가 `require`로 표시한 전이·create는 대상 없는 요청을 거절하며, (3) 감사 행이 원래 행위자와 대상을 함께 남긴다. grant는 운영자만 만든다(migration role). 어떤 요청 경로도 grant를 만들거나 늘리지 못하므로 위임을 다시 위임할 수 없다.

```bash
aip service delegation --config service.json enable      # 위임 테이블과 감사 컬럼 설치. 서버를 다시 시작해야 켜짐
aip service delegation --config service.json grant --grantee 1 --subject 42 --audience apply --resource Order --operation pay --valid-for-secs 3600
aip service delegation --config service.json require --resource Order --operation refund   # 위임 없이는 refund 불가
aip service delegation --config service.json revoke --id 7
aip service delegation --config service.json list
aip service audit --config service.json list --subject 42
```

audience는 `apply`(전이·create·묶음·compose), `read`(operation `$read`), `extension`(확장 호출과 확장이 하는 각 전이), `job`(resource `$job`, operation은 job 이름)이다. 요청은 `x-aip-on-behalf-of: <subject>` 헤더로 대상을 밝힌다(TypeScript `onBehalfOf(subject, fetch)`, Python `Client(..., on_behalf_of=subject)`). 헤더가 있는 요청이 실패하는 이유는 모두 같은 `WIRE.FORBIDDEN`이라 대상 존재 여부를 오류 차이로 알아낼 수 없다. 유효 기간은 최대 30일이다. 해제는 grant 행을 쥔 transaction이 끝난 뒤 다음 transaction부터 적용되고, 큐에 있는 job은 lease마다 그리고 효과마다 같은 grant를 다시 확인해 해제·만료 시 효과 없이 실패한다. 브라우저 origin에는 이 헤더를 허용하지 않는다(CORS). 행 소유 범위(선택): 기본은 위임받은 사람(grantee)의 정책이 데이터 범위의 전부이고 대상은 감사 귀속과 기한에만 쓰인다. 운영자가 `aip service delegation --config service.json owner --resource Order --operation pay --field member`로 전이(또는 `$create`)를 소유 필드에 묶으면 위임 쓰기는 그 필드가 대상 본인을 가리키는 행만 바꾸거나 만든다. 선택된 행 중 하나라도 대상의 것이 아니면, 이미 닫힌 행이어도 같은 `WIRE.FORBIDDEN`이고 아무것도 바뀌지 않는다. 필드는 actor resource를 가리키는 참조(또는 actor 자신의 `id`)여야 하며 `--remove`로 풀 수 있다. 서버는 요청마다 이 표를 읽는다. 읽기(`$read`)에는 소유 범위가 적용되지 않는다. 한계: MySQL 어댑터는 위임을 지원하지 않아 헤더를 `WIRE.FORBIDDEN`으로 거절한다. 설계와 위협 모델은 `plan-docs/decisions/SEC-07-delegated-access-2026-12-26-claude.md`다.

#### 본인 확인·동의·export·erase(SEC-13, SEC-14)

PostgreSQL 전용이다. `service.json`의 `privacy`에 쓰는 기능만 켜진다. 설정이 없으면 이 route는 없는 경로다. MySQL 배포에서 설정하면 서버가 `PRIVACY_UNSUPPORTED`로 시작을 거부한다. 이 기능은 응용이 자기 정책을 구현하는 메커니즘이며 법적 준수를 주장하지 않는다.

```json
{"privacy":{
  "verification":{"purposes":{"contact_email":{"ttl_secs":600,"max_attempts":5,"resend_floor_secs":60,"code_digits":6}},
                   "delivery":{"url":"https://mail-gateway.internal/aip","secret_env":"AIP_DELIVERY_SECRET","timeout_ms":3000,"max_attempts":5}},
  "consent":{"purposes":{"marketing":{"versions":["v1","v2"]}}},
  "export":{"ttl_secs":86400,"reads":[{"name":"orders","query":{"read":"Order","select":["id","paid"]}}]},
  "erase":{"resources":[{"resource":"Order","owner_field":"member","disposition":"delete"}]}
}}
```

```bash
aip service privacy --config service.json enable                         # 테이블과 audit 마스킹 열/trigger 설치(migration 역할). 이후 서버 재시작
aip service privacy --config service.json account-state --actor 7 --state SUSPENDED --reason "abuse report"
aip service privacy --config service.json deliveries --limit 50           # 코드·목적지는 보이지 않음
aip service privacy --config service.json resolve-delivery --id 9 [--abandon]   # 결과를 모르는(UNKNOWN) 전달을 재시도/포기
aip service privacy --config service.json erase-status --request 3
aip service privacy --config service.json erase-retry --request 3         # DONE이 아닌 target만 다시 실행
aip service privacy --config service.json purge
```

- 게이트웨이는 Standard Webhooks 서명(`webhook-id`, `webhook-timestamp`, `webhook-signature`)을 `secret_env` 값으로 검증하고 `webhook-id`로 중복을 걸러야 한다. 본문은 `{id, kind:"verification", purpose, target, code, generation, expiresInSecs}`이다. 호출 중 연결이 끊겨 결과를 모르면 전달은 `UNKNOWN`으로 남고 자동 재전송하지 않는다.
- 사용자 route: `/verify/start`, `/verify/confirm`, `/verify/status`, `/privacy/consent`, `/privacy/consents`, `/privacy/export`, `/privacy/export/get`, `/privacy/erase`, `/privacy/erase/status`. 모두 로그인한 본인에게만 동작하고 `x-aip-on-behalf-of`는 `WIRE.FORBIDDEN`이다. SDK는 TypeScript `client.privacy`(`verify`, `consent`, `exportData`, `getExport`, `erase`, `eraseStatus`)와 Python `client.privacy`(`verify_start`, `verify_confirm`, `consent_give` ...)다.
- export는 계정당 DB 시각 기준 만료되지 않은 artifact를 최대 3개 보유한다. 동시 요청은 데이터 읽기를 마친 뒤 동일 계정 lock 아래에서 만료되지 않은 수를 다시 검사하고 저장하므로, 마지막 슬롯을 넘는 요청은 `WIRE.RATE_LIMITED`로 거부되며 artifact나 성공 metadata를 남기지 않는다. 만료 즉시 슬롯을 사용할 수 있고 purge 완료를 기다릴 필요는 없다. 계정 lock에 의존하는 수명주기 트랜잭션은 세션 기본 격리 수준과 무관하게 명시적인 READ COMMITTED를 사용하여 lock 대기 전 snapshot으로 폐쇄 여부나 quota를 판정하지 않는다.
- 동일 경로 시간: `/verify/start`와 `/verify/confirm`은 목적지가 이미 다른 계정 것이든, 재전송 하한 안이든, 코드가 틀리거나 잠겼든 같은 문장을 실행하고(저장은 savepoint 안에서 되돌림) 응답을 `min_response_ms`(기본 150, 최대 2000) 전에는 돌려주지 않는다. 시간으로 계정·연락처 존재를 구분할 수 없음은 `privacy_http`의 시간 측정이 확인한다. Linux CI의 전용 단계가 다른 시험과 따로, 세 경로를 라운드마다 섞어 200회씩 재고(`AIP_TIMING_ROUNDS`), 경로 쌍마다 중앙값 차이가 `max(12ms, 가장 느린 경로의 35%)` 안에 있고 그 차이의 99% bootstrap 구간도 같은 범위 안에 있어야 통과시킨다. 같은 단계의 음성 대조군은 실제 서버의 한 경로만 80ms 느리게 만들어(commit 때 도는 trigger, 제품 코드 변경 없음) 같은 측정이 잡아내는지, 느림을 걷어내면 다시 통과하는지 확인한다. 중앙값·p90·구간은 `sec13-timing-evidence-<run id>` artifact와 step summary에 남는다. 낮은 값은 이 방어를 줄이므로 0은 시험에서만 쓴다. 이 측정은 한 러너에서 서버와 DB가 같은 머신일 때의 결과이며, 원격 호출자가 네트워크 지터 속에서 볼 수 있는 차이의 상한을 보장하지는 않는다(결정: `plan-docs/decisions/SEC-13-timing-delivery-2026-12-26-claude.md`).
- 전달 게이트웨이 참조 구현과 증명: 시험의 게이트웨이는 위 서명을 검증한 뒤 코드를 SMTP로 Mailpit에 넘기고, 시험은 Mailpit API로 사서함에서 코드를 읽어 `/verify/confirm`을 통과시킨다. 릴레이가 거절하면 게이트웨이는 502를 답하고 전달은 `UNKNOWN`으로 남는다(`resolve-delivery`로 재시도). 실제 메일·SMS 제공자는 쓰지 않았으므로 제공자별 도달성·지연·재시도 동작은 이 증명의 범위 밖이다.
- 동의 요구(선택): `aip service privacy --config service.json require-consent --resource Order --operation pay --purpose marketing [--version v2] [--remove]`. 선언한 전이(또는 `$create`)는 쓰기 transaction 안에서 행위 계정의 마지막 동의 사건이 `GIVE`(`--version`이면 그 버전)일 때만 실행되고, 아니면 `WIRE.CONSENT_REQUIRED`이며 아무것도 바뀌지 않는다. 철회는 다음 쓰기부터 보인다. 위임 요청, actor 없는 요청, 서비스 principal(job·schedule), 동의 기록 읽기 실패는 모두 거절된다. 읽기는 걸지 않는다. 정의 언어의 정책 술어가 아니라 운영자 설정이므로 정의·fingerprint·생성 바인딩은 바뀌지 않는다(결정: `plan-docs/decisions/SEC-14-consent-gate-2026-12-26-claude.md`).
- 외부 object store: erase의 `objects` target은 계정의 소유 prefix를 지운다. local 저장소는 소유 namespace의 기존 quota lock을 나열 전부터 삭제 완료까지 보유하며 객체와 정확히 생성된 UUID staging만 지운다. 활성 업로드가 lock을 쥐고 있으면 삭제 완료로 보고하지 않고 기존 `WIRE.ERASE_OBJECTS_FAILED`로 FAILED를 유지하여 `erase-retry`가 처리한다. S3·GCS(HMAC)는 prefix를 나열해 객체를 지우고 원장에 있는 미완료 multipart를 중단한다. 이미 발급한 서명 업로드가 만료되지 않았으면 `WIRE.ERASE_UPLOADS_IN_FLIGHT`로 FAILED를 유지하고 만료 뒤 `erase-retry`가 끝낸다. 저장소를 못 찾는데 원장에 객체가 있으면 `WIRE.ERASE_EXTERNAL_OBJECTS_UNSUPPORTED`, 삭제 호출 실패는 `WIRE.ERASE_OBJECTS_FAILED`다. S3는 없는 키 삭제에도 성공(204)을 주므로 삭제 개수는 나열한 키 수다. 실제 MinIO 시험은 `scripts/test-minio-object-storage.sh`의 `pg-minio-erase`다.
- DB 보호: 동의 기록의 DELETE·TRUNCATE는 trigger가 `aip.privacy_erase=on`이고 그 계정의 열린 erase 요청이 있을 때만 허용하고, 감사 마스킹과 동의 삭제는 SECURITY DEFINER 함수가 한다. `aip service privacy enable`을 다시 실행해야 하고(서버는 함수가 없으면 시작을 거부), 역할 구성은 `DATABASE-ROLES.md`에 있다.
- erase는 target별로 실행되고 응답의 `complete`가 true일 때만 모든 target이 DONE이다. 진행 중 job, 참조 제약, 외부 object store 원장이 있으면 해당 target이 FAILED로 남고 안정적인 `WIRE.ERASE_*` 코드를 준다. 계정은 요청 및 모든 target을 기록하는 같은 트랜잭션에서 CLOSED(복구 불가)되고 기존에 연결된 principal들을 폐기한다. 물리 삭제 순서와 운영자 재시도는 그대로이며, 이전 버전이 기록한 미완료 요청도 재시도 시작 전에 논리 폐쇄한다. 기존 native write 및 durable grant의 principal row lock은 폐쇄 이전에 커밋하거나 이후 거부되는 순서를 보장한다. 동일 계정의 검증·동의·내보내기 기록도 폐쇄와 직렬화한다. local 객체 sweep의 namespace lock은 해당 sweep 자체를 보호한다. 이미 승인되었으나 아직 외부에서 수행 중인 provider/worker 효과, 새 principal 연결, 복수 issuer/subject의 모든 저장소 namespace(같은 사람이 연결되지 않은 actor를 여러 개 가진 경우 actor마다 따로 실행해야 하며 서비스는 병합하지 않는다: [ACCOUNTS](ACCOUNTS.md#한-사람의-여러-로그인-운영자가-연결한다)), 기존 미완료 요청의 이미 DONE target 재검사, 동시 물리 sweep 전체에 대한 quiescence 보장은 별도 미수용 경계다. 감사 로그는 사건 뼈대만 남기고 스냅샷과 삭제 대상의 actor/subject를 지운다. 백업·로그·외부 시스템 복제본은 범위 밖이다.

### 자동 tenant 격리(SEC-02)

PostgreSQL과 MySQL을 지원한다. 정의의 정책을 바꾸지 않고, 운영자가 선언한 tenant 경계를 데이터베이스에서 강제한다. PostgreSQL은 행 수준 보안(RLS), MySQL은 RLS가 없어 어댑터가 만드는 SQL이 항상 거치는 engine view에 같은 조건을 넣는다(아래 MySQL 항목). 선언이 없으면 동작은 이전과 같다.

```json
{"tenancy":{
  "root":"Org",
  "membership":{"resource":"Membership","actor":"user","tenant":"org","active":"active"},
  "scoped":{"Note":"org","Tag":"org"},
  "global":["Org","User"]
}}
```

```bash
aip service tenancy --config service.json enable    # RLS 정책·owner 불변 trigger 설치(migration 역할). 이후 서버 재시작
aip service tenancy --config service.json status    # 설치 여부와 runtime 역할이 정책에 묶이는지
aip service tenancy --config service.json disable
```

- 모든 resource는 `scoped`(owner 필드 하나가 root를 가리킴) 또는 `global` 중 정확히 하나다. 분류에 빠졌거나, owner가 둘이거나, global이 scoped를 참조하거나, `membership`에 `unique actor,tenant`가 없으면 `enable`이 `BAD_TENANCY`로 거절한다.
- 호출자는 `x-aip-tenant`(TypeScript `withTenant(tenant, fetch)`, Python `connect(..., tenant=)`)로 활성 tenant를 밝힌다. 헤더는 의도일 뿐이다. 서버가 그 행위자의 활성 membership을 확인하고, 없음·알 수 없음·폐기·타인은 모두 한 가지 `WIRE.TENANT_FORBIDDEN`이다. 헤더가 없으면 활성 tenant가 없어 scoped 행은 읽기·쓰기 모두 보이지 않는다. tenancy 선언이 없는 서버에 헤더를 보내면 무시하지 않고 `WIRE.TENANT_UNSUPPORTED`다.
- 같은 transaction 안에서도 membership 폐기는 다음 문장부터 적용된다(정책이 문장마다 membership을 조회한다). 멱등 key와 receipt는 tenant별이라 한 tenant의 응답이 다른 tenant로 재생되지 않는다.
- 서버는 `rolsuper` 또는 `rolbypassrls` 역할, 정책이 없거나 설치 뒤 바뀐 정책이면 시작을 거부한다. 그래서 `DATABASE-ROLES.md`의 runtime 역할로만 서빙할 수 있다.
- MySQL: `aip service tenancy enable`(migration 계정)이 scoped resource의 view를 `WHERE owner = 활성 tenant AND 활성 membership ... WITH CASCADED CHECK OPTION`으로 바꾸고 `aip_tenant()`·`aip_actor()` 함수와 설치 seal을 만든다. 서버는 연결을 내줄 때마다 요청의 tenant와 actor를 세션 변수로 싣고, 변수가 없으면 scoped 행은 하나도 보이지 않는다. 다른 tenant로 옮기거나 심는 INSERT/UPDATE는 view가 거절하고 `WIRE.TENANT_FORBIDDEN`이다. runtime 계정에는 AIP schema의 `EXECUTE`와 `SHOW VIEW`가 필요하고(없으면 시작 거부, 부족한 권한을 알려 줌), 시작할 때 설치된 view·함수가 선언과 같은지 seal로 확인한다. `status`/`disable`도 같은 명령이다. 외부 채택(`external_mapping`)한 MySQL 배포에만 쓸 수 있다. MySQL의 일반 SELECT는 transaction 시작 시점의 snapshot이라 membership 폐기는 읽기에서는 다음 요청부터, 잠금 읽기와 쓰기에서는 다음 문장부터 보인다. 자기 자신을 가리키는 scoped 참조는 view 안의 하위 조회로 검사할 수 없어(MySQL 1093) 계획 단계의 존재 검사가 같은 view를 읽어 tenant 안에서 해석한다.
- durable job, 관리 파일, event stream, 메시지(`/jobs/*`, `/files/*`, `/events/read`·`/events/head`, `/messages/*`)는 PostgreSQL과 MySQL 모두 tenant에 묶인다. 이 저장소는 모두 principal의 owner 문자열로 행을 구분하므로, 활성 tenant가 있으면 owner에 tenant가 붙어(`<owner>|tenant=<id>|actor=<id>`) 한 tenant에서 만든 job·파일·event·메시지는 다른 tenant나 tenant 없는 요청에서 이름을 알아도 `WIRE.NOT_FOUND`다. job은 만들어진 tenant의 fence 안에서 실행되어(owner에서 tenant와 actor를 복원) `ctx.data`가 그 tenant의 행만 보고 쓰며, 멤버십이 폐기되면 같은 job이 더는 볼 수 있는 행이 없다. 같은 idempotency key도 tenant마다 별개 요청이다. 이 문자열은 tenancy를 켠 뒤 만든 행에만 붙는다. tenancy를 켜기 전의 job·파일은 tenant 없는 요청에서만 보인다.
- 나머지 경로도 같은 방식으로 tenant에 묶인다(PostgreSQL). 요청마다 `x-aip-tenant`를 확인하는 것은 같고, 오래 사는 연결은 도중에도 membership을 다시 묻는다.
  - `/objects/*`, `/rag/*`, `/privacy/*`: 객체 key·RAG corpus 문서·job은 활성 tenant가 붙은 owner에 속한다. 한 tenant에서 올린 객체나 색인한 문서는 다른 tenant나 tenant 없는 요청에서 `WIRE.NOT_FOUND`·검색 결과 없음이다. 작업 중 membership이 폐기되면 결과를 돌려주지 않고 `WIRE.TENANT_FORBIDDEN`이다.
  - `/events/subscribe`·`/events/socket`(WebSocket)·socket.io: 헤더로, 또는 WebSocket 인증 프레임 `{"type":"auth","token":...,"tenant":...}`·socket.io CONNECT 인증 `{token, tenant}`로 tenant를 정한다. 연결은 한 tenant에 묶이고, 구독 중 membership이 폐기되면 이유(`WIRE.TENANT_FORBIDDEN`)와 함께 끝난다. `/operation/stream`도 같다.
  - 파일 mount: 관리 파일은 tenant owner에 속하므로 다른 tenant의 파일 URL은 `WIRE.NOT_FOUND`다.
  - 개인정보 요청(`/privacy/export`·`/privacy/erase`)은 계정 단위다. 내보내기는 계정이 지금 활성 member인 tenant마다 scoped resource를 읽어 `export.tenants.<id>.<resource>`에 담고, 읽을 수 없던 tenant는 `unreachableTenants`에 적는다. `/privacy/export/get`은 그 시점에 membership이 남은 tenant만 돌려준다. 삭제는 tenant마다 target(`tenant:<id>:resource:<R>`, `tenant:<id>:jobs|files|objects`)을 따로 만들고, 계정이 더는 member가 아닌 tenant의 target은 지운 것으로 보고하지 않고 `WIRE.ERASE_TENANT_UNREACHABLE`로 FAILED 처리한다. runtime 역할에 privacy 함수의 `EXECUTE`가 있어야 한다.
  - 시간·webhook·outbox·message trigger는 설정에 `tenant`를 쓴다(예: `{"name":"nightly-sweep","operation":"sweep","cron":"0 3 * * *","principal":"svc-scheduler","tenant":"1"}`). 실행할 때마다 서비스 principal이 그 tenant의 활성 member인지 확인하고, 아니면 실행하지 않는다(실패 닫힘). 실행은 그 tenant의 fence와 owner 안에서 일어난다. tenancy가 켜져 있으면 모든 trigger에 유효한 `tenant`가 있어야 시작하고, 꺼져 있으면 `tenant`를 쓴 trigger가 있을 때 시작을 거절한다. outbox 행은 그 행을 만든 원본 행이 handler의 tenant에서 보일 때만 그 handler로 간다.
- MySQL에서는 이 어댑터가 제공하지 않는 경로(`/objects/*`, `/rag/*`, `/privacy/*`, 파일 mount, 정적 mount, 실시간 구독, `/operation/stream`)는 tenancy와 상관없이 기존의 어댑터 거절을 그대로 돌려준다(`WIRE.TENANT_UNSUPPORTED`가 아니다). MySQL에서도 jobs·파일·event·메시지와 시간·webhook·outbox·message trigger는 tenant에 묶인다. tenant id는 정수와 UUID(소문자 36자)를 지원하며, 헤더가 형식에 맞지 않으면 `WIRE.BAD_REQUEST`다.
- 지원하지 않는 조합: Mongo/Redis capability. tenant가 필요 없는 서버(tenancy 선언 없음)에 `x-aip-tenant`를 보내면 무시하지 않고 `WIRE.TENANT_UNSUPPORTED`다. 설계: `plan-docs/decisions/SEC-02-tenant-surfaces-2026-12-27-claude.md`.
- 한계: GUC(`aip.tenant`)는 SQL을 직접 실행할 수 있는 역할이면 바꿀 수 있다. 이 격리가 막는 것은 응용 경로의 버그와 cross-tenant 요청이며, runtime 역할을 쥔 공격자의 임의 SQL은 아니다. 업무 unique 제약은 tenant 컬럼을 포함해야 tenant 간 충돌이 없다. membership 자체를 바꾸는 정책은 응용 책임이고, 검증기는 `allow true`인 membership create와 `active`를 뒤집는 전이만 거절한다. 설계: `plan-docs/decisions/SEC-02-tenant-isolation-2026-12-26-claude.md`.

### 요청 한도 정책(SEC-12)

기본 `rate_limit`은 principal·route class별 슬라이딩 창이다. `rate_policies`는 그 위에 tenant·전체·action·비용 한도를 더한다. PostgreSQL과 MySQL을 지원하며 모든 서버 instance가 같은 창을 쓴다. PostgreSQL은 `aip service provision` 뒤 `<schema>_infra.aip_rate_limits`가, MySQL은 migration 계정의 `adopt-external --apply` 뒤 meta schema의 `aip_rate_limits`가 있어야 하고(이전 배포는 둘 다 다시 실행해야 새 열이 생긴다), 없으면 시작을 거부한다.

```json
{"rate_limit":{"limit":600,"window_ms":60000},
 "rate_policies":[
  {"name":"tenant-reads","scope":"tenant","routes":["read"],"limit":3000,"window_ms":60000},
  {"name":"close-per-user","scope":"principal","routes":["write"],"actions":["Note.close"],"limit":30,"window_ms":60000},
  {"name":"read-budget","scope":"principal","routes":["read"],"unit":"cost","limit":2000,"window_ms":60000},
  {"name":"extension-global","scope":"global","routes":["extension"],"actions":["Note.closeNow"],"limit":100,"window_ms":60000}]}
```

- `scope`: `principal`(검증된 principal별), `tenant`(활성 tenant별, `tenancy` 설정 필요, tenant 없는 요청은 세지 않음), `global`(배포 전체). `routes`는 route class(`read`, `write`, `extension`, `operation`, `managed`, `session`, `objects`, `messages`, `rag`, `realtime`, `static`, `managed-files`, `other`). 최대 7개.
- `actions`를 쓰면 요청을 검증한 뒤 그 action만 센다. read는 resource(`Note`)나 집계(`Note.total`), apply는 전이(`Note.close`)·`Resource.$create`·`$compose`·`$upsert`, extension과 operation은 이름이다. 묶음(`atomic`)은 단계마다 1을 쓰므로 남은 한도보다 큰 묶음은 통째로 거절되고 아무것도 실행·소모되지 않는다. `actions`를 생략하면 route 전체를 요청당 1로 센다.
- `"unit":"cost"`는 read의 계획 비용 추정값(`budget.cost`와 같은 단위)을 쓴다. 한도는 창당 비용 예산이다. 계획에 실패하는 read는 청구할 비용이 없어 자기 오류를 받는다. 한 요청의 비용이 `limit`보다 크면 창을 건드리지 않고 거절한다.
- 모든 scope는 한 번의 원자적 admission으로 처리되어 하나라도 넘으면 어느 창도 소모하지 않는다. 한도 초과는 `429 WIRE.RATE_LIMITED`와 `Retry-After`, 카운터를 읽지 못하면 닫힌 채 `503 WIRE.DB_UNAVAILABLE`이다. tenant 확인·인증에서 거절된 요청은 admission에 도달하지 않아 창을 쓰지 않는다.
- 범위 밖: 네트워크 계층 DDoS는 reverse proxy의 몫이다. 창은 11개 부분 창(창 길이의 1/10 단위)으로 센 보수적 슬라이딩 창이라 경계에서도 한도의 2배가 아니라 한도를 넘지 않게 거절하며, 오래된 부분 창이 빠질 때까지 최대 한 부분 창만큼 더 오래 막을 수 있다. 설계: `plan-docs/decisions/SEC-12-rate-policies-2026-12-26-claude.md`.

## 계약 버전 공존(OPS-01)

롤링 업그레이드 중에 이전 버전으로 만든 SDK가 새 버전 서비스를, 새 SDK가 이전 서비스를 부르는 구간을 위한 명시적 opt-in이다. 기본은 그대로다. 계약 지문(`x-aip-contract`)이 다르면 모든 요청을 거부한다. 운영자가 승인한 쌍의 공유 동기 read만 양방향으로 답한다. 설계와 위협 모델은 `plan-docs/decisions/OPS-01-contract-version-coexistence-2026-12-26-claude.md`다.

```
aip service compat-plan --old v1.aip --new v2.aip --wire decimal --allow-read existing --allow-read search --out compat.json
# 두 배포의 service.json에 같은 파일을 넣는다
"compatibility": {"manifest": "compat.json"}
```

쌍은 기존 operation이 사실 전체(정책 `allow`, deadline, 구현 포함)까지 똑같고 새 버전은 동기·effect none인 read operation과 durable job만 더한 경우에만 만들어진다. 정책이 다르거나, operation이 빠지거나, stream이나 다른 종류의 operation이 늘었거나, 지문이 안 바뀌었거나, 이름이 두 버전에 공유되지 않으면 `compat-plan`이 `COMPAT_INELIGIBLE`/`COMPAT_PLAN`으로 거부한다. 서비스는 시작할 때 자기 DB marker로 만든 preflight 영수증에 맞춰 manifest를 다시 검증하고, 핀이 고쳐졌거나 배포된 정의가 쌍에 없거나 알 수 없는 항목이 있으면 시작하지 않는다(`COMPAT_CONFIG`).

호출은 SDK의 `connectCompatibilityReads(base, token, binding, {serverFingerprint, serverFactsDigest, allowedOperations})` 또는 Python `connect_compatibility_reads(...)`로 한다(핀은 서버 쪽 서비스의 지문과 `facts_digest`, `allowedOperations`는 manifest의 `allowSharedReads` 전체와 같아야 한다). 서버는 `POST /capabilities {"compatibility":"aip-operation-compatibility/1"}`와 `POST /operation`만 상대 지문으로 받는다. 둘 다 인증, rate admission, rollout gate, 입력 검증, 배포 fence(저장된 marker가 실행 정의와 같아야 함)를 그대로 거치고, 실행은 답하는 서비스의 현재 정책으로 한다. 이전 정책으로 실행하는 경로는 없다. manifest에 올라 있다는 사실은 권한이 아니라서 `allow false`인 operation은 자기 클라이언트에게와 같은 코드로 거부한다. manifest 1에서 `/read`, `/apply`, `/status`, `/extension`, `/operation/stream`, `/jobs/*`, 파일·이벤트·메시지·RAG·객체는 지문이 다르면 기존대로 거부한다(manifest 2는 아래). `x-aip-on-behalf-of`가 붙은 호출은 이 경로로 받지 않는다.

#### 쓰기와 job까지 넓힌 manifest(`aip-operation-compatibility/2`)

같은 쌍이어도 이전 SDK가 새 서비스에 쓰기를 보내거나 job을 넣어야 하는 구간이 있다. manifest 2는 쌍마다 호출을 종류별로 승인한다. 승인한 항목만 받고, 나머지는 `WIRE.COMPAT_UNSUPPORTED`(재시도 never, 아무것도 실행되지 않음)로 거부한다.

```
aip service compat-plan --old v1.aip --new v2.e.ts --wire decimal \
  --allow-resource-read Item --allow-write Item.bump --allow-write 'Item.$create' \
  --allow-write-extension Item.stamp --allow-job slow --allow-read existing --out compat.json
```

- 입력은 다섯 작성 형식(`.aip`, `.e.ts`, `.e.py`, `.h.ts`, `.h.py`) 어느 것이든 되고, 두 파일의 형식이 달라도 된다. 같은 정의는 형식과 무관하게 같은 지문 쌍을 만든다(manifest에 `oldForm`/`newForm`이 적힌다). `--allow-read`만 주고 두 파일이 `.aip`면 예전과 같은 manifest 1을 쓴다.
- 새 버전이 더할 수 있는 것은 동기 effect none read와 durable job뿐이다. 나머지 사실(자원, 정책, transition, 확장, 기존 operation)은 두 버전이 한 글자도 달라서는 안 된다. 그래서 승인할 수 있는 쓰기 동작(`Resource.transition`, `Resource.$create`, `Resource.$upsert`, `Resource.$compose`, 공개 write 확장)과 job은 두 버전에서 같은 선언이다. 새로 더한 job은 상대가 모르므로 승인할 수 없다.
- 승인 단위: `--allow-read`(공유 operation), `--allow-resource-read`(`/read`의 `Resource` 또는 `Resource.aggregate`), `--allow-write`(transition·create·upsert·compose), `--allow-write-extension`, `--allow-job`(`/jobs/enqueue`와 `status`·`result`·`cancel`·`signal`). 묶음(`atomic`)은 모든 단계가 승인 목록에 있을 때만 받는다. 한 단계라도 없으면 통째로 거부한다.
- 이 manifest를 쓰는 서비스는 승인된 상대가 목록 밖 호출을 하면 `WIRE.CONTRACT_MISMATCH` 대신 `WIRE.COMPAT_UNSUPPORTED`를 낸다. 인증이 먼저라서 인증 안 된 호출자는 manifest에 대해 아무것도 알 수 없다. 승인되지 않은 지문, `x-aip-on-behalf-of`가 붙은 호출은 이전과 같다.
- 쓰기는 답하는 서비스의 현재 정의와 정책, 입력 검증, rollout gate, 멱등 journal로 한 번만 실행된다. 같은 `key`는 어느 버전이 보냈든 같은 쓰기라서 새 버전 클라이언트가 다시 보내도 재생(`replayed`)이다. 같은 키로 다른 요청을 보내면 `WIRE.IDEMPOTENCY_MISMATCH`다. job은 답하는 서비스의 계약으로 journal에 기록되고 실행된다.
- SDK: `connectCompatibility(base, token, binding, {serverFingerprint, serverFactsDigest, operations, resourceReads, writes, jobs})`, Python `connect_compatibility(...)`. 목록은 manifest와 같아야 하고(서버 카탈로그와 비교한다), 목록 밖 호출은 요청을 보내기 전에 `WIRE.NOT_EXPOSED`로 거부한다. 쓰기와 enqueue의 `key`는 호출자가 준다. 재시도, 키 이전, 기본 클라이언트로의 대체는 하지 않는다.
- 어댑터: PostgreSQL과 MySQL 모두 같은 manifest와 같은 거부 코드다. MySQL은 서비스가 시작할 때 읽은 정의와 검증한 marker에 manifest를 묶는다(외부 mapping이 더하는 사실은 쌍의 사실에 들어가지 않는다). manifest의 `scope`는 배포가 내는 계약 범위와 같아야 한다. PostgreSQL은 항상 `all-extensions`, MySQL은 worker 쓰기나 job을 켜면 `all-extensions`, worker만 있으면 `extensions`, 없으면 `apply`다. 쌍이 서비스의 실제 지문을 만들지 못하면 서비스는 시작하지 않는다(`COMPAT_CONFIG`).
- 이 설계의 기록: `plan-docs/decisions/OPS-01-writes-jobs-coexistence-2026-12-27-claude.md`.

## 배포 단계 게이트(OPS-11)

운영자가 operation이나 확장을 호출자별로 끄고 켜는 장치다. 게이트는 제한만 한다. 인증, 행 정책, `allow`, 배포 fence, schema digest, 계약 지문 검사는 게이트를 통과한 요청에도 그대로 적용되므로 어떤 flag 값도 정책이 거부하는 요청을 받아들이게 하지 못한다. 문서에 쓰인 것이 없으면 아무것도 막지 않는다. PostgreSQL과 MySQL 어댑터에서 같은 문서와 같은 의미로 동작한다(MySQL은 서비스의 meta schema에 같은 두 테이블을 둔다). 설계와 위협 모델은 `plan-docs/decisions/OPS-11-rollout-gates-2026-12-26-claude.md`다.

```
aip service rollout --config service.json enable                       # 테이블 생성(migration 역할). 서버 설정에 rollout을 넣고 재시작
aip service rollout --config service.json apply --file rollout.json --expect-generation 3 --actor alice --note "beta 10%"
aip service rollout --config service.json rollback --to 2              # 새 generation으로 옛 문서를 반복한다. 기록은 지우지 않는다
aip service rollout --config service.json show [--generation N]
aip service rollout --config service.json history --limit 20
aip service rollout --config service.json status --within-secs 120     # 최근 보고한 인스턴스와 모두 최신 generation인지
```

서비스 설정에는 `"rollout": {"refresh_secs": 5, "max_staleness_secs": 60}`을 넣는다(refresh 1~300초, staleness는 refresh의 2배 이상 3600초 이하). 서버는 시작할 때 테이블과 유효한 최신 generation을 요구하고, 이후 `refresh_secs`마다 최신 행을 읽어 문서를 한 번에 바꾼다.

문서(`aip-rollout/1`):

```json
{"version":"aip-rollout/1",
 "flags":{"beta":{"enabled":true,"percent":10,"allow":[7],"deny":[9]}},
 "gates":{"operation:export":"beta","extension:Order.score":"beta"}}
```

판정 순서는 고정이다. `enabled:false`(kill switch)면 거부, `deny`에 있으면 거부, `allow`에 있으면 허용, 아니면 `sha256(flag, actor id) mod 100 < percent`면 허용이다. 정의되지 않은 flag나 actor가 없는 호출자는 꺼짐이다. `percent`는 기본 100이고 같은 호출자는 어느 인스턴스에서나 같은 쪽에 속한다. 게이트 대상은 `operation:<이름>`(동기, stream, job 투입 포함)과 `extension:<Resource.이름>`(읽기·쓰기 확장)이다. 직접 `/read`와 `/apply` 전이는 대상이 아니다. 문서는 64 KiB, flag 128개, gate 256개, 목록당 actor 256명까지이고, `apply`는 배포된 정의에 없는 대상과 정의되지 않은 flag 참조를 거부한다.

호출자가 받는 코드는 둘이다. `WIRE.FEATURE_DISABLED`(재시도 never)는 운영자가 이 호출자에게 대상을 껐다는 뜻이고 요청은 시작되지 않았다. `WIRE.ROLLOUT_UNAVAILABLE`(재시도 later)는 이 인스턴스가 현재 유효한 generation을 증명하지 못한다는 뜻이다. 후자는 테이블을 `max_staleness_secs` 동안 읽지 못했을 때, 최신 행이 검증이나 digest 검사에 실패했을 때, 최신 generation이 이 프로세스가 적용한 것보다 낮을 때(복원본, 뒤처진 replica, 지워진 행), 같은 generation 번호의 digest가 달라졌을 때(분기된 기록) 게이트가 걸린 대상에만 나온다. 게이트가 없는 대상은 어떤 경우에도 영향이 없다. 시작한 요청은 시작할 때 한 번 판정되고, 이미 큐에 들어간 job은 이후 generation이 회수하지 않는다.

테이블 `aip_rollout_generation`은 append-only다(PostgreSQL은 UPDATE·DELETE·TRUNCATE를 소유자도 거부한다. MySQL은 트리거가 UPDATE·DELETE를 소유자도 거부하고, TRUNCATE·DROP은 런타임 역할에 그 권한을 주지 않는 것으로 막으므로 migration 역할은 이 두 가지를 할 수 있다). 런타임 역할에는 `aip_rollout_generation` SELECT와 `aip_rollout_instances` INSERT·UPDATE만 주면 되고 generation은 쓸 수 없다. `/metrics`는 `aip_rollout_generation`, `aip_rollout_broken`, `aip_rollout_refresh_failures_total`, `aip_rollout_denied_total{reason}`를 낸다. 비밀은 문서에 넣지 않는다.

### 비밀 관리: Vault 호환 provider(SEC-10)

기본은 환경 변수다. `secrets`를 설정하면 지정한 환경 변수 이름의 값을 HashiCorp Vault KV v2(OpenBao도 같은 API)에서 가져온다. 설정 파일에는 계속 변수 이름만 쓰므로(`database_url_env`, `secret_header_env.env`, `oauth2.client_secret_env`, `signing_secret_env`, 모든 `*_env`) 다른 설정은 바꾸지 않는다. 클라우드 KMS 어댑터는 없다.

```json
{"secrets":{
  "provider":{"kind":"vault","addr":"https://vault.internal:8200","mount":"secret","namespace":null,
              "token_env":"AIP_VAULT_TOKEN","timeout_ms":3000,"ca_file":"/etc/aip/vault-ca.pem"},
  "map":{"AIP_DB_URL":{"path":"aip/prod/database","key":"url"},
         "PARTNER_KEY":{"path":"aip/prod/partner","key":"api_key"}}}}
```

```bash
aip service secrets --config service.json check    # 각 이름이 어느 KV 버전으로 해석되는지(값은 출력하지 않음)
```

- 부트스트랩 credential은 provider token 하나이며 `token_env`(환경 변수) 또는 `token_file`(마운트된 비밀 파일) 중 정확히 하나로 준다. token은 `map`에 넣을 수 없다. `addr`는 https여야 하고 loopback 주소만 http를 허용한다. 리다이렉트와 프록시 환경 변수는 따르지 않는다.
- `map`에 있는 이름은 항상 provider 값이 우선이다(같은 이름이 환경에 있어도 무시). 없는 이름은 환경 변수를 그대로 쓴다. 값은 이 프로세스 메모리에만 있고 환경 변수로 다시 쓰지 않으므로 worker(빈 환경에서 시작)와 자식 프로세스가 물려받지 않는다.
- 명령(serve 포함)이 시작할 때 한 번 해석한다. provider에 닿지 못하면 `SECRET_PROVIDER_UNAVAILABLE`, token 거부 또는 권한 없음 `SECRET_PROVIDER_DENIED`, secret·필드 없음 `SECRET_NOT_FOUND`, 응답 형식·값 길이(1~8192바이트) 오류 `SECRET_INVALID`, token 없음 `SECRET_TOKEN_MISSING`으로 시작을 거부한다. 환경 변수 값으로 대체하지 않는다. 하나라도 실패하면 어느 이름도 해석된 채로 남지 않는다. 오류는 값·경로·필드·token을 담지 않고 이름만 알린다.
- rotation: provider에 새 KV 버전을 쓰고 서비스를 다시 시작한다. 다음 시작이 새 값을 쓰고 이전 값은 남지 않는다. 실행 중인 프로세스는 해석한 값을 계속 쓰므로 provider 장애가 실행 중인 요청에 영향을 주지 않고, 장애 중에는 새 프로세스가 시작되지 않는다(이전 프로세스는 계속 동작). 실행 중 자동 갱신은 기본적으로 하지 않는다(아래 `refresh`로 켠다).
- 실행 중 갱신(선택): `"refresh":{"interval_seconds":30,"max_stale_seconds":300}`를 `secrets`에 쓰면 `serve`가 매핑 전체를 주기적으로 다시 읽고, 모두 성공했을 때만 한꺼번에 교체한다. 갱신이 실패하면 마지막 정상 값을 마지막 성공 후 `max_stale_seconds`까지만 쓰고, 그 뒤에는 매핑된 이름이 값 없음이 된다(환경 변수로 대체하지 않으며 다음 성공 갱신이 자동 복구). 사용 시점에 읽는 항목은 연동 `secret_header_env`·`secret_query_env`·`oauth2.client_secret_env`(다음 요청/토큰 요청부터), `metrics.token_env`, PostgreSQL URL(새로 여는 연결부터)이다. webhook 서명 secret, trigger 비밀, 사용자 OAuth, RAG/model 키, broker 접속, 객체 저장소 자격, MySQL URL은 시작 때 읽은 값을 그대로 쓰므로 재시작이 필요하다. 설계: `plan-docs/decisions/SEC-10-hot-reload-2026-12-26-claude.md`.
- 범위 밖: 동적 secret(lease), AppRole·Kubernetes 인증(이 token을 외부에서 발급해 넘긴다), provider 쪽 감사·정책은 Vault의 몫이다. 설계: `plan-docs/decisions/SEC-10-secret-provider-2026-12-26-claude.md`.

### 저장 암호화 지원 범위(SEC-09)

PostgreSQL 관리형 경로(`aip service init/migrate/serve/rekey`)는 암호화 필드를 서빙한다. `encryption`(KEK 출처)과 `encryption_index`(blind index 키)를 설정하지 않으면 `init`·`migrate`·`serve`는 DB를 바꾸기 전에 거절한다. 암호화 필드를 평문 컬럼으로 대신 저장하는 우회는 지원 범위가 아니다. 설계와 증거: `plan-docs/decisions/SEC-09-served-encryption-2026-12-27-claude.md`, `plan-docs/backend-capability/sec09-served-2026-12-27-claude.md`.

설정 예(`service.json`):

```json
{
  "encryption": { "kind": "env", "name": "AIP_KEK", "active": "k1" },
  "encryption_index": { "key": "k1" }
}
```

`AIP_KEK`는 `k1:<base64 32바이트>`(회전 중에는 `k2:...,k1:...`) 형식이며, SEC-10 `secrets` 매핑으로 Vault에서 가져올 수 있다. 이 경우 값은 설정 파일과 프로세스 환경에 남지 않고, provider 장애 때 환경 변수로 대신하지 않는다. `encryption_index.key`는 활성 KEK와 독립이라 KEK를 바꿔도 index가 무효가 되지 않는다. index에 쓰는 KEK는 키 출처에 남아 있어야 한다.

| 항목 | 상태 | 근거 |
| --- | --- | --- |
| 정의의 `encrypted(scope, lookup)` 선언, 5개 작성 형식 동일 facts | 지원 | `spikes/spike-v1-fixture/tests/encrypted_types.rs` |
| `init`/`migrate`/`serve`의 암호화 정의(PostgreSQL) | 지원. 키 출처 설정·키 값·저장된 데이터 키와의 일치를 시작 전에 확인하고, 실패는 `ENCRYPTION_CONFIG_REQUIRED`, `ENCRYPTION_INDEX_KEY_REQUIRED`, `ENCRYPTION_INDEX_KEY_UNKNOWN`, `ENCRYPTION_KEY_UNAVAILABLE`, `ENCRYPTION_KEY_MISSING`, `ENCRYPTION_KEY_MISMATCH`로 닫힘 | `crates/aip-service/tests/encryption_gate_matrix.rs`, `product/tests/encryption-served.test.mjs` |
| 암호화 값의 create·읽기·patch·삭제·묶음·compose | 지원. 값은 같은 transaction에서 봉인되고 행·필드 정책 뒤에 열림. id는 서버가 정하며 호출자가 id·`*__bidx`·`v2:` 프레임을 정할 수 없음 | `product/tests/encryption-served.test.mjs`, `spikes/spike-v3-write/tests/encrypted_blind_writer.rs` |
| 암호화 값 동등 검색 | `lookup: eq`로 선언한 필드의 `eq`·`in`·`isNull`만(blind index, `unique` 포함). 그 밖의 필드·연산은 거절 | `spikes/spike-v2-read/tests/blind_filter.rs` |
| 암호화 값 정렬·범위·집계·`like` | 지원하지 않음. 정의 시점에 `DEF.ENCRYPTED_*`로 거절하고 호출 시점은 `WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE` | `product/tests/encryption-served.test.mjs`(거절 시험) |
| 감사·멱등 journal | 암호화 필드는 `$encrypted` 표지와 키 버전만 남음. 평문 없음 | 같은 시험 |
| 논리 백업·복원 | 실제 `pg_dump -Fc`/`pg_restore`로 검증: 백업에는 프레임과 tag뿐이고, 복원본은 키 출처 없이는 시작하지 않음. PITR·ACL·키 escrow는 범위 밖 | 같은 시험, `spikes/spike-v3-write/tests/encrypted_backup_restore.rs` |
| 논리 삭제 | 지원. 저장소의 물리적 소거나 오래된 백업의 파기는 아님 | `spikes/spike-v3-write/tests/encrypted_delete.rs` |
| 키 회전: 데이터 키 승격·sweep, KEK rewrap, index 키 회전 | `aip service rekey --options`로 서빙 중 실행. `action`은 `sweep`(기본), `promote`, `rewrap`, `reindex`, `flip`. ref scope는 `scope_id: "*"` 허용 | `product/tests/encryption-served.test.mjs`, `crates/aip-service/tests/encryption_runtime_test.rs` |
| 외부(채택한) 업무 DB와 MySQL의 암호화 필드 | 지원하지 않음. MySQL 서빙은 시작 시 `ENCRYPTION_ADAPTER_UNSUPPORTED`로 거절 | `crates/aip-service/tests/encryption_mysql_refusal.rs`(`--features mysql`) |
| `owner` scope | 지원하지 않음. `ENCRYPTION_OWNER_SCOPE_UNSUPPORTED` | `crates/aip-service/tests/encryption_gate_matrix.rs` |
| durable job과 worker 쓰기 확장이 암호화 resource에 쓰는 평문 | 봉인기를 거치지 않는 쓰기는 `WIRE.ENCRYPTION_UNAVAILABLE`로 거절하고 평문을 저장하지 않음(봉인된 서빙 경로의 `/apply`만 암호화 필드에 씀) | `spikes/spike-v3-write/tests/encrypted_blind_writer.rs` |
| 키 provider | env 또는 SEC-10 Vault 매핑의 KEK 봉투. 클라우드 KMS 어댑터는 없음 | `product/tests/encryption-served.test.mjs`(Vault 시험은 `AIP_TEST_VAULT_ADDR` 필요) |

알려진 잔여: (1) index 키 회전은 `encryption_index.next`로 이중 기록을 시작하고 `reindex`로 채운 뒤, 쓰기를 멈추고 `flip`한 다음 `key`를 바꿔 재시작한다. 이중 기록 구간에 한쪽 index 서버만 보는 롤링 재시작이 있으면 그 사이의 유일성은 보장하지 않는다. (2) RETIRED 상태의 데이터 키는 rewrap하지 않는다(셀이 남아 있지 않은 세대). (3) 데이터 키를 잃은 백업은 복구할 수 없다.

## 부하와 장애 복원 시험(OPS-09)

CI 시간 안에서 도는 시험 둘이 서비스의 부하·복원 성질을 구조적으로 확인한다. 수치(p50/p95/p99, 처리량, RSS)는 그 실행 머신의 측정이며 서비스 수준 약속이 아니다.

| 시험 | 확인하는 것 |
| --- | --- |
| `spikes/spike-v6-transport/tests/ops09_resilience.rs` | DB pool 크기 1·4·16에서 동시 클라이언트 8개가 모두 완료되고 동시 SQL이 pool 크기를 넘지 않음. worker 한도(2)를 넘는 24개 동시 요청은 `WIRE.WORKER_BUSY`로 빠르게 거부되고 멈추는 요청이 없으며 이후 정상 복귀. 실행 중 worker 프로세스를 SIGKILL하면 run이 멈추지 않고 다음 시도에서 끝나며 이후 job이 정상 실행. 두 인스턴스가 한 schema를 공유하다 한 쪽을 잃어도 job이 유실·중복 행 없이 끝나고, 잃은 인스턴스에서 실행 중이던 run만 lease 이후 2번째 시도로 넘어감(at-least-once). 워밍업 뒤 2000회 요청에서 프로세스 메모리 증가가 64 MiB 미만. 끝난 뒤 worker 프로세스와 미정산 job이 없음 |
| `product/tests/ops09-native-soak.test.mjs` | 실제 `aip service serve`(JWT)에 worker 기반 operation과 직접 read를 4개 lane으로 보내는 도중 모든 idle DB 연결을 한 번 끊음. 복구 창 이후 실패 0, 전체 실패 5% 이하, worker 한도 초과분은 `WIRE.WORKER_BUSY` 거부로 따로 센다. 서버 프로세스 RSS 증가(결함 이후), 남은 worker 자식과 DB 연결을 확인 |

`AIP_SOAK_SECONDS`(기본 20, 최대 300)와 `AIP_SOAK_LANES`로 길이를 조절한다. 오래 도는 수동 측정은 `ops09_mixed_soak.rs`(`-- --ignored`)다.

수 시간 soak는 `.github/workflows/long-soak.yml`(수동 dispatch 전용)이 `product/tools/long-soak/soak.mjs`로 실행한다. PostgreSQL 17 job과 MySQL 8.4 job이 병렬로 돌고, 각각 Node worker deployment(인스턴스 둘, 하나는 재시작 대상)와 Python worker deployment(인스턴스 하나)를 실제 `aip service serve`로 띄워 읽기, key가 있는 쓰기, bundle, durable job(count, hold, 생성+이벤트), 이벤트 읽기를 섞어 보낸다. 5분마다 worker SIGKILL, DB 연결 강제 종료, 인스턴스 재시작(SIGTERM과 프로세스 그룹 SIGKILL), toxiproxy 분리(blackhole, reset, 닫힘)를 번갈아 주입하고, 1분마다 RSS, fd, DB 연결, 큐 깊이, 지연, 오류 코드별 횟수를 `metrics.jsonl`로 남긴다. 끝나면 새는 프로세스·fd·연결, 재시작하지 않는 인스턴스의 메모리 증가, 예상 밖 오류 코드, 지연 상한, 모든 job의 단일 정산과 효과·이벤트의 정확히 한 번(DB 장부 대조)을 단정한다. `mode: self-test`는 5분짜리 하네스 검증이고, 판정 로직은 `product/tests/long-soak-lib.test.mjs`가 음성 통제(누수, 중복 효과, 예상 밖 코드가 각각 실패해야 함)까지 시험한다. 한 deployment는 worker 언어가 하나이다. 구현 digest가 언어를 묶으므로 다른 언어 인스턴스가 받은 job은 `WIRE.IMPLEMENTATION_CHANGED`로 끝나는 것이 설계이다.

## 요청·operation·job metrics

`{"metrics":{"token_env":"AIP_METRICS_TOKEN"}}`을 설정하면 `GET /metrics`가 Prometheus text 형식(0.0.4)으로 열린다. 설정이 없으면 이 경로는 없는 경로와 같다. scrape는 그 환경 변수 값을 `Authorization: Bearer`로 보내야 하며, 값은 공백 없는 ASCII 32~256자여야 시작된다. 별도 무거운 exporter 라이브러리 없이 표준 HTTP 계측으로 동작한다.

| metric | label | 뜻 |
|---|---|---|
| `aip_db_pool_operations_total` | `phase`, `result` | PostgreSQL 풀 획득/반환 결과 누적 수. 획득: ok/timeout/closed/connect/cancelled; 반환: ok/closed/reset/cancelled/discarded. 취소는 시작된 비동기 작업이 끝나기 전에 drop된 경우. |
| `aip_mysql_pool_acquisitions_total` | `kind`, `result` | MySQL driver의 connection checkout/transaction start 누적 수: ok/timeout/error/cancelled. |
| `aip_job_supervisor_waits_total` | `backend`, `lane`, `outcome` | 로컬 durable supervisor 대기 결과 누적 수. backend: postgres/mysql(MySQL·MariaDB 계열), lane: claim/schedule/outbox/message/cleanup/workflow, outcome: completed/error/timeout/cancelled. 고정 48개 series. workflow lane은 정의에 workflow가 있을 때만 돈다. |
| `aip_job_settlement_events_total` | `backend`, `event` | 로컬 job 정산 시도 및 중단 이벤트 누적 수. confirmed/precommit_error/ack_unknown/lease_lost/abandoned_unknown/abandoned_other, 고정 12개 series. |
| `aip_job_queue_depth` | `backend`, `queue`, `state` | queue별 job run 수(gauge, 2초 주기 표본). state: ready(대기 중이고 시각이 됨), delayed(대기 중이고 아직 시각 전), running(살아 있는 lease), expired(lease가 끝나 다시 claim 대상). 정의가 선언한 모든 queue와 `default`는 비어도 0으로 나온다. 인스턴스마다 같은 표를 읽으므로 인스턴스를 합칠 때는 sum이 아니라 max를 쓴다. |
| `aip_job_queue_oldest_ready_seconds` | `backend`, `queue` | 시각이 된 run 가운데 가장 오래 기다린 것의 나이(gauge, 없으면 0). |
| `aip_job_claims_total` | `backend`, `pool`, `outcome` | 이 인스턴스 pool의 claim 라운드 결과. claimed, empty(해당 queue에 실행할 run 없음), contended(실행할 run은 있었으나 동시 claim 쪽이 후보를 모두 먼저 잡음), error. `job_pools`가 없으면 pool 이름은 `all`. |
| `aip_job_lease_events_total` | `backend`, `queue`, `event` | lease 경합. reclaimed(만료된 lease의 run을 이어받음), lost(실행 중이던 job이 heartbeat나 정산에서 lease를 잃었음을 확인). |
| `aip_job_pool_running`, `aip_job_pool_capacity` | `backend`, `pool` | 이 인스턴스 pool이 지금 실행하는 job 수와 상한(gauge). |
| `aip_job_queue_sample_errors_total` | `backend` | 깊이 표본 읽기가 실패하거나 5초를 넘긴 횟수. 실패하면 직전 값을 유지한다. |
| `aip_request_log_dropped_total` | 없음 | bounded request log queue가 full/closed여서 버린 로그 누적 수. 로그 writer의 batch 집계 초기화와 독립. |
| `aip_requests_total` | `route`, `status`, `code` | 끝난 요청 수. `route`는 고정 이름(`read`, `apply`, `jobs` 등, 그 밖은 `other`), `code`는 실패 응답의 AIP 오류 코드 |
| `aip_request_duration_seconds` | `route` | 요청 수락부터 응답 완료까지(histogram, 5ms~30s) |
| `aip_operations_total` | `operation`, `status`, `code` | 끝난 operation 실행 수. `code`는 실패 응답 코드 |
| `aip_operation_duration_seconds` | `operation` | operation 실행 소요 시간(histogram, 5ms~30s) |
| `aip_jobs_total` | `operation`, `state`, `code` | 끝난 durable job run/attempt 수(`state`: SUCCEEDED, RETRY, FAILED, CANCELLED) |
| `aip_job_duration_seconds` | `operation` | durable job 실행 소요 시간(histogram, 5ms~30s) |

label에는 경로·query·본문·principal을 넣지 않아 호출자 입력이 metric series 수를 늘리지 않는다. 오류율은 `status`가 아니라 `code!=""`로 계산한다. 많은 거부가 HTTP 200 본문의 오류 코드로 전달되기 때문이다.

#### job queue metrics(JOB-12)

queue는 정의의 `queue`로 정하고 pool은 서비스 설정 `job_pools`로 정한다([MANAGED-EXECUTION.md](MANAGED-EXECUTION.md#queue와-worker-pool)). 쓰는 법은 다음과 같다.

```promql
# queue가 밀리는가: 오래 기다린 run과 실행 중 수
max by (queue) (aip_job_queue_oldest_ready_seconds)
max by (queue) (aip_job_queue_depth{state="ready"})
# pool이 가득 찼는가
aip_job_pool_running / aip_job_pool_capacity
# 인스턴스가 같은 run을 두고 다투는가, lease가 끊기는가
sum by (pool) (rate(aip_job_claims_total{outcome="contended"}[5m]))
sum by (queue, event) (rate(aip_job_lease_events_total[5m]))
```

label 값은 정의가 선언한 queue 이름(검증된 짧은 이름), 서비스 설정의 pool 이름, 고정 어휘뿐이라 호출자 입력이 series 수를 늘리지 않는다. 깊이는 jobs 표를 operation별로 묶는 읽기 한 번(state가 queued/running인 행만)이며 claim과 별개의 연결로 2초마다 돈다. 어떤 queue에 서빙하는 pool이 없으면 `ready`가 쌓이고 `oldest_ready_seconds`가 커진다. 고정 알림 임계값은 부하 실측 전 확정하지 않는다.

supervisor 지표는 작업 수행 결과가 아니라 로컬 대기 결과다. `completed`는 빈 claim, 처리할 항목이 없는 sweep, 개별 실패를 내부에서 기록하고 계속한 sweep도 포함한다. `timeout`은 외부의 12초 대기 예산 만료이며, 내부 DB 오류를 반환한 `error`와 구분한다. `cancelled`는 poll 이후 완료 전에 drop된 대기다. 원격 commit/외부 효과의 취소나 성공을 증명하지 않는다. 비활성 trigger lane은 카운트하지 않는다. Prometheus와 OTLP의 동일 누적 series를 이용해 다음과 같이 원인을 좁힌다.

```promql
sum by (backend, lane, outcome) (increase(aip_job_supervisor_waits_total{outcome=~"error|timeout|cancelled"}[5m]))
```

정상 대기의 비율은 실제 job 성공률이 아니며, `aip_jobs_total` 및 개별 실패 로그와 함께 확인한다. 고정 알림 임계값이나 SLO는 부하 실측 전 확정하지 않는다.

정산 이벤트에서 `confirmed`는 commit 응답 또는 기존 정확한 receipt 대조에 의해 확정된 정산(성공, 실패, 취소, 재시도 포함)이다. `precommit_error`는 이번 시도의 새 commit이 미확정으로 남지 않은 오류, `ack_unknown`은 이번 시도의 commit 응답 불명, `lease_lost`는 현재 시도의 lease 소유권 상실이다. 정산 루프가 확정 없이 끝나면 추가로 `abandoned_unknown`(앞선 commit 가능성이 남음) 또는 `abandoned_other`를 기록한다. 이전 미확정 commit이 있으면 이후 lease 거부나 DB 오류가 그 결과를 확정하지 않는다. 시도와 루프 종료를 함께 세므로 전체 event 합계는 job 수가 아니며, 작업 자체의 실패 코드나 지속 중인 미확정 건수와도 다르다. 프로세스가 강제 종료되면 루프 종료 이벤트가 없을 수 있다.

```promql
sum by (backend, event) (increase(aip_job_settlement_events_total{event=~"ack_unknown|abandoned_unknown|lease_lost"}[5m]))
```

미확정 이벤트가 증가하면 durable receipt·lease·effect journal의 복구 상태와 개별 로그를 함께 조사한다. 이 카운터만 보고 재실행하거나 결과를 성공/실패로 확정하지 않는다.

요청 ID는 응답의 `x-request-id`, JSON 실패 본문의 `requestId`, 요청 로그 줄에 동일하게 기록된다. 유효한 단일 inbound ID만 수용하며 중복 헤더는 자체 ID를 생성해 사용한다. SDK 식별자는 첫 헤더만 검사한다. 최대 64KiB JSON 응답의 최상위 `ok:false`만 업무 실패로 분류하고 등록되지 않은 코드는 `unknown`으로 기록한다. 업무 실패는 HTTP 200이어도 OTLP span ERROR로 표시하며 실제 HTTP 상태 속성은 그대로 유지한다. 오류 본문에는 코드별 `retry`도 있어 운영자가 본문만 받아도 로그와 재시도 지침을 확인할 수 있다. SDK의 실패 객체도 이 정보를 보존한다(Python 예외의 ID 속성은 `request_id`). 미확정 쓰기의 처리 규칙은 [SDK](SDK.md#계약-헤더와-실패-응답)를 따른다. 정적 파일·객체 스트림·managed file·SSE·WebSocket 업그레이드에도 같은 요청 ID 헤더와 상태 로그가 남는다.

W3C `traceparent`가 유효한 헤더 하나로 들어오면 요청 로그의 `traceId`는 호출자의 trace id다. 헤더가 없거나 잘못됐거나 둘 이상이면 서버가 새 trace id를 만든다. 요청 중 외부 HTTP 호출(RAG embedding·answer provider, 객체 저장소)은 같은 trace id, 새 span id, 호출자의 sampled flag를 전달한다. 또한 durable job을 enqueue할 때 이 trace id가 `aip_jobs.trace_id`에 저장되어 worker 실행·재시도 시에도 같은 trace id 컨텍스트가 복원된다.

## OpenTelemetry (OTLP/HTTP) exporter

풀 결과 및 요청 로그 유실 카운터는 Prometheus와 OTLP 양쪽에 같은 이름으로 누적 노출된다. PostgreSQL 풀 결과와 MySQL 획득 결과는 별도 지표이며 프로세스 전체 합계다. MySQL의 URL `connect_timeout`은 초 단위 1~30(기본 5)만 허용하고 중복·잘못된 값은 거부한다. MySQL driver의 내부 반환/rollback/reset, 현재 사용량, 실제 대기 시간과 DB 연결 시간의 개별 원인은 아직 계측하지 않는다.

durable job의 정산 포기·취소 갱신 거절·결과 커밋 불명 로그(`job_settlement_abandoned`, `job_cancel_update_rejected`, `job_outcome_commit_unknown`)에는 저장된 trace id가 `traceId`로 붙는다. 값이 없거나 형식이 틀리면 32자리 0이며 임의 문자열은 로그에 들어가지 않는다.

OTLP 큐가 가득 차 버린 span은 `aip_otlp_spans_dropped_total` 누적 counter로 확인한다.
Prometheus `/metrics`에 항상 노출하고, 1건 이상이면 OTLP `/v1/metrics`에도 monotonic cumulative sum으로 보낸다.
이 값은 큐 포화로 인한 드롭만 세며 process 재시작 때 0이 된다. 주기적 `otlp_spans_dropped` 로그의 배치 카운터가 초기화되어도 누적 값은 유지된다.

`{"otlp":{"endpoint":"http://collector:4318","headers":{},"timeout_ms":5000}}`을 설정하면 OpenTelemetry Collector로 traces와 metrics를 HTTP/JSON 규격으로 내보낸다. 기본값은 off(미설정)이며, 꺼져 있을 때는 단순 `Option` 검사만 수행되어 추가 런타임 비용이 없다.

Collector 인증 값은 설정 파일에 쓰지 않는다. `header_envs`에 헤더 이름과 환경 변수 이름을 짝지으면(`"header_envs":{"authorization":"AIP_OTLP_AUTHORIZATION"}`) 시작할 때 환경에서 읽는다. 변수가 없거나 비었거나 앞뒤 공백·줄바꿈이 있으면 시작을 거절하고, 오류에는 변수 이름도 값도 나오지 않는다. `headers`에 `authorization`·`token`·`key`·`secret`·`password`·`cookie` 같은 인증 성격의 이름을 값과 함께 쓰는 것도 거절한다. 테넌트 선택 같은 비밀이 아닌 헤더만 `headers`에 둔다.

- `/v1/traces`: HTTP 요청 span(`HTTP <route>`, kind SERVER)과 durable job run span(`JOB <operation>`, kind INTERNAL)과 그 단계 안의 관리형 효과 span(`EFFECT <kind>`, 단계 span의 자식)과 `http` 효과 안의 provider 요청 span(`HTTP provider`, kind CLIENT, 효과 span의 자식)을 비동기 bounded queue(4096)를 통해 논블로킹으로 전송한다. job·효과·provider span은 PostgreSQL과 MySQL job 경로가 같은 모양으로 만든다. MySQL 경로에서는 Redis·Mongo 호출이 효과 span의 자식 `STORE redis`·`STORE mongo` span(kind CLIENT)으로도 나온다. 라벨은 고정 목록과 선언된 이름뿐이며 key·filter·값·주소는 나가지 않는다([상세](INFRASTRUCTURE.md#opentelemetry-otlphttp-exporter)). 중첩 job 단계는 MySQL 경로에서 아직 별도 부모 span 없이 호출한 job의 span 아래에 나온다.
- `/v1/metrics`: 요청·operation·job 카운터 및 지연 histogram 데이터를 2초 간격으로 OTLP JSON 규격으로 전송한다.
- Collector의 2xx 응답도 최대 64KiB의 확인 본문을 검사한다. OTLP `partialSuccess`에서 거부된 span/data point가 있거나 확인 본문이 잘못됐으면 `aip_otlp_export_failures_total`에 실패 batch를 기록한다. 거부 수가 없는 경고와 기존 빈 2xx 응답은 허용한다. Collector 본문은 로그에 넣지 않으며 자동 재전송이나 유실 복구를 보장하지 않는다.
- 민감값 배제: span 속성에는 `http.method`, `http.route`, `http.status_code`, `job.operation`, `job.id`, `job.epoch`, `job.state`, `aip.code`, `aip.effect.kind`, `aip.effect.name`(선언된 capability 이름만), `aip.provider.mode` 등 사전에 정해진 안전한 식별자만 포함하며, 인증 토큰·query string·요청/응답 payload는 절대 포함하지 않는다.
- 검증: `spikes/spike-v6-transport/tests/otlp.rs`(mock OTLP 수신기를 통한 trace/metrics 수신 확인), `tests/metrics.rs`, `tests/trace_propagation.rs`.

## 확장과 검증 범위

공식 확장은 `workers: {"directory":"./extensions","language":"node","enable_writes":true}`를 명시해 활성화한다. Python은 `language:"python"`이다. 기존 공통 엔진과 정본 구현을 사용하며 서버가 입력·권한·시간·출력·트랜잭션을 검사한다. 기본 worker 격리는 OS별 `auto`이며 macOS는 네트워크 차단, Linux는 Bubblewrap을 사용한다. DB pool, 분산 rate limit, cgroup, 디렉터리 hosting, local/S3/GCS 객체, 브라우저 WebSocket과 사용자 지정 한도는 [서버 인프라 설정](INFRASTRUCTURE.md)을 따른다. 외부 메시지 relay는 [BROKERS](BROKERS.md), 관리형 검색·생성은 [RAG](RAG.md)를 따른다.

실제 PostgreSQL의 소유 테스트 schema, 통제된 HTTPS 서버와 메모리 생성 RSA 키, offline 설치 SDK, 재배치 macOS binary로 검증한다. 외부 IdP 계정은 이 환경에 없어 실제 제공자 연결은 확인하지 못했다([runbook](IDP-RUNBOOK.md)). reverse proxy는 로컬 Caddy로 검증했다(아래). 상수 backfill은 행 수와 무관한 catalog 변경이지만, 한도를 넘는 대형 테이블의 배치 변환·자동 역방향 migration·actor resource 교체·임의 데이터 변환은 지원하지 않는다. 좁은 검증은 다음 명령으로 재실행한다.

```sh
cargo test -p aip-auth -p aip-migrate
cargo test -p aip-cli --test service --test service_boundaries --test service_flow --test adoption_flow
node --test product/tests/*.test.mjs
```

## 업무 resource가 없는 operation 서버

실제 선언·SDK·HTTP·관리형 신원과 실행 제한은 [EXECUTION](EXECUTION.md)을 따른다. `actor principal`과 top-level operation만 있는 정의에도 같은 check→gen→init→principal bind→serve 절차를 사용한다. 업무 resource 테이블은 필요 없지만 운영 인증·배포·권한 검사용 PostgreSQL은 필요하다. worker directory/language를 명시해야 호출할 수 있으며 `enable_writes`는 순수 operation에 필요하지 않다.

배포 fence는 `/operation`과 `/capabilities`에도 적용한다. operation은 실행 전후 allow를 평가하고 반환 직전 현재 principal을 다시 검증한다. principal 명령도 배포에 저장된 wire와 설정 wire가 다르면 거부한다. 관리형 actor로의 전환은 기존 actor resource FK 의미를 바꾸므로 일반 자동 migration에서 차단한다.

## Durable job과 서버 broker

`operation job`은 연결과 분리되어 PostgreSQL에 수락·lease·상태·결과를 기록한다. enqueue/status/cancel/result 및 SDK polling watcher, file/event/HTTP capability 제한과 보존 정책은 [관리형 durable execution](MANAGED-EXECUTION.md)을 따른다. durable schema는 해당 capability를 가진 정의를 init/migrate할 때 만들어진다. 이 기능을 켜도 기존 SQL 동기 operation과 read/apply 요청 경로는 그대로다.

### 실패 job 조회와 재처리

운영자는 모든 owner의 job을 조회하고 `FAILED` job을 다시 큐에 넣을 수 있다. Sidekiq dead set의 retry, SQS DLQ redrive에 해당한다. 두 명령 모두 DB에 직접 연결하므로 서비스 설정의 DB 권한을 가진 운영자만 실행할 수 있다.

```bash
aip service jobs --config service.json list --state FAILED --operation syncOrders --limit 50
aip service jobs --config service.json retry --id 7f3c...
```

- `list`는 최신순으로 id·owner·operation·key·상태·시도 횟수·마지막 오류·`unsettledEffects`(PENDING/UNKNOWN 및 보존 기한 내 SQL NULL 성공 영수증·잘못된 실패 영수증 수)·`redrivable`을 돌려준다. job 입력·출력·grant는 출력하지 않는다.
- `retry`는 새 job을 만들지 않고 **같은 run**을 `QUEUED`로 되돌린다. id·key·owner·effect journal을 유지하므로 이미 기록된 파일·이벤트·메시지·HTTP·데이터 전이는 반복하지 않고 재생한다. 시도 횟수는 0부터 다시 세고 run 기한은 run에 기록된 시도 횟수로 다시 계산한다. lease epoch는 계속 증가하므로 이전 시도의 worker는 결과를 기록하지 못한다.
- 실행할 때 principal 활성·배포 fence·`allow`를 다시 검사한다. 비활성화한 주체의 job은 재처리해도 다시 실패한다.
- 관리 HTTP의 연결 단계에서 실패한 호출은 `WIRE.DELIVERY_FAILED`로 거부하며 해당 PENDING intent를 제거한다. redirect·자동 retry·환경 proxy를 끈 단일 요청에서 connect 오류만 이렇게 분류한다. 공급자가 요청을 받은 뒤 응답이 끊기거나 응답 본문을 읽다 실패한 경우는 UNKNOWN을 유지한다. 복구 뒤 같은 run을 재처리하면 기존 효과 key를 사용하며 성공 기록은 재생한다.
- 거부하는 경우는 네 가지다. `FAILED`가 아니면 `JOB_NOT_FAILED`, 결과 보존 기간(24시간)이 지나 입력이 지워졌으면 `JOB_EXPIRED`, 다른 배포에서 수락했으면 `WIRE.DEPLOYMENT_CHANGED`, 결과를 모르는 외부 효과가 있으면 `WIRE.EFFECT_UNKNOWN`이다. 마지막 경우는 provider에서 실제 결과를 확인한 뒤 아래 `effects settle`로 확정하고 `retry`를 다시 실행하거나, 새 job으로 처리한다.

**미확정 외부 효과 정산(JOB-07).** `aip service jobs effects`는 결과를 모르는 외부 HTTP effect(`UNKNOWN`, 또는 worker가 죽어 남은 `PENDING`)를 감사 가능하게 확정하는 유일한 경로다. 아무것도 다시 보내지 않으며, 확정한 뒤 `jobs retry`를 운영자가 따로 실행해야 job이 이어진다.

- `effects list [--run <id>]`: FAILED run의 미확정 effect(run id, effect key, 상태, operation, 정산 가능 여부)를 보여 준다. 입력·출력·owner는 출력하지 않는다.
- `effects list [--run <id>] [--limit <1..500>] --lookup`: 운영자가 명시적으로 요청한 한 페이지의 읽기 전용 상태 조회(D-8 A). 먼저 미확정 effect 목록을 읽고 DB transaction을 끝낸 뒤, PostgreSQL의 FAILED run 중 HTTP endpoint가 증명되고 기존 `status_lookup`을 선언한 대상만 순서대로 GET 조회한다. 조회 대상은 runtime이 실제로 생성하는 `http.<endpoint>:<64자리 소문자 SHA-256>` 및 최대 8개의 유효한 `jobs.<operation>:<SHA-256>/` 상위 경로에 한정된다. 오래되거나 손상된 비정규 키의 endpoint는 추측하지 않는다. 전체 조회에 60초 상한을 두며, 시간 초과·응답 불명·규칙 겹침·조회 불가·정산 대상 아님은 각 effect의 `lookup:{"status":"inconclusive","code":"..." }`으로 표시한다. 분명한 관측은 `lookup:{"status":"conclusive","outcome":"APPLIED"|"NOT_APPLIED","httpStatus":200}` 형태다. provider body, 비밀 설정 및 원래 오류 내용은 출력하지 않는다. 이 값은 목록을 읽은 시점의 effect에 대한 관측일 뿐이다. effect journal·job·정산 ledger를 바꾸거나 ledger를 설치하지 않으며, 아무 효과도 재전송하지 않는다. 확정은 여전히 별도 `settle --lookup` 또는 명시적 `settle --outcome`으로 실행한다. 플래그를 생략하면 기존 목록 JSON과 동작 그대로다. MySQL은 effect path의 SHA-256만 저장하므로 endpoint를 추측하지 않고 FAILED 행에는 `LOOKUP_UNAVAILABLE`을 표시한다(기존 explicit `settle`의 endpoint 증명 절차 유지).
- `effects settle --run <id> --key <effect key> --operator <이름> --outcome applied --status 200 [--body '<json>'] --reason '<근거>'`: provider가 처리했다. 이 status·body가 job에 그대로 재생되는 호출 결과가 된다(`{"status","body","retryAfterSeconds":null}`).
- `effects settle ... --outcome not-applied --reason '<근거>'`: provider에 기록이 없다. 다음 `jobs retry`가 같은 호출을 같은 provider idempotency key(`Idempotency-Key`는 `sha256("aip-effect:<endpoint>:<run id>:<effect key>")`)로 다시 보낸다.
- `effects settle ... --lookup`: effect가 속한 integration이 `status_lookup`을 선언했을 때만 쓴다(`endpoint`는 같은 설정의 GET query integration, `key_param`은 그 endpoint의 query 파라미터, `applied_statuses`·`applied_json_pointer`·`applied_values`·`not_applied_statuses`는 응답 해석 규칙). 서버는 위 idempotency key로 조회하고, 응답이 한쪽으로 확정될 때만 정산한다(규칙이 겹치거나 provider가 아직 처리 중이면 `LOOKUP_INCONCLUSIVE`로 거부하고 아무것도 바꾸지 않는다). 조회 응답이 영수증이 되므로 조회 endpoint는 원래 호출과 같은 결과 형태를 돌려주는 것이 좋다. 서버가 스스로 조회하거나 조회 때문에 재전송하는 일은 없다.
- `effects history [--run <id>]`: append-only 정산 기록(operator, 근거, 이전 상태, 영수증, 조회 증거)을 최신순으로 보여 준다.

권한: 정산은 `migrate_database_url_env` 역할(없으면 `database_url_env`)로만 실행하며 그 역할만 정산 기록(`aip_effect_settlements`, infrastructure schema, `aip service provision`이 만든다)에 쓸 수 있다. `--operator`는 호출자가 주장하는 이름이고 인증된 신원이 아니라 DB 역할이 권한 근거다. 같은 transaction에서 job 행과 effect 행을 잠그고 상태 조건(`FAILED` job, `PENDING`/`UNKNOWN`이며 결과가 없는 effect, `http.<name>:` key)을 다시 확인한 뒤 journal 변경과 정산 기록을 함께 커밋한다. 이미 정산했거나 미확정이 아닌 effect, FAILED가 아닌 job, 데이터 effect는 거부한다(`EFFECT_NOT_UNRESOLVED`, `JOB_NOT_FAILED`, `EFFECT_NOT_SETTLEABLE`). outbound webhook effect는 안정적인 message id로 재전송이 안전하므로 정산 대상이 아니다(`EFFECT_NOT_SETTLEABLE`).

**실패한 workflow의 보상(saga compensation, FLOW-02).** 보상의 동작은 [MANAGED-EXECUTION](MANAGED-EXECUTION.md#실패-후-보상saga-compensation)에 있다. 보상은 실패한 자리에서 멈추고(보상 job 실패, 결과를 모르는 step이나 보상 job, 회수된 principal) 그때부터 운영자가 `aip service jobs compensation`으로 본다. 정의에 `compensate`가 없는 배포에는 보상 테이블이 없어 모든 하위 명령이 `COMPENSATION_UNAVAILABLE`이다. PostgreSQL 전용이며 권한·잠금·timeout은 `jobs effects`와 같다(migration 역할, 공유 배포 잠금, 10초, 쓰기는 `--operator` 필수, 불확정 커밋은 `COMPENSATION_UNSETTLED`).

- `compensation list [--state HALTED|RUNNING] [--limit <1..500>]`: 보상이 끝나지 않은 run을 오래된 순으로. run id, 워크플로 operation, `state`(`HALTED`는 운영자 차례, `RUNNING`은 sweeper가 진행 중), 멈춘 이유(`reason`·`code`), 멈춘 step(`head`: step, 상태, hold, error, 보상 operation), 보상 job과 전진 job의 id, 그 job의 미확정 효과 수를 보여 준다. 입력·출력·grant는 출력하지 않는다.
- `compensation show --id <run>`: 한 run의 모든 보상 step을 실행 순서(선언의 역순)로. 상태, 보상 operation, job id, hold, error, 운영자 해결 기록(`resolvedBy`·`resolvedAt`·`resolution`)과 다음에 할 일(`next`)을 준다.
- `compensation resume --id <run> --operator <이름> [--reason <근거>] [--repin]`: 멈춘 step에 **한 번** 조치한다. `--reason`은 모든 조치의 행 기록(`resolution`)과 감사 상세(`reason`)에 남는다(1000자 검증은 기존과 같다). sweeper가 그 다음 멈춤까지 자동으로 이어 가므로 보통 멈춤마다 한 번 실행한다. 조치는 멈춘 이유로 정해진다.
  - 전진 step의 결과를 모름(`STEP_UNKNOWN`): **정산 근거가 있어야만** 진행한다. 전진 job에 결과를 모르는 효과가 남았으면 `WIRE.EFFECT_UNKNOWN`, job이 아직 끝나지 않았거나 기록된 정산(`effects history --run <전진 job>`)이 없으면 `COMPENSATION_EVIDENCE_REQUIRED`. effect key별 **마지막** 정산으로 판단한다. 전진 job이 `SUCCEEDED`면 그 출력으로 되돌린다. `FAILED`·`CANCELLED`인데 적용된(`applied`) 정산이 없으면 되돌릴 것이 없어 `SKIPPED(settled_not_applied)`, 적용된 정산이 있으면 되돌린다. 단, 보상 입력이 그 step 자신의 출력을 읽는데 출력이 없으면 추측하지 않고 `COMPENSATION_OWN_OUTPUT_REQUIRED`로 거절하며 `jobs retry --id <전진 job>`으로 job이 출력을 낸 뒤 다시 실행하라고 알려 준다.
  - 보상 job이 `FAILED`거나 결과를 모름(`UNKNOWN`): 같은 job을 `jobs retry`와 같은 의미로 다시 큐에 넣는다(같은 run, 같은 effect journal, 재생이지 재전송이 아님, 시도 횟수 0부터). 새 job을 만들지 않는다. 결과를 모르는 효과가 남았으면 `WIRE.EFFECT_UNKNOWN`(먼저 `effects settle --run <보상 job>`). 이미 `jobs retry`로 다시 큐에 넣었다면 행이 그 job을 따라가게만 한다. 정산 뒤 정상 종료한 job이면 행을 완료로 표시한다. 취소됐거나 기록이 없으면 `COMPENSATION_NOT_REDRIVABLE`, 다른 배포에서 만든 job이면 `WIRE.DEPLOYMENT_CHANGED`, 보존 기간이 지났으면 `JOB_EXPIRED`다. 셋 다 `waive`가 출구다. job이 만들어지기 전에 실패한 행(operation이 없어졌었음 등)은 sweeper가 다시 dispatch하도록 되돌린다. 입력·grant 보존이 끝났으면 `COMPENSATION_NOT_REDRIVABLE`.
  - `--repin`: 보상 job이 `FAILED`거나 결과를 모르는 멈춤에서만 쓸 수 있다(다른 멈춤이면 `BAD_COMPENSATION_INPUT`). 보상 operation을 고쳐 재배포해 그 job이 옛 배포에 고정돼 있을 때 쓰며, 같은 job을 현재 배포로 다시 고정해 큐에 넣는다. 현재 배포에 보상 operation이 job으로 남아 있고 보존된 입력이 입력 계약에 맞아야 하고 아니면 `COMPENSATION_NOT_REDRIVABLE`(보존 기간이 지났으면 `JOB_EXPIRED`), 결과를 모르는 효과가 남았으면 여전히 `WIRE.EFFECT_UNKNOWN`이다. 명령은 행을 `PENDING`으로 돌려 요청만 남기고(`action: repin_requested`) sweeper가 고정한다. 새 job은 만들지 않는다.
  - 보상이 없는 step의 결과를 모름(guard): 같은 `STEP_UNKNOWN` 근거 규칙이며 어떤 정산이든 그 step은 건너뛴다(`applied`면 `settled_applied_no_undo`). `jobs retry`는 안내하지 않는다.
  - principal 때문에 보류(hold): 보류를 풀어 sweeper가 다시 시도하게 한다. principal이 아직 무효면 다시 보류되고, 운영자가 권한을 덮어쓰는 일은 없다.
  - 멈춘 step이 없음: 끝났거나 보상 job이 실행 중이면 `COMPENSATION_NOT_HALTED`, 아직 시작하지 않았거나 run이 없으면 `COMPENSATION_NOT_FOUND`.
- `compensation waive --id <run> --step <step> --operator <이름> --reason '<근거>'`: 그 step의 되돌림을 손으로 처리했다고 기록하고 뒤의 보상이 이어지게 한다. 근거는 필수(1000자, 정산과 같은 검증)다. 멈춘 상태(`FAILED`·`UNKNOWN`·`STEP_UNKNOWN`, 또는 principal hold)의 step만 된다. 실행 중·대기·끝난 step은 `COMPENSATION_NOT_WAIVABLE`. `UNKNOWN`·`STEP_UNKNOWN`을 waive해도 effect journal은 그대로라 미확정 효과는 `effects list`에 계속 보인다. 마지막으로 열린 step을 waive하면 부모가 결과 보존 기한을 되찾는다.

`resume`·`waive`는 같은 transaction에서 run의 workflow 행을 잠그고(sweeper가 처리 중이면 3초까지 기다린 뒤 실패한다, 다시 실행) 상태를 다시 읽어 조치하며, 같은 transaction에 SEC-11 감사 행(`via=operator`, transition `$compensation.resume`·`$compensation.waive`, request key `<run id>:<step>`, 상세는 run·step·조치·이전 상태·job id·`declaredOperator`만)을 남긴다. 감사 테이블이 아직 없는 배포는 감사 없이 쓰고 `audited:false`를 알린다. 운영자 열이 없는 감사 테이블은 쓰기를 거절하고 되돌린다(`AUDIT_FAILED`). `--operator`와 `--reason`은 정산 원장처럼 호출자의 주장이다. 이 명령은 provider를 호출하지 않는다.

`effects settle`은 정산한 job이 어느 보상 행의 보상 job이거나 결과를 모르는 전진 job이면 `next`가 `compensation resume --id <workflow run>`을 가리키고(일반 job은 기존대로 `jobs retry`) 같은 명령이 `nextCompensation`에도 있다. 전진 job을 정산한 뒤에는 그 step을 업무상 끝내야 하면 `jobs retry --id <전진 job>`을 먼저 하고(`resume`이 실제 출력으로 보상한다), 정산이 `not-applied`였다면 바로 `resume`한다. 보상 job을 정산한 뒤에는 `resume`이 같은 job을 다시 큐에 넣고 행을 실행 중으로 돌려놓는다. workflow 부모의 `jobs retry`는 그대로 거절된다.

`jobs retry`는 **끝난 workflow의 전진 step job**을 보상 행이 있는 run에서는 받지 않는다(`COMPENSATION_NOT_REDRIVABLE`, 안내에 `effects settle`·`compensation resume`·`waive`). 다시 실행한 효과를 되돌릴 보상이 없기 때문이다. 받는 경우는 하나다: 그 step의 행이 `STEP_UNKNOWN`이고 보상이 선언돼 있을 때(정산한 뒤 출력을 내게 하려고). `effects settle`은 보상 행에 속한 job이면 `next`가 `compensation resume`을 가리킨다. 보상 job 자체의 `jobs retry`와 보상 없는 workflow, 아직 도는 workflow는 그대로다. `compensation waive`는 그 step의 job(보상 job 또는 전진 job)이 `QUEUED`·`RUNNING`·`CANCEL_REQUESTED`이면 `COMPENSATION_NOT_WAIVABLE`이다(곧 실행될 job을 손으로 처리했다고 적지 않는다). `compensation list`의 `--state`와 `--limit`는 SQL에서 처리하고 한도보다 더 있으면 `truncated: true`다.

**마이그레이션과 보상 테이블.** 열린 보상 행이 있는 동안 마지막 `compensate` 선언을 지우거나, 열린 행이 쓰는 보상 operation을 지우는(또는 job이 아니게 바꾸는) plan은 `blocked`(`Unsupported`)다. 열린 행이 없으면 선언 제거 plan에 보상 테이블을 지우는 `Destructive` 단계가 들어가고(끝난 기록 수를 사유에 적는다), 선언을 다시 넣으면 테이블을 새로 만든다. 이전 빌드가 선언만 지우고 테이블을 남긴 스키마는 구조 drift로 `WIRE.SCHEMA_MISMATCH`가 나므로 테이블을 운영자가 먼저 정리한다.

**멈춘 outbox topic 확인(JOB-02, 읽기 전용).** `aip service jobs --config service.json outbox [--stalled-after-seconds 300]`는 `outbox_handlers`에 설정한 topic마다 `waitingRows`(아직 job이 되지 않은 행)와 `oldestWaitingAgeSeconds`를 돌려주고, 가장 오래된 행이 기준(기본 300초, 1에서 2592000) 이상 기다렸으면 `stalled: true`와 `stalledTopics` 개수로 알린다. 행을 옮기거나 지우거나 표시하지 않으며 relay의 전달 방식은 바뀌지 않는다. 멈춘 원인은 로그의 `outbox_dispatch_failed`(주체 비활성, 입력 계약 불일치 등)에 있고, 고치면 topic이 스스로 다시 진행한다. 경보에는 지표 `aip_outbox_route_failures_total{topic,code}`의 증가를 쓴다. `provision`으로 dispatch 표시 테이블을 만들지 않았으면 `OUTBOX_UNAVAILABLE`로 거부한다. MySQL은 `OUTBOX_UNSUPPORTED`다.

**MySQL 8.4 배포.** `jobs list`, `jobs effects list|history|settle`, `jobs retry`를 같은 명령으로 쓴다. `jobs list`는 PostgreSQL과 같은 필터·제한·payload 없는 요약·미확정 효과 수·재처리 가능 판정을 제공하며, 한 읽기 전용 repeatable-read transaction에서 페이지와 근거를 조회한다. 다른 점은 하나다. MySQL journal은 effect path의 SHA-256만 저장하므로 journal만으로는 그 effect가 어느 endpoint의 HTTP 호출인지, HTTP 호출이 맞는지(Mongo·Redis 쓰기도 같은 방식으로 기록된다) 알 수 없다. 그래서 `settle`에 `--endpoint <integration 이름> --effect-name <extension이 ctx.http.call에 준 key>`(중첩 job이면 `--prefix`)를 함께 주면 서버가 해시를 다시 계산하고 `--key`(목록에 나온 해시)와 같을 때만 진행한다. 다르면 `EFFECT_NOT_SETTLEABLE`이라 데이터·Mongo·Redis effect에 HTTP 영수증을 붙일 수 없다. 정산 기록 `aip_effect_settlements`는 meta schema에 있고 UPDATE·DELETE를 거부하는 trigger를 가진다. 명령이 migration 역할로 처음 실행될 때 만들며, 만들 수 없는 역할이면 `EFFECTS_UNAVAILABLE`로 거부한다. `status_lookup`은 같은 설정을 쓴다. `jobs retry`는 PostgreSQL과 같이 미확정 effect가 있으면 `WIRE.EFFECT_UNKNOWN`으로 거부하고, 정산이 끝난 뒤 같은 run을 `QUEUED`로 되돌린다. 증거: `plan-docs/backend-capability/job07-effect-settlement-impl-2026-12-26-claude.md`.
- 재처리는 owner의 active job 상한(100)을 다시 검사하지 않는다. 대량 재처리는 운영자가 나눠서 실행한다.

## AIP 앞에 게이트웨이를 두는 경우

AIP의 HTTP 표면은 고정이다: `/read`, `/apply`, `/extension`, `/operation`, `/capabilities`와 `x-aip-contract`, 베어러 토큰. 기존 REST 경로(`GET /orders/{id}`)를 그대로 받아야 하거나, 서버가 인증 방식을 여러 개 받아야 하거나, 받은 요청에 업무가 정한 모양의 응답을 동기로 돌려줘야 하거나, 외부로 업무 규격에 맞는 요청을 보내야 한다면 AIP 앞에 얇은 게이트웨이(애플리케이션 서버, BFF)를 둔다. 1.0 기능 매트릭스는 외부 REST 경로, 응답 형태 변환, multipart, OpenAPI 생성(HTTP-01·02·03·07)을 "5 외부 앱 조합 필요"로 분류한다([기능 매트릭스](../plan-docs/final-1.0/matrix/feature-matrix.md)). 제품이 그 기능을 갖고 있지 않다는 뜻이지, 그 요구사항을 AIP로 만들 수 없다는 뜻이 아니다. 아래가 그 조합 방법이다.

| 요구 | 게이트웨이가 맡는 것 | AIP가 맡는 것 |
| --- | --- | --- |
| 기존 REST 경로·메서드·오류 모양 | 경로·쿼리·헤더를 `/read` 질의나 `/apply` 요청으로 바꾸고, `WIRE.*` 오류와 `retry` 값을 앱의 상태 코드·오류 본문으로 옮긴다. 오류 코드 표는 [`spec/wire-errors.md`](../spec/wire-errors.md) | 읽기 계약, 행·필드 정책, 입력 검증, 예산. 게이트웨이가 질의를 잘못 만들어도 정책은 AIP가 적용한다 |
| 인증 방식이 여럿(세션 쿠키, API key, 파트너 서명) | 각 방식을 검증하고 **사용자마다 AIP가 받는 베어러 토큰**(RS256 `at+jwt`, 최대 900초)으로 바꿔 부른다. 서명 키와 JWKS는 게이트웨이(또는 앞단 IdP)가 소유한다 | 토큰 검증과 `principal bind`로 정한 actor. 토큰의 role·actor id는 권한이 아니다. 게이트웨이가 모든 사용자에게 하나의 공용 토큰을 쓰면 AIP의 사용자별 정책이 의미를 잃으므로 그렇게 하지 않는다 |
| 받은 webhook에 업무 규격의 응답을 동기로 | 서명을 검증하고 응답 본문·상태를 만든 뒤, 처리는 `/apply`(멱등 `key` = 전달 ID)나 AIP의 `webhooks` 수신으로 넘긴다 | AIP의 `webhooks` 수신은 응답이 고정 `202`다([웹훅 수신](MANAGED-EXECUTION.md#스케줄과-웹훅-수신)). 응답 본문을 업무가 정해야 하면 게이트웨이가 받는다 |
| 외부 시스템으로 업무 규격의 요청 전송, 재시도·멱등 규칙이 업무마다 다름 | 규격 변환, 업무별 재시도·보상·수신 확인 | `notify` 효과와 `outbox_handlers`, job의 `ctx.http.call`(서버 설정 endpoint, HTTPS, 멱등 key, 재시도 정책의 범위 안). 전이와 같은 transaction에 남는 outbox가 필요하면 AIP, 규격이 이 범위를 벗어나면 게이트웨이가 outbox 행을 읽어 보낸다 |

**권장 구조.**

```text
클라이언트 → 게이트웨이(경로·인증·응답 변환) → AIP(고정 wire, 사용자별 베어러 토큰, x-aip-contract)
                                                  → DB / worker / job
```

- 업무 규칙(재고 부족, 상태 전이 순서, 한도, 중복)은 **AIP의 정의에** 둔다. 게이트웨이에는 규칙을 복제하지 않는다. 게이트웨이의 `if`가 늘어나면 그 규칙은 `invariant`, `unique`, 전이의 `from`·`expect version`, `limit`으로 옮길 후보다. 정의 하나가 같은 규칙을 모든 클라이언트와 job에 적용한다.
- 게이트웨이는 `x-aip-contract`를 생성 binding에서 고정해 보낸다([SDK](SDK.md)). 계약이 바뀌면 `WIRE.CONTRACT_MISMATCH`로 드러난다. TypeScript·Python SDK를 게이트웨이 안에서 쓰면 미확정 쓰기 복구(`/status`)와 캐시를 그대로 쓴다.
- 쓰기에는 클라이언트 요청마다 안정적인 멱등 `key`를 만든다(재시도가 같은 key로 가야 한다). 게이트웨이가 요청 하나에 대해 `/apply`를 두 번 보내면 두 번 실행될 수 있으므로, 응답을 잃은 쓰기는 `/status`로 확인한 뒤 재시도한다.
- 응답을 변환할 때 `WIRE.*` 코드의 `retry` 값(`never`, `later`, `check-first`, `reauthenticate`)을 앱의 재시도 의미로 옮긴다. 거절 원인(`cause`)은 운영 로그에만 두고 외부 응답에 그대로 싣지 않는다.
- 게이트웨이와 AIP 사이는 같은 사설 네트워크의 TLS 또는 loopback으로 둔다. 서비스는 loopback HTTP만 열고 TLS는 앞단 프록시가 종단한다(아래 "TLS reverse proxy 검증").

**하지 않는 것.** 이 구조는 AIP에 새 라우트나 DSL을 더하지 않는다. 게이트웨이를 제품이 생성하거나 OpenAPI를 만들어 주지 않으며, 게이트웨이의 정확성은 AIP 시험이 보증하지 않는다. 응답 모양이 AIP의 고정 wire로 충분하면 게이트웨이를 두지 않는 편이 단순하다(위 [요구사항에서 기능 찾기](GETTING-STARTED.md#요구사항에서-기능-찾기)).

저장소의 오프라인 보조 도구 `python3 scripts/generate-operation-openapi.py APP.aip --operation NAME --wire decimal --aip target/debug/aip`는 기존 `POST /operation`의 단일 동기 none-effect 선언을 OpenAPI 3.1 문서로 투영한다. 기존 Text/Int/Bool/Enum/Id/Ref/Decimal/Uuid 및 제한된 Int/Bool 목록 출력에 더해 Url은 URI 형식 검사가 아닌 기존 NUL 없는 문자열로, Int64는 출력에서만 정규 signed 64-bit 십진 문자열로 표현한다. 지원하지 않는 타입·동작은 문서 없이 거부하며, 게이트웨이 route·인가·배포·실행 가능성을 생성하거나 확인하지 않는다.

## TLS reverse proxy 검증

서비스는 loopback HTTP만 연다. 외부 HTTPS는 reverse proxy가 종단한다. `node product/tools/proxy-check.mjs`는 실제 Caddy를 앞에 두고 임시 schema의 서비스에 16개 검사를 실행한다: Authorization·본문 통과, CORS preflight의 Origin 일치와 외부 Origin 거부, `x-request-id` 유지·생성, `X-Forwarded-*`가 인증에 영향을 주지 않음, 1MiB 초과 본문의 서비스 거부, SSE 첫 keepalive가 버퍼링 없이 도착, WebSocket의 Origin 필수·외부 Origin 거부·101 업그레이드·첫 프레임 인증. 필요한 것은 `caddy`(`brew install caddy`), `openssl`, `psql`, 빌드된 `target/debug/aip`다.

최소 Caddy 설정은 `reverse_proxy 127.0.0.1:<서비스 포트>` 한 줄이다. Caddy는 WebSocket 업그레이드와 `text/event-stream` flush를 자동 처리한다. nginx를 쓰면 SSE 경로에 `proxy_buffering off`, WebSocket 경로에 `proxy_http_version 1.1`과 `Upgrade`·`Connection` 헤더 전달이 필요하다. 이 설정은 nginx로 실행해 보지 않았다(`확인 못함: nginx 미설치`).

실제 외부 IdP 연결은 [IdP runbook](IDP-RUNBOOK.md)을 따른다.

`Deployment checks`의 Linux fixture는 위 proxy 검사에 이어 `AIP_IDP_PROXY_NATIVE=1 bash scripts/smoke-idp-proxy.sh`와 `bash scripts/smoke-keycloak.sh`를 실행한다. 앞 검사는 Caddy와 시험용 IdP를 host loopback에서 실행해 서비스의 loopback 바인딩을 유지하고, Run 소유 임시 경로에 TLS 파일을 만든다. 뒤 검사는 고정 버전 Keycloak 컨테이너가 실제 발급한 access token과 HTTPS JWKS로 API 응답 본문까지 검사한다. 둘 다 임시 schema·인증서·자식 프로세스/컨테이너를 정리한다. 이 CI fixture 결과를 실제 운영 IdP 계정의 검증으로 합산하지 않는다.

## 로컬 생성 파일과 adapter 명령 경계

`service introspect`의 definition 및 mapping 출력은 서로 다른 새 파일이어야 한다. 기존 파일, dangling symlink, 동일 디렉터리의 경로 별칭은 거부하며, 검사 이후 다른 프로세스가 출력 파일을 만들었더라도 덮어쓰지 않는다. 각 출력은 같은 디렉터리에서 완성한 임시 파일을 hard link로 게시하므로 해당 파일시스템이 hard link를 지원해야 한다. 두 파일 전체는 단일 원자적 transaction이 아니다. mapping 게시 후 definition 게시에 실패하면 `reason: MAPPING_ALREADY_PUBLISHED`를 확인하고 기존 출력의 내용을 직접 확인한 뒤 서로 다른 새 경로로 재실행한다. `service gen`은 기존대로 원본 정의와 다른 출력 경로의 생성 파일을 교체할 수 있다.

`service rekey`의 옵션 JSON은 일반 UTF-8 파일 1MiB 이내로 제한한다. 운영 rekey gate는 여전히 닫혀 있으며 이 입력 검사는 활성화 승인과 무관하다. MySQL feature 빌드의 별도 CLI 경로는 `introspect`, `adopt-external`, `principal`, `serve`이고, PostgreSQL 전용 명령은 DB 접속 전 거부한다. MariaDB는 catalog introspection만 허용한다. 이는 소스 경로 설명이며 1.0 정식 지원 범위를 확대하지 않는다.

## MySQL 외부 채택: 실패와 복구 경계

외부 채택의 계획 조회는 전체 12초, 적용은 전체 25초 기한을 사용한다. 연결 후 metadata/row lock 대기 상한은 각 2초다(채택 간 advisory lock은 최대 5초). 기한 초과 적용은 `MIGRATION_UNSETTLED`로 보고하며 실패나 롤백이 확정되었다고 간주하지 않는다. MySQL DDL은 암묵적으로 commit되므로 marker와 journal, 실제 AIP view/table 상태를 먼저 조회한다.

- 최초 bootstrap의 빈 `MIGRATING` marker만 같은 승인 계획 재실행으로 복구할 수 있다. 기존 facts가 있는 비정상 marker는 덮어쓰지 않고 수동 복구 확인을 요구한다.
- READY 배포의 facts/DDL/generator/structure digest와 마지막 journal을 확인한다. 원본 catalog drift는 자동 재채택하지 않는다. 계획 이후 원본 table을 metadata lock으로 pin하고 catalog 및 물리 매핑 제약을 다시 검사한 뒤 marker와 journal을 commit한다. 이미 적용된 계획 확인도 동일하게 재검증한다.
- 원본 업무 DB에 DDL을 실행하지 않는다. 기존 테이블 pin은 해당 테이블의 변경을 막는 경계이며 외부 관리자가 새로운 테이블을 동시에 만드는 것까지 막는 schema-wide DDL lock은 아니다. 모든 외부 DDL은 채택 작업과 운영 절차로 직렬화해야 한다.
- 이 개선은 온라인 expand/backfill/contract, 자동 역마이그레이션 또는 backup/restore drill이 아니다. PostgreSQL 관리형 migration의 단일 transaction과 MySQL의 비원자적 bootstrap을 구분하고, 적용 전 별도 복구 가능한 백업을 준비한다.
