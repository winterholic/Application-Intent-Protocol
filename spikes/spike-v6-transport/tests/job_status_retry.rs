//! D-8b end to end with real Node and Python Workers and a local fake provider: an integration that declares `retry` turns a listed
//! provider status into a retryable failure of the durable effect. The job retries under the same provider idempotency key, the
//! provider's `Retry-After` can only lengthen the wait of the job backoff, attempts run out as FAILED with a clear code, and an
//! integration that does not declare it (or a status it does not list, or a lost response) behaves exactly as before.
use aip_execution::integrations::{Broker, EndpointConfig, StatusRetry};
use aip_execution::job_backoff::{BackoffPolicy, Jitter};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::triggers::JobPolicy;
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{DeploymentFence, ReadExtensions, ServerOptions, WorkerLang, listen_with_infrastructure},
};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const CODE: &str = "WIRE.INTEGRATION_RETRY_STATUS";

struct SchemaCleanup(String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                }
            });
        });
        let _ = cleanup.join();
    }
}

struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let grant = DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: 1, issued_at: self.iat, min_iat: 0 };
            self.verify_durable(&grant).await?;
            Session::new_durable(grant, self.iat + 600)
        })
    }
    fn verify_durable<'a>(
        &'a self,
        g: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&g.issuer, &g.subject, &g.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) { Ok(()) } else { Err(AuthError::BadSignature) }
        })
    }
}

async fn post(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value) -> Value {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer owner\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

async fn settle(addr: std::net::SocketAddr, fp: &str, id: &str) -> Value {
    for _ in 0..600 {
        let status = post(addr, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

/// Arrival time and `Idempotency-Key` of every request the provider received.
type Seen = Vec<(Instant, Option<String>)>;

/// What the provider does with the n-th request (the last entry repeats).
#[derive(Clone)]
enum Reply {
    Status(u16, String),
    /// A status with its own content type and body (a provider's error page is rarely JSON).
    Body(u16, String, String, String),
    /// Reads the whole request, then closes without answering: the response is lost.
    Lose,
}

struct Provider {
    address: std::net::SocketAddr,
    seen: Arc<Mutex<Seen>>,
}

impl Provider {
    async fn start(script: Vec<Reply>) -> Provider {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let seen: Arc<Mutex<Seen>> = Arc::default();
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buffer = [0_u8; 1024];
                let headers = loop {
                    let n = stream.read(&mut buffer).await.unwrap_or(0);
                    if n == 0 {
                        break String::from_utf8_lossy(&request).to_ascii_lowercase();
                    }
                    request.extend_from_slice(&buffer[..n]);
                    if let Some(end) = request.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&request[..end]).to_ascii_lowercase();
                        let length: usize =
                            head.lines().find_map(|line| line.strip_prefix("content-length:")).map_or(0, |v| v.trim().parse().unwrap());
                        if request.len() >= end + 4 + length {
                            break head;
                        }
                    }
                };
                let key = headers.lines().find_map(|line| line.strip_prefix("idempotency-key:")).map(|value| value.trim().to_owned());
                let index = {
                    let mut log = log.lock().unwrap();
                    log.push((Instant::now(), key));
                    log.len() - 1
                };
                match &script[index.min(script.len() - 1)] {
                    Reply::Status(status, extra) => {
                        let text = format!(
                            "HTTP/1.1 {status} Reply\r\ncontent-type: application/json\r\n{extra}connection: close\r\ncontent-length: 2\r\n\r\n{{}}"
                        );
                        let _ = stream.write_all(text.as_bytes()).await;
                    }
                    Reply::Body(status, extra, content_type, body) => {
                        let text = format!(
                            "HTTP/1.1 {status} Reply\r\ncontent-type: {content_type}\r\n{extra}connection: close\r\ncontent-length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(text.as_bytes()).await;
                    }
                    Reply::Lose => {}
                }
                let _ = stream.shutdown().await;
            }
        });
        Provider { address, seen }
    }

    fn requests(&self) -> Seen {
        self.seen.lock().unwrap().clone()
    }
}

fn page(status: u16, extra: &str, content_type: &str, body: &str) -> Reply {
    Reply::Body(status, extra.to_owned(), content_type.to_owned(), body.to_owned())
}

fn reply(status: u16, extra: &str) -> Reply {
    Reply::Status(status, extra.to_owned())
}

fn broker(provider: &Provider, retry: Option<StatusRetry>) -> Broker {
    let address = provider.address;
    let broker = Broker::new(vec![EndpointConfig {
        name: "crm".into(),
        url: format!("http://{address}/crm"),
        method: "POST".into(),
        timeout: Duration::from_secs(2),
        max_request_bytes: 4096,
        max_response_bytes: 4096,
        secret_header: None,
        resolved: vec![address],
        allow_loopback: true,
        allow_private_networks: false,
        circuit_breaker: None,
        oauth: None,
        query: None,
    }])
    .unwrap();
    match retry {
        Some(rule) => broker.with_status_retry(vec![("crm".into(), rule)]).unwrap(),
        None => broker,
    }
}

/// `Sun, 06 Nov 1994 08:49:37 GMT` for a Unix time.
fn http_date(unix: u64) -> String {
    let (days, rest) = ((unix / 86_400) as i64, unix % 86_400);
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][(days % 7) as usize];
    let month_name = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(month - 1) as usize];
    format!("{weekday}, {day:02} {month_name} {year} {:02}:{:02}:{:02} GMT", rest / 3600, rest % 3600 / 60, rest % 60)
}

struct Env {
    schema: String,
    facts: Value,
    fp: String,
    digest: String,
    auth: Arc<Auth>,
    db: spike_v2_read::OwnedConnection,
}

impl Env {
    async fn effects(&self, id: &str) -> Vec<(String, Value)> {
        self.db
            .query(&format!("SELECT state,result FROM {}.aip_effects WHERE run_id=$1::text::uuid ORDER BY effect_key", self.schema), &[&id])
            .await
            .unwrap()
            .iter()
            .map(|row| (row.get(0), row.get::<_, Option<Value>>(1).unwrap_or(Value::Null)))
            .collect()
    }

    async fn run(
        &self,
        lang: WorkerLang,
        broker: Broker,
        attempts: i32,
        backoff: BackoffPolicy,
    ) -> (spike_v6_transport::server::Server, std::net::SocketAddr) {
        let policies = [("charge", attempts), ("chargeCatch", attempts), ("chargeParent", attempts), ("chargeChild", attempts)]
            .into_iter()
            .map(|(name, max_attempts)| (name.to_string(), JobPolicy { max_attempts, retry_uncaught: false }))
            .collect();
        let backoffs = [("charge", backoff), ("chargeCatch", backoff), ("chargeParent", backoff), ("chargeChild", backoff)]
            .into_iter()
            .map(|(name, policy)| (name.to_string(), policy))
            .collect();
        let server = listen_with_infrastructure(
            self.facts.clone(),
            IdWire::SafeNumber,
            "127.0.0.1:0".parse().unwrap(),
            aip_test_support::test_database_url!().into(),
            Some(ReadExtensions { lang, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/job-status-retry").into() }),
            ServerOptions::default(),
            false,
            self.auth.clone(),
            Some(DeploymentFence::new(self.schema.clone(), self.digest.clone()).unwrap()),
            Some(Arc::new(broker)),
            false,
            Infrastructure { job_policies: policies, job_backoffs: backoffs, ..Default::default() },
        )
        .await
        .unwrap();
        let address = server.address;
        (server, address)
    }

    async fn enqueue(&self, addr: std::net::SocketAddr, operation: &str, key: &str) -> String {
        let queued = post(addr, "/jobs/enqueue", &self.fp, json!({"operation":operation,"input":{},"key":key,"delayMs":0})).await;
        queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string()
    }
}

fn gap(requests: &[(Instant, Option<String>)], from: usize) -> Duration {
    requests[from + 1].0 - requests[from].0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn declared_provider_statuses_retry_the_job_under_one_provider_key() {
    let schema = format!("aip_status_retry_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(schema.clone());
    let facts = load_str(include_str!("fixtures/job-status-retry.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1)"
    ))
    .await
    .unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let env = Env {
        auth: Arc::new(Auth { schema: schema.clone(), iat }),
        digest: spike_v1_fixture::digest(&facts),
        fp: spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber),
        facts,
        schema,
        db,
    };
    // A curve much shorter than anything the provider asks for, so a long wait can only come from `Retry-After`.
    let fast = BackoffPolicy::new(100, 200, 2, Jitter::None).unwrap();
    let rule = |statuses: &[u16], honor: bool| Some(StatusRetry::new(statuses, honor).unwrap());

    for lang in [WorkerLang::Node, WorkerLang::Python] {
        let label = format!("{lang:?}").to_lowercase();

        // 1. 429 with `Retry-After: 2`, then 200: one provider side effect in the end, two provider requests under one key, and the
        //    wait is the provider's 2 s although the job's own backoff is 100 ms.
        let provider = Provider::start(vec![reply(429, "retry-after: 2\r\n"), reply(200, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[429, 503], true)), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("seconds-{label}")).await;
        // Between the attempts the journal keeps a retryable failure (not a success) and the run waits in QUEUED with the code.
        let mut between = None;
        for _ in 0..120 {
            let run = post(addr, "/jobs/status", &env.fp, json!({"id":id})).await;
            if run["run"]["state"] == "QUEUED" && run["run"]["attempt"].as_i64().unwrap_or(0) >= 1 {
                between = Some((run.clone(), env.effects(&id).await));
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let (run, effects) = between.unwrap_or_else(|| panic!("{lang:?}: no QUEUED state between the attempts"));
        assert_eq!(run["run"]["error"], CODE, "{lang:?}: {run}");
        assert_eq!(effects, vec![("FAILED".to_string(), json!({"code":CODE,"retryableHttp":true}))], "{lang:?}");
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("SUCCEEDED"), Some(2)), "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &env.fp, json!({"id":id})).await;
        assert_eq!(result["output"], json!({"status":200,"attempt":2}), "{lang:?}: {result}");
        let requests = provider.requests();
        assert_eq!(requests.len(), 2, "{lang:?}: one retry, one settled call");
        assert!(requests[0].1.is_some() && requests[0].1 == requests[1].1, "{lang:?}: the same provider idempotency key: {requests:?}");
        assert!(gap(&requests, 0) >= Duration::from_millis(1_900), "{lang:?}: Retry-After: 2 was not honoured: {:?}", gap(&requests, 0));
        assert!(gap(&requests, 0) < Duration::from_secs(5), "{lang:?}: the wait is the provider's, not more: {:?}", gap(&requests, 0));
        let effects = env.effects(&id).await;
        assert_eq!(effects.len(), 1, "{lang:?}: {effects:?}");
        assert_eq!((effects[0].0.as_str(), &effects[0].1["status"]), ("SUCCEEDED", &json!(200)), "{lang:?}: {effects:?}");
        server.shutdown().await.unwrap();

        // 2. No Retry-After: the job's own backoff decides, so the retry is quick.
        let provider = Provider::start(vec![reply(503, ""), reply(200, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[503], true)), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("plain-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("SUCCEEDED"), Some(2)), "{lang:?}: {status}");
        let requests = provider.requests();
        assert_eq!(requests.len(), 2, "{lang:?}");
        assert!(gap(&requests, 0) < Duration::from_millis(1_800), "{lang:?}: backoff alone: {:?}", gap(&requests, 0));
        server.shutdown().await.unwrap();

        // 3. `honor_retry_after: false` ignores the header.
        let provider = Provider::start(vec![reply(429, "retry-after: 3\r\n"), reply(200, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[429], false)), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("ignored-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let requests = provider.requests();
        assert_eq!(requests.len(), 2, "{lang:?}");
        assert!(gap(&requests, 0) < Duration::from_millis(1_800), "{lang:?}: header ignored: {:?}", gap(&requests, 0));
        server.shutdown().await.unwrap();

        // 4. An HTTP-date is honoured like seconds.
        let date = http_date(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 3);
        let provider = Provider::start(vec![reply(503, &format!("retry-after: {date}\r\n")), reply(200, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[503], true)), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("date-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let requests = provider.requests();
        assert_eq!(requests.len(), 2, "{lang:?}");
        assert!(gap(&requests, 0) >= Duration::from_millis(1_500), "{lang:?}: HTTP-date {date} not honoured: {:?}", gap(&requests, 0));
        server.shutdown().await.unwrap();

        // 5. Attempts run out: FAILED with the clear code, every attempt under the same key, the journal keeps the marker.
        let provider = Provider::start(vec![reply(503, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[503], true)), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("exhausted-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("FAILED"), Some(3)), "{lang:?}: {status}");
        assert_eq!(status["run"]["error"], CODE, "{lang:?}: {status}");
        let requests = provider.requests();
        assert_eq!(requests.len(), 3, "{lang:?}: one request per attempt");
        assert!(requests.iter().all(|(_, key)| key.is_some() && *key == requests[0].1), "{lang:?}: {requests:?}");
        assert_eq!(env.effects(&id).await, vec![("FAILED".to_string(), json!({"code":CODE,"retryableHttp":true}))], "{lang:?}");
        server.shutdown().await.unwrap();

        // 6. A status the integration does not list is the ordinary answer: the extension reads it, the journal keeps it.
        let provider = Provider::start(vec![reply(500, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[429, 503], true)), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("unlisted-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("SUCCEEDED"), Some(1)), "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &env.fp, json!({"id":id})).await;
        assert_eq!(result["output"], json!({"status":500,"attempt":1}), "{lang:?}: {result}");
        assert_eq!(provider.requests().len(), 1, "{lang:?}");
        assert_eq!(env.effects(&id).await, vec![("SUCCEEDED".to_string(), json!({"status":500,"body":{},"retryAfterSeconds":null}))], "{lang:?}");
        server.shutdown().await.unwrap();

        // 7. No `retry` on the integration: a 429 with Retry-After is journaled as the same success, with the same bytes, as before.
        let provider = Provider::start(vec![reply(429, "retry-after: 2\r\n")]).await;
        let (server, addr) = env.run(lang, broker(&provider, None), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("undeclared-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("SUCCEEDED"), Some(1)), "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &env.fp, json!({"id":id})).await;
        assert_eq!(result["output"], json!({"status":429,"attempt":1}), "{lang:?}: {result}");
        assert_eq!(provider.requests().len(), 1, "{lang:?}");
        assert_eq!(
            env.effects(&id).await,
            vec![("SUCCEEDED".to_string(), json!({"status":429,"body":{},"retryAfterSeconds":2}))],
            "{lang:?}: the journal row must be byte-identical to a deployment without the feature"
        );
        server.shutdown().await.unwrap();

        // 8. An extension that catches the error decides for itself: the job does not retry and the journal keeps the marker.
        let provider = Provider::start(vec![reply(429, ""), reply(200, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[429], true)), 3, fast).await;
        let id = env.enqueue(addr, "chargeCatch", &format!("caught-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("SUCCEEDED"), Some(1)), "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &env.fp, json!({"id":id})).await;
        assert_eq!(result["output"], json!({"code":CODE,"attempt":1}), "{lang:?}: {result}");
        assert_eq!(provider.requests().len(), 1, "{lang:?}");
        assert_eq!(env.effects(&id).await, vec![("FAILED".to_string(), json!({"code":CODE,"retryableHttp":true}))], "{lang:?}");
        server.shutdown().await.unwrap();

        // 9. A lost response is not an answer: the effect stays UNKNOWN, the job fails as before and nothing is sent again.
        let provider = Provider::start(vec![Reply::Lose]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[429, 503], true)), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("lost-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!(status["run"]["state"], "FAILED", "{lang:?}: {status}");
        assert_eq!(status["run"]["error"], "WIRE.EFFECT_UNKNOWN", "{lang:?}: {status}");
        assert_eq!(provider.requests().len(), 1, "{lang:?}: an unknown effect is never resent by the job retries");
        assert_eq!(env.effects(&id).await.iter().map(|(state, _)| state.as_str()).collect::<Vec<_>>(), vec!["UNKNOWN"], "{lang:?}");
        server.shutdown().await.unwrap();

        // 10. The body of a listed status is never read: an HTML error page, an empty body with Retry-After and an oversized body
        //     all retry (they used to end as a settled INVALID_JSON_RESPONSE or RESPONSE_TOO_LARGE failure).
        let html = "<html><body><h1>503 Service Unavailable</h1></body></html>";
        let provider =
            Provider::start(vec![page(503, "", "text/html", html), page(429, "retry-after: 2\r\n", "application/json", ""), reply(200, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[429, 503], true)), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("bodies-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("SUCCEEDED"), Some(3)), "{lang:?}: {status}");
        let requests = provider.requests();
        assert_eq!(requests.len(), 3, "{lang:?}");
        assert!(requests.iter().all(|(_, key)| key.is_some() && *key == requests[0].1), "{lang:?}: {requests:?}");
        assert!(gap(&requests, 0) < Duration::from_millis(1_800), "{lang:?}: the HTML 503 had no Retry-After: {:?}", gap(&requests, 0));
        assert!(gap(&requests, 1) >= Duration::from_millis(1_900), "{lang:?}: empty-body 429 Retry-After not honoured: {:?}", gap(&requests, 1));
        server.shutdown().await.unwrap();
        // An unlisted status keeps its old treatment: the same HTML page is an invalid JSON response, a settled failure.
        let provider = Provider::start(vec![page(502, "", "text/html", html)]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[429, 503], true)), 3, fast).await;
        let id = env.enqueue(addr, "charge", &format!("html-unlisted-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!(status["run"]["state"], "FAILED", "{lang:?}: {status}");
        assert_ne!(status["run"]["error"], CODE, "{lang:?}: {status}");
        assert_eq!(provider.requests().len(), 1, "{lang:?}");
        server.shutdown().await.unwrap();

        // 11. Retry-After that is not usable is no hint: two headers, and an HTTP-date in the past (no wait at all).
        let past = "Sun, 06 Nov 1994 08:49:37 GMT";
        for (name, extra) in [("twice", "retry-after: 5\r\nretry-after: 10\r\n".to_owned()), ("past", format!("retry-after: {past}\r\n"))] {
            let provider = Provider::start(vec![reply(503, &extra), reply(200, "")]).await;
            let (server, addr) = env.run(lang, broker(&provider, rule(&[503], true)), 3, fast).await;
            let id = env.enqueue(addr, "charge", &format!("header-{name}-{label}")).await;
            let status = settle(addr, &env.fp, &id).await;
            assert_eq!(
                (status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()),
                (Some("SUCCEEDED"), Some(2)),
                "{lang:?} {name}: {status}"
            );
            let requests = provider.requests();
            assert_eq!(requests.len(), 2, "{lang:?} {name}");
            assert!(
                gap(&requests, 0) < Duration::from_millis(1_800),
                "{lang:?} {name}: no usable hint, the backoff decides: {:?}",
                gap(&requests, 0)
            );
            server.shutdown().await.unwrap();
        }

        // 12. Full jitter does not turn a provider's wait into a shorter one.
        let jittered = BackoffPolicy::new(100, 200, 2, Jitter::Full).unwrap();
        let provider = Provider::start(vec![reply(429, "retry-after: 2\r\n"), reply(200, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[429], true)), 3, jittered).await;
        let id = env.enqueue(addr, "charge", &format!("jitter-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!(status["run"]["state"], "SUCCEEDED", "{lang:?}: {status}");
        let requests = provider.requests();
        assert!(gap(&requests, 0) >= Duration::from_millis(1_900), "{lang:?}: full jitter shortened Retry-After: {:?}", gap(&requests, 0));
        server.shutdown().await.unwrap();

        // 13. A nested `ctx.jobs` child whose own provider call is answered with a listed status: the parent attempt is retried under
        //     the job policy (its journal row reopens) and the child resends under its one provider key.
        let provider = Provider::start(vec![reply(429, "retry-after: 2\r\n"), reply(200, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[429, 503], true)), 3, fast).await;
        let id = env.enqueue(addr, "chargeParent", &format!("nested-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("SUCCEEDED"), Some(2)), "{lang:?}: {status}");
        let result = post(addr, "/jobs/result", &env.fp, json!({"id":id})).await;
        assert_eq!(result["output"], json!({"status":200,"attempt":2}), "{lang:?}: {result}");
        let requests = provider.requests();
        assert_eq!(requests.len(), 2, "{lang:?}");
        assert!(requests[0].1.is_some() && requests[0].1 == requests[1].1, "{lang:?}: one provider key: {requests:?}");
        assert!(
            gap(&requests, 0) >= Duration::from_millis(1_900),
            "{lang:?}: the child's Retry-After did not reach the parent: {:?}",
            gap(&requests, 0)
        );
        let effects = env.effects(&id).await;
        assert!(effects.iter().all(|(state, _)| state == "SUCCEEDED"), "{lang:?}: every journal row settled in the end: {effects:?}");
        server.shutdown().await.unwrap();

        // 14. The same child with a provider that never recovers: the parent ends FAILED with the clear code after its attempts.
        let provider = Provider::start(vec![reply(503, "")]).await;
        let (server, addr) = env.run(lang, broker(&provider, rule(&[503], true)), 3, fast).await;
        let id = env.enqueue(addr, "chargeParent", &format!("nested-exhausted-{label}")).await;
        let status = settle(addr, &env.fp, &id).await;
        assert_eq!((status["run"]["state"].as_str(), status["run"]["attempt"].as_i64()), (Some("FAILED"), Some(3)), "{lang:?}: {status}");
        assert_eq!(status["run"]["error"], CODE, "{lang:?}: {status}");
        assert_eq!(provider.requests().len(), 3, "{lang:?}");
        server.shutdown().await.unwrap();
    }
}
