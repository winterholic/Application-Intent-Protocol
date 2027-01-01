//! Explicit local developer command. Never load service configuration,
//! secrets, an identity, database URL, network listener or operator provider.
use super::{load, read_bounded, Wire};
use clap::ValueEnum;
use serde_json::{json, Value};
use spike_v4_worker::{local_operation::{run_local_operation, LocalOperationReceipt}, Lang};
use std::path::PathBuf;

const SCHEMA: &str = "aip-local-operation/1";
const MAX_CASES: usize = 16;
const MAX_CASE_BUDGET_MS: u64 = 120_000;
// Only determinate function/input contract results count as an expected case.
// Deadline or worker-failed can also describe unavailable isolation/runtime;
// they remain explicit command failures, never a passing fixture.
const EXPECTABLE_CODES: &[&str] = &["WIRE.BAD_VALUE", "WIRE.OUTPUT_INVALID", "WIRE.EXTENSION_ERROR", "WIRE.EXTENSION_REJECTED", "WIRE.ACCESS_NOT_DECLARED", "WIRE.EXTENSION_ABI_UNSUPPORTED"];

#[derive(Clone, Copy, ValueEnum)]
pub enum LocalLanguage {
    Node,
    Python,
}

impl LocalLanguage {
    pub(super) fn worker(self) -> Lang {
        match self {
            Self::Node => Lang::Node,
            Self::Python => Lang::Python,
        }
    }
}

enum Expect {
    Output(Value),
    Code { code: String, app_code: Option<String> },
}

struct Case {
    input: Value,
    expect: Expect,
}

fn error(code: &str, stage: &str) -> Value {
    local_error(SCHEMA,code,stage)
}
pub(super) fn valid_app_code(value:&str)->bool {
    (1..=48).contains(&value.len()) && value.as_bytes()[0].is_ascii_uppercase() && value.bytes().all(|byte|byte.is_ascii_uppercase()||byte.is_ascii_digit()||byte==b'_')
}
pub(super) fn local_error(schema:&str,code:&str,stage:&str)->Value {
    json!({"schema":schema,"ok":false,"scope":"local-worker-only","code":code,"stage":stage,"authorization":"not-deployment","database":false,"provider":false})
}
pub(super) fn read_local_json(path:&std::path::Path,schema:&str)->Result<Value,Value>{
    let source=read_bounded(path,super::SOURCE_BYTES,"LOCAL_INPUT_IO")?;
    super::config_json::require_unique_keys(&source).map_err(|_|local_error(schema,"LOCAL_INPUT_JSON_INVALID","input"))?;
    serde_json::from_str(&source).map_err(|_|local_error(schema,"LOCAL_INPUT_JSON_INVALID","input"))
}

fn cases(value: Value) -> Result<Vec<Case>, Value> {
    let invalid = || error("LOCAL_CASES_INVALID", "input");
    let list = value.as_array().filter(|list| !list.is_empty() && list.len() <= MAX_CASES).ok_or_else(invalid)?;
    list.iter().map(|entry| {
        let fields = entry.as_object().filter(|fields| fields.len() == 2).ok_or_else(invalid)?;
        let input = fields.get("input").ok_or_else(invalid)?.clone();
        let expect = fields.get("expect").and_then(Value::as_object).filter(|fields| (1..=2).contains(&fields.len())).ok_or_else(invalid)?;
        let expect = match (expect.get("output"), expect.get("code")) {
            (Some(value), None) if value.is_object() && expect.len() == 1 => Expect::Output(value.clone()),
            (None, Some(Value::String(code))) if EXPECTABLE_CODES.contains(&code.as_str()) => {
                let app_code = if expect.len() == 1 { None } else {
                    let value = expect.get("appCode").and_then(Value::as_str).filter(|value| {
                        code == "WIRE.EXTENSION_REJECTED" && valid_app_code(value)
                    }).ok_or_else(invalid)?;
                    Some(value.to_owned())
                };
                Expect::Code { code:code.clone(), app_code }
            },
            _ => return Err(invalid()),
        };
        Ok(Case { input, expect })
    }).collect()
}

pub(super) fn document(receipt: &LocalOperationReceipt) -> Value {
    match &receipt.result {
        Ok(output) => json!({"ok":true,"output":output,"workerStarted":receipt.worker_started,"cleanupConfirmed":receipt.cleanup_confirmed}),
        Err(error) => {
            let mut result = json!({"ok":false,"code":error.code,"stage":error.stage,"workerStarted":receipt.worker_started,"cleanupConfirmed":receipt.cleanup_confirmed});
            if let Some((code, message)) = &error.application {
                result["appCode"] = json!(code);
                result["message"] = json!(message);
            }
            result
        },
    }
}

/// A case expecting a wire error does not accidentally pass because the
/// machine could not launch a sandbox, clean up or complete a case.
fn matches(receipt: &LocalOperationReceipt, expect: &Expect) -> bool {
    match (&receipt.result, expect) {
        (Ok(output), Expect::Output(expected)) => receipt.worker_started && receipt.cleanup_confirmed == Some(true) && output == expected,
        (Err(error), Expect::Code { code, app_code }) => {
            wire_case_matches(receipt,error,code,app_code.as_deref(),EXPECTABLE_CODES)
        }
        _ => false,
    }
}

pub(super) fn wire_case_matches(receipt:&LocalOperationReceipt,error:&spike_v4_worker::local_operation::LocalOperationFailure,code:&str,app_code:Option<&str>,allowed:&[&str])->bool{
    allowed.contains(&error.code) && error.code==code &&
        app_code.is_none_or(|expected|error.application.as_ref().is_some_and(|(actual,_)|actual.as_str()==expected)) &&
        if error.stage=="validation" {!receipt.worker_started}
        else {receipt.worker_started&&receipt.cleanup_confirmed==Some(true)&&matches!(error.stage,"invoke"|"cleanup")}
}
pub(super) fn lifecycle_failure(receipt:&LocalOperationReceipt)->bool{
    receipt.result.as_ref().err().is_some_and(|failure|{
        !matches!(failure.stage,"validation"|"invoke"|"cleanup") ||
        matches!(failure.code,"LOCAL_OPERATION_CANCELLED"|"WIRE.WORKER_FAILED") || receipt.cleanup_confirmed==Some(false)
    })
}
fn envelope(result: Value, ok: bool) -> Value {
    json!({"schema":SCHEMA,"ok":ok,"scope":"local-worker-only","authorization":"not-deployment","database":false,"provider":false,"result":result})
}

pub(crate) struct Request {
    pub file: PathBuf,
    pub operation: String,
    pub extensions: PathBuf,
    pub language: LocalLanguage,
    pub wire: Wire,
    pub input: Option<PathBuf>,
    pub cases: Option<PathBuf>,
}

pub(crate) async fn run(request: Request) -> Result<Value, Value> {
    let facts = load(&request.file, false)?.output.execution;
    let directory = request.extensions.to_str().filter(|path| !path.is_empty())
        .ok_or_else(|| error("LOCAL_EXTENSION_DIRECTORY_INVALID", "input"))?;
    let lang = request.language.worker();
    let wire = request.wire.id_wire();
    // Same bounded regular-file + UTF-8 admission used for product definition
    // files. No environment/secret values or raw worker diagnostics echoed.
    let read_json = |path: &std::path::Path| -> Result<Value, Value> {
        read_local_json(path,SCHEMA)
    };
    // Install one signal future for the whole explicit local command; a case
    // stops and confirms cleanup before the report is emitted, never launch
    // further workers after cancellation or a failed lifecycle boundary.
    let cancel = async { let _ = tokio::signal::ctrl_c().await; };
    tokio::pin!(cancel);
    match (request.input, request.cases) {
        (Some(path), None) => {
            let value = read_json(&path)?;
            let receipt = run_local_operation(lang, directory, &facts, &request.operation, &value, wire, &mut cancel).await;
            let ok = receipt.result.is_ok();
            let report = envelope(document(&receipt), ok);
            if ok { Ok(report) } else { Err(report) }
        }
        (None, Some(path)) => {
            let cases = cases(read_json(&path)?)?;
            let deadline = facts["operations"][&request.operation]["deadlineMs"].as_u64().unwrap_or(0);
            if deadline.saturating_mul(cases.len() as u64) > MAX_CASE_BUDGET_MS {
                return Err(error("LOCAL_CASE_BUDGET_EXCEEDED", "admission"));
            }
            let total = cases.len();
            let mut reports = Vec::with_capacity(total);
            for (index, case) in cases.into_iter().enumerate() {
                let receipt = run_local_operation(lang, directory, &facts, &request.operation, &case.input, wire, &mut cancel).await;
                let passed = matches(&receipt, &case.expect);
                let lifecycle_failure = lifecycle_failure(&receipt);
                reports.push(json!({"index":index,"passed":passed,"actual":document(&receipt)}));
                if lifecycle_failure { break; }
            }
            let passed = reports.iter().filter(|report| report["passed"] == true).count();
            let completed = reports.len();
            let ok = passed == total && completed == total;
            let report = envelope(json!({"cases":reports,"passed":passed,"completed":completed,"notRun":total-completed,"total":total}), ok);
            if ok { Ok(report) } else { Err(report) }
        }
        _ => Err(error("LOCAL_INPUT_CHOICE_REQUIRED", "input")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spike_v4_worker::local_operation::LocalOperationFailure;

    #[test]
    fn case_file_is_bounded_and_unambiguous() {
        assert_eq!(cases(json!([{"input":{"x":1},"expect":{"output":{"y":2}}},{"input":{},"expect":{"code":"WIRE.BAD_VALUE"}}])).unwrap().len(), 2);
        for bad in [json!([]), json!([{"input":{},"expect":{"output":null}}]), json!([{"input":{},"expect":{"output":{},"code":"WIRE.BAD_VALUE"}}]),
            json!([{"input":{},"expect":{"code":"LOCAL_WORKER_START_FAILED"}}]), json!([{"input":{},"expect":{"code":"WIRE.BAD_VALUE","appCode":"NO"}}]), json!([{"input":{},"expect":{"code":"WIRE.WORKER_FAILED"}}]), json!([{"input":{},"expect":{"code":"WIRE.DEADLINE_EXCEEDED"}}]), json!([{"input":{},"expect":{"code":"WIRE.BAD_VALUE"},"extra":1}]),
            Value::Array(vec![json!({"input":{},"expect":{"output":{}}});MAX_CASES+1])] {
            assert!(cases(bad).is_err());
        }
    }

    #[test]
    fn infrastructure_failures_do_not_satisfy_expected_wire_code() {
        let receipt = |stage, cleaned, started| LocalOperationReceipt {
            result: Err(LocalOperationFailure { code:"WIRE.DEADLINE_EXCEEDED", stage, application: None }), worker_started:started, cleanup_confirmed:cleaned
        };
        let expect = Expect::Code { code:"WIRE.DEADLINE_EXCEEDED".into(), app_code:None };
        assert!(!matches(&receipt("launch",None,false), &expect));
        assert!(!matches(&receipt("invoke",Some(false),true), &expect));
        assert!(!matches(&receipt("invoke",Some(true),true), &expect));
        let actual = LocalOperationReceipt { result:Err(LocalOperationFailure { code:"WIRE.ACCESS_NOT_DECLARED", stage:"invoke", application:None }), worker_started:true, cleanup_confirmed:Some(true) };
        assert!(matches(&actual, &Expect::Code { code:"WIRE.ACCESS_NOT_DECLARED".into(), app_code:None }));
    }
}
