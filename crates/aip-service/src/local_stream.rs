//! First-party developer-local capture of actual pure typed worker streams.
//! Explicitly not a served HTTP stream or provider/identity emulator.
use super::{load,local_operation::{self as local,LocalLanguage},Wire};
use serde_json::{json,Value};
use spike_v4_worker::local_stream::{run_local_stream,LocalStreamReceipt,MAX_LOCAL_STREAM_CHUNKS};
use std::path::PathBuf;

const SCHEMA:&str="aip-local-stream/1";
const MAX_CASES:usize=16;
const MAX_CASE_BUDGET_MS:u64=120_000;
const MAX_BATCH_CAPTURE_BYTES:u64=8*1024*1024;
const MAX_BATCH_CAPTURE_CHUNKS:u64=4096;
const EXPECTABLE_CODES:&[&str]=&["WIRE.BAD_VALUE","WIRE.OUTPUT_INVALID","WIRE.EXTENSION_ERROR","WIRE.EXTENSION_REJECTED","WIRE.ACCESS_NOT_DECLARED","WIRE.EXTENSION_ABI_UNSUPPORTED","WIRE.STREAM_LIMIT","WIRE.STREAM_CHUNK_INVALID"];

enum Expect { Output(Value), Code{code:String,app_code:Option<String>} }
struct Case{input:Value,chunks:Vec<Value>,expect:Expect}
fn error(code:&str,stage:&str)->Value{local::local_error(SCHEMA,code,stage)}
fn cases(value:Value)->Result<Vec<Case>,Value>{
    let invalid=||error("LOCAL_STREAM_CASES_INVALID","input");
    let list=value.as_array().filter(|list|!list.is_empty()&&list.len()<=MAX_CASES).ok_or_else(invalid)?;
    list.iter().map(|entry|{
        let fields=entry.as_object().filter(|fields|fields.len()==2).ok_or_else(invalid)?;
        let input=fields.get("input").ok_or_else(invalid)?.clone();
        let expect=fields.get("expect").and_then(Value::as_object).filter(|fields|(2..=3).contains(&fields.len())).ok_or_else(invalid)?;
        let chunks=expect.get("chunks").and_then(Value::as_array).filter(|chunks|chunks.len() as u64<=MAX_LOCAL_STREAM_CHUNKS&&chunks.iter().all(Value::is_object)).ok_or_else(invalid)?.clone();
        let expect=match(expect.get("output"),expect.get("code")){
            (Some(output),None) if expect.len()==2&&output.is_object()=>Expect::Output(output.clone()),
            (None,Some(Value::String(code))) if EXPECTABLE_CODES.contains(&code.as_str())=>{
                let app_code=if expect.len()==2{None}else{
                    Some(expect.get("appCode").and_then(Value::as_str).filter(|value|code=="WIRE.EXTENSION_REJECTED"&&local::valid_app_code(value)).ok_or_else(invalid)?.to_owned())
                };
                Expect::Code{code:code.clone(),app_code}
            }
            _=>return Err(invalid()),
        };
        Ok(Case{input,chunks,expect})
    }).collect()
}
fn document(receipt:&LocalStreamReceipt)->Value{
    let mut value=local::document(&receipt.terminal);
    value["chunks"]=json!(&receipt.chunks);
    value["chunkCount"]=json!(receipt.chunks.len());
    value["chunkBytes"]=json!(receipt.bytes);
    value["prefixDiscarded"]=json!(receipt.prefix_discarded);
    value
}
fn matches(receipt:&LocalStreamReceipt,case:&Case)->bool{
    if receipt.prefix_discarded||receipt.chunks!=case.chunks{return false}
    match(&receipt.terminal.result,&case.expect){
        (Ok(output),Expect::Output(expected))=>receipt.terminal.worker_started&&receipt.terminal.cleanup_confirmed==Some(true)&&output==expected,
        (Err(error),Expect::Code{code,app_code})=>local::wire_case_matches(&receipt.terminal,error,code,app_code.as_deref(),EXPECTABLE_CODES),
        _=>false,
    }
}
fn envelope(result:Value,ok:bool)->Value{
    json!({"schema":SCHEMA,"ok":ok,"scope":"local-worker-only","authorization":"not-deployment","database":false,"provider":false,"capture":"after-confirmed-cleanup","result":result})
}
pub(crate) struct Request{
    pub file:PathBuf,pub operation:String,pub extensions:PathBuf,pub language:LocalLanguage,pub wire:Wire,pub input:Option<PathBuf>,pub cases:Option<PathBuf>,
}
pub(crate) async fn run(request:Request)->Result<Value,Value>{
    let facts=load(&request.file,false)?.output.execution;
    let directory=request.extensions.to_str().filter(|path|!path.is_empty()).ok_or_else(||error("LOCAL_EXTENSION_DIRECTORY_INVALID","input"))?;
    let lang=request.language.worker();let wire=request.wire.id_wire();
    let cancel=async{let _=tokio::signal::ctrl_c().await;};tokio::pin!(cancel);
    match(request.input,request.cases){
        (Some(path),None)=>{
            let input=local::read_local_json(&path,SCHEMA)?;
            let receipt=run_local_stream(lang,directory,&facts,&request.operation,&input,wire,&mut cancel).await;
            let ok=receipt.terminal.result.is_ok();let report=envelope(document(&receipt),ok);
            if ok{Ok(report)}else{Err(report)}
        }
        (None,Some(path))=>{
            let list=cases(local::read_local_json(&path,SCHEMA)?)?;
            let deadline=facts["operations"][&request.operation]["deadlineMs"].as_u64().unwrap_or(0);
            if deadline.saturating_mul(list.len() as u64)>MAX_CASE_BUDGET_MS{return Err(error("LOCAL_CASE_BUDGET_EXCEEDED","admission"))}
            let stream=&facts["operations"][&request.operation];
            if stream["maxBytes"].as_u64().unwrap_or(0).saturating_mul(list.len() as u64)>MAX_BATCH_CAPTURE_BYTES || stream["maxChunks"].as_u64().unwrap_or(0).saturating_mul(list.len() as u64)>MAX_BATCH_CAPTURE_CHUNKS {
                return Err(error("LOCAL_STREAM_BATCH_CAPTURE_BUDGET_EXCEEDED","admission"));
            }
            let total=list.len();let mut reports=Vec::with_capacity(total);
            for(index,case)in list.into_iter().enumerate(){
                let receipt=run_local_stream(lang,directory,&facts,&request.operation,&case.input,wire,&mut cancel).await;
                let passed=matches(&receipt,&case);let stop=local::lifecycle_failure(&receipt.terminal)||receipt.prefix_discarded||receipt.terminal.result.as_ref().err().is_some_and(|error|error.code=="LOCAL_STREAM_CAPTURE_MISMATCH");
                reports.push(json!({"index":index,"passed":passed,"actual":document(&receipt)}));if stop{break}
            }
            let passed=reports.iter().filter(|report|report["passed"]==true).count();let completed=reports.len();let ok=passed==total&&completed==total;
            let report=envelope(json!({"cases":reports,"passed":passed,"completed":completed,"notRun":total-completed,"total":total}),ok);
            if ok{Ok(report)}else{Err(report)}
        }
        _=>Err(error("LOCAL_INPUT_CHOICE_REQUIRED","input")),
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use spike_v4_worker::local_operation::{LocalOperationFailure,LocalOperationReceipt};
    #[test]
    fn stream_expected_prefix_and_terminal_are_both_required(){
        let list=cases(json!([{"input":{},"expect":{"chunks":[{"piece":"a"}],"code":"WIRE.STREAM_LIMIT"}}])).unwrap();
        let case=&list[0];
        let mut receipt=LocalStreamReceipt{terminal:LocalOperationReceipt{
            result:Err(LocalOperationFailure{code:"WIRE.STREAM_LIMIT",stage:"invoke",application:None}),worker_started:true,cleanup_confirmed:Some(true)
        },chunks:vec![json!({"piece":"a"})],bytes:13,prefix_discarded:false};
        assert!(matches(&receipt,case));
        receipt.chunks[0]=json!({"piece":"b"});assert!(!matches(&receipt,case));
        receipt.chunks[0]=json!({"piece":"a"});receipt.terminal.cleanup_confirmed=Some(false);assert!(!matches(&receipt,case));
        for invalid in [json!([{"input":{},"expect":{"output":{}}}]),json!([{"input":{},"expect":{"chunks":[1],"output":{}}}]),json!([{"input":{},"expect":{"chunks":[],"code":"WIRE.WORKER_FAILED"}}]),json!([{"input":{},"expect":{"chunks":[],"output":{},"code":"WIRE.BAD_VALUE"}}])]{
            assert!(cases(invalid).is_err());
        }
    }
}
