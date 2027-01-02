//! V4-1 공식 읽기 확장. 서버가 actor·허용 집계·입력 바인딩·기한을 ctx 토큰에 묶고, worker는 토큰으로만 데이터를 요청한다.
mod bootstrap;
mod cgroup;
mod framing;
mod isolation;
mod reap;
pub use cgroup::WorkerResourceLimits;
pub use isolation::{Isolation, WorkerLaunchConfig};

pub mod capability;
pub mod external;
pub mod host;
pub mod outbox;
mod stream;
pub mod write;
pub use stream::{invoke_stream, validate_stream, StreamHost, StreamOutcome, StreamSink};

pub use capability::{
    CapabilityPrincipal, EffectOutcome, MemoryMongoCapability, MemoryRedisCapability, MongoCapability, MongoDriverCapability, RedisCapability,
    RedisDriverCapability,
};
pub use host::{PgWorkerHost, RelationalWorkerHost, WorkerHost};

#[cfg(all(test, unix))]
mod cleanup_tests;
#[cfg(test)]
mod grant_tests;
#[cfg(test)]
mod value_tests;
#[cfg(test)]
mod stable_key_tests {
    use super::{rej, requires_stable_key, retry_after_ms, retry_status_message, retry_status_wait_ms, Reject, RETRY_AFTER_KEY, RETRY_LATER_MESSAGE};
    use serde_json::json;

    #[test]
    fn managed_effect_capabilities_require_stable_keys() {
        for op in ["http", "integrations", "operations", "jobs", "events", "messages"] {
            assert!(requires_stable_key(op, &json!({})), "{op} requires a stable key");
        }
        assert!(requires_stable_key("create", &json!({"values": {}})), "a created row is journaled under a key");
        assert!(requires_stable_key("files", &json!({"action":"put"})));
        assert!(!requires_stable_key("files", &json!({"action":"get"})));
        assert!(!requires_stable_key("data", &json!({})));
    }

    #[test]
    fn only_data_changing_redis_and_mongo_commands_need_a_key_and_a_journal_row() {
        for command in ["set_ex", "set_nx_ex", "del", "getdel", "replace_hash_ex", "incr_expire", "expire", "push_trim_expire"] {
            assert!(requires_stable_key("redis", &json!({"command": command})), "redis {command}");
        }
        for command in ["insert_one", "update_one", "find_one_and_update", "delete_one"] {
            assert!(requires_stable_key("mongo", &json!({"command": command})), "mongo {command}");
        }
        for (op, command) in [("redis", "get"), ("redis", "hgetall"), ("redis", "lrange"), ("mongo", "find"), ("mongo", "count_documents")] {
            assert!(!requires_stable_key(op, &json!({"command": command})), "{op} {command} is a read");
        }
        assert!(!requires_stable_key("redis", &json!({})), "no command is no write");
    }

    #[test]
    fn a_write_is_repeatable_only_when_a_second_run_leaves_the_same_data() {
        let repeatable = |op: &str, input: serde_json::Value| super::external_write_is_repeatable(op, &input);
        for command in ["set_ex", "replace_hash_ex", "del", "expire"] {
            assert!(repeatable("redis", json!({"command": command})), "redis {command}");
        }
        for command in ["set_nx_ex", "getdel", "incr_expire", "push_trim_expire"] {
            assert!(!repeatable("redis", json!({"command": command})), "redis {command}");
        }
        assert!(repeatable("mongo", json!({"command": "delete_one", "filter":{"_id":"one"}})));
        assert!(repeatable("mongo", json!({"command":"delete_one","filter":{"_id":{"$oid":"0123456789abcdef01234567"}}})));
        assert!(repeatable("mongo", json!({"command":"update_one","filter":{"_id":1},"update":{"$set":{"a":1}}})));
        for filter in [json!({}), json!({"video_id":"1"}), json!({"_id":{"$in":["one","two"]}}), json!({"_id":null}), json!({"_id":"one","a":1})] {
            assert!(!repeatable("mongo", json!({"command":"delete_one","filter":filter})));
            assert!(!repeatable("mongo", json!({"command":"update_one","filter":filter,"update":{"$set":{"a":1}}})));
        }
        assert!(!repeatable("mongo", json!({"command":"update_one","filter":{"_id":"one"},"update":{"$set":{"a":1}},"upsert":true})));
        assert!(!repeatable("mongo", json!({"command":"update_one","filter":{"_id":"one"},"update":{"$set":{"_id":"two"}}})));
        assert!(!repeatable("mongo", json!({"command":"update_one","filter":{"_id":"one"},"update":{"$set":{"a":1},"$setOnInsert":{"b":2}}})));
        assert!(!repeatable("mongo", json!({"command": "update_one", "update": {"$inc": {"a": 1}}})));
        assert!(!repeatable("mongo", json!({"command": "update_one", "update": {"$set": {"a": 1}, "$push": {"b": 2}}})));
        assert!(!repeatable("mongo", json!({"command": "insert_one", "document": {}})));
        assert!(!repeatable("http", json!({"command": "set_ex"})));
    }

    #[test]
    fn a_job_reaches_only_the_redis_keys_and_mongo_collections_it_declared() {
        let declared = ["read.Video", "redis.facereview:reco:*", "redis.facereview:admin:wau", "mongo.video_distribution"];
        let granted = |op: &str, name: &str| super::job_capability_granted(declared, op, name);
        assert!(granted("redis", "facereview:reco:pool"), "a prefix grant covers keys under it");
        assert!(granted("redis", "facereview:admin:wau"), "an exact grant covers its key");
        assert!(!granted("redis", "facereview:admin:other"), "an exact grant is not a prefix");
        assert!(!granted("redis", "facereview:reco"), "the prefix ends in a colon");
        assert!(!granted("redis", "other:facereview:reco:pool"));
        assert!(granted("mongo", "video_distribution"));
        assert!(!granted("mongo", "youtube_watching_data"));
        assert!(granted("read", "Video"));
        assert!(granted("aggregate", "Video.total"), "an aggregate rides on the read grant");
        assert!(!granted("read", "Comment"));
    }

    #[test]
    fn the_wait_an_extension_asked_for_is_read_back_only_from_its_own_retry_request() {
        let ask = |code: &'static str, msg: &str| Reject { code, msg: msg.to_owned() };
        let asked: Result<(), Reject> = rej("WIRE.RETRY_LATER", format!("{RETRY_LATER_MESSAGE}; {RETRY_AFTER_KEY}2500"));
        assert_eq!(retry_after_ms(&asked.unwrap_err()), Some(2500));
        let plain: Result<(), Reject> = rej("WIRE.RETRY_LATER", RETRY_LATER_MESSAGE);
        assert_eq!(retry_after_ms(&plain.unwrap_err()), None);
        // A message that merely mentions the key, from any other rejection, is not a request.
        assert_eq!(retry_after_ms(&ask("WIRE.EXTENSION_ERROR", "afterMs=9")), None);
        assert_eq!(retry_after_ms(&ask("WIRE.RETRY_LATER", "afterMs=-1")), None);
    }

    #[test]
    fn the_provider_wait_of_a_retryable_answer_is_a_hint_read_back_only_from_its_own_code() {
        let ask = |code: &'static str, msg: String| Reject { code, msg };
        let code = "WIRE.INTEGRATION_RETRY_STATUS";
        assert_eq!(retry_status_wait_ms(&ask(code, retry_status_message(Some(7_000)))), Some(7_000));
        assert_eq!(retry_status_wait_ms(&ask(code, retry_status_message(None))), None);
        // It is neither a `retryLater` request nor readable from another code, so the two waits cannot be confused.
        assert_eq!(retry_after_ms(&ask(code, retry_status_message(Some(7_000)))), None);
        assert_eq!(retry_status_wait_ms(&ask("WIRE.RETRY_LATER", retry_status_message(Some(7_000)))), None);
        assert_eq!(retry_status_wait_ms(&ask(code, "afterMs=-1".into())), None);
    }

    #[test]
    fn only_a_provider_answer_of_an_http_call_or_a_nested_step_passes_as_a_job_retry() {
        use super::write::{retry_status_passed_on, Poison};
        let refused = |op: &str, code: &'static str, msg: &str| {
            let mut poison = None;
            Poison::note(&mut poison, &json!({"op":op}), &Reject { code, msg: msg.to_owned() });
            poison
        };
        let code = "WIRE.INTEGRATION_RETRY_STATUS";
        let hint = retry_status_message(Some(4_000));
        let ended = json!({"code":code});
        // The uncaught error of the extension's own `ctx.http.call` keeps its code and the provider's wait.
        let poison = refused("http", code, &hint);
        let passed = retry_status_passed_on(poison.as_ref(), &ended).unwrap();
        assert_eq!((passed.code, retry_status_wait_ms(&passed)), (code, Some(4_000)));
        // The same code out of a nested `ctx.jobs` step is the child's provider answer (its journal reopens); any other ctx call is not.
        assert!(retry_status_passed_on(refused("jobs", code, &hint).as_ref(), &ended).is_some());
        assert!(retry_status_passed_on(refused("apply", code, &hint).as_ref(), &ended).is_none());
        // Nothing refused, a different refusal after it, or an extension that ended with another error: the ordinary outcome.
        assert!(retry_status_passed_on(None, &ended).is_none());
        let mut later = refused("http", code, &hint);
        Poison::note(&mut later, &json!({"op":"http"}), &Reject { code: "WIRE.DELIVERY_FAILED", msg: String::new() });
        assert!(retry_status_passed_on(later.as_ref(), &ended).is_none());
        assert!(retry_status_passed_on(poison.as_ref(), &json!({"code":"WIRE.EXTENSION_ERROR"})).is_none());
    }
}

use framing::BoundedLines;
use serde_json::{json, Map, Value};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::plan::{Caller, Reject};
use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio_postgres::Client;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lang {
    Node,
    Python,
}

#[derive(Clone, Copy, Debug)]
pub struct WorkerLimits {
    pub stdout_frame_bytes: usize,
    pub stderr_frame_bytes: usize,
}

impl Default for WorkerLimits {
    fn default() -> Self {
        Self { stdout_frame_bytes: 1024 * 1024, stderr_frame_bytes: 16 * 1024 }
    }
}

/// 읽기·operation 확장 하나가 한 호출 안에서 보낼 수 있는 ctx DB 호출 수.
const MAX_READ_CTX_CALLS: usize = 64;
const MAX_RETIRED_TOKENS: usize = 64;

pub fn worker_abi_digest() -> String {
    bootstrap::abi_digest()
}

pub struct Worker {
    child: Child,
    cgroup: Option<cgroup::CgroupGuard>,
    /// worker stderr 마지막 줄들. 기동·실행 실패 원인을 서버 쪽에 남긴다(R4-01).
    stderr_tail: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stdin: ChildStdin,
    lines: BoundedLines<BufReader<ChildStdout>>,
    stderr_task: tokio::task::JoinHandle<()>,
    next_invoke: u64,
    tokens: HashMap<String, Grant>,
    retired_tokens: VecDeque<String>,
    /// From `WorkerLaunchConfig::max_write_ctx_calls`: how many ctx calls a write extension call may make.
    max_write_ctx_calls: usize,
    /// The read-only `ctx.actor` of this worker's one call (`{"id": ..}`), set by the transport from the verified session. `None`: no actor.
    actor: Option<Value>,
}

/// ctx 토큰 하나가 허락하는 것. worker가 보낸 값이 아니라 서버가 정한다.
struct Grant {
    actor_id: Option<i64>,
    /// 세션 인증 출처가 검증한 actor 공개 id. Mongo capability 호출에서만 principal로 해석한다.
    actor_public_id: Option<String>,
    now: String,
    /// 확장 계약의 access 목록과 각 집계 입력에 묶인 확장 입력 값.
    access: HashMap<String, Map<String, Value>>,
    capability_grants: std::collections::HashSet<String>,
    /// `access read.<Resource>` of a read extension. None: the extension declared no read and may read any resource with `expose read`.
    reads: Option<std::collections::HashSet<String>>,
    id_wire: IdWire,
    expires: Instant,
    active: bool,
}

/// The extension ABI major the official workers implement. A module states the one it needs with `aipAbi` / `AIP_ABI`; one that needs a
/// newer major is refused with `WIRE.EXTENSION_ABI_UNSUPPORTED` before its code runs. Both worker sources are part of `worker_abi_digest`.
pub const EXTENSION_ABI: u32 = 1;

const RETRY_LATER_MESSAGE: &str = "확장이 job 재시도를 요청함";
const RETRY_AFTER_KEY: &str = "afterMs=";
const RETRY_STATUS_MESSAGE: &str = "공급자가 재시도 가능한 상태로 응답함";

/// The wait an extension asked for with `ctx.retryLater(reason, {afterMs})`, in milliseconds, when this rejection is its request.
pub fn retry_after_ms(reject: &Reject) -> Option<i64> {
    if reject.code != "WIRE.RETRY_LATER" {
        return None;
    }
    reject.msg.split_once(RETRY_AFTER_KEY).and_then(|(_, value)| value.parse::<u64>().ok()).and_then(|value| i64::try_from(value).ok())
}

/// The message of a job attempt that ended with the provider's retryable answer (`WIRE.INTEGRATION_RETRY_STATUS`): the honoured
/// `Retry-After` in milliseconds when the integration has one.
pub fn retry_status_message(wait_ms: Option<u64>) -> String {
    match wait_ms {
        Some(wait_ms) => format!("{RETRY_STATUS_MESSAGE}; {RETRY_AFTER_KEY}{wait_ms}"),
        None => RETRY_STATUS_MESSAGE.to_owned(),
    }
}

/// The provider's wait of an attempt that ended with `WIRE.INTEGRATION_RETRY_STATUS`. Unlike `retry_after_ms` it is a hint that can
/// only raise the configured backoff, so the caller composes it with the job policy.
pub fn retry_status_wait_ms(reject: &Reject) -> Option<i64> {
    if reject.code != write::RETRY_STATUS_CODE {
        return None;
    }
    reject.msg.split_once(RETRY_AFTER_KEY).and_then(|(_, value)| value.parse::<u64>().ok()).and_then(|value| i64::try_from(value).ok())
}

/// The business reason of a job that ended with `ctx.reject(code, message)`: the extension's own code and text, which passed the same limits
/// as a synchronous rejection. `None` for every other failure and for a rejection outside the limits, so no worker text, stack or path can
/// reach a job status through here.
pub fn job_rejection(reject: &Reject) -> Option<(String, String)> {
    if reject.code != "WIRE.EXTENSION_REJECTED" {
        return None;
    }
    let (code, text) = write::untag(&reject.msg)?;
    (write::valid_app_code(code) && write::valid_reject_message(text)).then(|| (code.to_owned(), text.to_owned()))
}

pub(crate) fn rej<T>(code: &'static str, msg: impl Into<String>) -> Result<T, Reject> {
    Err(Reject { code, msg: msg.into() })
}

fn requires_stable_key(op: &str, input: &Value) -> bool {
    ["http", "integrations", "operations", "jobs", "events", "messages", "apply", "create"].contains(&op)
        || op == "files" && input["action"] == "put"
        || is_external_write(op, input)
}

/// `true` for a Redis or Mongo command that changes data. A durable job journals each one under a stable key; reads are not journaled.
pub fn is_external_write(op: &str, input: &Value) -> bool {
    let command = input["command"].as_str().unwrap_or("");
    match op {
        "redis" => ["set_ex", "set_nx_ex", "del", "getdel", "replace_hash_ex", "incr_expire", "expire", "push_trim_expire"].contains(&command),
        "mongo" => ["insert_one", "update_one", "find_one_and_update", "delete_one"].contains(&command),
        _ => false,
    }
}

/// `true` for a call that only reads: the plain read commands, and any command on a derived collection (which serves reads only and
/// refuses every other command itself). A command this does not recognize is handled as a write, so it is journaled before it runs.
pub fn is_external_read(op: &str, resource: &str, input: &Value) -> bool {
    let command = input["command"].as_str().unwrap_or("");
    match op {
        "redis" => ["get", "hgetall", "exists", "mget", "lrange"].contains(&command),
        "mongo" => capability::is_virtual_collection(resource) || ["find", "find_one", "count_documents"].contains(&command),
        _ => false,
    }
}

/// Whether the existing native-write recovery policy permits repeating an
/// uncertain request. This is convergence of a target, not exactly-once or
/// protection against another writer changing that target between attempts.
pub fn external_write_is_repeatable(op: &str, input: &Value) -> bool {
    let command = input["command"].as_str().unwrap_or("");
    match op {
        "redis" => ["set_ex", "replace_hash_ex", "del", "expire"].contains(&command),
        "mongo" => {
            // Arbitrary filters (even equality on a non-unique field) can
            // select a different document on the second attempt. Do not
            // infer uniqueness from a field name or a deployment index.
            let exact_id = input["filter"].as_object().is_some_and(|filter| {
                filter.len() == 1
                    && filter.get("_id").is_some_and(|id| {
                        id.as_str().is_some_and(|s| !s.is_empty())
                            || id.as_i64().is_some()
                            || id.as_object().is_some_and(|map| {
                                map.len() == 1
                                    && map
                                        .get("$oid")
                                        .and_then(Value::as_str)
                                        .is_some_and(|s| s.len() == 24 && s.bytes().all(|b| b.is_ascii_hexdigit()))
                            })
                    })
            });
            exact_id
                && (command == "delete_one"
                    || command == "update_one"
                        && input.get("upsert").is_none_or(|value| value == &Value::Bool(false))
                        && input["update"].as_object().is_some_and(|update| {
                            update.len() == 1
                                && update.get("$set").and_then(Value::as_object).is_some_and(|fields| {
                                    !fields.is_empty() && fields.keys().all(|field| field != "_id" && !field.starts_with("_id."))
                                })
                        }))
        }
        _ => false,
    }
}

/// Whether the capabilities a job declared allow this ctx call. A Redis grant may be a prefix ending in `*`; every other capability
/// is an exact key.
pub fn job_capability_granted<'a>(declared: impl IntoIterator<Item = &'a str>, op: &str, name: &str) -> bool {
    let grants: std::collections::HashSet<String> = declared.into_iter().map(str::to_string).collect();
    match op {
        "redis" | "mongo" => CapabilityPrincipal { actor_id: None, actor_uuid: None, grants }.permits(op, name),
        _ => grants.contains(&job_capability(op, name)),
    }
}

/// Maps a worker ctx request to the declared job capability key.
/// Data reads and aggregates share `read.<Resource>`; transitions use `apply.<Resource>.<transition>`.
pub fn job_capability(op: &str, name: &str) -> String {
    match op {
        "read" => format!("read.{name}"),
        "aggregate" => format!("read.{}", name.split_once('.').map_or(name, |(resource, _)| resource)),
        _ => format!("{op}.{name}"),
    }
}

impl Worker {
    /// 기본 실행은 PATH만 전달하고 OS 네트워크 격리를 켠다.
    pub async fn start(lang: Lang, ext_dir: &str) -> Worker {
        Self::start_with(lang, ext_dir, Isolation::Auto).await
    }

    pub async fn start_with(lang: Lang, ext_dir: &str, iso: Isolation) -> Worker {
        Self::try_start_with(lang, ext_dir, iso, WorkerLimits::default()).await.expect("worker 실행")
    }

    pub async fn try_start_with(lang: Lang, ext_dir: &str, iso: Isolation, limits: WorkerLimits) -> std::io::Result<Worker> {
        let config = WorkerLaunchConfig { isolation: iso, ..WorkerLaunchConfig::default() };
        Self::try_start_configured_with_limits(lang, ext_dir, config, limits).await
    }

    /// Launch with a trusted explicit runtime and explicitly selected environment entries.
    pub async fn try_start_configured(lang: Lang, ext_dir: &str, config: WorkerLaunchConfig) -> std::io::Result<Worker> {
        Self::try_start_configured_with_limits(lang, ext_dir, config, WorkerLimits::default()).await
    }

    pub async fn try_start_configured_with_limits(
        lang: Lang,
        ext_dir: &str,
        config: WorkerLaunchConfig,
        limits: WorkerLimits,
    ) -> std::io::Result<Worker> {
        if limits.stdout_frame_bytes == 0 || limits.stderr_frame_bytes == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "worker frame limits must be positive"));
        }
        if config.max_write_ctx_calls == 0 || config.max_write_ctx_calls > write::MAX_CTX_CALLS_CEILING {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "max_write_ctx_calls must be 1..=200"));
        }
        cgroup::validate_config(config.cgroup_root.as_deref(), config.resource_limits)?;
        config.isolation.validate_available()?;
        let prog = isolation::runtime_path(lang, &config)?;
        let ext_dir = isolation::extension_path(config.isolation, std::path::Path::new(ext_dir))?;
        let ext_dir = ext_dir.to_string_lossy();
        let runtime_args = bootstrap::args(lang, ext_dir.as_ref());
        let spec = isolation::command_spec(
            config.isolation,
            prog.as_os_str(),
            &runtime_args,
            std::path::Path::new(ext_dir.as_ref()),
            &config.read_only_paths,
        )?;
        let mut cmd = Command::new(spec.program);
        cmd.args(spec.args);
        isolation::configure_environment(&mut cmd, &config)?;
        isolation::set_working_directory(&mut cmd, config.isolation, std::path::Path::new(ext_dir.as_ref()));
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        // Own process group so teardown can signal the worker's whole tree, not just the direct child.
        #[cfg(unix)]
        cmd.process_group(0);
        let cgroup = cgroup::create(config.cgroup_root.as_deref(), config.resource_limits)?;
        if let Some(cgroup) = &cgroup {
            cgroup.attach(&mut cmd)?;
        }
        let mut child = cmd.spawn().map_err(|error| std::io::Error::new(error.kind(), format!("worker 실행 실패: {error}")))?;
        let missing_pipe = || std::io::Error::other("worker pipe 생성 실패");
        let stdin = child.stdin.take().ok_or_else(missing_pipe)?;
        let lines = BoundedLines::new(BufReader::new(child.stdout.take().ok_or_else(missing_pipe)?), limits.stdout_frame_bytes);
        let stderr_tail = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let tail = stderr_tail.clone();
        let mut err_lines = BoundedLines::new(BufReader::new(child.stderr.take().ok_or_else(missing_pipe)?), limits.stderr_frame_bytes);
        let stderr_task = tokio::spawn(async move {
            loop {
                let line = match err_lines.next_line().await {
                    Ok(Some(line)) => line,
                    Ok(None) => break,
                    Err(_) => {
                        {
                            let mut t = tail.lock().unwrap();
                            t.clear();
                            t.push("stderr frame limit exceeded or invalid stream; remaining diagnostics discarded".into());
                        }
                        // Keep draining after a bad diagnostic so a full pipe cannot block stdout.
                        let _ = tokio::io::copy(&mut err_lines.into_inner(), &mut tokio::io::sink()).await;
                        break;
                    }
                };
                let mut t = tail.lock().unwrap();
                t.push(line);
                let n = t.len();
                if n > 20 {
                    t.drain(..n - 20);
                }
            }
        });
        Ok(Worker {
            child,
            cgroup,
            stderr_tail,
            stdin,
            lines,
            stderr_task,
            next_invoke: 0,
            tokens: HashMap::new(),
            retired_tokens: VecDeque::new(),
            max_write_ctx_calls: config.max_write_ctx_calls,
            actor: None,
        })
    }

    /// Tells the extension who called it (`ctx.actor`, experimental ABI): the id of the verified session's actor in the server's id wire.
    /// Read-only information the server already holds. It grants nothing: every ctx call still runs with the caller's own row and
    /// field policies, and the extension cannot choose another actor. `public_id` is the session's public actor-resource id (a Uuid
    /// actor); without it the integer actor id is the id. No actor (a guest) leaves `ctx.actor` null.
    pub fn set_actor(&mut self, actor_id: Option<i64>, public_id: Option<&str>, wire: IdWire) -> Result<(), Reject> {
        let id = match (capability::resolve_actor_uuid(actor_id, public_id)?, actor_id) {
            (Some(uuid), Some(_)) => Some(json!(uuid.to_string())),
            (_, Some(id)) => Some(spike_v2_read::id_wire::emit_id(id, wire)?),
            _ => None,
        };
        self.actor = id.map(|id| json!({ "id": id }));
        Ok(())
    }

    /// The `actor` field of an `invoke` frame, when there is one.
    pub(crate) fn actor_frame(&self) -> Option<Value> {
        self.actor.clone()
    }

    fn remember_expired(&mut self, token: String) {
        self.retired_tokens.push_back(token);
        if self.retired_tokens.len() > MAX_RETIRED_TOKENS {
            self.retired_tokens.pop_front();
        }
    }

    fn retire(&mut self, token: &str) {
        if self.tokens.remove(token).is_some() {
            self.remember_expired(token.to_owned());
        }
    }

    fn retire_previous(&mut self) {
        // A cancelled caller can leave its grant behind. A mutable Worker has one current call.
        for token in std::mem::take(&mut self.tokens).into_keys() {
            self.remember_expired(token);
        }
    }

    fn discard_protocol(&mut self) {
        self.lines.discard();
        self.retire_previous();
        self.kill_all();
    }

    pub(crate) async fn read_line(&mut self) -> std::io::Result<Option<String>> {
        let result = self.lines.next_line().await;
        if !matches!(&result, Ok(Some(_))) {
            self.discard_protocol();
        }
        result
    }

    pub(crate) async fn send(&mut self, m: &Value) -> Result<(), Reject> {
        if self.lines.is_failed() {
            return rej("WIRE.WORKER_FAILED", "worker protocol이 폐기됨");
        }
        let mut s = m.to_string();
        s.push('\n');
        self.stdin.write_all(s.as_bytes()).await.map_err(|_| Reject { code: "WIRE.WORKER_FAILED", msg: "worker 입력 실패".into() })
    }

    pub(crate) async fn send_before(&mut self, m: &Value, expires: Instant) -> Result<(), Reject> {
        if Instant::now() < expires {
            if let Ok(result) = tokio::time::timeout(expires.saturating_duration_since(Instant::now()), self.send(m)).await {
                // A failed write_all can also leave a partial frame. Never reuse this worker.
                if result.is_err() {
                    self.discard_protocol();
                    return result;
                }
                // A ready write can win the timeout poll after the deadline.
                // Do not keep using that worker or accept a late dispatch.
                if Instant::now() < expires {
                    return Ok(());
                }
            }
        }
        // 취소된 write_all은 부분 JSON을 남길 수 있어 같은 protocol을 이어 쓰면 안 된다.
        self.discard_protocol();
        rej("WIRE.DEADLINE_EXCEEDED", "worker 입력 전송이 기한 안에 끝나지 않음")
    }

    /// Kills the worker, its descendants and its cgroup. Safe to call repeatedly.
    fn kill_all(&mut self) {
        if let Some(pid) = self.child.id() {
            reap::kill_tree(pid);
        }
        let _ = self.child.start_kill();
        if let Some(cgroup) = &self.cgroup {
            let _ = cgroup.kill();
        }
    }

    /// Stop and observe the direct child's exit, plus an empty cgroup
    /// when configured. Without a cgroup the descendant walk is best effort.
    /// A failed or timed-out wait is not evidence of cancellation.
    pub async fn stop_checked(mut self) -> std::io::Result<()> {
        self.kill_all();
        self.stderr_task.abort();
        // Signal the unreaped process tree first (above). Once signalled,
        // observe child exit and cgroup emptiness concurrently, rather than
        // consuming two consecutive five-second cleanup budgets.
        let cgroup = self.cgroup.take();
        let exited = async {
            tokio::time::timeout(Duration::from_secs(5), self.child.wait())
                .await
                .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "worker exit not observed"))
                .and_then(|result| result.map(|_| ()))
        };
        let group = async {
            match cgroup {
                Some(cgroup) => cgroup.terminate().await,
                None => Ok(()),
            }
        };
        let (exited, group) = tokio::join!(exited, group);
        let _ = (&mut self.stderr_task).await;
        exited.and(group)
    }

    pub async fn stop(self) {
        if let Err(error) = self.stop_checked().await {
            eprintln!("worker cleanup not confirmed: {error}");
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        // Cancellation may happen during a call or stop(). Terminate the process tree
        // and cgroup even when the normal async teardown cannot run.
        self.kill_all();
        self.stderr_task.abort();
    }
}

/// V1이 받는 입출력 타입 전체를 같은 규칙으로 검사한다(F09). 지원하지 않는 타입은 항상 거부.
fn check_typed(facts: &Value, ty: &str, v: &Value) -> bool {
    let nullable = ty.ends_with('?');
    let base = ty.trim_end_matches('?');
    match (base, v) {
        ("Json", Value::Null) => true,
        (_, Value::Null) => nullable,
        (t, Value::String(s)) if t.starts_with("Id<") || t.starts_with("Ref<") => {
            if spike_v2_read::id_wire::id_cast(facts, t) == "uuid" {
                spike_v2_read::id_wire::parse_uuid(s).is_ok()
            } else {
                !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
            }
        }
        ("Int64", v) => spike_v2_read::scalar::valid_int64(v),
        ("Float", v) => spike_v2_read::scalar::valid_float(v),
        (t, v) if t.starts_with("List<") => spike_v2_read::scalar::valid_list(t, v),
        (t, v) if t.starts_with("Record<") => spike_v2_read::scalar::valid_record(t, v),
        // Worker payloads keep their spelling; scalar parsing only validates the shared domain.
        _ => spike_v2_read::scalar::parse(facts, base, v).is_ok(),
    }
}

/// 선언된 입출력과 정확히 같은 키·타입인지. 모르는 키도 거부한다.
pub(crate) fn check_record(facts: &Value, decl: &Value, v: &Value, what: &str) -> Result<(), Reject> {
    let o = v
        .as_object()
        .ok_or(Reject { code: if what == "출력" { "WIRE.OUTPUT_INVALID" } else { "WIRE.BAD_VALUE" }, msg: format!("{what}은 객체") })?;
    let code = if what == "출력" { "WIRE.OUTPUT_INVALID" } else { "WIRE.BAD_VALUE" };
    let d = decl.as_array().unwrap();
    for k in o.keys() {
        if !d.iter().any(|p| p[0] == json!(k)) {
            return rej(code, format!("{what}에 선언되지 않은 키 `{k}`"));
        }
    }
    for p in d {
        let (n, ty) = (p[0].as_str().unwrap(), p[1].as_str().unwrap());
        // nullable과 생략은 다르다. 선언된 키는 값이 null이어도 있어야 한다(F08).
        let Some(val) = o.get(n) else {
            return rej(code, format!("{what}에 선언된 키 `{n}`이 없음"));
        };
        if !check_typed(facts, ty, val) {
            return rej(code, format!("{what} `{n}`은 {ty}"));
        }
        spike_v2_read::scalar::validate_range(p, val, code)?;
    }
    Ok(())
}

fn check_read_value(facts: &Value, ty: &str, value: &Value, wire: IdWire, output: bool) -> Result<(), Reject> {
    let base = ty.trim_end_matches('?');
    let code = if output { "WIRE.OUTPUT_INVALID" } else { "WIRE.BAD_VALUE" };
    if value.is_null() {
        // JSON null is a value of type Json, not a missing one (check_typed does the same for the legacy wire).
        return if ty.ends_with('?') || base == "Json" { Ok(()) } else { rej(code, format!("{ty} null 불가")) };
    }
    if base.starts_with("Id<") || base.starts_with("Ref<") {
        if spike_v2_read::id_wire::id_cast(facts, base) == "uuid" {
            return spike_v2_read::id_wire::parse_typed_id(facts, base, value, wire).map(|_| ()).map_err(|e| Reject { code, msg: e.msg });
        }
        if wire == IdWire::Legacy {
            return if matches!(value, Value::String(s) if !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())) {
                Ok(())
            } else {
                rej(code, format!("값이 {ty} 형식과 다름"))
            };
        }
        return spike_v2_read::id_wire::parse_id(value, wire)
            .map(|_| ())
            .map_err(|error| if output { Reject { code, msg: error.msg } } else { error });
    }
    if matches!(base, "Int64" | "Float") {
        let valid = if base == "Int64" { spike_v2_read::scalar::valid_int64(value) } else { spike_v2_read::scalar::valid_float(value) };
        return if valid { Ok(()) } else { rej(code, format!("값이 {ty} 형식과 다름")) };
    }
    if base.starts_with("Record<") {
        return if spike_v2_read::scalar::valid_record(base, value) { Ok(()) } else { rej(code, format!("값이 {ty} 형식과 다름")) };
    }
    if base.starts_with("List<") {
        return if spike_v2_read::scalar::valid_list(base, value) { Ok(()) } else { rej(code, format!("값이 {ty} 형식과 다름")) };
    }
    if base == "Int" && !value.as_i64().is_some_and(|n| (-spike_v2_read::id_wire::MAX_SAFE_ID..=spike_v2_read::id_wire::MAX_SAFE_ID).contains(&n)) {
        return rej(code, "Int는 JavaScript 안전 정수 범위여야 함");
    }
    spike_v2_read::scalar::parse(facts, base, value).map(|_| ()).map_err(|error| Reject { code, msg: error.msg })
}

fn check_read_record(facts: &Value, decl: &Value, value: &Value, what: &str, wire: IdWire) -> Result<(), Reject> {
    check_read_record_types(facts, decl, value, what, wire)?;
    if wire == IdWire::Legacy {
        return Ok(());
    }
    let code = if what == "출력" { "WIRE.OUTPUT_INVALID" } else { "WIRE.BAD_VALUE" };
    for field in decl.as_array().unwrap() {
        spike_v2_read::scalar::validate_range(field, &value[field[0].as_str().unwrap()], code)?;
    }
    Ok(())
}

fn check_read_record_types(facts: &Value, decl: &Value, value: &Value, what: &str, wire: IdWire) -> Result<(), Reject> {
    if wire == IdWire::Legacy {
        return check_record(facts, decl, value, what);
    }
    let object = value
        .as_object()
        .ok_or(Reject { code: if what == "출력" { "WIRE.OUTPUT_INVALID" } else { "WIRE.BAD_VALUE" }, msg: format!("{what}은 객체") })?;
    let output = what == "출력";
    let code = if output { "WIRE.OUTPUT_INVALID" } else { "WIRE.BAD_VALUE" };
    let fields = decl.as_array().ok_or(Reject { code, msg: format!("{what} 선언 형식 오류") })?;
    for key in object.keys() {
        if !fields.iter().any(|field| field[0] == json!(key)) {
            return rej(code, format!("{what}에 선언되지 않은 키 `{key}`"));
        }
    }
    for field in fields {
        let (name, ty) = (field[0].as_str().unwrap(), field[1].as_str().unwrap());
        let Some(field_value) = object.get(name) else {
            return rej(code, format!("{what}에 선언된 키 `{name}`이 없음"));
        };
        check_read_value(facts, ty, field_value, wire, output)?;
    }
    Ok(())
}

/// HTTP 계층에서 DB·worker 호출 전에 READ extension 입력을 검증한다.
pub fn validate_read(facts: &Value, name: &str, input: &Value, wire: IdWire) -> Result<(), Reject> {
    let (resource, extension) = name.split_once('.').ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "확장은 `Resource.name`".into() })?;
    let x = &facts["resources"][resource]["extensions"][extension];
    if x.is_null() {
        return rej("WIRE.NOT_EXPOSED", format!("확장 `{name}` 없음"));
    }
    if x["kind"] != "read" || x["effect"] != "none" {
        return rej("WIRE.UNSUPPORTED", "V4-1은 effect none 읽기 확장만");
    }
    check_read_record(facts, &x["input"], input, "입력", wire)
}

/// 확장 호출. 반환값은 출력 계약 검사를 통과한 값뿐이다.
pub async fn invoke(db: &mut Client, w: &mut Worker, facts: &Value, name: &str, input: &Value, caller: &Caller) -> Result<Value, Reject> {
    invoke_with_wire(db, w, facts, name, input, caller, IdWire::Legacy).await
}

pub async fn invoke_with_wire(
    db: &mut Client,
    w: &mut Worker,
    facts: &Value,
    name: &str,
    input: &Value,
    caller: &Caller,
    wire: IdWire,
) -> Result<Value, Reject> {
    let mut host = host::PgWorkerHost { client: db };
    invoke_with_host(&mut host, w, facts, name, input, caller, wire).await
}

pub async fn invoke_with_host(
    host: &mut dyn WorkerHost,
    w: &mut Worker,
    facts: &Value,
    name: &str,
    input: &Value,
    caller: &Caller,
    wire: IdWire,
) -> Result<Value, Reject> {
    invoke_with_host_as(host, w, facts, name, input, caller, wire, None).await
}

/// `invoke_with_host` with the session's server-verified public actor id, so a Uuid actor owns its private Mongo rows.
/// The id comes from the session authentication source only; `Caller` and extension input stay unchanged.
#[allow(clippy::too_many_arguments)]
pub async fn invoke_with_host_as(
    host: &mut dyn WorkerHost,
    w: &mut Worker,
    facts: &Value,
    name: &str,
    input: &Value,
    caller: &Caller,
    wire: IdWire,
    actor_public_id: Option<&str>,
) -> Result<Value, Reject> {
    validate_read(facts, name, input, wire)?;
    let (res, ext) = name.split_once('.').ok_or(Reject { code: "WIRE.BAD_REQUEST", msg: "확장은 `Resource.name`".into() })?;
    let x = &facts["resources"][res]["extensions"][ext];
    invoke_contract(Some(host), w, facts, x, input, caller, wire, actor_public_id, None).await
}

pub fn validate_operation(facts: &Value, name: &str, input: &Value, wire: IdWire) -> Result<(), Reject> {
    let operation = &facts["operations"][name];
    if !operation.is_object() {
        return rej("WIRE.NOT_EXPOSED", "등록된 operation이 없음");
    }
    if operation["kind"] != "read" || operation["effect"] != "none" || !operation["access"].as_object().is_some_and(|access| access.is_empty()) {
        return rej("WIRE.UNSUPPORTED", "operation 실행 계약 불일치");
    }
    check_read_record(facts, &operation["input"], input, "입력", wire)
}

pub async fn invoke_operation(worker: &mut Worker, facts: &Value, name: &str, input: &Value, caller: &Caller, wire: IdWire) -> Result<Value, Reject> {
    validate_operation(facts, name, input, wire)?;
    invoke_contract(None, worker, facts, &facts["operations"][name], input, caller, wire, None, None).await
}

pub trait JobHost: Send {
    fn call<'a>(
        &'a mut self,
        operation: &'a str,
        name: &'a str,
        input: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Reject>> + Send + 'a>>;
    /// Run identity the extension sees as `ctx.job` (e.g. `{id, attempt}`), so a retry can tell itself apart.
    fn job(&self) -> Value {
        Value::Null
    }
    /// How many ctx calls one run of the job may make before the host answers WIRE.COST_EXCEEDED.
    fn call_limit(&self) -> usize {
        64
    }
}

pub fn validate_job(facts: &Value, name: &str, input: &Value, wire: IdWire) -> Result<(), Reject> {
    let job = &facts["operations"][name];
    if job["kind"] != "job" {
        return rej("WIRE.NOT_EXPOSED", "등록된 job이 없음");
    }
    if job["effect"] != "none" && job["effect"] != "managed" {
        return rej("WIRE.UNSUPPORTED", "job 효과 계약 불일치");
    }
    check_read_record(facts, &job["input"], input, "입력", wire)
}

/// Checks a record against a declared field list (an operation input, or a workflow signal payload) with the same rules as a job input.
pub fn validate_record(facts: &Value, decl: &Value, value: &Value, wire: IdWire) -> Result<(), Reject> {
    check_read_record(facts, decl, value, "입력", wire)
}

/// Checks a finished value against a declared output field list.
pub fn validate_output_record(facts: &Value, decl: &Value, value: &Value, wire: IdWire) -> Result<(), Reject> {
    check_read_record(facts, decl, value, "출력", wire)
}

pub async fn invoke_job(
    worker: &mut Worker,
    facts: &Value,
    name: &str,
    input: &Value,
    caller: &Caller,
    wire: IdWire,
    host: &mut dyn JobHost,
) -> Result<Value, Reject> {
    validate_job(facts, name, input, wire)?;
    invoke_contract(None, worker, facts, &facts["operations"][name], input, caller, wire, None, Some(host)).await
}

#[allow(clippy::too_many_arguments)]
async fn invoke_contract(
    mut host: Option<&mut dyn WorkerHost>,
    w: &mut Worker,
    facts: &Value,
    x: &Value,
    input: &Value,
    caller: &Caller,
    wire: IdWire,
    actor_public_id: Option<&str>,
    mut job_host: Option<&mut dyn JobHost>,
) -> Result<Value, Reject> {
    let deadline = Duration::from_millis(x["deadlineMs"].as_u64().unwrap_or(1000));
    // 집계 입력은 확장 계약의 binding대로 확장 입력 값에 고정한다. worker가 다른 값을 넣으면 거부한다.
    let mut access = HashMap::new();
    let mut capability_grants = std::collections::HashSet::new();
    for (agg, binding) in x["access"].as_object().unwrap() {
        if agg.starts_with("mongo.") || agg.starts_with("redis.") {
            // A durable job declares its managed capabilities as true; every other extension marks this grant with an empty object.
            let granted = if job_host.is_some() { binding == &Value::Bool(true) } else { binding.as_object().is_some_and(|map| map.is_empty()) };
            if !granted {
                return rej("WIRE.BAD_VALUE", "mongo/redis capability grant must be an empty object");
            }
            capability_grants.insert(agg.clone());
        }
        if job_host.is_some() {
            continue;
        }
        let mut fixed = Map::new();
        for (param, src) in binding.as_object().unwrap() {
            let key = src.as_str().unwrap().trim_start_matches("input.");
            fixed.insert(param.clone(), input[key].clone());
        }
        access.insert(agg.clone(), fixed);
    }
    w.retire_previous();
    w.next_invoke += 1;
    let invoke_id = w.next_invoke;
    let token = grant_token('g', invoke_id);
    let expires = Instant::now() + deadline;
    w.tokens.insert(
        token.clone(),
        Grant {
            actor_id: caller.actor_id,
            actor_public_id: actor_public_id.map(str::to_string),
            now: caller.now.clone(),
            access,
            capability_grants,
            reads: x["reads"].as_array().map(|names| names.iter().filter_map(|n| n.as_str().map(str::to_string)).collect()),
            id_wire: wire,
            expires,
            active: true,
        },
    );
    let mut invoke = json!({ "type": "invoke", "invoke": invoke_id, "impl": x["implementation"], "input": input, "token": token });
    if let Some(actor) = w.actor_frame() {
        invoke["actor"] = actor;
    }
    if let Some(jh) = job_host.as_deref() {
        invoke["job"] = jh.job();
    }
    if let Err(error) = w.send_before(&invoke, expires).await {
        w.retire(&token);
        return Err(error);
    }

    let mut managed_calls = 0;
    let mut db_calls = 0usize;
    // A read extension keeps the class of its first refused ctx call, so that a developer is told why it ended in `EXTENSION_ERROR`
    // (the write path does the same; see `write::extension_error`). The tag is text of the server's own codes, never of the extension.
    let read_extension = host.is_some() && job_host.is_none();
    let mut poison: Option<write::Poison> = None;
    let result = loop {
        if Instant::now() >= expires {
            break rej("WIRE.DEADLINE_EXCEEDED", format!("확장이 {}ms 안에 끝나지 않음", deadline.as_millis()));
        }
        let left = expires.saturating_duration_since(Instant::now());
        let line = match tokio::time::timeout(left, w.read_line()).await {
            Err(_) => break rej("WIRE.DEADLINE_EXCEEDED", format!("확장이 {}ms 안에 끝나지 않음", deadline.as_millis())),
            Ok(Err(_)) | Ok(Ok(None)) => {
                let tail = w.stderr_tail.lock().unwrap().last().cloned().unwrap_or_default();
                break rej("WIRE.WORKER_FAILED", format!("worker가 종료됨. stderr: {tail}"));
            }
            Ok(Ok(Some(l))) => l,
        };
        let Ok(m) = serde_json::from_str::<Value>(&line) else {
            w.discard_protocol();
            break rej("WIRE.WORKER_FAILED", "worker 메시지 형식 오류");
        };
        if !m.is_object() {
            w.discard_protocol();
            break rej("WIRE.WORKER_FAILED", "worker 메시지 형식 오류");
        }
        // A ready buffered frame can win a timer poll at the boundary.
        // Do not admit a new callback after the invocation deadline.
        if Instant::now() >= expires {
            break rej("WIRE.DEADLINE_EXCEEDED", format!("확장이 {}ms 안에 끝나지 않음", deadline.as_millis()));
        }
        match m["type"].as_str() {
            Some("call") => {
                if job_host.is_none() && host.is_none() {
                    break rej("WIRE.ACCESS_NOT_DECLARED", "순수 operation은 ctx 호출을 허용하지 않음");
                }
                let left = expires.saturating_duration_since(Instant::now());
                let call = async {
                    if let Some(jh) = job_host.as_deref_mut() {
                        managed_calls += 1;
                        if managed_calls > jh.call_limit() {
                            return rej("WIRE.COST_EXCEEDED", "job capability 호출 상한");
                        }
                        let (op, name) = managed_call_frame(&m)?;
                        let declared = x["access"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .filter(|(_, granted)| **granted == true)
                            .map(|(capability, _)| capability.as_str());
                        if m["token"] != token || !job_capability_granted(declared, op, name) {
                            return rej("WIRE.ACCESS_NOT_DECLARED", "선언되지 않은 job capability");
                        }
                        if requires_stable_key(op, &m["input"])
                            && !m["input"]["key"].as_str().is_some_and(|key| {
                                !key.is_empty()
                                    && key.len() <= 100
                                    && key.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.' | b':'))
                            })
                        {
                            return rej("WIRE.BAD_VALUE", "managed effect에는 안정적인 key가 필요함");
                        }
                        jh.call(op, name, &m["input"]).await
                    } else if let Some(h) = host.as_mut() {
                        // 읽기·operation 확장도 deadline 안에서 DB 호출을 무한히 보낼 수 없게 한다(쓰기 20, job 64와 같은 취지).
                        db_calls += 1;
                        if db_calls > MAX_READ_CTX_CALLS {
                            return rej("WIRE.CALL_LIMIT", "ctx 호출 상한");
                        }
                        serve_call(*h, w, facts, &m).await
                    } else {
                        rej("WIRE.ACCESS_NOT_DECLARED", "순수 operation은 ctx 호출을 허용하지 않음")
                    }
                };
                let reply = match tokio::time::timeout(left, call).await {
                    Ok(r) => r,
                    Err(_) => break rej("WIRE.DEADLINE_EXCEEDED", format!("확장 ctx 작업이 {}ms 안에 끝나지 않음", deadline.as_millis())),
                };
                // A trusted host budget failure ends this invocation. Forwarding it to the worker
                // lets an uncaught error change its code, or lets a catch return success instead.
                // Worker-supplied done.error codes remain untrusted and keep their existing handling.
                // A malformed aggregate result is a host invariant failure, not an
                // ordinary child operation failure. A journaled nested job's known
                // OUTPUT_INVALID must remain catchable by its parent.
                if reply.as_ref().is_err_and(|e| {
                    matches!(e.code, "WIRE.CALL_LIMIT" | "WIRE.DEADLINE_EXCEEDED") || (e.code == "WIRE.OUTPUT_INVALID" && m["op"] == "aggregate")
                }) {
                    break reply;
                }
                if job_host.is_some() && reply.as_ref().is_err_and(|e| fatal_job_host_error(e.code)) {
                    break reply;
                }
                if let (true, Err(e)) = (read_extension || job_host.is_some(), &reply) {
                    write::Poison::note(&mut poison, &m, e);
                }
                let msg = match reply {
                    Ok(v) => json!({ "type": "reply", "call": m["call"], "value": v }),
                    Err(e) => json!({ "type": "reply", "call": m["call"], "error": write::error_frame(&e) }),
                };
                if let Err(e) = w.send_before(&msg, expires).await {
                    break Err(e);
                }
            }
            Some("done") if m["invoke"] == json!(invoke_id) => {
                // A late rejection is not evidence of an on-time business outcome either.
                if Instant::now() > expires {
                    break rej("WIRE.DEADLINE_EXCEEDED", format!("확장이 {}ms 안에 끝나지 않음", deadline.as_millis()));
                }
                if let Some(e) = m.get("error") {
                    if let Some(refusal) = write::abi_refusal(e) {
                        break Err(refusal);
                    }
                    if e["code"] == "WIRE.EXTENSION_REJECTED" {
                        break Err(write::rejection(e));
                    }
                    // BIZ-03: a declarative refusal of the extension's own ctx call that it let end the call.
                    if let Some(refusal) = write::refusal_passed_on(poison.as_ref(), e) {
                        break Err(refusal);
                    }
                    // D-8b: only a durable job has a retry to give the provider's answer.
                    if job_host.is_some() {
                        if let Some(retry) = write::retry_status_passed_on(poison.as_ref(), e) {
                            break Err(retry);
                        }
                    }
                    // Only a durable job can be retried, so only there does the explicit request keep its code.
                    if job_host.is_some() && e["code"] == "WIRE.RETRY_LATER" {
                        // The extension may choose the wait (`afterMs`); it rides in the message because `Reject` is shared by every path.
                        break match e["afterMs"].as_u64() {
                            Some(after_ms) => rej("WIRE.RETRY_LATER", format!("{RETRY_LATER_MESSAGE}; {RETRY_AFTER_KEY}{after_ms}")),
                            None => rej("WIRE.RETRY_LATER", RETRY_LATER_MESSAGE),
                        };
                    }
                    // Preserve the internal diagnostic code for existing Rust callers.
                    // HTTP response shaping never exposes this worker-supplied text.
                    let base = format!("확장 실패: {}", e["code"].as_str().unwrap_or("?"));
                    if read_extension {
                        break Err(write::extension_error(base, poison.as_ref(), Some(e)));
                    }
                    break rej("WIRE.EXTENSION_ERROR", base);
                }
                let out = m["output"].clone();
                break check_read_record(facts, &x["output"], &out, "출력", wire).map(|_| out);
            }
            // Only the late `done` of an invocation that already ended may be dropped; any other frame is a protocol violation.
            _ => {
                if let Err(refusal) = stray_frame(&m, invoke_id) {
                    w.discard_protocol();
                    break Err(refusal);
                }
            }
        }
    };
    // 호출이 끝나면 성공·실패와 무관하게 토큰을 폐기한다.
    w.retire(&token);
    result
}

/// The one frame outside `call` and the current `done` that a worker may legitimately send is the late `done` of an invocation that has
/// already ended (an integer id below the current one). Everything else (an unknown or non-string `type`, a `done` whose `invoke` is not
/// an integer or names an invocation that has not started) means the worker speaks a protocol this host does not, and the host refuses
/// it instead of waiting for the deadline or carrying on as if the frame were absent (product/EXTENSION-ABI.md).
pub(crate) fn stray_frame(frame: &Value, current_invoke: u64) -> Result<(), Reject> {
    if frame["type"] == "done" && frame["invoke"].as_u64().is_some_and(|id| id < current_invoke) {
        return Ok(());
    }
    rej("WIRE.WORKER_FAILED", "worker 메시지 type 또는 invoke 미지원")
}

/// ctx grant 토큰. 확장 코드가 다른 호출의 grant를 추측하지 못하도록 OS 난수 128비트를 쓴다.
pub(crate) fn grant_token(kind: char, invoke_id: u64) -> String {
    let mut bytes = [0u8; 16];
    // SAFETY: getentropy는 256바이트 이하 버퍼를 채운다. 실패하면 난수 없는 토큰을 쓰지 않고 중단한다.
    let rc = unsafe { libc::getentropy(bytes.as_mut_ptr().cast(), bytes.len()) };
    assert!(rc == 0, "OS 난수를 얻지 못함");
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{kind}{invoke_id}-{hex}")
}

// Both official worker runtimes send the same six-field call frame. Validate
// it before dispatching any managed effect; a malformed call is not a business
// rejection that a worker can catch and turn into success.
fn managed_call_frame(message: &Value) -> Result<(&str, &str), Reject> {
    let valid = message
        .as_object()
        .is_some_and(|object| object.len() == 6 && ["type", "call", "token", "op", "name", "input"].iter().all(|key| object.contains_key(*key)))
        && message["type"] == "call"
        && message["call"].as_u64().is_some_and(|id| id > 0 && id <= 9_007_199_254_740_991)
        && message["token"].as_str().is_some_and(|token| !token.is_empty());
    let op = message["op"].as_str().filter(|name| !name.is_empty());
    let name = message["name"].as_str().filter(|name| !name.is_empty());
    match (valid, op, name) {
        (true, Some(op), Some(name)) => Ok((op, name)),
        _ => rej("WIRE.BAD_VALUE", "managed ctx 요청 형식 오류"),
    }
}

#[cfg(test)]
mod legacy_range_tests {
    use super::*;

    #[test]
    fn direct_legacy_worker_record_validation_enforces_declared_ranges() {
        let facts = json!({});
        let decl = json!([["text", "Text", [1, 2]], ["score", "Int?", [-2, 2]]]);
        assert!(check_record(&facts, &decl, &json!({"text":"가😀","score":null}), "입력").is_ok());
        for bad in [json!({"text":"가😀나","score":0}), json!({"text":"a","score":3})] {
            assert_eq!(check_record(&facts, &decl, &bad, "입력").unwrap_err().code, "WIRE.BAD_VALUE");
            assert_eq!(check_record(&facts, &decl, &bad, "출력").unwrap_err().code, "WIRE.OUTPUT_INVALID");
        }
    }
}

#[cfg(test)]
mod typed_numeric_tests {
    use super::*;

    #[test]
    fn int64_and_float_are_distinct_on_legacy_and_typed_wires() {
        let facts = json!({});
        let decl = json!([["exact", "Int64", null], ["approx", "Float?", null]]);
        for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
            for exact in ["-9223372036854775808", "9223372036854775807", "0", "9007199254740993"] {
                let good = json!({"exact":exact,"approx":0.125});
                assert!(check_read_record(&facts, &decl, &good, "출력", wire).is_ok());
            }
            for exact in [json!("9223372036854775808"), json!("-9223372036854775809"), json!("-0"), json!("01"), json!("+1"), json!(1)] {
                let bad = json!({"exact":exact,"approx":null});
                assert_eq!(check_read_record(&facts, &decl, &bad, "입력", wire).unwrap_err().code, "WIRE.BAD_VALUE");
            }
            for approx in [json!("NaN"), json!("Infinity"), json!(true), json!([])] {
                let bad = json!({"exact":"1","approx":approx});
                assert_eq!(check_read_record(&facts, &decl, &bad, "출력", wire).unwrap_err().code, "WIRE.OUTPUT_INVALID");
            }
        }
    }
}

#[cfg(test)]
mod typed_record_tests {
    use super::*;

    #[test]
    fn nested_records_reject_missing_required_and_extra_fields_on_both_wires() {
        let nested = format!("Record<{}>", json!([["active", false, "Bool"], ["scores", false, "List<Int,2>"]]));
        let ty = format!("Record<{}>", json!([["detail", false, nested], ["name", false, "Text?"], ["note", true, "Text"]]));
        let decl = json!([["record", ty, null]]);
        let facts = json!({});
        let good = json!({"record":{"name":null,"detail":{"active":true,"scores":[1,2]}}});
        for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
            assert!(check_read_record(&facts, &decl, &good, "입력", wire).is_ok());
            assert!(check_read_record(&facts, &decl, &good, "출력", wire).is_ok());
            for bad in [
                json!({"record":{"detail":{"active":true,"scores":[]}}}),
                json!({"record":{"name":null,"note":null,"detail":{"active":true,"scores":[]}}}),
                json!({"record":{"name":null,"detail":{"active":true,"scores":[1,2,3]}}}),
                json!({"record":{"name":null,"detail":{"active":1,"scores":[]}}}),
                json!({"record":{"name":null,"detail":{"active":true,"scores":[],"extra":true}}}),
                json!({"record":{"name":"x".repeat(4097),"detail":{"active":true,"scores":[]}}}),
            ] {
                assert_eq!(check_read_record(&facts, &decl, &bad, "입력", wire).unwrap_err().code, "WIRE.BAD_VALUE");
                assert_eq!(check_read_record(&facts, &decl, &bad, "출력", wire).unwrap_err().code, "WIRE.OUTPUT_INVALID");
            }
        }
    }
}

#[cfg(test)]
mod typed_list_tests {
    use super::*;

    #[test]
    fn list_domains_match_at_legacy_and_typed_worker_boundaries() {
        let facts = json!({});
        let decl = json!([["items", "List<Int,2>", null], ["labels", "List<Text,2>?", null]]);
        for wire in [IdWire::Legacy, IdWire::DecimalString, IdWire::SafeNumber] {
            let good = json!({"items":[-9007199254740991i64, 9007199254740991i64],"labels":null});
            assert!(check_read_record(&facts, &decl, &good, "입력", wire).is_ok());
            assert!(check_read_record(&facts, &decl, &good, "출력", wire).is_ok());
            let boundary = json!({"items":[],"labels":[format!("{}a", "가".repeat(1365)), "😀"]});
            assert!(check_read_record(&facts, &decl, &boundary, "입력", wire).is_ok());
            assert!(check_read_record(&facts, &decl, &boundary, "출력", wire).is_ok());
            for bad in [
                json!({"items":[1,2,3],"labels":null}),
                json!({"items":[true],"labels":null}),
                json!({"items":[null],"labels":null}),
                json!({"items":[9007199254740992u64],"labels":null}),
                json!({"items":[]}),
                json!({"items":[],"labels":["가".repeat(1366)]}),
                json!({"items":[],"labels":[["nested"]]}),
                json!({"items":[],"labels":["\u{0000}"]}),
                json!({"items":[],"labels":null,"extra":true}),
            ] {
                assert_eq!(check_read_record(&facts, &decl, &bad, "입력", wire).unwrap_err().code, "WIRE.BAD_VALUE");
                assert_eq!(check_read_record(&facts, &decl, &bad, "출력", wire).unwrap_err().code, "WIRE.OUTPUT_INVALID");
            }
        }
    }
}

#[cfg(test)]
mod managed_call_frame_tests {
    use super::*;

    #[test]
    fn only_complete_worker_call_frames_reach_the_managed_host() {
        let valid = json!({"type":"call","call":1,"token":"grant","op":"http","name":"provider","input":{"key":"k","input":{}}});
        assert_eq!(managed_call_frame(&valid).unwrap(), ("http", "provider"));
        for (key, value) in [
            ("call", json!(0)),
            ("call", json!("1")),
            ("call", json!(9007199254740992u64)),
            ("token", json!(null)),
            ("op", json!("")),
            ("name", json!([])),
        ] {
            let mut invalid = valid.clone();
            invalid[key] = value;
            assert_eq!(managed_call_frame(&invalid).unwrap_err().code, "WIRE.BAD_VALUE");
        }
        let mut missing = valid.clone();
        missing.as_object_mut().unwrap().remove("input");
        assert!(managed_call_frame(&missing).is_err());
        let mut extra = valid;
        extra["actor"] = json!("injected");
        assert!(managed_call_frame(&extra).is_err());
    }
}

// These codes are from the trusted host, not worker-supplied done.error messages.
fn fatal_job_host_error(code: &str) -> bool {
    matches!(
        code,
        "WIRE.ACCESS_NOT_DECLARED"
            | "WIRE.COST_EXCEEDED"
            | "WIRE.LEASE_LOST"
            | "WIRE.UNAUTHENTICATED"
            | "WIRE.DEPLOYMENT_CHANGED"
            | "WIRE.IMPLEMENTATION_CHANGED"
            | "WIRE.WORKER_FAILED"
            | "WIRE.EFFECT_UNKNOWN"
            | "WIRE.COMMIT_UNKNOWN"
            | "WIRE.DB_UNAVAILABLE"
            | "WIRE.IDEMPOTENCY_MISMATCH"
            | "WIRE.BAD_VALUE"
    )
}

#[cfg(test)]
mod job_host_failure_tests {
    use super::fatal_job_host_error;

    #[test]
    fn trusted_lifecycle_failures_cannot_be_swallowed_as_success() {
        for code in [
            "WIRE.UNAUTHENTICATED",
            "WIRE.DEPLOYMENT_CHANGED",
            "WIRE.IMPLEMENTATION_CHANGED",
            "WIRE.WORKER_FAILED",
            "WIRE.LEASE_LOST",
            "WIRE.COMMIT_UNKNOWN",
            "WIRE.EFFECT_UNKNOWN",
            "WIRE.IDEMPOTENCY_MISMATCH",
        ] {
            assert!(fatal_job_host_error(code), "{code}");
        }
        for code in ["WIRE.ACCESS_DENIED", "WIRE.INVALID_STATE", "WIRE.ALREADY_EXISTS", "WIRE.DELIVERY_FAILED"] {
            assert!(!fatal_job_host_error(code), "{code}");
        }
    }
}

/// Standalone aggregate plans return exactly one JSON value. An absent or
/// additional row is an adapter/plan contract failure, not a business null.
pub fn aggregate_reply(mut rows: Vec<Value>) -> Result<Value, Reject> {
    if rows.len() != 1 {
        return rej("WIRE.OUTPUT_INVALID", "집계 결과는 정확히 하나의 값이어야 함");
    }
    Ok(json!({"value": rows.remove(0)}))
}

#[cfg(test)]
mod aggregate_reply_tests {
    use super::*;

    #[test]
    fn aggregate_reply_requires_one_value_without_conflating_null_and_missing() {
        for value in [json!(0), json!(-1), json!("50.70"), Value::Null] {
            assert_eq!(aggregate_reply(vec![value.clone()]).unwrap(), json!({"value": value}));
        }
        for rows in [vec![], vec![json!(1), json!(2)], vec![Value::Null, Value::Null]] {
            assert_eq!(aggregate_reply(rows).unwrap_err().code, "WIRE.OUTPUT_INVALID");
        }
    }
}

// Enforce the declared grant at the dispatch boundary even for a custom WorkerHost.
fn require_external_read_grant(principal: &CapabilityPrincipal, kind: &str, name: &str) -> Result<(), Reject> {
    if !principal.permits(kind, name) {
        return rej("WIRE.ACCESS_NOT_DECLARED", "확장 계약에 선언되지 않은 external capability");
    }
    Ok(())
}

#[cfg(test)]
mod external_read_grant_tests {
    use super::*;

    #[test]
    fn custom_hosts_do_not_receive_undeclared_external_reads() {
        let principal = CapabilityPrincipal {
            grants: ["mongo.allowed", "redis.public:*", "redis.exact"].into_iter().map(str::to_owned).collect(),
            ..Default::default()
        };
        for (kind, name) in [("mongo", "allowed"), ("redis", "public:one"), ("redis", "exact")] {
            assert!(require_external_read_grant(&principal, kind, name).is_ok());
        }
        for (kind, name) in [("mongo", "other"), ("mongo", "public:one"), ("redis", "public"), ("redis", "exact:other")] {
            assert_eq!(require_external_read_grant(&principal, kind, name).unwrap_err().code, "WIRE.ACCESS_NOT_DECLARED");
        }
    }
}

/// worker의 ctx 요청 하나를 처리한다. actor는 토큰에서만 온다.
async fn serve_call(host: &mut dyn WorkerHost, w: &mut Worker, facts: &Value, m: &Value) -> Result<Value, Reject> {
    let o = m.as_object().unwrap();
    if let Some(k) = o.keys().find(|k| !["type", "call", "token", "op", "name", "input"].contains(&k.as_str())) {
        return rej("WIRE.UNKNOWN_KEY", format!("ctx 요청에 알 수 없는 키 `{k}`"));
    }
    // Read extensions use the same official frame as managed jobs.
    // A malformed call must not reach even a custom host.
    let (op, name) = managed_call_frame(m)?;
    let token = m["token"].as_str().unwrap_or("");
    let Some(g) = w.tokens.get(token) else {
        if w.retired_tokens.iter().any(|retired| retired == token) {
            return rej("WIRE.TOKEN_EXPIRED", "끝난 호출의 ctx");
        }
        return rej("WIRE.TOKEN_INVALID", "알 수 없는 ctx 토큰");
    };
    if !g.active || Instant::now() > g.expires {
        return rej("WIRE.TOKEN_EXPIRED", "끝났거나 기한이 지난 호출의 ctx");
    }

    let left = g.expires.saturating_duration_since(Instant::now()).as_millis() as u64;
    if left == 0 {
        return rej("WIRE.DEADLINE_EXCEEDED", "ctx 호출의 남은 기한 없음");
    }

    match op {
        "aggregate" => {
            let Some(fixed) = g.access.get(name) else {
                return rej("WIRE.ACCESS_NOT_DECLARED", format!("확장 계약에 `{name}` 접근이 없음"));
            };
            if m["input"].as_object() != Some(fixed) {
                return rej("WIRE.INPUT_BINDING", "집계 입력은 확장 입력에 묶인 값과 같아야 함");
            }
            let caller = Caller { actor_id: g.actor_id, now: g.now.clone() };
            let mut plan =
                spike_v2_read::plan::plan_read_in(host.dialect(), facts, &json!({ "aggregate": name, "input": fixed }), &caller, g.id_wire)?;
            // DB 문장 기한도 확장 호출의 남은 시간 이하로 줄인다.
            plan.deadline_ms = plan.deadline_ms.min(left);
            let v = host.execute(&plan, g.id_wire).await?;
            aggregate_reply(v)
        }
        "read" => {
            let query = &m["input"];
            if !query.is_object() {
                return rej("WIRE.BAD_VALUE", "read query는 객체여야 함");
            }
            if query.get("read").and_then(|v| v.as_str()) != Some(name) {
                return rej("WIRE.BAD_VALUE", "query의 `read` 대상이 일치하지 않음");
            }
            if g.reads.as_ref().is_some_and(|declared| !declared.contains(name)) {
                return rej("WIRE.ACCESS_NOT_DECLARED", format!("확장 계약에 `read.{name}` 접근이 없음"));
            }
            if !facts["resources"].get(name).is_some_and(Value::is_object) {
                return rej("WIRE.NOT_EXPOSED", format!("등록되지 않은 resource `{name}`"));
            }
            let caller = Caller { actor_id: g.actor_id, now: g.now.clone() };
            let mut plan = spike_v2_read::plan::plan_read_in(host.dialect(), facts, query, &caller, g.id_wire)?;
            plan.deadline_ms = plan.deadline_ms.min(left);
            let rows = host.execute(&plan, g.id_wire).await?;
            let encoded = spike_v2_read::id_wire::encode_rows(rows, &plan.output_type, g.id_wire)?;
            Ok(json!({ "rows": encoded }))
        }
        "mongo" => {
            let actor_uuid = capability::resolve_actor_uuid(g.actor_id, g.actor_public_id.as_deref())?;
            let context = CapabilityPrincipal { actor_id: g.actor_id, actor_uuid, grants: g.capability_grants.clone() };
            require_external_read_grant(&context, "mongo", name)?;
            host.mongo(&context, name, &m["input"]).await
        }
        "redis" => {
            let context = CapabilityPrincipal { actor_id: g.actor_id, actor_uuid: None, grants: g.capability_grants.clone() };
            require_external_read_grant(&context, "redis", name)?;
            host.redis(&context, name, &m["input"]).await
        }
        "apply" => rej("WIRE.ACCESS_DENIED", "읽기 확장에서 쓰기(apply) 호출 거부"),
        _ => rej("WIRE.UNSUPPORTED", format!("지원하지 않는 ctx op `{op}`")),
    }
}
