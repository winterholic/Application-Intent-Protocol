# 기능 카탈로그

<!-- 생성 문서: `python3 tools/feature_catalog_doc.py --write`. 직접 고치지 않는다. 원천은 `engine/aip-codegen/src/public_catalog.rs`의 레지스트리다. -->

엔진이 지원하는 기능 전체 목록(`aip-feature-catalog/1`)이다. 배포가 무엇을 켰는지가 아니라 엔진이 무엇을 할 수 있는지를 적는다. 정의 하나가 쓰는 기능은 `aip service catalog FILE --public`의 `declarations.featuresInUse`, 실행 중인 서버가 관측하는 설정 여부는 인증된 `POST /capabilities {"projection":"aip-public-declarations/1"}`의 `runtime.configured`에 있다(관측할 수 없는 운영자 설정은 목록에 없다. 없다는 말이 꺼짐은 아니다). 스키마는 [`spec/feature-catalog.schema.json`](../spec/feature-catalog.schema.json), 호출자에게 보이는 선언의 스키마는 [`spec/public-declarations.schema.json`](../spec/public-declarations.schema.json)이다.

정기 실행, webhook 수신, 후속 알림, 멱등, 동시성 충돌, 파일, 실시간처럼 **하려는 일**에서 시작해 쓸 기능을 찾으려면 [시작 가이드의 요구사항에서 기능 찾기](GETTING-STARTED.md#요구사항에서-기능-찾기)를 먼저 본다. 스케줄(`schedules`), webhook(`webhooks`), outbox 핸들러(`outbox_handlers`)는 정의 선언이 아니라 서비스 설정이라 이 레지스트리에 항목이 없다.

지원 adapter에 없는 DB에서 기능을 쓰려 하면 에뮬레이션하지 않고 `WIRE.ADAPTER_UNSUPPORTED` 또는 시작 거부로 닫힌다.

## 데이터

| id | 설명 | 선언 위치 | adapter | 문서 |
| --- | --- | --- | --- | --- |
| `expose.read` | Typed read with filter, sort, traversal and a row/cost budget | 정의 선언 | postgres, mysql | [product/SDK.md](../product/SDK.md#읽기-질의-모양) |
| `expose.report` | Grouped report read | 정의 선언 | postgres | [product/SDK.md](../product/SDK.md#그룹-보고서-제한된-main-후보-실제-postgresql-회귀) |
| `expose.window` | Window projections (rank, running sum) over policy-visible rows (DATA-14) | 정의 선언 | postgres, mysql | [spec/definition-syntax.md](../spec/definition-syntax.md) |
| `expose.apply` | Declared transition with typed patch and bulk bound | 정의 선언 | postgres, mysql | [product/SDK.md](../product/SDK.md) |
| `expose.create` | Create with declared fields | 정의 선언 | postgres, mysql | [product/SDK.md](../product/SDK.md#묶음bundle과-조합compose) |
| `expose.compose` | Compose: create rows and run a transition in one transaction | 정의 선언 | postgres, mysql | [product/SDK.md](../product/SDK.md#묶음bundle과-조합compose) |
| `expose.upsert` | Natural-key upsert (DATA-21) | 정의 선언 | postgres, mysql | [spec/definition-syntax.md](../spec/definition-syntax.md) |
| `expose.aggregate` | Standalone and per-row aggregates | 정의 선언 | postgres, mysql | [product/SDK.md](../product/SDK.md#aggregate-authorization-contract) |
| `operation.access.read` | Worker reads rows through a declared public read under the caller's policy (ctx.data.read) | operation `access` 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#업무-데이터-읽기와-전이) |
| `operation.access.create` | Worker creates rows through a declared public create (ctx.data.create) | operation `access` 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#업무-데이터-읽기와-전이) |
| `operation.access.apply` | Worker runs a declared transition under the caller's policy (ctx.data.apply) | operation `access` 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#업무-데이터-읽기와-전이) |
| `operation.access.mongo` | Declared MongoDB collection grant | operation `access` 선언 | mysql | [product/INFRASTRUCTURE.md](../product/INFRASTRUCTURE.md) |
| `operation.access.redis` | Declared Redis key grant | operation `access` 선언 | mysql | [product/INFRASTRUCTURE.md](../product/INFRASTRUCTURE.md) |
| `data.query-cache` | No server-side query cache: pinned client opt-in only (DATA-22, decision) | 운영자 설정·명령 | postgres, mysql | [product/SDK.md](../product/SDK.md) |

## 실행

| id | 설명 | 선언 위치 | adapter | 문서 |
| --- | --- | --- | --- | --- |
| `expose.extension` | Resource read and write extension run by a managed worker | 정의 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md) |
| `operation.read` | Synchronous operation without a business resource | 정의 선언 | postgres, mysql | [product/SDK.md](../product/SDK.md#resource-독립-operation) |
| `operation.job` | Durable job with journal, lease, retry and unknown-outcome handling | 정의 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md) |
| `operation.workflow` | Server-owned job graph with failure policy and typed result (JOB-02) | 정의 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#워크플로-job-그래프-fan-outfan-in-신호-대기) |
| `operation.workflow.fan-out` | Bounded fan-out and fan-in over a list input (JOB-03) | 정의 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#워크플로-job-그래프-fan-outfan-in-신호-대기) |
| `operation.workflow.wait` | Durable wait for a signal with a timeout, no worker held (JOB-04) | 정의 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#신호-대기-wait) |
| `operation.workflow.compensate` | Per-step compensation: a declared undo job runs in reverse order when a workflow ends without success (FLOW-02) | 정의 선언 | postgres | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#워크플로-job-그래프-fan-outfan-in-신호-대기) |
| `operation.priority` | Job priority and per-owner fair claim (JOB-12) | 정의 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#우선순위와-공정-claim) |
| `operation.queue` | Named job queues: `queue` on an operation job (JOB-12) | 정의 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#queue와-worker-pool) |
| `operation.access.files` | Managed file read and write from a worker | operation `access` 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md) |
| `operation.access.events` | Managed event publish from a worker | operation `access` 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md) |
| `jobs.signal` | jobs.signal in the TypeScript and Python SDKs | 운영자 설정·명령 | postgres, mysql | [product/SDK.md](../product/SDK.md#durable-job-file-event-api) |

## 통신

| id | 설명 | 선언 위치 | adapter | 문서 |
| --- | --- | --- | --- | --- |
| `operation.stream` | Streaming operation: typed chunks over SSE, one terminal frame (HTTP-05) | 정의 선언 | postgres | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#스트리밍-operation-operation-stream) |
| `operation.stream.outbound` | Outbound provider stream from an extension (ctx.http.stream) | operation `access` 선언 | postgres | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#outbound-stream-ctxhttpstream) |
| `operation.stream.model` | Governed model call with a token budget (ctx.model.stream) | operation `access` 선언 | postgres | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#model-호출-ctxmodelstream) |
| `operation.access.http` | Named outbound HTTP integration with egress policy and effect journal | operation `access` 선언 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md) |
| `operation.access.model` | Server-bound model endpoint | operation `access` 선언 | postgres | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#model-호출-ctxmodelstream) |
| `http.outbound-rate-limit` | Operator-declared outbound rate limits per named integration (HTTP-11) | 운영자 설정·명령 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#outbound-rate-limit) |
| `http.dns-refresh` | Periodic DNS re-resolution of pinned integrations (HTTP-11) | 운영자 설정·명령 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md) |
| `http.provider-modules` | Provider-neutral notify and payment modules (HTTP-09, HTTP-10) | 운영자 설정·명령 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#알림과-결제-모듈) |

## 보안

| id | 설명 | 선언 위치 | adapter | 문서 |
| --- | --- | --- | --- | --- |
| `aggregate.count-public` | Explicit public count that also counts rows the caller cannot read (SEC-01) | 정의 선언 | postgres, mysql | [product/SDK.md](../product/SDK.md#public-count-contract-공개-count-계약) |
| `security.delegation` | Operator-created delegation grants with x-aip-on-behalf-of (SEC-07) | 운영자 설정·명령 | postgres | [product/OPERATIONS.md](../product/OPERATIONS.md#위임-접근sec-07) |
| `security.identity-verification` | Verification codes and account lifecycle (SEC-13) | 운영자 설정·명령 | postgres | [product/OPERATIONS.md](../product/OPERATIONS.md#본인-확인동의exporterasesec-13-sec-14) |
| `security.consent` | Consent ledger and operator consent gate (SEC-14) | 운영자 설정·명령 | postgres | [product/OPERATIONS.md](../product/OPERATIONS.md#본인-확인동의exporterasesec-13-sec-14) |
| `security.export-erase` | Personal data export and per-target erase (SEC-14) | 운영자 설정·명령 | postgres | [product/OPERATIONS.md](../product/OPERATIONS.md#본인-확인동의exporterasesec-13-sec-14) |

## 운영

| id | 설명 | 선언 위치 | adapter | 문서 |
| --- | --- | --- | --- | --- |
| `jobs.queue-pools` | Per-queue worker pools with caps and Prometheus queue-depth and lease-contention metrics (JOB-12) | 운영자 설정·명령 | postgres, mysql | [product/MANAGED-EXECUTION.md](../product/MANAGED-EXECUTION.md#queue와-worker-pool) |
| `jobs.settle` | Audited operator settlement and redrive of unknown external effects (JOB-07) | 운영자 설정·명령 | postgres, mysql | [product/OPERATIONS.md](../product/OPERATIONS.md#실패-job-조회와-재처리) |
| `store.redis-tls` | Redis over TLS with verified chain and host name (RT-12) | 운영자 설정·명령 | mysql | [product/INFRASTRUCTURE.md](../product/INFRASTRUCTURE.md) |
