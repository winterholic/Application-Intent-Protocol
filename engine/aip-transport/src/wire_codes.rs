//! Registry of the codes a caller of the product HTTP API can receive: what the code means, who has to act and
//! whether sending the same request again can help.
//!
//! The product wire answers most failures as HTTP 200 with `{"ok":false,"code":...,"msg":...}`, so the status line
//! does not say whether to retry; this table does. `aip explain-code <CODE>` prints an entry and `spec/wire-errors.md`
//! is generated from it. `tests/wire_codes.rs` scans the sources of the read, write, worker and transport layers so
//! that a code cannot be added without an entry here. The explanations come from reading the emitting code; where a
//! code covers several causes the entry says what is common to them.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// The request is wrong; change it.
    Request,
    /// No valid identity: sign in again.
    Authentication,
    /// The identity is known and the definition does not allow this.
    Authorization,
    /// The client and the server disagree on the definition or the deployment.
    Contract,
    /// A bound was reached.
    Limit,
    /// A dependency or capacity is temporarily missing.
    Availability,
    /// The result of a write or job is unknown or in conflict.
    Outcome,
    /// A failure on the server or in an extension; the operator acts.
    Server,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retry {
    /// The same request fails the same way.
    Never,
    /// The same request may succeed after a delay. A write keeps its idempotency key.
    Later,
    /// Find out what happened before sending again; sending blind can repeat an effect.
    Check,
    /// Obtain a new token, then send again.
    Reauthenticate,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::Request => "request",
            Class::Authentication => "authentication",
            Class::Authorization => "authorization",
            Class::Contract => "contract",
            Class::Limit => "limit",
            Class::Availability => "availability",
            Class::Outcome => "outcome",
            Class::Server => "server",
        }
    }
}

impl Retry {
    pub fn name(self) -> &'static str {
        match self {
            Retry::Never => "never",
            Retry::Later => "later",
            Retry::Check => "check-first",
            Retry::Reauthenticate => "reauthenticate",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Info {
    pub code: &'static str,
    pub class: Class,
    pub retry: Retry,
    pub explain: &'static str,
    pub fix: &'static str,
}

const fn w(code: &'static str, class: Class, retry: Retry, explain: &'static str, fix: &'static str) -> Info {
    Info { code, class, retry, explain, fix }
}

use Class::{Authentication as Au, Authorization as Az, Availability as Av, Contract as Co, Limit as Li, Outcome as Ou, Request as Rq, Server as Sv};
use Retry::{Check, Later, Never, Reauthenticate as Re};

pub fn lookup(code: &str) -> Option<&'static Info> {
    REGISTRY.iter().find(|c| c.code == code)
}

pub fn all() -> &'static [Info] {
    REGISTRY
}

pub fn render_text(c: &Info) -> String {
    format!("{}  wire error  class: {}  retry: {}\n\nwhy:\n  {}\n\nfix:\n  {}\n", c.code, c.class.name(), c.retry.name(), c.explain, c.fix)
}

/// `spec/wire-errors.md`, generated; `tests/wire_codes.rs` keeps it equal to the registry.
pub fn render_markdown() -> String {
    let mut out = String::from(
        "# 제품 wire 오류 코드\n\n\
         > 이 문서는 `engine/aip-transport/src/wire_codes.rs`의 레지스트리에서 생성된다. 손으로 고치지 않는다. 다시 만들려면 `AIP_UPDATE_GOLDEN=1 cargo test --locked -p aip-cli --test reference_docs`를 실행한다.\n\n\
         제품 HTTP API(`/read`, `/apply`, `/operation`, `/jobs/*`, `/files/*`, `/events/*` 등)의 응답에서 호출자가 받는 `code`다. 대부분의 실패가 HTTP 200과 `{\"ok\":false,\"code\":...,\"msg\":...}`로 오므로 상태 줄로는 재시도 여부를 알 수 없고, 이 표가 그것을 말한다. 메시지 문장은 계약이 아니고 코드가 계약이다. 모든 AIP 오류 코드는 `영역.이름` 형식이다. 이 문서의 영역은 `WIRE`이고, 정의 검사기의 `DEF` 코드는 [definition-diagnostics.md](definition-diagnostics.md), PoC의 `POC` 코드는 [diagnostics.md](diagnostics.md)에 있다. 2026-10-13 이전에는 접두 없는 이름(`BAD_VALUE`)이었고 정의 진단 코드와 이름이 겹쳤다. 조회: `aip explain-code <CODE>`. 작업 상태 값(`QUEUED`, `RUNNING`, `SUCCEEDED`, `FAILED`, `CANCEL_REQUESTED`, `CANCELLED`)은 오류 코드가 아니므로 접두 없이 그대로다.\n\n\
         ## 분류와 재시도\n\n\
         | `class` | 뜻 |\n|---|---|\n\
         | request | 요청이 틀렸다. 고친다 |\n| authentication | 유효한 신원이 없다. 다시 로그인한다 |\n| authorization | 신원은 알지만 정의가 허용하지 않는다 |\n| contract | 클라이언트와 서버의 정의·배포가 다르다 |\n| limit | 한도에 걸렸다 |\n| availability | 의존 대상이나 용량이 일시적으로 없다 |\n| outcome | 쓰기·작업의 결과가 불명이거나 충돌했다 |\n| server | 서버나 확장의 실패. 운영자가 고친다 |\n\n\
         | `retry` | 뜻 |\n|---|---|\n\
         | never | 같은 요청은 같은 이유로 다시 실패한다 |\n| later | 시간이 지나면 같은 요청이 성공할 수 있다. 쓰기는 같은 멱등 키를 쓴다 |\n| check-first | 무슨 일이 있었는지 확인한 뒤에만 다시 보낸다. 모르고 보내면 효과가 반복될 수 있다 |\n| reauthenticate | 새 토큰을 받은 뒤 다시 보낸다 |\n\n\
         JSON 실패 본문은 `requestId`와 이 레지스트리의 `retry`를 싣는다. `requestId`는 응답 헤더 `x-request-id`와 같으며, 신고에 함께 주면 운영자가 같은 id의 로그 줄을 찾는다. 성공 본문에는 두 필드를 추가하지 않는다. 재시도 지침은 쓰기의 확정 여부를 대신하지 않으므로 미확정 쓰기는 같은 멱등 키를 유지한다.\n",
    );
    for c in REGISTRY {
        out.push_str(&format!(
            "\n### `{}`\n\n`class` {}, `retry` {}\n\n- 원인: {}\n- 수정: {}\n",
            c.code,
            c.class.name(),
            c.retry.name(),
            c.explain,
            c.fix
        ));
    }
    out
}

pub static REGISTRY: &[Info] = &[
    w("WIRE.ACCESS_DENIED", Az, Never, "The `allow`/`access` rule of the definition is false for this caller, or a guard aggregate gave them nothing.", "Use an identity the definition allows, or change the rule in the definition if the rule is wrong. The same call by the same caller gives the same answer."),
    w("WIRE.ACCESS_NOT_DECLARED", Sv, Never, "An extension asked its context for an access that the extension does not list.", "Add the access to the `access` list of the extension, or stop calling it."),
    w("WIRE.ADAPTER_UNAVAILABLE", Av, Later, "The managed Mongo or Redis capability that an extension called could not serve the call. The causes are: the adapter is not configured on this server, its settings could not be read, its connection or readiness check failed, the store timed out or closed the connection, or the store answered with an unexpected shape. An empty result is never substituted. The code does not name the cause; `msg` does.", "Operator: check `workers.mongo` or `workers.redis`, that the store is reachable, and `msg`. Send the same request again only when the cause was an outage or a timeout, and not in a tight loop; a missing or unreadable setting fails the same way until the operator fixes it."),
    w("WIRE.ADAPTER_UNSUPPORTED", Av, Never, "The configured database adapter does not implement this route or feature yet; it is refused instead of being emulated.", "Operator: use the PostgreSQL adapter for this feature, or wait for the adapter to implement it. The same request fails the same way."),
    w("WIRE.ALREADY_EXISTS", Rq, Never, "A unique constraint rejected the write: a row with these values exists. The response never names that row or its values, because it may be one the caller cannot read.", "Read the existing row instead of creating it, or send different values."),
    w("WIRE.BAD_CONFIG", Sv, Never, "A Mongo or Redis capability setting is out of range when the server creates the adapter: a database name that is empty or longer than 63 bytes, a pool size outside 1 to 64, a timeout of zero or over 30 seconds, an empty Redis prefix list or prefix, or a Redis in-flight limit outside 1 to 256. It is not `WIRE.BAD_CONFIGURATION`, which covers a managed job or extension that is configured inconsistently. `aip service serve` reports any failure to create an adapter as `MONGO_CAPABILITY_UNAVAILABLE` or `REDIS_CAPABILITY_UNAVAILABLE`, so an HTTP caller normally does not receive this code.", "Operator: put the value inside its range and restart. Sending the same request again does not help."),
    w("WIRE.BAD_CONFIGURATION", Sv, Never, "A managed job or extension is configured inconsistently (a missing file name or deadline).", "Operator: fix the service configuration or the definition and restart."),
    w("WIRE.BAD_CURSOR", Rq, Never, "The `after` cursor does not have the sort fields and the id of the request.", "Build `after` from the last row of the previous page, with the same sort."),
    w("WIRE.BAD_REQUEST", Rq, Never, "The request is malformed: its headers, its JSON shape or a required part.", "Read `msg` and send a well-formed request. A generated client does not produce this."),
    w("WIRE.BAD_VALUE", Rq, Never, "A value does not have the form of its type or is outside its range.", "Send a value of the declared type (see the contract); `msg` names the field."),
    w("WIRE.BULK_LIMIT", Li, Never, "More targets than the `bulk maxRows` of the exposed transition, or an atomic bundle or compose over its size cap (operations, steps or target rows).", "Send fewer targets per call, or raise `maxRows` in the definition."),
    w("WIRE.CALL_LIMIT", Li, Never, "An extension made more calls to its context than one run allows.", "Make fewer calls from the extension."),
    w("WIRE.CANCELLATION_UNCONFIRMED", Ou, Check, "A job's worker exit or configured resource cleanup could not be confirmed, or cancellation encountered an unresolved effect.", "Read `/jobs/status` and inspect the worker and effect journal with the operator. Even FAILED with this code does not prove the worker or external effect stopped. Do not enqueue a replacement blindly."),
    w("WIRE.CAPABILITY_DENIED", Sv, Never, "The server-owned Mongo or Redis capability refused a call that the extension did list in its `access`: the collection or key prefix is not on the server allowlist, the command is not an allowed read command or is not implemented, an MGET names a key outside the allowed scope, or the database host of this server provides no Mongo or Redis capability at all. An access that the extension does not list is `WIRE.ACCESS_NOT_DECLARED` instead. The code reaches the extension as the error of its ctx call; an extension that does not catch it ends with `WIRE.EXTENSION_ERROR` naming it.", "Use only the collections, key prefixes and read commands that the server capability allows (see product/MANAGED-EXECUTION.md), or ask the operator to extend the allowlist. The same call fails the same way."),
    w("WIRE.CHECK_FAILED", Rq, Never, "After the write, rows did not satisfy a declared `check`; the write was rolled back.", "Send values that satisfy the check named in `msg`."),
    w("WIRE.COMMIT_UNKNOWN", Ou, Check, "The connection failed after COMMIT was sent: the change may or may not have been made.", "Send the same request again with the same idempotency key (the recorded result is returned), or read the state. Never retry with a new key."),
    w("WIRE.COMPENSATION_FAILED", Ou, Check, "A compensation could not be completed. Either a write extension failed (or its commit was refused) after it had written to MongoDB or Redis and at least one of those external writes could not be undone (the relational transaction is rolled back; the named steps may still be in place and the saga log `saga_transaction_log`, status `failed`, says which), or a workflow's compensation step failed: `run.compensation` of `/jobs/status` reports `HALTED` with this code, the workflow's own state and error are unchanged, and the undo stops at that step until an operator acts.", "For an extension write, read the saga log of the call, undo the named steps by hand or retry the compensation, then send the request again. For a workflow, an operator reads `aip service jobs compensation show --id <run>` and then runs `resume` (redrives the same compensating job) or `waive` (records that the undo was handled by hand); do not submit the workflow again to undo it. Never retry blind: the external effect may already exist."),
    w("WIRE.CONFLICT", Ou, Later, "A concurrent change made this write lose (a serialization or declared expect conflict). The whole transaction was rolled back. A write that depends on another row being absent runs in SERIALIZABLE and the server already retried it up to 3 times.", "Read the current state. Retry an identical request with the same key; if values or expect change, use a new key. COMMIT_UNKNOWN always keeps the original key and body until settled."),
    w("WIRE.CIRCUIT_OPEN", Av, Later, "An outbound integration is paused after repeated failures; the call was not made.", "Wait for the circuit to close; a job step is retried by the server."),
    w("WIRE.DELIVERY_FAILED", Av, Later, "A job's outbound delivery did not succeed.", "A job step is retried by the server; report the `x-request-id` if it persists."),
    w("WIRE.DESTINATION_REJECTED", Sv, Never, "The destination of an outbound delivery was refused by the address policy.", "Operator: fix the destination or the allowed address settings."),
    w("WIRE.INTEGRATION_RATE_LIMITED", Li, Later, "The operator-declared outbound rate limit of an integration (per endpoint or per principal, shared by all server instances) is full; the call was not sent and no provider saw it.", "A job step is retried by the server with the same key; an extension may catch it and `throw ctx.retryLater(reason, {afterMs})`. Operator: raise `rate_limit` of the integration if the provider allows more."),
    w("WIRE.INTEGRATION_LIMIT_UNAVAILABLE", Av, Later, "An integration declares an outbound rate limit and the shared counter could not be consulted, so the server did not send (fail closed). The call was not sent.", "A job step is retried by the server with the same key. Operator: check the database that holds `aip_rate_limits` (PostgreSQL) or `aip_egress_limits` (MySQL)."),
    w("WIRE.INTEGRATION_RETRY_STATUS", Av, Later, "The provider of an integration that declares `retry` answered a durable job call with one of the statuses it lists (425, 429 or 503: the statuses that say the request was not processed). The answer arrived, so the call is not an unknown effect; it is recorded as a retryable failure instead of a settled answer. Resending is safe because the same provider idempotency key is reused and these statuses signal that the request was not processed; the server cannot verify that. Without that declaration such an answer is an ordinary response. The code reaches the extension as the error of its `ctx.http.call`; an extension that lets it end the attempt fails the attempt with this code, and the run stays FAILED with it when the attempts of `job_policies` are used up.", "A job step is retried by the server under the same provider idempotency key, after the job backoff or the provider's `Retry-After` when that is longer (cut to 300 seconds); an extension may catch it and branch instead. Operator: after exhaustion, `aip service jobs retry` redrives the run and resends under the same key; read the provider's status first if the provider ignores the idempotency key."),
    w("WIRE.INTEGRATION_AUTH_FAILED", Sv, Never, "The token for an outbound integration could not be obtained.", "Operator: fix the integration's credential configuration."),
    w("WIRE.REFERENCE_CONFLICT", Rq, Never, "A PostgreSQL foreign key rejected the write, including a deferred constraint checked at commit. The whole transaction was rolled back; this is a definite refusal, not an unknown outcome. The response does not expose the referenced row, schema or constraint name.", "Use an authorized operation to resolve the reference before making another request. Sending the same request unchanged will not resolve the constraint. Actor bindings and retention records are not removed automatically."),
    w("WIRE.RETRY_LATER", Av, Later, "An extension asked the job to be retried later.", "None for the caller; the server retries the job step."),
    w("WIRE.CONSUMER_FAILED", Sv, Later, "The reason recorded when a message consumer released a message without giving one; the message is delivered again.", "Consumer: pass an `error` text when releasing a message."),
    w("WIRE.CONTRACT_MISMATCH", Co, Never, "The request's `x-aip-contract` fingerprint differs from the server's deployed definition.", "Regenerate the client binding (`aip service gen`) from the deployed definition."),
    w("WIRE.COMPAT_UNSUPPORTED", Co, Never, "The caller is the operator-approved peer contract of this deployment (`x-aip-contract` names the peer version), but the operator's compatibility manifest does not approve this call (an unlisted read, write, bundle step, extension or job, or a route outside the manifest). Nothing was executed.", "Call only what the compatibility manifest approves, or regenerate the client binding from the deployed definition (`aip service gen`) and send its own fingerprint. Operator: list the declaration in the pair's `allow*` lists of the manifest (`aip service compat-plan`) only if both versions declare it unchanged."),
    w("WIRE.CONTRACT_REQUIRED", Co, Never, "The request has no `x-aip-contract` header on `/read`, `/apply` or `/status`.", "Send the deployed fingerprint from `/capabilities` in `x-aip-contract`; generated clients send it automatically."),
    w("WIRE.COST_EXCEEDED", Li, Never, "The estimated cost exceeds the `cost` of the budget.", "Select fewer fields, traverse less or use a smaller limit; or raise `cost` in the definition."),
    w("WIRE.WINDOW_INPUT_EXCEEDED", Li, Never, "A window read found more policy-visible rows than the `windowRows` its definition declares. The read failed whole; a rank, running sum or moving average is never computed over a truncated input.", "Narrow the request with a declared `partition` value, or raise `windowRows` (and the budget `cost`) in the definition."),
    w("WIRE.CURSOR_EXPIRED", Rq, Never, "The event cursor is older than the retained events.", "Start from the current position and read the state again."),
    w("WIRE.CURSOR_FIELD_NOT_ALLOWED", Rq, Never, "A cursor boundary field is not selected, is nullable or has a field policy.", "Select the sort fields and `id`, and sort on non-null fields without a field policy."),
    w("WIRE.CURSOR_WITH_OFFSET", Rq, Never, "`after` and `offset` were sent together.", "Use one paging mode."),
    w("WIRE.DB_UNAVAILABLE", Av, Later, "The database (or a lookup that needs it) could not be reached or did not answer in time.", "Send the same request again after a short delay; a write keeps its idempotency key."),
    w("WIRE.DEADLINE_EXCEEDED", Li, Later, "The request ran past its deadline (the `deadline` of the budget, extension or operation).", "Send a smaller request, or raise the deadline in the definition; a write keeps its idempotency key."),
    w("WIRE.DEPLOYMENT_CHANGED", Co, Later, "The deployed definition changed after this server process started; it still holds the old one.", "Operator: restart the service with the new definition. Clients send again afterwards."),
    w("WIRE.DEPTH_EXCEEDED", Li, Never, "The traversal is deeper than the `depth` of the budget.", "Traverse less, or raise `depth` in the definition."),
    w("WIRE.DUPLICATE", Rq, Never, "A select, filter or sort entry is repeated.", "Remove the repeated entry."),
    w("WIRE.DUPLICATE_FILTER", Rq, Never, "A `where` target condition is repeated.", "Remove the repeated condition."),
    w("WIRE.DUPLICATE_TARGET", Rq, Never, "An id appears twice among the targets.", "Send each id once."),
    w("WIRE.EFFECT_TARGET_MISSING", Li, Never, "A many-row `update` effect of the transition would change more rows than its declared `maxRows`, so its declared scope cannot be processed; nothing was changed. The same code answers a bulk request whose parents would update the same row through one single-row `update` effect (two parents of one batch cannot share a target row); the whole batch is refused and nothing was changed.", "Raise `maxRows` in the definition, or reduce the rows that belong to the parent. For two parents that share one target row, send them in separate requests."),
    w("WIRE.EFFECT_UNKNOWN", Ou, Check, "An effect of a job step may have run, but its result was lost; it is not repeated automatically.", "Look at the state the effect changes before running it again."),
    w("WIRE.ENCRYPTED_FIELD_NOT_QUERYABLE", Rq, Never, "An encrypted field cannot be used in unsupported filters, sorting, cursor pagination, or aggregates.", "Remove the encrypted field from sort, filter, or cursor expressions; only exact equality with lookup: eq and bound single-scope is queryable."),
    w("WIRE.ENCRYPTION_CORRUPTED", Sv, Never, "An encrypted cell or retained request fingerprint has an invalid format or failed integrity verification.", "Operator: verify database integrity and encryption key consistency. If a write receipt cannot be verified, retain the original key and request; do not submit a replacement until its outcome is reconciled."),
    w("WIRE.ENCRYPTION_UNAVAILABLE", Av, Later, "The required encryption key or key provider is currently unavailable.", "Operator: ensure the encryption provider and key material are active. A write keeps its idempotency key."),
    w("WIRE.EVENT_INVALID", Rq, Never, "An event could not be published: its payload or key is invalid.", "Send a payload that matches the declared event."),
    w("WIRE.ERASE_ANONYMIZE_INVALID", Co, Never, "An erase target could not set a field to null (the column is required).", "Operator: change the `anonymize` fields of the erase resource, then retry the request."),
    w("WIRE.ERASE_BLOCKED_BY_REFERENCE", Co, Never, "An erase target is still referenced by another row.", "Operator: choose a disposition for the referencing resource, then retry the request."),
    w("WIRE.ERASE_EXTERNAL_OBJECTS_UNSUPPORTED", Av, Never, "The account owns objects in an external object store that the server cannot erase.", "Operator: remove the objects in the store, then retry the request."),
    w("WIRE.ERASE_JOBS_ACTIVE", Av, Later, "The account still has jobs that have not finished.", "Wait for or cancel the jobs, then retry the request."),
    w("WIRE.ERASE_NOT_INSTALLED", Co, Never, "The privacy erase functions are not installed in the database.", "Operator: run `aip service privacy enable` again with the migration role, then retry the request."),
    w("WIRE.ERASE_NOT_PERMITTED", Co, Never, "The database role of the server may not run an erase function (EXECUTE on the privacy functions is missing, or no erase request is open for the account).", "Operator: grant EXECUTE on the privacy functions of the infrastructure schema to the runtime role, then retry the request."),
    w("WIRE.ERASE_OBJECTS_FAILED", Av, Later, "The object store did not finish deleting the account's objects.", "Retry the request; if it keeps failing the operator checks the object store."),
    w("WIRE.ERASE_TENANT_UNREACHABLE", Co, Never, "A tenant-isolated deployment could not erase the account's data in one tenant because the account no longer holds an active membership of it: that tenant's rows and durable objects are reachable only inside its fence. The erase is reported incomplete, not done.", "Operator: reactivate the membership (or erase that tenant's data as the tenant), then retry the request."),
    w("WIRE.ERASE_TARGET_UNKNOWN", Co, Never, "An erase target names a resource or field the deployed definition does not have.", "Operator: correct the erase configuration, then retry the request."),
    w("WIRE.ERASE_UPLOADS_IN_FLIGHT", Av, Later, "The account still has signed uploads that have not expired and could recreate an object after the erase.", "Retry the request after the signed uploads expire."),
    w("WIRE.EXPORT_READ_FAILED", Av, Later, "One of the reads that make up the data export failed.", "Send again after a short delay; the operator checks the export reads if it persists."),
    w("WIRE.EXTENSION_ERROR", Sv, Never, "An extension raised an error, or a call it made to its context was refused and execution ended anyway. A transactional write extension rolls back its relational transaction; durable jobs can have earlier committed effects. The public response does not expose arbitrary worker diagnostics. For write and read extensions, the request log carries `cause` (for example `ctx.read.filter_not_exposed`, `ctx.apply.access_not_declared`, `ctx.apply.key_format`, `extension.exception`); development mode (`developer_diagnostics`) may also return `cause` and `detail`.", "Operator or extension author: use the `x-request-id` to inspect server diagnostics and correct the extension or definition. Check committed job effects before attempting another run. An intentional business refusal uses `ctx.reject` and is classified as `WIRE.EXTENSION_REJECTED`."),
    w("WIRE.EXTENSION_ABI_UNSUPPORTED", Sv, Never, "The extension module declares (`export const aipAbi = N` in Node, `AIP_ABI = N` in Python) that it needs an extension ABI major newer than the one this server implements, or the declaration is not a positive integer. The worker refuses before running the function, so nothing the module would do has happened. A module without the declaration was written for ABI 1 and is never refused for this reason. The response carries no module name or declared value.", "Operator: deploy a server that implements the module's ABI major, or the extension author: lower or remove the declaration. The same call fails the same way, so a job is not retried."),
    w("WIRE.EXTENSION_REJECTED", Rq, Never, "An extension explicitly refused the call on business grounds with `ctx.reject(code, message)`. For a transactional write extension, everything it wrote is rolled back and no successful idempotency record is kept. Read extensions and read operations have no business writes to roll back. Synchronous callers receive `appCode` (upper-case letters, digits and `_`, starts with a letter, at most 48 bytes) and `msg` (nonempty, at most 200 characters, no control or invisible formatting characters). A durable job fails its run at once with this code; the run's status carries the extension's `appCode` and `message` as `rejection` while the result window is open (never a stack, a path or other worker text), and its nested journal keeps only the platform error code. Earlier committed effects are **not** rolled back. Unknown effects, cancellation and authorization failures retain their existing precedence. A job business rejection is not an uncaught-exception retry.", "For synchronous calls, switch on `appCode` and show or act on `msg`. For a durable job, read `rejection.appCode` and `rejection.message` from its status, and inspect any committed effects before deciding whether to queue a corrected job. Do not retry blindly."),
    w("WIRE.FILE_REJECTED", Rq, Never, "The bucket has a file content policy and the upload does not satisfy it: the type is not allowed, the bytes are not of the declared type, the name or extension is unsafe, or an archive is unsafe. Also the answer to reading a file in a quarantined bucket that the scanner rejected (the bytes are gone; delete the entry).", "Send a file of an allowed type whose content, name and extension agree. Operator: the policy is `file_policies` in the service configuration."),
    w("WIRE.FILE_SCAN_PENDING", Av, Later, "The file is in a quarantined bucket and the scanner has not decided yet, so it cannot be read. It becomes readable when the scan accepts it; a file the scan rejects answers `WIRE.FILE_REJECTED`. The owner can still delete it.", "Wait and read again; the upload response and the job result carry `scan: \"PENDING\"`. Operator: the scanner (`file_scan` in the service configuration) must be running and reachable, see `aip_file_scan_total`."),
    w("WIRE.FIELD_NOT_EXPOSED", Az, Never, "A field is not open to this read in the contract.", "Select only fields the contract opens. Opening one is a change of the definition (`expose read select`)."),
    w("WIRE.FILTER_NOT_ALLOWED", Rq, Never, "The filter (field and operator) is not in the allow list of the exposure.", "Use a filter from the contract, or add it to `filter` in the definition."),
    w("WIRE.CONSENT_REQUIRED", Az, Never, "The operator requires the account's current consent to a purpose for this operation, and the account has not given it (or has withdrawn it, or gave another version).", "Record the consent through `/privacy/consent`, then repeat the request. A delegated request or a service principal can never satisfy it."),
    w("WIRE.FEATURE_DISABLED", Az, Never, "The operator turned this operation or extension off for the caller through a rollout gate (flag off, caller outside the percentage cohort, or on the deny list). The request was not started and nothing changed.", "Do not retry. Ask the operator when the feature is enabled for this caller."),
    w("WIRE.FORBIDDEN", Az, Never, "The caller may not apply this transition to this row or use this corpus.", "Use an identity that the `allow` rule of the transition accepts."),
    w("WIRE.IDEMPOTENCY_MISMATCH", Rq, Never, "The idempotency key was used before for a different request.", "Use a new key for a new request; send the identical request again to get the recorded result."),
    w("WIRE.ID_OUT_OF_RANGE", Sv, Never, "An id is above the JavaScript safe integer range of the safe id wire.", "Use the decimal-string id wire."),
    w("WIRE.IMPLEMENTATION_CHANGED", Co, Never, "An extension implementation changed after the job was queued or while an attempt was active.", "Inspect the original job and effect journal before enqueueing a replacement under the new implementation. An earlier attempt may already have produced effects."),
    w("WIRE.INPUT_BINDING", Sv, Never, "An aggregate input of an extension must equal the value bound from the extension input.", "Pass the extension input through to the aggregate unchanged."),
    w("WIRE.INTERNAL", Sv, Later, "An unexpected failure on the server; the details are not returned.", "Report the `x-request-id`; the operator finds the log line with that id. A write keeps its idempotency key."),
    w("WIRE.INVALID_STATE", Rq, Never, "The row is not in the state the transition starts from (its `from` condition is false). With `report: \"all\"` on a bulk `apply` every such row is listed in `failures`.", "Read the row and apply a transition that fits its state."),
    w("WIRE.INVARIANT_VIOLATED", Rq, Never, "The write would violate a declared invariant.", "Change the values so the invariant (for example one published row per club) holds."),
    w("WIRE.IN_LIST_EXCEEDED", Li, Never, "An `in` filter has more values than the limit.", "Send at most 50 values."),
    w("WIRE.JOB_FAILED", Ou, Never, "The job ended in failure; asking for its result returns this.", "Read the failure in the result and queue a corrected job."),
    w("WIRE.JOB_NOT_READY", Av, Later, "The job has not finished yet.", "Read `/jobs/status` until it has a final status."),
    w("WIRE.LEASE_LOST", Ou, Check, "A worker lost the lease of a queue entry; another worker may have taken it over.", "Read the state before re-running."),
    w("WIRE.LENGTH_REQUIRED", Rq, Never, "The request has no `content-length`.", "Send the length."),
    w("WIRE.LIMIT_EXCEEDED", Li, Never, "A document search limit was exceeded.", "Narrow the search."),
    w("WIRE.METHOD_NOT_ALLOWED", Rq, Never, "The route does not accept this HTTP method.", "Use the method the message names."),
    w("WIRE.MISSING_TARGET", Rq, Never, "Some target ids do not exist or are not visible to the caller. A bulk `apply` sent with `report: \"all\"` lists each such target in `failures` with this code; a hidden row and an absent one are indistinguishable.", "Send ids of rows the caller can read."),
    w("WIRE.NESTED_TRAVERSE_NOT_ALLOWED", Rq, Never, "A one-to-many traversal contains another traversal.", "Flatten the request."),
    w("WIRE.NOT_AVAILABLE", Av, Never, "The route is not enabled on this server.", "Operator: enable the feature in the service configuration, or do not call it."),
    w("WIRE.NOT_EXPOSED", Az, Never, "The resource, aggregate, operation or transition has no exposure in the contract.", "Call only what the contract lists. Exposing it is a change of the definition."),
    w("WIRE.NOT_FOUND", Rq, Never, "The object, job, document or route does not exist or is not visible to the caller (the two are not told apart).", "Check the identifier and the caller."),
    w("WIRE.NOT_ROOT_QUERYABLE", Rq, Never, "The resource has an `expose read` without `budget`, so it can only be read through another resource's traverse.", "Add `budget` to the definition to read it directly, or read it through its parent."),
    w("WIRE.NOT_SAME_SCOPE", Rq, Never, "The targets do not share the `sameScope` value that the exposure requires.", "Send targets of one scope per call."),
    w("WIRE.OR_LIST_EXCEEDED", Li, Never, "A read filter exceeds the OR group or condition limit.", "Send at most one OR group with at most 10 items, and no more than 32 filter conditions in total."),
    w("WIRE.OAUTH_EXCHANGE_FAILED", Rq, Never, "The provider refused the authorization code (expired, already used or not for this client).", "Start the authorization again with `oauth.begin`; a code can be used once and only for a short time."),
    w("WIRE.OAUTH_PROVIDER_UNAVAILABLE", Av, Later, "The OAuth provider could not be reached or answered with an error, so nothing was linked or refreshed and nothing stored changed.", "Try again later. A callback whose state was already consumed needs a new `oauth.begin`."),
    w("WIRE.OAUTH_STATE_INVALID", Rq, Never, "The state is unknown, already used, expired or belongs to another principal. These are not told apart.", "Call `oauth.begin` and finish the authorization in the same session within the time it allows."),
    w("WIRE.OBJECT_CAPACITY", Av, Later, "The limit of concurrent object transfers was reached.", "Send again after a short delay."),
    w("WIRE.OBJECT_STORE_ERROR", Av, Later, "The object store failed to complete the operation.", "Send again after a short delay; report the `x-request-id` if it persists."),
    w("WIRE.OFFSET_EXCEEDED", Li, Never, "`offset` is above the `offset` limit of the budget.", "Page with `after` or lower the offset."),
    w("WIRE.ORIGIN_NOT_ALLOWED", Az, Never, "The browser `Origin` is not in the allowed origins of the service.", "Operator: add the origin to `allowed_origins`."),
    w("WIRE.OUTPUT_INVALID", Sv, Never, "An extension returned output that does not match its declaration, or a Decimal `sum` aggregate is larger than the `Decimal(p', s)` it declares.", "Fix the extension or its `output` declaration. For a Decimal sum, declare a larger `p'` (the scale must stay that of the summed field; nothing is rounded)."),
    w("WIRE.OUTPUT_TOO_LARGE", Li, Never, "The response would be larger than the output limit.", "Select fewer fields or use a smaller limit."),
    w("WIRE.PAYLOAD_TOO_LARGE", Li, Never, "The request body is larger than the limit.", "Send less."),
    w("WIRE.POLICY_FIELD_NOT_FILTERABLE", Az, Never, "A field with a read policy cannot be used in a filter, a sort or a cursor, because the result would reveal it.", "Use a field without a read policy."),
    w("WIRE.PRINCIPAL_UNAVAILABLE", Au, Re, "The identity that queued the job no longer exists or is disabled.", "Sign in again and queue the job anew."),
    w("WIRE.PROVIDER_UNAVAILABLE", Av, Later, "The embedding or answer provider of a document search failed.", "Send again after a short delay."),
    w("WIRE.QUOTA_EXCEEDED", Li, Later, "A quota of the caller was used up (HTTP 429 with `retry-after`).", "Wait for `retry-after`."),
    w("WIRE.RATE_LIMITED", Li, Later, "The caller sent too many requests in the window.", "Slow down and send again after the window."),
    w("WIRE.REQUEST_TIMEOUT", Li, Later, "The request did not finish within the server's request time limit.", "Send a smaller request; a write keeps its idempotency key."),
    w("WIRE.RESULT_EXPIRED", Rq, Never, "The job result is past its retention.", "Queue the job again if the result is still needed."),
    w("WIRE.RULE_REFUSED", Rq, Never, "A declared business rule of the definition refused the call: a `require condition else NAME` of the transition (or of an `operation read/job`) was false for a row or caller that already passed `allow` (and, for a transition, `from`). The requirements are checked in declaration order and the first false one answers. The answer has the shape of `WIRE.EXTENSION_REJECTED`: `appCode` is the declared error name (upper-case letters, digits and `_`, starts with a letter, at most 48 bytes) and `msg` its declared text (nonempty, at most 200 characters, no control or invisible formatting characters); both are constants of the definition and never carry a row value. A caller who fails `allow` never receives it (`WIRE.FORBIDDEN`, `WIRE.ACCESS_DENIED`, `WIRE.MISSING_TARGET`), and a row in the wrong state stays `WIRE.INVALID_STATE`. Nothing was written: the transaction rolled back and no idempotency record is kept. It is returned only by a definition that declares `error`/`require`, so a client of any other definition never sees it. A declarative refusal of a `ctx.apply` of an extension or a durable job reaches the extension as an error whose `code` is `WIRE.RULE_REFUSED` (it can be caught and branched on); when the extension lets it end the call, the call fails as `WIRE.EXTENSION_REJECTED` with the declared `appCode` and `msg` (a job's status carries them as `rejection`), so a caller sees one shape. A bulk `apply` sent with `report: \"all\"` lists every refused row in `failures`: each entry is `{target, code}` (and `appCode` for this code), the refused rows first in id order and then the targets nobody answered for, never more than `bulk maxRows`; the top-level `code`, `appCode` and `msg` stay those of the first refused row, so an unchanged client reads the same answer.", "Switch on `appCode` and show or act on `msg`; the same call fails the same way until the rule or the state it reads changes. A generated client offers `ruleRefusal(result)` (TypeScript) and `rule_refusal(result)` (Python) and, with the opt-in refusal sidecar, the declared codes per action."),
    w("WIRE.ROWS_EXCEEDED", Li, Never, "The limit asks for more rows than the `rows` of the budget (or of the traverse).", "Ask for fewer rows, or raise `rows` in the definition."),
    w("WIRE.SCHEMA_MISMATCH", Co, Never, "The deployment marker is missing: the database was not initialized for this definition.", "Operator: run `aip service init` or `aip service migrate`."),
    w("WIRE.ROLLOUT_UNAVAILABLE", Av, Later, "The operator gated this operation or extension (rollout gate) and this server instance cannot show a current, valid rollout generation: it could not read the rollout table within `max_staleness_secs`, or the newest generation failed validation. Gated targets are refused until the state is known; ungated ones are not affected.", "Send again after a short delay. Operator: check the database connection and `aip service rollout status`."),
    w("WIRE.SERVER_BUSY", Av, Later, "A concurrency cap of the server is reached.", "Send again after a short delay."),
    w("WIRE.SIGNATURE_EXPIRED", Au, Later, "The signed webhook timestamp is outside the accepted window.", "Sender: sign again with the current time and resend."),
    w("WIRE.SIGNATURE_INVALID", Au, Never, "The signature of the webhook does not match.", "Sender: sign the exact body with the shared secret."),
    w("WIRE.SORT_NOT_ALLOWED", Rq, Never, "The sort field is not in the `sort` allow list of the exposure.", "Sort by a field from the contract, or add it to `sort` in the definition."),
    w("WIRE.STEP_FAILED", Sv, Never, "A step of a job failed; its details are not returned.", "Report the `x-request-id`; the operator finds the log line."),
    w("WIRE.STEP_NOT_ALLOWED", Rq, Never, "A step of the composed write is not in the contract (`transitions`, `create`, or the target).", "Send only the steps the exposure lists."),
    w("WIRE.STORAGE_UNAVAILABLE", Av, Later, "The object storage could not be prepared or read.", "Send again after a short delay."),
    w("WIRE.STREAM_CANCELLED", Rq, Never, "A stream operation ended before its terminal frame because the receiver went away, stopped reading, or lost access. The extension sees this code on its next `ctx.stream.emit`.", "Caller: open a new stream if the result is still wanted. Extension: do not catch this error and continue."),
    w("WIRE.STREAM_CHUNK_INVALID", Sv, Never, "A chunk the extension emitted does not match the exact shape of the operation's `chunk` block. The chunk was not delivered.", "Operator: fix the extension or the `chunk` declaration."),
    w("WIRE.STREAM_EFFECT_SETTLED", Rq, Never, "The key of an outbound stream (`ctx.http.stream(name, input, key)`) already completed an earlier stream. A stream is never replayed: it would repeat a provider call that already happened.", "Use a new key for a new provider call."),
    w("WIRE.STREAM_LIMIT", Li, Never, "A stream operation emitted more frames or more chunk bytes than its `maxChunks` or `maxBytes` declares.", "Raise `maxChunks` or `maxBytes` in the definition within the ceilings, or emit less."),
    w("WIRE.TARGET_NOT_ALLOWED", Rq, Never, "The kind of target (`id` or `where`) is not in the exposure's `target` list.", "Use a target kind the exposure lists."),
    w("WIRE.TENANT_FORBIDDEN", Az, Never, "The request named an active tenant (`x-aip-tenant`) the caller holds no active membership of, or a write tried to place or move a row outside the active tenant. The answer is the same for an unknown tenant, a revoked member and a stranger.", "Send a tenant the caller is an active member of, or none; do not put rows into another tenant."),
    w("WIRE.TENANT_UNSUPPORTED", Rq, Never, "The `x-aip-tenant` header is not served by this deployment: a deployment without a tenant model refuses the header instead of ignoring it.", "Drop the header, or use a deployment that is tenant-isolated."),
    w("WIRE.TOKEN_EXPIRED", Au, Re, "The access token has expired.", "Get a new access token and send again."),
    w("WIRE.TOKEN_INVALID", Sv, Never, "An extension used a context token that the server does not know.", "Extension: use only the token it was given for this run."),
    w("WIRE.TRAVERSE_NOT_ALLOWED", Rq, Never, "The relation traversal is not in the contract.", "Traverse only relations the contract lists."),
    w("WIRE.TYPE_MISMATCH", Rq, Never, "A value of one type cannot be put into a field of another.", "Send a value of the field's type."),
    w("WIRE.UNAUTHENTICATED", Au, Re, "No valid access token was sent: the token did not verify (signature, issuer, audience, lifetime, unknown key), its subject is not bound to a principal, or the route needs a session and the request had none. The reply is the same for every cause, so a forged token learns nothing. The request log line carries `cause` (`auth.bad_signature`, `auth.issuer_mismatch`, `auth.audience_mismatch`, `auth.unknown_kid`, `auth.principal_unbound`, ...), and development mode (`developer_diagnostics`) also returns `cause` and `detail` in the response.", "Send `authorization: Bearer <token>` with a valid token. If the token is valid, bind its subject with `aip service principal bind`. Find the `x-request-id` in the server log to see which check failed."),
    w("WIRE.UNKNOWN_FIELD", Rq, Never, "The field is not a field of the resource.", "Use a field of the contract."),
    w("WIRE.UNKNOWN_KEY", Rq, Never, "The request has a key the server does not know. Unknown keys are never ignored.", "Remove the key; check the spelling against the contract."),
    w("WIRE.UNKNOWN_RESOURCE", Rq, Never, "The resource is not in the definition.", "Use a resource of the contract."),
    w("WIRE.UNSUPPORTED", Sv, Never, "The runtime does not support this kind of declaration or the extension does not fit the operation contract.", "Use the supported form named in `msg`."),
    w("WIRE.UNSUPPORTED_ISOLATION", Sv, Never, "A write with a capacity constraint needs a READ COMMITTED or SERIALIZABLE transaction.", "Operator: do not change the transaction isolation of the service connection."),
    w("WIRE.USER_AUTHORIZATION_REQUIRED", Az, Never, "An integration that acts with the caller's own OAuth link has none for this caller, or the provider no longer honors it. Nothing was sent and no other credential is used.", "The user links the provider again with `oauth.begin` and `oauth.complete`; then retry the job."),
    w("WIRE.VALUE_SOURCE_NOT_ALLOWED", Rq, Never, "A value of a composed write comes from a source the contract does not list, or a reference was given as a constant.", "Take values only from the sources the exposure lists."),
    w("WIRE.VALUE_TOO_LONG", Li, Never, "A `contains`, `like` or `prefix` value is longer than the limit.", "Send at most 200 characters."),
    w("WIRE.VERIFICATION_FAILED", Rq, Never, "The code was wrong, expired, locked or never issued; the server does not say which.", "Start a new verification and enter the new code."),
    w("WIRE.WORKER_BUSY", Av, Later, "The limit of concurrent extension calls is reached.", "Send again after a short delay."),
    w("WIRE.WORKER_CONFIG", Sv, Never, "The extension worker could not be started with the configured settings.", "Operator: fix the worker configuration."),
    w("WIRE.WORKER_FAILED", Sv, Later, "The official extension worker failed to run or answer, or answered outside its frame protocol (a line on stdout that is not a frame, an unknown frame type, a malformed frame). A job step is retried by the server itself.", "Send again after a short delay; report the `x-request-id` if it persists. If it keeps failing, check that the extension code writes nothing to stdout (use stderr for logs)."),
];
