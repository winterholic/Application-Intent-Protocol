//! `operation stream`: one worker invocation that hands typed chunks to the caller while it runs.
//!
//! The worker calls `ctx.stream.emit(chunk)`. That is an ordinary ctx call whose reply is withheld until the sink has accepted the
//! chunk, so the caller's connection is the pace of the worker: a slow reader stops the extension at its next `emit` instead of
//! growing a buffer. The host checks every chunk against the declared `chunk` shape and the declared frame and byte limits before
//! the sink sees it, and ends the invocation with exactly one terminal outcome (the declared `output`, or one error).
//!
//! Managed capabilities (`access http.<name>` / `model.<name>`) are served by a [`StreamHost`] the transport supplies; nothing the
//! extension names is opened unless the operation declared it.

use super::*;

/// Receives the chunks of one stream. Resolving `Ok` means the caller's connection took the frame.
pub trait StreamSink: Send {
    fn chunk<'a>(&'a mut self, seq: u64, chunk: &'a Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Reject>> + Send + 'a>>;
}

/// Serves the managed ctx calls of a stream that declared `effect managed`.
pub trait StreamHost: Send {
    fn call<'a>(
        &'a mut self,
        operation: &'a str,
        name: &'a str,
        input: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Reject>> + Send + 'a>>;
    /// How many capability calls one stream may make (a chunk is not a call).
    fn call_limit(&self) -> usize {
        256
    }
}

#[derive(Debug)]
pub struct StreamOutcome {
    pub output: Value,
    pub chunks: u64,
    pub bytes: u64,
}

pub fn validate_stream(facts: &Value, name: &str, input: &Value, wire: IdWire) -> Result<(), Reject> {
    let stream = &facts["operations"][name];
    if stream["kind"] != "stream" {
        return rej("WIRE.NOT_EXPOSED", "등록된 stream operation이 없음");
    }
    if stream["effect"] != "none" && stream["effect"] != "managed" {
        return rej("WIRE.UNSUPPORTED", "stream 효과 계약 불일치");
    }
    check_read_record(facts, &stream["input"], input, "입력", wire)
}

/// Capability a ctx call needs, from the stream's declared `access`. `None` means the stream has no such ctx call at all.
fn stream_capability(op: &str, name: &str) -> Option<String> {
    match op {
        "http_stream" => Some(format!("http.{name}")),
        "model_stream" => Some(format!("model.{name}")),
        _ => None,
    }
}

fn limit(msg: &str) -> Reject {
    Reject { code: "WIRE.STREAM_LIMIT", msg: msg.into() }
}

fn chunk_invalid(error: Reject) -> Reject {
    Reject { code: "WIRE.STREAM_CHUNK_INVALID", msg: error.msg }
}

/// Runs the stream operation `name`. The caller owns the worker and must stop it afterwards, whatever this returns.
#[allow(clippy::too_many_arguments)]
pub async fn invoke_stream(
    w: &mut Worker,
    facts: &Value,
    name: &str,
    input: &Value,
    caller: &Caller,
    wire: IdWire,
    sink: &mut dyn StreamSink,
    mut host: Option<&mut dyn StreamHost>,
) -> Result<StreamOutcome, Reject> {
    validate_stream(facts, name, input, wire)?;
    let x = &facts["operations"][name];
    let deadline = Duration::from_millis(x["deadlineMs"].as_u64().unwrap_or(1000));
    let max_chunks = x["maxChunks"].as_u64().unwrap_or(1024);
    let max_bytes = x["maxBytes"].as_u64().unwrap_or(1024 * 1024);
    let declared: std::collections::HashSet<&str> =
        x["access"].as_object().into_iter().flatten().filter(|(_, granted)| **granted == true).map(|(capability, _)| capability.as_str()).collect();
    w.retire_previous();
    w.next_invoke += 1;
    let invoke_id = w.next_invoke;
    let token = grant_token('s', invoke_id);
    let expires = Instant::now() + deadline;
    w.tokens.insert(
        token.clone(),
        Grant {
            actor_id: caller.actor_id,
            actor_public_id: None,
            now: caller.now.clone(),
            access: HashMap::new(),
            capability_grants: std::collections::HashSet::new(),
            reads: Some(std::collections::HashSet::new()),
            id_wire: wire,
            expires,
            active: true,
        },
    );
    let invoke = json!({ "type": "invoke", "invoke": invoke_id, "impl": x["implementation"], "input": input, "token": token });
    if let Err(error) = w.send_before(&invoke, expires).await {
        w.retire(&token);
        return Err(error);
    }
    let (mut chunks, mut bytes, mut calls) = (0u64, 0u64, 0usize);
    let deadline_error = || Reject { code: "WIRE.DEADLINE_EXCEEDED", msg: format!("stream이 {}ms 안에 끝나지 않음", deadline.as_millis()) };
    let result = loop {
        if Instant::now() >= expires {
            break Err(deadline_error());
        }
        let left = expires.saturating_duration_since(Instant::now());
        let line = match tokio::time::timeout(left, w.read_line()).await {
            Err(_) => break Err(deadline_error()),
            Ok(Err(_)) | Ok(Ok(None)) => {
                let tail = w.stderr_tail.lock().unwrap().last().cloned().unwrap_or_default();
                break rej("WIRE.WORKER_FAILED", format!("worker가 종료됨. stderr: {tail}"));
            }
            Ok(Ok(Some(line))) => line,
        };
        let m = match serde_json::from_str::<Value>(&line) {
            Ok(m) if m.is_object() => m,
            _ => {
                w.discard_protocol();
                break rej("WIRE.WORKER_FAILED", "worker 메시지 형식 오류");
            }
        };
        if Instant::now() >= expires {
            break Err(deadline_error());
        }
        match m["type"].as_str() {
            Some("call") => {
                if m["token"] != token {
                    break rej("WIRE.ACCESS_NOT_DECLARED", "stream grant 토큰이 다름");
                }
                let (op, call_name) = (m["op"].as_str().unwrap_or(""), m["name"].as_str().unwrap_or(""));
                let left = expires.saturating_duration_since(Instant::now());
                let reply: Result<Value, Reject> = if op == "stream" && call_name == "emit" {
                    let emit = async {
                        let chunk = &m["input"]["chunk"];
                        if !m["input"].as_object().is_some_and(|object| object.len() == 1) || !chunk.is_object() {
                            return Err(chunk_invalid(Reject { code: "WIRE.BAD_VALUE", msg: "emit은 chunk 객체 하나".into() }));
                        }
                        check_read_record(facts, &x["chunk"], chunk, "출력", wire).map_err(chunk_invalid)?;
                        let size = chunk.to_string().len() as u64;
                        if chunks + 1 > max_chunks {
                            return Err(limit("선언한 maxChunks를 넘음"));
                        }
                        if bytes + size > max_bytes {
                            return Err(limit("선언한 maxBytes를 넘음"));
                        }
                        chunks += 1;
                        bytes += size;
                        sink.chunk(chunks, chunk).await?;
                        Ok(json!({ "seq": chunks }))
                    };
                    match tokio::time::timeout(left, emit).await {
                        Ok(reply) => reply,
                        Err(_) => break Err(deadline_error()),
                    }
                } else if let (Some(capability), Some(host)) = (stream_capability(op, call_name), host.as_deref_mut()) {
                    if !declared.contains(capability.as_str()) {
                        break rej("WIRE.ACCESS_NOT_DECLARED", "선언되지 않은 stream capability");
                    }
                    calls += 1;
                    if calls > host.call_limit() {
                        break rej("WIRE.COST_EXCEEDED", "stream capability 호출 상한");
                    }
                    match tokio::time::timeout(left, host.call(op, call_name, &m["input"])).await {
                        Ok(reply) => reply,
                        Err(_) => break Err(deadline_error()),
                    }
                } else {
                    break rej("WIRE.ACCESS_NOT_DECLARED", "stream operation이 허용하지 않는 ctx 호출");
                };
                // A refusal of the host itself (limit, cancellation, revocation, deadline, bad chunk) ends the stream; it is not
                // an error the extension may catch and turn into a normal return.
                if let Err(error) = &reply {
                    if stream_fatal(error.code) {
                        break reply.map(|_| unreachable_outcome());
                    }
                }
                let msg = match reply {
                    Ok(value) => json!({ "type": "reply", "call": m["call"], "value": value }),
                    Err(error) => json!({ "type": "reply", "call": m["call"], "error": write::error_frame(&error) }),
                };
                if let Err(error) = w.send_before(&msg, expires).await {
                    break Err(error);
                }
            }
            Some("done") if m["invoke"] == json!(invoke_id) => {
                if Instant::now() > expires {
                    break Err(deadline_error());
                }
                if let Some(error) = m.get("error") {
                    if let Some(refusal) = write::abi_refusal(error) {
                        break Err(refusal);
                    }
                    if error["code"] == "WIRE.EXTENSION_REJECTED" {
                        break Err(write::rejection(error));
                    }
                    break rej("WIRE.EXTENSION_ERROR", format!("확장 실패: {}", error["code"].as_str().unwrap_or("?")));
                }
                let output = m["output"].clone();
                break check_read_record(facts, &x["output"], &output, "출력", wire).map(|_| StreamOutcome { output, chunks, bytes });
            }
            _ => {
                if let Err(refusal) = crate::stray_frame(&m, invoke_id) {
                    w.discard_protocol();
                    break Err(refusal);
                }
            }
        }
    };
    w.retire(&token);
    result
}

fn unreachable_outcome() -> StreamOutcome {
    StreamOutcome { output: Value::Null, chunks: 0, bytes: 0 }
}

/// Host-side refusals that end the stream whether or not the extension would have handled them.
fn stream_fatal(code: &str) -> bool {
    matches!(
        code,
        "WIRE.STREAM_LIMIT"
            | "WIRE.STREAM_CHUNK_INVALID"
            | "WIRE.STREAM_CANCELLED"
            | "WIRE.DEADLINE_EXCEEDED"
            | "WIRE.UNAUTHENTICATED"
            | "WIRE.TOKEN_EXPIRED"
            | "WIRE.ACCESS_DENIED"
            | "WIRE.ACCESS_NOT_DECLARED"
            | "WIRE.COST_EXCEEDED"
            | "WIRE.EFFECT_UNKNOWN"
            | "WIRE.DB_UNAVAILABLE"
            | "WIRE.WORKER_FAILED"
    )
}
