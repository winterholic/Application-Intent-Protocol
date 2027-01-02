//! V6 전송 계층 실험. 최소 HTTP/1.1 서버(요청 하나당 연결 하나).
//! POST /read   {query}                 → {ok, rows, deps}
//! POST /apply  {request, key}          → {ok, changed, unchanged, tags}  같은 key 재요청은 저장된 결과
//! POST /status {key}                   → 저장된 결과 또는 조회 시점에 없음. 실행 중인 쓰기의 롤백 증거는 아니다.
//! POST /session {}                    → 서버가 검증한 principal과 남은 수명. 토큰 발급은 하지 않는다.
//! actor는 `authorization: Bearer <서명 토큰>`에서만 온다(V8, auth.rs). 토큰이 없으면 익명, 있는데 틀리면 거부.
//! `x-spike-drop-response: 1`이면 커밋 뒤 응답 없이 연결을 끊는다(시험용).
/// One structured log line on stderr that can never take the service down. `eprintln!` panics when stderr is a closed pipe
/// (a log shipper that exited, a supervisor that dropped the read end), and a panic in a job settle path or in the task
/// supervisor then stops the whole server. A log line that cannot be written is dropped.
#[macro_export]
macro_rules! log_line {
    ($($arg:tt)*) => {{
        use ::std::io::Write as _;
        let _ = ::std::writeln!(::std::io::stderr(), $($arg)*);
    }};
}
pub mod admission;
static PROTOCOL_VERSION: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// The wire protocol (`aip-protocol/1.0`) the hosting product speaks. `/capabilities` reports it when set. The first call wins.
pub fn set_protocol_version(protocol: &'static str) {
    let _ = PROTOCOL_VERSION.set(protocol);
}

pub mod auth;
pub(crate) mod budget;
pub mod client_codes;
mod cors;
pub mod credential_auth;
mod durable;
pub mod egress;
pub mod encryption;
pub mod file_scan_store;
mod health;
pub mod hosting;
pub mod infrastructure;
pub mod job_pools;
pub mod job_spans;
mod messaging_transport;
mod metrics;
mod multipart_ingress;
pub mod oauth_transport;
mod object_transport;
mod operation;
pub mod otlp;
pub mod pool;
pub mod privacy;
pub mod rag_transport;
pub mod realtime;
mod relational;
pub mod relational_jobs;
pub mod rest_openapi;
pub mod rest_transport;
pub mod rollout;
#[doc(hidden)]
pub mod rule_refusal;
pub mod schedule;
pub mod server;
pub mod session_cookie;
pub mod shutdown;
pub(crate) mod slots;
pub mod socketio;
pub mod stream_transport;
pub mod tenancy;
pub mod trace;
pub mod triggers;
pub mod user_oauth_store;
pub mod wire_codes;
pub mod write_extension;
use serde_json::{json, Value};
use spike_v2_read::backend::{RelationalWorkerWrite, RelationalWorkerWriteStart};
use spike_v2_read::id_wire::{emit_entity_id, IdWire};
use spike_v2_read::plan::{plan_read_with_wire, Caller, Reject};
use spike_v2_read::{execute, sqlgen};
use spike_v3_write::{apply_in_with_wire, checks_in, classify_write_error, Knobs};
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio_postgres::Client;

/// A compiler-checked keyed native operation runs in-process, so it needs no worker.
fn native_keyed(operation: &Value) -> bool {
    operation["dependencies"]["nativePlan"]["kind"] == "keyed"
}

fn capability_available(
    operation: &Value,
    worker_configured: bool,
    authenticator_configured: bool,
    durable_configured: bool,
    sync_supported: bool,
) -> bool {
    match operation["lifetime"].as_str() {
        Some("durable") => worker_configured && authenticator_configured && durable_configured,
        Some("sync") => (worker_configured || native_keyed(operation)) && sync_supported,
        Some("stream") => worker_configured && sync_supported,
        _ => false,
    }
}

// Describe route availability, not permission, dependency health or every
// feature within an operation. The generated definition fingerprint is kept
// separate from this deployment-specific metadata.
/// FINAL-01 step 3: `/capabilities` also reports the language-independent canonical fingerprint of the same scope, as an optional member
/// next to the unchanged `contractFingerprint`. Nothing reads it for admission; clients may ignore it.
fn add_canonical_fingerprint(result: &mut Value, path: &str, facts: &Value, wire: IdWire, served_legacy: &str) {
    if path == "/capabilities" {
        if let Some(canonical) = spike_v5_sdk::canonical::fingerprint_of_served(facts, wire, served_legacy) {
            result["canonicalContractFingerprint"] = json!(canonical);
        }
    }
}

fn capability_catalog(facts: &Value, runtime: &server::Runtime, wire: IdWire, declarations: bool) -> Value {
    let relational = runtime.infrastructure.relational.as_ref();
    let durable_configured =
        if relational.is_some() { runtime.infrastructure.relational_jobs.is_some() } else { runtime.deployment.is_some() && durable::enabled(facts) };
    let mut operations = spike_v5_sdk::operation_descriptors(facts);
    for operation in operations.as_object_mut().unwrap().values_mut() {
        operation["available"] = json!(capability_available(
            operation,
            runtime.extensions.is_some(),
            runtime.authenticator.is_some(),
            durable_configured,
            relational.is_none(),
        ));
        operation["authorization"] = json!("checked-on-call");
    }
    let mut catalog = json!({
        "ok":true,"catalogVersion":"aip-capabilities/1","operations":operations,
        "idWire":wire.label(),
        "infrastructure":runtime.infrastructure.catalog(),
        "adapter":relational.map_or("postgres", |backend| backend.adapter()),
        "availabilityScope":"configured-route",
        "dependenciesChecked":false
    });
    if let Some(protocol) = PROTOCOL_VERSION.get() {
        catalog["protocol"] = json!(protocol);
    }
    if declarations {
        // Opt-in (DX-01/DX-02). The default reply above is byte-for-byte what it was before this member existed.
        catalog["declarations"] = spike_v5_sdk::public_catalog::public_declarations(facts, wire);
        catalog["runtime"] = configured_features(runtime, durable_configured, relational.is_some());
    }
    catalog
}

/// What this process can observe about the features it serves. A feature that is not listed is not observable from here
/// (operator-side configuration such as rate limits or provider modules): its absence is not "off".
fn configured_features(runtime: &server::Runtime, durable_configured: bool, relational: bool) -> Value {
    let stream = runtime.extensions.is_some() && !relational;
    let privacy = runtime.infrastructure.privacy.is_some() && !relational;
    let mut configured = serde_json::Map::new();
    for (id, on) in [
        ("operation.stream", stream),
        ("operation.stream.outbound", stream),
        ("operation.stream.model", stream),
        ("operation.job", durable_configured),
        ("operation.workflow", durable_configured),
        ("operation.workflow.fan-out", durable_configured),
        ("operation.workflow.wait", durable_configured),
        ("operation.priority", durable_configured),
        ("operation.queue", durable_configured),
        ("jobs.queue-pools", durable_configured && runtime.infrastructure.job_pools.is_some()),
        ("jobs.signal", durable_configured),
        ("security.identity-verification", privacy),
        ("security.consent", privacy),
        ("security.export-erase", privacy),
    ] {
        configured.insert(id.to_owned(), json!(on));
    }
    json!({"version":"aip-runtime-features/1","configured":configured})
}

struct RelationalWriteActionHost {
    session: Box<dyn RelationalWorkerWrite>,
    /// The Mongo and Redis writes of this call, with the saga that undoes them when the relational transaction does not commit.
    effects: spike_v4_worker::external::ExternalEffects,
}

impl spike_v4_worker::write::WriteActionHost for RelationalWriteActionHost {
    fn apply<'a>(
        &'a mut self,
        transition: &'a str,
        request: &'a Value,
        caller: &'a Caller,
        wire: IdWire,
    ) -> spike_v4_worker::host::HostFuture<'a, Result<Value, Reject>> {
        self.session.apply(transition, request, caller, wire)
    }

    fn external<'a>(
        &'a mut self,
        kind: &'a str,
        resource: &'a str,
        input: &'a Value,
    ) -> spike_v4_worker::host::HostFuture<'a, Result<Value, Reject>> {
        Box::pin(self.effects.call(kind, resource, input))
    }
}

/// The body a caller gets for a failed write extension, and the cause class the request log records.
///
/// - `WIRE.EXTENSION_REJECTED` (`ctx.reject`): the business code and text the extension chose go to the caller as `appCode` and `msg`.
///   Both passed the limits of the worker layer, and they are what the author meant the caller to read.
/// - `WIRE.EXTENSION_ERROR`: the caller gets the generic text. The cause class goes to the log; only a server that runs with
///   `developer_diagnostics` also puts `cause` and `detail` (what the refused call or the exception said) in the response.
/// - Any other failure keeps the generic text, as before: no internal message reaches the caller.
fn shape_extension_failure(result: &mut Value, developer: bool) -> Option<String> {
    if result["ok"] != false {
        return None;
    }
    let msg = result["msg"].as_str().unwrap_or("").to_string();
    let tagged = spike_v4_worker::write::untag(&msg);
    result["msg"] = json!("공식 WRITE 확장 호출 거부");
    match (result["code"].as_str(), tagged) {
        (Some("WIRE.EXTENSION_REJECTED"), Some((app_code, text))) => {
            result["appCode"] = json!(app_code);
            result["msg"] = json!(text);
            Some(format!("rejected:{app_code}"))
        }
        (Some("WIRE.EXTENSION_ERROR"), Some((cause, text))) => {
            if developer {
                result["cause"] = json!(cause);
                if let (Some(detail), _) = spike_v4_worker::write::split_detail(text) {
                    result["detail"] = json!(detail);
                }
            }
            Some(cause.to_string())
        }
        _ => None,
    }
}

/// Read-side failures expose only a validated, intentional business refusal.
pub(crate) fn read_extension_failure(error: Reject, generic: &str) -> Value {
    let mut result = json!({"ok":false,"code":error.code,"msg":generic});
    if error.code == "WIRE.EXTENSION_REJECTED" {
        let business = spike_v4_worker::write::untag(&error.msg)
            .filter(|(code, text)| spike_v4_worker::write::valid_app_code(code) && spike_v4_worker::write::valid_reject_message(text));
        if let Some((code, text)) = business {
            result["appCode"] = json!(code);
            result["msg"] = json!(text);
            return result;
        }
        result["code"] = json!("WIRE.EXTENSION_ERROR");
    }
    result
}

/// `read_extension_failure` plus what a developer needs to repair a failed read extension: the cause class of an `EXTENSION_ERROR`
/// (`ctx.data.read.field_not_exposed`, `extension.exception`) for the request log, and, only on a server that runs with
/// `developer_diagnostics`, `cause` and `detail` in the response, as a write extension does. A production response is unchanged.
pub(crate) fn read_extension_failure_diagnosed(error: Reject, generic: &str, developer: bool) -> (Value, Option<String>) {
    let tagged = (error.code == "WIRE.EXTENSION_ERROR").then(|| error.msg.clone());
    let mut result = read_extension_failure(error, generic);
    let mut cause = None;
    if result["code"] == "WIRE.EXTENSION_ERROR" {
        if let Some((tag, text)) = tagged.as_deref().and_then(spike_v4_worker::write::untag) {
            if developer {
                result["cause"] = json!(tag);
                if let (Some(detail), _) = spike_v4_worker::write::split_detail(text) {
                    result["detail"] = json!(detail);
                }
            }
            cause = Some(tag.to_string());
        }
    }
    (result, cause)
}

/// What the caller is told when external effects could not be undone after a failed write: the effects may still be in place.
fn compensation_failed(steps: &[String]) -> Value {
    json!({"ok": false, "code": "WIRE.COMPENSATION_FAILED", "msg": format!("쓰기가 실패했고 외부 효과를 되돌리지 못한 단계가 있음: {}", steps.join(", "))})
}

async fn run_object_transfer<F>(lifetime: std::time::Duration, transfer: F) -> Result<bool, tokio::time::error::Elapsed>
where
    F: std::future::Future<Output = bool>,
{
    tokio::time::timeout(lifetime, transfer).await
}

/// How long a request over the worker-slot limit may look for a completed result of its key before it is refused with `WIRE.WORKER_BUSY`.
/// It bounds the connection checkout, the deployment fence and the journal read together.
const SATURATED_REPLAY_BUDGET: std::time::Duration = std::time::Duration::from_millis(500);

/// 신선도 비교 실험의 상한. 제품 기본값이나 즉시 권한 회수 보장이 아니다.
pub const READ_CACHE_MS: u64 = 1000;

/// 멱등 키 저장소. 쓰기와 같은 트랜잭션에 결과를 남겨, 커밋됐으면 키가 있고 아니면 없다.
pub async fn prepare(db: &Client) {
    db.batch_execute(&idempotency_ddl()).await.unwrap();
}

pub fn idempotency_ddl() -> String {
    format!(
        "CREATE TABLE {}.aip_idem (principal text NOT NULL, key text, request text NOT NULL, result jsonb NOT NULL, PRIMARY KEY (principal, key))",
        sqlgen::schema()
    )
}

/// 쓰기가 바꿀 수 있는 resource(캐시 무효화 태그). 전이 대상 + create·update 효과 대상.
use spike_v3_write::composite::{bundle_tags, write_tags};

/// Cache tags of one `access` grant of a write extension: a transition names its resource and effect targets, a create its
/// resource, a read nothing.
fn grant_write_tags(facts: &Value, grant: &str) -> Vec<String> {
    match grant.split_once('.') {
        Some(("read", _)) => vec![],
        Some(("create", target)) => vec![target.to_string()],
        _ => write_tags(facts, grant),
    }
}

fn err(e: Reject) -> Value {
    // BIZ-03: a declared refusal carries its `appCode` and declared `msg`, the shape of an extension rejection.
    if let Some(refused) = spike_v3_write::refusal::wire_failure(&e) {
        return refused;
    }
    json!({ "ok": false, "code": e.code, "msg": e.msg })
}

/// The reply for a token that did not verify. The caller always gets the one generic `WIRE.UNAUTHENTICATED` (or `WIRE.TOKEN_EXPIRED`):
/// telling an attacker which check failed (signature, issuer, audience, unbound subject) helps the attacker. The cause class is kept
/// for the request log, and is added to the body only under `developer_diagnostics`, which is a development setting.
fn token_refused(trace: &mut trace::Trace, developer: bool, error: &auth::AuthError) -> String {
    let mut body = json!({ "ok": false, "code": "WIRE.UNAUTHENTICATED", "msg": "토큰 검증 실패" });
    if let Some(cause) = error.cause() {
        trace.set_cause(cause);
        if developer && !matches!(error, auth::AuthError::Expired) {
            body["cause"] = json!(cause);
            if let Some(detail) = auth::explain_cause(cause) {
                body["detail"] = json!(detail);
            }
        }
    }
    body.to_string()
}

/// PostgreSQL pins the manifest to the deployment fence of this request; a relational adapter (MySQL) pins it to the digest the
/// service verified at startup, and every adapter call still runs its own per-statement deployment fence.
fn compatibility_configured(runtime: &server::Runtime) -> bool {
    runtime.infrastructure.compatibility.is_some() && (runtime.infrastructure.relational.is_some() || runtime.deployment.is_some())
}

fn compatibility_current<'a>(
    runtime: &'a server::Runtime,
    admission: &'a spike_v5_sdk::compatibility_manifest::CompatibilityAdmission,
    server: &'a str,
    wire: IdWire,
) -> Option<spike_v5_sdk::compatibility_manifest::FencedDeployment<'a>> {
    if runtime.infrastructure.relational.is_some() {
        let (_, digest) = admission.served();
        return Some(spike_v5_sdk::compatibility_manifest::FencedDeployment {
            schema: admission.schema(),
            marker_digest: digest,
            fingerprint: server,
            wire,
        });
    }
    let fence = runtime.deployment.as_ref()?;
    Some(spike_v5_sdk::compatibility_manifest::FencedDeployment {
        schema: &fence.schema,
        marker_digest: &fence.expected_digest,
        fingerprint: server,
        wire,
    })
}

/// What the operator's manifest says about a request whose `x-aip-contract` is not this server's own fingerprint.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Compat {
    /// Not the approved peer (or no manifest, or the request is delegated): the ordinary contract mismatch.
    NotPeer,
    /// The approved peer, this exact callable: carry on with this server's own authentication, policy and validation.
    Allowed(String),
    /// The approved peer of a version 2 manifest asking for something the manifest does not approve.
    Unsupported,
}

impl Compat {
    fn client(&self) -> Option<&str> {
        match self {
            Compat::Allowed(client) => Some(client),
            _ => None,
        }
    }

    /// The refusal for a request that did not carry this server's own fingerprint.
    fn refusal(&self, message: &str) -> Value {
        match self {
            Compat::Unsupported => json!({"ok":false,"code":"WIRE.COMPAT_UNSUPPORTED","msg":"승인된 호환 계약이 이 호출을 허용하지 않음"}),
            _ => json!({"ok":false,"code":"WIRE.CONTRACT_MISMATCH","msg":message}),
        }
    }
}

/// The decision for the peer-pinned `client_fingerprint`. A candidate only: it is used after authentication, and everything else
/// (policy, validation, execution, the adapter's deployment fence) runs unchanged against this server's own definition.
#[allow(clippy::too_many_arguments)]
fn compatibility_route(
    runtime: &server::Runtime,
    method: &str,
    path: &str,
    body: &Value,
    client_fingerprint: Option<&str>,
    server_fingerprint: Option<&str>,
    wire: IdWire,
    delegated: bool,
) -> Compat {
    let (Some(admission), Some(client), Some(server)) = (runtime.infrastructure.compatibility.as_ref(), client_fingerprint, server_fingerprint)
    else {
        return Compat::NotPeer;
    };
    if delegated || !compatibility_configured(runtime) || client == server {
        return Compat::NotPeer;
    }
    let Some(current) = compatibility_current(runtime, admission, server, wire) else { return Compat::NotPeer };
    match admission.admit(method, path, body, client, &current) {
        spike_v5_sdk::compatibility_manifest::Admission::Allowed(client) => Compat::Allowed(client.to_owned()),
        spike_v5_sdk::compatibility_manifest::Admission::Unsupported => Compat::Unsupported,
        spike_v5_sdk::compatibility_manifest::Admission::NotPeer => Compat::NotPeer,
    }
}

/// Echo the pin the caller sent and name the contract that actually answered.
fn compatibility_echo(result: &mut Value, runtime: &server::Runtime, client: &str, wire: IdWire) {
    result["contractFingerprint"] = json!(client);
    result["idWire"] = json!(wire.label());
    result["compatibility"] = compatibility_identity(runtime);
}

fn compatibility_identity(runtime: &server::Runtime) -> Value {
    let (fingerprint, digest) = runtime.infrastructure.compatibility.as_ref().map(|admission| admission.served()).unwrap_or_default();
    let version =
        runtime.infrastructure.compatibility.as_ref().map_or(spike_v5_sdk::compatibility_manifest::MANIFEST_VERSION, |admission| admission.version());
    json!({"version":version,"serverFingerprint":fingerprint,"serverFactsDigest":digest})
}

/// `POST /capabilities {"compatibility": ...}`: the explicit catalog of what the manifest approves for an approved peer. Same gates as
/// the call. A version 2 catalog also names the approved resource reads, writes and jobs.
#[allow(clippy::too_many_arguments)]
async fn compatibility_discovery(
    runtime: &server::Runtime,
    facts: &Value,
    wire: IdWire,
    method: &str,
    path: &str,
    body: &Value,
    client_fingerprint: Option<&str>,
    server_fingerprint: Option<&str>,
    delegated: bool,
    deadline: tokio::time::Instant,
) -> Value {
    let refused = json!({"ok":false,"code":"WIRE.CONTRACT_MISMATCH","msg":"호환 계약 지문이 승인되지 않음"});
    let (Some(admission), Some(client), Some(server)) = (runtime.infrastructure.compatibility.as_ref(), client_fingerprint, server_fingerprint)
    else {
        return refused;
    };
    let Some(current) = compatibility_current(runtime, admission, server, wire) else { return refused };
    let allowed = match admission.select_discovery(method, path, body, client, &current) {
        Some(allowed) if !delegated && client != server && compatibility_configured(runtime) => allowed,
        _ => return refused,
    };
    if let Some(backend) = runtime.infrastructure.relational.as_ref() {
        match tokio::time::timeout_at(deadline, backend.ready()).await {
            Ok(Ok(())) => {}
            Ok(Err(code)) => return json!({"ok":false,"code":code,"msg":"capability deployment check failed"}),
            Err(_) => return json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE","msg":"capability deployment check timed out"}),
        }
    } else {
        let (Some(pool), Some(fence)) = (runtime.db_pool.as_ref(), runtime.deployment.as_ref()) else { return refused };
        let db = match pool.acquire_until(deadline).await {
            Ok(db) => db,
            Err(_) => return json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE","msg":"DB 연결 또는 pool checkout 기한 초과"}),
        };
        let fenced = check_deployment_fence(&db, facts, fence, deadline).await;
        let _ = db.release().await;
        if let Err(refusal) = fenced {
            return refusal;
        }
    }
    let surface = admission.approved_surface(client);
    let mut operations = spike_v5_sdk::operation_descriptors(facts);
    let approved_jobs: Vec<String> = surface.as_ref().map(|surface| surface.jobs.clone()).unwrap_or_default();
    if let Some(all) = operations.as_object_mut() {
        all.retain(|name, _| allowed.iter().any(|allowed| allowed == name) || approved_jobs.iter().any(|job| job == name));
    }
    let mut reply =
        json!({"ok":true,"operations":operations,"idWire":wire.label(),"contractFingerprint":client,"compatibility":compatibility_identity(runtime)});
    if admission.typed_refusal() {
        if let Some(surface) = surface {
            reply["resourceReads"] = json!(surface.resource_reads);
            reply["writes"] = json!(surface.writes);
            reply["jobs"] = json!(surface.jobs);
        }
    }
    reply
}

async fn check_deployment_fence(
    db: &tokio_postgres::Client,
    facts: &Value,
    fence: &server::DeploymentFence,
    deadline: tokio::time::Instant,
) -> Result<(), Value> {
    let checked = tokio::time::timeout_at(deadline, async {
        db.batch_execute("SET lock_timeout='2s'; SET statement_timeout='5s'").await?;
        db.query_one("SELECT pg_advisory_lock_shared(1095323725,hashtext($1))", &[&fence.schema]).await?;
        let marker = db.query_opt(&format!("SELECT facts_digest FROM {}.aip_migrate_meta WHERE singleton=true", fence.schema), &[]).await?;
        db.batch_execute("RESET lock_timeout; RESET statement_timeout").await?;
        Ok::<_, tokio_postgres::Error>(marker.map(|row| row.get::<_, String>(0)))
    })
    .await;
    match checked {
        Ok(Ok(Some(actual))) if actual == fence.expected_digest => {
            match tokio::time::timeout_at(deadline, spike_v2_read::external::matches(db, facts)).await {
                Ok(Ok(true)) => Ok(()),
                Ok(Ok(false)) => Err(json!({"ok":false,"code":"WIRE.DEPLOYMENT_CHANGED","msg":"외부 업무 schema가 배포 뒤에 바뀜"})),
                // The request is refused either way (fail closed), but a catalog read that failed or ran out of time says nothing about the
                // schema: it is the retryable outage, not a change the operator has to restart the service for.
                Ok(Err(_)) | Err(_) => Err(json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE","msg":"외부 업무 schema catalog 조회 실패"})),
            }
        }
        Ok(Ok(Some(_))) => Err(json!({"ok":false,"code":"WIRE.DEPLOYMENT_CHANGED","msg":"실행 정의와 배포 정의가 다름"})),
        Ok(Ok(None)) => Err(json!({"ok":false,"code":"WIRE.SCHEMA_MISMATCH","msg":"배포 marker 누락"})),
        Ok(Err(_)) | Err(_) => Err(json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE","msg":"배포 잠금 또는 marker 조회 실패"})),
    }
}

fn principal_key(actor: Option<i64>, wire: IdWire) -> String {
    let mut principal = actor.map_or_else(|| "anonymous".to_string(), |id| format!("actor:{id}"));
    // SEC-02: a receipt of one active tenant must never replay under another.
    principal.push_str(&tenancy::namespace());
    if wire == IdWire::Legacy {
        principal
    } else {
        format!("{principal}:ids:{}", wire.label())
    }
}

// 제어 문자는 DB text에 들어가지 못하거나(NUL) 로그·화면을 오염시키므로 key에서 받지 않는다.
fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 100 && !key.chars().any(|c| c.is_control() || invisible_format(c))
}

fn managed_file_id<'a>(mount: &hosting::ManagedFileMount, target: &'a str) -> Result<&'a str, ()> {
    let path = target.split_once('?').map_or(target, |(path, _)| path);
    let rest = path.strip_prefix(&mount.prefix).ok_or(())?.strip_prefix('/').ok_or(())?;
    if rest.len() != 36
        || !rest.bytes().enumerate().all(|(index, byte)| {
            if [8, 13, 18, 23].contains(&index) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase()
            }
        })
    {
        return Err(());
    }
    Ok(rest)
}

fn valid_managed_media_type(value: &str) -> bool {
    aip_execution::files::valid_media_type(value)
}

// 화면에 안 보이거나 표시 방향을 바꾸는 서식 문자. 같아 보이는 다른 key를 만들 수 있다.
fn invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}'
    )
}

/// Offline author tooling for the native PostgreSQL SQL-write path. Reuse
/// its structural validators, never run a transaction, worker or authorization.
/// This deliberately excludes the transport envelope and runtime preparation.
pub fn public_write_preflight(facts: &Value, req: &Value, wire: IdWire) -> Result<Value, Reject> {
    use spike_v3_write::{apply_input, bundle_ops, bundle_plan_with_bound, compose_plan, exposed, keys, parse_target, refuse_internal, TargetSpec};
    let knobs = Knobs::default();
    let mut summary = if req.get("upsert").is_some() {
        let upsert = spike_v3_write::conflict::parse_public_upsert(facts, req)?;
        let key: Vec<&str> = upsert.key.iter().map(String::as_str).collect();
        spike_v3_write::conflict::conflict_values(facts, &upsert.resource, &key, &upsert.candidate, wire)?;
        spike_v3_write::keys(&upsert.update, &["values", "expect", "input"], "upsert update")?;
        json!({"kind":"upsert","key":upsert.key,"onConflict":upsert.transition,"targetRowUpperBound":1})
    } else if req.get("atomic").is_some() {
        let ops = bundle_ops(req)?;
        let (plan, row_bound) = bundle_plan_with_bound(facts, ops, &knobs, wire)?;
        let mut kinds = Vec::with_capacity(plan.len());
        for op in ops {
            let kind = if op.get("apply").is_some() {
                "apply"
            } else if op.get("compose").is_some() {
                "compose"
            } else {
                "create"
            };
            kinds.push(kind);
        }
        json!({"kind":"atomic","operationCount":plan.len(),"operationKinds":kinds,"targetRowUpperBound":row_bound})
    } else if req.get("compose").is_some() {
        let plan = compose_plan(facts, req, wire)?;
        let mut kinds = Vec::with_capacity(plan.steps.len());
        for step in req["steps"].as_array().into_iter().flatten() {
            kinds.push(if step.get("transition").is_some() { "transition" } else { "create" });
        }
        json!({"kind":"compose","targetCount":plan.ids.len(),"stepCount":plan.steps.len(),"stepKinds":kinds,"targetRowUpperBound":plan.ids.len()*plan.steps.len()})
    } else {
        let object = req.as_object().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "request must be an object".into() })?;
        keys(object, &["apply", "target", "values", "expect", "input"], "apply request")?;
        let (res, tr, exposure) = exposed(facts, object.get("apply").and_then(Value::as_str).unwrap_or(""))?;
        refuse_internal(exposure, &knobs, object)?;
        apply_input(facts, res, tr, object, wire)?;
        match parse_target(facts, res, exposure, object.get("target").unwrap_or(&Value::Null), wire)? {
            TargetSpec::Ids(ids) => json!({"kind":"apply","targetKind":"ids","targetCount":ids.len(),"targetRowUpperBound":ids.len()}),
            TargetSpec::Where(_) => {
                let limit = exposure["bulkMaxRows"].as_i64().unwrap_or(1);
                json!({"kind":"apply","targetKind":"where","declaredTargetLimit":limit,"targetRowUpperBound":limit})
            }
        }
    };
    summary["isolation"] = json!(if spike_v3_write::write_needs_serializable(facts, req) { "serializable" } else { "read committed" });
    summary["writeDeadlineMs"] = json!(spike_v3_write::WRITE_DEADLINE_MS);
    // Match the runtime response's cache invalidation hints, not observed DB writes.
    let tags = if let Some(resource) = req["upsert"].as_str() {
        vec![resource.to_string()]
    } else if req.get("atomic").is_some() || req.get("compose").is_some() {
        bundle_tags(facts, req)
    } else {
        write_tags(facts, req["apply"].as_str().unwrap_or(""))
    };
    summary["cacheInvalidationTags"] = json!(tags);
    summary["effectsObserved"] = json!(false);
    Ok(summary)
}

/// 쓰기 요청 하나를 호출자의 트랜잭션 안에서 실행해 응답 본문을 만든다. 커밋은 호출자가 한다.
/// 형식은 키로 구분한다: `apply`(전이 하나), `atomic`(공개 동작 묶음), `compose`(대상 목록에 단계 조합).
async fn run_write(
    tx: &tokio_postgres::Transaction<'_>,
    facts: &Value,
    req: &Value,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<Value, Reject> {
    if req.get("upsert").is_some() {
        return run_public_upsert(tx, facts, req, caller, knobs, wire).await;
    }
    let emit_all = |ids: Vec<spike_v2_read::id_wire::EntityId>| ids.into_iter().map(|id| emit_entity_id(id, wire)).collect::<Result<Vec<_>, _>>();
    if req.get("atomic").is_some() || req.get("compose").is_some() {
        let out = if req.get("atomic").is_some() {
            spike_v3_write::bundle_in(tx, facts, req, caller, knobs, wire).await?
        } else {
            spike_v3_write::compose_in(tx, facts, req, caller, knobs, wire).await?
        };
        // Preserve PostgreSQL's historical omission of spans on simple bundles.
        let include_spans = req["atomic"].as_array().is_some_and(|ops| ops.iter().any(|op| op.get("compose").is_some()));
        return spike_v3_write::composite::encode_result(out, req, wire, bundle_tags(facts, req), include_spans);
    }
    let applied = apply_in_with_wire(tx, facts, req, caller, knobs, wire).await?;
    Ok(json!({
        "ok": true, "changed": emit_all(applied.changed)?, "unchanged": emit_all(applied.unchanged)?,
        "tags": write_tags(facts, req["apply"].as_str().unwrap_or("")),
    }))
}

/// Convert only the trusted internal operation result, before journal settlement and commit.
async fn run_internal_upsert(
    tx: &tokio_postgres::Transaction<'_>,
    facts: &Value,
    spec: &spike_v3_write::conflict::UpsertSpec<'_>,
    req: &Value,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<Value, Reject> {
    let candidate = req["candidate"].as_object().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "candidate required".into() })?;
    let update = req["update"].as_object().ok_or_else(|| Reject { code: "WIRE.BAD_REQUEST", msg: "update required".into() })?;
    upsert_response(tx, facts, spec, candidate, update, caller, knobs, wire).await
}

/// Public `{"upsert": ..}` request. Resource, key and transition are read from the definition, never from the request.
async fn run_public_upsert(
    tx: &tokio_postgres::Transaction<'_>,
    facts: &Value,
    req: &Value,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<Value, Reject> {
    let upsert = spike_v3_write::conflict::parse_public_upsert(facts, req)?;
    let key: Vec<&str> = upsert.key.iter().map(String::as_str).collect();
    let spec = spike_v3_write::conflict::UpsertSpec { resource: &upsert.resource, key: &key, transition: &upsert.transition };
    upsert_response(tx, facts, &spec, &upsert.candidate, &upsert.update, caller, knobs, wire).await
}

#[allow(clippy::too_many_arguments)]
async fn upsert_response(
    tx: &tokio_postgres::Transaction<'_>,
    facts: &Value,
    spec: &spike_v3_write::conflict::UpsertSpec<'_>,
    candidate: &serde_json::Map<String, Value>,
    update: &serde_json::Map<String, Value>,
    caller: &Caller,
    knobs: &Knobs,
    wire: IdWire,
) -> Result<Value, Reject> {
    use spike_v3_write::conflict::{upsert_in_with_knobs, UpsertOutcome};
    let outcome = upsert_in_with_knobs(tx, facts, spec, candidate, update, caller, wire, knobs).await?;
    let tags = [spec.resource];
    let emit_all = |ids: Vec<spike_v2_read::id_wire::EntityId>| ids.into_iter().map(|id| emit_entity_id(id, wire)).collect::<Result<Vec<_>, _>>();
    match outcome {
        UpsertOutcome::Created(id) => {
            let id = emit_entity_id(id, wire)?;
            Ok(json!({"ok":true,"outcome":"created","id":id,"created":id,"tags":tags}))
        }
        UpsertOutcome::Updated(applied) => {
            let id = applied
                .changed
                .first()
                .or(applied.unchanged.first())
                .copied()
                .ok_or_else(|| Reject { code: "WIRE.INTERNAL", msg: "upsert update targeted no row".into() })?;
            let id = emit_entity_id(id, wire)?;
            Ok(
                json!({"ok":true,"outcome":"updated","id":id,"changed":emit_all(applied.changed)?,"unchanged":emit_all(applied.unchanged)?,"tags":tags}),
            )
        }
    }
}

enum SqlWrite<'a> {
    Standard,
    InternalUpsert(&'a spike_v3_write::conflict::UpsertSpec<'a>),
}

/// Internal experiment only. No HTTP or definition-language route constructs this spec.
/// A distinct principal namespace prevents public /apply or /status from replaying this result.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub async fn handle_internal_upsert(
    db: &mut Client,
    facts: &Value,
    spec: &spike_v3_write::conflict::UpsertSpec<'_>,
    candidate: &serde_json::Map<String, Value>,
    update: &serde_json::Map<String, Value>,
    caller: &Caller,
    wire: IdWire,
    key: &str,
) -> Value {
    if !facts["externalStorage"].is_null() || encryption::needs_crypto(facts) || encryption::get_runtime_crypto().is_some() {
        return json!({"ok":false,"code":"WIRE.ADAPTER_UNSUPPORTED"});
    }
    let body = json!({
        "key":key,
        "request":{
            "internalUpsert": {"resource":spec.resource,"key":spec.key,"transition":spec.transition},
            "definition":spike_v1_fixture::digest(facts),
            "candidate":candidate,
            "update":update
        }
    });
    handle_sql_write(db, facts, &body, caller, wire, &SqlWrite::InternalUpsert(spec)).await
}

async fn handle_apply(db: &mut Client, facts: &Value, body: &Value, caller: &Caller, wire: IdWire) -> Value {
    handle_sql_write(db, facts, body, caller, wire, &SqlWrite::Standard).await
}

async fn handle_sql_write(db: &mut Client, facts: &Value, body: &Value, caller: &Caller, wire: IdWire, action: &SqlWrite<'_>) -> Value {
    let Some(key) = body["key"].as_str().filter(|k| valid_key(k)) else {
        return json!({ "ok": false, "code": "WIRE.BAD_REQUEST", "msg": "key 필요" });
    };
    let req = &body["request"];
    // Sealed columns and the journal's encrypted request form are not modelled by the upsert path: refuse instead of guessing.
    if req.get("upsert").is_some()
        && (!facts["externalStorage"].is_null() || encryption::needs_crypto(facts) || encryption::get_runtime_crypto().is_some())
    {
        return json!({"ok":false,"code":"WIRE.ADAPTER_UNSUPPORTED","msg":"upsert requires managed unencrypted PostgreSQL storage"});
    }
    let principal = match action {
        SqlWrite::Standard => principal_key(caller.actor_id, wire),
        SqlWrite::InternalUpsert(_) => format!("internal-upsert:{}", principal_key(caller.actor_id, wire)),
    };
    // This handler owns a SQL-only, idempotent transaction; bounded retries cover fully rolled-back deadlocks at either isolation level.
    // Callback-backed write extensions use a separate path and never enter this loop.
    let serializable = matches!(action, SqlWrite::InternalUpsert(_)) || spike_v3_write::write_needs_serializable(facts, req);
    let started = std::time::Instant::now();
    let commit_sent = std::sync::atomic::AtomicBool::new(false);
    let operation = async {
        let mut attempt = 0;
        loop {
            let result = apply_attempt(db, facts, key, req, &principal, caller, wire, serializable, &commit_sent, started, action).await;
            if !retryable_sql_write_result(&result, attempt) {
                return result;
            }
            attempt += 1;
            spike_v3_write::retry_backoff(attempt).await;
        }
    };
    // The direct write's own limit is a transport constant, so the request's remaining budget bounds it too.
    let expires = budget::cap(std::time::Duration::from_millis(spike_v3_write::WRITE_DEADLINE_MS));
    match tokio::time::timeout_at(expires, operation).await {
        Ok(result) => result,
        Err(_) if commit_sent.load(std::sync::atomic::Ordering::SeqCst) => json!({"ok":false,"code":"WIRE.COMMIT_UNKNOWN"}),
        Err(_) => json!({"ok":false,"code":"WIRE.DEADLINE_EXCEEDED"}),
    }
}

fn retryable_sql_write_result(result: &Value, attempt: usize) -> bool {
    result["code"] == "WIRE.CONFLICT"
        && result["msg"]
            .as_str()
            .is_some_and(|msg| spike_v3_write::retry_owned_transaction(&Reject { code: "WIRE.CONFLICT", msg: msg.to_string() }, attempt))
}

/// One owned transaction. A normal early return awaits ROLLBACK before responding;
/// timeout still drops the transaction, and only confirmed COMMIT publishes a new result.
#[allow(clippy::too_many_arguments)]
async fn apply_attempt(
    db: &mut Client,
    facts: &Value,
    key: &str,
    req: &Value,
    principal: &str,
    caller: &Caller,
    wire: IdWire,
    serializable: bool,
    commit_sent: &std::sync::atomic::AtomicBool,
    started: std::time::Instant,
    action: &SqlWrite<'_>,
) -> Value {
    let tx = match db.transaction().await {
        Ok(t) => t,
        Err(e) if spike_v3_write::connection_failed(&e) => return lost_before_commit(),
        Err(_) => return json!({ "ok": false, "code": "WIRE.INTERNAL" }),
    };
    match prepare_apply_attempt(&tx, facts, key, req, principal, caller, wire, serializable, started, action).await {
        std::ops::ControlFlow::Continue(result) => commit_attempt(tx, commit_sent, result).await,
        std::ops::ControlFlow::Break(result) => {
            // Do not let a retry or the next request race a queued, unacknowledged rollback.
            // A replay is already committed; all other early outcomes have not sent COMMIT.
            match tx.rollback().await {
                Err(error) if retryable_sql_write_result(&result, 0) => {
                    if spike_v3_write::connection_failed(&error) {
                        lost_before_commit()
                    } else {
                        json!({"ok":false,"code":"WIRE.INTERNAL"})
                    }
                }
                _ => result,
            }
        }
    }
}

/// Prepare the SQL-only transaction. Break returns an early wire response (including a replay);
/// Continue carries the new result which still needs a confirmed COMMIT.
#[allow(clippy::too_many_arguments)]
async fn prepare_apply_attempt(
    tx: &tokio_postgres::Transaction<'_>,
    facts: &Value,
    key: &str,
    req: &Value,
    principal: &str,
    caller: &Caller,
    wire: IdWire,
    serializable: bool,
    started: std::time::Instant,
    action: &SqlWrite<'_>,
) -> std::ops::ControlFlow<Value, Value> {
    use std::ops::ControlFlow::{Break, Continue};
    let s = sqlgen::schema();
    let ms = match spike_v3_write::remaining_write_ms(started) {
        Ok(ms) => ms,
        Err(error) => return Break(err(error)),
    };
    if let Err(error) = tx
        .batch_execute(&format!(
            "{}; SET LOCAL statement_timeout = '{ms}ms'; SET LOCAL TimeZone = 'UTC'",
            spike_v3_write::isolation_sql(serializable)
        ))
        .await
    {
        return Break(if spike_v3_write::connection_failed(&error) {
            lost_before_commit()
        } else {
            err(classify_write_error("세션 설정", error))
        });
    }
    // 같은 키가 이미 커밋됐으면 다시 실행하지 않고 저장된 결과를 준다. 같은 키에 다른 요청이면 거부.
    // 동시에 같은 키가 오면 키 행 잠금으로 하나씩 처리한다.
    if let Err(error) = tx.execute("SELECT pg_advisory_xact_lock(hashtext($1))", &[&format!("{principal}:{key}")]).await {
        return Break(if spike_v3_write::connection_failed(&error) {
            lost_before_commit()
        } else {
            err(classify_write_error("멱등 잠금", error))
        });
    }
    // 조회 오류를 버리면 이미 중단된 트랜잭션에서 다음 문장이 25P02로 실패해 재시도 가능한 충돌이 WIRE.INTERNAL로 바뀐다.
    if let Err(error) = spike_v3_write::refresh_write_timeout(tx, started).await {
        return Break(err(error));
    }
    let stored = match tx
        .query_opt(format!("SELECT request, result::text FROM {s}.aip_idem WHERE principal = $1 AND key = $2").as_str(), &[&principal, &key])
        .await
    {
        Ok(stored) => stored,
        Err(error) if spike_v3_write::connection_failed(&error) => return Break(lost_before_commit()),
        Err(error) => return Break(err(classify_write_error("멱등 조회", error))),
    };
    if let Some(row) = stored {
        let (stored_req, result): (String, String) = (row.get(0), row.get(1));
        let matches = match encryption::stored_request_matches(facts, &stored_req, req, s, principal, key) {
            Ok(matches) => matches,
            Err(e) => return Break(err(Reject { code: e.code, msg: e.msg })),
        };
        if !matches {
            return Break(json!({ "ok": false, "code": "WIRE.IDEMPOTENCY_MISMATCH", "msg": "같은 키에 다른 요청" }));
        }
        let Ok(mut v) = serde_json::from_str::<Value>(&result) else {
            return Break(json!({ "ok": false, "code": "WIRE.INTERNAL", "msg": "저장된 멱등 결과를 읽을 수 없음" }));
        };
        if v["ok"] != true {
            return Break(json!({"ok":false,"code":"WIRE.INTERNAL","msg":"완료된 멱등 결과 없음"}));
        }
        v["replayed"] = json!(true);
        return Break(v);
    }
    // Claim the same unique journal key that write extensions claim, before any
    // business statement. A concurrent extension may not use our advisory lock.
    // A stale SERIALIZABLE snapshot can also miss a committed claim. In either
    // case the failed INSERT aborts this transaction; retry with a fresh snapshot.
    let req_to_store = match encryption::journal_request(facts, req, s, principal, key) {
        Ok(request) => request,
        Err(e) => return Break(err(Reject { code: e.code, msg: e.msg })),
    };
    if let Err(error) = spike_v3_write::refresh_write_timeout(tx, started).await {
        return Break(err(error));
    }
    if let Err(error) = tx
        .execute(
            &format!("INSERT INTO {s}.aip_idem (principal, key, request, result) VALUES ($1, $2, $3, '{{}}'::jsonb)"),
            &[&principal, &key, &req_to_store],
        )
        .await
    {
        return Break(match error.code().map(|c| c.code()) {
            Some("23505") => err(spike_v3_write::serialization_conflict("멱등 선점")),
            _ if spike_v3_write::connection_failed(&error) => lost_before_commit(),
            _ => err(classify_write_error("멱등 선점", error)),
        });
    }
    let mut knobs = Knobs {
        audit_via: Some("apply"),
        audit_key: Some(key.to_string()),
        fresh_now_after_lock: true,
        delegation: spike_v3_write::delegation::current(caller.actor_id, "apply"),
        ..Knobs::default()
    };
    // Sealed path: the writer seals encrypted cells, maintains blind indexes and chooses ids itself, inside this transaction.
    encryption::seal_knobs(facts, &mut knobs);
    let mut write_req = req.clone();
    // The process-local prototype ring only applies when no boundary seals (a deployment with encrypted fields never serves with it).
    if let (true, Some(crypto)) = (knobs.seal.is_none(), encryption::get_runtime_crypto()) {
        if let Err(e) = encryption::resolve_row_ids_for_create(tx, facts, &mut write_req).await {
            return Break(err(Reject { code: e.code, msg: e.msg }));
        }
        write_req = match encryption::encrypt_request_for_write(facts, &write_req, &crypto, s, "0") {
            Ok(r) => r,
            Err(e) => return Break(err(Reject { code: e.code, msg: e.msg })),
        };
    }
    // 전이 하나, 묶음(atomic), 조합(compose)은 같은 트랜잭션·같은 멱등 키·같은 커밋 시점 검사를 쓴다.
    if let Err(error) = spike_v3_write::refresh_write_timeout(tx, started).await {
        return Break(err(error));
    }
    let executed = match action {
        SqlWrite::Standard => run_write(tx, facts, &write_req, caller, &knobs, wire).await,
        SqlWrite::InternalUpsert(spec) => run_internal_upsert(tx, facts, spec, &write_req, caller, &knobs, wire).await,
    };
    let result = match executed {
        Ok(result) => result,
        Err(e) => return Break(err(spike_v3_write::before_commit_rejection(tx, e))),
    };
    if let Err(error) = spike_v3_write::refresh_write_timeout(tx, started).await {
        return Break(err(error));
    }
    if let Err(e) = checks_in(tx, facts, caller, &knobs).await {
        return Break(err(spike_v3_write::before_commit_rejection(tx, e)));
    }
    // SEC-07: a grant the write relied on must still be valid at the moment of commit.
    if let Err(e) = spike_v3_write::delegation::recheck_before_commit(tx, knobs.delegation.as_ref()).await {
        return Break(err(spike_v3_write::before_commit_rejection(tx, e)));
    }
    if let Err(error) = spike_v3_write::refresh_write_timeout(tx, started).await {
        return Break(err(error));
    }
    // SEC-05: lease the request's principal row until this transaction ends; a revocation committed earlier refuses the write here.
    if let Err(e) = spike_v3_write::lease::recheck_before_commit(tx).await {
        return Break(err(spike_v3_write::before_commit_rejection(tx, e)));
    }
    if let Err(error) = spike_v3_write::refresh_write_timeout(tx, started).await {
        return Break(err(error));
    }
    match tx
        .execute(&format!("UPDATE {s}.aip_idem SET result=$3::text::jsonb WHERE principal=$1 AND key=$2"), &[&principal, &key, &result.to_string()])
        .await
    {
        Ok(1) => {}
        Ok(_) => return Break(json!({"ok":false,"code":"WIRE.INTERNAL"})),
        Err(error) if spike_v3_write::connection_failed(&error) => return Break(lost_before_commit()),
        Err(error) => return Break(err(classify_write_error("멱등 기록", error))),
    }
    if let Err(error) = spike_v3_write::refresh_write_timeout(tx, started).await {
        return Break(err(error));
    }
    if !spike_v3_write::remaining_write_ms(started).is_ok_and(|ms| ms >= spike_v3_write::COMMIT_MARGIN_MS) {
        return Break(json!({"ok":false,"code":"WIRE.DEADLINE_EXCEEDED"}));
    }
    Continue(result)
}

/// COMMIT 전에 연결을 잃은 실패를 wire 응답으로 바꾼다. 분류 규칙은 `spike_v3_write`의 공통 함수가 정한다.
fn lost_before_commit() -> Value {
    json!({"ok":false,"code":spike_v3_write::lost_before_commit().code})
}

/// COMMIT 한 번을 보내고 결과를 분류한다.
#[doc(hidden)]
pub async fn commit_attempt(tx: tokio_postgres::Transaction<'_>, commit_sent: &std::sync::atomic::AtomicBool, result: Value) -> Value {
    use spike_v3_write::CommitFailure;
    match spike_v3_write::send_commit(tx, || commit_sent.store(true, std::sync::atomic::Ordering::SeqCst)).await {
        Ok(()) => result,
        Err(CommitFailure::NotSent) => lost_before_commit(),
        // COMMIT 응답 전에 PostgreSQL 연결이 닫히면 서버가 커밋했는지 이 연결로는 알 수 없다.
        Err(CommitFailure::Unknown) => json!({"ok":false,"code":"WIRE.COMMIT_UNKNOWN"}),
        Err(CommitFailure::Rejected(e)) => {
            // 직렬화 실패로 커밋이 거절되면 커밋되지 않았다. 재시도 구간에서 다시 보내기 전에 표지를 내린다.
            if matches!(e.code().map(|c| c.code()), Some("40001") | Some("40P01")) {
                commit_sent.store(false, std::sync::atomic::Ordering::SeqCst);
            }
            err(classify_write_error("커밋", e))
        }
    }
}

#[doc(hidden)]
pub async fn handle(db: &mut Client, facts: &Value, path: &str, body: &Value, caller: &Caller, wire: IdWire) -> Value {
    match path {
        "/read" => {
            let mut query = body["query"].clone();
            let s = sqlgen::schema();
            let crypto = match encryption::ReadCrypto::new(facts) {
                Ok(crypto) => crypto,
                Err(e) => return err(Reject { code: e.code, msg: e.msg }),
            };
            crypto.prepare(facts, &mut query, s);
            match plan_read_with_wire(facts, &query, caller, wire) {
                Ok(p) => match budget::timeout_declared(std::time::Duration::from_millis(p.deadline_ms), execute(db, &p)).await {
                    Ok(Ok(rows)) => {
                        let rows = match crypto.finish_opened(db, facts, rows, &p, wire, s).await {
                            Ok(rows) => rows,
                            Err(e) => return err(Reject { code: e.code, msg: e.msg }),
                        };
                        // 현재 Ctx는 now를 반드시 이 값으로 바인딩한다. 같은 값의 일반 필터는 보수적으로 미캐시.
                        let time_dependent = p.params.iter().any(|v| v.as_deref() == Some(caller.now.as_str()));
                        json!({ "ok": true, "rows": rows, "deps": p.deps, "maxAgeMs": if time_dependent { 0 } else { READ_CACHE_MS } })
                    }
                    Ok(Err(e)) => err(e),
                    Err(_) => json!({"ok":false,"code":"WIRE.DEADLINE_EXCEEDED"}),
                },
                Err(e) => err(e),
            }
        }
        "/apply" => handle_apply(db, facts, body, caller, wire).await,
        "/status" => {
            let principal = principal_key(caller.actor_id, wire);
            let Some(key) = body["key"].as_str().filter(|k| valid_key(k)) else {
                return json!({ "ok": false, "code": "WIRE.BAD_REQUEST", "msg": "key 필요" });
            };
            let q = format!("SELECT request, result::text FROM {}.aip_idem WHERE principal = $1 AND key = $2", sqlgen::schema());
            match budget::timeout(server::DB_PREFLIGHT_TIMEOUT, db.query_opt(q.as_str(), &[&principal, &key])).await {
                // 키만으로 결과를 주지 않는다. 같은 요청인지 확인한다(r7 R7-01).
                Ok(Ok(Some(r))) => {
                    let stored_req: String = r.get(0);
                    let matches = match encryption::stored_request_matches(facts, &stored_req, &body["request"], sqlgen::schema(), &principal, key) {
                        Ok(matches) => matches,
                        Err(e) => return err(Reject { code: e.code, msg: e.msg }),
                    };
                    if !matches {
                        json!({ "ok": false, "code": "WIRE.IDEMPOTENCY_MISMATCH", "msg": "같은 키에 다른 요청" })
                    } else {
                        let Ok(mut v) = serde_json::from_str::<Value>(&r.get::<_, String>(1)) else {
                            return json!({ "ok": false, "code": "WIRE.INTERNAL", "msg": "저장된 멱등 결과를 읽을 수 없음" });
                        };
                        if v["ok"] != true {
                            return json!({"ok":false,"code":"WIRE.INTERNAL","msg":"완료된 멱등 결과 없음"});
                        }
                        v["replayed"] = json!(true);
                        v
                    }
                }
                // 조회 시점에 커밋된 결과가 없다는 뜻일 뿐, 진행 중일 수 있다(r7 R7-02). 확정은 같은 키 재요청으로 한다.
                Ok(Ok(None)) => json!({ "ok": false, "code": "WIRE.NOT_FOUND" }),
                Ok(Err(_)) | Err(_) => json!({ "ok": false, "code": "WIRE.DB_UNAVAILABLE" }),
            }
        }
        _ => json!({ "ok": false, "code": "WIRE.NOT_FOUND" }),
    }
}

pub const MAX_BODY: usize = 1 << 20;
/// Existing canonical base64 envelope budget for managed client/job files.
pub const MAX_MANAGED_UPLOAD_BYTES: usize = 768 * 1024 - 1024;
pub const MAX_HEADER_LINE: usize = 8 << 10;
pub const MAX_HEADERS: usize = 16 << 10;
pub const MAX_TOKEN: usize = 4 << 10;

async fn header_line(rd: &mut (impl tokio::io::AsyncBufRead + Unpin), line: &mut String, deadline: tokio::time::Instant) -> Result<(), &'static str> {
    let read = tokio::time::timeout_at(deadline, (&mut *rd).take((MAX_HEADER_LINE + 1) as u64).read_line(line)).await;
    match read {
        Err(_) => Err("WIRE.REQUEST_TIMEOUT"),
        Ok(Ok(n)) if n > 0 && n <= MAX_HEADER_LINE && line.ends_with("\r\n") => Ok(()),
        _ => Err("WIRE.BAD_REQUEST"),
    }
}

// HTTP optional whitespace is SP / HTAB, not Unicode whitespace. Preserve
// all other field-value bytes so signature, token and framing validation
// see the same data. Never normalize whitespace in a field name.
fn header_field(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.strip_suffix("\r\n")?.split_once(':')?;
    Some((name, value.trim_matches([' ', '\t'])))
}

fn v_length_over_limit(header: &str) -> bool {
    header_field(header).and_then(|(_, value)| value.strip_prefix("Bearer ")).is_some_and(|token| token.len() > MAX_TOKEN)
}

/// What a server-session deployment adds to a preflight's allowed headers: the marker header it accepts. Empty otherwise, so the preflight
/// of every other deployment is unchanged. The credentials grant is not added here: `Response::credentials` makes `reply_with_status`
/// add it exactly once for service routes, and the `/auth/*` preflight adds its own below (a duplicate value is refused by browsers).
fn session_cookie_cors(enabled: bool) -> &'static str {
    if enabled {
        ", x-aip-session"
    } else {
        ""
    }
}

struct Response<W> {
    writer: W,
    origin: Option<String>,
    private_object: bool,
    head_only: bool,
    /// The reply carries the origin's credentials grant: a server-session deployment, whose cookie travels on every service route.
    credentials: bool,
    /// Set when the request's credential was the session cookie: the `Set-Cookie` that clears it, sent with a refusal of that credential.
    clear_session: Option<String>,
    deadline: tokio::time::Instant,
    /// Request id and the line logged when the request ends (dropped with the response).
    trace: trace::Trace,
}

async fn reply(w: &mut Response<impl AsyncWriteExt + Unpin>, out: &str) {
    if w.private_object {
        reply_object(w, out).await;
    } else {
        reply_with_headers(w, out, "vary: Origin\r\n").await;
    }
}

async fn reply_object(w: &mut Response<impl AsyncWriteExt + Unpin>, out: &str) {
    reply_with_headers(w, out, "cache-control: private, no-store\r\nx-content-type-options: nosniff\r\nvary: Origin\r\n").await;
}

async fn reply_with_headers(w: &mut Response<impl AsyncWriteExt + Unpin>, out: &str, extra: &str) {
    reply_with_status(w, "200 OK", out, extra).await;
}

/// Prometheus scrapes read text, not the JSON envelope; the body never carries request data.
async fn reply_metrics(w: &mut Response<impl AsyncWriteExt + Unpin>, body: String) {
    w.trace.record("200 OK", "");
    let headers = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/plain; version=0.0.4\r\ncontent-length: {}\r\nconnection: close\r\ncache-control: no-store\r\nx-request-id: {}\r\n\r\n",
        body.len(),
        w.trace.id()
    );
    let head_only = w.head_only;
    let write = async {
        w.writer.write_all(headers.as_bytes()).await?;
        if !head_only {
            w.writer.write_all(body.as_bytes()).await?;
        }
        w.writer.flush().await
    };
    let _ = tokio::time::timeout_at(w.deadline, write).await;
}

// JSON responses may depend on the principal, deployment and current row policies.
// Never let intermediaries store them by default.
fn json_cache_header(extra: &str) -> &'static str {
    if extra.lines().any(|line| line.split_once(':').is_some_and(|(name, _)| name.eq_ignore_ascii_case("cache-control"))) {
        ""
    } else {
        "cache-control: private, no-store\r\n"
    }
}

async fn reply_with_status(w: &mut Response<impl AsyncWriteExt + Unpin>, status: &str, out: &str, extra: &str) {
    let out = match serde_json::from_str::<serde_json::Value>(out) {
        Ok(serde_json::Value::Object(mut body)) if body.get("ok").and_then(serde_json::Value::as_bool) == Some(false) => {
            let retry = body.get("code").and_then(serde_json::Value::as_str).and_then(wire_codes::lookup).map_or("never", |info| info.retry.name());
            body.insert("retry".into(), retry.into());
            body.insert("requestId".into(), w.trace.id().into());
            std::borrow::Cow::Owned(serde_json::Value::Object(body).to_string())
        }
        _ => std::borrow::Cow::Borrowed(out),
    };
    w.trace.record(status, &out);
    // A browser reads x-request-id only when the reply exposes it.
    let credentials = if w.credentials { "access-control-allow-credentials: true\r\n" } else { "" };
    let dead_session = w.clear_session.as_deref().filter(|_| {
        serde_json::from_str::<serde_json::Value>(&out)
            .ok()
            .is_some_and(|body| matches!(body.get("code").and_then(serde_json::Value::as_str), Some("WIRE.UNAUTHENTICATED" | "WIRE.TOKEN_EXPIRED")))
    });
    let dead_session = dead_session.map(|clear| format!("set-cookie: {clear}\r\n")).unwrap_or_default();
    let origin = w
        .origin
        .as_ref()
        .map(|origin| format!("access-control-allow-origin: {origin}\r\naccess-control-expose-headers: x-request-id\r\n{credentials}"))
        .unwrap_or_default();
    let request_id = w.trace.id();
    let cache = json_cache_header(extra);
    let headers = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\nx-request-id: {request_id}\r\n{origin}{cache}{dead_session}{extra}\r\n",
        out.len()
    );
    let deadline = w.deadline;
    let private_object = w.private_object;
    if private_object && tokio::time::Instant::now() >= deadline {
        return;
    }
    let head_only = w.head_only;
    let write = async {
        w.writer.write_all(headers.as_bytes()).await?;
        if !head_only {
            w.writer.write_all(out.as_bytes()).await?;
        }
        w.writer.flush().await
    };
    // Private data stays within its ingress deadline; other routes retain their send window.
    if private_object {
        let _ = tokio::time::timeout_at(deadline, write).await;
    } else {
        let _ = tokio::time::timeout(server::REQUEST_TIMEOUT, write).await;
    }
}

/// Binds `(actor, tenant)` to the request when the caller named an active tenant and holds an active membership of it. Unknown tenant,
/// revoked member and stranger all answer `WIRE.TENANT_FORBIDDEN`, so a caller cannot probe which tenants exist.
pub(crate) async fn resolve_tenant(
    runtime: &server::Runtime,
    session: Option<&auth::Session>,
    header: Option<&str>,
    deadline: tokio::time::Instant,
) -> Result<(), &'static str> {
    let tenancy = runtime.infrastructure.tenancy.as_ref();
    let (Some(raw), Some(tenancy)) = (header, tenancy) else {
        // An intent sent to a server that has no tenant model is not silently dropped: the caller would read unfenced data.
        return if header.is_some() { Err("WIRE.TENANT_UNSUPPORTED") } else { Ok(()) };
    };
    let Some(session) = session else { return Err("WIRE.TENANT_FORBIDDEN") };
    let Some(tenant) = tenancy::canonical_tenant(tenancy.model.root_kind(), raw) else { return Err("WIRE.BAD_REQUEST") };
    let actor = session.actor_resource_id.clone().unwrap_or_else(|| session.actor_id.to_string());
    // Boxed: `serve_request` is one very large future, and a debug build would otherwise carry this one's frame on the worker stack.
    if !Box::pin(tenant_is_member(runtime, &actor, &tenant, deadline)).await? {
        return Err("WIRE.TENANT_FORBIDDEN");
    }
    let context = tenancy::TenantContext { actor, tenant };
    // Naming the same tenant again (a path that resolved it early) is fine; a different one never replaces the first.
    if tenancy::current().as_ref() == Some(&context) || tenancy::bind(context) {
        Ok(())
    } else {
        Err("WIRE.INTERNAL")
    }
}

/// Whether `actor` holds an active membership of `tenant` right now, answered by the adapter's own database. `Err` is a bounded
/// "could not tell" (fail closed).
pub(crate) async fn tenant_is_member(
    runtime: &server::Runtime,
    actor: &str,
    tenant: &str,
    deadline: tokio::time::Instant,
) -> Result<bool, &'static str> {
    let tenancy = runtime.infrastructure.tenancy.as_ref().ok_or("WIRE.TENANT_UNSUPPORTED")?;
    if let Some(membership) = runtime.infrastructure.tenant_membership.as_ref() {
        // An adapter with its own database (MySQL) answers from it.
        return tokio::time::timeout_at(deadline, membership.is_member(actor, tenant, deadline))
            .await
            .map_err(|_| "WIRE.DB_UNAVAILABLE")?
            .map_err(|_| "WIRE.DB_UNAVAILABLE");
    }
    let Some(pool) = runtime.db_pool.as_ref() else { return Err("WIRE.DB_UNAVAILABLE") };
    tokio::time::timeout_at(deadline, async {
        let db = pool.acquire_until(deadline).await.map_err(|_| "WIRE.DB_UNAVAILABLE")?;
        let member = tenancy::is_member(&tenancy.model, &db, &tenancy.schema, actor, tenant).await.map_err(|_| "WIRE.DB_UNAVAILABLE");
        db.release().await.map_err(|_| "WIRE.DB_UNAVAILABLE")?;
        member
    })
    .await
    .map_err(|_| "WIRE.DB_UNAVAILABLE")?
}

/// Re-asks the question for the tenant the request or connection is bound to: a long-lived step (a stream poll, an object transfer, a
/// stream run) calls this between units of work so a membership revoked meanwhile ends it with `WIRE.TENANT_FORBIDDEN`, instead of
/// relying on the fence alone to return empty answers. A request without an active tenant has nothing to re-check.
pub(crate) async fn recheck_tenant(runtime: &server::Runtime, deadline: tokio::time::Instant) -> Result<(), &'static str> {
    let Some(context) = tenancy::current() else { return Ok(()) };
    if tenant_is_member(runtime, &context.actor, &context.tenant, deadline).await? {
        Ok(())
    } else {
        Err("WIRE.TENANT_FORBIDDEN")
    }
}

/// The named actions of a data request, as the policies spell them: a read resource (`Note`) or aggregate (`Note.total`), a
/// transition (`Note.close`), `Resource.$create`, `Resource.$compose`, `Resource.$upsert`, an extension (`Note.closeNow`) or
/// an operation name. A bundle contributes one entry per step.
fn request_actions(path: &str, body: &Value) -> Vec<String> {
    fn collect(op: &Value, out: &mut Vec<String>) {
        if let Some(name) = op["apply"].as_str() {
            out.push(name.to_owned());
        } else if let Some(name) = op["extension"].as_str() {
            out.push(name.to_owned());
        } else if let Some(resource) = op["create"].as_str() {
            out.push(format!("{resource}.$create"));
        } else if let Some(resource) = op["compose"].as_str() {
            out.push(format!("{resource}.$compose"));
        } else if let Some(resource) = op["upsert"].as_str() {
            out.push(format!("{resource}.$upsert"));
        }
    }
    let mut out = Vec::new();
    match path {
        "/read" => {
            let query = &body["query"];
            if let Some(name) = query["aggregate"].as_str() {
                out.push(name.to_owned());
            } else if let Some(resource) = query["read"].as_str() {
                out.push(resource.to_owned());
            }
        }
        "/apply" => {
            let request = &body["request"];
            match request["atomic"].as_array() {
                Some(steps) => steps.iter().take(256).for_each(|step| collect(step, &mut out)),
                None => collect(request, &mut out),
            }
        }
        "/extension" => out.extend(body["extension"].as_str().map(str::to_owned)),
        "/operation" => out.extend(body["operation"].as_str().map(str::to_owned)),
        _ => {}
    }
    out
}

#[allow(clippy::too_many_arguments)]
async fn enforce_action_admission(
    w: &mut Response<impl AsyncWriteExt + Unpin>,
    runtime: &server::Runtime,
    session: Option<&auth::Session>,
    route: admission::Route,
    facts: &Value,
    path: &str,
    body: &Value,
    wire: IdWire,
    deadline: tokio::time::Instant,
) -> bool {
    let Some(admission) = runtime.admission.as_ref() else { return false };
    let actions = request_actions(path, body);
    let cost = if path == "/read" && admission.wants_cost(route) {
        // The estimate needs only the plan, which the handler computes again; the placeholder `now` never reaches a database.
        let caller = Caller { actor_id: session.map(|s| s.actor_id), now: "1970-01-01 00:00:00+00".to_owned() };
        plan_read_with_wire(facts, &body["query"], &caller, wire).ok().map(|plan| plan.cost)
    } else {
        None
    };
    let outcome = admission.check_actions(&admission::principal(session), route, &actions, cost, deadline).await;
    reply_admission_outcome(w, outcome).await
}

async fn enforce_admission(
    w: &mut Response<impl AsyncWriteExt + Unpin>,
    runtime: &server::Runtime,
    session: Option<&auth::Session>,
    route: admission::Route,
    deadline: tokio::time::Instant,
) -> bool {
    let Some(admission) = runtime.admission.as_ref() else { return false };
    let outcome = admission.check(&admission::principal(session), route, deadline).await;
    reply_admission_outcome(w, outcome).await
}

async fn reply_admission_outcome(
    w: &mut Response<impl AsyncWriteExt + Unpin>,
    outcome: Result<admission::Outcome, admission::AdmissionError>,
) -> bool {
    match outcome {
        Ok(admission::Outcome::Allowed) => false,
        Ok(admission::Outcome::Limited { retry_after_ms }) => {
            let retry_after_secs = retry_after_ms.saturating_add(999).saturating_div(1000).max(1);
            let extra = if w.private_object {
                format!("cache-control: private, no-store\r\nx-content-type-options: nosniff\r\nvary: Origin\r\nRetry-After: {retry_after_secs}\r\n")
            } else {
                format!("vary: Origin\r\nRetry-After: {retry_after_secs}\r\n")
            };
            reply_with_status(w, "429 Too Many Requests", &json!({"ok":false,"code":"WIRE.RATE_LIMITED","msg":"요청 한도 초과"}).to_string(), &extra)
                .await;
            true
        }
        Err(_) => {
            let extra = if w.private_object {
                "cache-control: private, no-store\r\nx-content-type-options: nosniff\r\nvary: Origin\r\n"
            } else {
                "cache-control: no-store\r\nvary: Origin\r\n"
            };
            reply_with_status(
                w,
                "503 Service Unavailable",
                &json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE","msg":"rate limit 저장소를 사용할 수 없음"}).to_string(),
                extra,
            )
            .await;
            true
        }
    }
}

async fn reply_managed_file<W: AsyncWriteExt + Unpin>(
    writer: &mut W,
    method: &str,
    id: &str,
    media_type: &str,
    bytes: &[u8],
    origin: Option<&str>,
    deadline: tokio::time::Instant,
) -> std::io::Result<()> {
    if !valid_managed_media_type(media_type) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid stored media type"));
    }
    let extra = cors::actual_response_headers(origin);
    let head = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {media_type}\r\ncontent-length: {}\r\ncontent-disposition: attachment; filename=\"{id}\"\r\ncache-control: private, no-store\r\nx-content-type-options: nosniff\r\n{extra}connection: close\r\n\r\n",
        bytes.len()
    );
    tokio::time::timeout_at(deadline, async {
        writer.write_all(head.as_bytes()).await?;
        if method != "HEAD" {
            writer.write_all(bytes).await?;
        }
        writer.flush().await
    })
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "managed file response deadline exceeded"))?
}

async fn verify_session(
    token: Option<&str>,
    keys: &auth::Keyring,
    runtime: &server::Runtime,
    deadline: tokio::time::Instant,
) -> Result<Option<auth::Session>, auth::AuthError> {
    let Some(token) = token else { return Ok(None) };
    let verification = match &runtime.authenticator {
        None => keys.verify_session(token),
        Some(provider) => match tokio::time::timeout_at(deadline, provider.verify_session(token)).await {
            Ok(result) => result,
            Err(_) => Err(auth::AuthError::Unavailable),
        },
    };
    verification.map(Some)
}

/// Inbound webhook: authenticate the provider by signature over the exact bytes, then accept a durable job
/// as the configured service principal. Status codes follow provider retry conventions (2xx accepted,
/// 4xx permanent, 503 retry later) instead of the JSON-only envelope used by AIP clients.
#[allow(clippy::too_many_arguments)]
async fn serve_webhook<R: tokio::io::AsyncRead + Unpin>(
    w: &mut Response<impl AsyncWriteExt + Unpin>,
    rd: &mut R,
    webhook: &triggers::Webhook,
    method: &str,
    len: Option<usize>,
    headers: &[(String, String)],
    facts: &Value,
    wire: IdWire,
    runtime: &server::Runtime,
    deadline: tokio::time::Instant,
) {
    let fail = |code: &str| json!({"ok":false,"code":code}).to_string();
    if method != "POST" {
        return reply_with_status(w, "405 Method Not Allowed", &fail("WIRE.BAD_REQUEST"), "allow: POST\r\n").await;
    }
    let Some(len) = len else { return reply_with_status(w, "411 Length Required", &fail("WIRE.BAD_REQUEST"), "").await };
    if len > webhook.max_body_bytes {
        metrics::observe_webhook_inbound(&webhook.name, "too_large");
        return reply_with_status(w, "413 Payload Too Large", &fail("WIRE.PAYLOAD_TOO_LARGE"), "").await;
    }
    let mut body = vec![0; len];
    match tokio::time::timeout_at(deadline, rd.read_exact(&mut body)).await {
        Err(_) => return reply_with_status(w, "408 Request Timeout", &fail("WIRE.REQUEST_TIMEOUT"), "").await,
        Ok(Err(_)) => return,
        Ok(Ok(_)) => {}
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let observe = |outcome: &'static str| metrics::observe_webhook_inbound(&webhook.name, outcome);
    let delivery = match triggers::verify_keyed(webhook, headers, &body, now) {
        Ok((delivery, key)) => {
            metrics::observe_webhook_secret(&webhook.name, key > 0);
            delivery
        }
        Err(triggers::Rejection::Stale) => {
            observe("stale");
            return reply_with_status(w, "401 Unauthorized", &fail("WIRE.SIGNATURE_EXPIRED"), "").await;
        }
        Err(triggers::Rejection::Signature) => {
            observe("bad_signature");
            return reply_with_status(w, "401 Unauthorized", &fail("WIRE.SIGNATURE_INVALID"), "").await;
        }
    };
    let Ok(text) = String::from_utf8(body) else {
        observe("bad_request");
        return reply_with_status(w, "400 Bad Request", &fail("WIRE.BAD_VALUE"), "").await;
    };
    // The webhook authenticates its configured service principal, not a subject
    // chosen by a request header. Verify its signature first; never enqueue a
    // delegated-looking delivery as an ordinary service job.
    if headers.iter().any(|(name, _)| name == "x-aip-on-behalf-of") {
        return reply_with_status(w, "403 Forbidden", &fail("WIRE.FORBIDDEN"), "").await;
    }
    let key = triggers::webhook_key(&webhook.name, &delivery);
    let input = json!({"body":text});
    // A relational adapter owns its job storage; the PostgreSQL path accepts the job itself.
    // A slow accept can cross the provider's request deadline. The job may
    // already have committed, so respond retryably under the same delivery key.
    let submitted = match tokio::time::timeout_at(deadline, async {
        match &runtime.infrastructure.relational_jobs {
            Some(jobs) => jobs.submit_service(&webhook.principal, &webhook.operation, &input, &key).await,
            None => durable::submit_as_service(runtime, facts, wire, &webhook.principal, &webhook.operation, &input, &key, None).await,
        }
    })
    .await
    {
        Ok(result) => result,
        Err(_) => Err("WIRE.COMMIT_UNKNOWN"),
    };
    match submitted {
        Ok(run) => {
            // The store knows whether the delivery key already had a run, on every instance and both relational adapters.
            observe(if run.replayed { "redelivered" } else { "accepted" });
            reply_with_status(w, "202 Accepted", &json!({"ok":true,"id":run.id,"state":run.state}).to_string(), "").await
        }
        Err("WIRE.IDEMPOTENCY_MISMATCH") => {
            observe("conflict");
            reply_with_status(w, "409 Conflict", &fail("WIRE.IDEMPOTENCY_MISMATCH"), "").await
        }
        Err("WIRE.BAD_VALUE") => {
            observe("bad_request");
            reply_with_status(w, "400 Bad Request", &fail("WIRE.BAD_VALUE"), "").await
        }
        // The delivery fits the body limit but not the job input limit once JSON escaping is applied; retrying cannot help.
        Err("WIRE.PAYLOAD_TOO_LARGE") => {
            observe("too_large");
            reply_with_status(w, "413 Payload Too Large", &fail("WIRE.PAYLOAD_TOO_LARGE"), "").await
        }
        Err("WIRE.QUOTA_EXCEEDED") => {
            observe("quota");
            reply_with_status(w, "429 Too Many Requests", &fail("WIRE.QUOTA_EXCEEDED"), "retry-after: 60\r\n").await
        }
        // BIZ-03: the operation's declared `require` refused this delivery. The answer stays the same until the business state
        // changes, so the provider must not treat it as an outage (no 503, no retry-after).
        Err("WIRE.RULE_REFUSED") => {
            observe("bad_request");
            reply_with_status(w, "422 Unprocessable Entity", &fail("WIRE.RULE_REFUSED"), "").await
        }
        Err(code) => {
            observe("unavailable");
            reply_with_status(w, "503 Service Unavailable", &fail(code), "retry-after: 30\r\n").await
        }
    }
}

/// The `/auth/*` routes: bounded JSON in, the adapter's decision out. Replies are never cached and carry the origin's credentials grant,
/// because the refresh cookie travels on them.
#[allow(clippy::too_many_arguments)]
async fn serve_credentials<R: tokio::io::AsyncRead + Unpin>(
    w: &mut Response<impl AsyncWriteExt + Unpin>,
    rd: &mut R,
    method: &str,
    path: &str,
    len: Option<usize>,
    content_type: Option<&str>,
    headers: &[(String, String)],
    runtime: &server::Runtime,
) {
    let fail = |code: &str| json!({"ok":false,"code":code}).to_string();
    let no_store = "cache-control: no-store\r\n";
    let Some(adapter) = runtime.infrastructure.credential_auth.as_ref() else {
        return reply_with_status(w, "404 Not Found", &fail("WIRE.NOT_FOUND"), "").await;
    };
    if method != "POST" {
        return reply_with_status(w, "405 Method Not Allowed", &fail("WIRE.BAD_REQUEST"), "allow: POST\r\ncache-control: no-store\r\n").await;
    }
    let length = len.unwrap_or(0);
    if length > credential_auth::MAX_BODY {
        return reply_with_status(w, "413 Payload Too Large", &fail("WIRE.PAYLOAD_TOO_LARGE"), no_store).await;
    }
    let mut raw = vec![0; length];
    match tokio::time::timeout_at(w.deadline, rd.read_exact(&mut raw)).await {
        Err(_) => return reply_with_status(w, "408 Request Timeout", &fail("WIRE.REQUEST_TIMEOUT"), no_store).await,
        Ok(Err(_)) => return,
        Ok(Ok(_)) => {}
    }
    // A body must say it is JSON. A cross-site form cannot, so a cookie-bearing request it forges is not mistaken for ours.
    let body = if raw.is_empty() {
        json!({})
    } else {
        let is_json =
            content_type.is_some_and(|value| value.split(';').next().is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json")));
        match serde_json::from_slice::<Value>(&raw) {
            Ok(value) if is_json && value.is_object() => value,
            _ => return reply_with_status(w, "400 Bad Request", &fail("WIRE.BAD_REQUEST"), no_store).await,
        }
    };
    // Credential adapters authenticate and may mint/revoke credentials in one
    // call; an unsupported delegation header must never reach that call.
    if headers.iter().any(|(name, _)| name == "x-aip-on-behalf-of") {
        return reply_with_status(w, "403 Forbidden", &fail("WIRE.FORBIDDEN"), no_store).await;
    }
    let cookie = headers.iter().find(|(key, _)| key == "cookie").map(|(_, value)| value.as_str());
    let bearer = headers.iter().find(|(key, _)| key == "authorization").and_then(|(_, value)| value.strip_prefix("Bearer "));
    let reply = adapter
        .handle(credential_auth::AuthRequest { route: path, body, cookie, bearer, session_marker: session_cookie::marker_present(headers) })
        .await;
    let mut extra = String::from(no_store);
    if w.origin.is_some() {
        extra.push_str("access-control-allow-credentials: true\r\n");
    }
    if let Some(cookie) = reply.set_cookie.as_deref().filter(|value| !value.bytes().any(|b| b.is_ascii_control())) {
        extra.push_str(&format!("set-cookie: {cookie}\r\n"));
    }
    reply_with_status(w, credential_auth::status_line(reply.status), &reply.body.to_string(), &extra).await;
}

// Revalidation binds the actual actor resource and the complete captured
// durable grant, including its revocation floor. A fresh verification may
// accept the same bearer at a raised floor, but that is a different grant;
// it cannot authorize an earlier admitted execution or pinned connection.
fn same_write_principal(original: &auth::Session, current: &auth::Session) -> bool {
    original.actor_id == current.actor_id && original.actor_resource_id == current.actor_resource_id && original.durable == current.durable
}

async fn recheck_execution_principal(
    runtime: &server::Runtime,
    keys: Option<&auth::Keyring>,
    original: Option<&auth::Session>,
    token: &str,
    deadline: tokio::time::Instant,
) -> Result<(), (&'static str, &'static str)> {
    recheck_principal(runtime, keys, original, token, deadline, false).await
}

/// A successful read-like execution or completed receipt is not a fresh
/// committed effect. Preserve its existing authenticated-session requirement,
/// but use the independent result lookup while the business connection holds
/// the deployment fence. Waiting for a second checkout from the same pool
/// would deadlock valid results at max_size=1.
async fn recheck_execution_result_principal(
    runtime: &server::Runtime,
    keys: Option<&auth::Keyring>,
    original: Option<&auth::Session>,
    token: &str,
    deadline: tokio::time::Instant,
) -> Result<(), (&'static str, &'static str)> {
    recheck_principal(runtime, keys, original, token, deadline, true).await
}

/// The read-result check cannot be replaced by expiry alone. A durable
/// principal may have been revoked while the SQL result was being produced.
async fn recheck_read_principal(
    runtime: &server::Runtime,
    keys: Option<&auth::Keyring>,
    original: Option<&auth::Session>,
    token: &str,
    deadline: tokio::time::Instant,
) -> Result<(), (&'static str, &'static str)> {
    // Public/anonymous and non-durable development callers keep their existing
    // semantics. The durable case must still name the same verified actor.
    if !original.is_some_and(|session| session.durable.is_some()) {
        return Ok(());
    }
    recheck_execution_result_principal(runtime, keys, original, token, deadline).await
}

async fn recheck_principal(
    runtime: &server::Runtime,
    keys: Option<&auth::Keyring>,
    original: Option<&auth::Session>,
    token: &str,
    deadline: tokio::time::Instant,
    result_boundary: bool,
) -> Result<(), (&'static str, &'static str)> {
    let Some(original) = original else {
        return Err(("WIRE.UNAUTHENTICATED", "principal 재검증 실패"));
    };
    if original.remaining_ms() == 0 {
        return Err(("WIRE.TOKEN_EXPIRED", "세션 만료"));
    }
    if tokio::time::Instant::now() >= deadline {
        return Err(("WIRE.DEADLINE_EXCEEDED", "principal 재검증 기한 초과"));
    }
    let verify_deadline = deadline.min(tokio::time::Instant::now() + server::DB_PREFLIGHT_TIMEOUT);
    let current = match &runtime.authenticator {
        Some(provider) => {
            let verification = if result_boundary { provider.verify_session_for_result(token) } else { provider.verify_session(token) };
            match tokio::time::timeout_at(verify_deadline, verification).await {
                Ok(result) => result,
                Err(_) => return Err(("WIRE.DB_UNAVAILABLE", "principal 재검증 기한 초과")),
            }
        }
        None => match keys {
            Some(keys) => keys.verify_session(token),
            None => return Err(("WIRE.DB_UNAVAILABLE", "principal 재검증 실패")),
        },
    };
    match current {
        Ok(current) if current.remaining_ms() == 0 => Err(("WIRE.TOKEN_EXPIRED", "세션 만료")),
        Ok(current) if same_write_principal(original, &current) => Ok(()),
        Err(auth::AuthError::Expired) => Err(("WIRE.TOKEN_EXPIRED", "세션 만료")),
        Err(auth::AuthError::Unavailable) => Err(("WIRE.DB_UNAVAILABLE", "principal 재검증 실패")),
        _ => Err(("WIRE.UNAUTHENTICATED", "principal 재검증 실패")),
    }
}

/// Runs one declared write extension in a relational transaction as the verified principal and answers with the wire body.
///
/// The `/extension` write route and the first Socket.IO frame share this: the idempotent transaction start, the Mongo and Redis saga,
/// the principal check right before the commit and the classification of an unknown commit are the same for both.
#[allow(clippy::too_many_arguments)]
async fn run_relational_write_extension(
    runtime: &Arc<server::Runtime>,
    backend: &Arc<dyn spike_v2_read::backend::RelationalBackend>,
    facts: &Arc<Value>,
    wire: IdWire,
    session: Option<&auth::Session>,
    token: &str,
    deadline: tokio::time::Instant,
    key: &str,
    request: &Value,
    contract_fingerprint: Option<&str>,
) -> Value {
    let err = |code: &str, msg: &str| json!({ "ok": false, "code": code, "msg": msg });
    let Some(config) = runtime.extensions.as_ref() else {
        return err("WIRE.ADAPTER_UNSUPPORTED", "worker write 설정이 없음");
    };
    let name = request["extension"].as_str().unwrap_or_default();
    let now = match budget::timeout(server::DB_PREFLIGHT_TIMEOUT, backend.now()).await {
        Ok(Ok(now)) => now,
        Ok(Err(code)) => return err(code, "worker write 사전 검사 실패"),
        Err(_) => return err("WIRE.DB_UNAVAILABLE", "worker write 사전 검사 기한 초과"),
    };
    let caller = Caller { actor_id: session.map(|session| session.actor_id), now };
    let start = match tokio::time::timeout_at(deadline, backend.begin_worker_write(facts, key, request, &caller, wire)).await {
        Ok(Ok(start)) => start,
        Ok(Err(error)) => return err(error.code, &error.msg),
        Err(_) => return err("WIRE.DEADLINE_EXCEEDED", "worker write transaction 시작 기한 초과"),
    };
    let session_write = match start {
        RelationalWorkerWriteStart::Replay(mut result) => {
            if let Err((code, message)) = recheck_execution_result_principal(runtime, None, session, token, deadline).await {
                return err(code, message);
            }
            if let Some(fingerprint) = contract_fingerprint {
                result["contractFingerprint"] = json!(fingerprint);
            }
            return result;
        }
        RelationalWorkerWriteStart::New(session_write) => session_write,
    };
    let (resource, extension) = name.split_once('.').unwrap_or_default();
    let grants: std::collections::HashSet<String> = facts["resources"][resource]["extensions"][extension]["access"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(grant, marker)| spike_v2_read::backend::write_grant_enabled(grant, marker))
        .map(|(grant, _)| grant.clone())
        .filter(|grant| grant.starts_with("mongo.") || grant.starts_with("redis."))
        .collect();
    let actor_uuid = match spike_v4_worker::capability::resolve_actor_uuid(caller.actor_id, session.and_then(|s| s.actor_resource_id.as_deref())) {
        Ok(actor_uuid) => actor_uuid,
        Err(error) => return err(error.code, &error.msg),
    };
    let principal = spike_v4_worker::CapabilityPrincipal { actor_id: caller.actor_id, actor_uuid, grants };
    let effects = spike_v4_worker::external::ExternalEffects::new(
        runtime.infrastructure.mongo.clone(),
        runtime.infrastructure.redis.clone(),
        principal,
        uuid::Uuid::new_v4().to_string(),
        name,
    );
    let mut host = RelationalWriteActionHost { session: session_write, effects };
    let mut worker =
        match spike_v4_worker::Worker::try_start_configured(config.lang, config.dir.to_str().unwrap(), runtime.infrastructure.worker_launch.clone())
            .await
        {
            Ok(worker) => worker,
            Err(_) => return err("WIRE.WORKER_FAILED", "공식 worker 실행 실패"),
        };
    if let Err(error) = worker.set_actor(caller.actor_id, session.and_then(|s| s.actor_resource_id.as_deref()), wire) {
        worker.stop().await;
        return err(error.code, "호출자 id를 확인할 수 없음");
    }
    let output = tokio::time::timeout_at(
        deadline,
        spike_v4_worker::write::invoke_write_action(&mut host, &mut worker, facts, name, &request["input"], &caller, wire),
    )
    .await;
    if worker.stop_checked().await.is_err() {
        // Do not commit callback writes after an unconfirmed worker stop.
        // External compensation failure still takes precedence.
        if let spike_v4_worker::external::RollbackOutcome::Failed { steps } = host.effects.rollback().await {
            return compensation_failed(&steps);
        }
        return err("WIRE.WORKER_FAILED", "worker 종료 확인 실패");
    }
    let prepared = match output {
        Ok(Ok(prepared)) => prepared,
        Ok(Err(error)) => {
            if let spike_v4_worker::external::RollbackOutcome::Failed { steps } = host.effects.rollback().await {
                return compensation_failed(&steps);
            }
            // The tagged text of an extension failure is shaped by the caller of this function (`shape_extension_failure`); any other
            // failure keeps the generic text.
            let carries_cause = matches!(error.code, "WIRE.EXTENSION_ERROR" | "WIRE.EXTENSION_REJECTED");
            return err(error.code, if carries_cause { &error.msg } else { "공식 WRITE 확장 호출 거부" });
        }
        Err(_) => {
            if let spike_v4_worker::external::RollbackOutcome::Failed { steps } = host.effects.rollback().await {
                return compensation_failed(&steps);
            }
            return err("WIRE.DEADLINE_EXCEEDED", "공식 WRITE 확장 기한 초과");
        }
    };
    let mut tags = facts["resources"][resource]["extensions"][extension]["access"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(grant, marker)| spike_v2_read::backend::write_grant_enabled(grant, marker))
        .filter(|(grant, _)| !grant.starts_with("mongo.") && !grant.starts_with("redis."))
        .flat_map(|(grant, _)| grant_write_tags(facts, grant))
        .collect::<Vec<_>>();
    tags.sort();
    tags.dedup();
    let result = json!({"ok":true,"output":prepared.output,"tags":tags});
    // Recheck the same server-verified principal before committing callback effects.
    if let Err((code, message)) = recheck_execution_principal(runtime, None, session, token, deadline).await {
        if let spike_v4_worker::external::RollbackOutcome::Failed { steps } = host.effects.rollback().await {
            return compensation_failed(&steps);
        }
        return err(code, message);
    }
    let mut result = match host.session.commit(result.clone()).await {
        Ok(committed) => {
            host.effects.complete().await;
            committed
        }
        Err(error) => {
            // An unknown commit may have happened, so its effects stay; any other failure rolled the transaction back.
            if error.code == "WIRE.COMMIT_UNKNOWN" {
                host.effects.mark_unknown().await;
            } else if let spike_v4_worker::external::RollbackOutcome::Failed { steps } = host.effects.rollback().await {
                return compensation_failed(&steps);
            }
            return err(error.code, &error.msg);
        }
    };
    runtime.infrastructure.data_changes.notify();
    result["contractFingerprint"] = json!(contract_fingerprint.unwrap_or(""));
    result
}

/// What a valid `watch_frame` does before model inference exists (WBS 7.2.6 slices 2 and 4).
///
/// The token is verified again for every frame, the user id comes from that verified session and never from the payload, and the
/// declared write extension `User.startWatching` makes the view log and the Redis session. The extension is idempotent for the
/// same connection and view log id, and a reconnect (new Socket.IO sid) rebuilds only the cache. The frame bytes are not sent
/// anywhere. A server-only frame extension idempotently creates the Mongo session timeline with empty emotion maps when no model
/// scores have been staged. The answer remains `WIRE.NOT_AVAILABLE` because no model runtime is connected.
async fn start_watch_session(
    runtime: &Arc<server::Runtime>,
    facts: &Arc<Value>,
    wire: IdWire,
    token: &str,
    socket_sid: &str,
    frame: socketio::WatchFrame,
    admitted: &auth::Session,
) -> Result<Value, &'static str> {
    let busy = |code: &str| Ok(json!({"status":"error","code":code}));
    let Some(provider) = runtime.authenticator.as_ref() else { return Err("WIRE.UNAUTHENTICATED") };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let session = match tokio::time::timeout_at(deadline, provider.verify_session(token)).await {
        Ok(Ok(session)) if session.remaining_ms() > 0 && session.durable.is_some() => session,
        Ok(Ok(_)) | Ok(Err(auth::AuthError::Expired)) => return Err("WIRE.TOKEN_EXPIRED"),
        Ok(Err(auth::AuthError::Unavailable)) | Err(_) => return busy("WIRE.DB_UNAVAILABLE"),
        Ok(Err(_)) => return Err("WIRE.UNAUTHENTICATED"),
    };
    if admitted.remaining_ms() == 0 {
        return Err("WIRE.TOKEN_EXPIRED");
    }
    if !same_write_principal(admitted, &session) {
        return Err("WIRE.UNAUTHENTICATED");
    }
    // SEC-02: every frame re-asks whether the tenant the connection was bound to at CONNECT still has this member.
    recheck_tenant(runtime, deadline).await?;
    let principal = admission::principal(Some(&session));
    if let Some(admission) = runtime.admission.as_ref() {
        match admission.check(&principal, admission::Route::Realtime, deadline).await {
            Ok(admission::Outcome::Allowed) => {}
            Ok(admission::Outcome::Limited { .. }) => return busy("WIRE.RATE_LIMITED"),
            Err(_) => return busy("WIRE.DB_UNAVAILABLE"),
        }
    }
    // Only a relational deployment serves the session write: the PostgreSQL path of this transport has no declared extension for it.
    let Some(backend) = runtime.infrastructure.relational.as_ref() else { return busy("WIRE.ADAPTER_UNSUPPORTED") };
    let Some(user_id) = session.actor_resource_id.clone() else { return Err("WIRE.UNAUTHENTICATED") };
    let Ok(_extension_slot) = runtime.extension_slots.try_acquire() else { return busy("WIRE.WORKER_BUSY") };
    let Some(_principal_slot) = runtime.principal_slots.workers.try_acquire(&principal) else { return busy("WIRE.WORKER_BUSY") };
    if frame.duration.fract() != 0.0 || frame.duration > 1_000_000.0 {
        return Ok(json!({"status":"error","code":"WIRE.BAD_REQUEST","message":"Invalid field: duration"}));
    }
    use base64::Engine as _;
    use sha2::Digest as _;
    let key_material = format!("{socket_sid}:{}", frame.video_view_log_id);
    let key = format!("watch-start:{}", base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(key_material.as_bytes())));
    let request = json!({
        "extension": "User.startWatching",
        "input": {"id": frame.video_view_log_id, "video": frame.video_id, "user": user_id, "duration": frame.duration as i64}
    });
    let result = run_relational_write_extension(runtime, backend, facts, wire, Some(&session), token, deadline, &key, &request, None).await;
    if result["ok"] == true {
        let centi = (frame.youtube_running_time * 100.0).round() as i64;
        let timeline_key_material = format!("{socket_sid}:{}:{centi}", frame.video_view_log_id);
        let timeline_key = format!(
            "watch-frame:{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sha2::Sha256::digest(timeline_key_material.as_bytes()))
        );
        let timeline_request = json!({
            "extension": "User.recordFrame",
            "input": {"id": frame.video_view_log_id, "centi": centi}
        });
        let timeline =
            run_relational_write_extension(runtime, backend, facts, wire, Some(&session), token, deadline, &timeline_key, &timeline_request, None)
                .await;
        if timeline["ok"] != true {
            return match timeline["code"].as_str().unwrap_or("WIRE.EXTENSION_ERROR") {
                "WIRE.TOKEN_EXPIRED" => Err("WIRE.TOKEN_EXPIRED"),
                "WIRE.UNAUTHENTICATED" => Err("WIRE.UNAUTHENTICATED"),
                code => busy(code),
            };
        }
        return Ok(
            json!({"status":"error","code":"WIRE.NOT_AVAILABLE","message":"Session and empty timeline are stored; model inference is not connected"}),
        );
    }
    match result["code"].as_str().unwrap_or("WIRE.EXTENSION_ERROR") {
        "WIRE.TOKEN_EXPIRED" => Err("WIRE.TOKEN_EXPIRED"),
        "WIRE.UNAUTHENTICATED" => Err("WIRE.UNAUTHENTICATED"),
        code => busy(code),
    }
}

async fn serve_conn(
    mut sock: TcpStream,
    facts: Arc<Value>,
    keys: auth::Keyring,
    contract_fingerprint: Option<Arc<str>>,
    wire: IdWire,
    runtime: Arc<server::Runtime>,
    deadline: tokio::time::Instant,
) {
    spike_v3_write::lease::scope(tenancy::with_request_cell(budget::with_cell(Box::pin(serve_request(
        &mut sock,
        facts,
        keys,
        contract_fingerprint,
        wire,
        runtime,
        deadline,
    )))))
    .await;
    // Closing with unread request bytes resets TCP on macOS/Linux and can erase the
    // error reply at a reverse proxy. Send FIN first, then discard a bounded tail.
    // The peer sees the reply immediately, even when it never sends its body.
    let _ = sock.shutdown().await;
    let mut tail = (&mut sock).take((MAX_BODY * 2) as u64);
    let mut discard = tokio::io::sink();
    let _ = tokio::time::timeout(std::time::Duration::from_millis(200), tokio::io::copy(&mut tail, &mut discard)).await;
}

async fn serve_request(
    sock: &mut TcpStream,
    facts: Arc<Value>,
    keys: auth::Keyring,
    contract_fingerprint: Option<Arc<str>>,
    wire: IdWire,
    runtime: Arc<server::Runtime>,
    deadline: tokio::time::Instant,
) {
    let Ok(local) = sock.local_addr() else {
        return;
    };
    let (r, w) = sock.split();
    let mut w = Response {
        writer: w,
        origin: None,
        private_object: false,
        head_only: false,
        credentials: false,
        clear_session: None,
        deadline,
        trace: trace::Trace::default(),
    };
    w.trace.set_otlp_exporter(runtime.otlp.clone());
    let mut rd = BufReader::new(r);
    // A connection that has not sent a byte when the server starts draining is closed at once: it holds no work, and waiting for
    // it would keep a stop waiting for a client that may never send. A request that has begun is served to the end.
    tokio::select! {
        biased;
        _ = tokio::time::timeout_at(deadline, rd.fill_buf()) => {}
        _ = shutdown::closing() => return,
    }
    let mut line = String::new();
    if let Err(code) = header_line(&mut rd, &mut line, deadline).await {
        return reply(&mut w, &json!({ "ok": false, "code": code, "msg": "요청 줄 상한 또는 형식 오류" }).to_string()).await;
    }
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    w.head_only = method == "HEAD";
    w.trace.begin(&method, &path);
    w.private_object =
        path.starts_with("/objects/") || path.starts_with("/rag/") || runtime.infrastructure.file_mounts.iter().any(|mount| mount.matches(&path));
    if parts.next() != Some("HTTP/1.1") || parts.next().is_some() {
        return reply(&mut w, &json!({"ok":false,"code":"WIRE.BAD_REQUEST"}).to_string()).await;
    }
    let (mut origin, mut host, mut request_method, mut request_headers) = (None::<String>, None::<String>, None::<String>, None::<String>);
    let (mut accept, mut content_type, mut upgrade, mut connection, mut ws_key, mut ws_version, mut ws_extensions) =
        (None::<String>, None::<String>, None::<String>, None::<String>, None::<String>, None::<String>, None::<String>);
    let (mut len, mut token, mut drop) = (None::<usize>, None::<String>, false);
    let mut header_values = Vec::<(String, String)>::new();
    let mut expected_contract: Option<String> = None;
    let mut on_behalf_of: Option<String> = None;
    let mut tenant_header: Option<String> = None;
    let mut bad: Option<&str> = None;
    let mut invalid_browser_headers = false;
    let mut header_bytes = line.len();
    loop {
        let mut h = String::new();
        if let Err(code) = header_line(&mut rd, &mut h, deadline).await {
            return reply(&mut w, &json!({ "ok": false, "code": code, "msg": "헤더 줄 상한 또는 형식 오류" }).to_string()).await;
        }
        header_bytes += h.len();
        if header_bytes > MAX_HEADERS {
            return reply(&mut w, &json!({ "ok": false, "code": "WIRE.BAD_REQUEST", "msg": "헤더 총량 상한" }).to_string()).await;
        }
        if h == "\r\n" {
            // Outbound calls made while this request is handled carry its trace id.
            aip_execution::trace_context::set(w.trace.context().clone());
            break;
        }
        if !h.contains(':') || h.starts_with([' ', '\t']) || h.trim_end_matches("\r\n").bytes().any(|b| b.is_ascii_control() && b != b'\t') {
            bad = Some("잘못된 헤더 형식");
        }
        let (k, v) = header_field(&h).map(|(k, v)| (k.to_ascii_lowercase(), v.to_string())).unwrap_or_default();
        header_values.push((k.clone(), v.clone()));
        // RFC 9112 §5.1: whitespace between the field name and the colon makes the message invalid. A proxy that reads
        // `Content-Length : 5` differently from this parser is a request-smuggling primitive.
        if h.split_once(':').is_some_and(|(raw, _)| raw.bytes().any(|b| b == b' ' || b == b'\t')) {
            bad = Some("헤더 이름과 콜론 사이 공백");
        }
        if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)) {
            bad = Some("잘못된 헤더 이름");
        }
        match k.as_str() {
            "origin" | "host" | "access-control-request-method" | "access-control-request-headers" => {
                let target = match k.as_str() {
                    "origin" => &mut origin,
                    "host" => &mut host,
                    "access-control-request-method" => &mut request_method,
                    _ => &mut request_headers,
                };
                if target.is_some() {
                    bad = Some("중복된 브라우저 헤더");
                    invalid_browser_headers = true;
                } else {
                    *target = Some(v);
                }
            }
            // 길이는 한 번, 숫자로만. 잘못되거나 중복이면 처리하지 않는다(r7 R7-05).
            "content-length" => match (len, v.parse::<usize>()) {
                (None, Ok(n)) if !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()) => len = Some(n),
                _ => bad = Some("잘못되거나 중복된 content-length"),
            },
            "transfer-encoding" => bad = Some("transfer-encoding 미지원"),
            "authorization" => match (token.is_some(), v.strip_prefix("Bearer ")) {
                (false, Some(t)) if t.len() <= MAX_TOKEN => token = Some(t.to_string()),
                _ => bad = Some("잘못되거나 중복된 authorization"),
            },
            "accept" | "content-type" | "upgrade" | "connection" | "sec-websocket-key" | "sec-websocket-version" | "sec-websocket-extensions" => {
                let target = match k.as_str() {
                    "accept" => &mut accept,
                    "content-type" => &mut content_type,
                    "upgrade" => &mut upgrade,
                    "connection" => &mut connection,
                    "sec-websocket-key" => &mut ws_key,
                    "sec-websocket-version" => &mut ws_version,
                    _ => &mut ws_extensions,
                };
                if target.is_some() {
                    bad = Some("중복된 실시간 전송 헤더");
                } else {
                    *target = Some(v);
                }
            }
            "x-aip-contract" => {
                if expected_contract.is_some() || v.len() != 64 || !v.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
                    bad = Some("잘못되거나 중복된 계약 식별값");
                } else {
                    expected_contract = Some(v);
                }
            }
            // SEC-07: the subject a delegated request names. Never an authority by itself: the server needs an active grant.
            "x-aip-on-behalf-of" => {
                if on_behalf_of.is_some() || !spike_v3_write::delegation::valid_subject(&v) {
                    bad = Some("잘못되거나 중복된 위임 대상");
                } else {
                    on_behalf_of = Some(v);
                }
            }
            // SEC-02: the active tenant is an intent. It becomes a context only after the server finds an active membership.
            tenancy::HEADER => {
                if tenant_header.is_some() || v.is_empty() || v.len() > 64 {
                    bad = Some("잘못되거나 중복된 tenant 헤더");
                } else {
                    tenant_header = Some(v);
                }
            }
            "x-request-id" => w.trace.accept_inbound(&v),
            // 진단 전용: 값은 로그에만 남고 응답이나 거부 판단에는 쓰지 않는다.
            "x-aip-sdk" => w.trace.accept_sdk(&v),
            "traceparent" => w.trace.accept_traceparent(&v),
            "x-spike-drop-response" => drop = runtime.fault_injection && v == "1",
            _ => {}
        }
        if k == "authorization" && v_length_over_limit(&h) {
            if let Some(origin) =
                origin.as_deref().filter(|origin| !invalid_browser_headers && runtime.options.allows(origin, host.as_deref(), local))
            {
                w.origin = Some(origin.to_string());
            }
            return reply(&mut w, &json!({ "ok": false, "code": "WIRE.BAD_REQUEST", "msg": bad }).to_string()).await;
        }
    }
    let err = |code: &str, msg: &str| json!({ "ok": false, "code": code, "msg": msg }).to_string();
    // A server-session deployment (accounts.session.mode = "cookie"): without a bearer, the marked session cookie is the credential.
    let session_cookie = runtime.infrastructure.credential_auth.as_ref().and_then(|adapter| adapter.session_cookie_name());
    if let Some(name) = session_cookie.filter(|_| token.is_none() && !credential_auth::is_route(&path)) {
        token = session_cookie::bearer(name, &header_values).filter(|bearer| bearer.len() <= MAX_TOKEN);
        if token.is_some() {
            w.clear_session = runtime.infrastructure.credential_auth.as_ref().and_then(|adapter| adapter.session_cookie_clear());
        }
    }
    w.credentials = session_cookie.is_some() && !credential_auth::is_route(&path);
    if let Some(origin) = origin.as_deref() {
        if invalid_browser_headers || !runtime.options.allows(origin, host.as_deref(), local) {
            return reply(&mut w, &err("WIRE.ORIGIN_NOT_ALLOWED", "허용하지 않은 로컬 출처")).await;
        }
        w.origin = Some(origin.to_string());
    }
    if let Some(m) = bad {
        return reply(&mut w, &err("WIRE.BAD_REQUEST", m)).await;
    }
    if health::is_probe(&path) {
        if !matches!(method.as_str(), "GET" | "HEAD") || len.is_some_and(|length| length != 0) {
            return reply_with_status(&mut w, "405 Method Not Allowed", &err("WIRE.BAD_REQUEST", "GET/HEAD만"), "allow: GET, HEAD\r\n").await;
        }
        if on_behalf_of.is_some() {
            return reply_with_status(&mut w, "403 Forbidden", &err("WIRE.FORBIDDEN", "위임 권한 없음"), "cache-control: no-store\r\n").await;
        }
        let (status, body) = health::probe(&path, &runtime).await;
        return reply_with_status(&mut w, status, &body, "cache-control: no-store\r\n").await;
    }
    if let Some(token) = runtime.infrastructure.metrics_token.as_deref().filter(|_| path == "/metrics") {
        if !matches!(method.as_str(), "GET" | "HEAD") || len.is_some_and(|length| length != 0) {
            return reply_with_status(&mut w, "405 Method Not Allowed", &err("WIRE.BAD_REQUEST", "GET/HEAD만"), "allow: GET, HEAD\r\n").await;
        }
        let authorization = header_values.iter().find(|(key, _)| key == "authorization").map(|(_, value)| value.as_str());
        let live = runtime.infrastructure.metrics_token_source.as_ref().map(|source| source());
        // A live source that has no answer authenticates nobody: the baked value is not a fallback for a withdrawn secret.
        let current = match &live {
            Some(Some(value)) => Some(value.as_str()),
            Some(None) => None,
            None => Some(token),
        };
        if !current.is_some_and(|current| metrics::token_matches(current, authorization)) {
            return reply_with_status(&mut w, "401 Unauthorized", &err("WIRE.UNAUTHENTICATED", "metrics token 필요"), "www-authenticate: Bearer\r\n")
                .await;
        }
        if on_behalf_of.is_some() {
            return reply_with_status(&mut w, "403 Forbidden", &err("WIRE.FORBIDDEN", "위임 권한 없음"), "cache-control: no-store\r\n").await;
        }
        return reply_metrics(&mut w, metrics::render()).await;
    }
    // REST names exist only with a configured alias. Route lookup does not
    // grant execution or decode typed business input.
    let rest_match = if !runtime.infrastructure.rest_routes.is_empty() && rest_transport::namespace(&path) {
        let route_method = if method == "OPTIONS" { request_method.as_deref().unwrap_or("").to_ascii_uppercase() } else { method.clone() };
        match rest_transport::lookup(&runtime.infrastructure.rest_routes, &route_method, &path) {
            Ok(matched) => {
                // Canonical fixed label, never caller path/query/id in metrics.
                w.trace.begin(&method, matched.route.canonical_path());
                Some(matched)
            }
            Err(rest_transport::LookupError::NotFound) => {
                return reply(&mut w, &err("WIRE.NOT_FOUND", "REST route not registered")).await;
            }
            Err(rest_transport::LookupError::InvalidTarget) => {
                return reply(&mut w, &err("WIRE.BAD_REQUEST", "REST request target invalid")).await;
            }
            Err(rest_transport::LookupError::MethodNotAllowed(methods)) => {
                return reply_with_status(
                    &mut w,
                    "405 Method Not Allowed",
                    &err("WIRE.BAD_REQUEST", "REST method not allowed"),
                    &format!("allow: {methods}\r\n"),
                )
                .await;
            }
        }
    } else {
        None
    };
    if let Some(webhook) = runtime.infrastructure.triggers.webhooks.iter().find(|hook| hook.path == path) {
        return serve_webhook(&mut w, &mut rd, webhook, &method, len, &header_values, &facts, wire, &runtime, deadline).await;
    }
    let mount = runtime.infrastructure.mounts.iter().find(|mount| mount.matches(&path));
    let file_mount = runtime.infrastructure.file_mounts.iter().find(|mount| mount.matches(&path));
    if file_mount.is_some() {
        w.private_object = true;
    }
    let socketio = socketio::is_endpoint(&path);
    let object_path = path.starts_with("/objects/");
    let messages_path = path.starts_with("/messages/");
    let credential_path = runtime.infrastructure.credential_auth.is_some() && credential_auth::is_route(&path);
    let privacy_path = runtime.infrastructure.privacy.is_some() && privacy::is_route(&path);
    if ![
        "/session",
        "/read",
        "/apply",
        "/status",
        "/extension",
        "/operation",
        "/operation/stream",
        "/capabilities",
        "/jobs/enqueue",
        "/jobs/status",
        "/jobs/result",
        "/jobs/cancel",
        "/jobs/signal",
        "/files/put",
        "/files/get",
        "/files/delete",
        "/events/read",
        "/events/head",
        "/oauth/begin",
        "/oauth/complete",
        "/oauth/status",
        "/oauth/unlink",
        "/events/subscribe",
        "/events/socket",
        "/rag/search",
        "/rag/answer",
        "/rag/index",
        "/rag/delete",
    ]
    .contains(&path.as_str())
        && !socketio
        && mount.is_none()
        && file_mount.is_none()
        && !object_path
        && !messages_path
        && !credential_path
        && !privacy_path
        && rest_match.is_none()
    {
        return reply(&mut w, &err("WIRE.NOT_FOUND", "알 수 없는 경로")).await;
    }
    if method == "OPTIONS" {
        if let Some(matched) = rest_match.as_ref() {
            let write = matched.route.write();
            let requested =
                if session_cookie.is_some() { session_cookie::without_marker(request_headers.as_deref()) } else { request_headers.clone() };
            if w.origin.is_none() || !cors::allowed_rest_request_headers(requested.as_deref(), write) || len.is_some_and(|len| len != 0) {
                return reply(&mut w, &err("WIRE.BAD_REQUEST", "REST preflight invalid")).await;
            }
            if on_behalf_of.is_some() {
                return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
            }
            let key = if write { ", idempotency-key" } else { "" };
            let marker = session_cookie_cors(session_cookie.is_some());
            let extra = format!(
                "vary: Origin, Access-Control-Request-Method, Access-Control-Request-Headers\r\naccess-control-allow-methods: {}\r\naccess-control-allow-headers: authorization, content-type, x-aip-contract, x-aip-sdk, x-aip-tenant{key}{marker}\r\n",
                matched.route.method()
            );
            return reply_with_headers(&mut w, &json!({"ok":true}).to_string(), &extra).await;
        }
        let Some(requested_method) = request_method.as_deref() else {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "잘못된 preflight")).await;
        };
        let Some(methods) = cors::allowed_methods(&path, mount.is_some() || file_mount.is_some())
            .filter(|methods| cors::method_is_allowed(methods, requested_method))
        else {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "이 경로에서 허용하지 않는 preflight method")).await;
        };
        let requested = if session_cookie.is_some() { session_cookie::without_marker(request_headers.as_deref()) } else { request_headers.clone() };
        if w.origin.is_none() || !cors::allowed_request_headers(requested.as_deref()) || len.is_some_and(|len| len != 0) {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "잘못된 preflight")).await;
        }
        if on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        // The origin was matched exactly against the allow-list above, so credentials may be allowed for it. Only the cookie routes need that.
        let marker = session_cookie_cors(session_cookie.is_some());
        let credentials = if credential_path { "access-control-allow-credentials: true\r\n" } else { "" };
        let extra = format!(
            "vary: Origin, Access-Control-Request-Method, Access-Control-Request-Headers\r\naccess-control-allow-methods: {methods}\r\naccess-control-allow-headers: authorization, content-type, x-aip-contract, x-aip-sdk, x-aip-tenant{marker}\r\n{credentials}"
        );
        return reply_with_headers(&mut w, &json!({"ok":true}).to_string(), &extra).await;
    }
    if credential_path {
        return serve_credentials(&mut w, &mut rd, &method, &path, len, content_type.as_deref(), &header_values, &runtime).await;
    }
    if let Some(mount) = mount {
        let session = match verify_session(token.as_deref(), &keys, &runtime, deadline).await {
            Ok(session) => session,
            Err(auth::AuthError::Expired) => {
                w.trace.set_cause("auth.expired");
                return reply(&mut w, &err("WIRE.TOKEN_EXPIRED", "세션 만료")).await;
            }
            Err(auth::AuthError::Unavailable) => return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "인증 제공자 또는 사용자 연결 조회 실패")).await,
            Err(error) => {
                let body = token_refused(&mut w.trace, runtime.options.developer_diagnostics, &error);
                return reply(&mut w, &body).await;
            }
        };
        if mount.access == hosting::MountAccess::Authenticated && session.is_none() {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "인증된 정적 mount입니다")).await;
        }
        if enforce_admission(&mut w, &runtime, session.as_ref(), admission::Route::Static, deadline).await {
            return;
        }
        if len.is_some_and(|length| length != 0) {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "정적 파일 요청 본문은 비어 있어야 함")).await;
        }
        if on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        let headers: Vec<(&str, &str)> = header_values.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect();
        let mut tap = trace::HeadTap::new(&mut w.writer, &mut w.trace);
        let _ = hosting::serve_with_origin(&mut tap, mount, &method, &path, &headers, w.origin.as_deref()).await;
        return;
    }
    if object_path && path != "/objects/sign" && path != "/objects/confirm" && !path.starts_with("/objects/multipart/") {
        if expected_contract.as_deref() != contract_fingerprint.as_deref() || expected_contract.is_none() {
            return reply_object(&mut w, &err("WIRE.CONTRACT_MISMATCH", "object API 계약 지문 필요")).await;
        }
        let session = match verify_session(token.as_deref(), &keys, &runtime, deadline).await {
            Ok(session) => session,
            Err(auth::AuthError::Expired) => {
                w.trace.set_cause("auth.expired");
                return reply_object(&mut w, &err("WIRE.TOKEN_EXPIRED", "세션 만료")).await;
            }
            Err(auth::AuthError::Unavailable) => {
                return reply_object(&mut w, &err("WIRE.DB_UNAVAILABLE", "인증 제공자 또는 사용자 연결 조회 실패")).await;
            }
            Err(error) => {
                let body = token_refused(&mut w.trace, runtime.options.developer_diagnostics, &error);
                return reply_object(&mut w, &body).await;
            }
        };
        // SEC-02: the raw transfer path authenticates on its own, so it names its tenant here, before any ledger or store is touched.
        // The object owner (`durable::owner`) then carries the tenant, so the local store directory, the ledger rows and the S3
        // prefix of one tenant are never those of another.
        if let Err(code) = Box::pin(resolve_tenant(&runtime, session.as_ref(), tenant_header.as_deref(), deadline)).await {
            return reply_object(&mut w, &err(code, "tenant를 사용할 수 없음")).await;
        }
        if enforce_admission(&mut w, &runtime, session.as_ref(), admission::Route::Objects, deadline).await {
            return;
        }
        if on_behalf_of.is_some() {
            return reply_object(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        match run_object_transfer(
            runtime.infrastructure.object_transfer_lifetime,
            object_transport::serve(
                &mut rd,
                &mut trace::HeadTap::new(&mut w.writer, &mut w.trace),
                &method,
                &path,
                &header_values,
                len,
                session.as_ref(),
                &runtime,
                &facts,
                wire,
                w.origin.as_deref(),
            ),
        )
        .await
        {
            Ok(true) | Err(_) => return,
            Ok(false) => {}
        }
    }
    if socketio && runtime.infrastructure.socketio.is_none() {
        return reply(&mut w, &err("WIRE.NOT_AVAILABLE", "Socket.IO 전송이 비활성화됨")).await;
    }
    let websocket = path == "/events/socket" || socketio;
    let sse = path == "/events/subscribe";
    let mut raw_body = Vec::new();
    let mut body = if rest_match.as_ref().is_some_and(|matched| !matched.route.write()) {
        if len.is_some_and(|length| length != 0) {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "REST GET must not have a body")).await;
        }
        json!({})
    } else if websocket {
        let valid_connection = connection.as_deref().is_some_and(|value| value.split(',').any(|token| token.trim().eq_ignore_ascii_case("upgrade")));
        let key_valid = ws_key.as_deref().is_some_and(|key| {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD
                .decode(key)
                .is_ok_and(|decoded| decoded.len() == 16 && base64::engine::general_purpose::STANDARD.encode(decoded) == key)
        });
        if method != "GET"
            || len.is_some_and(|length| length != 0)
            || upgrade.as_deref().is_none_or(|value| !value.eq_ignore_ascii_case("websocket"))
            || !valid_connection
            || !key_valid
            || ws_version.as_deref() != Some("13")
            // A browser always offers `permessage-deflate`. RFC 6455 section 9.1 lets the server accept none of the offered
            // extensions, which is what the 101 reply below does (it never carries `sec-websocket-extensions`).
            || origin.is_none()
            || host.is_none()
            // The token travels in the CONNECT packet, never in a header, so one here is a client that is not a Socket.IO player.
            || (socketio && (token.is_some() || !socketio::is_websocket_target(&path)))
        {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "잘못된 WebSocket handshake")).await;
        }
        json!({})
    } else if file_mount.is_some() {
        if !matches!(method.as_str(), "GET" | "HEAD") || len.is_some_and(|length| length != 0) {
            return reply_object(&mut w, &err("WIRE.BAD_REQUEST", "관리 파일 mount는 본문 없는 GET/HEAD만 지원함").to_string()).await;
        }
        json!({})
    } else {
        if method != "POST" {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "POST만")).await;
        }
        if rest_match.is_some()
            && content_type
                .as_deref()
                .is_none_or(|value| !value.split(';').next().is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json")))
        {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "REST POST requires application/json")).await;
        }
        if sse && accept.as_deref() != Some("text/event-stream") {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "Accept: text/event-stream 필요")).await;
        }
        if sse
            && content_type
                .as_deref()
                .is_none_or(|value| !value.split(';').next().is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json")))
        {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "Content-Type: application/json 필요")).await;
        }
        let Some(len) = len else { return reply(&mut w, &err("WIRE.BAD_REQUEST", "content-length 필요")).await };
        // 상한을 넘는 본문은 읽기 전에 거부한다. 잘라서 처리하지 않는다(r7 R7-04).
        if len > MAX_BODY {
            return reply(&mut w, &err("WIRE.PAYLOAD_TOO_LARGE", "본문 1MiB 초과")).await;
        }
        raw_body.resize(len, 0);
        match tokio::time::timeout_at(deadline, rd.read_exact(&mut raw_body)).await {
            Err(_) => return reply(&mut w, &err("WIRE.REQUEST_TIMEOUT", "요청 본문 수신 기한 초과")).await,
            Ok(Err(_)) => return,
            Ok(Ok(_)) => {}
        }
        if path == "/files/put"
            && runtime.infrastructure.multipart_file_ingress
            && content_type.as_deref().is_some_and(multipart_ingress::is_multipart)
        {
            match multipart_ingress::parse(content_type.as_deref().unwrap_or_default(), &raw_body) {
                Ok(body) => body,
                Err(code) => return reply(&mut w, &err(code, "Invalid bounded managed-file multipart form")).await,
            }
        } else if rest_match.is_some() {
            match rest_transport::parse_json(&raw_body) {
                Ok(body) => body,
                Err(message) => return reply(&mut w, &err("WIRE.BAD_REQUEST", message)).await,
            }
        } else {
            let Ok(body) = serde_json::from_slice::<Value>(&raw_body) else {
                return reply(&mut w, &err("WIRE.BAD_REQUEST", "JSON 형식 오류")).await;
            };
            body
        }
    };
    // All authenticated execution, tenant/admission, rollout, deployment
    // fence and response handling reuse the existing wire path.
    let path = match rest_match.as_ref() {
        Some(matched) => matched.route.canonical_path().to_owned(),
        None => path,
    };
    let method = if rest_match.is_some() { "POST".to_owned() } else { method };
    let is_session_route = path == "/session" && method == "POST";
    let verification = match token.as_deref() {
        None => None,
        Some(token) => Some(match &runtime.authenticator {
            None => keys.verify_session(token),
            Some(provider) => match tokio::time::timeout_at(
                deadline,
                // A delegation header is never accepted on /session. Do not
                // provision a principal while authenticating such a request.
                if is_session_route && on_behalf_of.is_none() { provider.provision_or_verify_session(token) } else { provider.verify_session(token) },
            )
            .await
            {
                Ok(result) => result,
                Err(_) => Err(auth::AuthError::Unavailable),
            },
        }),
    };
    let session = match verification {
        None => None,
        Some(Ok(s)) => Some(s),
        Some(Err(auth::AuthError::Expired)) => {
            w.trace.set_cause("auth.expired");
            return reply(&mut w, &err("WIRE.TOKEN_EXPIRED", "세션 만료")).await;
        }
        Some(Err(auth::AuthError::Unavailable)) => return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "인증 제공자 또는 사용자 연결 조회 실패")).await,
        Some(Err(error)) => {
            let body = token_refused(&mut w.trace, runtime.options.developer_diagnostics, &error);
            return reply(&mut w, &body).await;
        }
    };
    // SEC-05: remember who authenticated, so a write commits only while that principal's row still allows it.
    if let Some(grant) = session.as_ref().and_then(|s| s.durable.as_ref()) {
        let lease = spike_v3_write::lease::PrincipalLease {
            issuer: grant.issuer.clone(),
            subject: grant.subject.clone(),
            actor_id: grant.actor_id,
            issued_at: grant.issued_at,
            min_iat: grant.min_iat,
            actor_resource: spike_v3_write::lease::actor_resource(&facts),
        };
        if !spike_v3_write::lease::bind(lease) {
            return reply(&mut w, &err("WIRE.INTERNAL", "principal 바인딩 실패")).await;
        }
    }
    // SEC-02: resolve the active tenant before any database work. An intent without an active membership is one bounded refusal.
    match resolve_tenant(&runtime, session.as_ref(), tenant_header.as_deref(), deadline).await {
        Ok(()) => {}
        Err(code) => return reply(&mut w, &err(code, "tenant를 사용할 수 없음")).await,
    }
    if !(websocket && token.is_none()) {
        let route = if file_mount.is_some() { admission::Route::ManagedFiles } else { admission::Route::from_request(&path, &method) };
        if enforce_admission(&mut w, &runtime, session.as_ref(), route, deadline).await {
            return;
        }
    }
    if let Some(matched) = rest_match.as_ref() {
        // Configuration creates no principal and grants no authority. Bind
        // only after shared authentication, membership and route admission;
        // peer-contract/delegated REST is not enabled.
        if session.is_none() {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "REST requires a verified session")).await;
        }
        if expected_contract.is_none() {
            return reply(&mut w, &err("WIRE.CONTRACT_REQUIRED", "REST requires x-aip-contract")).await;
        }
        if contract_fingerprint.is_none() || expected_contract.as_deref() != contract_fingerprint.as_deref() {
            return reply(&mut w, &err("WIRE.CONTRACT_MISMATCH", "REST requires the current contract")).await;
        }
        if on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "REST delegation is not enabled")).await;
        }
        let mut keys = header_values.iter().filter(|(name, _)| name == "idempotency-key").map(|(_, value)| value.as_str());
        let key = keys.next();
        if keys.next().is_some() {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "REST accepts one Idempotency-Key")).await;
        }
        body = match matched.bind(&facts, wire, body, key) {
            Ok(body) => body,
            Err(message) => return reply(&mut w, &err("WIRE.BAD_REQUEST", message)).await,
        };
    }
    if path == "/objects/sign" || path == "/objects/confirm" || path.starts_with("/objects/multipart/") {
        if expected_contract.as_deref() != contract_fingerprint.as_deref() || expected_contract.is_none() {
            return reply_object(&mut w, &err("WIRE.CONTRACT_MISMATCH", "object API 계약 지문 필요")).await;
        }
        if on_behalf_of.is_some() {
            return reply_object(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        budget::set(deadline.checked_sub(budget::REPLY_MARGIN).unwrap_or(deadline));
        let result = object_transport::control(&runtime, &facts, wire, session.as_ref(), &body, &path).await;
        return reply_object(&mut w, &result.to_string()).await;
    }
    // 기대 계약은 권한을 부여하지 않는다. 불일치면 DB·멱등 재생·쓰기 실행 전에 거부한다.
    let write_extension = path == "/apply" && body["request"].get("extension").is_some();
    // OPS-01: a client built for the peer contract of an operator-approved pair may call exactly what the manifest lists. The decision
    // needs an authenticated session (an unauthenticated caller learns nothing about the manifest) and is a candidate only: it replaces
    // the fingerprint comparison below, never authentication, policy, validation, rollout gates or the deployment fence.
    let compat = if session.is_some() && expected_contract.is_some() && expected_contract.as_deref() != contract_fingerprint.as_deref() {
        compatibility_route(
            &runtime,
            &method,
            &path,
            &body,
            expected_contract.as_deref(),
            contract_fingerprint.as_deref(),
            wire,
            on_behalf_of.is_some(),
        )
    } else {
        Compat::NotPeer
    };
    let compatibility_client: Option<String> = compat.client().map(str::to_owned);
    let rag_path = path.starts_with("/rag/");
    if rag_path && (expected_contract.is_none() || expected_contract.as_deref() != contract_fingerprint.as_deref()) {
        return reply(&mut w, &err("WIRE.CONTRACT_MISMATCH", "RAG API 계약 지문 필요")).await;
    }
    if rag_path && method != "POST" {
        return reply(&mut w, &err("WIRE.BAD_REQUEST", "RAG API는 POST만 허용함")).await;
    }
    if ["/read", "/apply", "/status"].contains(&path.as_str()) && !write_extension {
        // O-03: 다른 경로와 같이 헤더 없는 요청도 거부한다. 지문을 모르는 raw 클라이언트는 /capabilities에서 얻는다.
        // 계약이 없는 서버(resources 없는 facts)는 서비스가 만들 수 없는 상태라 기존 동작을 유지한다.
        match expected_contract.as_deref() {
            None if contract_fingerprint.is_some() => {
                return reply(&mut w, &err("WIRE.CONTRACT_REQUIRED", "x-aip-contract 헤더 필요(계약 지문은 /capabilities에서 얻음)")).await;
            }
            Some(expected) if contract_fingerprint.as_deref() != Some(expected) && compatibility_client.is_none() => {
                return reply(&mut w, &compat.refusal("생성 계약과 서버 계약이 다름").to_string()).await;
            }
            _ => {}
        }
    }
    if write_extension {
        if !runtime.write_extensions || runtime.extensions.is_none() {
            return reply(&mut w, &err("WIRE.NOT_FOUND", "공식 WRITE 확장은 명시적 서버 설정이 필요함")).await;
        }
        if session.is_none() {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "공식 WRITE 확장은 서명 세션이 필요함")).await;
        }
        if (expected_contract.is_none() || expected_contract.as_deref() != contract_fingerprint.as_deref()) && compatibility_client.is_none() {
            return reply(&mut w, &compat.refusal("생성 WRITE 계약 지문이 필요함").to_string()).await;
        }
        let request = &body["request"];
        let exact = body.as_object().is_some_and(|body| body.len() == 2 && body.contains_key("key") && body.contains_key("request"))
            && request.as_object().is_some_and(|request| request.len() == 2 && request.contains_key("extension") && request.contains_key("input"))
            && body["key"].as_str().is_some_and(valid_key);
        let Some(name) = request["extension"].as_str().filter(|_| exact) else {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "WRITE 요청은 key/request와 extension/input만 허용함")).await;
        };
        if let Some((resource, extension)) = name.split_once('.') {
            if facts["resources"][resource]["extensions"][extension]["internal"] == true {
                return reply(&mut w, &err("WIRE.NOT_EXPOSED", "server-only WRITE 확장은 공개 호출할 수 없음")).await;
            }
        }
        if let Err(error) = spike_v4_worker::write::validate_write(&facts, name, &request["input"], wire) {
            return reply(&mut w, &err(error.code, &error.msg)).await;
        }
    }
    if path == "/extension" {
        if runtime.extensions.is_none() {
            return reply(&mut w, &err("WIRE.NOT_FOUND", "공식 확장은 명시적 서버 설정이 필요함")).await;
        }
        if session.is_none() {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "공식 확장은 서명 세션이 필요함")).await;
        }
        if expected_contract.is_none() || expected_contract.as_deref() != contract_fingerprint.as_deref() {
            return reply(&mut w, &compat.refusal("생성 확장 계약 지문이 필요함").to_string()).await;
        }
        let valid_body = body.as_object().is_some_and(|o| o.len() == 2 && o.contains_key("extension") && o.contains_key("input"));
        let Some(name) = body["extension"].as_str().filter(|_| valid_body) else {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "확장 본문은 extension/input만 허용함")).await;
        };
        if let Some((resource, extension)) = name.split_once('.') {
            if facts["resources"][resource]["extensions"][extension]["internal"] == true {
                return reply(&mut w, &err("WIRE.NOT_EXPOSED", "server-only 확장은 공개 호출할 수 없음")).await;
            }
        }
        if let Err(e) = spike_v4_worker::validate_read(&facts, name, &body["input"], wire) {
            return reply(&mut w, &err(e.code, &e.msg)).await;
        }
    }
    if path == "/operation" {
        if session.is_none() {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "operation은 검증된 세션이 필요함")).await;
        }
        if (expected_contract.is_none() || expected_contract.as_deref() != contract_fingerprint.as_deref()) && compatibility_client.is_none() {
            return reply(&mut w, &compat.refusal("생성 operation 계약 지문이 필요함").to_string()).await;
        }
        let exact = body.as_object().is_some_and(|body| body.len() == 2 && body.contains_key("operation") && body.contains_key("input"));
        let Some(name) = body["operation"].as_str().filter(|_| exact) else {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "operation 본문은 operation/input만 허용함")).await;
        };
        if let Err(error) = spike_v4_worker::validate_operation(&facts, name, &body["input"], wire) {
            return reply(&mut w, &err(error.code, &error.msg)).await;
        }
        let operation = &facts["operations"][name];
        let native = operation["nativePlan"]["kind"] == "keyed";
        if native {
            if operation["kind"] != "read"
                || operation["effect"] != "none"
                || operation["access"].as_object().is_none_or(|access| !access.is_empty())
                || !operation["implementation"].as_str().is_some_and(str::is_empty)
                || operation["dependencies"]["worker"].as_array().is_none_or(|deps| !deps.is_empty())
            {
                return reply(&mut w, &err("WIRE.UNSUPPORTED", "native operation facts가 worker-free checked plan 계약과 다름")).await;
            }
        } else if runtime.extensions.is_none() {
            return reply(&mut w, &err("WIRE.NOT_FOUND", "operation은 서버 worker 설정이 필요함")).await;
        }
    }
    if path == "/operation/stream" {
        if session.is_none() {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "operation stream은 검증된 세션이 필요함")).await;
        }
        if expected_contract.is_none() || expected_contract.as_deref() != contract_fingerprint.as_deref() {
            return reply(&mut w, &compat.refusal("생성 operation 계약 지문이 필요함").to_string()).await;
        }
        if accept.as_deref() != Some("text/event-stream") {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "Accept: text/event-stream 필요")).await;
        }
        if content_type
            .as_deref()
            .is_none_or(|value| !value.split(';').next().is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json")))
        {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "Content-Type: application/json 필요")).await;
        }
        let exact = body.as_object().is_some_and(|body| body.len() == 2 && body.contains_key("operation") && body.contains_key("input"));
        let Some(name) = body["operation"].as_str().filter(|_| exact) else {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "operation 본문은 operation/input만 허용함")).await;
        };
        if let Err(error) = spike_v4_worker::validate_stream(&facts, name, &body["input"], wire) {
            return reply(&mut w, &err(error.code, &error.msg)).await;
        }
        if on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        if runtime.extensions.is_none() {
            return reply(&mut w, &err("WIRE.NOT_FOUND", "operation stream은 서버 worker 설정이 필요함")).await;
        }
        if runtime.infrastructure.relational.is_some() {
            return reply(&mut w, &err("WIRE.ADAPTER_UNSUPPORTED", "operation stream은 이 DB adapter에서 지원하지 않음")).await;
        }
    }
    if path == "/capabilities" {
        if session.is_none() {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "capability 탐색은 검증된 세션이 필요함")).await;
        }
        if body.get("compatibility").is_some() && compatibility_configured(&runtime) {
            let result = compatibility_discovery(
                &runtime,
                &facts,
                wire,
                &method,
                &path,
                &body,
                expected_contract.as_deref(),
                contract_fingerprint.as_deref(),
                on_behalf_of.is_some(),
                deadline,
            )
            .await;
            return reply(&mut w, &result.to_string()).await;
        }
        if let Err(message) = spike_v5_sdk::public_catalog::projection_request(&body) {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", message)).await;
        }
    }
    // SEC-12: policies that name actions or spend a cost budget need the request, so they are admitted after it is validated and
    // before any database or worker work.
    if runtime.admission.as_ref().is_some_and(|admission| admission.wants_actions(admission::Route::from_request(&path, &method))) {
        let route = admission::Route::from_request(&path, &method);
        if enforce_action_admission(&mut w, &runtime, session.as_ref(), route, &facts, &path, &body, wire, deadline).await {
            return;
        }
    }
    let browser_ws = websocket && token.is_none();
    let managed = path.starts_with("/jobs/")
        || path.starts_with("/files/")
        || file_mount.is_some()
        || rag_path
        || path == "/events/read"
        || path == "/events/head"
        || path.starts_with("/oauth/")
        || messages_path
        || privacy_path
        || sse
        || websocket;
    if managed {
        // A link to an external account belongs to the signed-in principal itself; a delegation is never honored for it.
        if path.starts_with("/oauth/") && on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        if !browser_ws && session.as_ref().and_then(|s| s.durable.as_ref()).is_none() {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "관리 실행은 제품 principal 세션이 필요함")).await;
        }
        if !sse
            && !websocket
            && (expected_contract.is_none() || expected_contract.as_deref() != contract_fingerprint.as_deref())
            && compatibility_client.is_none()
        {
            return reply(&mut w, &compat.refusal("관리 실행 계약 지문 필요").to_string()).await;
        }
    }
    if privacy_path {
        // These routes act only on the signed-in account; a delegation is never honored here (and never silently dropped).
        if on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        let (Some(session), Some(privacy_runtime)) = (session.as_ref(), runtime.infrastructure.privacy.as_ref()) else {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "제품 principal 세션이 필요함")).await;
        };
        let owner = match tokio::time::timeout_at(deadline, durable::validate_principal(&runtime, &facts, wire, session)).await {
            Ok(Ok(owner)) => owner,
            Ok(Err("WIRE.UNAUTHENTICATED" | "WIRE.TOKEN_EXPIRED")) => {
                return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "제품 principal 검증 실패")).await;
            }
            Ok(Err(_)) | Err(_) => return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "제품 principal 검증 실패")).await,
        };
        let (Some(pool), Some(deployment)) = (runtime.db_pool.as_ref(), runtime.deployment.as_ref()) else {
            return reply(&mut w, &err("WIRE.NOT_AVAILABLE", "배포 schema가 필요함")).await;
        };
        let Ok(infra) = aip_execution::infrastructure_schema(&deployment.schema) else {
            return reply(&mut w, &err("WIRE.INTERNAL", "infra schema 오류")).await;
        };
        let mut db = match pool.acquire_until(deadline).await {
            Ok(db) => db,
            Err(_) => return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "DB 연결 기한 초과")).await,
        };
        let actor_ref = session.actor_resource_id.clone().unwrap_or_else(|| session.actor_id.to_string());
        let handler = privacy::Handler {
            runtime: privacy_runtime,
            schema: &deployment.schema,
            infra: &infra,
            facts: &facts,
            wire,
            actor_id: session.actor_id,
            owner: &owner,
            objects: runtime.infrastructure.objects.as_ref(),
            tenancy: runtime.infrastructure.tenancy.as_ref().map(|tenancy| &tenancy.model),
            actor_ref: &actor_ref,
        };
        match tokio::time::timeout_at(deadline, handler.handle(&mut db, &path, &body)).await {
            Ok(mut result) => {
                if let Some(fingerprint) = contract_fingerprint.as_ref().filter(|_| result["ok"] == true) {
                    result["contractFingerprint"] = json!(&**fingerprint);
                }
                let _ = db.release().await;
                // Export retrieval delivers already-stored personal data, not
                // a new committed effect. A closure/revocation while fetching
                // it must not expose the content. The erase receipt itself is
                // intentionally returned after the account has been closed.
                if path == "/privacy/export/get" && result["ok"] == true {
                    if let Err((code, message)) =
                        recheck_read_principal(&runtime, Some(&keys), Some(session), token.as_deref().unwrap_or(""), deadline).await
                    {
                        return reply(&mut w, &err(code, message)).await;
                    }
                }
                return reply(&mut w, &result.to_string()).await;
            }
            Err(_) => {
                std::mem::drop(db);
                return reply(&mut w, &json!({"ok":false,"code":"WIRE.REQUEST_TIMEOUT"}).to_string()).await;
            }
        }
    }
    if rag_path {
        if on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        let Ok(_slot) = runtime.extension_slots.try_acquire() else {
            return reply(&mut w, &err("WIRE.SERVER_BUSY", "RAG 동시 실행 상한")).await;
        };
        let Some(engine) = runtime.infrastructure.rag.as_ref() else {
            return reply(&mut w, &err("WIRE.NOT_AVAILABLE", "RAG 서비스가 비활성화됨")).await;
        };
        let Some(session) = session.as_ref() else {
            return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "RAG에는 제품 principal 세션이 필요함")).await;
        };
        let Some(_principal_slot) = runtime.principal_slots.workers.try_acquire(&admission::principal(Some(session))) else {
            return reply(&mut w, &err("WIRE.SERVER_BUSY", "principal별 RAG 동시 실행 상한")).await;
        };
        let owner = match tokio::time::timeout_at(deadline, durable::validate_principal(&runtime, &facts, wire, session)).await {
            Ok(Ok(owner)) => owner,
            Ok(Err("WIRE.UNAUTHENTICATED" | "WIRE.TOKEN_EXPIRED")) => {
                return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "RAG 제품 principal 검증 실패")).await;
            }
            Ok(Err("WIRE.TENANT_FORBIDDEN")) => return reply(&mut w, &err("WIRE.TENANT_FORBIDDEN", "tenant를 사용할 수 없음")).await,
            Ok(Err(_)) | Err(_) => return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "RAG 제품 principal 검증 실패")).await,
        };
        let fingerprint = contract_fingerprint.as_deref().unwrap_or_default();
        let result = match tokio::time::timeout_at(
            deadline,
            rag_transport::handle(engine, &owner, &path, &body, runtime.infrastructure.rag_client_index, fingerprint),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => json!({"ok":false,"code":"WIRE.REQUEST_TIMEOUT"}),
        };
        if result["ok"] == true {
            match tokio::time::timeout_at(deadline, durable::validate_principal(&runtime, &facts, wire, session)).await {
                Ok(Ok(current_owner)) if current_owner == owner => {}
                Ok(Err("WIRE.UNAUTHENTICATED" | "WIRE.TOKEN_EXPIRED")) => {
                    return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "RAG 처리 중 신원 폐기 또는 만료")).await;
                }
                Ok(Err("WIRE.TENANT_FORBIDDEN")) => return reply(&mut w, &err("WIRE.TENANT_FORBIDDEN", "RAG 처리 중 tenant 멤버십 폐기")).await,
                _ => return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "RAG 반환 전 신원 검증 실패")).await,
            }
        }
        return reply(&mut w, &result.to_string()).await;
    }
    if sse || websocket {
        // SEC-07: subscriptions and realtime endpoints do not honor delegation.
        // They return before the ordinary request admission gate below, so refuse
        // the header here instead of silently dropping the named subject.
        if on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        if !socketio && !runtime.infrastructure.realtime.enabled {
            return reply(&mut w, &err("WIRE.NOT_AVAILABLE", "실시간 전송이 비활성화됨")).await;
        }
        // Socket.IO has no place for a contract fingerprint: its one event is fixed by the transport, not by the contract.
        let fingerprint = match contract_fingerprint.as_deref() {
            Some(fingerprint) => fingerprint,
            None if socketio => "",
            None => return reply(&mut w, &err("WIRE.NOT_AVAILABLE", "이벤트 계약 지문 없음")).await,
        };
        let subscription = if sse {
            let subscription = match realtime::Subscription::parse(&raw_body) {
                Ok(subscription) => subscription,
                Err(code) => return reply(&mut w, &err(code, "잘못된 이벤트 구독 본문")).await,
            };
            if subscription.contract_fingerprint != fingerprint {
                return reply(&mut w, &err("WIRE.CONTRACT_MISMATCH", "이벤트 구독 계약 지문이 다름")).await;
            }
            Some(subscription)
        } else {
            None
        };
        // 토큰 없는 브라우저 WebSocket은 첫 프레임 인증 전까지 pre-auth 슬롯만 쓴다. 인증 뒤에 `stream_ws`가 정식 슬롯을 잡는다.
        let browser_slots = if websocket && token.is_none() { realtime::BrowserSlots::acquire_preauth(&runtime) } else { None };
        let _slot = if websocket && token.is_none() { None } else { runtime.realtime_slots.try_acquire().ok() };
        if browser_slots.is_none() && _slot.is_none() {
            return reply(&mut w, &err("WIRE.SERVER_BUSY", "실시간 연결 상한")).await;
        }
        // A token-bearing connection holds its principal's share for as long as the stream runs. Browser sockets take theirs
        // when the auth frame identifies the principal.
        let _principal_slot = if browser_slots.is_none() {
            match runtime.principal_slots.realtime.try_acquire(&admission::principal(session.as_ref())) {
                Some(permit) => Some(permit),
                None => return reply(&mut w, &err("WIRE.SERVER_BUSY", "principal별 실시간 연결 상한")).await,
            }
        } else {
            None
        };
        if sse {
            if let Err(error) = realtime::send_sse_headers(&mut trace::HeadTap::new(&mut w.writer, &mut w.trace), w.origin.as_deref()).await {
                crate::log_line!("{{\"event\":\"realtime_write_failed\",\"transport\":\"sse\",\"kind\":\"{:?}\"}}", error.kind());
                return;
            }
            let (Some(token), Some(admitted)) = (token, session) else { return };
            let _ = realtime::stream_sse(&mut w.writer, subscription.unwrap(), token, admitted, fingerprint.to_owned(), facts, runtime.clone(), wire)
                .await;
            return;
        }
        let ws_key = ws_key.as_deref().unwrap();
        let accept_key = tokio_tungstenite::tungstenite::handshake::derive_accept_key(ws_key.as_bytes());
        let response =
            format!("HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: {accept_key}\r\n\r\n");
        let upgrade = async {
            let mut tap = trace::HeadTap::new(&mut w.writer, &mut w.trace);
            tap.write_all(response.as_bytes()).await?;
            tap.flush().await
        };
        match tokio::time::timeout(server::REQUEST_TIMEOUT, upgrade).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) | Err(_) => return,
        }
        let io = tokio::io::join(rd, w.writer);
        if let Some(options) = runtime.infrastructure.socketio.clone().filter(|_| socketio) {
            let admit_runtime = runtime.clone();
            let frame_runtime = runtime.clone();
            let frame_facts = facts.clone();
            let admitted = Arc::new(std::sync::Mutex::new(session.map(Arc::new)));
            let connect_admitted = admitted.clone();
            let _ = socketio::serve_with_handler(
                io,
                &options,
                move |token: &str, tenant: Option<&str>| -> socketio::AdmitFuture {
                    let (token, tenant, runtime, slots, admitted) =
                        (token.to_owned(), tenant.map(str::to_owned), admit_runtime.clone(), browser_slots.clone(), connect_admitted.clone());
                    Box::pin(async move {
                        let current = realtime::admit_browser_session(&runtime, slots.as_deref(), &token).await?;
                        // SEC-02: bind the connection to the tenant it named, after the membership check, once.
                        resolve_tenant(&runtime, Some(&current), tenant.as_deref(), tokio::time::Instant::now() + server::DB_PREFLIGHT_TIMEOUT)
                            .await?;
                        let mut pinned = admitted.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                        if pinned.as_ref().is_some_and(|original| !same_write_principal(original, &current)) {
                            return Err("WIRE.UNAUTHENTICATED");
                        }
                        let remaining = current.remaining_ms();
                        if remaining == 0 {
                            return Err("WIRE.TOKEN_EXPIRED");
                        }
                        *pinned = Some(Arc::new(current));
                        Ok(std::time::Duration::from_millis(remaining))
                    })
                },
                move |token, sid, frame| -> socketio::FrameFuture {
                    let (token, sid, runtime, facts) = (token, sid, frame_runtime.clone(), frame_facts.clone());
                    let admitted = admitted.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
                    Box::pin(async move {
                        let admitted = admitted.ok_or("WIRE.UNAUTHENTICATED")?;
                        start_watch_session(&runtime, &facts, wire, &token, &sid, frame, &admitted).await
                    })
                },
            )
            .await;
            return;
        }
        let _ = realtime::stream_ws(io, token, browser_slots, session, fingerprint.to_owned(), facts, runtime.clone(), wire).await;
        return;
    }
    // From here the request is a bounded one: its steps (checkout, tenant context, SQL, transaction, connection reset) share
    // REQUEST_TIMEOUT instead of each taking its own. Streams and transfers returned above; the operation stream clears it.
    budget::set(deadline);
    if path == "/session" {
        if !body.as_object().is_some_and(|body| body.is_empty()) {
            return reply(&mut w, &err("WIRE.BAD_REQUEST", "session 본문은 빈 객체")).await;
        }
        if on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        let remaining = session.as_ref().map(auth::Session::remaining_ms);
        if remaining == Some(0) {
            return reply(&mut w, &err("WIRE.TOKEN_EXPIRED", "세션 만료")).await;
        }
        let result = json!({
            "ok": true,
            "principal": { "actorId": session.as_ref().map(|s| s.actor_resource_id.clone().unwrap_or_else(||s.actor_id.to_string())) },
            "remainingMs": remaining,
        });
        return reply(&mut w, &result.to_string()).await;
    }
    // OPS-11: an operator rollout gate may withdraw an operation or extension from a caller. It runs after authentication and before any
    // execution, journal replay or job enqueue, and it can only refuse: every later check still applies to what it lets through.
    if let Some(rollout) = runtime.infrastructure.rollout.as_ref() {
        let target = match path.as_str() {
            "/operation" | "/operation/stream" | "/jobs/enqueue" => body["operation"].as_str().map(|name| format!("operation:{name}")),
            "/extension" => body["extension"].as_str().map(|name| format!("extension:{name}")),
            "/apply" if write_extension => body["request"]["extension"].as_str().map(|name| format!("extension:{name}")),
            _ => None,
        };
        if let Some(target) = target {
            if let Err(denial) = rollout.admit(&target, session.as_ref().map(|session| session.actor_id)) {
                return reply(&mut w, &err(denial.code(), denial.message())).await;
            }
        }
    }
    // Take the worker slot before any database work. Otherwise a slow or silent database lets any number of extension requests
    // queue for a connection, because the slot limit would only count requests that already hold one.
    let needs_extension_slot = path == "/extension" || path == "/operation" || path == "/operation/stream" || write_extension;
    let mut extension_slot = if needs_extension_slot { runtime.extension_slots.try_acquire().ok() } else { None };
    let saturated = needs_extension_slot && extension_slot.is_none();
    // A saturated server still answers a completed key from the journal, but only when the database answers promptly.
    // A request over the limit that cannot be answered that way gets the same `WORKER_BUSY` as any other.
    let early_deadline = if saturated { deadline.min(tokio::time::Instant::now() + SATURATED_REPLAY_BUDGET) } else { deadline };
    let busy = || err("WIRE.WORKER_BUSY", "로컬 확장 동시 호출 상한");
    let mut early_write_db = None;
    let mut early_write_result = None;
    let mut early_write_fence_checked = false;
    // SEC-07: a delegated request is admitted (grant checked) before anything is answered, so it skips the early journal replay.
    if write_extension && runtime.infrastructure.relational.is_none() && on_behalf_of.is_none() {
        if let Some(pool) = runtime.db_pool.as_ref() {
            let mut db = match pool.acquire_until(early_deadline).await {
                Ok(db) => db,
                Err(_) if saturated => return reply(&mut w, &busy()).await,
                Err(_) => return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "DB 연결 또는 pool checkout 기한 초과")).await,
            };
            if let Some(fence) = &runtime.deployment {
                if let Err(result) = check_deployment_fence(&db, &facts, fence, early_deadline).await {
                    std::mem::drop(db);
                    if saturated && result["code"] == "WIRE.DB_UNAVAILABLE" {
                        return reply(&mut w, &busy()).await;
                    }
                    return reply(&mut w, &result.to_string()).await;
                }
                early_write_fence_checked = true;
            }
            let replay = tokio::time::timeout_at(
                early_deadline,
                write_extension::replay_completed(&mut db, &facts, &body, session.as_ref().map(|session| session.actor_id), wire),
            )
            .await;
            match replay {
                Ok(Ok(Some(result))) => {
                    early_write_result = Some(result);
                    early_write_db = Some(db);
                }
                Ok(Ok(None)) if saturated => {
                    let _ = db.release().await;
                    return reply(&mut w, &busy()).await;
                }
                Ok(Ok(None)) => early_write_db = Some(db),
                Ok(Err(result)) => {
                    let _ = db.release().await;
                    return reply(&mut w, &result.to_string()).await;
                }
                // The lookup is still in flight on this connection. `release` would queue a reset behind it and wait for a database
                // that is not answering, so the reply would outlive the request deadline: discard the connection instead.
                Err(_) if saturated => {
                    std::mem::drop(db);
                    return reply(&mut w, &busy()).await;
                }
                Err(_) => {
                    std::mem::drop(db);
                    return reply(&mut w, &json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE","msg":"완료 멱등 결과 조회 기한 초과"}).to_string()).await;
                }
            }
        }
    }
    if early_write_result.is_some() {
        extension_slot = None;
    }
    let _extension_slot = if needs_extension_slot && early_write_result.is_none() {
        match extension_slot.take() {
            Some(slot) => Some(slot),
            None => return reply(&mut w, &busy()).await,
        }
    } else {
        None
    };
    let _extension_principal_slot = if _extension_slot.is_some() {
        match runtime.principal_slots.workers.try_acquire(&admission::principal(session.as_ref())) {
            Some(permit) => Some(permit),
            None => {
                if let Some(db) = early_write_db.take() {
                    let _ = db.release().await;
                }
                return reply(&mut w, &err("WIRE.WORKER_BUSY", "principal별 로컬 확장 동시 호출 상한")).await;
            }
        }
    } else {
        None
    };
    if path == "/operation/stream" {
        budget::clear();
        let Some(session) = session.as_ref() else { return };
        let name = body["operation"].as_str().unwrap_or_default();
        let call = stream_transport::StreamCall {
            runtime: &runtime,
            facts: &facts,
            wire,
            keys: &keys,
            session,
            token: token.as_deref().unwrap_or_default(),
            name,
            input: &body["input"],
            fingerprint: contract_fingerprint.as_deref(),
        };
        stream_transport::serve(&mut w, &mut rd, call).await;
        return;
    }
    if let Some(backend) = runtime.infrastructure.relational.clone() {
        // Delegation is a PostgreSQL product feature; fail closed instead of ignoring the header.
        if on_behalf_of.is_some() {
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        if path == "/capabilities" {
            // A configured adapter must pass its own deployment/readiness
            // fence, not fall through to PostgreSQL or a fake read result.
            match tokio::time::timeout_at(deadline, backend.ready()).await {
                Ok(Ok(())) => {}
                Ok(Err(code)) => return reply(&mut w, &err(code, "capability deployment check failed")).await,
                Err(_) => return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "capability deployment check timed out")).await,
            }
            if session.as_ref().is_some_and(|session| session.remaining_ms() == 0) {
                return reply(&mut w, &err("WIRE.TOKEN_EXPIRED", "capability session expired")).await;
            }
            let mut result = capability_catalog(&facts, &runtime, wire, spike_v5_sdk::public_catalog::projection_request(&body) == Ok(true));
            if let Some(fingerprint) = contract_fingerprint.as_ref() {
                result["contractFingerprint"] = json!(&**fingerprint);
                add_canonical_fingerprint(&mut result, &path, &facts, wire, fingerprint);
            }
            return reply(&mut w, &result.to_string()).await;
        }
        if path.starts_with("/jobs/")
            || path == "/events/read"
            || path == "/events/head"
            || path.starts_with("/oauth/")
            || path.starts_with("/messages/")
            || path.starts_with("/files/")
        {
            let Some(jobs) = &runtime.infrastructure.relational_jobs else {
                return reply(&mut w, &err("WIRE.ADAPTER_UNSUPPORTED", "durable job adapter가 설정되지 않음")).await;
            };
            let Some(grant) = session.as_ref().and_then(|session| session.durable.as_ref()) else {
                return reply(&mut w, &err("WIRE.UNAUTHENTICATED", "job에는 제품 principal 세션이 필요함")).await;
            };
            let mut result = match tokio::time::timeout_at(deadline, jobs.handle(&path, &body, grant)).await {
                Ok(result) => result,
                Err(_) if path == "/jobs/enqueue" || path == "/jobs/cancel" || path == "/jobs/signal" => {
                    json!({"ok":false,"code":"WIRE.COMMIT_UNKNOWN"})
                }
                Err(_) => json!({"ok":false,"code":"WIRE.DB_UNAVAILABLE"}),
            };
            if result["ok"] == true {
                match compatibility_client.as_deref() {
                    Some(client) => compatibility_echo(&mut result, &runtime, client, wire),
                    None => result["contractFingerprint"] = json!(contract_fingerprint.as_deref().unwrap_or("")),
                }
            }
            return reply(&mut w, &result.to_string()).await;
        }
        if write_extension {
            let mut result = run_relational_write_extension(
                &runtime,
                &backend,
                &facts,
                wire,
                session.as_ref(),
                token.as_deref().unwrap_or(""),
                deadline,
                body["key"].as_str().unwrap(),
                &body["request"],
                contract_fingerprint.as_deref(),
            )
            .await;
            if let Some(cause) = shape_extension_failure(&mut result, runtime.options.developer_diagnostics) {
                w.trace.set_cause(&cause);
            }
            if let Some(client) = compatibility_client.as_deref().filter(|_| result["ok"] == true) {
                compatibility_echo(&mut result, &runtime, client, wire);
            }
            return reply(&mut w, &result.to_string()).await;
        }
        if path == "/extension" {
            let Some(config) = runtime.extensions.as_ref() else {
                return reply(&mut w, &err("WIRE.ADAPTER_UNSUPPORTED", "확장 worker가 설정되지 않음")).await;
            };
            let mut worker = match spike_v4_worker::Worker::try_start_configured(
                config.lang,
                config.dir.to_str().unwrap(),
                runtime.infrastructure.worker_launch.clone(),
            )
            .await
            {
                Ok(worker) => worker,
                Err(_) => return reply(&mut w, &err("WIRE.WORKER_FAILED", "공식 worker 실행 실패")).await,
            };
            let Some(name) = body["extension"].as_str() else {
                worker.stop().await;
                return reply(&mut w, &err("WIRE.BAD_REQUEST", "확장 이름(`extension`) 필요")).await;
            };
            let Some((resource, extension)) = name.split_once('.') else {
                worker.stop().await;
                return reply(&mut w, &err("WIRE.BAD_REQUEST", "확장은 `Resource.name`")).await;
            };
            let extension_deadline_ms = facts["resources"][resource]["extensions"][extension]["deadlineMs"].as_u64().unwrap_or(1000);
            let now = match budget::timeout(server::DB_PREFLIGHT_TIMEOUT, backend.now()).await {
                Ok(Ok(now)) => now,
                Ok(Err(code)) => {
                    worker.stop().await;
                    return reply(&mut w, &err(code, "실행 전 DB 조회 실패")).await;
                }
                Err(_) => {
                    worker.stop().await;
                    return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "실행 전 DB 조회 기한 초과")).await;
                }
            };
            let caller = Caller { actor_id: session.as_ref().map(|s| s.actor_id), now };
            if let Err(error) = worker.set_actor(caller.actor_id, session.as_ref().and_then(|s| s.actor_resource_id.as_deref()), wire) {
                worker.stop().await;
                return reply(&mut w, &err(error.code, "호출자 id를 확인할 수 없음")).await;
            }
            let mut host = spike_v4_worker::RelationalWorkerHost::with_capabilities(
                &*backend,
                runtime.infrastructure.mongo.clone(),
                runtime.infrastructure.redis.clone(),
            );
            let output = tokio::time::timeout(
                std::time::Duration::from_millis(extension_deadline_ms),
                spike_v4_worker::invoke_with_host_as(
                    &mut host,
                    &mut worker,
                    &facts,
                    name,
                    &body["input"],
                    &caller,
                    wire,
                    session.as_ref().and_then(|s| s.actor_resource_id.as_deref()),
                ),
            )
            .await;
            if worker.stop_checked().await.is_err() {
                return reply(&mut w, &err("WIRE.WORKER_FAILED", "worker 종료 확인 실패")).await;
            }
            let mut result = match output {
                Ok(Ok(output)) => json!({ "ok": true, "output": output }),
                Ok(Err(e)) => {
                    let (result, cause) = read_extension_failure_diagnosed(e, "공식 읽기 확장 호출 거부", runtime.options.developer_diagnostics);
                    if let Some(cause) = cause {
                        w.trace.set_cause(&cause);
                    }
                    result
                }
                Err(_) => json!({ "ok": false, "code": "WIRE.DEADLINE_EXCEEDED", "msg": "공식 읽기 확장 기한 초과" }),
            };
            if result["ok"] == true {
                if let Some(fingerprint) = contract_fingerprint {
                    result["contractFingerprint"] = json!(&*fingerprint);
                }
            }
            if result["ok"] == true || result["code"] == "WIRE.EXTENSION_REJECTED" {
                if let Err((code, message)) =
                    recheck_execution_result_principal(&runtime, Some(&keys), session.as_ref(), token.as_deref().unwrap_or(""), deadline).await
                {
                    return reply(&mut w, &err(code, message)).await;
                }
            }
            return reply(&mut w, &result.to_string()).await;
        }

        let mut result = relational::handle(&*backend, &facts, &path, &body, session.as_ref().map(|s| s.actor_id), wire).await;
        if result["ok"] == true && session.is_some() && (path == "/status" || path == "/apply" && result["replayed"] == true) {
            if let Err((code, message)) =
                recheck_execution_result_principal(&runtime, Some(&keys), session.as_ref(), token.as_deref().unwrap_or(""), deadline).await
            {
                return reply(&mut w, &err(code, message)).await;
            }
        }
        if path == "/read" && result["ok"] == true {
            if let Err((code, message)) =
                recheck_read_principal(&runtime, Some(&keys), session.as_ref(), token.as_deref().unwrap_or(""), deadline).await
            {
                return reply(&mut w, &err(code, message)).await;
            }
            match (compatibility_client.as_deref(), contract_fingerprint) {
                (Some(client), _) => compatibility_echo(&mut result, &runtime, client, wire),
                (None, Some(fingerprint)) => result["contractFingerprint"] = json!(&*fingerprint),
                (None, None) => {}
            }
            if let Some(session) = session {
                let remaining = session.remaining_ms();
                if remaining == 0 {
                    return reply(&mut w, &err("WIRE.TOKEN_EXPIRED", "읽는 동안 세션 만료")).await;
                }
                result["maxAgeMs"] = json!(result["maxAgeMs"].as_u64().unwrap_or(0).min(remaining));
            }
        } else if let Some(client) = compatibility_client.as_deref().filter(|_| result["ok"] == true) {
            compatibility_echo(&mut result, &runtime, client, wire);
        }
        return reply(&mut w, &result.to_string()).await;
    }
    let Some(pool) = runtime.db_pool.as_ref() else {
        return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "DB pool 설정 없음")).await;
    };
    let mut db = match early_write_db.take() {
        Some(db) => db,
        None => match pool.acquire_until(deadline).await {
            Ok(db) => db,
            Err(_) => return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "DB 연결 또는 pool checkout 기한 초과")).await,
        },
    };
    if !early_write_fence_checked {
        if let Some(fence) = &runtime.deployment {
            if let Err(result) = check_deployment_fence(&db, &facts, fence, deadline).await {
                std::mem::drop(db);
                return reply(&mut w, &result.to_string()).await;
            }
        }
    }
    let now = match budget::timeout(server::DB_PREFLIGHT_TIMEOUT, db.query_one("SELECT clock_timestamp()::text", &[])).await {
        Ok(Ok(row)) => row.get::<_, String>(0),
        Ok(Err(_)) | Err(_) => {
            std::mem::drop(db);
            return reply(&mut w, &err("WIRE.DB_UNAVAILABLE", "실행 전 DB 조회 실패 또는 기한 초과")).await;
        }
    };
    let caller = Caller { actor_id: session.as_ref().map(|s| s.actor_id), now };
    // SEC-07: admission of a delegated (or delegation-required) read, extension or operation. Writes and jobs are gated inside their transaction.
    {
        use spike_v3_write::delegation;
        let target: Option<(&str, String, String)> = if path == "/read" {
            durable::read_delegation_resource(&body["query"]).map(|r| ("read", r.to_string(), delegation::READ_OPERATION.to_string()))
        } else if path == "/extension" || write_extension {
            let name = if write_extension { body["request"]["extension"].as_str() } else { body["extension"].as_str() };
            name.and_then(|n| n.split_once('.')).map(|(r, e)| ("extension", r.to_string(), e.to_string()))
        } else {
            None
        };
        let supported = target.is_some() || path == "/apply" || path == "/jobs/enqueue";
        if on_behalf_of.is_some() && !supported {
            std::mem::drop(db);
            return reply(&mut w, &err("WIRE.FORBIDDEN", "위임 권한 없음")).await;
        }
        if let Some((audience, resource, operation)) = target {
            if let Err(refused) = delegation::admission(&*db, caller.actor_id, on_behalf_of.as_deref(), audience, &resource, &operation).await {
                std::mem::drop(db);
                return reply(&mut w, &err(refused.code, &refused.msg)).await;
            }
        }
    }
    let delegated = on_behalf_of.clone();
    if let Some(mount) = file_mount {
        let Ok(id) = managed_file_id(mount, &path) else {
            return reply_object(&mut w, &err("WIRE.NOT_FOUND", "관리 파일 경로가 올바르지 않음").to_string()).await;
        };
        let result = match tokio::time::timeout_at(
            deadline,
            durable::handle(
                &mut db,
                &runtime,
                &facts,
                wire,
                "/files/mount-get",
                &json!({"id":id,"bucket":mount.bucket}),
                session.as_ref().and_then(|s| s.durable.as_ref()).unwrap(),
            ),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => return reply_object(&mut w, &err("WIRE.REQUEST_TIMEOUT", "관리 파일 조회 기한 초과").to_string()).await,
        };
        if result["ok"] != true {
            return reply_object(&mut w, &result.to_string()).await;
        }
        let Some(media_type) = result["file"]["mediaType"].as_str() else {
            return reply_object(&mut w, &err("WIRE.INTERNAL", "관리 파일 metadata 오류").to_string()).await;
        };
        use base64::Engine;
        let Some(encoded) = result["base64"].as_str() else {
            return reply_object(&mut w, &err("WIRE.INTERNAL", "관리 파일 payload 오류").to_string()).await;
        };
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
            return reply_object(&mut w, &err("WIRE.INTERNAL", "관리 파일 payload 오류").to_string()).await;
        };
        let _ = db.release().await;
        let _ =
            reply_managed_file(&mut trace::HeadTap::new(&mut w.writer, &mut w.trace), &method, id, media_type, &bytes, w.origin.as_deref(), deadline)
                .await;
        return;
    }
    let mut result = if let Some(result) = early_write_result {
        if result["ok"] == true {
            match recheck_execution_result_principal(&runtime, Some(&keys), session.as_ref(), token.as_deref().unwrap_or(""), early_deadline).await {
                Ok(()) => result,
                Err((code, message)) => json!({"ok":false,"code":code,"msg":message}),
            }
        } else {
            result
        }
    } else if managed {
        spike_v3_write::delegation::scope(
            delegated.clone(),
            durable::handle(&mut db, &runtime, &facts, wire, &path, &body, session.as_ref().unwrap().durable.as_ref().unwrap()),
        )
        .await
    } else if path == "/capabilities" {
        capability_catalog(&facts, &runtime, wire, spike_v5_sdk::public_catalog::projection_request(&body) == Ok(true))
    } else if path == "/operation" {
        let operation_deadline =
            std::time::Duration::from_millis(facts["operations"][body["operation"].as_str().unwrap()]["deadlineMs"].as_u64().unwrap());
        let execution = async {
            let native = facts["operations"][body["operation"].as_str().unwrap()]["nativePlan"]["kind"] == "keyed";
            let output = if native {
                operation::invoke_native_keyed(&mut db, &facts, &body, &caller, wire).await
            } else {
                operation::invoke_with_launch(
                    &mut db,
                    &facts,
                    &body,
                    &caller,
                    wire,
                    runtime.extensions.as_ref().unwrap(),
                    &runtime.infrastructure.worker_launch,
                )
                .await
            };
            if output["ok"] != true && !matches!(output["code"].as_str(), Some("WIRE.EXTENSION_REJECTED" | "WIRE.RULE_REFUSED")) {
                return output;
            }
            match recheck_execution_result_principal(&runtime, Some(&keys), session.as_ref(), token.as_deref().unwrap_or(""), deadline).await {
                Ok(()) => output,
                Err((code, message)) => json!({"ok":false,"code":code,"msg":message}),
            }
        };
        match budget::timeout_declared(operation_deadline, execution).await {
            Ok(output) => output,
            Err(_) => json!({"ok":false,"code":"WIRE.DEADLINE_EXCEEDED"}),
        }
    } else if write_extension {
        let mut result = spike_v3_write::delegation::scope(
            delegated.clone(),
            write_extension::apply_with_launch_authorized(
                &mut db,
                &facts,
                &body,
                &caller,
                wire,
                runtime.extensions.as_ref().unwrap(),
                &runtime.infrastructure.worker_launch,
                session.as_ref().and_then(|s| s.actor_resource_id.as_deref()),
                || async {
                    recheck_execution_principal(&runtime, Some(&keys), session.as_ref(), token.as_deref().unwrap_or(""), deadline)
                        .await
                        .map_err(|(code, _)| code)
                },
            ),
        )
        .await;
        if let Some(cause) = shape_extension_failure(&mut result, runtime.options.developer_diagnostics) {
            w.trace.set_cause(&cause);
        }
        result
    } else if path == "/extension" {
        let config = runtime.extensions.as_ref().unwrap();
        let mut worker = match spike_v4_worker::Worker::try_start_configured(
            config.lang,
            config.dir.to_str().unwrap(),
            runtime.infrastructure.worker_launch.clone(),
        )
        .await
        {
            Ok(worker) => worker,
            Err(_) => {
                std::mem::drop(db);
                return reply(&mut w, &err("WIRE.WORKER_FAILED", "공식 worker 실행 실패")).await;
            }
        };
        if let Err(error) = worker.set_actor(caller.actor_id, session.as_ref().and_then(|s| s.actor_resource_id.as_deref()), wire) {
            std::mem::drop(db);
            worker.stop().await;
            return reply(&mut w, &err(error.code, "호출자 id를 확인할 수 없음")).await;
        }
        let name = body["extension"].as_str().unwrap();
        let (resource, extension) = name.split_once('.').unwrap();
        let deadline = facts["resources"][resource]["extensions"][extension]["deadlineMs"].as_u64().unwrap_or(1000);
        // The outer deadline also covers a worker that stops reading its stdin.
        let output = budget::timeout_declared(
            std::time::Duration::from_millis(deadline),
            spike_v4_worker::invoke_with_wire(&mut db, &mut worker, &facts, name, &body["input"], &caller, wire),
        )
        .await;
        if worker.stop_checked().await.is_err() {
            std::mem::drop(db);
            return reply(&mut w, &err("WIRE.WORKER_FAILED", "worker 종료 확인 실패")).await;
        }
        match output {
            Ok(Ok(output)) => json!({"ok":true,"output":output}),
            Ok(Err(e)) => {
                let (result, cause) = read_extension_failure_diagnosed(e, "공식 읽기 확장 호출 거부", runtime.options.developer_diagnostics);
                if let Some(cause) = cause {
                    w.trace.set_cause(&cause);
                }
                result
            }
            Err(_) => json!({"ok":false,"code":"WIRE.DEADLINE_EXCEEDED","msg":"공식 읽기 확장 기한 초과"}),
        }
    } else {
        spike_v3_write::delegation::scope(delegated.clone(), handle(&mut db, &facts, &path, &body, &caller, wire)).await
    };
    // Read extensions expose worker output and intentional business rejection
    // to the authenticated subject. Unlike a committed write, neither should
    // be delivered after revocation or identity remapping.
    if path == "/extension" && !write_extension && (result["ok"] == true || result["code"] == "WIRE.EXTENSION_REJECTED") {
        if let Err((code, message)) =
            recheck_execution_result_principal(&runtime, Some(&keys), session.as_ref(), token.as_deref().unwrap_or(""), deadline).await
        {
            std::mem::drop(db);
            return reply(&mut w, &err(code, message)).await;
        }
    }
    // Receipt reads and direct replays are not new commits. A revoked
    // authenticated caller must not receive an old receipt after revalidation.
    // WRITE extension replays were already fenced on their own path.
    if result["ok"] == true && session.is_some() && (path == "/status" || path == "/apply" && !write_extension && result["replayed"] == true) {
        if let Err((code, message)) =
            recheck_execution_result_principal(&runtime, Some(&keys), session.as_ref(), token.as_deref().unwrap_or(""), deadline).await
        {
            std::mem::drop(db);
            return reply(&mut w, &err(code, message)).await;
        }
    }
    // Successful direct reads carry content and cache metadata, not a
    // committed effect. Recheck their durable principal before either leaves
    // the server, using a bounded independent lookup while the fence is held.
    if path == "/read" && result["ok"] == true {
        if let Err((code, message)) = recheck_read_principal(&runtime, Some(&keys), session.as_ref(), token.as_deref().unwrap_or(""), deadline).await
        {
            std::mem::drop(db);
            return reply(&mut w, &err(code, message)).await;
        }
    }
    let write_status = path == "/status" && body["request"].get("extension").is_some();
    if (["/read", "/extension", "/operation", "/capabilities"].contains(&path.as_str())
        || write_extension
        || write_status
        || managed
        || compatibility_client.is_some())
        && result["ok"] == true
    {
        if let Some(client) = compatibility_client.as_deref() {
            // The caller pinned the peer contract: echo that pin and name the contract that actually answered.
            compatibility_echo(&mut result, &runtime, client, wire);
        } else if let Some(fingerprint) = contract_fingerprint {
            result["contractFingerprint"] = json!(&*fingerprint);
            add_canonical_fingerprint(&mut result, &path, &facts, wire, &fingerprint);
        }
        // 커밋된 결과를 인증 거부로 바꾸면 클라이언트가 실제 쓰기 효과를 놓친다.
        if let Some(session) = session.as_ref().filter(|_| ["/read", "/extension", "/operation", "/capabilities"].contains(&path.as_str())) {
            let remaining = session.remaining_ms();
            if remaining == 0 {
                std::mem::drop(db);
                return reply(&mut w, &err("WIRE.TOKEN_EXPIRED", "읽는 동안 세션 만료")).await;
            }
            if path == "/read" {
                result["maxAgeMs"] = json!(result["maxAgeMs"].as_u64().unwrap_or(0).min(remaining));
            }
        }
    }
    if path == "/extension"
        && !write_extension
        && result["code"] == "WIRE.EXTENSION_REJECTED"
        && session.as_ref().is_some_and(|session| session.remaining_ms() == 0)
    {
        std::mem::drop(db);
        return reply(&mut w, &err("WIRE.TOKEN_EXPIRED", "읽는 동안 세션 만료")).await;
    }
    let out = result.to_string();
    if result["ok"] != true {
        std::mem::drop(db);
        return reply(&mut w, &out).await;
    }
    // A committed write wakes the data subscriptions; a replay of a stored result changed nothing.
    if (path == "/apply" || write_extension) && result["replayed"] != true {
        runtime.infrastructure.data_changes.notify();
    }
    if drop {
        // 응답 유실 흉내: 처리(커밋 포함)는 끝났지만 클라이언트는 응답을 받지 못한다.
        return;
    }
    // Return the connection, and with it the deployment fence's shared lock, before writing: a client that reads slowly
    // must not keep a pool slot or block a migration for as long as the write timeout.
    let _ = db.release().await;
    reply(&mut w, &out).await;
}

#[cfg(feature = "test-db")]
/// 서버를 띄우고 (포트, 토큰 발급기)를 돌려준다. 발급기는 시험에서 로그인 제공자 역할을 한다.
pub async fn start(facts: Value) -> (u16, auth::Keyring) {
    start_with_id_wire(facts, IdWire::Legacy).await
}

#[cfg(feature = "test-db")]
pub async fn start_with_apply_contract(facts: Value, wire: IdWire) -> (u16, auth::Keyring) {
    let fingerprint = facts["resources"].is_object().then(|| spike_v5_sdk::contract_fingerprint_with_apply(&facts, wire).into());
    start_with_fingerprint(facts, wire, fingerprint).await
}

#[cfg(feature = "test-db")]
/// V13 비교 후보. wire는 서버 설정이며 호출자의 JSON 옵션으로 받지 않는다.
pub async fn start_with_id_wire(facts: Value, wire: IdWire) -> (u16, auth::Keyring) {
    let fingerprint = facts["resources"].is_object().then(|| spike_v5_sdk::contract_fingerprint_with_wire(&facts, wire).into());
    start_with_fingerprint(facts, wire, fingerprint).await
}

#[cfg(feature = "test-db")]
async fn start_with_fingerprint(facts: Value, wire: IdWire, contract_fingerprint: Option<Arc<str>>) -> (u16, auth::Keyring) {
    let server = server::listen_with_fingerprint(
        facts,
        wire,
        "127.0.0.1:0".parse().unwrap(),
        server::Runtime {
            infrastructure: crate::infrastructure::Infrastructure::default(),
            db_pool: None,
            admission: None,
            realtime_slots: tokio::sync::Semaphore::new(32),
            realtime_preauth: tokio::sync::Semaphore::new(32),
            object_slots: tokio::sync::Semaphore::new(4),
            db_url: spike_v2_read::test_database_url(),
            broker: None,
            enable_file_uploads: false,
            fault_injection: true,
            extensions: None,
            write_extensions: false,
            extension_slots: tokio::sync::Semaphore::new(4),
            principal_slots: crate::slots::PrincipalSlotSet::unlimited(),
            options: server::ServerOptions::default(),
            authenticator: None,
            deployment: None,
            otlp: None,
        },
        contract_fingerprint,
    )
    .await
    .unwrap();
    let port = server.address.port();
    let keys = server.keys.clone();
    server.detach();
    (port, keys)
}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn header_fields_trim_only_http_optional_whitespace() {
        assert_eq!(header_field("Webhook-ID:\t msg \t\r\n"), Some(("Webhook-ID", "msg")));
        assert_eq!(header_field("Webhook-ID: \u{00a0}msg\u{2003} \r\n"), Some(("Webhook-ID", "\u{00a0}msg\u{2003}")));
        assert_eq!(header_field("Content-Length\u{00a0}: 1\r\n"), Some(("Content-Length\u{00a0}", "1")));
        assert!(header_field("Content-Length: \u{00a0}1\r\n").unwrap().1.parse::<usize>().is_err());
        assert_eq!(header_field("Authorization: Bearer token\r\n"), Some(("Authorization", "Bearer token")));
        assert_eq!(header_field("Authorization: Bearer token\n"), None);
    }

    #[test]
    fn json_responses_default_to_private_no_store_without_duplicate_headers() {
        assert_eq!(json_cache_header("vary: Origin\r\n"), "cache-control: private, no-store\r\n");
        assert_eq!(json_cache_header("Cache-Control: no-store\r\n"), "");
        assert_eq!(json_cache_header("retry-after: 5\r\n"), "cache-control: private, no-store\r\n");
    }

    // Exercise the actual production/developer shaping and reply serializer in
    // isolation from the worker launcher. The native worker HTTP lane remains
    // separately responsible for proving outcome generation and route admission.
    #[tokio::test]
    async fn read_extension_failure_wire_preserves_intent_and_redacts_other_details() {
        let generic = "read extension failed";
        let valid = spike_v4_worker::write::tagged("NOT_READY", "try another entry");
        let malformed = spike_v4_worker::write::tagged("bad.code", "synthetic private detail");
        let exception = spike_v4_worker::write::tagged("extension.exception", "synthetic private detail | generic");
        let cases = [
            ("WIRE.EXTENSION_REJECTED", valid, "WIRE.EXTENSION_REJECTED", "never", true, false),
            ("WIRE.EXTENSION_REJECTED", malformed, "WIRE.EXTENSION_ERROR", "never", false, false),
            ("WIRE.EXTENSION_REJECTED", "synthetic private detail".into(), "WIRE.EXTENSION_ERROR", "never", false, false),
            ("WIRE.EXTENSION_REJECTED", spike_v4_worker::write::tagged("NOT_READY", "x".repeat(201)), "WIRE.EXTENSION_ERROR", "never", false, false),
            ("WIRE.EXTENSION_ERROR", exception, "WIRE.EXTENSION_ERROR", "never", false, true),
            ("WIRE.WORKER_FAILED", "synthetic private detail".into(), "WIRE.WORKER_FAILED", "later", false, false),
            ("WIRE.DB_UNAVAILABLE", "synthetic private detail".into(), "WIRE.DB_UNAVAILABLE", "later", false, false),
        ];
        for developer in [false, true] {
            for (initial_code, text, expected_code, retry, business, diagnosed) in &cases {
                let (body, cause) = read_extension_failure_diagnosed(Reject { code: initial_code, msg: text.clone() }, generic, developer);
                assert_eq!(cause.as_deref(), diagnosed.then_some("extension.exception"));
                let (mut client, server) = tokio::io::duplex(4096);
                let mut response = Response {
                    writer: server,
                    origin: None,
                    private_object: false,
                    head_only: false,
                    credentials: false,
                    clear_session: None,
                    deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(1),
                    trace: trace::Trace::default(),
                };
                let request_id = response.trace.id().to_string();
                reply(&mut response, &body.to_string()).await;
                drop(response);
                let mut bytes = Vec::new();
                client.read_to_end(&mut bytes).await.unwrap();
                let response = String::from_utf8(bytes).unwrap();
                let (headers, payload) = response.split_once("\r\n\r\n").unwrap();
                assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
                assert!(headers.contains("cache-control: private, no-store\r\n"));
                assert!(headers.contains(&format!("x-request-id: {request_id}\r\n")));
                let mut expected = json!({"ok":false,"code":expected_code,"msg":generic,"retry":retry,"requestId":request_id});
                if *business {
                    expected["appCode"] = json!("NOT_READY");
                    expected["msg"] = json!("try another entry");
                } else if developer && *diagnosed {
                    expected["cause"] = json!("extension.exception");
                    expected["detail"] = json!("synthetic private detail");
                }
                assert_eq!(serde_json::from_str::<Value>(payload).unwrap(), expected);
                if !developer {
                    assert!(!payload.contains("synthetic private detail"));
                }
            }
        }
    }

    #[test]
    fn durable_operation_capabilities_require_worker_authenticator_and_deployment() {
        let sync = json!({"lifetime":"sync"});
        let native = json!({"lifetime":"sync","dependencies":{"nativePlan":{"kind":"keyed"}}});
        let durable = json!({"lifetime":"durable"});
        assert!(capability_available(&sync, true, false, false, true));
        assert!(capability_available(&native, false, false, false, true));
        assert!(!capability_available(&native, true, true, true, false), "native keyed has no non-PG sync route");
        assert!(!capability_available(&sync, false, true, true, true));
        assert!(!capability_available(&durable, false, true, true, true));
        assert!(!capability_available(&durable, true, false, true, true));
        assert!(!capability_available(&durable, true, true, false, true));
        assert!(capability_available(&durable, true, true, true, true));
        // A non-PG backend has its own jobs provider but no sync operation route.
        assert!(!capability_available(&sync, true, true, true, false));
        assert!(capability_available(&durable, true, true, true, false));
        assert!(!capability_available(&durable, true, true, false, false));
        assert!(!capability_available(&json!({}), true, true, true, true));
    }

    #[tokio::test]
    async fn object_transfer_timeout_ends_a_stalled_transfer() {
        let result = run_object_transfer(std::time::Duration::from_millis(10), std::future::pending::<bool>()).await;
        assert!(result.is_err(), "a stalled transfer must reach its configured lifetime");
    }

    #[tokio::test]
    async fn regular_reply_keeps_send_window_after_ingress_deadline() {
        let (mut client, server) = tokio::io::duplex(1024);
        let deadline = tokio::time::Instant::now() - std::time::Duration::from_millis(1);
        let mut response = Response {
            writer: server,
            origin: None,
            private_object: false,
            head_only: false,
            credentials: false,
            clear_session: None,
            deadline,
            trace: trace::Trace::default(),
        };

        reply_with_headers(&mut response, "{\"ok\":true}", "").await;

        let mut received = vec![0; 128];
        let count = tokio::time::timeout(std::time::Duration::from_millis(10), client.read(&mut received))
            .await
            .expect("regular reply should use its send window")
            .expect("duplex read should succeed");
        assert!(count > 0);
    }

    /// The head a reply to a request of the given kind gets, as text.
    async fn head_of(origin: Option<&str>, credentials: bool, clear: Option<&str>, body: &str) -> String {
        let (mut client, server) = tokio::io::duplex(4096);
        let mut response = Response {
            writer: server,
            origin: origin.map(str::to_owned),
            private_object: false,
            head_only: false,
            credentials,
            clear_session: clear.map(str::to_owned),
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(1),
            trace: trace::Trace::default(),
        };
        reply(&mut response, body).await;
        drop(response);
        let mut bytes = Vec::new();
        client.read_to_end(&mut bytes).await.unwrap();
        String::from_utf8(bytes).unwrap().split("\r\n\r\n").next().unwrap().to_ascii_lowercase()
    }

    #[tokio::test]
    async fn the_credentials_grant_and_the_session_clearing_appear_only_when_asked_and_once() {
        let clear = "aip_session=; max-age=0; path=/; httponly; secure; samesite=lax";
        let refused = "{\"ok\":false,\"code\":\"WIRE.UNAUTHENTICATED\"}";
        let head = head_of(Some("https://app.example"), true, Some(clear), refused).await;
        assert_eq!(head.matches("access-control-allow-credentials: true").count(), 1, "{head}");
        assert_eq!(head.matches("set-cookie: ").count(), 1, "{head}");
        assert!(head.contains(&format!("set-cookie: {clear}")), "{head}");
        // Only a refusal of the credential clears it: a success and an unrelated refusal leave the cookie alone.
        for body in ["{\"ok\":true}", "{\"ok\":false,\"code\":\"WIRE.BAD_REQUEST\"}"] {
            assert!(!head_of(Some("https://app.example"), true, Some(clear), body).await.contains("set-cookie"), "{body}");
        }
        // Anything else is what it was before: no grant without the flag, no cookie without a clearing value.
        let plain = head_of(Some("https://app.example"), false, None, refused).await;
        assert!(!plain.contains("access-control-allow-credentials") && !plain.contains("set-cookie"), "{plain}");
    }

    #[tokio::test]
    async fn private_reply_respects_expired_ingress_deadline() {
        let (mut client, server) = tokio::io::duplex(1024);
        let deadline = tokio::time::Instant::now() - std::time::Duration::from_millis(1);
        let mut response = Response {
            writer: server,
            origin: None,
            private_object: true,
            head_only: false,
            credentials: false,
            clear_session: None,
            deadline,
            trace: trace::Trace::default(),
        };

        reply_with_headers(&mut response, "{\"ok\":true}", "").await;

        let mut received = vec![0; 128];
        assert!(tokio::time::timeout(std::time::Duration::from_millis(1), client.read(&mut received)).await.is_err());
    }
}

#[cfg(test)]
mod relational_write_principal_tests {
    use super::*;

    #[test]
    fn revalidation_binds_resource_and_subject_not_just_actor_number() {
        let expiry = i64::MAX;
        let grant =
            |subject: &str| auth::DurablePrincipal { issuer: "issuer".into(), subject: subject.into(), actor_id: 7, issued_at: 10, min_iat: 0 };
        let mut original = auth::Session::new_durable(grant("one"), expiry).unwrap();
        original.actor_resource_id = Some("resource-one".into());
        let mut same = auth::Session::new_durable(grant("one"), expiry).unwrap();
        same.actor_resource_id = original.actor_resource_id.clone();
        assert!(same_write_principal(&original, &same));
        same.actor_resource_id = Some("resource-two".into());
        assert!(!same_write_principal(&original, &same));
        same.actor_resource_id = original.actor_resource_id.clone();
        same.durable = Some(grant("two"));
        assert!(!same_write_principal(&original, &same));
        same.durable = Some(auth::DurablePrincipal { issued_at: 11, ..grant("one") });
        assert!(!same_write_principal(&original, &same));
        // The token's iat remains valid at the new floor, but the captured
        // grant is no longer the one that admitted this request.
        same.durable = Some(auth::DurablePrincipal { min_iat: 1, ..grant("one") });
        assert!(same.durable.as_ref().unwrap().valid_shape());
        assert!(!same_write_principal(&original, &same));
        assert!(!same_write_principal(&same, &original));
        same.durable = Some(auth::DurablePrincipal { issuer: "another".into(), ..grant("one") });
        assert!(!same_write_principal(&original, &same));
        same.durable = None;
        assert!(!same_write_principal(&original, &same));
    }
}
