#![allow(clippy::unwrap_used, clippy::expect_used)]
//! Neutral developer-only operation fixture. The first test is portable and
//! proves refusal before any launch. The second requires actual Auto isolation
//! and both runtimes; never substitute an unsandboxed worker to pass it.
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT: AtomicU64 = AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("aip-local-operation-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let file = self.0.join(name);
        std::fs::write(&file, content).unwrap();
        file
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn definition(policy: &str) -> String {
    format!(
        r#"
actor principal
operation read measure {{
  input {{ text: Text(1..4) }}
  output {{ length: Int; fresh: Bool; secretAbsent: Bool }}
  allow {policy}
  effect none
  deadline 4s
  implementation "compute.measure"
}}
operation read caught {{
  input {{}}
  output {{ length: Int }}
  allow true
  effect none
  deadline 4s
  implementation "compute.caught"
}}
operation read wrongOutput {{
  input {{}}
  output {{ length: Int }}
  allow true
  effect none
  deadline 4s
  implementation "compute.wrong_output"
}}
operation read refused {{
  input {{}}
  output {{ length: Int }}
  allow true
  effect none
  deadline 4s
  implementation "compute.refused"
}}
operation read slow {{
  input {{}}
  output {{ length: Int }}
  allow true
  effect none
  deadline 500ms
  implementation "compute.slow"
}}
"#
    )
}
fn run(fixture: &Fixture, operation: &str, lang: &str, mode: &str, input: &std::path::Path) -> (bool, Value) {
    let out = Command::new(env!("CARGO_BIN_EXE_aip"))
        .args(["service", "local-operation"])
        .arg(fixture.0.join("app.aip"))
        .arg(operation)
        .arg("--extensions")
        .arg(fixture.0.join("ext"))
        .args(["--language", lang, mode])
        .arg(input)
        .env("AIP_DATABASE_URL", "invalid://ordinary-test-no-database")
        .env("AIP_LOCAL_PRIVATE_MARKER", "not-visible-to-worker")
        .output()
        .expect("run local developer CLI");
    let success = out.status.success();
    let bytes = if success { &out.stdout } else { &out.stderr };
    let result: Value = serde_json::from_slice(bytes).unwrap_or_else(|e| panic!("invalid local report {e}: {}", String::from_utf8_lossy(bytes)));
    assert_eq!(result["schema"], "aip-local-operation/1", "{result}");
    assert_eq!(result["database"], false);
    assert_eq!(result["provider"], false);
    assert_eq!(result["authorization"], "not-deployment");
    (success, result)
}

#[test]
fn local_cli_refuses_conditional_policy_and_bad_input_before_launch() {
    let f = Fixture::new();
    let input = f.write("input.json", r#"{"text":"a"}"#);
    f.write("app.aip", definition("actor != null"));
    let (ok, r) = run(&f, "measure", "node", "--input", &input);
    assert!(!ok);
    assert_eq!(r["result"]["code"], "LOCAL_POLICY_UNSUPPORTED");
    assert_eq!(r["result"]["workerStarted"], false);
    f.write("app.aip", definition("true"));
    let input = f.write("input.json", r#"{"text":"too long for declaration"}"#);
    let (ok, r) = run(&f, "measure", "python", "--input", &input);
    assert!(!ok);
    assert_eq!(r["result"]["code"], "WIRE.BAD_VALUE");
    assert_eq!(r["result"]["workerStarted"], false);
    let (ok, r) = run(&f, "missing", "node", "--input", &input);
    assert!(!ok);
    assert_eq!(r["result"]["code"], "WIRE.NOT_EXPOSED");
    assert_eq!(r["result"]["workerStarted"], false);
    for raw in [r#"{"text":"a","text":"abcd"}"#, r#"{"text":"a","\u0074ext":"b"}"#] {
        let dup = f.write("input.json", raw);
        let (ok, r) = run(&f, "measure", "node", "--input", &dup);
        assert!(!ok);
        assert_eq!(r["code"], "LOCAL_INPUT_JSON_INVALID");
    }
    let dup = f.write("dups.json", r#"[{"input":{},"expect":{"code":"WIRE.BAD_VALUE","\u0063ode":"WIRE.OUTPUT_INVALID"}}]"#);
    let (ok, r) = run(&f, "measure", "node", "--cases", &dup);
    assert!(!ok);
    assert_eq!(r["code"], "LOCAL_INPUT_JSON_INVALID");
    let cases = f.write("cases.json", r#"[{"input":{},"expect":{"code":"LOCAL_WORKER_START_FAILED"}}]"#);
    let (ok, r) = run(&f, "measure", "node", "--cases", &cases);
    assert!(!ok);
    assert_eq!(r["code"], "LOCAL_CASES_INVALID");
}

#[test]
#[ignore = "requires actual OS Auto worker isolation, Node and Python; run this gate explicitly on a supported host"]
fn actual_local_cli_isolated_fresh_worker_contract_both_languages() {
    let f = Fixture::new();
    f.write("app.aip", definition("true"));
    std::fs::create_dir(f.0.join("ext")).unwrap();
    f.write("ext/compute.mjs",r#"
let visits=0;
export function measure(input,ctx) { visits++; return {length:[...input.text].length,fresh:visits===1&&ctx.actor===null,secretAbsent:process.env.AIP_LOCAL_PRIVATE_MARKER===undefined}; }
export async function caught(input,ctx) {try {await ctx.data.aggregate("Hidden","total",{});}catch{} return {length:1};}
export function wrong_output(){return {length:"wrong"};}
export function refused(input,ctx){throw ctx.reject("NOT_READY","Not ready");}
export async function slow(){await new Promise(r=>setTimeout(r,2000));return {length:1};}
"#);
    f.write(
        "ext/compute.py",
        r#"
import asyncio, os
visits = 0
async def measure(input,ctx):
    global visits
    visits += 1
    return {"length":len(input["text"]),"fresh":visits==1 and ctx.actor is None,"secretAbsent":"AIP_LOCAL_PRIVATE_MARKER" not in os.environ}
async def caught(input,ctx):
    try:
        await ctx.data.aggregate("Hidden","total",{})
    except Exception:
        pass
    return {"length":1}
def wrong_output(input,ctx):
    return {"length":"wrong"}
def refused(input,ctx):
    raise ctx.reject("NOT_READY","Not ready")
async def slow(input,ctx):
    await asyncio.sleep(2)
    return {"length":1}
"#,
    );
    let case = f.write(
        "cases.json",
        json!([
            {"input":{"text":"가😀A"},"expect":{"output":{"length":3,"fresh":true,"secretAbsent":true}}},
            {"input":{"text":""},"expect":{"code":"WIRE.BAD_VALUE"}},
            {"input":{"text":"한"},"expect":{"output":{"length":1,"fresh":true,"secretAbsent":true}}}
        ])
        .to_string(),
    );
    let empty = f.write("empty.json", "{}");
    let refusals=f.write("refusals.json",r#"[{"input":{},"expect":{"code":"WIRE.EXTENSION_REJECTED","appCode":"NOT_READY"}},{"input":{},"expect":{"code":"WIRE.EXTENSION_REJECTED","appCode":"WRONG"}},{"input":{},"expect":{"code":"WIRE.EXTENSION_REJECTED"}}]"#);
    for lang in ["node", "python"] {
        let (ok, r) = run(&f, "measure", lang, "--cases", &case);
        assert!(ok, "actual Auto must run; no Isolation::None fallback: {lang}: {r}");
        assert_eq!(r["result"]["passed"], 3);
        assert_eq!(r["result"]["notRun"], 0);
        for index in [0, 2] {
            assert_eq!(r["result"]["cases"][index]["actual"]["cleanupConfirmed"], true);
        }
        assert_eq!(r["result"]["cases"][1]["actual"]["workerStarted"], false);
        let (ok, r) = run(&f, "refused", lang, "--cases", &refusals);
        assert!(!ok);
        assert_eq!(r["result"]["passed"], 2);
        assert_eq!(r["result"]["completed"], 3);
        assert_eq!(r["result"]["cases"][0]["actual"]["appCode"], "NOT_READY");
        assert_eq!(r["result"]["cases"][1]["passed"], false);
        assert_eq!(r["result"]["cases"][2]["passed"], true);
        for (operation, code) in [("caught", "WIRE.ACCESS_NOT_DECLARED"), ("wrongOutput", "WIRE.OUTPUT_INVALID"), ("slow", "WIRE.DEADLINE_EXCEEDED")]
        {
            let (ok, r) = run(&f, operation, lang, "--input", &empty);
            assert!(!ok, "{lang} {operation}: {r}");
            assert_eq!(r["result"]["code"], code, "{lang} {operation}: {r}");
            assert_eq!(r["result"]["workerStarted"], true);
            assert_eq!(r["result"]["cleanupConfirmed"], true);
        }
    }
}
