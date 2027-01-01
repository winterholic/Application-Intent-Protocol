//! Local developer execution, deliberately narrower than a served operation.
//! This is not an authorization or deployment emulator. Only a checked,
//! effect-none worker operation whose policy is literally true is eligible.
//! Every case starts a fresh automatically isolated worker, owns its lifecycle,
//! passes the normal typed input/output checks, and never has a host/DB grant.
use super::{invoke_operation, invoke_stream, validate_operation, Lang, StreamSink, Worker, WorkerLaunchConfig};
use serde_json::{json, Value};
use spike_v2_read::{id_wire::IdWire, plan::Caller};
use std::{future::Future, time::Duration};

pub const MAX_LOCAL_OPERATION_DEADLINE_MS: u64 = 30_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalOperationFailure {
    pub code: &'static str,
    pub stage: &'static str,
    /// Only the existing validated application refusal envelope, never raw stderr or exception text.
    pub application: Option<(String, String)>,
}

#[derive(Debug)]
pub struct LocalOperationReceipt {
    pub result: Result<Value, LocalOperationFailure>,
    pub worker_started: bool,
    pub cleanup_confirmed: Option<bool>,
}

pub(crate) fn failure(code: &'static str, stage: &'static str) -> LocalOperationFailure {
    LocalOperationFailure { code, stage, application: None }
}

pub(crate) fn early(error: LocalOperationFailure) -> LocalOperationReceipt {
    LocalOperationReceipt { result: Err(error), worker_started: false, cleanup_confirmed: None }
}

/// A local-only pre-launch check over compiler-checked facts. Never interpret
/// actor/input/DB policy locally, even if a test caller could appear to satisfy it.
pub fn validate_local_operation(facts: &Value, name: &str, input: &Value, wire: IdWire) -> Result<Duration, LocalOperationFailure> {
    let budget = validate_local_pure(facts, name, "read", MAX_LOCAL_OPERATION_DEADLINE_MS)?;
    validate_operation(facts, name, input, wire).map_err(|error| failure(error.code, "validation"))?;
    Ok(budget)
}

pub(crate) fn validate_local_pure(facts: &Value, name: &str, kind: &str, max_deadline_ms: u64) -> Result<Duration, LocalOperationFailure> {
    let op = &facts["operations"][name];
    if !op.is_object() {
        return Err(failure("WIRE.NOT_EXPOSED", "validation"));
    }
    if op["kind"] != kind || op["effect"] != "none" || !op["access"].as_object().is_some_and(|access| access.is_empty())
        || op.get("nativePlan").is_some() || !op["implementation"].as_str().is_some_and(|implementation| !implementation.is_empty())
    {
        return Err(failure("LOCAL_OPERATION_UNSUPPORTED", "admission"));
    }
    if op["allow"] != json!({"lit":true}) {
        return Err(failure("LOCAL_POLICY_UNSUPPORTED", "admission"));
    }
    // The normal validator works on checked facts, not arbitrary untyped user facts.
    // CLI always supplies checked facts; refuse missing field lists here as well.
    if !op["input"].is_array() || !op["output"].is_array() {
        return Err(failure("LOCAL_OPERATION_UNSUPPORTED", "admission"));
    }
    let deadline = op["deadlineMs"].as_u64().filter(|ms| (1..=max_deadline_ms).contains(ms))
        .ok_or_else(|| failure("LOCAL_OPERATION_UNSUPPORTED", "admission"))?;
    Ok(Duration::from_millis(deadline))
}

/// Run one disposable worker through the actual embedded runtime and normal
/// protocol. The caller can only signal cancellation, never pick isolation,
/// inject environment values, configure dependencies or forge an actor.
pub async fn run_local_operation(
    lang: Lang,
    directory: &str,
    facts: &Value,
    name: &str,
    input: &Value,
    wire: IdWire,
    cancel: impl Future<Output = ()>,
) -> LocalOperationReceipt {
    let budget = validate_local_operation(facts, name, input, wire);
    run_local_worker(lang, directory, facts, name, input, wire, budget, LocalInvocation::Read, cancel).await
}

pub(crate) enum LocalInvocation<'a> {
    Read,
    Stream(&'a mut dyn StreamSink),
}

// The only caller modes are the explicit read and pure stream developer
// commands. Both pass their checked admission budget and share the same
// process ownership, cancellation, deadline and cleanup path.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_local_worker(
    lang: Lang,
    directory: &str,
    facts: &Value,
    name: &str,
    input: &Value,
    wire: IdWire,
    budget: Result<Duration, LocalOperationFailure>,
    invocation: LocalInvocation<'_>,
    cancel: impl Future<Output = ()>,
) -> LocalOperationReceipt {
    let budget = match budget {
        Ok(budget) => budget,
        Err(error) => return early(error),
    };
    let expires = tokio::time::Instant::now() + budget;
    tokio::pin!(cancel);
    // Default launch config intentionally has Auto, no extra environment,
    // no host mounts and no caller-selected executable.
    let launch = WorkerLaunchConfig::default();
    // Do not drop a launch future after process creation. The successful
    // launcher has no suspension before returning the owned Worker; its
    // exceptional partial-pipe branch now performs physical cleanup. Check
    // cancellation before launch and again in invoke, on the owned handle.
    let cancelled_before_launch = tokio::select! { biased; _ = &mut cancel => true, _ = std::future::ready(()) => false };
    if cancelled_before_launch {
        return early(failure("LOCAL_OPERATION_CANCELLED", "launch"));
    }
    let mut worker = match Worker::try_start_configured(lang, directory, launch).await {
        Ok(worker) => worker,
        Err(_) => return early(failure("LOCAL_WORKER_START_FAILED", "launch")),
    };
    // No identity and no provider. The fixed internal time is not a simulated
    // application clock: operation read cannot use host ctx or deployment facts.
    let caller = Caller { actor_id: None, now: "1970-01-01T00:00:00Z".into() };
    let result = if tokio::time::Instant::now() >= expires {
        Err(failure("WIRE.DEADLINE_EXCEEDED", "launch"))
    } else {
        tokio::select! {
            biased;
            _ = &mut cancel => Err(failure("LOCAL_OPERATION_CANCELLED", "invoke")),
            value = tokio::time::timeout_at(expires, async {
                match invocation {
                    LocalInvocation::Read => invoke_operation(&mut worker, facts, name, input, &caller, wire).await,
                    LocalInvocation::Stream(sink) => invoke_stream(&mut worker, facts, name, input, &caller, wire, sink, None).await
                        .map(|stream| json!({"output":stream.output,"chunks":stream.chunks,"bytes":stream.bytes})),
                }
            }) => match value {
                Ok(Ok(output)) => Ok(output),
                Ok(Err(error)) => Err(LocalOperationFailure { code: error.code, stage: "invoke", application: super::job_rejection(&error) }),
                Err(_) => Err(failure("WIRE.DEADLINE_EXCEEDED", "invoke")),
            },
        }
    };
    // One physical cleanup boundary for success, rejection, timeout and
    // cancellation. Existing stop_checked owns the process tree and cgroup.
    // Never emit an output before cleanup is confirmed; do not return a
    // late success when the declared deadline included cleanup.
    let cleaned = worker.stop_checked().await.is_ok();
    let already_cancelled = result.as_ref().err().is_some_and(|error| error.code == "LOCAL_OPERATION_CANCELLED");
    let cancelled_during_cleanup = if already_cancelled { false } else { tokio::select! { biased; _ = &mut cancel => true, _ = std::future::ready(()) => false } };
    let result = if !cleaned {
        Err(failure("LOCAL_WORKER_CLEANUP_UNCONFIRMED", "cleanup"))
    } else if cancelled_during_cleanup {
        Err(failure("LOCAL_OPERATION_CANCELLED", "cleanup"))
    } else if !already_cancelled && tokio::time::Instant::now() >= expires {
        Err(failure("WIRE.DEADLINE_EXCEEDED", "cleanup"))
    } else {
        result
    };
    LocalOperationReceipt { result, worker_started: true, cleanup_confirmed: Some(cleaned) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spike_v1_fixture::{load_str, Form};

    fn facts(allow: &str) -> Value {
        load_str(&format!(r#"
actor principal
operation read sample {{
  input {{ text: Text(1..3) }}
  output {{ length: Int }}
  allow {allow}
  effect none
  deadline 2s
  implementation "compute.sample"
}}
"#), Form::A).unwrap().execution
    }

    #[test]
    fn admission_requires_true_literal_and_existing_typed_contract() {
        let valid = facts("true");
        assert_eq!(validate_local_operation(&valid, "sample", &json!({"text":"가😀A"}), IdWire::DecimalString), Ok(Duration::from_secs(2)));
        for denied in ["false", "actor != null", "true and true"] {
            assert_eq!(validate_local_operation(&facts(denied), "sample", &json!({"text":"a"}), IdWire::DecimalString).unwrap_err().code, "LOCAL_POLICY_UNSUPPORTED");
        }
        for bad in [json!({}), json!({"text":"abcd"}), json!({"text":null}), json!({"text":"a","other":1})] {
            assert_eq!(validate_local_operation(&valid, "sample", &bad, IdWire::DecimalString).unwrap_err().code, "WIRE.BAD_VALUE");
        }
        for (field, value) in [("kind",json!("job")),("effect",json!("managed")),("access",json!({"read.Item":true})),("implementation",json!("")),("nativePlan",json!({})),("deadlineMs",json!(30001))] {
            let mut modified = valid.clone();
            modified["operations"]["sample"][field] = value;
            assert_eq!(validate_local_operation(&modified, "sample", &json!({"text":"a"}), IdWire::DecimalString).unwrap_err().code, "LOCAL_OPERATION_UNSUPPORTED");
        }
    }

    #[tokio::test]
    #[ignore = "requires actual automatic OS worker isolation and both Node/Python"]
    async fn cancellation_waits_for_actual_isolated_worker_cleanup() {
        static NEXT:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture { fn drop(&mut self) { let _=std::fs::remove_dir_all(&self.0); } }
        let root=Fixture(std::env::temp_dir().join(format!("aip-local-cancel-{}-{}",std::process::id(),NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed))));
        std::fs::create_dir(&root.0).unwrap();
        std::fs::write(root.0.join("compute.mjs"),"export async function sample(){await new Promise(r=>setTimeout(r,750));return {length:1};}").unwrap();
        std::fs::write(root.0.join("compute.py"),"import asyncio\nasync def sample(input,ctx):\n    await asyncio.sleep(0.75)\n    return {'length':1}\n").unwrap();
        let valid=facts("true");
        let input=json!({"text":"a"});
        for lang in [Lang::Node,Lang::Python] {
            // First genuine success rules out unavailable/broken sandbox.
            let receipt=run_local_operation(lang,root.0.to_str().unwrap(),&valid,"sample",&input,IdWire::DecimalString,std::future::pending()).await;
            assert_eq!(receipt.result.unwrap(),json!({"length":1}));
            assert_eq!(receipt.cleanup_confirmed,Some(true));
            let receipt=run_local_operation(lang,root.0.to_str().unwrap(),&valid,"sample",&input,IdWire::DecimalString,tokio::time::sleep(Duration::from_millis(250))).await;
            assert_eq!(receipt.result.unwrap_err().code,"LOCAL_OPERATION_CANCELLED");
            assert!(receipt.worker_started);
            assert_eq!(receipt.cleanup_confirmed,Some(true));
        }
    }

    #[tokio::test]
    async fn prelaunch_cancel_or_invalid_does_not_require_even_a_runtime_or_directory() {
        let valid = facts("true");
        let absent = "/nonexistent-aip-local-worker-path";
        let receipt = run_local_operation(Lang::Node, absent, &valid, "sample", &json!({"text":"a"}), IdWire::SafeNumber, std::future::ready(())).await;
        assert_eq!(receipt.result.unwrap_err().code, "LOCAL_OPERATION_CANCELLED");
        assert!(!receipt.worker_started && receipt.cleanup_confirmed.is_none());
        let receipt = run_local_operation(Lang::Python, absent, &valid, "sample", &json!({}), IdWire::SafeNumber, std::future::pending()).await;
        assert_eq!(receipt.result.unwrap_err().code, "WIRE.BAD_VALUE");
        assert!(!receipt.worker_started && receipt.cleanup_confirmed.is_none());
    }
}
