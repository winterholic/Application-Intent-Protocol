//! `POST /operation/stream`: one `operation stream` as a server-sent event response.
//!
//! The response is `text/event-stream` and always ends in exactly one terminal frame, unless the connection itself is lost:
//!
//! ```text
//! event: chunk   data: {"seq":1,"chunk":{...}}                  zero or more
//! event: done    data: {"ok":true,"output":{...},"chunks":N,...}  the declared `output`, once
//! event: error   data: {"ok":false,"code":"WIRE....","msg":...}   instead of `done`, once
//! ```
//!
//! Everything that can be refused before the first byte (contract, session, input, policy, capacity) is answered as ordinary JSON, like
//! `/operation`. After the headers are sent, every failure is an `error` frame.
//!
//! Authorization is checked at start (the operation's `allow` policy as the caller) and enforced while the stream runs: at least every
//! `recheck_interval`, and before a chunk is written once that interval has elapsed, the principal is verified again and the policy is
//! re-evaluated. A revoked principal or a policy that turned false ends the stream with an `error` frame; a stream is never reported
//! as `done` if the caller lost access before the terminal frame. A client that disconnects, or stops reading for longer than the
//! write timeout, cancels the worker.

use crate::{auth, server::Runtime, Response};
use serde_json::{json, Value};
use spike_v2_read::{
    id_wire::IdWire,
    plan::{Caller, Reject},
};
use spike_v4_worker::{StreamHost, StreamOutcome, StreamSink};
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamOptions {
    /// How often a running stream verifies its principal and re-evaluates the operation policy. This bounds how long a revoked
    /// caller can keep receiving frames while the extension is silent; a stream that is producing chunks checks at a chunk boundary.
    pub recheck_interval: Duration,
    /// A comment frame keeps proxies from closing an idle stream.
    pub keepalive_interval: Duration,
    /// A client that does not accept one frame within this time is treated as gone.
    pub write_timeout: Duration,
}

impl Default for StreamOptions {
    fn default() -> Self {
        Self { recheck_interval: Duration::from_secs(1), keepalive_interval: Duration::from_secs(15), write_timeout: Duration::from_secs(5) }
    }
}

impl StreamOptions {
    pub fn validate(&self) -> std::io::Result<()> {
        let bad = self.recheck_interval.is_zero()
            || self.recheck_interval > Duration::from_secs(60)
            || self.keepalive_interval.is_zero()
            || self.write_timeout.is_zero()
            || self.write_timeout > Duration::from_secs(60);
        if bad {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid stream options"));
        }
        Ok(())
    }
}

/// Serves the managed ctx calls of one stream: `http_stream` (and, next to it, `model_stream`) against the named streaming endpoints of the
/// server's broker. Every outbound stream is journaled before the provider is contacted and settled when it ends; a handle that is
/// still open when the invocation ends (cancelled, deadline, revoked) is settled as unknown, because the provider had been called.
pub(crate) struct OutboundHost {
    runtime: Arc<Runtime>,
    owner: String,
    operation: String,
    journal: aip_execution::stream_effects::Journal,
    usage: aip_execution::model_usage::Ledger,
    handles: std::collections::HashMap<u64, OpenStream>,
    next_handle: u64,
}

struct OpenStream {
    stream: aip_execution::integrations::StreamResponse,
    effect_key: String,
    model: Option<ModelMeta>,
}

/// What a model call carries besides its provider stream: the budget reservation and what the provider reported so far.
struct ModelMeta {
    name: String,
    reserve: u64,
    #[allow(dead_code)]
    input_bytes: u64,
    reservation: Option<aip_execution::model_usage::Reservation>,
    usage: Option<(u64, u64)>,
    finish: Option<String>,
}

const MAX_OPEN_STREAMS: usize = 4;

impl OutboundHost {
    pub(crate) fn new(runtime: Arc<Runtime>, owner: String, operation: String) -> Result<Self, Reject> {
        let schema = runtime.deployment.as_ref().map(|deployment| deployment.schema.clone());
        let infra = schema.as_deref().and_then(|schema| aip_execution::infrastructure_schema(schema).ok());
        let journal = infra.as_deref().and_then(|infra| aip_execution::stream_effects::Journal::new(infra).ok());
        let Some(journal) = journal else {
            return Err(Reject { code: "WIRE.NOT_EXPOSED", msg: "outbound stream에는 배포 fence가 필요함".into() });
        };
        let usage = infra.as_deref().and_then(|infra| aip_execution::model_usage::Ledger::new(infra).ok());
        let Some(usage) = usage else {
            return Err(Reject { code: "WIRE.NOT_EXPOSED", msg: "outbound stream에는 배포 fence가 필요함".into() });
        };
        Ok(Self { runtime, owner, operation, journal, usage, handles: Default::default(), next_handle: 0 })
    }

    async fn journal_db(&self) -> Result<crate::pool::PooledConnection, Reject> {
        let unavailable = || Reject { code: "WIRE.DB_UNAVAILABLE", msg: "stream journal 연결 실패".into() };
        let pool = self.runtime.db_pool.as_ref().ok_or_else(unavailable)?;
        pool.acquire_until(tokio::time::Instant::now() + crate::server::DB_PREFLIGHT_TIMEOUT).await.map_err(|_| unavailable())
    }

    async fn settle(
        &self,
        key: &str,
        state: aip_execution::stream_effects::State,
        frames: u64,
        bytes: u64,
        code: Option<&str>,
        result: Option<&Value>,
    ) -> bool {
        let Ok(db) = self.journal_db().await else { return false };
        let settled = self.journal.settle(&db, key, &aip_execution::stream_effects::Outcome { state, frames, bytes, code, result }).await.is_ok();
        let _ = db.release().await;
        settled
    }

    /// Settles every stream that is still open as unknown: the provider was called and its outcome was never read to the end.
    pub(crate) async fn finish(&mut self, reason: &str) {
        let handles: Vec<_> = self.handles.drain().collect();
        for (_, open) in handles {
            let (frames, bytes) = (open.stream.frames() as u64, open.stream.bytes() as u64);
            self.settle(&open.effect_key, aip_execution::stream_effects::State::Unknown, frames, bytes, Some(reason), None).await;
        }
    }

    /// `ctx.http.stream`: the request is the extension's own input for the named streaming endpoint.
    async fn open_http(&mut self, name: &str, input: &Value) -> Result<Value, Reject> {
        let broker = self.runtime.broker.clone().ok_or(Reject { code: "WIRE.NOT_EXPOSED", msg: "HTTP integration 설정 없음".into() })?;
        // A model's endpoint carries that model's credential and is reachable only as `model.<name>`.
        if !broker.is_stream(name) || broker.is_model_endpoint(name) {
            return Err(Reject { code: "WIRE.NOT_EXPOSED", msg: "streaming integration이 아님".into() });
        }
        let (key, request) = Self::open_shape(input, "input")?;
        self.begin_and_open(name, name, key, request.clone(), json!({"endpoint": name, "input": request}), None).await
    }

    /// `ctx.model.stream`: a typed model request, checked against the model's data scope and its budget before the provider is called.
    async fn open_model(&mut self, name: &str, input: &Value) -> Result<Value, Reject> {
        use aip_execution::integrations::RequestProblem;
        let broker = self.runtime.broker.clone().ok_or(Reject { code: "WIRE.NOT_EXPOSED", msg: "model 설정 없음".into() })?;
        let Some(model) = broker.model(name) else {
            return Err(Reject { code: "WIRE.NOT_EXPOSED", msg: "설정된 model이 아님".into() });
        };
        let (key, request) = Self::open_shape(input, "request")?;
        let call = model.build_call(request).map_err(|problem| match problem {
            RequestProblem::TooLarge => Reject { code: "WIRE.STREAM_LIMIT", msg: "model 입력이 허용 크기를 넘음".into() },
            RequestProblem::Role => Reject { code: "WIRE.ACCESS_DENIED", msg: "이 model은 system message를 받지 않음".into() },
            RequestProblem::Tokens | RequestProblem::Shape => Reject { code: "WIRE.BAD_VALUE", msg: "model request 형식 오류".into() },
        })?;
        let meta = ModelMeta {
            name: name.to_owned(),
            reserve: model.reserve_tokens(&call),
            input_bytes: call.input_bytes,
            reservation: None,
            usage: None,
            finish: None,
        };
        let endpoint = model.endpoint.clone();
        let digest_input = json!({"model": name, "request": request});
        self.begin_and_open(&endpoint, &format!("model.{name}"), key, call.body, digest_input, Some(meta)).await
    }

    fn open_shape<'a>(input: &'a Value, field: &str) -> Result<(&'a str, &'a Value), Reject> {
        let key = input["key"].as_str().filter(|key| crate::valid_key(key));
        let object = input.as_object();
        if object
            .is_none_or(|object| object.len() != 3 || !object.contains_key("action") || !object.contains_key("key") || !object.contains_key(field))
            || key.is_none()
        {
            return Err(Reject { code: "WIRE.BAD_VALUE", msg: format!("stream open은 {field}와 안정적인 key가 필요함") });
        }
        Ok((key.unwrap_or_default(), &input[field]))
    }

    async fn begin_and_open(
        &mut self,
        endpoint: &str,
        journal_name: &str,
        key: &str,
        body: Value,
        digest_input: Value,
        mut model: Option<ModelMeta>,
    ) -> Result<Value, Reject> {
        use aip_execution::{
            integrations::Error as E,
            stream_effects::{Begin, State},
        };
        let broker = self.runtime.broker.clone().ok_or(Reject { code: "WIRE.NOT_EXPOSED", msg: "HTTP integration 설정 없음".into() })?;
        if self.handles.len() >= MAX_OPEN_STREAMS {
            return Err(Reject { code: "WIRE.COST_EXCEEDED", msg: "동시에 열 수 있는 outbound stream 상한".into() });
        }
        let effect_key = aip_execution::stream_effects::effect_key(&self.owner, &self.operation, journal_name, key);
        let digest = spike_v1_fixture::digest(&digest_input);
        let begun = {
            let db = self.journal_db().await?;
            let begun = self.journal.begin(&db, &effect_key, journal_name, &self.owner, &digest).await;
            let _ = db.release().await;
            begun.map_err(|_| Reject { code: "WIRE.DB_UNAVAILABLE", msg: "stream journal 기록 실패".into() })?
        };
        match begun {
            Begin::Started => {}
            Begin::Mismatch => return Err(Reject { code: "WIRE.IDEMPOTENCY_MISMATCH", msg: "이 key는 다른 요청에 쓰였음".into() }),
            Begin::Replay(State::Succeeded) => {
                return Err(Reject {
                    code: "WIRE.STREAM_EFFECT_SETTLED", msg: "이 key의 outbound stream은 이미 끝났고 다시 보내지 않음".into()
                })
            }
            Begin::Replay(_) => {
                return Err(Reject {
                    code: "WIRE.EFFECT_UNKNOWN", msg: "이 key의 outbound stream 결과가 불확실해 다시 보내지 않음".into()
                })
            }
        }
        if let Some(meta) = model.as_mut() {
            // The budget is spent before the provider is called; the journal row of a refused call is a certain not-sent outcome.
            let (window, limit) = broker
                .model(&meta.name)
                .map(|model| match &model.budget {
                    Some(budget) => (budget.window.as_secs(), budget.tokens),
                    None => (aip_execution::integrations::DEFAULT_ACCOUNTING_WINDOW.as_secs(), i64::MAX as u64),
                })
                .unwrap_or((0, 0));
            let reserved = match self.usage_db().await {
                Ok(db) => {
                    let reserved = self.usage.reserve(&db, &self.owner, &meta.name, window, meta.reserve, limit).await;
                    let _ = db.release().await;
                    reserved
                }
                Err(_) => Err(aip_execution::model_usage::Error::Database),
            };
            match reserved {
                Ok(Some(reservation)) => meta.reservation = Some(reservation),
                Ok(None) => {
                    self.settle(&effect_key, State::Failed, 0, 0, Some("budget"), None).await;
                    return Err(Reject { code: "WIRE.COST_EXCEEDED", msg: "model 사용 예산을 넘음".into() });
                }
                Err(_) => {
                    self.settle(&effect_key, State::Failed, 0, 0, Some("budget_unavailable"), None).await;
                    return Err(Reject { code: "WIRE.DB_UNAVAILABLE", msg: "model 사용량 기록 실패".into() });
                }
            }
        }
        let provider_key = format!("{}:{}", self.operation, effect_key);
        match broker.open_stream_as(endpoint, &body, Some(&provider_key), Some(&self.owner)).await {
            Ok(stream) => {
                self.next_handle += 1;
                let handle = self.next_handle;
                let status = stream.status();
                self.handles.insert(handle, OpenStream { stream, effect_key, model });
                Ok(json!({"handle": handle, "status": status}))
            }
            Err(error) => {
                let (state, code, wire) = match error {
                    E::CircuitOpen => (State::Failed, "circuit_open", "WIRE.CIRCUIT_OPEN"),
                    E::RateLimited { .. } => (State::Failed, "rate_limited", "WIRE.INTEGRATION_RATE_LIMITED"),
                    E::RateLimitUnavailable => (State::Failed, "rate_limit_unavailable", "WIRE.INTEGRATION_LIMIT_UNAVAILABLE"),
                    E::NotSent => (State::Failed, "not_sent", "WIRE.DELIVERY_FAILED"),
                    E::TokenUnavailable => (State::Failed, "token_unavailable", "WIRE.INTEGRATION_AUTH_FAILED"),
                    E::UserAuthorizationRequired => (State::Failed, "user_authorization_required", "WIRE.USER_AUTHORIZATION_REQUIRED"),
                    E::InvalidQuery | E::RequestTooLarge | E::InvalidConfiguration => (State::Failed, "bad_request", "WIRE.BAD_VALUE"),
                    E::UnknownEndpoint | E::DestinationRejected => (State::Failed, "not_exposed", "WIRE.NOT_EXPOSED"),
                    // The request may have reached the provider.
                    _ => (State::Unknown, "open_failed", "WIRE.EFFECT_UNKNOWN"),
                };
                if state == State::Failed {
                    if let Some(reservation) = model.as_ref().and_then(|meta| meta.reservation.as_ref()) {
                        if let Ok(db) = self.usage_db().await {
                            let _ =
                                self.usage.refund(&db, &self.owner, &model.as_ref().map(|m| m.name.clone()).unwrap_or_default(), reservation).await;
                            let _ = db.release().await;
                        }
                    }
                }
                self.settle(&effect_key, state, 0, 0, Some(code), None).await;
                Err(Reject { code: wire, msg: "outbound stream을 열지 못함".into() })
            }
        }
    }

    async fn usage_db(&self) -> Result<crate::pool::PooledConnection, Reject> {
        self.journal_db().await
    }

    async fn next(&mut self, input: &Value) -> Result<Value, Reject> {
        use aip_execution::stream_effects::State;
        let handle = input["handle"].as_u64().filter(|_| input.as_object().is_some_and(|object| object.len() == 2));
        if handle.is_none_or(|handle| !self.handles.contains_key(&handle)) {
            return Err(Reject { code: "WIRE.BAD_VALUE", msg: "알 수 없는 stream handle".into() });
        }
        let handle = handle.unwrap_or_default();
        loop {
            let open = self.handles.get_mut(&handle).expect("handle checked");
            match open.stream.next().await {
                Ok(Some(frame)) => {
                    let Some(meta) = open.model.as_mut() else { return Ok(json!({"chunk": frame})) };
                    // A model frame is a typed chunk (text), usage or the finish reason; frames without text are not forwarded.
                    match aip_execution::integrations::read_frame(&frame) {
                        Ok(meaning) => {
                            if meaning.usage.is_some() {
                                meta.usage = meaning.usage;
                            }
                            if meaning.finish_reason.is_some() {
                                meta.finish = meaning.finish_reason;
                            }
                            if let Some(text) = meaning.text {
                                return Ok(json!({"chunk": {"type": "text", "text": text}}));
                            }
                        }
                        Err(_) => return self.broken(handle, "provider_frame").await,
                    }
                }
                Ok(None) => {
                    let open = self.handles.remove(&handle).expect("handle checked");
                    let mut summary = open.stream.summary();
                    let (frames, bytes) = (open.stream.frames() as u64, open.stream.bytes() as u64);
                    if let Some(meta) = &open.model {
                        let name = meta.name.clone();
                        let (charged, input_tokens, output_tokens, reported) = match meta.usage {
                            Some((input, output)) => (input.saturating_add(output), input, output, true),
                            // A provider that reports no usage is charged the whole reservation.
                            None => (meta.reserve, 0, 0, false),
                        };
                        if let (Some(reservation), Ok(db)) = (&meta.reservation, self.usage_db().await) {
                            let _ = self
                                .usage
                                .settle(
                                    &db,
                                    &self.owner,
                                    &name,
                                    reservation,
                                    aip_execution::model_usage::Usage { charged, input: input_tokens, output: output_tokens },
                                )
                                .await;
                            let _ = db.release().await;
                        }
                        summary["finishReason"] = json!(meta.finish);
                        summary["usage"] = if reported {
                            json!({"inputTokens": input_tokens, "outputTokens": output_tokens, "chargedTokens": charged, "reported": true})
                        } else {
                            json!({"inputTokens": null, "outputTokens": null, "chargedTokens": charged, "reported": false})
                        };
                    }
                    if !self.settle(&open.effect_key, State::Succeeded, frames, bytes, None, Some(&summary)).await {
                        return Err(Reject { code: "WIRE.EFFECT_UNKNOWN", msg: "stream journal을 확정하지 못함".into() });
                    }
                    return Ok(json!({"done": true, "summary": summary}));
                }
                Err(error) => {
                    let code = match error {
                        aip_execution::integrations::Error::ResponseTooLarge => "too_large",
                        aip_execution::integrations::Error::InvalidJsonResponse => "invalid_frame",
                        _ => "broken",
                    };
                    return self.broken(handle, code).await;
                }
            }
        }
    }

    /// The provider's response ended badly after the request was sent: the call is unknown, and a model call keeps its reservation.
    async fn broken(&mut self, handle: u64, code: &str) -> Result<Value, Reject> {
        let open = self.handles.remove(&handle).expect("handle checked");
        let (frames, bytes) = (open.stream.frames() as u64, open.stream.bytes() as u64);
        self.settle(&open.effect_key, aip_execution::stream_effects::State::Unknown, frames, bytes, Some(code), None).await;
        Err(Reject { code: "WIRE.EFFECT_UNKNOWN", msg: "provider 응답이 끊기거나 형식을 벗어남".into() })
    }

    async fn close(&mut self, input: &Value) -> Result<Value, Reject> {
        let handle = input["handle"].as_u64();
        if let Some(open) = handle.and_then(|handle| self.handles.remove(&handle)) {
            let (frames, bytes) = (open.stream.frames() as u64, open.stream.bytes() as u64);
            self.settle(&open.effect_key, aip_execution::stream_effects::State::Unknown, frames, bytes, Some("closed_early"), None).await;
        }
        Ok(json!({"closed": true}))
    }
}

impl StreamHost for OutboundHost {
    fn call<'a>(
        &'a mut self,
        operation: &'a str,
        name: &'a str,
        input: &'a Value,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, Reject>> + Send + 'a>> {
        Box::pin(async move {
            if operation != "http_stream" && operation != "model_stream" {
                return Err(Reject { code: "WIRE.ACCESS_NOT_DECLARED", msg: "이 stream은 해당 capability를 지원하지 않음".into() });
            }
            match input["action"].as_str() {
                Some("open") if operation == "http_stream" => self.open_http(name, input).await,
                Some("open") => self.open_model(name, input).await,
                Some("next") => self.next(input).await,
                Some("close") => self.close(input).await,
                _ => Err(Reject { code: "WIRE.BAD_VALUE", msg: "알 수 없는 stream action".into() }),
            }
        })
    }
}

pub(crate) struct StreamCall<'a> {
    pub runtime: &'a Arc<Runtime>,
    pub facts: &'a Arc<Value>,
    pub wire: IdWire,
    pub keys: &'a auth::Keyring,
    pub session: &'a auth::Session,
    pub token: &'a str,
    pub name: &'a str,
    pub input: &'a Value,
    pub fingerprint: Option<&'a str>,
}

fn failure(code: &str, msg: &str) -> Value {
    json!({"ok": false, "code": code, "msg": msg})
}

fn frame(event: &str, data: &Value) -> String {
    format!("event: {event}\ndata: {data}\n\n")
}

async fn write_frame<W: AsyncWriteExt + Unpin>(writer: &mut W, text: &str, timeout: Duration) -> bool {
    matches!(
        tokio::time::timeout(timeout, async {
            writer.write_all(text.as_bytes()).await?;
            writer.flush().await
        })
        .await,
        Ok(Ok(()))
    )
}

/// Re-evaluates what the caller was admitted with: the verified principal, then the operation's `allow` policy as that principal.
async fn still_authorized(call: &StreamCall<'_>) -> Result<(), (&'static str, &'static str)> {
    let deadline = tokio::time::Instant::now() + crate::server::DB_PREFLIGHT_TIMEOUT;
    crate::recheck_execution_principal(call.runtime, Some(call.keys), Some(call.session), call.token, deadline).await?;
    // SEC-02: a stream of a tenant ends when the tenant no longer has this member, even if the extension is silent.
    crate::recheck_tenant(call.runtime, deadline).await.map_err(|code| (code, "tenant 멤버십이 폐기됨"))?;
    let Some(pool) = call.runtime.db_pool.as_ref() else { return Err(("WIRE.DB_UNAVAILABLE", "DB pool 설정 없음")) };
    let db = pool.acquire_until(deadline).await.map_err(|_| ("WIRE.DB_UNAVAILABLE", "정책 재평가 연결 실패"))?;
    let now = tokio::time::timeout_at(deadline, db.query_one("SELECT clock_timestamp()::text", &[]))
        .await
        .map_err(|_| ("WIRE.DB_UNAVAILABLE", "정책 재평가 기한 초과"))?
        .map_err(|_| ("WIRE.DB_UNAVAILABLE", "정책 재평가 실패"))?
        .get::<_, String>(0);
    let caller = Caller { actor_id: Some(call.session.actor_id), now };
    let result = crate::operation::authorize(&db, call.facts, call.name, call.input, &caller, call.wire).await;
    let _ = db.release().await;
    match result {
        Ok(()) => Ok(()),
        Err(error) if error.code == "WIRE.ACCESS_DENIED" => Err(("WIRE.ACCESS_DENIED", "stream 실행 정책이 더는 허용하지 않음")),
        Err(_) => Err(("WIRE.DB_UNAVAILABLE", "정책 재평가 실패")),
    }
}

/// What the worker side sees as the caller's connection: a chunk resolves only after the frame was written and flushed.
struct ChannelSink {
    frames: tokio::sync::mpsc::Sender<Frame>,
}

/// A chunk with its sequence number and the acknowledgement the writer sends once the frame was flushed.
type Frame = (u64, Value, tokio::sync::oneshot::Sender<Result<(), Reject>>);

impl StreamSink for ChannelSink {
    fn chunk<'a>(&'a mut self, seq: u64, chunk: &'a Value) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), Reject>> + Send + 'a>> {
        Box::pin(async move {
            let cancelled = || Reject { code: "WIRE.STREAM_CANCELLED", msg: "stream 수신자가 없음".into() };
            let (ack, delivered) = tokio::sync::oneshot::channel();
            self.frames.send((seq, chunk.clone(), ack)).await.map_err(|_| cancelled())?;
            delivered.await.map_err(|_| cancelled())?
        })
    }
}

fn shape_failure(error: Reject) -> Value {
    match error.code {
        "WIRE.EXTENSION_REJECTED" | "WIRE.EXTENSION_ERROR" => crate::read_extension_failure(error, "stream 확장 실행 실패"),
        _ => failure(error.code, &error.msg),
    }
}

/// Handles one `/operation/stream` request whose route-level checks passed. Returns when the response is complete.
pub(crate) async fn serve<W, R>(w: &mut Response<W>, rd: &mut R, call: StreamCall<'_>)
where
    W: AsyncWriteExt + Unpin,
    R: AsyncRead + Unpin,
{
    let started = std::time::Instant::now();
    let options = call.runtime.infrastructure.streams;
    let operation = &call.facts["operations"][call.name];
    let deadline_ms = operation["deadlineMs"].as_u64().unwrap_or(1000);
    let reply_json = |value: Value| value.to_string();

    // Start authorization and everything else that can still be answered as ordinary JSON.
    let setup_deadline = tokio::time::Instant::now() + crate::server::DB_PREFLIGHT_TIMEOUT;
    let Some(pool) = call.runtime.db_pool.as_ref() else {
        return crate::reply(w, &reply_json(failure("WIRE.DB_UNAVAILABLE", "DB pool 설정 없음"))).await;
    };
    let db = match pool.acquire_until(setup_deadline).await {
        Ok(db) => db,
        Err(_) => return crate::reply(w, &reply_json(failure("WIRE.DB_UNAVAILABLE", "DB 연결 또는 pool checkout 기한 초과"))).await,
    };
    if let Some(fence) = &call.runtime.deployment {
        if let Err(result) = crate::check_deployment_fence(&db, call.facts, fence, setup_deadline).await {
            std::mem::drop(db);
            return crate::reply(w, &result.to_string()).await;
        }
    }
    let now = match tokio::time::timeout_at(setup_deadline, db.query_one("SELECT clock_timestamp()::text", &[])).await {
        Ok(Ok(row)) => row.get::<_, String>(0),
        _ => return crate::reply(w, &reply_json(failure("WIRE.DB_UNAVAILABLE", "실행 전 DB 조회 실패"))).await,
    };
    let caller = Caller { actor_id: Some(call.session.actor_id), now };
    if let Err(error) = crate::operation::authorize(&db, call.facts, call.name, call.input, &caller, call.wire).await {
        let _ = db.release().await;
        crate::metrics::observe_operation(call.name, 400, Some(error.code), started.elapsed());
        return crate::reply(w, &reply_json(failure(error.code, &error.msg))).await;
    }
    let _ = db.release().await;
    let (Some(config), launch) = (call.runtime.extensions.as_ref(), &call.runtime.infrastructure.worker_launch) else {
        return crate::reply(w, &reply_json(failure("WIRE.NOT_FOUND", "stream은 서버 worker 설정이 필요함"))).await;
    };
    // An operation that declared `effect managed` with outbound access gets the host that serves it; everything else has none.
    let outbound = operation["effect"] == "managed"
        && operation["access"]
            .as_object()
            .is_some_and(|access| access.keys().any(|capability| capability.starts_with("http.") || capability.starts_with("model.")));
    let mut host = if outbound {
        match OutboundHost::new(
            call.runtime.clone(),
            spike_v3_write::tenant_ctx::bind_owner(format!("actor:{}", call.session.actor_id)),
            call.name.to_owned(),
        ) {
            Ok(host) => Some(host),
            Err(error) => return crate::reply(w, &reply_json(failure(error.code, &error.msg))).await,
        }
    } else {
        None
    };
    let mut worker = match spike_v4_worker::Worker::try_start_configured(config.lang, config.dir.to_str().unwrap_or_default(), launch.clone()).await {
        Ok(worker) => worker,
        Err(_) => return crate::reply(w, &reply_json(failure("WIRE.WORKER_FAILED", "공식 worker 실행 실패"))).await,
    };

    // From here on the response is an event stream.
    if let Err(error) = crate::realtime::send_sse_headers(&mut crate::trace::HeadTap::new(&mut w.writer, &mut w.trace), w.origin.as_deref()).await {
        crate::log_line!("{{\"event\":\"stream_write_failed\",\"transport\":\"sse\",\"kind\":\"{:?}\"}}", error.kind());
        worker.stop().await;
        return;
    }
    let writer = &mut w.writer;
    let (mut terminal, connection_lost) = {
        let (frames, mut inbox) = tokio::sync::mpsc::channel(1);
        let mut sink = ChannelSink { frames };
        let invoke = tokio::time::timeout(
            Duration::from_millis(deadline_ms),
            spike_v4_worker::invoke_stream(
                &mut worker,
                call.facts,
                call.name,
                call.input,
                &caller,
                call.wire,
                &mut sink,
                host.as_mut().map(|host| host as &mut dyn StreamHost),
            ),
        );
        tokio::pin!(invoke);
        let mut keepalive = tokio::time::interval_at(tokio::time::Instant::now() + options.keepalive_interval, options.keepalive_interval);
        keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut recheck = tokio::time::interval_at(tokio::time::Instant::now() + options.recheck_interval, options.recheck_interval);
        recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_check = tokio::time::Instant::now();
        let mut probe = [0u8; 64];
        // The terminal outcome: Ok(outcome) is only reported as `done` after a last authorization check.
        let mut terminal: Result<StreamOutcome, Value> = Err(failure("WIRE.STREAM_CANCELLED", "stream이 끝나기 전에 연결이 닫힘"));
        let mut connection_lost = false;
        loop {
            tokio::select! {
                biased;
                result = &mut invoke => {
                    terminal = match result {
                        Ok(Ok(outcome)) => Ok(outcome),
                        Ok(Err(error)) => Err(shape_failure(error)),
                        Err(_) => Err(failure("WIRE.DEADLINE_EXCEEDED", "stream 기한 초과")),
                    };
                    break;
                }
                Some((seq, chunk, ack)) = inbox.recv() => {
                    // Enforce a revocation at the chunk boundary once the check is due; never write a frame to a revoked caller.
                    if last_check.elapsed() >= options.recheck_interval {
                        last_check = tokio::time::Instant::now();
                        if let Err((code, msg)) = still_authorized(&call).await {
                            let _ = ack.send(Err(Reject { code: "WIRE.STREAM_CANCELLED", msg: "권한이 폐기됨".into() }));
                            terminal = Err(failure(code, msg));
                            break;
                        }
                    }
                    let text = frame("chunk", &json!({"seq": seq, "chunk": chunk}));
                    if write_frame(writer, &text, options.write_timeout).await {
                        let _ = ack.send(Ok(()));
                    } else {
                        let _ = ack.send(Err(Reject { code: "WIRE.STREAM_CANCELLED", msg: "수신자가 프레임을 받지 않음".into() }));
                        connection_lost = true;
                        break;
                    }
                }
                _ = keepalive.tick() => {
                    if !write_frame(writer, ": keepalive\n\n", options.write_timeout).await {
                        connection_lost = true;
                        break;
                    }
                }
                _ = recheck.tick() => {
                    last_check = tokio::time::Instant::now();
                    if let Err((code, msg)) = still_authorized(&call).await {
                        terminal = Err(failure(code, msg));
                        break;
                    }
                }
                read = rd.read(&mut probe) => {
                    // The request body was consumed before the stream started: a read that ends is the client going away.
                    if matches!(read, Ok(0) | Err(_)) {
                                                connection_lost = true;
                        break;
                    }
                }
            }
        }
        (terminal, connection_lost)
    };
    // Stop the worker before the terminal frame, so a frame is never followed by more extension activity.
    let stopped = worker.stop_checked().await;
    if let Some(host) = host.as_mut() {
        host.finish("cancelled").await;
    }
    let mut code = None;
    if !connection_lost {
        // A success is reported only if the caller still holds access at the terminal frame (the result boundary).
        if terminal.is_ok() {
            if let Err((c, m)) = still_authorized(&call).await {
                terminal = Err(failure(c, m));
            }
        }
        if terminal.is_ok() && stopped.is_err() {
            terminal = Err(failure("WIRE.WORKER_FAILED", "worker 종료 확인 실패"));
        }
        let text = match &terminal {
            Ok(outcome) => {
                let mut done = json!({"ok": true, "output": outcome.output, "chunks": outcome.chunks, "bytes": outcome.bytes});
                if let Some(fingerprint) = call.fingerprint {
                    done["contractFingerprint"] = json!(fingerprint);
                }
                frame("done", &done)
            }
            Err(error) => {
                code = error["code"].as_str().map(str::to_owned);
                frame("error", error)
            }
        };
        let _ = write_frame(writer, &text, options.write_timeout).await;
    } else {
        code = Some("WIRE.STREAM_CANCELLED".to_owned());
    }
    crate::metrics::observe_operation(call.name, if code.is_none() { 200 } else { 400 }, code.as_deref(), started.elapsed());
}
