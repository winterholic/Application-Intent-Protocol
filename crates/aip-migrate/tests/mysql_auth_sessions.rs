#![cfg(feature = "mysql")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
//! WBS 7.2.2: login sessions with single-use refresh tokens on a real MySQL 8.4 / MariaDB 11.4: rotation, replay revoking the
//! whole session, logout, account suspension, expiry and a race between concurrent refreshes of one token.
//! Run with `-- --ignored` against a run-owned container (`scripts/mysql-live-fixture.sh`).
use aip_migrate::mysql_auth_sessions::{Consume, Error, MysqlAuthChallenges, MysqlAuthSessions, Purpose, SessionPolicy, Verdict};
use aip_migrate::mysql_driver::MysqlDriver;
use aip_migrate::mysql_driver::mysql_async::{TxOpts, prelude::Queryable};
use std::sync::Arc;

const META: &str = "aip_t_auth_meta";
const SOURCE: &str = "aip_t_auth_src";
const FACTS: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

/// The tests share one schema pair, so they must not run at the same time.
static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Harness {
    driver: Arc<MysqlDriver>,
    _serial: tokio::sync::MutexGuard<'static, ()>,
}

impl Harness {
    async fn new() -> Self {
        let serial = SERIAL.lock().await;
        let var = if std::env::var("AIP_TEST_JOBS_URL").is_ok() { "AIP_TEST_JOBS_URL" } else { "AIP_TEST_MYSQL_URL" };
        let url = std::env::var(var).unwrap_or_else(|_| panic!("set {var} to a run-owned MySQL 8.4 or MariaDB 11.4 container"));
        aip_test_support::validate_mysql_admin_url(&url).unwrap_or_else(|reason| panic!("{var} is unsafe: {reason}"));
        let driver = MysqlDriver::connect(&url).await.expect("admin connection");
        let mut setup = driver.pool().get_conn().await.unwrap();
        for schema in [META, SOURCE] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{SOURCE}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{SOURCE}`.`t` (id INT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        drop(setup);
        driver.ensure_meta_schema_bootstrap(META, SOURCE, FACTS).await.expect("meta bootstrap creates the session tables");
        Self { driver: Arc::new(driver), _serial: serial }
    }

    async fn conn(&self) -> aip_migrate::mysql_driver::mysql_async::Conn {
        self.driver.pool().get_conn().await.unwrap()
    }

    async fn cell(&self, sql: String) -> Option<String> {
        self.conn().await.query_first::<Option<String>, _>(sql).await.unwrap().flatten()
    }
}

fn store(policy: SessionPolicy) -> MysqlAuthSessions {
    MysqlAuthSessions::new(META, policy).unwrap()
}

/// One refresh as the service runs it: consume, then the next token for a fresh one, committed either way.
async fn refresh(driver: &MysqlDriver, store: &MysqlAuthSessions, token: &str) -> (Consume, Option<String>) {
    let mut conn = driver.pool().get_conn().await.unwrap();
    let mut tx = conn.start_transaction(TxOpts::default()).await.unwrap();
    let outcome = store.consume(&mut tx, token).await.unwrap();
    let next = match &outcome {
        Consume::Fresh(consumed) => Some(store.issue_next(&mut tx, consumed).await.unwrap().refresh_token),
        _ => None,
    };
    tx.commit().await.unwrap();
    (outcome, next)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn refresh_tokens_rotate_and_a_replay_revokes_the_whole_session() {
    let h = Harness::new().await;
    let s = store(SessionPolicy::default());
    let mut c = h.conn().await;
    let first = s.open(&mut c, "user-1").await.unwrap();
    assert!(s.is_active(&mut c, &first.family, "user-1").await.unwrap());
    assert!(!s.is_active(&mut c, &first.family, "user-2").await.unwrap(), "a session belongs to its own subject only");

    // Only the digest is stored: the table holds 32 bytes, never the token.
    let stored = h.cell(format!("SELECT LENGTH(token_hash) FROM `{META}`.aip_auth_refresh_tokens")).await;
    assert_eq!(stored.as_deref(), Some("32"));
    assert_eq!(
        h.cell(format!("SELECT COUNT(*) FROM `{META}`.aip_auth_refresh_tokens WHERE HEX(token_hash) = UPPER('{}')", first.refresh_token))
            .await
            .as_deref(),
        Some("0")
    );

    let (outcome, next) = refresh(&h.driver, &s, &first.refresh_token).await;
    let second = next.expect("a fresh token yields the next one");
    assert!(matches!(&outcome, Consume::Fresh(c) if c.subject == "user-1" && c.family == first.family));
    assert_ne!(second, first.refresh_token);

    // The next token keeps working, and chains.
    let (outcome, third) = refresh(&h.driver, &s, &second).await;
    assert!(matches!(outcome, Consume::Fresh(_)));
    let third = third.unwrap();

    // Replaying the first token, which the original never rejected, ends the session. The newest token dies with it.
    let (replay, none) = refresh(&h.driver, &s, &first.refresh_token).await;
    assert!(matches!(&replay, Consume::Replayed { family, subject } if *family == first.family && subject == "user-1"), "{replay:?}");
    assert!(none.is_none());
    let (after, none) = refresh(&h.driver, &s, &third).await;
    assert_eq!(after, Consume::Revoked);
    assert!(none.is_none());
    assert!(!s.is_active(&mut c, &first.family, "user-1").await.unwrap());
    assert_eq!(h.cell(format!("SELECT revoked_reason FROM `{META}`.aip_auth_sessions")).await.as_deref(), Some("replay"));

    // A token nobody issued, and values that cannot be tokens, are unknown and change nothing.
    for bogus in ["", "x", &"y".repeat(257), "00000000000000000000000000000000"] {
        assert_eq!(refresh(&h.driver, &s, bogus).await.0, Consume::Unknown, "{bogus:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn locked_session_check_observes_revocation_after_an_earlier_snapshot() {
    let h = Harness::new().await;
    let s = store(SessionPolicy::default());
    let mut c = h.conn().await;
    let issued = s.open(&mut c, "user-1").await.unwrap();
    let mut tx = c.start_transaction(TxOpts::default()).await.unwrap();
    assert!(s.is_active(&mut tx, &issued.family, "user-1").await.unwrap());
    let mut other = h.conn().await;
    assert!(s.revoke_family(&mut other, &issued.family, "logout").await.unwrap());
    assert!(!s.is_active_locked(&mut tx, &issued.family, "user-1").await.unwrap());
    tx.rollback().await.unwrap();

    let second = s.open(&mut other, "user-1").await.unwrap();
    let mut tx = c.start_transaction(TxOpts::default()).await.unwrap();
    assert!(!s.is_active_locked(&mut tx, &second.family, "USER-1").await.unwrap());
    assert!(s.is_active_locked(&mut tx, &second.family, "user-1").await.unwrap());
    tx.rollback().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn concurrent_refreshes_of_one_token_let_exactly_one_through() {
    let h = Harness::new().await;
    let s = Arc::new(store(SessionPolicy::default()));
    let mut c = h.conn().await;
    let issued = s.open(&mut c, "user-1").await.unwrap();
    drop(c);
    let mut tasks = Vec::new();
    for _ in 0..8 {
        let (driver, s, token) = (h.driver.clone(), s.clone(), issued.refresh_token.clone());
        tasks.push(tokio::spawn(async move { refresh(&driver, &s, &token).await }));
    }
    let mut fresh = 0;
    let mut replayed = 0;
    let mut revoked = 0;
    for task in tasks {
        match task.await.unwrap().0 {
            Consume::Fresh(_) => fresh += 1,
            Consume::Replayed { .. } => replayed += 1,
            Consume::Revoked => revoked += 1,
            other => panic!("{other:?}"),
        }
    }
    assert_eq!(fresh, 1, "a refresh token is single use even when eight requests race");
    assert_eq!(fresh + replayed + revoked, 8);
    assert!(replayed >= 1, "the losers saw a used token");
    // The loser's replay revoked the session, so the winner's new token no longer works either.
    let mut c = h.conn().await;
    assert!(!s.is_active(&mut c, &issued.family, "user-1").await.unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn logout_and_account_suspension_end_sessions_and_nothing_else() {
    let h = Harness::new().await;
    let s = store(SessionPolicy::default());
    let mut c = h.conn().await;
    let a1 = s.open(&mut c, "alice").await.unwrap();
    let a2 = s.open(&mut c, "alice").await.unwrap();
    let b1 = s.open(&mut c, "bob").await.unwrap();

    // Logout ends one session even when presented with an already used token.
    let (_, next) = refresh(&h.driver, &s, &a1.refresh_token).await;
    let next = next.unwrap();
    assert!(s.revoke_by_token(&mut c, &a1.refresh_token, "logout").await.unwrap(), "a used token still names its session");
    assert!(!s.revoke_by_token(&mut c, &a1.refresh_token, "logout").await.unwrap(), "logging out twice changes nothing");
    assert!(!s.revoke_by_token(&mut c, "unknown", "logout").await.unwrap());
    assert_eq!(refresh(&h.driver, &s, &next).await.0, Consume::Revoked, "the token the cookie held before logout is dead");
    assert!(s.is_active(&mut c, &a2.family, "alice").await.unwrap(), "her other device stays logged in");

    // Suspension ends every session of the subject, not a neighbour's.
    assert_eq!(s.revoke_subject(&mut c, "alice", "suspended").await.unwrap(), 1, "a1 was already revoked");
    assert_eq!(refresh(&h.driver, &s, &a2.refresh_token).await.0, Consume::Revoked);
    assert!(s.is_active(&mut c, &b1.family, "bob").await.unwrap());
    assert!(matches!(refresh(&h.driver, &s, &b1.refresh_token).await.0, Consume::Fresh(_)));

    // A session revoked between consume and issue_next cannot mint a token.
    let mut tx = c.start_transaction(TxOpts::default()).await.unwrap();
    let c2 = s.open(&mut tx, "carol").await.unwrap();
    let Consume::Fresh(consumed) = s.consume(&mut tx, &c2.refresh_token).await.unwrap() else { panic!("fresh") };
    s.revoke_family(&mut tx, &consumed.family, "suspended").await.unwrap();
    assert_eq!(s.issue_next(&mut tx, &consumed).await.unwrap_err(), Error::Revoked);
    tx.commit().await.unwrap();
    assert_eq!(s.open(&mut c, "",).await.unwrap_err(), Error::InvalidSubject);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn tokens_expire_idle_and_sessions_expire_absolutely_and_purge_clears_them() {
    let h = Harness::new().await;
    let s = store(SessionPolicy { idle_secs: 2, absolute_secs: 4 });
    let mut c = h.conn().await;
    let idle = s.open(&mut c, "idle").await.unwrap();
    let busy = s.open(&mut c, "busy").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(2300)).await;
    assert_eq!(refresh(&h.driver, &s, &idle.refresh_token).await.0, Consume::Expired, "unused for longer than the idle window");

    // Use the second session just in time; its new token cannot outlive the 4 second session.
    let tight = store(SessionPolicy { idle_secs: 3, absolute_secs: 4 });
    let other = tight.open(&mut c, "capped").await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    let (outcome, next) = refresh(&h.driver, &tight, &other.refresh_token).await;
    assert!(matches!(outcome, Consume::Fresh(_)));
    let next = next.unwrap();
    let remaining: i64 = h
        .cell(format!("SELECT CAST(TIMESTAMPDIFF(SECOND, UTC_TIMESTAMP(6), expires_at) AS SIGNED) FROM `{META}`.aip_auth_refresh_tokens WHERE state = 'ACTIVE' AND family = '{}'", other.family))
        .await
        .unwrap()
        .parse()
        .unwrap();
    assert!(remaining <= 2, "capped by the absolute end, not idle + now: {remaining}");
    tokio::time::sleep(std::time::Duration::from_millis(3000)).await;
    assert_eq!(refresh(&h.driver, &tight, &next).await.0, Consume::Expired);
    assert!(!tight.is_active(&mut c, &other.family, "capped").await.unwrap());
    let _ = busy;

    // Purge removes ended sessions after the grace period together with their tokens, a bounded number per call.
    assert_eq!(s.purge(&mut c, 3600, 10).await.unwrap(), 0, "nothing has been over for an hour");
    assert_eq!(s.purge(&mut c, 0, 1).await.unwrap(), 1, "the limit bounds one call");
    assert_eq!(s.purge(&mut c, 0, 10).await.unwrap(), 2);
    assert_eq!(h.cell(format!("SELECT COUNT(*) FROM `{META}`.aip_auth_refresh_tokens")).await.as_deref(), Some("0"));
    assert_eq!(h.cell(format!("SELECT COUNT(*) FROM `{META}`.aip_auth_sessions")).await.as_deref(), Some("0"));
}

/// Verify the shared day-based policy at the native adapter boundary, not only in its in-memory converter.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn shared_default_and_partial_idle_policy_are_persisted_and_rotation_preserves_the_absolute_cap() {
    use aip_migrate::session_policy::{DEFAULT_ABSOLUTE_DAYS, DEFAULT_IDLE_DAYS, SECONDS_PER_DAY};
    let h = Harness::new().await;
    let defaults = SessionPolicy::from_days(DEFAULT_IDLE_DAYS, DEFAULT_ABSOLUTE_DAYS).unwrap();
    assert_eq!(defaults, SessionPolicy::default());
    let partial = SessionPolicy::from_days(2, DEFAULT_ABSOLUTE_DAYS).unwrap();
    assert_eq!(partial.idle_secs, 2 * SECONDS_PER_DAY);
    assert_eq!(partial.absolute_secs, defaults.absolute_secs);
    for (subject, policy) in [("default-fixture", defaults), ("partial-fixture", partial)] {
        let s = store(policy);
        let mut conn = h.conn().await;
        let first = s.open(&mut conn, subject).await.unwrap();
        let durations: (i64, i64) = conn
            .exec_first(
                format!(
                    "SELECT TIMESTAMPDIFF(SECOND,t.created_at,t.expires_at), TIMESTAMPDIFF(SECOND,s.created_at,s.absolute_expires_at) \
                     FROM `{META}`.aip_auth_refresh_tokens t JOIN `{META}`.aip_auth_sessions s ON t.family=s.family \
                     WHERE t.family=? AND t.state='ACTIVE'"
                ),
                (&first.family,),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(durations, (i64::from(policy.idle_secs), i64::from(policy.absolute_secs)));
        // Move the fixture's absolute deadline near the database clock without sleeping. Both policy variants
        // must issue the next token at the persisted absolute cap, rather than restarting the absolute lifetime.
        conn.exec_drop(
            format!("UPDATE `{META}`.aip_auth_sessions SET absolute_expires_at=DATE_ADD(UTC_TIMESTAMP(6),INTERVAL 120 SECOND) WHERE family=?"),
            (&first.family,),
        )
        .await
        .unwrap();
        let (outcome, next) = refresh(&h.driver, &s, &first.refresh_token).await;
        let Consume::Fresh(consumed) = outcome else { panic!("expected a valid refresh") };
        assert_eq!(consumed.family, first.family);
        assert_eq!(consumed.subject, subject);
        assert!(next.is_some());
        let capped: (u64, u64, u64) = conn
            .exec_first(
                format!(
                    "SELECT COUNT(*), COUNT(CASE WHEN t.state='USED' THEN 1 END), COUNT(CASE WHEN t.state='ACTIVE' AND t.expires_at=s.absolute_expires_at THEN 1 END) \
                     FROM `{META}`.aip_auth_refresh_tokens t JOIN `{META}`.aip_auth_sessions s ON t.family=s.family WHERE t.family=?"
                ),
                (&first.family,),
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(capped, (2, 1, 1));
    }
}

#[test]
fn policy_and_schema_are_validated() {
    assert_eq!(MysqlAuthSessions::new("meta", SessionPolicy::default()).unwrap_err(), Error::InvalidSchema);
    assert_eq!(MysqlAuthSessions::new(META, SessionPolicy { idle_secs: 0, absolute_secs: 10 }).unwrap_err(), Error::InvalidPolicy);
    assert_eq!(MysqlAuthSessions::new(META, SessionPolicy { idle_secs: 10, absolute_secs: 5 }).unwrap_err(), Error::InvalidPolicy);
    for schema in ["", "aip_", "aip_0", "aip_A", "aip_meta!"] {
        assert_eq!(MysqlAuthSessions::new(schema, SessionPolicy::default()).unwrap_err(), Error::InvalidSchema);
        assert_eq!(MysqlAuthChallenges::new(schema, 3).unwrap_err(), Error::InvalidSchema);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn mailbox_challenges_are_digests_spent_once_bounded_and_replaced_by_a_new_issue() {
    let h = Harness::new().await;
    let c = MysqlAuthChallenges::new(META, 3).unwrap();
    let mut conn = h.conn().await;
    assert_eq!(c.issue(&mut conn, "user-1", Purpose::EmailCode, "123456", 0).await.unwrap_err(), Error::InvalidPolicy);
    c.issue(&mut conn, "user-1", Purpose::EmailCode, "123456", 300).await.unwrap();
    let stored = h.cell(format!("SELECT HEX(secret_hash) FROM `{META}`.aip_auth_challenges WHERE subject = 'user-1'")).await.unwrap();
    assert_eq!(stored.len(), 64, "a SHA-256 digest");
    assert!(!stored.contains("123456"));

    // Another purpose or another subject cannot spend it; a wrong answer is counted.
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::ResetToken, "123456").await.unwrap(), Verdict::Absent);
    assert_eq!(c.redeem(&mut conn, "user-2", Purpose::EmailCode, "123456").await.unwrap(), Verdict::Absent);
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::EmailCode, "000000").await.unwrap(), Verdict::Wrong);
    assert_eq!(h.cell(format!("SELECT attempts FROM `{META}`.aip_auth_challenges WHERE subject = 'user-1'")).await.as_deref(), Some("1"));
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::EmailCode, "123456").await.unwrap(), Verdict::Accepted);
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::EmailCode, "123456").await.unwrap(), Verdict::Absent, "spent by the first right answer");

    // The attempt limit locks even the right secret; a new issue replaces the row and starts again.
    c.issue(&mut conn, "user-1", Purpose::EmailCode, "222222", 300).await.unwrap();
    for _ in 0..3 {
        assert_eq!(c.redeem(&mut conn, "user-1", Purpose::EmailCode, "000000").await.unwrap(), Verdict::Wrong);
    }
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::EmailCode, "222222").await.unwrap(), Verdict::Locked);
    c.issue(&mut conn, "user-1", Purpose::EmailCode, "333333", 300).await.unwrap();
    assert_eq!(
        c.redeem(&mut conn, "user-1", Purpose::EmailCode, "222222").await.unwrap(),
        Verdict::Wrong,
        "the old secret died with the replacement"
    );
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::EmailCode, "333333").await.unwrap(), Verdict::Accepted);

    // A stale delivery failure cannot clear a newer code, another purpose or another subject.
    c.issue(&mut conn, "user-1", Purpose::EmailCode, "111111", 300).await.unwrap();
    c.issue(&mut conn, "user-1", Purpose::EmailCode, "222222", 300).await.unwrap();
    c.issue(&mut conn, "user-1", Purpose::ResetToken, "reset", 300).await.unwrap();
    c.issue(&mut conn, "user-2", Purpose::EmailCode, "222222", 300).await.unwrap();
    c.clear_matching(&mut conn, "user-1", Purpose::EmailCode, "111111").await.unwrap();
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::EmailCode, "222222").await.unwrap(), Verdict::Accepted);
    c.issue(&mut conn, "user-1", Purpose::EmailCode, "333333", 300).await.unwrap();
    c.clear_matching(&mut conn, "user-1", Purpose::EmailCode, "333333").await.unwrap();
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::EmailCode, "333333").await.unwrap(), Verdict::Absent);
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::ResetToken, "reset").await.unwrap(), Verdict::Accepted);
    assert_eq!(c.redeem(&mut conn, "user-2", Purpose::EmailCode, "222222").await.unwrap(), Verdict::Accepted);

    // Expiry follows the database clock, and clear ends everything of a subject.
    c.issue(&mut conn, "user-1", Purpose::EmailCode, "444444", 300).await.unwrap();
    c.issue(&mut conn, "user-1", Purpose::ResetToken, "token", 300).await.unwrap();
    conn.query_drop(format!(
        "UPDATE `{META}`.aip_auth_challenges SET expires_at = DATE_SUB(UTC_TIMESTAMP(6), INTERVAL 1 SECOND) WHERE purpose = 'email_code'"
    ))
    .await
    .unwrap();
    assert_eq!(c.redeem(&mut conn, "user-1", Purpose::EmailCode, "444444").await.unwrap(), Verdict::Absent, "expired");
    c.clear(&mut conn, "user-1").await.unwrap();
    assert_eq!(h.cell(format!("SELECT COUNT(*) FROM `{META}`.aip_auth_challenges")).await.as_deref(), Some("0"));

    // Concurrent guesses are counted one by one: with 3 allowed, ten parallel wrong answers can never see more than 3 Wrong.
    c.issue(&mut conn, "user-1", Purpose::EmailCode, "555555", 300).await.unwrap();
    let mut guesses = Vec::new();
    for _ in 0..10 {
        let (driver, c) = (h.driver.clone(), c.clone());
        guesses.push(tokio::spawn(async move {
            let mut conn = driver.pool().get_conn().await.unwrap();
            let mut tx = conn.start_transaction(TxOpts::default()).await.unwrap();
            let verdict = c.redeem(&mut tx, "user-1", Purpose::EmailCode, "000000").await.unwrap();
            tx.commit().await.unwrap();
            verdict
        }));
    }
    let mut wrong = 0;
    for guess in guesses {
        if guess.await.unwrap() == Verdict::Wrong {
            wrong += 1;
        }
    }
    assert_eq!(wrong, 3, "the lock held under concurrency");

    // A password change ends the other sessions of the account and keeps the one that made it.
    let s = store(SessionPolicy::default());
    let keep = s.open(&mut conn, "user-9").await.unwrap();
    let other = s.open(&mut conn, "user-9").await.unwrap();
    let stranger = s.open(&mut conn, "user-8").await.unwrap();
    assert_eq!(s.revoke_others(&mut conn, "user-9", &keep.family, "password_changed").await.unwrap(), 1);
    assert!(s.is_active(&mut conn, &keep.family, "user-9").await.unwrap());
    assert!(!s.is_active(&mut conn, &other.family, "user-9").await.unwrap());
    assert!(s.is_active(&mut conn, &stranger.family, "user-8").await.unwrap(), "another account is untouched");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "live: needs a dedicated MySQL 8.4 container (scripts/mysql-live-fixture.sh); run with -- --ignored"]
async fn rotation_does_not_issue_after_the_absolute_session_deadline() {
    let h = Harness::new().await;
    let s = store(SessionPolicy::default());
    let mut conn = h.conn().await;
    let mut tx = conn.start_transaction(TxOpts::default()).await.unwrap();
    let first = s.open(&mut tx, "session-fixture").await.unwrap();
    let Consume::Fresh(consumed) = s.consume(&mut tx, &first.refresh_token).await.unwrap() else { panic!("expected fresh fixture") };
    // Model the database clock having crossed the absolute deadline
    // without relying on a sleep or on a wall-clock race in the test.
    tx.exec_drop(
        format!("UPDATE {META}.aip_auth_sessions SET absolute_expires_at = UTC_TIMESTAMP(6) WHERE family = ?"),
        (&consumed.family,),
    ).await.unwrap();
    assert_eq!(s.issue_next(&mut tx, &consumed).await.unwrap_err(), Error::Revoked);
    tx.commit().await.unwrap();
    assert!(!s.is_active(&mut conn, &first.family, "session-fixture").await.unwrap());
}
