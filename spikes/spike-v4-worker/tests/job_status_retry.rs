//! D-8b at the Worker boundary, with real Node and Python runtimes and a host that answers like the durable server does: a provider
//! answer with a declared status reaches the extension as the error of its `ctx.http.call` (or `ctx.jobs.run`). Left uncaught it ends
//! the attempt with that code and the provider's wait; caught, or replaced by the extension's own refusal, it is the ordinary outcome.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{
    id_wire::IdWire,
    plan::{Caller, Reject},
};
use spike_v4_worker::{invoke_job, retry_status_message, retry_status_wait_ms, JobHost, Lang, Worker};

const CODE: &str = "WIRE.INTEGRATION_RETRY_STATUS";

/// Answers every `op` in `refuse` with the retryable provider answer, and anything else with success.
struct Host {
    refuse: &'static [&'static str],
    calls: Vec<String>,
}
impl JobHost for Host {
    fn call<'a>(
        &'a mut self,
        operation: &'a str,
        name: &'a str,
        _input: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Reject>> + Send + 'a>> {
        Box::pin(async move {
            self.calls.push(format!("{operation}.{name}"));
            if self.refuse.contains(&operation) {
                return Err(Reject { code: CODE, msg: retry_status_message(Some(4_000)) });
            }
            Ok(json!({"length":7}))
        })
    }
}

#[tokio::test]
async fn a_retryable_provider_answer_ends_the_attempt_only_when_the_extension_lets_it() {
    let source = r#"actor principal
      operation job uncaught { input { text: Text } output { length: Int }
        allow actor != null effect managed access http.echo deadline 2s implementation "job.uncaught" }
      operation job caught { input { text: Text } output { length: Int }
        allow actor != null effect managed access http.echo deadline 2s implementation "job.caught" }
      operation job caughtThenRefused { input { text: Text } output { length: Int }
        allow actor != null effect managed access http.echo deadline 2s implementation "job.caughtThenRefused" }
      operation job uncaughtChild { input { text: Text } output { length: Int }
        allow actor != null effect managed access http.echo deadline 2s implementation "job.uncaught" }
      operation job parent { input { text: Text } output { length: Int }
        allow actor != null effect managed access http.echo, jobs.uncaughtChild deadline 2s implementation "job.parent" }"#;
    let facts = load_str(source, Form::A).unwrap().execution;
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-status-retry");
    let caller = Caller { actor_id: Some(1), now: "2026-10-11T00:00:00Z".into() };
    for lang in [Lang::Node, Lang::Python] {
        let run = |operation: &'static str, refuse: &'static [&'static str]| {
            let (facts, caller) = (&facts, &caller);
            async move {
                let mut worker = Worker::start(lang, dir).await;
                let mut host = Host { refuse, calls: vec![] };
                let out = invoke_job(&mut worker, facts, operation, &json!({"text":"a"}), caller, IdWire::SafeNumber, &mut host).await;
                worker.stop().await;
                (out, host.calls)
            }
        };
        // Uncaught: the attempt fails with the code and the provider's wait rides in the message.
        let (out, calls) = run("uncaught", &["http"]).await;
        let error = out.unwrap_err();
        assert_eq!((error.code, retry_status_wait_ms(&error)), (CODE, Some(4_000)), "{lang:?}: {}", error.msg);
        assert_eq!(calls, vec!["http.echo"], "{lang:?}");
        // The same wait is not a `retryLater` request, which would replace the backoff instead of raising it.
        assert_eq!(spike_v4_worker::retry_after_ms(&error), None, "{lang:?}");
        // Caught: the extension decides, the attempt succeeds.
        let (out, _) = run("caught", &["http"]).await;
        assert_eq!(out.unwrap(), json!({"length":1}), "{lang:?}");
        // Caught, then refused by the extension itself: its own refusal, never the provider's code.
        let (out, _) = run("caughtThenRefused", &["http"]).await;
        let error = out.unwrap_err();
        assert_ne!(error.code, CODE, "{lang:?}");
        assert_eq!(spike_v4_worker::write::untag(&error.msg), Some(("NOT_READY", "Not ready")), "{lang:?}");
        // A nested `ctx.jobs.run` step that answers with the code (the host reopened the child's journal) ends the parent the same way.
        let (out, calls) = run("parent", &["jobs"]).await;
        let error = out.unwrap_err();
        assert_eq!((error.code, retry_status_wait_ms(&error)), (CODE, Some(4_000)), "{lang:?}: {}", error.msg);
        assert_eq!(calls, vec!["jobs.uncaughtChild"], "{lang:?}");
    }
}
