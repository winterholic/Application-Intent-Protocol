//! FINAL-15: a backend killed under a pooled connection (a failover, `pg_terminate_backend`, the long soak's db_kill fault) fails the
//! next statement with 57P01 or a closed socket. Before COMMIT that is an unavailable database the caller may retry, not `WIRE.INTERNAL`.
use spike_v2_read::connect_with_url;
use spike_v3_write::classify_write_error;

const DB: &str = aip_test_support::test_database_url!();

#[tokio::test]
async fn a_statement_on_a_killed_connection_is_db_unavailable_not_internal() {
    let victim = connect_with_url(DB).await.unwrap();
    let pid: i32 = victim.query_one("SELECT pg_backend_pid()", &[]).await.unwrap().get(0);
    let killer = connect_with_url(DB).await.unwrap();
    killer.query_one("SELECT pg_terminate_backend($1)", &[&pid]).await.unwrap();
    let mut seen = Vec::new();
    for _ in 0..2 {
        let error = victim.query_one("SELECT 1", &[]).await.expect_err("the backend is gone");
        assert!(spike_v2_read::connection_lost(&error), "not recognised as a lost connection: {error:?}");
        let reject = classify_write_error("멱등 조회", error);
        seen.push(reject.code);
    }
    assert!(seen.iter().all(|code| *code == "WIRE.DB_UNAVAILABLE"), "{seen:?}");
}
