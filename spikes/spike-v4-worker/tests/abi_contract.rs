//! FINAL-13: the frames the host really writes (`invoke`, `reply`) against spec/extension-abi.frames.json, and the budget and grant
//! rules of a managed job on the official workers. No database: a job host is a few lines of test code. The worker-written frames
//! (`call`, `done`) and the `ctx` surface are checked by `tests/python_frame_limit.py` (ExtensionAbiContractTest).
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::plan::{Caller, Reject};
use spike_v4_worker::{invoke_job, invoke_operation, Isolation, JobHost, Lang, Worker, WorkerLaunchConfig, EXTENSION_ABI};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(label: &str) -> Dir {
    let path = std::env::temp_dir().join(format!("aip-abi-{label}-{}-{}", std::process::id(), NEXT_TEMP.fetch_add(1, Ordering::Relaxed)));
    fs::create_dir(&path).unwrap();
    Dir(path)
}

fn schema() -> Value {
    serde_json::from_str(include_str!("../../../spec/extension-abi.frames.json")).expect("spec/extension-abi.frames.json is valid JSON")
}

fn field_ok(value: &Value, kind: &str) -> bool {
    match kind {
        "uint" => value.as_u64().is_some(),
        "string" => value.is_string(),
        "object" => value.is_object(),
        "bool" => value.is_boolean(),
        "any" => true,
        _ => kind.strip_prefix("const:").is_some_and(|text| value == text),
    }
}

/// Reasons `frame` does not match one entry of the schema (empty when it does).
fn violations(frame: &Value, spec: &Value) -> Vec<String> {
    let Some(object) = frame.as_object() else { return vec!["not an object".into()] };
    let mut out = Vec::new();
    for (field, kind) in spec["required"].as_object().unwrap() {
        match object.get(field) {
            None => out.push(format!("missing {field}")),
            Some(value) if !field_ok(value, kind.as_str().unwrap()) => out.push(format!("{field} is not {kind}")),
            Some(_) => {}
        }
    }
    for (field, kind) in spec["optional"].as_object().into_iter().flatten() {
        if object.get(field).is_some_and(|value| !field_ok(value, kind.as_str().unwrap())) {
            out.push(format!("{field} is not {kind}"));
        }
    }
    if let Some(groups) = spec["oneOf"].as_array() {
        let present = groups.iter().filter(|group| group.as_array().unwrap().iter().all(|k| object.contains_key(k.as_str().unwrap()))).count();
        if present != 1 {
            out.push(format!("exactly one of {groups:?} must be present"));
        }
    }
    if spec["closed"] == true {
        let known = |key: &str| spec["required"].get(key).is_some() || spec["optional"].get(key).is_some();
        out.extend(object.keys().filter(|key| !known(key)).map(|key| format!("unexpected field {key}")));
    }
    if let (Some(error_spec), Some(error)) = (spec.get("error"), object.get("error").filter(|e| e.is_object())) {
        out.extend(violations(error, &json!({"closed": false, "required": error_spec["required"], "optional": error_spec["optional"]})));
    }
    out
}

struct RecordingHost;
impl JobHost for RecordingHost {
    fn call<'a>(
        &'a mut self,
        _: &'a str,
        _: &'a str,
        input: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Reject>> + Send + 'a>> {
        Box::pin(async move {
            if input["key"] == "refuse" {
                Err(Reject { code: "WIRE.CONFLICT", msg: "host refusal".into() })
            } else {
                Ok(json!({"status": 200}))
            }
        })
    }
    fn job(&self) -> Value {
        json!({"id": "run-1", "attempt": 2})
    }
}

const SOURCE: &str = "actor principal\n\
operation read plain { input { text: Text } output { value: Text } allow actor != null effect none deadline 3s implementation \"capture.run\" }\n\
operation job managed { input { text: Text } output { value: Text } allow actor != null effect managed access http.echo deadline 3s implementation \"capture.run\" }\n\
operation job flood { input { text: Text } output { value: Text } allow actor != null effect managed access http.echo deadline 20s implementation \"budget.flood\" }\n\
operation job denied { input { text: Text } output { value: Text } allow actor != null effect managed access http.echo deadline 5s implementation \"budget.denied\" }\n";

fn caller() -> Caller {
    Caller { actor_id: Some(1), now: "2026-12-27T00:00:00Z".into() }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_frames_the_host_writes_match_the_documented_schema() {
    let schema = schema();
    assert_eq!(schema["abi"], json!(EXTENSION_ABI), "the schema documents the ABI major the workers implement");
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/frame-capture-runtime.py");
    let mut frames: Vec<Value> = Vec::new();
    for job in [false, true] {
        let dir = temp_dir("capture");
        let log = dir.0.join("frames.log");
        let environment = HashMap::from([("AIP_FRAME_LOG".to_string(), log.to_string_lossy().into_owned())]);
        let config = WorkerLaunchConfig {
            isolation: Isolation::None,
            runtime_executable: Some(fixture.clone()),
            environment,
            ..WorkerLaunchConfig::default()
        };
        let mut worker = Worker::try_start_configured(Lang::Python, dir.0.to_str().unwrap(), config).await.expect("fake runtime starts");
        let output = if job {
            invoke_job(&mut worker, &facts, "managed", &json!({"text": "a"}), &caller(), IdWire::Legacy, &mut RecordingHost).await
        } else {
            invoke_operation(&mut worker, &facts, "plain", &json!({"text": "a"}), &caller(), IdWire::Legacy).await
        };
        assert_eq!(output.unwrap(), json!({"value": "x"}));
        worker.stop().await;
        frames.extend(fs::read_to_string(&log).unwrap().lines().map(|line| serde_json::from_str::<Value>(line).unwrap()));
    }
    let kinds: Vec<&str> = frames.iter().map(|f| f["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["invoke", "invoke", "reply", "reply"], "an operation sends one invoke; a job one invoke and one reply per call");
    for frame in &frames {
        let kind = frame["type"].as_str().unwrap();
        assert_eq!(violations(frame, &schema["frames"][kind]), Vec::<String>::new(), "{frame}");
        assert_eq!(schema["frames"][kind]["direction"], "host->worker");
    }
    assert!(frames[0].get("job").is_none(), "an operation invoke has no job field");
    assert_eq!(frames[1]["job"], json!({"id": "run-1", "attempt": 2}));
    assert_eq!(frames[2]["value"], json!({"status": 200}));
    assert_eq!(frames[3]["error"], json!({"code": "WIRE.CONFLICT"}), "a host refusal reaches the worker as a code only, never the message");
    assert!(frames[3].get("value").is_none());
    // The schema rejects what it must.
    assert!(!violations(&json!({"type": "reply", "call": 1}), &schema["frames"]["reply"]).is_empty());
    assert!(!violations(&json!({"type": "reply", "call": 1, "value": 1, "error": {"code": "x"}}), &schema["frames"]["reply"]).is_empty());
    assert!(!violations(&json!({"type": "invoke", "invoke": "1", "impl": "a.b", "input": {}, "token": "t"}), &schema["frames"]["invoke"]).is_empty());
}

const BUDGET: &[(Lang, &str, &str)] = &[
    (
        Lang::Node,
        "budget.mjs",
        "export async function flood(input, ctx) {\n  let sent = 0;\n  for (let i = 0; i < 100; i++) {\n    try { await ctx.http.call('echo', { i }, `k${i}`); sent++; } catch (e) { return { value: `caught-${e.code}-${sent}` }; }\n  }\n  return { value: 'all' };\n}\n\
         export async function denied(input, ctx) {\n  try { await ctx.http.call('other', {}, 'k'); } catch (e) { return { value: `caught-${e.code}` }; }\n  return { value: 'allowed' };\n}\n",
    ),
    (
        Lang::Python,
        "budget.py",
        "async def flood(input, ctx):\n    sent = 0\n    for i in range(100):\n        try:\n            await ctx.http.call('echo', {'i': i}, f'k{i}')\n            sent += 1\n        except Exception as e:\n            return {'value': f'caught-{e.code}-{sent}'}\n    return {'value': 'all'}\n\n\
         async def denied(input, ctx):\n    try:\n        await ctx.http.call('other', {}, 'k')\n    except Exception as e:\n        return {'value': f'caught-{e.code}'}\n    return {'value': 'allowed'}\n",
    ),
];

struct Counting(usize);
impl JobHost for Counting {
    fn call<'a>(
        &'a mut self,
        _: &'a str,
        _: &'a str,
        _: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Reject>> + Send + 'a>> {
        self.0 += 1;
        Box::pin(async { Ok(json!({"status": 200})) })
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_job_cannot_catch_its_way_past_the_call_budget_or_a_missing_grant() {
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    for &(lang, file, source) in BUDGET {
        let dir = temp_dir("budget");
        fs::write(dir.0.join(file), source).unwrap();
        // The 65th call is refused by the host and ends the run, although the extension catches the error it sees.
        let mut worker = Worker::start(lang, dir.0.to_str().unwrap()).await;
        let mut host = Counting(0);
        let error = invoke_job(&mut worker, &facts, "flood", &json!({"text": "a"}), &caller(), IdWire::Legacy, &mut host).await.unwrap_err();
        assert_eq!(error.code, "WIRE.COST_EXCEEDED", "{lang:?}");
        assert_eq!(host.0, 64, "{lang:?}: exactly the budgeted number of calls reached the host");
        worker.stop().await;
        // A capability the job did not declare is refused before the host sees it, and catching the error does not undo the refusal.
        let mut worker = Worker::start(lang, dir.0.to_str().unwrap()).await;
        let mut host = Counting(0);
        let error = invoke_job(&mut worker, &facts, "denied", &json!({"text": "a"}), &caller(), IdWire::Legacy, &mut host).await.unwrap_err();
        assert_eq!(error.code, "WIRE.ACCESS_NOT_DECLARED", "{lang:?}");
        assert_eq!(host.0, 0, "{lang:?}");
        worker.stop().await;
    }
}
