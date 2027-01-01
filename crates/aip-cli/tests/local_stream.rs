#![allow(clippy::unwrap_used,clippy::expect_used)]
use serde_json::{json,Value};
use std::{path::{Path,PathBuf},process::Command,sync::atomic::{AtomicU64,Ordering}};
static NEXT:AtomicU64=AtomicU64::new(0);
struct Fixture(PathBuf);
impl Fixture{
    fn new()->Self{let path=std::env::temp_dir().join(format!("aip-local-stream-{}-{}",std::process::id(),NEXT.fetch_add(1,Ordering::Relaxed)));std::fs::create_dir_all(&path).unwrap();Self(path)}
    fn write(&self,name:&str,text:impl AsRef<[u8]>)->PathBuf{let path=self.0.join(name);std::fs::write(&path,text).unwrap();path}
}
impl Drop for Fixture{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
fn declaration(name:&str,allow:&str,effect:&str,limits:&str,implementation:&str)->String{
    format!(r#"
operation stream {name} {{
  input {{ text: Text(1..5); n: Int(0..5) }}
  chunk {{ text: Text }}
  output {{ count: Int; fresh: Bool }}
  allow {allow}
  {effect}
  {limits}
  implementation "compute.{implementation}"
}}
"#)
}
fn definition()->String{
    let mut source="actor principal\n".to_owned();
    for (name,allow,effect,limits,implementation) in [
        ("echo","true","effect none","deadline 4s\n maxChunks 4\n maxBytes 1000","echo"),
        ("limited","true","effect none","deadline 4s\n maxChunks 2\n maxBytes 1000","echo"),
        ("byteLimited","true","effect none","deadline 4s\n maxChunks 4\n maxBytes 20","echo"),
        ("wrongChunk","true","effect none","deadline 4s\n maxChunks 4\n maxBytes 1000","wrong_chunk"),
        ("wrongOutput","true","effect none","deadline 4s\n maxChunks 4\n maxBytes 1000","wrong_output"),
        ("refused","true","effect none","deadline 4s\n maxChunks 4\n maxBytes 1000","refused"),
        ("denied","true","effect none","deadline 4s\n maxChunks 4\n maxBytes 1000","denied"),
        ("slow","true","effect none","deadline 2s\n maxChunks 4\n maxBytes 1000","slow"),
        ("policy","actor != null","effect none","deadline 4s\n maxChunks 4\n maxBytes 1000","echo"),
        ("managed","true","access http.provider\n effect managed","deadline 4s\n maxChunks 4\n maxBytes 1000","echo"),
        ("oversized","true","effect none","deadline 4s\n maxChunks 2049\n maxBytes 1000","echo"),
    ]{source.push_str(&declaration(name,allow,effect,limits,implementation));}
    source
}
fn run(f:&Fixture,op:&str,lang:&str,mode:&str,input:&Path)->(bool,Value){
    let out=Command::new(env!("CARGO_BIN_EXE_aip")).args(["service","local-stream"]).arg(f.0.join("app.aip")).arg(op)
        .arg("--extensions").arg(f.0.join("ext")).args(["--language",lang,mode]).arg(input)
        .env("AIP_DATABASE_URL","invalid://local-stream-no-database").env("AIP_LOCAL_PRIVATE_MARKER","not-visible-to-worker")
        .output().unwrap();
    let ok=out.status.success();let bytes=if ok{&out.stdout}else{&out.stderr};
    let result:Value=serde_json::from_slice(bytes).unwrap_or_else(|e|panic!("{e}: {}",String::from_utf8_lossy(bytes)));
    assert_eq!(result["schema"],"aip-local-stream/1","{result}");assert_eq!(result["database"],false);assert_eq!(result["provider"],false);assert_eq!(result["authorization"],"not-deployment");
    (ok,result)
}
#[test]
fn local_stream_admission_rejects_managed_policy_and_ambiguous_cases_without_worker(){
    let f=Fixture::new();f.write("app.aip",definition());let input=f.write("input.json",r#"{"text":"a","n":1}"#);
    for (op,code) in [("policy","LOCAL_POLICY_UNSUPPORTED"),("managed","LOCAL_OPERATION_UNSUPPORTED"),("oversized","LOCAL_STREAM_CAPTURE_BUDGET_UNSUPPORTED")]{
        let(ok,r)=run(&f,op,"node","--input",&input);assert!(!ok);assert_eq!(r["result"]["code"],code,"{op}: {r}");assert_eq!(r["result"]["workerStarted"],false);assert_eq!(r["result"]["chunks"],json!([]));
    }
    let duplicate=f.write("duplicate.json",r#"[{"input":{},"expect":{"chunks":[],"code":"WIRE.BAD_VALUE","\u0063ode":"WIRE.STREAM_LIMIT"}}]"#);
    let(ok,r)=run(&f,"echo","python","--cases",&duplicate);assert!(!ok);assert_eq!(r["code"],"LOCAL_INPUT_JSON_INVALID");
    let cases=f.write("cases.json",r#"[{"input":{},"expect":{"chunks":[],"code":"WIRE.WORKER_FAILED"}}]"#);
    let(ok,r)=run(&f,"echo","python","--cases",&cases);assert!(!ok);assert_eq!(r["code"],"LOCAL_STREAM_CASES_INVALID");
}

#[test]
#[ignore="requires actual automatic OS isolation and both runtimes; no unsandboxed fallback"]
fn actual_local_stream_captures_order_prefix_limits_and_terminal_both_languages(){
    let f=Fixture::new();f.write("app.aip",definition());std::fs::create_dir(f.0.join("ext")).unwrap();
    f.write("ext/compute.mjs",r#"
let visits=0;
export async function echo(input,ctx){visits++;for(let i=0;i<input.n;i++)await ctx.stream.emit({text:input.text+i});return {count:input.n,fresh:visits===1&&ctx.actor===null&&process.env.AIP_LOCAL_PRIVATE_MARKER===undefined};}
export async function wrong_chunk(input,ctx){await ctx.stream.emit({text:"before"});try{await ctx.stream.emit({text:1});}catch{}return {count:1,fresh:true};}
export async function wrong_output(input,ctx){await ctx.stream.emit({text:"before"});return {count:"wrong",fresh:true};}
export async function refused(input,ctx){await ctx.stream.emit({text:"before"});throw ctx.reject("NOT_READY","Not ready");}
export async function denied(input,ctx){await ctx.stream.emit({text:"before"});try{await ctx.data.aggregate("Hidden","total",{});}catch{}return {count:1,fresh:true};}
export async function slow(input,ctx){await ctx.stream.emit({text:"before"});await new Promise(r=>setTimeout(r,4000));return {count:1,fresh:true};}
"#);
    f.write("ext/compute.py",r#"
import asyncio, os
visits=0
async def echo(input,ctx):
    global visits
    visits+=1
    for i in range(input["n"]):
        await ctx.stream.emit({"text":input["text"]+str(i)})
    return {"count":input["n"],"fresh":visits==1 and ctx.actor is None and "AIP_LOCAL_PRIVATE_MARKER" not in os.environ}
async def wrong_chunk(input,ctx):
    await ctx.stream.emit({"text":"before"})
    try:
        await ctx.stream.emit({"text":1})
    except Exception:
        pass
    return {"count":1,"fresh":True}
async def wrong_output(input,ctx):
    await ctx.stream.emit({"text":"before"})
    return {"count":"wrong","fresh":True}
async def refused(input,ctx):
    await ctx.stream.emit({"text":"before"})
    raise ctx.reject("NOT_READY","Not ready")
async def denied(input,ctx):
    await ctx.stream.emit({"text":"before"})
    try:
        await ctx.data.aggregate("Hidden","total",{})
    except Exception:
        pass
    return {"count":1,"fresh":True}
async def slow(input,ctx):
    await ctx.stream.emit({"text":"before"})
    await asyncio.sleep(4)
    return {"count":1,"fresh":True}
"#);
    let input=f.write("input.json",r#"{"text":"가😀","n":3}"#);
    let cases=f.write("cases.json",json!([
        {"input":{"text":"가😀","n":2},"expect":{"chunks":[{"text":"가😀0"},{"text":"가😀1"}],"output":{"count":2,"fresh":true}}},
        {"input":{},"expect":{"chunks":[],"code":"WIRE.BAD_VALUE"}},
        {"input":{"text":"A","n":1},"expect":{"chunks":[{"text":"A0"}],"output":{"count":1,"fresh":true}}}
    ]).to_string());
    let limit=f.write("limit.json",json!([{"input":{"text":"가😀","n":3},"expect":{"chunks":[{"text":"가😀0"},{"text":"가😀1"}],"code":"WIRE.STREAM_LIMIT"}}]).to_string());
    let reject=f.write("reject.json",json!([{"input":{"text":"a","n":1},"expect":{"chunks":[{"text":"before"}],"code":"WIRE.EXTENSION_REJECTED","appCode":"NOT_READY"}}]).to_string());
    for lang in ["node","python"]{
        let(ok,r)=run(&f,"echo",lang,"--cases",&cases);assert!(ok,"{lang}: {r}");assert_eq!(r["result"]["passed"],3);
        let(ok,r)=run(&f,"limited",lang,"--cases",&limit);assert!(ok,"{lang}: {r}");assert_eq!(r["result"]["cases"][0]["actual"]["chunkCount"],2);
        let(ok,r)=run(&f,"byteLimited",lang,"--input",&input);assert!(!ok);assert_eq!(r["result"]["code"],"WIRE.STREAM_LIMIT");assert_eq!(r["result"]["chunks"],json!([{"text":"가😀0"}]));
        let(ok,r)=run(&f,"refused",lang,"--cases",&reject);assert!(ok,"{lang}: {r}");assert_eq!(r["result"]["cases"][0]["actual"]["appCode"],"NOT_READY");
        for(op,code)in[("wrongChunk","WIRE.STREAM_CHUNK_INVALID"),("wrongOutput","WIRE.OUTPUT_INVALID"),("denied","WIRE.ACCESS_NOT_DECLARED"),("slow","WIRE.DEADLINE_EXCEEDED")]{
            let(ok,r)=run(&f,op,lang,"--input",&input);assert!(!ok);assert_eq!(r["result"]["code"],code,"{op}: {r}");assert_eq!(r["result"]["chunks"],json!([{"text":"before"}]));assert_eq!(r["result"]["cleanupConfirmed"],true);
            assert!(r["result"].get("output").is_none(),"terminal output must not appear on error: {r}");
        }
    }
}
