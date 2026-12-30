use aip_execution::pg_pool_telemetry::{begin_pool_phase, end_pool_phase, observe_pool, PoolOutcome, PoolPhase};
use spike_v2_read::OwnedConnection;
use std::{
    collections::VecDeque,
    ops::{Deref, DerefMut},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::Instant,
};
use tokio_postgres::Client;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PoolOptions {
    pub max_size: usize,
    pub acquire_timeout: Duration,
    pub idle_timeout: Duration,
}

impl Default for PoolOptions {
    fn default() -> Self {
        Self { max_size: 16, acquire_timeout: Duration::from_secs(2), idle_timeout: Duration::from_secs(60) }
    }
}

impl PoolOptions {
    pub fn validate(self) -> Result<Self, &'static str> {
        if self.max_size == 0 || self.max_size > Semaphore::MAX_PERMITS || self.acquire_timeout.is_zero() || self.idle_timeout.is_zero() {
            return Err("database pool size and timeouts must be positive and bounded");
        }
        Ok(self)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PoolError {
    Timeout,
    Closed,
    InvalidOptions,
    Connect,
    Reset,
}

/// A polled pool operation that is dropped while waiting is a cancellation,
/// not a successful operation or a database error.
struct PoolAttempt {
    cancelled: Option<PoolOutcome>,
    phase: PoolPhase,
    started: Instant,
}

impl PoolAttempt {
    fn new(phase: PoolPhase, cancelled: PoolOutcome) -> Self {
        begin_pool_phase(phase);
        Self { cancelled: Some(cancelled), phase, started: Instant::now() }
    }

    fn finish(mut self, outcome: PoolOutcome) {
        self.cancelled = None;
        end_pool_phase(self.phase, self.started.elapsed());
        observe_pool(outcome);
    }
}

impl Drop for PoolAttempt {
    fn drop(&mut self) {
        if let Some(outcome) = self.cancelled.take() {
            end_pool_phase(self.phase, self.started.elapsed());
            observe_pool(outcome);
        }
    }
}

struct IdleConnection {
    since: Instant,
    connection: OwnedConnection,
}

/// Supplies the connection URL at the moment a new connection is opened (SEC-10 hot reload). `None` fails the connect.
pub type UrlSource = Arc<dyn Fn() -> Option<String> + Send + Sync>;

struct PoolInner {
    url: Arc<str>,
    url_source: Option<UrlSource>,
    options: PoolOptions,
    checkouts: Arc<Semaphore>,
    idle: Mutex<VecDeque<IdleConnection>>,
    closed: AtomicBool,
}

#[derive(Clone)]
pub struct ConnectionPool(Arc<PoolInner>);

impl ConnectionPool {
    pub fn new(url: impl Into<Arc<str>>, options: PoolOptions) -> Result<Self, PoolError> {
        let options = options.validate().map_err(|_| PoolError::InvalidOptions)?;
        Ok(Self(Arc::new(PoolInner {
            url: url.into(),
            url_source: None,
            options,
            checkouts: Arc::new(Semaphore::new(options.max_size)),
            idle: Mutex::new(VecDeque::new()),
            closed: AtomicBool::new(false),
        })))
    }

    /// A pool whose new connections use the URL `source` answers at that moment, so a rotated database credential applies to every
    /// connection opened after the rotation without a restart. Connections already open keep working until they are recycled by the
    /// idle timeout. A source that has no value fails the connect (fail closed) instead of reusing a stale URL.
    pub fn with_url_source(url: impl Into<Arc<str>>, options: PoolOptions, source: UrlSource) -> Result<Self, PoolError> {
        let options = options.validate().map_err(|_| PoolError::InvalidOptions)?;
        Ok(Self(Arc::new(PoolInner {
            url: url.into(),
            url_source: Some(source),
            options,
            checkouts: Arc::new(Semaphore::new(options.max_size)),
            idle: Mutex::new(VecDeque::new()),
            closed: AtomicBool::new(false),
        })))
    }

    fn connect_url(&self) -> Result<String, PoolError> {
        match &self.0.url_source {
            Some(source) => source().filter(|url| !url.trim().is_empty()).ok_or(PoolError::Connect),
            None => Ok(self.0.url.to_string()),
        }
    }

    pub async fn acquire(&self) -> Result<PooledConnection, PoolError> {
        // Within what is left of a bounded request, not a fresh `acquire_timeout` after the earlier steps used the time.
        self.acquire_until(crate::budget::cap(self.0.options.acquire_timeout)).await
    }

    pub async fn acquire_until(&self, deadline: Instant) -> Result<PooledConnection, PoolError> {
        let attempt = PoolAttempt::new(PoolPhase::Acquire, PoolOutcome::AcquireCancelled);
        let result = self.acquire_inner(deadline).await;
        attempt.finish(match &result {
            Ok(_) => PoolOutcome::Acquired,
            Err(PoolError::Timeout) => PoolOutcome::AcquireTimeout,
            Err(PoolError::Closed) => PoolOutcome::AcquireClosed,
            Err(_) => PoolOutcome::AcquireConnect,
        });
        result
    }

    fn check_checkout_deadline(&self, deadline: Instant) -> Result<(), PoolError> {
        if self.0.closed.load(Ordering::Acquire) {
            return Err(PoolError::Closed);
        }
        if Instant::now() >= deadline {
            return Err(PoolError::Timeout);
        }
        Ok(())
    }

    async fn acquire_inner(&self, deadline: Instant) -> Result<PooledConnection, PoolError> {
        if self.0.closed.load(Ordering::Acquire) {
            return Err(PoolError::Closed);
        }
        let deadline = deadline.min(Instant::now() + self.0.options.acquire_timeout).min(Instant::now() + crate::server::DB_CONNECT_TIMEOUT);
        if Instant::now() >= deadline {
            return Err(PoolError::Timeout);
        }
        let permit = tokio::time::timeout_at(deadline, self.0.checkouts.clone().acquire_owned())
            .await
            .map_err(|_| PoolError::Timeout)?
            .map_err(|_| PoolError::Closed)?;
        self.check_checkout_deadline(deadline)?;

        loop {
            self.check_checkout_deadline(deadline)?;
            let idle = {
                let mut idle = self.0.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                idle.pop_front()
            };
            let Some(idle) = idle else { break };
            if !idle.connection.is_closed() && Instant::now().duration_since(idle.since) < self.0.options.idle_timeout {
                self.check_checkout_deadline(deadline)?;
                // The tenant-context round trip is part of the checkout budget. On a stalled or lost connection it would otherwise wait
                // without a bound; a connection whose setup was cut off is dropped here (never returned to the idle list).
                apply_tenancy_within(&idle.connection, deadline).await?;
                return Ok(PooledConnection { connection: Some(idle.connection), pool: self.0.clone(), permit: Some(permit) });
            }
            drop(idle);
        }

        self.check_checkout_deadline(deadline)?;
        let url = self.connect_url()?;
        let connection = tokio::time::timeout_at(deadline, spike_v2_read::connect_owned_with_url(&url))
            .await
            .map_err(|_| PoolError::Timeout)?
            .map_err(|_| PoolError::Connect)?;
        // timeout_at can return a ready result at its deadline. Do not
        // hand out a newly opened connection after the caller's budget.
        self.check_checkout_deadline(deadline)?;
        // SEC-02: the request's tenant context travels with every connection the request leases.
        apply_tenancy_within(&connection, deadline).await?;
        Ok(PooledConnection { connection: Some(connection), pool: self.0.clone(), permit: Some(permit) })
    }

    pub fn close(&self) {
        if self.0.closed.swap(true, Ordering::AcqRel) {
            return;
        }
        self.0.checkouts.close();
        self.0.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clear();
    }
}

/// Run the per-request tenant-context statements under the checkout deadline. A timeout is `PoolError::Timeout`; the caller drops the
/// connection (its protocol state is unknown after a cancelled round trip), so a cancelled connection is never reused.
async fn apply_tenancy_within(connection: &OwnedConnection, deadline: Instant) -> Result<(), PoolError> {
    match tokio::time::timeout_at(deadline, crate::tenancy::apply_to(connection)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(_)) => Err(PoolError::Connect),
        Err(_) => Err(PoolError::Timeout),
    }
}

pub struct PooledConnection {
    connection: Option<OwnedConnection>,
    pool: Arc<PoolInner>,
    permit: Option<OwnedSemaphorePermit>,
}

impl PooledConnection {
    pub async fn release(self) -> Result<(), PoolError> {
        let attempt = PoolAttempt::new(PoolPhase::Release, PoolOutcome::ReleaseCancelled);
        let result = self.release_inner().await;
        attempt.finish(match &result {
            Ok(()) => PoolOutcome::Released,
            Err(PoolError::Closed) => PoolOutcome::ReleaseClosed,
            Err(_) => PoolOutcome::ReleaseReset,
        });
        result
    }

    async fn release_inner(mut self) -> Result<(), PoolError> {
        let Some(connection) = self.connection.take() else { return Err(PoolError::Closed) };
        if self.pool.closed.load(Ordering::Acquire) {
            drop(connection);
            return Err(PoolError::Closed);
        }

        // The reset is bounded by what is left of the request as well: a request that has spent its budget does not wait for ROLLBACK and
        // DISCARD ALL round trips; the connection is dropped (the database rolls back on its own) and a later checkout opens a new one.
        let reset = crate::budget::timeout(self.pool.options.acquire_timeout, async {
            connection.batch_execute("ROLLBACK").await?;
            connection.batch_execute("DISCARD ALL").await
        })
        .await;
        match reset {
            Ok(Ok(())) => {}
            _ => {
                drop(connection);
                return Err(PoolError::Reset);
            }
        }
        connection.clear_type_cache();

        let mut idle = self.pool.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.pool.closed.load(Ordering::Acquire) {
            drop(idle);
            drop(connection);
            return Err(PoolError::Closed);
        }
        idle.push_back(IdleConnection { since: Instant::now(), connection });
        drop(idle);
        self.permit.take();
        Ok(())
    }
}

impl Drop for PooledConnection {
    fn drop(&mut self) {
        // A lease not explicitly returned is discarded, never put into idle.
        if self.connection.is_some() {
            observe_pool(PoolOutcome::Discarded);
        }
    }
}

impl Deref for PooledConnection {
    type Target = Client;
    fn deref(&self) -> &Self::Target {
        self.connection.as_ref().expect("released connection lease")
    }
}

impl DerefMut for PooledConnection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.connection.as_mut().expect("released connection lease")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn pool_options_have_bounded_defaults() {
        let options = PoolOptions::default();
        assert_eq!(options.max_size, 16);
        assert_eq!(options.acquire_timeout, Duration::from_secs(2));
        assert_eq!(options.idle_timeout, Duration::from_secs(60));
        assert!(PoolOptions { max_size: 0, ..options }.validate().is_err());
    }

    #[test]
    fn checkout_completion_gate_rejects_elapsed_budget_and_closed_pool() {
        let pool = ConnectionPool::new("host=unused", PoolOptions::default()).unwrap();
        assert_eq!(pool.check_checkout_deadline(Instant::now()), Err(PoolError::Timeout));
        assert_eq!(pool.check_checkout_deadline(Instant::now() + Duration::from_secs(5)), Ok(()));
        pool.close();
        assert_eq!(pool.check_checkout_deadline(Instant::now() + Duration::from_secs(5)), Err(PoolError::Closed));
    }

    #[tokio::test]
    async fn closed_pool_and_expired_deadline_reject_checkout() {
        let pool = ConnectionPool::new(aip_test_support::test_database_url!(), PoolOptions::default()).unwrap();
        assert!(matches!(pool.acquire_until(Instant::now()).await, Err(PoolError::Timeout)));
        pool.close();
        assert!(matches!(pool.acquire().await, Err(PoolError::Closed)));
    }

    fn outcome_count(phase: &str, result: &str) -> u64 {
        crate::metrics::snapshot().pool_outcomes.into_iter().find(|((p, r), _)| p == phase && r == result).map(|(_, n)| n).unwrap()
    }

    fn phase_duration_count(phase: &str) -> u64 {
        crate::metrics::snapshot().pool_phase_durations.into_iter().find(|(p, _, _, _)| p == phase).map(|(_, _, count, _)| count).unwrap()
    }

    #[tokio::test]
    async fn pool_outcomes_distinguish_deadline_closure_and_cancelled_wait() {
        let pool = ConnectionPool::new("host=127.0.0.1 port=1", PoolOptions { max_size: 1, ..PoolOptions::default() }).unwrap();
        let held = pool.0.checkouts.clone().acquire_owned().await.unwrap();
        let duration_before = phase_duration_count("acquire");
        let cancelled = outcome_count("acquire", "cancelled");
        let timed_out = outcome_count("acquire", "timeout");
        let closed = outcome_count("acquire", "closed");
        let mut waiting = Box::pin(pool.acquire());
        // Poll the actual checkout while the only permit is held, then cancel.
        assert!(
            std::future::poll_fn(|cx| {
                use std::future::Future;
                std::task::Poll::Ready(waiting.as_mut().poll(cx).is_pending())
            })
            .await
        );
        drop(waiting);
        assert!(outcome_count("acquire", "cancelled") > cancelled);
        assert!(phase_duration_count("acquire") > duration_before);
        assert!(matches!(pool.acquire_until(Instant::now()).await, Err(PoolError::Timeout)));
        assert!(outcome_count("acquire", "timeout") > timed_out);
        drop(held);
        assert_eq!(pool.0.checkouts.available_permits(), 1);
        pool.close();
        assert!(matches!(pool.acquire().await, Err(PoolError::Closed)));
        assert!(outcome_count("acquire", "closed") > closed);
        assert!(phase_duration_count("acquire") >= duration_before + 3);
    }

    #[tokio::test]
    async fn pool_outcomes_count_successful_return_and_unreleased_lease() {
        let pool = ConnectionPool::new(aip_test_support::test_database_url!(), PoolOptions { max_size: 1, ..PoolOptions::default() }).unwrap();
        let acquire_duration_before = phase_duration_count("acquire");
        let release_duration_before = phase_duration_count("release");
        let acquired = outcome_count("acquire", "ok");
        let released = outcome_count("release", "ok");
        let discarded = outcome_count("release", "discarded");
        let first = pool.acquire().await.unwrap();
        first.release().await.unwrap();
        let second = pool.acquire().await.unwrap();
        drop(second);
        assert!(outcome_count("acquire", "ok") >= acquired + 2);
        assert!(outcome_count("release", "ok") > released);
        assert!(outcome_count("release", "discarded") > discarded);
        assert!(phase_duration_count("acquire") >= acquire_duration_before + 2);
        assert!(phase_duration_count("release") > release_duration_before);
        assert_eq!(pool.0.checkouts.available_permits(), 1);
    }

    #[tokio::test]
    async fn release_reuses_connection_and_clears_session_state() {
        let pool = ConnectionPool::new(aip_test_support::test_database_url!(), PoolOptions::default()).unwrap();
        let first = pool.acquire().await.unwrap();
        let pid: i32 = first.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        let baseline_app_name: String = first.query_one("SELECT current_setting('application_name')", &[]).await.unwrap().get(0);
        first.batch_execute("SET application_name = 'aip-pool-test'; SELECT pg_advisory_lock(84721, 192); BEGIN").await.unwrap();
        first.release().await.unwrap();

        let second = pool.acquire().await.unwrap();
        let row =
            second.query_one("SELECT pg_backend_pid(), current_setting('application_name'), pg_try_advisory_lock(84721, 192)", &[]).await.unwrap();
        assert_eq!(row.get::<_, i32>(0), pid, "healthy connection should be reused");
        assert_eq!(row.get::<_, String>(1), baseline_app_name, "session settings must not leak between leases");
        assert!(row.get::<_, bool>(2), "session advisory locks must not leak between leases");
        second.query_one("SELECT pg_advisory_unlock(84721, 192)", &[]).await.unwrap();
        second.release().await.unwrap();
    }

    #[tokio::test]
    async fn checkout_is_bounded_by_pool_capacity_and_acquire_deadline() {
        let pool = ConnectionPool::new(
            aip_test_support::test_database_url!(),
            PoolOptions { max_size: 1, acquire_timeout: Duration::from_millis(30), ..PoolOptions::default() },
        )
        .unwrap();
        // 첫 checkout이 새 연결을 만들면 연결 시간이 30ms 기한 안에 들어가는지에 시험이 기대게 된다. 부하가 있으면 첫 호출이 먼저 Timeout이 난다.
        // 연결을 idle에 미리 넣어 첫 checkout이 연결을 만들지 않게 하고, 두 번째 호출만 30ms 기한을 받게 한다.
        warm(&pool).await;
        let first = pool.acquire().await.unwrap();
        let started = Instant::now();
        let result = pool.acquire().await;
        assert!(matches!(result, Err(PoolError::Timeout)), "the only slot is held, so the second checkout cannot succeed");
        assert!(started.elapsed() >= Duration::from_millis(30), "the second checkout must wait for its acquire deadline, not fail early");
        drop(first);
    }

    /// 새 연결을 만들어 idle 목록에 넣는다. 기한이 짧은 pool 시험의 첫 checkout이 연결 시간에 좌우되지 않게 한다.
    async fn warm(pool: &ConnectionPool) {
        let connection = spike_v2_read::connect_owned_with_url(&pool.0.url).await.unwrap();
        pool.0.idle.lock().unwrap().push_back(IdleConnection { since: Instant::now(), connection });
    }

    #[tokio::test]
    async fn new_connections_use_the_url_the_source_answers_at_that_moment_and_no_answer_closes_the_pool() {
        let answer = Arc::new(Mutex::new(Some("host=127.0.0.1 port=1 dbname=withdrawn user=nobody connect_timeout=1".to_owned())));
        let reader = answer.clone();
        let pool = ConnectionPool::with_url_source(
            "host=127.0.0.1 port=1 dbname=baked user=nobody connect_timeout=1",
            PoolOptions { max_size: 2, ..PoolOptions::default() },
            Arc::new(move || reader.lock().unwrap().clone()),
        )
        .unwrap();
        // The baked URL and the first answer are both unusable; only a later answer works, so the success proves the source is read
        // when a connection is opened and not once at construction.
        assert!(matches!(pool.acquire().await, Err(PoolError::Connect)));
        *answer.lock().unwrap() = Some(aip_test_support::test_database_url!().to_owned());
        let first = pool.acquire().await.unwrap();
        assert_eq!(first.query_one("SELECT 1", &[]).await.unwrap().get::<_, i32>(0), 1);
        first.release().await.unwrap();
        // A source with no value (the secret was withdrawn) opens nothing new, and does not fall back to the baked URL.
        *answer.lock().unwrap() = None;
        let reused = pool.acquire().await.expect("the idle connection opened before the withdrawal is still usable");
        assert!(matches!(pool.acquire().await, Err(PoolError::Connect)), "a second lease needs a new connection, which needs a URL");
        reused.release().await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_checkouts_use_distinct_bounded_connections() {
        let pool = ConnectionPool::new(aip_test_support::test_database_url!(), PoolOptions { max_size: 2, ..PoolOptions::default() }).unwrap();
        let (first, second) = tokio::join!(pool.acquire(), pool.acquire());
        let first = first.unwrap();
        let second = second.unwrap();
        let first_pid: i32 = first.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        let second_pid: i32 = second.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        assert_ne!(first_pid, second_pid);
        assert!(matches!(pool.acquire().await, Err(PoolError::Timeout)));
        first.release().await.unwrap();
        second.release().await.unwrap();
    }

    #[tokio::test]
    async fn dropping_lease_discards_connection_instead_of_reusing_it() {
        let pool = ConnectionPool::new(aip_test_support::test_database_url!(), PoolOptions { max_size: 1, ..PoolOptions::default() }).unwrap();
        let first = pool.acquire().await.unwrap();
        let first_pid: i32 = first.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        drop(first);

        let second = pool.acquire().await.unwrap();
        let second_pid: i32 = second.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        assert_ne!(second_pid, first_pid, "unreleased lease must be discarded");
        second.release().await.unwrap();
    }

    #[tokio::test]
    async fn checkout_discards_an_idle_connection_known_to_be_closed() {
        let pool = ConnectionPool::new(aip_test_support::test_database_url!(), PoolOptions { max_size: 1, ..PoolOptions::default() }).unwrap();
        let first = pool.acquire().await.unwrap();
        let first_pid: i32 = first.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        first.release().await.unwrap();

        let control = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
        let killed: bool = control.query_one("SELECT pg_terminate_backend($1)", &[&first_pid]).await.unwrap().get(0);
        assert!(killed);
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let closed = pool.0.idle.lock().unwrap().front().unwrap().connection.is_closed();
                if closed {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the idle connection driver must observe backend termination");

        let second = pool.acquire().await.unwrap();
        let second_pid: i32 = second.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        assert_ne!(second_pid, first_pid);
        second.release().await.unwrap();
    }

    #[tokio::test]
    async fn idle_timeout_evicts_old_connection_on_checkout() {
        let pool = ConnectionPool::new(
            aip_test_support::test_database_url!(),
            PoolOptions { max_size: 1, idle_timeout: Duration::from_millis(20), ..PoolOptions::default() },
        )
        .unwrap();
        let first = pool.acquire().await.unwrap();
        let first_pid: i32 = first.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        first.release().await.unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;

        let second = pool.acquire().await.unwrap();
        let second_pid: i32 = second.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        assert_ne!(second_pid, first_pid, "expired idle connection must be evicted");
        second.release().await.unwrap();
    }

    #[tokio::test]
    async fn failed_connect_does_not_consume_pool_capacity() {
        let pool = ConnectionPool::new(
            "host=127.0.0.1 port=1 user=postgres dbname=postgres",
            PoolOptions { max_size: 1, acquire_timeout: Duration::from_millis(250), ..PoolOptions::default() },
        )
        .unwrap();
        assert!(matches!(pool.acquire().await, Err(PoolError::Connect | PoolError::Timeout)));
        assert!(matches!(pool.acquire().await, Err(PoolError::Connect | PoolError::Timeout)));
    }

    /// A proxy in front of the test database. Once `hold` is set it swallows what a client sends on any connection (the connection
    /// stays open and silent), which is how a database that stops answering looks to the pool: no error, no close, no reply.
    async fn holding_proxy(hold: Arc<AtomicBool>, after_startup: Arc<AtomicBool>) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((client, _)) = listener.accept().await else { return };
                let (hold, after_startup) = (hold.clone(), after_startup.clone());
                tokio::spawn(async move {
                    use tokio::io::{AsyncReadExt, AsyncWriteExt};
                    let (host, port) = aip_test_support::endpoint(aip_test_support::test_database_url!()).unwrap();
                    let Ok(database) = tokio::net::TcpStream::connect((host.as_str(), port)).await else { return };
                    let (mut client_in, mut client_out) = client.into_split();
                    let (mut db_in, mut db_out) = database.into_split();
                    let up = async move {
                        let mut buffer = [0u8; 8192];
                        // `after_startup` lets the startup packet (the first chunk) through and holds everything after it.
                        let mut startup_seen = false;
                        loop {
                            let n = client_in.read(&mut buffer).await.unwrap_or(0);
                            if n == 0 {
                                return;
                            }
                            let held = hold.load(Ordering::SeqCst) || (after_startup.load(Ordering::SeqCst) && startup_seen);
                            startup_seen = true;
                            if !held && db_out.write_all(&buffer[..n]).await.is_err() {
                                return;
                            }
                        }
                    };
                    let down = async move {
                        let _ = tokio::io::copy(&mut db_in, &mut client_out).await;
                    };
                    tokio::select! { _ = up => {}, _ = down => {} }
                });
            }
        });
        address
    }

    fn tenant_scope<F: std::future::Future>(future: F) -> impl std::future::Future<Output = F::Output> {
        spike_v3_write::tenant_ctx::with_request_cell(async move {
            assert!(spike_v3_write::tenant_ctx::bind(spike_v3_write::tenant_ctx::TenantContext { actor: "1".into(), tenant: "t1".into() }));
            future.await
        })
    }

    /// FINAL-07: the tenant context query a checkout runs is part of the checkout, so it is bounded by the checkout's deadline.
    /// Before the fix a database that went silent between the pool's liveness check and this query held the checkout forever.
    #[tokio::test]
    async fn tenant_context_on_a_reused_connection_respects_the_checkout_deadline() {
        let hold = Arc::new(AtomicBool::new(false));
        let proxy = holding_proxy(hold.clone(), Arc::default()).await;
        let pool = ConnectionPool::new(aip_test_support::database_url_via_proxy(proxy.port()), PoolOptions { max_size: 1, ..PoolOptions::default() })
            .unwrap();
        let first = pool.acquire().await.unwrap();
        let first_pid: i32 = first.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        first.release().await.unwrap();
        hold.store(true, Ordering::SeqCst);

        let started = Instant::now();
        let outcome = tokio::time::timeout(
            Duration::from_secs(4),
            tenant_scope(async { pool.acquire_until(Instant::now() + Duration::from_millis(500)).await.map(|_| ()) }),
        )
        .await;
        let elapsed = started.elapsed();
        assert!(outcome.is_ok(), "the checkout was still waiting for the tenant context after 4 s");
        assert!(matches!(outcome.unwrap(), Err(PoolError::Timeout)), "a checkout past its deadline is a timeout");
        assert!(elapsed < Duration::from_millis(1200), "returned at the deadline, not later: {elapsed:?}");

        // The connection that was cancelled mid-query is discarded, never handed out again, and the slot is free.
        hold.store(false, Ordering::SeqCst);
        let second = tokio::time::timeout(Duration::from_secs(3), pool.acquire()).await.expect("the pool slot was returned").unwrap();
        let second_pid: i32 = second.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        assert_ne!(first_pid, second_pid, "a connection cancelled during the checkout must not be reused");
        second.release().await.unwrap();
    }

    #[tokio::test]
    async fn tenant_context_on_a_new_connection_respects_the_checkout_deadline() {
        let hold = Arc::new(AtomicBool::new(false));
        let after_startup = Arc::new(AtomicBool::new(true));
        let proxy = holding_proxy(hold.clone(), after_startup.clone()).await;
        let pool = ConnectionPool::new(aip_test_support::database_url_via_proxy(proxy.port()), PoolOptions { max_size: 1, ..PoolOptions::default() })
            .unwrap();
        // The handshake goes through, then the database goes silent: the first thing a new connection does after it is up is the tenant query.
        let started = Instant::now();
        let outcome = tokio::time::timeout(
            Duration::from_secs(4),
            tenant_scope(async { pool.acquire_until(Instant::now() + Duration::from_millis(900)).await.map(|_| ()) }),
        )
        .await;
        let elapsed = started.elapsed();
        assert!(outcome.is_ok(), "the checkout was still waiting for the tenant context after 4 s");
        assert!(outcome.unwrap().is_err());
        assert!(elapsed < Duration::from_millis(1500), "returned at the deadline, not later: {elapsed:?}");
        after_startup.store(false, Ordering::SeqCst);
        pool.acquire().await.expect("the slot is free again").release().await.unwrap();
    }

    #[tokio::test]
    async fn canceled_query_lease_is_discarded() {
        let pool = ConnectionPool::new(aip_test_support::test_database_url!(), PoolOptions { max_size: 1, ..PoolOptions::default() }).unwrap();
        let first = pool.acquire().await.unwrap();
        let first_pid: i32 = first.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        let query = first.query_one("SELECT pg_sleep(10)", &[]);
        assert!(tokio::time::timeout(Duration::from_millis(20), query).await.is_err());
        drop(first);

        let second = pool.acquire().await.unwrap();
        let second_pid: i32 = second.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
        assert_ne!(second_pid, first_pid, "lease dropped during a query must not be reused");
        second.release().await.unwrap();
    }
}
