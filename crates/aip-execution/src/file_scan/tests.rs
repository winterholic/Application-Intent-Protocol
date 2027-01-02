use super::*;
use std::{
    collections::HashMap,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

#[test]
fn only_the_exact_clamd_answers_decide_anything() {
    assert_eq!(parse_clamd_reply(b"stream: OK\0"), Verdict::Clean);
    assert_eq!(parse_clamd_reply(b"stream: OK\n"), Verdict::Clean);
    assert_eq!(parse_clamd_reply(b"stream: Eicar-Signature FOUND\0"), Verdict::Infected);
    for undecided in [
        &b""[..],
        b"\0",
        b"stream: ERROR\0",
        b"INSTREAM size limit exceeded. ERROR\0",
        b"stream: OKAY\0",
        b"stream: FOUND\0",
        b"stream:  FOUND\0",
        b"OK\0",
        b"stream: Eicar FOUND AND MORE\0",
        b"Stream: OK\0",
        &[0xff, 0xfe, 0x00],
        b"stream: O",
        b"stream: OK",
        b"stream: Test-Signature FOUND",
    ] {
        assert_eq!(parse_clamd_reply(undecided), Verdict::Unavailable, "{undecided:?}");
    }
    let mut oversized = b"stream: ".to_vec();
    oversized.extend(std::iter::repeat_n(b'x', MAX_REPLY));
    oversized.extend_from_slice(b" FOUND\0");
    assert_eq!(parse_clamd_reply(&oversized), Verdict::Unavailable, "the first reply itself is bounded");
    // Something after the first terminator is ignored, never read as a second verdict.
    assert_eq!(parse_clamd_reply(b"stream: Eicar FOUND\0stream: OK\0"), Verdict::Infected);
}

#[test]
fn scanner_construction_and_address_vetting_are_strict() {
    let secs = Duration::from_secs(5);
    assert!(ClamdScanner::new("clamd.internal", 3310, secs, false, true).is_ok());
    for (host, port, timeout) in [
        ("", 3310, secs),
        ("a b", 3310, secs),
        ("clam;d", 3310, secs),
        ("x", 0, secs),
        ("x", 3310, Duration::ZERO),
        ("x", 3310, Duration::from_secs(900)),
    ] {
        assert!(ClamdScanner::new(host, port, timeout, false, false).is_err(), "{host:?} {port} {timeout:?}");
    }
    let strict = ClamdScanner::new("x", 1, secs, false, false).unwrap();
    let private = ClamdScanner::new("x", 1, secs, false, true).unwrap();
    let loopback = ClamdScanner::new("x", 1, secs, true, false).unwrap();
    let both = ClamdScanner::new("x", 1, secs, true, true).unwrap();
    let local = ["127.0.0.1", "::1", "::ffff:127.0.0.1"];
    let lan = ["10.1.2.3", "192.168.0.9", "fd00::1", "::ffff:10.1.2.3", "::ffff:192.168.0.9"];
    let metadata = ["169.254.169.254", "fe80::1", "::ffff:169.254.169.254", "::ffff:169.254.1.2"];
    let public = ["8.8.8.8", "::ffff:8.8.8.8"];
    for ip in local {
        let ip: IpAddr = ip.parse().unwrap();
        assert_eq!((strict.permitted(ip), private.permitted(ip), loopback.permitted(ip), both.permitted(ip)), (false, false, true, true), "{ip}");
    }
    for ip in lan {
        let ip: IpAddr = ip.parse().unwrap();
        assert_eq!((strict.permitted(ip), private.permitted(ip), loopback.permitted(ip), both.permitted(ip)), (false, true, false, true), "{ip}");
    }
    for ip in metadata {
        let ip: IpAddr = ip.parse().unwrap();
        assert!(
            !strict.permitted(ip) && !private.permitted(ip) && !loopback.permitted(ip) && !both.permitted(ip),
            "{ip}: metadata ranges are never a scanner"
        );
    }
    for ip in public {
        let ip: IpAddr = ip.parse().unwrap();
        assert!(strict.permitted(ip) && private.permitted(ip) && loopback.permitted(ip) && both.permitted(ip), "{ip}");
    }
}

/// A stand-in `clamd`: speaks the INSTREAM framing, reports `FOUND` when the payload contains `EICAR-MARKER`, and can be told to
/// misbehave. It records what it received so the framing can be asserted.
struct FakeClamd {
    address: SocketAddr,
    received: Arc<Mutex<Vec<Vec<u8>>>>,
}

#[derive(Clone, Copy)]
enum Mode {
    Normal,
    Silent,
    Garbage,
    Error,
    CutOff,
    UnterminatedClean,
    UnterminatedFound,
}

async fn fake_clamd(mode: Mode) -> FakeClamd {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let received = Arc::new(Mutex::new(Vec::new()));
    let log = received.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let mut command = [0u8; 10];
                if stream.read_exact(&mut command).await.is_err() || &command != b"zINSTREAM\0" {
                    return;
                }
                let mut payload = Vec::new();
                loop {
                    let mut length = [0u8; 4];
                    if stream.read_exact(&mut length).await.is_err() {
                        return;
                    }
                    let length = u32::from_be_bytes(length) as usize;
                    if length == 0 {
                        break;
                    }
                    let mut chunk = vec![0u8; length];
                    if stream.read_exact(&mut chunk).await.is_err() {
                        return;
                    }
                    payload.extend_from_slice(&chunk);
                }
                let found = payload.windows(12).any(|w| w == b"EICAR-MARKER");
                log.lock().unwrap().push(payload);
                match mode {
                    Mode::Normal => {
                        let _ = stream.write_all(if found { b"stream: Test-Signature FOUND\0" } else { b"stream: OK\0" }).await;
                    }
                    Mode::Silent => tokio::time::sleep(Duration::from_secs(30)).await,
                    Mode::Garbage => {
                        let _ = stream.write_all(b"HTTP/1.1 200 OK\r\n\r\nstream: OK").await;
                    }
                    Mode::Error => {
                        let _ = stream.write_all(b"INSTREAM size limit exceeded. ERROR\0").await;
                    }
                    Mode::CutOff => {}
                    Mode::UnterminatedClean => {
                        let _ = stream.write_all(b"stream: OK").await;
                    }
                    Mode::UnterminatedFound => {
                        let _ = stream.write_all(b"stream: Test-Signature FOUND").await;
                    }
                }
            });
        }
    });
    FakeClamd { address, received }
}

fn scanner_for(address: SocketAddr, timeout: Duration) -> ClamdScanner {
    ClamdScanner::new("127.0.0.1", address.port(), timeout, true, false).unwrap()
}

#[tokio::test]
async fn clamd_instream_framing_and_verdicts() {
    let clamd = fake_clamd(Mode::Normal).await;
    let scanner = scanner_for(clamd.address, Duration::from_secs(5));
    assert_eq!(scanner.scan(b"hello").await, Verdict::Clean);
    assert_eq!(scanner.scan(b"before EICAR-MARKER after").await, Verdict::Infected);
    assert_eq!(scanner.scan(b"").await, Verdict::Clean, "an empty file is a valid scan");
    // A payload larger than one chunk arrives complete and in order.
    let big: Vec<u8> = (0..(CHUNK * 3 + 17)).map(|i| (i % 251) as u8).collect();
    assert_eq!(scanner.scan(&big).await, Verdict::Clean);
    assert_eq!(clamd.received.lock().unwrap().last().unwrap(), &big);
    // The marker split across a chunk boundary is still one stream for the scanner.
    let mut split = vec![b'x'; CHUNK - 5];
    split.extend_from_slice(b"EICAR-MARKER");
    assert_eq!(scanner.scan(&split).await, Verdict::Infected);
}

#[tokio::test]
async fn a_scanner_that_is_down_silent_garbled_or_erroring_decides_nothing() {
    for (mode, name) in [
        (Mode::Garbage, "garbage"),
        (Mode::Error, "error"),
        (Mode::CutOff, "cut off"),
        (Mode::UnterminatedClean, "EOF without clean terminator"),
        (Mode::UnterminatedFound, "EOF without infected terminator"),
    ] {
        let clamd = fake_clamd(mode).await;
        assert_eq!(scanner_for(clamd.address, Duration::from_secs(2)).scan(b"x").await, Verdict::Unavailable, "{name}");
    }
    let silent = fake_clamd(Mode::Silent).await;
    let started = std::time::Instant::now();
    assert_eq!(scanner_for(silent.address, Duration::from_millis(300)).scan(b"x").await, Verdict::Unavailable);
    assert!(started.elapsed() < Duration::from_secs(3), "the deadline covers the whole exchange");
    let closed = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    assert_eq!(scanner_for(closed, Duration::from_secs(2)).scan(b"x").await, Verdict::Unavailable, "connection refused");
    // A loopback scanner is refused unless the operator allowed loopback.
    let clamd = fake_clamd(Mode::Normal).await;
    let refused = ClamdScanner::new("127.0.0.1", clamd.address.port(), Duration::from_secs(2), false, true).unwrap();
    assert_eq!(refused.scan(b"x").await, Verdict::Unavailable);
}

// ---------------------------------------------------------------- the worker

struct Row {
    state: ScanState,
    bytes: Vec<u8>,
    attempts: u32,
    age: i64,
    due: bool,
    leased: bool,
    reason: String,
}

#[derive(Default)]
struct MemoryStore {
    rows: Mutex<HashMap<Uuid, Row>>,
    fail: Mutex<bool>,
    retry_in: Mutex<HashMap<Uuid, Duration>>,
}

impl MemoryStore {
    fn add(&self, bytes: &[u8], age: i64) -> Uuid {
        let handle = Uuid::new_v4();
        self.rows.lock().unwrap().insert(
            handle,
            Row { state: ScanState::Pending, bytes: bytes.to_vec(), attempts: 0, age, due: true, leased: false, reason: String::new() },
        );
        handle
    }
    fn state(&self, handle: &Uuid) -> (ScanState, usize, String) {
        let rows = self.rows.lock().unwrap();
        let row = &rows[handle];
        (row.state, row.bytes.len(), row.reason.clone())
    }
}

impl ScanStore for MemoryStore {
    fn claim(&self, limit: usize, _lease: Duration) -> StoreFuture<'_, Vec<Claimed>> {
        Box::pin(async move {
            if *self.fail.lock().unwrap() {
                return Err(StoreError::Unavailable);
            }
            let mut rows = self.rows.lock().unwrap();
            let mut out = Vec::new();
            for (handle, row) in rows.iter_mut() {
                if out.len() < limit && row.state == ScanState::Pending && row.due && !row.leased {
                    row.leased = true;
                    row.attempts += 1;
                    out.push(Claimed { handle: *handle, bytes: row.bytes.clone(), attempts: row.attempts, age_seconds: row.age });
                }
            }
            Ok(out)
        })
    }
    fn finish<'a>(&'a self, handle: &'a Uuid, attempts: u32, accepted: bool, reason: &'a str) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            let mut rows = self.rows.lock().unwrap();
            let Some(row) = rows.get_mut(handle).filter(|row| row.state == ScanState::Pending && row.leased && row.attempts == attempts) else {
                return Ok(false);
            };
            row.leased = false;
            row.reason = reason.to_owned();
            if accepted {
                row.state = ScanState::Accepted;
            } else {
                row.state = ScanState::Rejected;
                row.bytes.clear();
            }
            Ok(true)
        })
    }
    fn defer<'a>(&'a self, handle: &'a Uuid, attempts: u32, retry_in: Duration) -> StoreFuture<'a, bool> {
        Box::pin(async move {
            let mut rows = self.rows.lock().unwrap();
            let Some(row) = rows.get_mut(handle).filter(|row| row.state == ScanState::Pending && row.leased && row.attempts == attempts) else {
                return Ok(false);
            };
            row.leased = false;
            row.due = false;
            self.retry_in.lock().unwrap().insert(*handle, retry_in);
            Ok(true)
        })
    }
}

struct Scripted(Mutex<Verdict>, AtomicUsize);
impl Scanner for Scripted {
    fn scan<'a>(&'a self, bytes: &'a [u8]) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async move {
            self.1.fetch_add(1, Ordering::SeqCst);
            let fixed = *self.0.lock().unwrap();
            if fixed == Verdict::Clean && bytes.windows(5).any(|w| w == b"virus") { Verdict::Infected } else { fixed }
        })
    }
}

fn observer() -> (Observer, Arc<Mutex<Vec<&'static str>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    (Arc::new(move |outcome| log.lock().unwrap().push(outcome)), seen)
}

#[tokio::test]
async fn clean_files_are_accepted_infected_ones_rejected_and_emptied() {
    let store = Arc::new(MemoryStore::default());
    let (good, bad) = (store.add(b"fine", 1), store.add(b"a virus here", 1));
    let scanner: Arc<dyn Scanner> = Arc::new(Scripted(Mutex::new(Verdict::Clean), AtomicUsize::new(0)));
    let (observe, seen) = observer();
    let dyn_store: Arc<dyn ScanStore> = store.clone();
    assert_eq!(run_once(&dyn_store, &scanner, &ScanSettings::default(), &observe).await, Ok(2));
    assert_eq!(store.state(&good), (ScanState::Accepted, 4, String::new()));
    assert_eq!(store.state(&bad), (ScanState::Rejected, 0, "infected".into()), "the rejected file's bytes are gone");
    let mut outcomes = seen.lock().unwrap().clone();
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["accepted", "rejected"]);
    // Nothing is claimed twice.
    assert_eq!(run_once(&dyn_store, &scanner, &ScanSettings::default(), &observe).await, Ok(0));
}

#[tokio::test]
async fn an_unavailable_scanner_never_accepts_defers_with_backoff_and_times_out_to_rejected() {
    let store = Arc::new(MemoryStore::default());
    let (young, old) = (store.add(b"x", 10), store.add(b"y", 90_000));
    let scripted = Arc::new(Scripted(Mutex::new(Verdict::Unavailable), AtomicUsize::new(0)));
    let scanner: Arc<dyn Scanner> = scripted.clone();
    let (observe, seen) = observer();
    let dyn_store: Arc<dyn ScanStore> = store.clone();
    run_once(&dyn_store, &scanner, &ScanSettings::default(), &observe).await.unwrap();
    assert_eq!(store.state(&young).0, ScanState::Pending, "fail closed: still unreadable");
    assert_eq!(store.state(&old), (ScanState::Rejected, 0, "timeout".into()), "past max_pending the row stops waiting");
    assert_eq!(store.retry_in.lock().unwrap()[&young], Duration::from_secs(2), "first retry after 2 s");
    let mut outcomes = seen.lock().unwrap().clone();
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["deferred", "timeout"]);
    assert_eq!(backoff(1), Duration::from_secs(2));
    assert_eq!(backoff(8), Duration::from_secs(256));
    assert_eq!(backoff(30), Duration::from_secs(256), "capped");
    assert_eq!(backoff(0), Duration::from_secs(1));
    // The scanner comes back: the deferred row is scanned again and accepted.
    *scripted.0.lock().unwrap() = Verdict::Clean;
    store.rows.lock().unwrap().get_mut(&young).unwrap().due = true;
    run_once(&dyn_store, &scanner, &ScanSettings::default(), &observe).await.unwrap();
    assert_eq!(store.state(&young).0, ScanState::Accepted);
}

#[tokio::test]
async fn a_store_failure_is_reported_and_the_loop_keeps_going() {
    let store = Arc::new(MemoryStore::default());
    let handle = store.add(b"fine", 1);
    *store.fail.lock().unwrap() = true;
    let scanner: Arc<dyn Scanner> = Arc::new(Scripted(Mutex::new(Verdict::Clean), AtomicUsize::new(0)));
    let (observe, seen) = observer();
    let dyn_store: Arc<dyn ScanStore> = store.clone();
    let settings = ScanSettings { poll: Duration::from_millis(50), ..Default::default() };
    let task = tokio::spawn(run(dyn_store, scanner, settings, observe));
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(seen.lock().unwrap().contains(&"store_error"));
    assert_eq!(store.state(&handle).0, ScanState::Pending);
    *store.fail.lock().unwrap() = false;
    tokio::time::timeout(Duration::from_secs(5), async {
        while store.state(&handle).0 != ScanState::Accepted {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("accepted after the store recovered");
    task.abort();
}

#[test]
fn settings_and_states_validate() {
    assert!(ScanSettings::default().problem().is_none());
    for bad in [
        ScanSettings { poll: Duration::ZERO, ..Default::default() },
        ScanSettings { batch: 0, ..Default::default() },
        ScanSettings { batch: 65, ..Default::default() },
        ScanSettings { lease: Duration::from_secs(1), ..Default::default() },
        ScanSettings { max_pending: Duration::from_secs(1), ..Default::default() },
    ] {
        assert!(bad.problem().is_some(), "{bad:?}");
    }
    for state in [ScanState::Pending, ScanState::Accepted, ScanState::Rejected] {
        assert_eq!(ScanState::parse(state.as_str()), Some(state));
    }
    assert_eq!(ScanState::parse("pending"), None);
}

struct PausedScanner {
    verdict: Verdict,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}

impl Scanner for PausedScanner {
    fn scan<'a>(&'a self, _bytes: &'a [u8]) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async move {
            self.entered.notify_one();
            self.release.notified().await;
            self.verdict
        })
    }
}

#[tokio::test]
async fn superseded_workers_never_report_a_stale_verdict_or_defer() {
    for verdict in [Verdict::Clean, Verdict::Infected, Verdict::Unavailable] {
        let store = Arc::new(MemoryStore::default());
        let handle = store.add(b"payload", 1);
        let scanner = Arc::new(PausedScanner { verdict, entered: Default::default(), release: Default::default() });
        let (observe, seen) = observer();
        let old = tokio::spawn({
            let store: Arc<dyn ScanStore> = store.clone();
            let scanner: Arc<dyn Scanner> = scanner.clone();
            async move { run_once(&store, &scanner, &ScanSettings::default(), &observe).await }
        });
        tokio::time::timeout(Duration::from_secs(1), scanner.entered.notified()).await.unwrap();
        // Expiry and re-claim are controlled explicitly here; actual DB-clock
        // and SQL fencing are exercised in both adapter tests.
        store.rows.lock().unwrap().get_mut(&handle).unwrap().leased = false;
        let claimed = store.claim(1, Duration::from_secs(120)).await.unwrap().pop().unwrap();
        assert_eq!(claimed.attempts, 2);
        scanner.release.notify_one();
        assert_eq!(old.await.unwrap(), Ok(1));
        assert!(seen.lock().unwrap().is_empty(), "no successful metric for {verdict:?}");
        assert_eq!(store.state(&handle), (ScanState::Pending, 7, String::new()));
        assert!(store.rows.lock().unwrap()[&handle].leased, "new worker's lease remains held");
        assert!(!store.retry_in.lock().unwrap().contains_key(&handle));
        assert!(store.finish(&handle, claimed.attempts, false, "infected").await.unwrap());
        assert_eq!(store.state(&handle), (ScanState::Rejected, 0, "infected".into()));
    }
}

struct HangingScanner(AtomicUsize);
impl Scanner for HangingScanner {
    fn scan<'a>(&'a self, _bytes: &'a [u8]) -> Pin<Box<dyn Future<Output = Verdict> + Send + 'a>> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            std::future::pending().await
        })
    }
}

#[tokio::test]
async fn the_worker_bounds_a_hanging_scanner_by_its_lease_and_keeps_timeout_policy() {
    let store = Arc::new(MemoryStore::default());
    let (young, old) = (store.add(b"x", 1), store.add(b"y", 90_000));
    let hanging = Arc::new(HangingScanner(AtomicUsize::new(0)));
    let scanner: Arc<dyn Scanner> = hanging.clone();
    let dyn_store: Arc<dyn ScanStore> = store.clone();
    let (observe, seen) = observer();
    // Shortened internal timing for the test, not a valid public config.
    let settings = ScanSettings { lease: Duration::from_millis(1_250), ..ScanSettings::default() };
    assert_eq!(tokio::time::timeout(Duration::from_secs(3), run_once(&dyn_store, &scanner, &settings, &observe)).await.unwrap(), Ok(2));
    assert_eq!(hanging.0.load(Ordering::SeqCst), 2);
    assert_eq!(store.state(&young).0, ScanState::Pending);
    assert_eq!(store.state(&old), (ScanState::Rejected, 0, "timeout".into()));
    let mut outcomes = seen.lock().unwrap().clone();
    outcomes.sort_unstable();
    assert_eq!(outcomes, ["deferred", "timeout"]);
}
