//! OpenTelemetry Protocol (OTLP/HTTP) exporter for traces and metrics.
//!
//! Spans and metric snapshots are exported over HTTP using standard OTLP JSON payload format
//! (`/v1/traces` and `/v1/metrics`).
//!
//! Configuration is optional (default off). When turned off, the exporter costs a single `Option` check.
//! When active, spans are passed through a bounded queue to a background task so observability
//! never blocks request handling.

use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, OnceLock,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::mpsc;

fn default_timeout_ms() -> u64 {
    5000
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OtlpConfig {
    pub endpoint: String,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_timeout_ms")]
    pub timeout_ms: u64,
}

impl OtlpConfig {
    pub fn validate(&self) -> std::io::Result<()> {
        let endpoint =
            reqwest::Url::parse(&self.endpoint).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid otlp.endpoint URL"))?;
        if !matches!(endpoint.scheme(), "http" | "https")
            || endpoint.host_str().is_none()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
        {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid otlp.endpoint authority or URL fields"));
        }
        if !(100..=60_000).contains(&self.timeout_ms) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "otlp.timeout_ms must be between 100 and 60000"));
        }
        let mut names = std::collections::HashSet::new();
        for (k, v) in &self.headers {
            if k.is_empty()
                || k.len() > 128
                || v.len() > 512
                || !names.insert(k.to_ascii_lowercase())
                || reqwest::header::HeaderName::from_bytes(k.as_bytes()).is_err()
                || reqwest::header::HeaderValue::from_str(v).is_err()
                || ["host", "content-length", "transfer-encoding", "content-type", "connection"].iter().any(|name| k.eq_ignore_ascii_case(name))
            {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "invalid otlp header name or value"));
            }
        }
        Ok(())
    }
}

/// Official OpenTelemetry trace.proto status code enum:
/// STATUS_CODE_UNSET = 0
/// STATUS_CODE_OK = 1
/// STATUS_CODE_ERROR = 2
/// (Note: do NOT confuse with SpanKind enum, where INTERNAL=1, SERVER=2, CLIENT=3)
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, serde::Serialize, serde::Deserialize)]
#[repr(i32)]
pub enum SpanStatusCode {
    Unset = 0,
    Ok = 1,
    Error = 2,
}

impl SpanStatusCode {
    pub const fn as_i32(self) -> i32 {
        self as i32
    }

    /// Map HTTP response status code to OTLP SpanStatusCode.
    /// 200..400 -> Ok (1)
    /// Some(_) (4xx, 5xx, etc.) -> Error (2)
    /// None (interrupted / unrecorded) -> Unset (0)
    pub fn from_http_status(status: Option<u16>) -> Self {
        match status {
            Some(s) if (200..400).contains(&s) => Self::Ok,
            Some(_) => Self::Error,
            None => Self::Unset,
        }
    }

    /// AIP can return a failed application envelope with HTTP 200. Preserve
    /// the transport status attribute while marking the span as a failure.
    pub fn from_request_outcome(status: Option<u16>, application_failed: bool) -> Self {
        if application_failed {
            Self::Error
        } else {
            Self::from_http_status(status)
        }
    }

    /// Map durable job outcome state to OTLP SpanStatusCode.
    /// "SUCCEEDED" -> Ok (1)
    /// "FAILED" | "CANCELLED" -> Error (2)
    /// _ ("RETRY", "PENDING", etc.) -> Unset (0)
    pub fn from_job_state(state: &str) -> Self {
        match state {
            "SUCCEEDED" => Self::Ok,
            "FAILED" | "CANCELLED" => Self::Error,
            _ => Self::Unset,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SpanData {
    pub trace_id: String,
    pub span_id: String,
    pub parent_span_id: Option<String>,
    pub name: String,
    pub kind: i32, // 1: INTERNAL, 2: SERVER, 3: CLIENT
    pub start_time_nanos: u64,
    pub end_time_nanos: u64,
    pub attributes: Vec<(String, Value)>,
    pub status_code: SpanStatusCode, // Official OTLP: 0=UNSET, 1=OK, 2=ERROR
    pub status_message: Option<String>,
}

pub struct OtlpExporter {
    tx: mpsc::Sender<SpanData>,
    dropped: Arc<AtomicU64>,
}

/// Process-wide cumulative queue-overflow count, also exposed by the metrics exporters.
pub fn dropped_span_count() -> u64 {
    crate::metrics::dropped_span_count()
}

impl OtlpExporter {
    pub fn start(config: OtlpConfig) -> std::io::Result<Arc<Self>> {
        config.validate()?;
        let (tx, mut rx) = mpsc::channel::<SpanData>(4096);
        let dropped = Arc::new(AtomicU64::new(0));
        let dropped_bg = dropped.clone();

        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_millis(config.timeout_ms))
            .build()
            .map_err(|_| std::io::Error::other("OTLP HTTP client configuration failed"))?;

        let traces_url = format!("{}/v1/traces", config.endpoint.trim_end_matches('/'));
        let metrics_url = format!("{}/v1/metrics", config.endpoint.trim_end_matches('/'));
        let headers = config.headers;

        tokio::spawn(async move {
            // Keep one bounded in-flight request per signal. A stalled metrics
            // collector must not prevent trace queue draining (or vice versa).
            let trace_loop = async {
                let mut span_batch: Vec<SpanData> = Vec::with_capacity(64);
                let mut trace_flush_interval = tokio::time::interval(Duration::from_millis(500));
                trace_flush_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

                loop {
                    tokio::select! {
                        maybe_span = rx.recv() => {
                            match maybe_span {
                                Some(span) => {
                                    span_batch.push(span);
                                    if span_batch.len() >= 64 {
                                        send_traces(&client, &traces_url, &headers, std::mem::take(&mut span_batch)).await;
                                    }
                                }
                                None => {
                                    // Channel closed, flush remaining spans and exit
                                    if !span_batch.is_empty() {
                                        send_traces(&client, &traces_url, &headers, std::mem::take(&mut span_batch)).await;
                                    }
                                    break;
                                }
                            }
                        }
                        _ = trace_flush_interval.tick() => {
                            if !span_batch.is_empty() {
                                send_traces(&client, &traces_url, &headers, std::mem::take(&mut span_batch)).await;
                            }
                        }
                    }

                    let d = dropped_bg.swap(0, Ordering::Relaxed);
                    if d > 0 {
                        crate::log_line!("{{\"event\":\"otlp_spans_dropped\",\"count\":{d}}}");
                    }
                }
            };
            let metric_loop = async {
                let mut interval = tokio::time::interval(Duration::from_secs(2));
                interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                loop {
                    interval.tick().await;
                    send_metrics(&client, &metrics_url, &headers).await;
                }
            };
            // Closing the trace channel still flushes remaining spans and ends
            // the exporter. Metrics are best-effort snapshots, not a queue.
            tokio::select! {
                _ = trace_loop => {}
                _ = metric_loop => {}
            }
        });

        Ok(Arc::new(Self { tx, dropped }))
    }

    /// Enqueues one finished span. Never blocks the caller task.
    pub fn export_span(&self, span: SpanData) {
        if self.tx.try_send(span).is_err() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            crate::metrics::observe_otlp_span_drop();
        }
    }
}

pub fn now_nanos() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64
}

pub fn random_span_id() -> String {
    loop {
        let id = uuid::Uuid::new_v4();
        let raw = &id.as_bytes()[..8];
        if raw.iter().any(|b| *b != 0) {
            return raw.iter().map(|b| format!("{b:02x}")).collect();
        }
    }
}

// AIP counters are process-local. A distinct resource per process prevents
// concurrent replicas or a restarted process from sharing a cumulative stream.
// The ID is generated once; it contains no hostname, PID, tenant or secret.
fn resource_attributes() -> Value {
    static INSTANCE_ID: OnceLock<String> = OnceLock::new();
    let instance = INSTANCE_ID.get_or_init(|| uuid::Uuid::new_v4().to_string());
    json!([
        {"key":"service.name","value":{"stringValue":"aip-service"}},
        {"key":"service.instance.id","value":{"stringValue":instance}}
    ])
}

fn to_otlp_value(val: &Value) -> Value {
    match val {
        Value::String(s) => json!({ "stringValue": s }),
        Value::Bool(b) => json!({ "boolValue": b }),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                json!({ "intValue": i })
            } else if let Some(f) = n.as_f64() {
                json!({ "doubleValue": f })
            } else {
                json!({ "stringValue": n.to_string() })
            }
        }
        _ => json!({ "stringValue": val.to_string() }),
    }
}

// Collector acknowledgements are small; never retain or log arbitrary
// collector response bodies. OTLP partial success may reject data with HTTP 200.
const MAX_EXPORT_ACK_BYTES: usize = 64 * 1024;

#[derive(serde::Deserialize)]
struct AckFields {
    #[serde(rename = "partialSuccess", alias = "partial_success")]
    _partial: Option<PartialAckFields>,
}

#[derive(serde::Deserialize)]
struct PartialAckFields {
    #[serde(rename = "rejectedSpans", alias = "rejected_spans")]
    _spans: Option<Value>,
    #[serde(rename = "rejectedDataPoints", alias = "rejected_data_points")]
    _points: Option<Value>,
}

fn export_acknowledged(body: &[u8], rejected_field: &str, snake_field: &str) -> bool {
    // Preserve compatibility with collectors/proxies returning an empty 2xx.
    if body.is_empty() {
        return true;
    }
    // Value collapses duplicate JSON object keys; reject ambiguous recognized
    // acknowledgement fields before interpreting the bounded response.
    if serde_json::from_slice::<AckFields>(body).is_err() {
        return false;
    }
    let Ok(value) = serde_json::from_slice::<Value>(body) else { return false };
    let Some(object) = value.as_object() else { return false };
    let partial = match (object.get("partialSuccess"), object.get("partial_success")) {
        (Some(_), Some(_)) => return false,
        (Some(value), None) | (None, Some(value)) => value,
        (None, None) => return true,
    };
    if partial.is_null() {
        return true;
    }
    let Some(partial) = partial.as_object() else { return false };
    match (partial.get(rejected_field), partial.get(snake_field)) {
        (Some(_), Some(_)) => false,
        (Some(value), None) | (None, Some(value)) => value.as_u64() == Some(0) || value.as_str().is_some_and(|n| n.parse::<u64>() == Ok(0)),
        // A warning without rejected records is not a failed batch.
        (None, None) => true,
    }
}

async fn export_confirmed(request: reqwest::RequestBuilder, rejected_field: &str, snake_field: &str) -> bool {
    let Ok(mut response) = request.send().await else { return false };
    if !response.status().is_success() || response.content_length().is_some_and(|n| n > MAX_EXPORT_ACK_BYTES as u64) {
        return false;
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if chunk.len() <= MAX_EXPORT_ACK_BYTES.saturating_sub(body.len()) => body.extend_from_slice(&chunk),
            Ok(Some(_)) | Err(_) => return false,
            Ok(None) => return export_acknowledged(&body, rejected_field, snake_field),
        }
    }
}

async fn send_traces(client: &reqwest::Client, url: &str, headers: &HashMap<String, String>, spans: Vec<SpanData>) {
    if spans.is_empty() {
        return;
    }
    let otlp_spans: Vec<Value> = spans
        .into_iter()
        .map(|s| {
            let attrs: Vec<Value> = s
                .attributes
                .into_iter()
                .map(|(k, v)| {
                    json!({
                        "key": k,
                        "value": to_otlp_value(&v),
                    })
                })
                .collect();

            let mut span_obj = json!({
                "traceId": s.trace_id,
                "spanId": s.span_id,
                "name": s.name,
                "kind": s.kind,
                "startTimeUnixNano": s.start_time_nanos.to_string(),
                "endTimeUnixNano": s.end_time_nanos.to_string(),
                "attributes": attrs,
                "status": {
                    "code": s.status_code.as_i32(),
                }
            });

            if let Some(parent) = s.parent_span_id {
                span_obj["parentSpanId"] = json!(parent);
            }
            if let Some(msg) = s.status_message {
                span_obj["status"]["message"] = json!(msg);
            }

            span_obj
        })
        .collect();

    let payload = json!({
        "resourceSpans": [{
            "resource": {
                "attributes": resource_attributes()
            },
            "scopeSpans": [{
                "scope": {
                    "name": "aip",
                    "version": "0.1.0"
                },
                "spans": otlp_spans
            }]
        }]
    });

    let mut req = client.post(url).json(&payload);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    if !export_confirmed(req, "rejectedSpans", "rejected_spans").await {
        crate::metrics::observe_otlp_export_failure(crate::metrics::OtlpSignal::Traces);
    }
}

fn to_otlp_histogram_points(durations: &[crate::metrics::DurationHistogramData], attr_key: &str, now: &str) -> Vec<Value> {
    durations
        .iter()
        .map(|(label, buckets, count, sum)| {
            let mut explicit_bounds = Vec::new();
            let mut bucket_counts = Vec::new();
            let mut prev = 0u64;
            for (bound, cum) in buckets {
                explicit_bounds.push(*bound);
                bucket_counts.push(cum.saturating_sub(prev).to_string());
                prev = *cum;
            }
            bucket_counts.push(count.saturating_sub(prev).to_string());

            json!({
                "timeUnixNano": now,
                "count": count.to_string(),
                "sum": *sum,
                "bucketCounts": bucket_counts,
                "explicitBounds": explicit_bounds,
                "attributes": [
                    { "key": attr_key, "value": { "stringValue": label } }
                ]
            })
        })
        .collect()
}

fn operational_metrics(snap: &crate::metrics::MetricsSnapshot, now: &str) -> Vec<Value> {
    let mut metrics = Vec::new();
    metrics.push(json!({
        "name": "aip_request_log_dropped_total",
        "description": "Request log lines dropped from the bounded writer queue",
        "unit": "1",
        "sum": {
            "dataPoints": [{"timeUnixNano": now, "asInt": snap.request_log_dropped.to_string(), "attributes": []}],
            "aggregationTemporality": 2,
            "isMonotonic": true
        }
    }));
    let pool_points: Vec<Value> = snap
        .pool_outcomes
        .iter()
        .map(|((phase, result), count)| {
            json!({
                "timeUnixNano": now,
                "asInt": count.to_string(),
                "attributes": [
                    {"key": "phase", "value": {"stringValue": phase}},
                    {"key": "result", "value": {"stringValue": result}}
                ]
            })
        })
        .collect();
    metrics.push(json!({
        "name": "aip_db_pool_operations_total",
        "description": "PostgreSQL pool lifecycle outcomes",
        "unit": "1",
        "sum": {"dataPoints": pool_points, "aggregationTemporality": 2, "isMonotonic": true}
    }));

    let mysql_points: Vec<Value> = snap
        .mysql_pool_acquisitions
        .iter()
        .map(|((kind, result), count)| {
            json!({
                "timeUnixNano": now,
                "asInt": count.to_string(),
                "attributes": [
                    {"key": "kind", "value": {"stringValue": kind}},
                    {"key": "result", "value": {"stringValue": result}}
                ]
            })
        })
        .collect();
    metrics.push(json!({
        "name": "aip_mysql_pool_acquisitions_total",
        "description": "MySQL bounded connection and transaction acquisition outcomes",
        "unit": "1",
        "sum": {"dataPoints": mysql_points, "aggregationTemporality": 2, "isMonotonic": true}
    }));
    let maintenance_points: Vec<Value> = snap
        .maintenance_outcomes
        .iter()
        .map(|((backend, lane, outcome), count)| {
            json!({
                "timeUnixNano": now,
                "asInt": count.to_string(),
                "attributes": [
                    {"key": "backend", "value": {"stringValue": backend}},
                    {"key": "lane", "value": {"stringValue": lane}},
                    {"key": "outcome", "value": {"stringValue": outcome}}
                ]
            })
        })
        .collect();
    metrics.push(json!({
        "name": "aip_job_supervisor_waits_total",
        "description": "Local durable supervisor waits by backend, lane and outcome",
        "unit": "1",
        "sum": {"dataPoints": maintenance_points, "aggregationTemporality": 2, "isMonotonic": true}
    }));
    let settlement_points: Vec<Value> = snap
        .settlement_events
        .iter()
        .map(|((backend, event), count)| {
            json!({
                "timeUnixNano": now,
                "asInt": count.to_string(),
                "attributes": [
                    {"key": "backend", "value": {"stringValue": backend}},
                    {"key": "event", "value": {"stringValue": event}}
                ]
            })
        })
        .collect();
    metrics.push(json!({
        "name": "aip_job_settlement_events_total",
        "description": "Local durable settlement events by backend",
        "unit": "1",
        "sum": {"dataPoints": settlement_points, "aggregationTemporality": 2, "isMonotonic": true}
    }));
    let in_flight_points: Vec<Value> = snap
        .pool_in_flight
        .iter()
        .map(|(phase, count)| {
            json!({
                "timeUnixNano": now,
                "asInt": count.to_string(),
                "attributes": [{"key": "phase", "value": {"stringValue": phase}}]
            })
        })
        .collect();
    metrics.push(json!({
        "name": "aip_db_pool_in_flight",
        "description": "Polled PostgreSQL pool operations still in progress",
        "unit": "1",
        "gauge": {"dataPoints": in_flight_points}
    }));
    metrics.push(json!({
        "name": "aip_db_pool_operation_duration_seconds",
        "description": "PostgreSQL acquire or release operation elapsed time, including cancellations",
        "unit": "s",
        "histogram": {
            "dataPoints": to_otlp_histogram_points(&snap.pool_phase_durations, "phase", now),
            "aggregationTemporality": 2
        }
    }));
    let mysql_in_flight_points: Vec<Value> = snap
        .mysql_pool_in_flight
        .iter()
        .map(|(kind, count)| {
            json!({
                "timeUnixNano": now,
                "asInt": count.to_string(),
                "attributes": [{"key": "kind", "value": {"stringValue": kind}}]
            })
        })
        .collect();
    metrics.push(json!({
        "name": "aip_mysql_pool_in_flight",
        "description": "Polled MySQL acquisition operations still in progress",
        "unit": "1",
        "gauge": {"dataPoints": mysql_in_flight_points}
    }));
    metrics.push(json!({
        "name": "aip_mysql_pool_acquisition_duration_seconds",
        "description": "MySQL connection or transaction acquisition elapsed time, including cancellations",
        "unit": "s",
        "histogram": {
            "dataPoints": to_otlp_histogram_points(&snap.mysql_pool_acquisition_durations, "kind", now),
            "aggregationTemporality": 2
        }
    }));
    metrics
}

fn signal_failure_metric(snap: &crate::metrics::MetricsSnapshot, now: &str) -> Value {
    let points: Vec<Value> = snap
        .otlp_signal_failures
        .iter()
        .map(|(signal, count)| {
            json!({
                "timeUnixNano": now,
                "asInt": count.to_string(),
                "attributes": [{"key": "signal", "value": {"stringValue": signal}}]
            })
        })
        .collect();
    json!({
        "name": "aip_otlp_signal_export_failures_total",
        "description": "Failed OTLP HTTP batches by signal",
        "unit": "1",
        "sum": {"dataPoints": points, "aggregationTemporality": 2, "isMonotonic": true}
    })
}

async fn send_metrics(client: &reqwest::Client, url: &str, headers: &HashMap<String, String>) {
    let snap = crate::metrics::snapshot();
    let now = now_nanos().to_string();

    let mut metrics: Vec<Value> = Vec::new();

    if snap.otlp_spans_dropped > 0 {
        metrics.push(json!({
            "name": "aip_otlp_spans_dropped_total",
            "description": "Spans dropped because the OTLP export queue was full or closed",
            "unit": "1",
            "sum": {
                "dataPoints": [{"timeUnixNano": now, "asInt": snap.otlp_spans_dropped.to_string(), "attributes": []}],
                "aggregationTemporality": 2,
                "isMonotonic": true
            }
        }));
    }

    metrics.push(json!({
        "name": "aip_otlp_export_failures_total",
        "description": "Failed OTLP HTTP export batches",
        "unit": "1",
        "sum": {
            "dataPoints": [{"timeUnixNano": now, "asInt": snap.otlp_export_failures.to_string(), "attributes": []}],
            "aggregationTemporality": 2,
            "isMonotonic": true
        }
    }));

    metrics.push(signal_failure_metric(&snap, &now));
    metrics.extend(operational_metrics(&snap, &now));

    // Requests counter
    if !snap.requests.is_empty() {
        let data_points: Vec<Value> = snap
            .requests
            .iter()
            .map(|((route, status, code), count)| {
                json!({
                    "timeUnixNano": now,
                    "asInt": count.to_string(),
                    "attributes": [
                        { "key": "route", "value": { "stringValue": route } },
                        { "key": "status", "value": { "intValue": *status as i64 } },
                        { "key": "code", "value": { "stringValue": code } }
                    ]
                })
            })
            .collect();

        metrics.push(json!({
            "name": "aip_requests_total",
            "description": "Finished HTTP requests by route, status and AIP error code",
            "unit": "1",
            "sum": {
                "dataPoints": data_points,
                "aggregationTemporality": 2, // AGGREGATION_TEMPORALITY_CUMULATIVE
                "isMonotonic": true
            }
        }));
    }

    // Request durations histogram
    if !snap.request_durations.is_empty() {
        let data_points = to_otlp_histogram_points(&snap.request_durations, "route", &now);
        metrics.push(json!({
            "name": "aip_request_duration_seconds",
            "description": "Finished HTTP request duration histogram by route",
            "unit": "s",
            "histogram": {
                "dataPoints": data_points,
                "aggregationTemporality": 2
            }
        }));
    }

    // Operations counter
    if !snap.operations.is_empty() {
        let data_points: Vec<Value> = snap
            .operations
            .iter()
            .map(|((op, status, code), count)| {
                json!({
                    "timeUnixNano": now,
                    "asInt": count.to_string(),
                    "attributes": [
                        { "key": "operation", "value": { "stringValue": op } },
                        { "key": "status", "value": { "intValue": *status as i64 } },
                        { "key": "code", "value": { "stringValue": code } }
                    ]
                })
            })
            .collect();

        metrics.push(json!({
            "name": "aip_operations_total",
            "description": "Finished operations by name, status and AIP error code",
            "unit": "1",
            "sum": {
                "dataPoints": data_points,
                "aggregationTemporality": 2,
                "isMonotonic": true
            }
        }));
    }

    // Operation durations histogram
    if !snap.operation_durations.is_empty() {
        let data_points = to_otlp_histogram_points(&snap.operation_durations, "operation", &now);
        metrics.push(json!({
            "name": "aip_operation_duration_seconds",
            "description": "Finished operation duration histogram by operation name",
            "unit": "s",
            "histogram": {
                "dataPoints": data_points,
                "aggregationTemporality": 2
            }
        }));
    }

    // Jobs counter
    if !snap.jobs.is_empty() {
        let data_points: Vec<Value> = snap
            .jobs
            .iter()
            .map(|((op, state, code), count)| {
                json!({
                    "timeUnixNano": now,
                    "asInt": count.to_string(),
                    "attributes": [
                        { "key": "operation", "value": { "stringValue": op } },
                        { "key": "state", "value": { "stringValue": state } },
                        { "key": "code", "value": { "stringValue": code } }
                    ]
                })
            })
            .collect();

        metrics.push(json!({
            "name": "aip_jobs_total",
            "description": "Finished durable job runs and attempts by operation, state and AIP error code",
            "unit": "1",
            "sum": {
                "dataPoints": data_points,
                "aggregationTemporality": 2,
                "isMonotonic": true
            }
        }));
    }

    // Job durations histogram
    if !snap.job_durations.is_empty() {
        let data_points = to_otlp_histogram_points(&snap.job_durations, "operation", &now);
        metrics.push(json!({
            "name": "aip_job_duration_seconds",
            "description": "Finished durable job execution duration histogram by operation name",
            "unit": "s",
            "histogram": {
                "dataPoints": data_points,
                "aggregationTemporality": 2
            }
        }));
    }

    let payload = json!({
        "resourceMetrics": [{
            "resource": {
                "attributes": resource_attributes()
            },
            "scopeMetrics": [{
                "scope": {
                    "name": "aip",
                    "version": "0.1.0"
                },
                "metrics": metrics
            }]
        }]
    });

    let mut req = client.post(url).json(&payload);
    for (k, v) in headers {
        req = req.header(k, v);
    }
    if !export_confirmed(req, "rejectedDataPoints", "rejected_data_points").await {
        crate::metrics::observe_otlp_export_failure(crate::metrics::OtlpSignal::Metrics);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "current_thread")]
    async fn queue_overflow_is_counted_in_the_prometheus_scrape() {
        fn count() -> Option<u64> {
            crate::metrics::render().lines().find_map(|line| line.strip_prefix("aip_otlp_spans_dropped_total ")?.parse().ok())
        }
        let before = count().unwrap_or(0);
        let exporter =
            OtlpExporter::start(OtlpConfig { endpoint: "http://127.0.0.1:19999".into(), headers: HashMap::new(), timeout_ms: 100 }).unwrap();
        // No await on this single-thread runtime: the consumer cannot drain the queue.
        for i in 0..5000 {
            exporter.export_span(SpanData {
                trace_id: format!("{:032x}", i + 1),
                span_id: format!("{:016x}", i + 1),
                parent_span_id: None,
                name: "queue-overflow".into(),
                kind: 1,
                start_time_nanos: 1,
                end_time_nanos: 2,
                attributes: vec![],
                status_code: SpanStatusCode::Ok,
                status_message: None,
            });
        }
        let after = count().expect("scrape must expose the dropped-span counter");
        assert_eq!(after - before, 5000 - 4096);
    }

    async fn request_line(stream: &mut tokio::net::TcpStream) -> String {
        use tokio::io::AsyncReadExt;
        let mut line = Vec::new();
        for _ in 0..512 {
            let byte = stream.read_u8().await.unwrap();
            line.push(byte);
            if byte == b'\n' {
                return String::from_utf8(line).unwrap();
            }
        }
        panic!("collector fixture request line exceeded its bound");
    }

    #[tokio::test]
    async fn stalled_metrics_request_does_not_block_trace_delivery() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let exporter =
            OtlpExporter::start(OtlpConfig { endpoint: format!("http://{address}"), headers: HashMap::new(), timeout_ms: 10_000 }).unwrap();
        let (mut metrics, _) = tokio::time::timeout(Duration::from_secs(4), listener.accept()).await.unwrap().unwrap();
        let line = tokio::time::timeout(Duration::from_secs(4), request_line(&mut metrics)).await.unwrap();
        assert!(line.starts_with("POST /v1/metrics "));
        // Leave the metrics request unacknowledged, while traces must progress.
        exporter.export_span(SpanData {
            trace_id: "00000000000000000000000000000001".into(),
            span_id: "0000000000000001".into(),
            parent_span_id: None,
            name: "collector-stall".into(),
            kind: 1,
            start_time_nanos: 1,
            end_time_nanos: 2,
            attributes: vec![],
            status_code: SpanStatusCode::Ok,
            status_message: None,
        });
        let (mut traces, _) = tokio::time::timeout(Duration::from_secs(4), listener.accept()).await.unwrap().unwrap();
        let line = tokio::time::timeout(Duration::from_secs(2), request_line(&mut traces)).await.unwrap();
        assert!(line.starts_with("POST /v1/traces "));
        drop(traces);
        drop(metrics);
        drop(exporter);
    }

    #[tokio::test]
    async fn stalled_trace_request_does_not_block_metric_delivery() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let exporter =
            OtlpExporter::start(OtlpConfig { endpoint: format!("http://{address}"), headers: HashMap::new(), timeout_ms: 10_000 }).unwrap();
        let (mut first, _) = tokio::time::timeout(Duration::from_secs(4), listener.accept()).await.unwrap().unwrap();
        let line = tokio::time::timeout(Duration::from_secs(2), request_line(&mut first)).await.unwrap();
        assert!(line.starts_with("POST /v1/metrics "));
        // Fail the initial metric export immediately; stall the next trace.
        drop(first);
        exporter.export_span(SpanData {
            trace_id: "00000000000000000000000000000001".into(),
            span_id: "0000000000000001".into(),
            parent_span_id: None,
            name: "collector-stall".into(),
            kind: 1,
            start_time_nanos: 1,
            end_time_nanos: 2,
            attributes: vec![],
            status_code: SpanStatusCode::Ok,
            status_message: None,
        });
        let (mut second, _) = tokio::time::timeout(Duration::from_secs(4), listener.accept()).await.unwrap().unwrap();
        let line = tokio::time::timeout(Duration::from_secs(2), request_line(&mut second)).await.unwrap();
        assert!(line.starts_with("POST /v1/traces "));
        let (mut metrics, _) = tokio::time::timeout(Duration::from_secs(4), listener.accept()).await.unwrap().unwrap();
        let line = tokio::time::timeout(Duration::from_secs(2), request_line(&mut metrics)).await.unwrap();
        assert!(line.starts_with("POST /v1/metrics "));
        drop(metrics);
        drop(second);
        drop(exporter);
    }

    #[tokio::test]
    async fn collector_trace_rejection_is_counted_by_signal() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer).await.unwrap();
            stream.write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await.unwrap();
        });
        let trace_count = || crate::metrics::snapshot().otlp_signal_failures.into_iter().find(|(signal, _)| signal == "traces").unwrap().1;
        let before = trace_count();
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        let span = SpanData {
            trace_id: "00000000000000000000000000000001".into(),
            span_id: "0000000000000001".into(),
            parent_span_id: None,
            name: "collector-rejection".into(),
            kind: 1,
            start_time_nanos: 1,
            end_time_nanos: 2,
            attributes: vec![],
            status_code: SpanStatusCode::Ok,
            status_message: None,
        };
        send_traces(&client, &format!("http://{address}/v1/traces"), &HashMap::new(), vec![span]).await;
        tokio::time::timeout(Duration::from_secs(3), task).await.unwrap().unwrap();
        assert!(trace_count() > before);
    }

    #[test]
    fn resource_identity_is_stable_and_contains_only_service_and_instance() {
        let attributes = resource_attributes();
        assert_eq!(attributes, resource_attributes());
        let entries = attributes.as_array().unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["key"], "service.name");
        assert_eq!(entries[0]["value"]["stringValue"], "aip-service");
        assert_eq!(entries[1]["key"], "service.instance.id");
        let instance = entries[1]["value"]["stringValue"].as_str().unwrap();
        assert_eq!(uuid::Uuid::parse_str(instance).unwrap().get_version_num(), 4);
    }

    #[test]
    fn ambiguous_duplicate_ack_fields_fail_closed() {
        for (field, snake) in [("rejectedSpans", "rejected_spans"), ("rejectedDataPoints", "rejected_data_points")] {
            for body in [
                format!(r#"{{"partialSuccess":{{"{field}":1}},"partialSuccess":{{"{field}":0}}}}"#),
                format!(r#"{{"partialSuccess":{{"{field}":1,"{field}":0}}}}"#),
                format!(r#"{{"partialSuccess":{{"{field}":null,"{field}":0}}}}"#),
                format!(r#"{{"partialSuccess":null,"partialSuccess":{{"{field}":0}}}}"#),
                format!(r#"{{"partial_success":{{"{snake}":1,"{snake}":0}}}}"#),
            ] {
                assert!(!export_acknowledged(body.as_bytes(), field, snake), "{body}");
            }
            for body in [
                "",
                "{}",
                r#"{"partialSuccess":null}"#,
                r#"{"partialSuccess":{"errorMessage":"warning"}}"#,
                r#"{"partialSuccess":{"futureField":123}}"#,
            ] {
                assert!(export_acknowledged(body.as_bytes(), field, snake), "{body}");
            }
            assert!(export_acknowledged(format!(r#"{{"partialSuccess":{{"{field}":"0"}}}}"#).as_bytes(), field, snake));
            assert!(!export_acknowledged(format!(r#"{{"partialSuccess":{{"{field}":null}}}}"#).as_bytes(), field, snake));
        }
    }

    #[test]
    fn collector_acknowledgement_detects_partial_rejections_without_logging_body() {
        for (field, snake) in [("rejectedSpans", "rejected_spans"), ("rejectedDataPoints", "rejected_data_points")] {
            for (body, expected) in [
                (String::new(), true),
                ("{}".into(), true),
                (r#"{"partialSuccess":null}"#.into(), true),
                (r#"{"partialSuccess":{"errorMessage":"warning"}}"#.into(), true),
                (format!(r#"{{"partialSuccess":{{"{field}":"0"}}}}"#), true),
                (format!(r#"{{"partial_success":{{"{snake}":0}}}}"#), true),
                (format!(r#"{{"partialSuccess":{{"{field}":"1"}}}}"#), false),
                (format!(r#"{{"partial_success":{{"{snake}":2}}}}"#), false),
                (format!(r#"{{"partialSuccess":{{"{field}":-1}}}}"#), false),
                (format!(r#"{{"partialSuccess":{{"{field}":"bad"}}}}"#), false),
                (r#"{"partialSuccess":[]}"#.into(), false),
                ("not-json".into(), false),
            ] {
                assert_eq!(export_acknowledged(body.as_bytes(), field, snake), expected, "{field}: {body}");
            }
        }
    }

    #[tokio::test]
    async fn collector_rejection_is_counted_as_an_export_failure() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("collector fixture listener");
        let address = listener.local_addr().expect("collector fixture address");
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.expect("collector fixture connection");
            let mut buffer = [0u8; 4096];
            let _ = stream.read(&mut buffer).await.expect("collector fixture request");
            stream
                .write_all(b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await
                .expect("collector fixture response");
        });
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().expect("collector test client");
        let before = crate::metrics::snapshot();
        send_metrics(&client, &format!("http://{address}/v1/metrics"), &HashMap::new()).await;
        tokio::time::timeout(Duration::from_secs(3), task).await.expect("collector fixture deadline").expect("collector fixture task");
        let after = crate::metrics::snapshot();
        assert!(after.otlp_export_failures > before.otlp_export_failures);
        let metrics_count =
            |snap: &crate::metrics::MetricsSnapshot| snap.otlp_signal_failures.iter().find(|(signal, _)| signal == "metrics").unwrap().1;
        assert!(metrics_count(&after) > metrics_count(&before));
    }

    #[tokio::test]
    async fn collector_http_acknowledgement_rejects_partial_and_oversized_responses() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().unwrap();
        for (body, confirmed) in [
            (r#"{"partialSuccess":{"rejectedDataPoints":"2"}}"#.to_owned(), false),
            (r#"{"partialSuccess":{"rejectedDataPoints":"0","errorMessage":"warning"}}"#.to_owned(), true),
            ("x".repeat(MAX_EXPORT_ACK_BYTES + 1), false),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let task = tokio::spawn(async move {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer).await.unwrap();
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                stream.write_all(head.as_bytes()).await.unwrap();
                // Oversized acknowledgement may be rejected before reading the body.
                let _ = stream.write_all(body.as_bytes()).await;
            });
            let request = client.post(format!("http://{addr}/v1/metrics")).json(&json!({}));
            assert_eq!(export_confirmed(request, "rejectedDataPoints", "rejected_data_points").await, confirmed);
            tokio::time::timeout(Duration::from_secs(3), task).await.unwrap().unwrap();
        }
    }

    #[test]
    fn signal_failure_metric_matches_the_aggregate_snapshot() {
        let snap = crate::metrics::snapshot();
        let metric = signal_failure_metric(&snap, "123");
        assert_eq!(metric["name"], "aip_otlp_signal_export_failures_total");
        assert_eq!(metric["sum"]["aggregationTemporality"], 2);
        assert_eq!(metric["sum"]["isMonotonic"], true);
        let points = metric["sum"]["dataPoints"].as_array().unwrap();
        assert_eq!(points.len(), 2);
        for (point, (signal, count)) in points.iter().zip(&snap.otlp_signal_failures) {
            assert_eq!(point["attributes"][0]["value"]["stringValue"], signal.as_str());
            assert_eq!(point["asInt"], count.to_string());
        }
        assert_eq!(points.iter().map(|p| p["asInt"].as_str().unwrap().parse::<u64>().unwrap()).sum::<u64>(), snap.otlp_export_failures);
    }

    #[test]
    fn operational_metrics_match_snapshot_and_are_cumulative() {
        let snap = crate::metrics::snapshot();
        let metrics = operational_metrics(&snap, "123");
        assert_eq!(metrics.len(), 9);
        assert_eq!(metrics[0]["name"], "aip_request_log_dropped_total");
        assert_eq!(metrics[0]["sum"]["dataPoints"][0]["asInt"], snap.request_log_dropped.to_string());
        assert_eq!(metrics[1]["name"], "aip_db_pool_operations_total");
        let points = metrics[1]["sum"]["dataPoints"].as_array().unwrap();
        assert_eq!(points.len(), snap.pool_outcomes.len());
        for (point, ((phase, result), count)) in points.iter().zip(&snap.pool_outcomes) {
            assert_eq!(point["attributes"][0]["value"]["stringValue"], phase.as_str());
            assert_eq!(point["attributes"][1]["value"]["stringValue"], result.as_str());
            assert_eq!(point["asInt"], count.to_string());
        }
        assert_eq!(metrics[2]["name"], "aip_mysql_pool_acquisitions_total");
        let mysql_points = metrics[2]["sum"]["dataPoints"].as_array().unwrap();
        assert_eq!(mysql_points.len(), snap.mysql_pool_acquisitions.len());
        for (point, ((kind, result), count)) in mysql_points.iter().zip(&snap.mysql_pool_acquisitions) {
            assert_eq!(point["attributes"][0]["value"]["stringValue"], kind.as_str());
            assert_eq!(point["attributes"][1]["value"]["stringValue"], result.as_str());
            assert_eq!(point["asInt"], count.to_string());
        }
        assert_eq!(metrics[3]["name"], "aip_job_supervisor_waits_total");
        let maintenance_points = metrics[3]["sum"]["dataPoints"].as_array().unwrap();
        assert_eq!(maintenance_points.len(), 48);
        for (point, ((backend, lane, outcome), count)) in maintenance_points.iter().zip(&snap.maintenance_outcomes) {
            assert_eq!(point["attributes"][0]["value"]["stringValue"], backend.as_str());
            assert_eq!(point["attributes"][1]["value"]["stringValue"], lane.as_str());
            assert_eq!(point["attributes"][2]["value"]["stringValue"], outcome.as_str());
            assert_eq!(point["asInt"], count.to_string());
        }
        assert_eq!(metrics[4]["name"], "aip_job_settlement_events_total");
        let settlement_points = metrics[4]["sum"]["dataPoints"].as_array().unwrap();
        assert_eq!(settlement_points.len(), 12);
        for (point, ((backend, event), count)) in settlement_points.iter().zip(&snap.settlement_events) {
            assert_eq!(point["attributes"][0]["value"]["stringValue"], backend.as_str());
            assert_eq!(point["attributes"][1]["value"]["stringValue"], event.as_str());
            assert_eq!(point["asInt"], count.to_string());
        }
        assert!(metrics[..5].iter().all(|m| m["sum"]["aggregationTemporality"] == 2 && m["sum"]["isMonotonic"] == true));
        assert_eq!(metrics[5]["name"], "aip_db_pool_in_flight");
        let points = metrics[5]["gauge"]["dataPoints"].as_array().unwrap();
        assert_eq!(points.len(), 2);
        for (point, (phase, count)) in points.iter().zip(&snap.pool_in_flight) {
            assert_eq!(point["attributes"][0]["value"]["stringValue"], phase.as_str());
            assert_eq!(point["asInt"], count.to_string());
        }
        assert_eq!(metrics[6]["name"], "aip_db_pool_operation_duration_seconds");
        assert_eq!(metrics[6]["histogram"]["aggregationTemporality"], 2);
        let points = metrics[6]["histogram"]["dataPoints"].as_array().unwrap();
        assert_eq!(points.len(), 2);
        for (point, (phase, buckets, count, sum)) in points.iter().zip(&snap.pool_phase_durations) {
            assert_eq!(point["attributes"][0]["value"]["stringValue"], phase.as_str());
            assert_eq!(point["count"], count.to_string());
            assert_eq!(point["sum"], *sum);
            let counts = point["bucketCounts"].as_array().unwrap();
            assert_eq!(counts.len(), buckets.len() + 1);
            assert_eq!(counts.iter().map(|v| v.as_str().unwrap().parse::<u64>().unwrap()).sum::<u64>(), *count);
        }
        assert_eq!(metrics[7]["name"], "aip_mysql_pool_in_flight");
        let points = metrics[7]["gauge"]["dataPoints"].as_array().unwrap();
        assert_eq!(points.len(), 2);
        for (point, (kind, count)) in points.iter().zip(&snap.mysql_pool_in_flight) {
            assert_eq!(point["attributes"][0]["value"]["stringValue"], kind.as_str());
            assert_eq!(point["asInt"], count.to_string());
        }
        assert_eq!(metrics[8]["name"], "aip_mysql_pool_acquisition_duration_seconds");
        assert_eq!(metrics[8]["histogram"]["aggregationTemporality"], 2);
        let points = metrics[8]["histogram"]["dataPoints"].as_array().unwrap();
        assert_eq!(points.len(), 2);
        for (point, (kind, buckets, count, sum)) in points.iter().zip(&snap.mysql_pool_acquisition_durations) {
            assert_eq!(point["attributes"][0]["value"]["stringValue"], kind.as_str());
            assert_eq!(point["count"], count.to_string());
            assert_eq!(point["sum"], *sum);
            let counts = point["bucketCounts"].as_array().unwrap();
            assert_eq!(counts.len(), buckets.len() + 1);
            assert_eq!(counts.iter().map(|v| v.as_str().unwrap().parse::<u64>().unwrap()).sum::<u64>(), *count);
        }
    }

    #[test]
    fn configuration_rejects_unsafe_urls_and_headers_before_start() {
        for endpoint in ["http://", "https://user:secret@collector", "https://collector?key=x", "https://collector#fragment", "file:///tmp/trace"] {
            assert!(OtlpConfig { endpoint: endpoint.into(), headers: HashMap::new(), timeout_ms: 100 }.validate().is_err());
        }
        for (name, value) in [("Host", "other"), ("bad header", "x"), ("authorization", "bad\nvalue"), ("Content-Length", "999")] {
            let headers = [(name.to_owned(), value.to_owned())].into_iter().collect();
            assert!(OtlpConfig { endpoint: "https://collector".into(), headers, timeout_ms: 100 }.validate().is_err());
        }
    }

    #[test]
    fn span_status_code_enum_values_match_official_trace_proto() {
        // Official OpenTelemetry trace.proto:
        // enum StatusCode {
        //   STATUS_CODE_UNSET = 0;
        //   STATUS_CODE_OK = 1;
        //   STATUS_CODE_ERROR = 2;
        // }
        assert_eq!(SpanStatusCode::Unset.as_i32(), 0);
        assert_eq!(SpanStatusCode::Ok.as_i32(), 1);
        assert_eq!(SpanStatusCode::Error.as_i32(), 2);

        assert_ne!(SpanStatusCode::Ok.as_i32(), 2, "Ok must NOT be 2 (which is ERROR)");
        assert_ne!(SpanStatusCode::Error.as_i32(), 3, "Error must NOT be 3 (which is uninterpreted/invalid)");
    }

    #[test]
    fn http_status_mapping_produces_standard_status_codes() {
        // Success ranges (200..400) -> STATUS_CODE_OK (1)
        for s in [200, 201, 204, 301, 302, 304, 307, 308] {
            assert_eq!(SpanStatusCode::from_http_status(Some(s)), SpanStatusCode::Ok);
            assert_eq!(SpanStatusCode::from_http_status(Some(s)).as_i32(), 1);
        }

        // Error ranges (4xx, 5xx) -> STATUS_CODE_ERROR (2)
        for s in [400, 401, 403, 404, 409, 422, 500, 502, 503, 504] {
            assert_eq!(SpanStatusCode::from_http_status(Some(s)), SpanStatusCode::Error);
            assert_eq!(SpanStatusCode::from_http_status(Some(s)).as_i32(), 2);
        }

        // None (incomplete / connection dropped before response) -> STATUS_CODE_UNSET (0)
        assert_eq!(SpanStatusCode::from_http_status(None), SpanStatusCode::Unset);
        assert_eq!(SpanStatusCode::from_http_status(None).as_i32(), 0);
    }

    #[test]
    fn job_state_mapping_produces_standard_status_codes() {
        // Terminal success -> STATUS_CODE_OK (1)
        assert_eq!(SpanStatusCode::from_job_state("SUCCEEDED"), SpanStatusCode::Ok);
        assert_eq!(SpanStatusCode::from_job_state("SUCCEEDED").as_i32(), 1);

        // Terminal errors -> STATUS_CODE_ERROR (2)
        assert_eq!(SpanStatusCode::from_job_state("FAILED"), SpanStatusCode::Error);
        assert_eq!(SpanStatusCode::from_job_state("FAILED").as_i32(), 2);
        assert_eq!(SpanStatusCode::from_job_state("CANCELLED"), SpanStatusCode::Error);
        assert_eq!(SpanStatusCode::from_job_state("CANCELLED").as_i32(), 2);

        // Non-terminal / transient -> STATUS_CODE_UNSET (0)
        assert_eq!(SpanStatusCode::from_job_state("RETRY"), SpanStatusCode::Unset);
        assert_eq!(SpanStatusCode::from_job_state("RETRY").as_i32(), 0);
        assert_eq!(SpanStatusCode::from_job_state("PENDING"), SpanStatusCode::Unset);
        assert_eq!(SpanStatusCode::from_job_state("RUNNING"), SpanStatusCode::Unset);
        assert_eq!(SpanStatusCode::from_job_state("CANCEL_REQUESTED"), SpanStatusCode::Unset);
    }
}
