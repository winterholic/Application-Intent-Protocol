//! Outbound streaming from a named integration: the provider's response is read frame by frame as the caller asks for the next one.
//!
//! A stream endpoint reuses everything a fixed endpoint is (server-chosen URL and method, DNS answers vetted and pinned, secret header
//! or OAuth token the caller never sees, circuit breaker, request size cap) and adds what a long response needs: a frame format
//! (SSE `data:` events or NDJSON lines), a cap per frame, a cap on frames and on total bytes, and a deadline for the whole response.
//!
//! The reader is pull-based. Nothing is read from the socket until the caller asks for the next frame, so a slow consumer stops the
//! provider through TCP flow control instead of growing a buffer here, and dropping the handle closes the provider request.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamFormat {
    /// `text/event-stream`: the `data:` lines of each event are one JSON value. A `data: [DONE]` event ends the stream normally.
    Sse,
    /// Newline-delimited JSON: each non-empty line is one JSON value.
    Ndjson,
}

impl StreamFormat {
    pub fn label(self) -> &'static str {
        match self {
            StreamFormat::Sse => "sse",
            StreamFormat::Ndjson => "ndjson",
        }
    }
}

pub const MAX_STREAM_FRAMES: usize = 1_000_000;
/// The cap on all frame bytes of one response; a fixed endpoint's reply is capped at `MAX_BODY_BYTES` instead.
pub const MAX_STREAM_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_STREAM_TIMEOUT: Duration = Duration::from_secs(600);
const MAX_REFUSAL_BODY_BYTES: usize = 64 * 1024;

/// A streaming endpoint. `endpoint.timeout` bounds connecting and the response headers; `stream_timeout` bounds the whole response,
/// and `endpoint.max_response_bytes` is the cap on all frame bytes together.
pub struct StreamEndpointConfig {
    pub endpoint: EndpointConfig,
    pub format: StreamFormat,
    pub max_frame_bytes: usize,
    pub max_frames: usize,
    pub stream_timeout: Duration,
}

pub(super) struct StreamEndpoint {
    pub(super) endpoint: Endpoint,
    format: StreamFormat,
    max_frame_bytes: usize,
    max_frames: usize,
    stream_timeout: Duration,
}

impl StreamEndpoint {
    pub(super) fn format(&self) -> StreamFormat {
        self.format
    }
}

impl Broker {
    /// Adds streaming endpoints. Their names share the endpoint namespace (`access http.<name>`), and their configuration joins the
    /// fingerprint, so a changed destination, secret, format or limit fences old durable work like any other endpoint change.
    pub fn with_streams(mut self, streams: Vec<StreamEndpointConfig>) -> Result<Self, Error> {
        let mut entries = Vec::new();
        for mut config in streams {
            let total_bytes = config.endpoint.max_response_bytes;
            let limits = EndpointLimits {
                timeout: config.endpoint.timeout,
                request_bytes: config.endpoint.max_request_bytes,
                response_bytes: total_bytes,
            };
            let stream_limits = StreamLimits {
                frame_bytes: config.max_frame_bytes,
                frames: config.max_frames,
                timeout: config.stream_timeout,
            };
            if limits.problem(true).is_some() || stream_limits.problem(&limits).is_some()
                || self.endpoints.contains_key(&config.endpoint.name) || self.webhooks.contains_key(&config.endpoint.name)
            {
                return Err(Error::InvalidConfiguration);
            }
            let endpoint_digest = fingerprint(std::slice::from_ref(&config.endpoint))?;
            entries.push(serde_json::json!([
                config.endpoint.name,
                endpoint_digest,
                config.format.label(),
                config.max_frame_bytes,
                config.max_frames,
                config.stream_timeout.as_millis()
            ]));
            // `build_endpoint` bounds a reply by the fixed-endpoint cap; a stream's own cap is applied after it validated the rest.
            config.endpoint.max_response_bytes = total_bytes.min(MAX_BODY_BYTES);
            let (name, mut endpoint) = build_endpoint(config.endpoint)?;
            endpoint.max_response_bytes = total_bytes;
            let stream = StreamEndpoint {
                endpoint,
                format: config.format,
                max_frame_bytes: config.max_frame_bytes,
                max_frames: config.max_frames,
                stream_timeout: config.stream_timeout,
            };
            if self.streams.insert(name, stream).is_some() {
                return Err(Error::InvalidConfiguration);
            }
        }
        if !entries.is_empty() {
            entries.sort_by_key(|entry| entry[0].as_str().unwrap_or_default().to_string());
            let canonical = serde_json::to_vec(&(&self.fingerprint, "aip-stream-endpoint-v1", entries)).map_err(|_| Error::InvalidConfiguration)?;
            self.fingerprint = Sha256::digest(canonical).iter().map(|byte| format!("{byte:02x}")).collect();
        }
        Ok(self)
    }

    /// Whether `name` is a streaming endpoint (opened with `open_stream`, not `call`).
    pub fn is_stream(&self, name: &str) -> bool {
        self.streams.contains_key(name)
    }

    /// Sends the request of streaming endpoint `name` and returns once the response headers arrived. Frames are then read one at a
    /// time with [`StreamResponse::next`]. Errors before the response are certain not-sent outcomes (`NotSent`, `CircuitOpen`,
    /// `TokenUnavailable`, `InvalidQuery`, `RequestTooLarge`) or `Transport`, which leaves it unknown whether the provider acted.
    pub async fn open_stream(self: &Arc<Self>, name: &str, input: &Value, key: Option<&str>) -> Result<StreamResponse, Error> {
        self.open_stream_as(name, input, key, None).await
    }

    /// Like `open_stream`, naming the principal the stream is opened for (selects its outbound rate bucket, HTTP-11).
    pub async fn open_stream_as(
        self: &Arc<Self>,
        name: &str,
        input: &Value,
        key: Option<&str>,
        principal: Option<&str>,
    ) -> Result<StreamResponse, Error> {
        let stream = self.streams.get(name).ok_or(Error::UnknownEndpoint)?;
        let endpoint = &stream.endpoint;
        if key.is_some_and(|value| value.is_empty() || value.len() > MAX_EFFECT_KEY_BYTES || value.chars().any(char::is_control)) {
            return Err(Error::InvalidConfiguration);
        }
        let client = endpoint.pinned.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).client.clone();
        let mut request = endpoint_request(endpoint, &client, name, input, key, stream.stream_timeout)?;
        request = request.header(
            ACCEPT,
            match stream.format {
                StreamFormat::Sse => "text/event-stream",
                StreamFormat::Ndjson => "application/x-ndjson",
            },
        );
        let generation = match &endpoint.breaker {
            Some(breaker) => Some(breaker.admit(endpoint.timeout.saturating_mul(2)).ok_or(Error::CircuitOpen)?),
            None => None,
        };
        // Until the response arrives, an early exit frees a half-open trial that never reached the provider.
        let mut guard = BreakerGuard { broker: self.clone(), name: name.to_owned(), generation, dispatched: false, finished: false };
        // The same outbound limit as a fixed endpoint: after the breaker, before the token request and the send.
        self.admit_egress(name, principal).await?;
        let bearer = if let Some(oauth) = &endpoint.oauth {
            let token = oauth.bearer().await?;
            request = request.header(AUTHORIZATION, token.header.clone());
            Some(token)
        } else {
            None
        };
        let request = build_outbound_request(request)?;
        guard.dispatched = true;
        let started = Instant::now();
        let headers = tokio::time::timeout(endpoint.timeout, client.execute(request))
            .await
            .map_err(|_| Error::Transport("HTTP response headers timed out".into()))?;
        let response = headers.map_err(dispatch_error)?;
        let status = response.status().as_u16();
        if status == 401
            && let (Some(oauth), Some(token)) = (&endpoint.oauth, &bearer)
        {
            oauth.invalidate(token);
        }
        let retry_after_seconds = retry_after_hint(response.headers());
        let mut handle = StreamResponse {
            response: Some(response),
            status,
            retry_after_seconds,
            format: stream.format,
            max_frame_bytes: stream.max_frame_bytes,
            max_frames: stream.max_frames,
            max_bytes: endpoint.max_response_bytes,
            deadline: started + stream.stream_timeout,
            buffer: Vec::new(),
            data: Vec::new(),
            frames: 0,
            bytes: 0,
            finished: false,
            refusal: None,
            guard,
        };
        if !(200..300).contains(&status) {
            // A provider refusal is an answer, like a non-2xx reply of a fixed endpoint: its (bounded) body is the only "frame" of
            // the summary, and no frames are delivered.
            let response = handle.response.take().expect("response present");
            let body = tokio::time::timeout(endpoint.timeout, read_bounded(response, MAX_REFUSAL_BODY_BYTES.min(endpoint.max_response_bytes)))
                .await
                .map_err(|_| Error::Transport("HTTP response body timed out".into()))??;
            handle.refusal = Some(if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap_or(Value::Null) });
            handle.finish(status >= 500);
        }
        Ok(handle)
    }
}

/// Reports the outcome of a stream to the endpoint's circuit breaker exactly once, and frees a half-open trial that never finished.
struct BreakerGuard {
    broker: Arc<Broker>,
    name: String,
    generation: Option<u64>,
    dispatched: bool,
    finished: bool,
}

impl BreakerGuard {
    fn breaker(&self) -> Option<&Breaker> {
        self.broker.streams.get(&self.name)?.endpoint.breaker.as_ref()
    }

    fn finish(&mut self, failed: bool) {
        if self.finished {
            return;
        }
        self.finished = true;
        if let (Some(breaker), Some(generation)) = (self.breaker(), self.generation) {
            breaker.record(generation, failed);
        }
    }
}

impl Drop for BreakerGuard {
    fn drop(&mut self) {
        if !self.finished
            && let (Some(breaker), Some(generation)) = (self.breaker(), self.generation)
        {
            if self.dispatched {
                breaker.cancel_dispatched(generation);
            } else {
                breaker.abandon(generation);
            }
        }
    }
}

/// An open provider response. Dropping it closes the connection.
pub struct StreamResponse {
    response: Option<reqwest::Response>,
    status: u16,
    retry_after_seconds: Option<u64>,
    format: StreamFormat,
    max_frame_bytes: usize,
    max_frames: usize,
    max_bytes: usize,
    deadline: Instant,
    buffer: Vec<u8>,
    /// Pending `data:` lines of the SSE event being read.
    data: Vec<Vec<u8>>,
    frames: usize,
    bytes: usize,
    finished: bool,
    refusal: Option<Value>,
    guard: BreakerGuard,
}

impl StreamResponse {
    pub fn status(&self) -> u16 {
        self.status
    }

    pub fn frames(&self) -> usize {
        self.frames
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// What is known about the response: status, the frames and bytes delivered, and for a non-2xx answer the provider's body.
    pub fn summary(&self) -> Value {
        let mut summary = serde_json::json!({"status": self.status, "frames": self.frames, "bytes": self.bytes});
        if let Some(body) = &self.refusal {
            summary["body"] = body.clone();
        }
        if let Some(seconds) = self.retry_after_seconds {
            summary["retryAfterSeconds"] = serde_json::json!(seconds);
        }
        summary
    }

    fn finish(&mut self, failed: bool) {
        self.finished = true;
        self.guard.finish(failed);
    }

    /// The next frame, or `None` when the provider ended the response cleanly (the final `[DONE]` event, or the end of the body).
    /// A cut connection, a frame over the cap, more frames or bytes than configured, a frame that is not JSON and the whole-response
    /// deadline are errors; after one the response yields no more frames, and what the provider did is unknown.
    pub async fn next(&mut self) -> Result<Option<Value>, Error> {
        if self.finished {
            return Ok(None);
        }
        let result = self.read_frame().await;
        match &result {
            Ok(Some(_)) => {}
            Ok(None) => self.finish(self.status >= 500),
            Err(_) => {
                self.response = None;
                self.finish(true);
            }
        }
        result
    }

    async fn read_frame(&mut self) -> Result<Option<Value>, Error> {
        loop {
            if let Some(payload) = self.take_payload()? {
                if self.format == StreamFormat::Sse && payload == b"[DONE]" {
                    self.response = None;
                    return Ok(None);
                }
                if self.frames >= self.max_frames {
                    return Err(Error::ResponseTooLarge);
                }
                let value = serde_json::from_slice(&payload).map_err(|_| Error::InvalidJsonResponse)?;
                self.frames += 1;
                return Ok(Some(value));
            }
            let Some(response) = self.response.as_mut() else { return self.end_of_body() };
            let chunk = tokio::time::timeout_at(self.deadline.into(), response.chunk())
                .await
                .map_err(|_| Error::Transport("stream deadline exceeded".into()))?
                .map_err(|_| Error::Transport("HTTP transport failed".into()))?;
            match chunk {
                Some(chunk) => {
                    self.bytes += chunk.len();
                    if self.bytes > self.max_bytes {
                        return Err(Error::ResponseTooLarge);
                    }
                    self.buffer.extend_from_slice(&chunk);
                    // A frame that has not ended yet must still fit in a frame.
                    if self.buffer.len() > self.max_frame_bytes.saturating_add(2) && !self.buffer.contains(&b'\n') {
                        return Err(Error::ResponseTooLarge);
                    }
                }
                None => self.response = None,
            }
        }
    }

    /// The body ended: whatever is still buffered must be a complete frame.
    fn end_of_body(&mut self) -> Result<Option<Value>, Error> {
        match self.format {
            StreamFormat::Ndjson => {
                let line = std::mem::take(&mut self.buffer);
                let line = line.strip_suffix(b"\r").unwrap_or(&line);
                if line.is_empty() {
                    return Ok(None);
                }
                if self.frames >= self.max_frames {
                    return Err(Error::ResponseTooLarge);
                }
                let value = serde_json::from_slice(line).map_err(|_| Error::InvalidJsonResponse)?;
                self.frames += 1;
                Ok(Some(value))
            }
            // An event that was not closed by its blank line is a cut stream, not a frame.
            StreamFormat::Sse if self.buffer.is_empty() && self.data.is_empty() => Ok(None),
            StreamFormat::Sse => Err(Error::InvalidJsonResponse),
        }
    }

    /// One complete payload from the buffered bytes, if there is one.
    fn take_payload(&mut self) -> Result<Option<Vec<u8>>, Error> {
        loop {
            let Some(end) = self.buffer.iter().position(|byte| *byte == b'\n') else { return Ok(None) };
            let mut line: Vec<u8> = self.buffer.drain(..=end).collect();
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            if line.len() > self.max_frame_bytes {
                return Err(Error::ResponseTooLarge);
            }
            match self.format {
                StreamFormat::Ndjson => {
                    if !line.is_empty() {
                        return Ok(Some(line));
                    }
                }
                StreamFormat::Sse => {
                    if line.is_empty() {
                        if self.data.is_empty() {
                            continue;
                        }
                        let payload = self.data.join(&b'\n');
                        self.data.clear();
                        return Ok(Some(payload));
                    }
                    if line.first() == Some(&b':') {
                        continue;
                    }
                    let (field, value) = match line.iter().position(|byte| *byte == b':') {
                        Some(colon) => {
                            let value = &line[colon + 1..];
                            (&line[..colon], value.strip_prefix(b" ").unwrap_or(value))
                        }
                        None => (&line[..], &line[line.len()..]),
                    };
                    if field == b"data" {
                        self.data.push(value.to_vec());
                        if self.data.iter().map(Vec::len).sum::<usize>() + self.data.len() > self.max_frame_bytes {
                            return Err(Error::ResponseTooLarge);
                        }
                    }
                    // `event`, `id` and `retry` carry nothing the typed frame needs.
                }
            }
        }
    }
}
