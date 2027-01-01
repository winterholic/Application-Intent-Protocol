//! Developer-local, effect-none streams. The actual stream codec, typed
//! chunks, emitted sequence, byte/number limits and final output are checked
//! by invoke_stream. No StreamHost is supplied: provider access is impossible.
use super::{
    local_operation::{failure, run_local_worker, validate_local_pure, LocalInvocation, LocalOperationFailure, LocalOperationReceipt},
    validate_stream, Lang, StreamSink,
};
use serde_json::Value;
use spike_v2_read::{id_wire::IdWire, plan::Reject};
use std::{future::Future, pin::Pin, time::Duration};

/// Explicit bounded developer capture, not production stream policy. Do not
/// silently reduce a declaration: refuse a stream outside this local budget.
pub const MAX_LOCAL_STREAM_CHUNKS: u64 = 2048;
pub const MAX_LOCAL_STREAM_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_LOCAL_STREAM_DEADLINE_MS: u64 = 600_000;

#[derive(Debug)]
pub struct LocalStreamReceipt {
    pub terminal: LocalOperationReceipt,
    /// Exactly the ordered typed chunks accepted by the actual stream sink.
    /// Returned after confirmed teardown, not a real-time HTTP connection.
    pub chunks: Vec<Value>,
    pub bytes: u64,
    pub prefix_discarded: bool,
}

pub fn validate_local_stream(facts: &Value, name: &str, input: &Value, wire: IdWire) -> Result<Duration, LocalOperationFailure> {
    let budget=validate_local_pure(facts,name,"stream",MAX_LOCAL_STREAM_DEADLINE_MS)?;
    let stream=&facts["operations"][name];
    if !stream["chunk"].is_array() ||
        !stream["maxChunks"].as_u64().is_some_and(|value|(1..=MAX_LOCAL_STREAM_CHUNKS).contains(&value)) ||
        !stream["maxBytes"].as_u64().is_some_and(|value|(1..=MAX_LOCAL_STREAM_BYTES).contains(&value)) {
        return Err(failure("LOCAL_STREAM_CAPTURE_BUDGET_UNSUPPORTED","admission"));
    }
    validate_stream(facts,name,input,wire).map_err(|error|failure(error.code,"validation"))?;
    Ok(budget)
}

struct Capture {
    chunks: Vec<Value>,
    bytes: u64,
    max_chunks: u64,
    max_bytes: u64,
}
impl StreamSink for Capture {
    fn chunk<'a>(&'a mut self,seq:u64,chunk:&'a Value)->Pin<Box<dyn Future<Output=Result<(),Reject>>+Send+'a>> {
        Box::pin(async move {
            if seq != self.chunks.len() as u64 + 1 || !chunk.is_object() {
                return Err(Reject{code:"WIRE.STREAM_CHUNK_INVALID",msg:"local capture sequence or shape mismatch".into()});
            }
            let bytes=chunk.to_string().len() as u64;
            if seq>self.max_chunks || self.bytes.saturating_add(bytes)>self.max_bytes {
                return Err(Reject{code:"WIRE.STREAM_LIMIT",msg:"local capture budget exhausted".into()});
            }
            self.bytes+=bytes;
            self.chunks.push(chunk.clone());
            Ok(())
        })
    }
}

/// Run the same owned worker lifecycle as local read. No caller identity,
/// host, provider, database or alternate launch policy can be injected.
pub async fn run_local_stream(
    lang:Lang,directory:&str,facts:&Value,name:&str,input:&Value,wire:IdWire,cancel:impl Future<Output=()>,
)->LocalStreamReceipt {
    let budget=validate_local_stream(facts,name,input,wire);
    let stream=&facts["operations"][name];
    let mut capture=Capture{chunks:Vec::new(),bytes:0,max_chunks:stream["maxChunks"].as_u64().unwrap_or(0),max_bytes:stream["maxBytes"].as_u64().unwrap_or(0)};
    let mut terminal=run_local_worker(lang,directory,facts,name,input,wire,budget,LocalInvocation::Stream(&mut capture),cancel).await;
    // An actual success must reconcile the stream's own counters against the
    // separately bounded sink; return its declared terminal output unchanged.
    terminal.result=terminal.result.and_then(|value|{
        if value["chunks"].as_u64()==Some(capture.chunks.len() as u64) &&
            value["bytes"].as_u64()==Some(capture.bytes) && value["output"].is_object() {
            Ok(value["output"].clone())
        } else {Err(failure("LOCAL_STREAM_CAPTURE_MISMATCH","cleanup"))}
    });
    let prefix_discarded=terminal.cleanup_confirmed==Some(false) && !capture.chunks.is_empty();
    if terminal.cleanup_confirmed!=Some(true) {
        capture.chunks.clear();capture.bytes=0;
    }
    LocalStreamReceipt{terminal,chunks:capture.chunks,bytes:capture.bytes,prefix_discarded}
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use spike_v1_fixture::{load_str,Form};
    fn facts(allow:&str)->Value {
        let source=format!(r#"
actor principal
operation stream sample {{
 input {{ text: Text(1..5) }}
 chunk {{ piece: Text }}
 output {{ count: Int }}
 allow {allow}
 effect none
 deadline 3s
 maxChunks 3
 maxBytes 1000
 implementation "compute.sample"
}}
"#);
        load_str(&source,Form::A).unwrap().execution
    }

    #[test]
    fn stream_admission_does_not_broaden_read_or_managed_scope() {
        let valid=facts("true");let input=json!({"text":"가"});
        assert_eq!(validate_local_stream(&valid,"sample",&input,IdWire::DecimalString),Ok(Duration::from_secs(3)));
        assert_eq!(super::super::local_operation::validate_local_operation(&valid,"sample",&input,IdWire::DecimalString).unwrap_err().code,"LOCAL_OPERATION_UNSUPPORTED");
        assert_eq!(validate_local_stream(&facts("actor != null"),"sample",&input,IdWire::DecimalString).unwrap_err().code,"LOCAL_POLICY_UNSUPPORTED");
        for (key,value) in [("effect",json!("managed")),("access",json!({"http.provider":true})),("kind",json!("job"))]{
            let mut bad=valid.clone();bad["operations"]["sample"][key]=value;
            assert_eq!(validate_local_stream(&bad,"sample",&input,IdWire::DecimalString).unwrap_err().code,"LOCAL_OPERATION_UNSUPPORTED");
        }
        for (key,value) in [("maxChunks",json!(MAX_LOCAL_STREAM_CHUNKS+1)),("maxBytes",json!(MAX_LOCAL_STREAM_BYTES+1)),("chunk",Value::Null)]{
            let mut bad=valid.clone();bad["operations"]["sample"][key]=value;
            assert_eq!(validate_local_stream(&bad,"sample",&input,IdWire::DecimalString).unwrap_err().code,"LOCAL_STREAM_CAPTURE_BUDGET_UNSUPPORTED");
        }
        assert_eq!(validate_local_stream(&valid,"sample",&json!({}),IdWire::DecimalString).unwrap_err().code,"WIRE.BAD_VALUE");
    }

    #[tokio::test]
    async fn capture_refuses_out_of_order_and_byte_overflow_without_mutation(){
        let chunk=json!({"piece":"가😀"});let bytes=chunk.to_string().len() as u64;
        let mut capture=Capture{chunks:Vec::new(),bytes:0,max_chunks:2,max_bytes:bytes};
        assert_eq!(capture.chunk(2,&chunk).await.unwrap_err().code,"WIRE.STREAM_CHUNK_INVALID");
        capture.chunk(1,&chunk).await.unwrap();
        assert_eq!(capture.chunk(2,&chunk).await.unwrap_err().code,"WIRE.STREAM_LIMIT");
        assert_eq!(capture.chunks,vec![chunk]);assert_eq!(capture.bytes,bytes);
    }

    #[tokio::test]
    #[ignore="requires actual supported automatic isolation and Node/Python"]
    async fn actual_stream_cancellation_retains_only_confirmed_typed_prefix(){
        static NEXT:std::sync::atomic::AtomicU64=std::sync::atomic::AtomicU64::new(0);
        struct Fixture(std::path::PathBuf);
        impl Drop for Fixture{fn drop(&mut self){let _=std::fs::remove_dir_all(&self.0);}}
        let root=Fixture(std::env::temp_dir().join(format!("aip-local-stream-cancel-{}-{}",std::process::id(),NEXT.fetch_add(1,std::sync::atomic::Ordering::Relaxed))));
        std::fs::create_dir(&root.0).unwrap();
        std::fs::write(root.0.join("compute.mjs"),"export async function sample(input,ctx){await ctx.stream.emit({piece:'first'});if(input.text==='wait')await new Promise(r=>setTimeout(r,2500));return {count:1};}").unwrap();
        std::fs::write(root.0.join("compute.py"),"import asyncio\nasync def sample(input,ctx):\n    await ctx.stream.emit({'piece':'first'})\n    if input['text']=='wait': await asyncio.sleep(2.5)\n    return {'count':1}\n").unwrap();
        let facts=facts("true");let dir=root.0.to_str().unwrap();
        for lang in [Lang::Node,Lang::Python]{
            // A genuine positive run proves the sandbox, runtime, and stream
            // invocation are actually reachable in this test environment.
            let receipt=run_local_stream(lang,dir,&facts,"sample",&json!({"text":"go"}),IdWire::DecimalString,std::future::pending()).await;
            assert_eq!(receipt.terminal.result.unwrap(),json!({"count":1}));
            assert_eq!(receipt.chunks,vec![json!({"piece":"first"})]);assert_eq!(receipt.terminal.cleanup_confirmed,Some(true));
            let receipt=run_local_stream(lang,dir,&facts,"sample",&json!({"text":"wait"}),IdWire::DecimalString,tokio::time::sleep(Duration::from_millis(1000))).await;
            assert_eq!(receipt.terminal.result.unwrap_err().code,"LOCAL_OPERATION_CANCELLED");
            assert_eq!(receipt.terminal.cleanup_confirmed,Some(true));assert_eq!(receipt.chunks,vec![json!({"piece":"first"})]);assert!(!receipt.prefix_discarded);
        }
    }

    #[tokio::test]
    async fn prelaunch_stream_cancel_returns_no_fake_prefix(){
        let receipt=run_local_stream(Lang::Python,"/nonexistent-aip-local-stream-path",&facts("true"),"sample",&json!({"text":"a"}),IdWire::DecimalString,std::future::ready(())).await;
        assert_eq!(receipt.terminal.result.unwrap_err().code,"LOCAL_OPERATION_CANCELLED");
        assert!(!receipt.terminal.worker_started);assert!(receipt.chunks.is_empty());assert_eq!(receipt.bytes,0);
    }
}
