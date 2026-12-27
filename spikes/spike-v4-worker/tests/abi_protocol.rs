//! FINAL-13: how the host reads a worker that steps outside the frame protocol (product/EXTENSION-ABI.md "worker frame protocol").
//! No database: a read operation (`effect none`, no `access`) needs none. The extension modules write frames to stdout themselves,
//! which is exactly what a buggy or newer worker would do; the official Node and Python workers are the peers in both languages.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::plan::{Caller, Reject};
use spike_v4_worker::{invoke_operation, Isolation, Lang, Worker, WorkerLimits};
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

const SOURCE: &str = "actor principal\noperation read probe {\n  input { mode: Text(1..40) }\n  output { value: Text(1..40) }\n  allow actor != null\n  effect none\n  deadline 2s\n  implementation \"p.run\"\n}\n";

fn facts() -> Value {
    load_str(SOURCE, Form::A).unwrap_or_else(|e| panic!("invalid probe definition: {e:?}")).execution
}

fn isolation() -> Isolation {
    // The Linux worker workflow sets AIP_TEST_BWRAP=1 to run the same matrix inside Bubblewrap.
    if cfg!(target_os = "linux") && std::env::var_os("AIP_TEST_BWRAP").is_some() {
        Isolation::LinuxBubblewrap
    } else if cfg!(target_os = "macos") {
        Isolation::MacNetDeny
    } else {
        Isolation::None
    }
}

/// Frame text each probe mode writes to the worker's stdout before (or instead of) returning. `{INV}` is the invoke id the host
/// assigned: a fresh worker always receives invoke 1 first.
const FRAMES: &[(&str, &str)] = &[
    ("unknown_type", r#"{"type":"telemetry","n":1}"#),
    ("untyped", r#"{"n":1}"#),
    ("typed_with_number", r#"{"type":7}"#),
    ("done_string_invoke", r#"{"type":"done","invoke":"1","output":{"value":"early"}}"#),
    ("done_future_invoke", r#"{"type":"done","invoke":99,"output":{"value":"early"}}"#),
    ("done_stale_invoke", r#"{"type":"done","invoke":0,"output":{"value":"stale"}}"#),
    ("done_extra_field", r#"{"type":"done","invoke":1,"output":{"value":"early"},"future":true}"#),
    ("done_neither", r#"{"type":"done","invoke":1}"#),
    ("done_both", r#"{"type":"done","invoke":1,"output":{"value":"early"},"error":{"code":"WIRE.CONFLICT"}}"#),
    ("done_error_unknown_code", r#"{"type":"done","invoke":1,"error":{"code":"WIRE.FROM_THE_FUTURE","message":"x"}}"#),
    ("done_error_forged_commit_unknown", r#"{"type":"done","invoke":1,"error":{"code":"WIRE.COMMIT_UNKNOWN","message":"x"}}"#),
    ("done_error_forged_retry_later", r#"{"type":"done","invoke":1,"error":{"code":"WIRE.RETRY_LATER","afterMs":1}}"#),
    ("done_error_bare_string", r#"{"type":"done","invoke":1,"error":"boom"}"#),
    ("call_without_host", r#"{"type":"call","call":1,"token":"x","op":"aggregate","name":"A.b","input":{}}"#),
];

fn module(lang: Lang) -> (&'static str, String) {
    let mut body = String::new();
    match lang {
        Lang::Node => {
            body += "import process from 'node:process';\nconst out = (text) => process.stdout.write(text + '\\n');\nconst sleep = (ms) => new Promise((r) => setTimeout(r, ms));\n";
            body += "export async function run(input, ctx) {\n  const mode = input.mode;\n  if (mode === 'baseline') return { value: 'ok' };\n";
            body += "  if (mode === 'stdout_noise') { process.stdout.write('hello from user code\\n'); return { value: 'ok' }; }\n";
            for &(name, frame) in FRAMES {
                let frame = frame.replace('\'', "\\'");
                // A frame that already finishes the invocation is followed by a pause: the host must have decided before the real done.
                body += &format!(
                    "  if (mode === '{name}') {{ out('{frame}'); await sleep({}); return {{ value: 'real' }}; }}\n",
                    if name.starts_with("done_") && name != "done_stale_invoke" { 1500 } else { 50 }
                );
            }
            body += "  throw new Error('unknown mode');\n}\n";
            ("p.mjs", body)
        }
        Lang::Python => {
            body += "import asyncio, sys\n\ndef out(text):\n    sys.stdout.buffer.write((text + '\\n').encode())\n    sys.stdout.buffer.flush()\n\nasync def run(input, ctx):\n    mode = input['mode']\n    if mode == 'baseline':\n        return {'value': 'ok'}\n";
            body += "    if mode == 'stdout_noise':\n        print('hello from user code', flush=True)\n        return {'value': 'ok'}\n";
            for &(name, frame) in FRAMES {
                let frame = frame.replace('\\', "\\\\").replace('\'', "\\'");
                let pause = if name.starts_with("done_") && name != "done_stale_invoke" { 1.5 } else { 0.05 };
                body += &format!(
                    "    if mode == '{name}':\n        out('{frame}')\n        await asyncio.sleep({pause})\n        return {{'value': 'real'}}\n"
                );
            }
            body += "    raise Exception('unknown mode')\n";
            ("p.py", body)
        }
    }
}

struct Dir(PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn extension_dir(lang: Lang) -> Dir {
    let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("aip-abi-protocol-{}-{id}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let (name, source) = module(lang);
    fs::write(path.join(name), source).unwrap();
    Dir(path)
}

async fn run_mode(lang: Lang, mode: &str) -> Result<Value, Reject> {
    let dir = extension_dir(lang);
    let facts = facts();
    let mut worker = Worker::try_start_with(lang, dir.0.to_str().unwrap(), isolation(), WorkerLimits::default()).await.expect("start worker");
    let caller = Caller { actor_id: None, now: "2026-12-27T00:00:00Z".into() };
    let result = invoke_operation(&mut worker, &facts, "probe", &json!({ "mode": mode }), &caller, IdWire::default()).await;
    worker.stop().await;
    result
}

fn label(result: &Result<Value, Reject>) -> String {
    match result {
        Ok(value) => format!("OK {value}"),
        Err(error) => error.code.to_string(),
    }
}

/// Expected outcome of each mode. `WORKER_FAILED`: the host refuses a frame it does not understand and discards the worker instead of
/// waiting for the deadline or carrying on as if the frame were absent.
fn expected(mode: &str) -> &'static str {
    match mode {
        "baseline" => r#"OK {"value":"ok"}"#,
        // User code that writes to stdout corrupts the frame channel: refused, never ignored.
        "stdout_noise" => "WIRE.WORKER_FAILED",
        // A frame type this host does not know is a worker speaking another protocol.
        "unknown_type" | "untyped" | "typed_with_number" => "WIRE.WORKER_FAILED",
        // A `done` that does not name an invocation the host started is never a result.
        "done_string_invoke" | "done_future_invoke" => "WIRE.WORKER_FAILED",
        // The only frame that may be dropped: the late `done` of an invocation that is already over (id below the current one).
        "done_stale_invoke" => r#"OK {"value":"real"}"#,
        // Fields a newer worker adds to a known frame are ignored; the known fields decide.
        "done_extra_field" => r#"OK {"value":"early"}"#,
        "done_neither" => "WIRE.OUTPUT_INVALID",
        // `error` wins over `output`.
        "done_both" => "WIRE.EXTENSION_ERROR",
        // Worker-supplied codes carry no authority: every one except the three the host defines meaning for is a plain extension error.
        "done_error_unknown_code" | "done_error_forged_commit_unknown" | "done_error_forged_retry_later" | "done_error_bare_string" => {
            "WIRE.EXTENSION_ERROR"
        }
        "call_without_host" => "WIRE.ACCESS_NOT_DECLARED",
        other => panic!("no expectation for {other}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_host_reads_every_worker_frame_strictly_in_both_languages() {
    let modes: Vec<&str> = ["baseline", "stdout_noise"].into_iter().chain(FRAMES.iter().map(|(name, _)| *name)).collect();
    let mut table = Vec::new();
    let mut failures = Vec::new();
    for lang in [Lang::Node, Lang::Python] {
        for mode in &modes {
            let actual = label(&run_mode(lang, mode).await);
            table.push(format!("{lang:?} | {mode} | {actual}"));
            if actual != expected(mode) {
                failures.push(format!("{lang:?} {mode}: expected {}, actual {actual}", expected(mode)));
            }
        }
    }
    println!("{}", table.join("\n"));
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
