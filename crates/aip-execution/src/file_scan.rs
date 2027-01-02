//! Quarantine and asynchronous scanning of managed files (RT-05).
//!
//! A bucket listed under `file_scan.buckets` stores every new file with a scan row in state `PENDING`. A file with a scan row that
//! is not `ACCEPTED` is unreadable: client reads, file mounts and job `ctx.files.get` refuse it (`WIRE.FILE_SCAN_PENDING` while
//! pending, `WIRE.FILE_REJECTED` once rejected). A file without a scan row (any bucket that is not quarantined, and every file
//! that existed before the feature) behaves exactly as before.
//!
//! A background worker, on every server instance, claims due rows with a lease (`FOR UPDATE SKIP LOCKED`, so instances share the
//! work), streams the bytes to a scanner and records the verdict:
//!
//! - clean: `ACCEPTED`, the file becomes readable;
//! - infected: `REJECTED`, the stored bytes are replaced by an empty value in the same transaction and the reason is kept;
//! - scanner unavailable, or an answer that is neither clean nor infected: the row stays `PENDING` (fail closed, never accepted
//!   by default) and is retried with backoff. After `max_pending` the row is rejected with reason `timeout`, so a dead scanner
//!   cannot leave files unreadable forever without anyone noticing.
//!
//! The scanner is a trait. [`ClamdScanner`] speaks the ClamAV `clamd` `INSTREAM` protocol over TCP. The worker never trusts a
//! reply it cannot parse: only the exact `stream: OK` and `... FOUND` answers decide anything.

use crate::files::MAX_FILE_BYTES;
use std::{
    future::Future,
    net::{IpAddr, SocketAddr},
    pin::Pin,
    sync::Arc,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
use uuid::Uuid;

pub const TABLE: &str = "aip_file_scans";
/// How much one `INSTREAM` chunk carries. clamd refuses a chunk larger than its `StreamMaxLength`; this is far below it.
const CHUNK: usize = 16 * 1024;
const MAX_REPLY: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanState {
    Pending,
    Accepted,
    Rejected,
}

impl ScanState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "PENDING",
            Self::Accepted => "ACCEPTED",
            Self::Rejected => "REJECTED",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "PENDING" => Some(Self::Pending),
            "ACCEPTED" => Some(Self::Accepted),
            "REJECTED" => Some(Self::Rejected),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Clean,
    Infected,
    /// The scanner could not give an answer that decides anything.
    Unavailable,
}

/// A bounded byte scanner. It never sees an owner, a name or a bucket.
pub trait Scanner: Send + Sync {
    fn scan<'a>(&'a self, bytes: &'a [u8]) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum StoreError {
    Unavailable,
}

pub type StoreFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, StoreError>> + Send + 'a>>;

/// A row the worker holds a lease on.
#[derive(Debug)]
pub struct Claimed {
    pub handle: Uuid,
    pub bytes: Vec<u8>,
    /// Including this claim. Monotonically increasing lease identity: a
    /// verdict or defer from an older attempt must not affect a newer one.
    pub attempts: u32,
    pub age_seconds: i64,
}

pub trait ScanStore: Send + Sync {
    /// Takes up to `limit` due `PENDING` rows under a lease of `lease`, and removes scan rows whose file is gone.
    fn claim(&self, limit: usize, lease: Duration) -> StoreFuture<'_, Vec<Claimed>>;
    /// Records `ACCEPTED`, or `REJECTED` with the stored bytes emptied, only
    /// for the current pending attempt with a live lease. False means no change.
    fn finish<'a>(&'a self, handle: &'a Uuid, attempts: u32, accepted: bool, reason: &'a str) -> StoreFuture<'a, bool>;
    /// Releases the current live lease and schedules the next attempt.
    /// False means no change (expired, reclaimed, deleted or settled).
    fn defer<'a>(&'a self, handle: &'a Uuid, attempts: u32, retry_in: Duration) -> StoreFuture<'a, bool>;
}

#[derive(Clone, Debug)]
pub struct ScanSettings {
    pub poll: Duration,
    pub batch: usize,
    pub lease: Duration,
    pub max_pending: Duration,
}

impl Default for ScanSettings {
    fn default() -> Self {
        Self { poll: Duration::from_millis(1000), batch: 8, lease: Duration::from_secs(120), max_pending: Duration::from_secs(86_400) }
    }
}

impl ScanSettings {
    pub fn problem(&self) -> Option<&'static str> {
        if !(Duration::from_millis(50)..=Duration::from_secs(3600)).contains(&self.poll) {
            return Some("poll_ms must be 50..3600000");
        }
        if !(1..=64).contains(&self.batch) {
            return Some("batch must be 1..64");
        }
        if !(Duration::from_secs(10)..=Duration::from_secs(3600)).contains(&self.lease) {
            return Some("lease_seconds must be 10..3600");
        }
        if !(Duration::from_secs(60)..=Duration::from_secs(30 * 86_400)).contains(&self.max_pending) {
            return Some("max_pending_seconds must be 60..2592000");
        }
        None
    }
}

/// What the operator configured: which buckets are quarantined and how they are scanned.
#[derive(Clone)]
pub struct Quarantine {
    pub buckets: std::collections::HashSet<String>,
    pub scanner: Arc<dyn Scanner>,
    pub settings: ScanSettings,
    /// Where the worker records verdicts. `None` on PostgreSQL, where the server builds its store from its pool; a relational
    /// adapter (MySQL) installs its own.
    pub store: Option<Arc<dyn ScanStore>>,
}

impl std::fmt::Debug for Quarantine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Quarantine").field("buckets", &self.buckets).field("settings", &self.settings).finish_non_exhaustive()
    }
}

/// Counts what happened to claimed files: `accepted`, `rejected`, `deferred`, `timeout`. Fixed labels only.
pub type Observer = Arc<dyn Fn(&'static str) + Send + Sync>;

fn backoff(attempts: u32) -> Duration {
    Duration::from_secs((1u64 << attempts.min(8)).min(300))
}

/// One pass: claim, scan concurrently, record. Returns how many rows were claimed.
pub async fn run_once(
    store: &Arc<dyn ScanStore>,
    scanner: &Arc<dyn Scanner>,
    settings: &ScanSettings,
    observe: &Observer,
) -> Result<usize, StoreError> {
    // Reserve a small part of the existing lease for recording the outcome.
    // Start the local bound before claim: the DB may set the lease while the
    // claim transaction is still reading bytes. The DB clock is authoritative
    // for settlement; this only avoids dispatching a scan too late.
    let scan_deadline = tokio::time::Instant::now() + settings.lease.saturating_sub(Duration::from_secs(1));
    let claimed = store.claim(settings.batch, settings.lease).await?;
    let count = claimed.len();
    let mut tasks = tokio::task::JoinSet::new();
    for file in claimed {
        let (store, scanner, observe) = (store.clone(), scanner.clone(), observe.clone());
        let max_pending = settings.max_pending;
        tasks.spawn(async move {
            let verdict = if file.bytes.len() > MAX_FILE_BYTES || tokio::time::Instant::now() >= scan_deadline {
                Verdict::Unavailable
            } else {
                tokio::time::timeout_at(scan_deadline, scanner.scan(&file.bytes)).await.unwrap_or(Verdict::Unavailable)
            };
            let result = match verdict {
                Verdict::Clean => store.finish(&file.handle, file.attempts, true, "").await.map(|done| done.then_some("accepted")),
                Verdict::Infected => store.finish(&file.handle, file.attempts, false, "infected").await.map(|done| done.then_some("rejected")),
                Verdict::Unavailable if file.age_seconds >= max_pending.as_secs() as i64 => {
                    store.finish(&file.handle, file.attempts, false, "timeout").await.map(|done| done.then_some("timeout"))
                }
                Verdict::Unavailable => store.defer(&file.handle, file.attempts, backoff(file.attempts)).await.map(|done| done.then_some("deferred")),
            };
            match result {
                Ok(Some(outcome)) => observe(outcome),
                Ok(None) => {}
                Err(StoreError::Unavailable) => observe("store_error"),
            }
        });
    }
    while tasks.join_next().await.is_some() {}
    Ok(count)
}

/// Runs until the task is dropped or aborted. A store failure never stops it.
pub async fn run(store: Arc<dyn ScanStore>, scanner: Arc<dyn Scanner>, settings: ScanSettings, observe: Observer) {
    loop {
        match run_once(&store, &scanner, &settings, &observe).await {
            Ok(count) if count >= settings.batch => continue,
            Ok(_) => {}
            Err(StoreError::Unavailable) => observe("store_error"),
        }
        tokio::time::sleep(settings.poll).await;
    }
}

// ---------------------------------------------------------------- clamd

/// ClamAV `clamd` over TCP (`INSTREAM`). The host is resolved on every scan and every address is vetted, so the scanner may
/// move; a public address is refused unless the operator named the scanner on a private network or loopback explicitly.
#[derive(Clone, Debug)]
pub struct ClamdScanner {
    host: String,
    port: u16,
    timeout: Duration,
    allow_loopback: bool,
    allow_private_networks: bool,
}

impl ClamdScanner {
    pub fn new(host: &str, port: u16, timeout: Duration, allow_loopback: bool, allow_private_networks: bool) -> Result<Self, &'static str> {
        if host.is_empty() || host.len() > 253 || !host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']')) {
            return Err("scanner host is not a plain host name or address");
        }
        if port == 0 || timeout < Duration::from_millis(100) || timeout > Duration::from_secs(300) {
            return Err("scanner port or timeout is out of range");
        }
        Ok(Self { host: host.trim_matches(['[', ']']).to_owned(), port, timeout, allow_loopback, allow_private_networks })
    }

    fn permitted(&self, ip: IpAddr) -> bool {
        // A mapped IPv4 address names the same endpoint. Apply the absolute
        // link-local denial and independent loopback policy to that address
        // before the broader private-network option.
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            _ => ip,
        };
        // Link-local ranges hold cloud metadata services; a scanner is never there.
        let link_local = match ip {
            IpAddr::V4(v4) => v4.is_link_local(),
            IpAddr::V6(v6) => (v6.segments()[0] & 0xffc0) == 0xfe80,
        };
        if link_local {
            return false;
        }
        if ip.is_loopback() {
            return self.allow_loopback;
        }
        if crate::integrations::is_public_address(ip) {
            return true;
        }
        self.allow_private_networks
    }

    async fn exchange(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let addresses: Vec<SocketAddr> =
            tokio::net::lookup_host((self.host.as_str(), self.port)).await.ok()?.filter(|a| self.permitted(a.ip())).collect();
        let mut stream = None;
        for address in addresses.into_iter().take(8) {
            if let Ok(Ok(connected)) = tokio::time::timeout(self.timeout, TcpStream::connect(address)).await {
                stream = Some(connected);
                break;
            }
        }
        let mut stream = stream?;
        stream.write_all(b"zINSTREAM\0").await.ok()?;
        for chunk in bytes.chunks(CHUNK) {
            stream.write_all(&(chunk.len() as u32).to_be_bytes()).await.ok()?;
            stream.write_all(chunk).await.ok()?;
        }
        stream.write_all(&0u32.to_be_bytes()).await.ok()?;
        stream.flush().await.ok()?;
        let mut reply = Vec::new();
        let mut buffer = [0u8; 256];
        loop {
            let n = stream.read(&mut buffer).await.ok()?;
            if n == 0 {
                break;
            }
            reply.extend_from_slice(&buffer[..n]);
            if reply.len() > MAX_REPLY || reply.contains(&0) || reply.contains(&b'\n') {
                break;
            }
        }
        Some(reply)
    }
}

/// `stream: OK` is clean, `stream: <signature> FOUND` infected; everything else (`ERROR`, a size-limit message, an empty or
/// truncated reply) decides nothing.
pub fn parse_clamd_reply(reply: &[u8]) -> Verdict {
    let Some(end) = reply.iter().position(|b| *b == 0 || *b == b'\n').filter(|end| *end < MAX_REPLY) else { return Verdict::Unavailable };
    let Ok(line) = std::str::from_utf8(&reply[..end]) else { return Verdict::Unavailable };
    let Some(body) = line.strip_prefix("stream: ") else { return Verdict::Unavailable };
    if body == "OK" {
        Verdict::Clean
    } else if body.ends_with(" FOUND") && body.len() > " FOUND".len() {
        Verdict::Infected
    } else {
        Verdict::Unavailable
    }
}

impl Scanner for ClamdScanner {
    fn scan<'a>(&'a self, bytes: &'a [u8]) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async move {
            // The whole exchange, not each step, is bounded: a scanner that trickles bytes cannot hold a lease forever.
            match tokio::time::timeout(self.timeout, self.exchange(bytes)).await {
                Ok(Some(reply)) => parse_clamd_reply(&reply),
                _ => Verdict::Unavailable,
            }
        })
    }
}

#[cfg(test)]
mod tests;
