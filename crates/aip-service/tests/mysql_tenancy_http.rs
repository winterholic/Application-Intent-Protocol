#![cfg(feature = "mysql")]
//! SEC-02 on MySQL 8.4 through the transport. MySQL has no row-level security, so `aip service tenancy enable` replaces the engine
//! view of each scoped resource with a fenced one (owner = active tenant, active membership, `WITH CASCADED CHECK OPTION`) and the
//! adapter sets the request's tenant on every connection it leases. The definition's own policies say `rows read when true`: the
//! views are the only thing that separates the tenants, so each case below is an attack on them (read, create, apply, bundle,
//! compose, aggregate, replay, revocation, direct SQL on the runtime account, tampering at startup). Run with `-- --ignored`
//! against a run-owned container.
mod support;
use aip_migrate::mysql_driver::mysql_async::prelude::Queryable;
use serde_json::{Value, json};
use spike_v6_transport::infrastructure::Infrastructure;
use support::{Fixture, Options, SERIAL};

const META: &str = "aip_t_mysql_tenancy";
const SOURCE: &str = "aip_t_mysql_tenancy_src";

const DEFINITION: &str = r#"
resource User { fields { id: Id } }
actor User
access anyone(a: User) = true
resource Org {
  fields { id: Id; name: Text(1..40) }
  rows read when true
}
resource Membership {
  fields { id: Id; user: User; org: Org; active: Bool }
  unique user, org
  rows read when user = actor
  expose read { select id, org, active; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
resource Note {
  fields { id: Id; org: Org; owner: User; title: Text(1..40); seq: Int(0..1000); closed: Bool }
  unique org, title
  rows read when true
  expose read {
    select id, org, title, seq, closed
    filter id.eq, title.eq
    sort id
    budget { rows 20; depth 1; deadline 1s; cost 100 }
  }
  aggregate total: Int { source Note; sourceAccess anyone(actor); callerFilter none; rowOutput none; release sum(seq) }
  aggregate howMany: Int { source Note; sourceAccess anyone(actor); callerFilter none; rowOutput none; release count public }
  expose aggregate total
  expose aggregate howMany
  transition close { from closed = false; allow true; to closed = true }
  expose apply close { target id; bulk maxRows 5 }
  transition seal { from closed = false; allow true; to closed = true; notify owner "note.sealed" }
  expose apply seal { target id; bulk maxRows 5 }
  expose create { allow owner = actor; fields org, owner, title, seq, closed }
  expose compose { bulk maxRows 5; transitions close }
}
operation job tenantProbe {
  input {}
  output { seen: Int; fileId: Text; cursor: Text }
  allow actor != null
  access read.Note, files.documents, events.documentReady
  effect managed
  deadline 10s
  implementation "data.tenantProbe"
}
operation job drainOrders {
  input {}
  output { n: Int }
  allow actor != null
  access messages.orders
  effect managed
  deadline 10s
  implementation "data.drainOrders"
}
operation job consumeOrder {
  input { message: Text }
  output { seen: Int }
  allow actor != null
  access read.Note, messages.orders, events.documentReady
  effect managed
  deadline 10s
  implementation "data.consumeOrder"
}
operation job onSealed {
  input { event: Text(1..4096) }
  output { seen: Int }
  allow actor != null
  access read.Note, events.documentReady
  effect managed
  deadline 10s
  implementation "data.onSealed"
}
operation job tick {
  input {}
  output { seen: Int }
  allow actor != null
  access read.Note, events.documentReady
  effect managed
  deadline 10s
  implementation "data.tick"
}
resource Tag {
  fields { id: Id; org: Org; note: Note; label: Text(1..20) }
  rows read when true
  expose read { select id, org, note, label; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
  expose create { allow true; fields org, note, label }
}
"#;

fn declaration() -> Value {
    json!({
        "root": "Org",
        "membership": {"resource": "Membership", "actor": "user", "tenant": "org", "active": "active"},
        "scoped": {"Note": "org", "Tag": "org"},
        "global": []
    })
}

fn options() -> Options {
    Options {
        meta: META,
        source: SOURCE,
        definition: DEFINITION,
        seed: vec![
            "INSERT INTO `{SOURCE}`.`user` (id) VALUES (1),(2),(3),(4),(5)".into(),
            "INSERT INTO `{SOURCE}`.`org` (id, name) VALUES (1,'alpha'),(2,'beta')".into(),
            "INSERT INTO `{SOURCE}`.`membership` (id, user_id, org_id, active) VALUES (1,1,1,1),(2,2,2,1),(3,3,1,1),(4,3,2,1),(5,4,1,0),(6,4,2,1)"
                .into(),
            "INSERT INTO `{SOURCE}`.`note` (id, org_id, owner_id, title, seq, closed) VALUES \
             (11,1,1,'shared',5,0),(12,1,1,'a-only',7,0),(21,2,2,'shared',100,0),(22,2,2,'b-secret',200,0)"
                .into(),
            "INSERT INTO `{SOURCE}`.`tag` (id, org_id, note_id, label) VALUES (31,1,11,'a-tag'),(41,2,21,'b-tag')".into(),
        ],
        infrastructure: Infrastructure::default(),
    }
}

async fn start() -> Fixture {
    start_with(Infrastructure::default()).await
}

async fn start_with(infrastructure: Infrastructure) -> Fixture {
    principals(Fixture::start_tenant(Options { infrastructure, ..options() }, declaration()).await).await
}

/// The same deployment with the durable-job adapter and the Node workers of the PostgreSQL surfaces fixture.
async fn start_jobs() -> Fixture {
    start_jobs_with(Infrastructure::default()).await
}

async fn start_jobs_with(infrastructure: Infrastructure) -> Fixture {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../spikes/spike-v6-transport/tests/fixtures/tenancy-surfaces").into();
    principals(Fixture::start_tenant_jobs(Options { infrastructure, ..options() }, declaration(), dir).await).await
}

async fn principals(f: Fixture) -> Fixture {
    f.sql(&format!(
        "INSERT INTO `{META}`.aip_principals (issuer, subject, actor_id, enabled, min_iat) VALUES \
         ('https://issuer.test','user-1',1,1,0), ('https://issuer.test','user-2',2,1,0), ('https://issuer.test','user-3',3,1,0), \
         ('https://issuer.test','user-4',4,1,0), ('https://issuer.test','user-5',5,1,0)"
    ))
    .await;
    f
}

async fn call(f: &Fixture, actor: i64, tenant: Option<&str>, path: &str, body: &Value) -> Value {
    let headers = tenant.map(|t| format!("x-aip-tenant: {t}\r\n")).unwrap_or_default();
    f.post_with(path, Some(actor), &headers, body).await.1
}

fn read_notes() -> Value {
    json!({"query": {"read": "Note", "select": ["id", "org", "title", "seq"], "sort": [{"field": "id"}]}})
}

fn ids(reply: &Value) -> Vec<i64> {
    reply["rows"]
        .as_array()
        .unwrap_or_else(|| panic!("{reply}"))
        .iter()
        .map(|r| r["id"].as_str().map_or_else(|| r["id"].as_i64().unwrap(), |s| s.parse().unwrap()))
        .collect()
}

fn create(key: &str, org: i64, title: &str) -> Value {
    json!({"key": key, "request": {"atomic": [{"create": "Note", "values": {"org": org.to_string(), "owner": "3", "title": title, "seq": 1, "closed": false}}]}})
}

async fn visible(conn: &mut aip_migrate::mysql_driver::mysql_async::Conn) -> i64 {
    conn.query_first::<i64, _>(format!("SELECT COUNT(*) FROM `{META}`.note")).await.unwrap().unwrap()
}

fn strip(v: &Value) -> Value {
    let mut v = v.clone();
    v.as_object_mut().unwrap().remove("requestId");
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn reads_and_aggregates_see_only_the_active_tenant_and_every_refusal_looks_the_same() {
    let _serial = SERIAL.lock().await;
    let f = start().await;
    // Same definition policy (`true`), different active tenant: the fence is the only difference.
    assert_eq!(ids(&call(&f, 1, Some("1"), "/read", &read_notes()).await), vec![11, 12]);
    assert_eq!(ids(&call(&f, 2, Some("2"), "/read", &read_notes()).await), vec![21, 22]);
    // A member of both tenants sees exactly one of them per request, never the union.
    assert_eq!(ids(&call(&f, 3, Some("1"), "/read", &read_notes()).await), vec![11, 12]);
    assert_eq!(ids(&call(&f, 3, Some("2"), "/read", &read_notes()).await), vec![21, 22]);
    // No active tenant: no scoped row at all, not a fallback to a first tenant.
    assert_eq!(ids(&call(&f, 3, None, "/read", &read_notes()).await), Vec::<i64>::new());
    // A filter matching the other tenant's natural key matches only the active tenant's row.
    let by_title = json!({"query": {"read": "Note", "select": ["id", "org"], "filter": [{"field": "title", "op": "eq", "value": "shared"}], "sort": [{"field": "id"}]}});
    assert_eq!(ids(&call(&f, 3, Some("2"), "/read", &by_title).await), vec![21]);
    // A scoped reference into the other tenant resolves to nothing.
    let tags = json!({"query": {"read": "Tag", "select": ["id", "note"], "sort": [{"field": "id"}]}});
    assert_eq!(ids(&call(&f, 3, Some("1"), "/read", &tags).await), vec![31]);
    // Unknown tenant, a tenant the caller never joined, a revoked membership and an anonymous caller are one and the same refusal.
    let refusals = [
        call(&f, 1, Some("2"), "/read", &read_notes()).await,
        call(&f, 1, Some("99"), "/read", &read_notes()).await,
        call(&f, 4, Some("1"), "/read", &read_notes()).await,
        call(&f, 5, Some("1"), "/read", &read_notes()).await,
    ];
    for refusal in &refusals {
        assert_eq!((refusal["ok"].clone(), refusal["code"].clone()), (json!(false), json!("WIRE.TENANT_FORBIDDEN")), "{refusal}");
        assert_eq!(strip(refusal), strip(&refusals[0]), "refusals differ");
    }
    for bad in ["0", "01", "-1", "1;DROP", "x", "99999999999999999999"] {
        assert_eq!(call(&f, 1, Some(bad), "/read", &read_notes()).await["code"], "WIRE.BAD_REQUEST", "{bad}");
    }
    // Aggregates count only the active tenant, also the legacy public count.
    let agg = |name: &'static str| json!({"query": {"aggregate": format!("Note.{name}")}});
    assert_eq!(call(&f, 3, Some("1"), "/read", &agg("total")).await["rows"][0], json!(12));
    assert_eq!(call(&f, 3, Some("2"), "/read", &agg("total")).await["rows"][0], json!(300));
    f.sql(&format!("INSERT INTO `{SOURCE}`.note (id, org_id, owner_id, title, seq, closed) VALUES (23,2,2,'more',1,0)")).await;
    assert_eq!(call(&f, 3, Some("1"), "/read", &agg("howMany")).await["rows"][0], json!(2));
    assert_eq!(call(&f, 3, Some("2"), "/read", &agg("howMany")).await["rows"][0], json!(3));
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn writes_cannot_place_move_or_reference_rows_across_tenants() {
    let _serial = SERIAL.lock().await;
    let f = start().await;
    let count = |sql: String| {
        let f = &f;
        async move { f.count(&sql).await }
    };
    // Uniqueness is per tenant: a title the other tenant has is free here, an own duplicate is refused.
    assert_eq!(call(&f, 3, Some("1"), "/apply", &create("c1", 1, "shared")).await["ok"], false);
    assert_eq!(call(&f, 3, Some("1"), "/apply", &create("c2", 1, "fresh")).await["ok"], true);
    assert_eq!(call(&f, 3, Some("2"), "/apply", &create("c3", 2, "a-only")).await["ok"], true);
    // Active A cannot place a row into B although the caller is a member of B.
    let foreign = call(&f, 3, Some("1"), "/apply", &create("c4", 2, "planted")).await;
    assert_eq!((foreign["ok"].clone(), foreign["code"].clone()), (json!(false), json!("WIRE.TENANT_FORBIDDEN")), "{foreign}");
    assert_eq!(count(format!("SELECT COUNT(*) FROM `{SOURCE}`.note WHERE title='planted'")).await, 0);
    // No active tenant: nothing can be created anywhere.
    let none = call(&f, 3, None, "/apply", &create("c5", 1, "nowhere")).await;
    assert_eq!(none["code"], "WIRE.TENANT_FORBIDDEN", "{none}");
    // A scoped row may not reference a row of another tenant.
    let tag = |key: &str, note: i64, label: &str| json!({"key": key, "request": {"atomic": [{"create": "Tag", "values": {"org": "1", "note": note.to_string(), "label": label}}]}});
    let cross = call(&f, 3, Some("1"), "/apply", &tag("c6", 21, "cross")).await;
    assert_eq!(cross["ok"], false, "{cross}");
    assert_eq!(count(format!("SELECT COUNT(*) FROM `{SOURCE}`.tag WHERE label='cross'")).await, 0);
    assert_eq!(call(&f, 3, Some("1"), "/apply", &tag("c7", 11, "ok")).await["ok"], true);

    // apply: the other tenant's row is missing for the caller, so ids cannot be probed.
    let close = |key: &str, id: i64| json!({"key": key, "request": {"apply": "Note.close", "target": {"ids": [id.to_string()]}}});
    let foreign_close = call(&f, 3, Some("1"), "/apply", &close("a1", 21)).await;
    let absent_close = call(&f, 3, Some("1"), "/apply", &close("a2", 9999)).await;
    assert_eq!(foreign_close["ok"], false, "{foreign_close}");
    assert_eq!((foreign_close["code"].clone(), foreign_close["message"].clone()), (absent_close["code"].clone(), absent_close["message"].clone()));
    assert_eq!(count(format!("SELECT COUNT(*) FROM `{SOURCE}`.note WHERE id=21 AND closed=1")).await, 0);
    assert_eq!(call(&f, 3, Some("1"), "/apply", &close("a3", 12)).await["ok"], true);
    // The same idempotency key under another tenant is a different request: no receipt crosses tenants.
    let other = call(&f, 3, Some("2"), "/apply", &close("a3", 22)).await;
    assert_eq!(other["ok"], true, "{other}");
    assert_eq!(other.get("replayed"), None, "{other}");

    // bundle: a foreign step rolls the whole bundle back, including the valid step before it.
    let bundle = json!({"key": "b1", "request": {"atomic": [
        {"create": "Note", "values": {"org": "1", "owner": "3", "title": "bundle-ok", "seq": 1, "closed": false}},
        {"create": "Note", "values": {"org": "2", "owner": "3", "title": "bundle-foreign", "seq": 1, "closed": false}}]}});
    let reply = call(&f, 3, Some("1"), "/apply", &bundle).await;
    assert_eq!((reply["ok"].clone(), reply["code"].clone()), (json!(false), json!("WIRE.TENANT_FORBIDDEN")), "{reply}");
    assert_eq!(count(format!("SELECT COUNT(*) FROM `{SOURCE}`.note WHERE title LIKE 'bundle-%'")).await, 0);
    let mixed = json!({"key": "b2", "request": {"atomic": [{"apply": "Note.close", "target": {"ids": ["11"]}}, {"apply": "Note.close", "target": {"ids": ["21"]}}]}});
    assert_eq!(call(&f, 3, Some("1"), "/apply", &mixed).await["ok"], false);
    assert_eq!(count(format!("SELECT COUNT(*) FROM `{SOURCE}`.note WHERE id IN (11,21) AND closed=1")).await, 0);

    // compose: a target of the other tenant is missing, nothing of the valid target stays.
    let compose = |key: &str, ids: Vec<&str>| json!({"key": key, "request": {"atomic": [{"compose": "Note", "targets": {"ids": ids}, "steps": [{"transition": "close"}]}]}});
    assert_eq!(call(&f, 3, Some("1"), "/apply", &compose("m1", vec!["11", "21"])).await["ok"], false);
    assert_eq!(count(format!("SELECT COUNT(*) FROM `{SOURCE}`.note WHERE id IN (11,21) AND closed=1")).await, 0);
    assert_eq!(call(&f, 3, Some("1"), "/apply", &compose("m2", vec!["11"])).await["ok"], true);
    f.server.shutdown().await.unwrap();
}

/// The fence does not depend on the planners: even statements written by hand on the runtime account are held by the views.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn hand_written_statements_on_the_runtime_account_stay_inside_the_active_tenant() {
    let _serial = SERIAL.lock().await;
    let f = start().await;
    let mut conn = f.runtime.pool().get_conn().await.unwrap();
    // No tenant variable: nothing is visible and nothing can be inserted.
    assert_eq!(visible(&mut conn).await, 0);
    conn.query_drop("SET @aip_tenant = 1, @aip_actor = 3").await.unwrap();
    assert_eq!(visible(&mut conn).await, 2);
    // A member of tenant 1 who names tenant 2 as active sees tenant 2 only while really a member; an outsider sees nothing.
    conn.query_drop("SET @aip_tenant = 1, @aip_actor = 5").await.unwrap();
    assert_eq!(visible(&mut conn).await, 0, "a stranger of the tenant sees none of its rows");
    conn.query_drop("SET @aip_tenant = 1, @aip_actor = 3").await.unwrap();
    let attempts = [
        format!("INSERT INTO `{META}`.note (id, org_id, owner_id, title, seq, closed) VALUES (98, 2, 3, 'direct', 1, 0)"),
        format!("UPDATE `{META}`.note SET org_id = 2 WHERE id = 11"),
        format!("INSERT INTO `{META}`.tag (id, org_id, note_id, label) VALUES (99, 1, 21, 'direct')"),
    ];
    for sql in &attempts {
        let refused = conn.query_drop(sql.as_str()).await.unwrap_err().to_string();
        assert!(refused.contains("CHECK OPTION failed") || refused.contains("1369"), "{sql}: {refused}");
    }
    // The other tenant's rows are not even addressable.
    conn.query_drop(format!("UPDATE `{META}`.note SET title = 'hijack' WHERE id = 21")).await.unwrap();
    conn.query_drop(format!("DELETE FROM `{META}`.note WHERE id = 22")).await.unwrap();
    assert_eq!(f.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.note WHERE id IN (21,22) AND title IN ('shared','b-secret')")).await, 2);
    // Revocation is seen by the next statement (autocommit) and not at the next request.
    f.sql(&format!("UPDATE `{SOURCE}`.membership SET active = 0 WHERE user_id = 3 AND org_id = 1")).await;
    assert_eq!(visible(&mut conn).await, 0, "a revoked member must lose the rows at once");
    assert!(
        conn.query_drop(format!("INSERT INTO `{META}`.note (id, org_id, owner_id, title, seq, closed) VALUES (97, 1, 3, 'late', 1, 0)"))
            .await
            .is_err()
    );
    drop(conn);
    let reply = call(&f, 3, Some("1"), "/read", &read_notes()).await;
    assert_eq!(reply["code"], "WIRE.TENANT_FORBIDDEN", "{reply}");
    assert_eq!(ids(&call(&f, 3, Some("2"), "/read", &read_notes()).await), vec![21, 22]);
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn a_server_start_refuses_a_fence_that_is_missing_changed_or_unreadable() {
    let _serial = SERIAL.lock().await;
    let f = start().await;
    let model =
        spike_v6_transport::tenancy::TenancyConfig::clone(&serde_json::from_value(declaration()).unwrap()).validate_external(&f.facts).unwrap();
    let fence = aip_service::mysql_tenancy::fence(&model);
    let check = || aip_service::mysql_tenancy::verify(&f.runtime, META, &f.facts, &f.mapping, &fence);
    check().await.unwrap();
    let config = f.config.clone().unwrap();
    let cli = |command| aip_service::run(aip_service::Command::Tenancy { config: config.clone(), command });
    let status = cli(aip_service::TenancyCommand::Status).await.unwrap();
    assert_eq!(status["installed"], true, "{status}");

    // A view someone replaced by a plain one.
    f.sql(&format!(
        "CREATE OR REPLACE SQL SECURITY INVOKER VIEW `{META}`.note AS SELECT id AS id, org_id AS org, owner_id AS owner, title AS title, seq AS seq, closed AS closed FROM `{SOURCE}`.note"
    ))
    .await;
    let error = check().await.unwrap_err();
    assert!(error.contains("tenancy"), "{error}");
    assert_eq!(cli(aip_service::TenancyCommand::Status).await.unwrap()["installed"], false);
    // `enable` puts the declared fence back; the function bodies are part of the seal too.
    cli(aip_service::TenancyCommand::Enable).await.unwrap();
    check().await.unwrap();
    f.sql(&format!("DROP FUNCTION `{META}`.aip_tenant")).await;
    f.sql(&format!("CREATE FUNCTION `{META}`.aip_tenant() RETURNS VARCHAR(64) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NO SQL RETURN '1'")).await;
    assert!(check().await.is_err(), "a function that always answers tenant 1 must be detected");
    cli(aip_service::TenancyCommand::Enable).await.unwrap();
    check().await.unwrap();
    // The runtime role cannot call the seal: the start says which grant is missing.
    f.sql("REVOKE EXECUTE ON `aip_t_mysql_tenancy`.* FROM 'aip_t_writer'@'%'").await;
    let error = check().await.unwrap_err();
    assert!(error.contains("EXECUTE"), "{error}");
    f.sql("GRANT EXECUTE ON `aip_t_mysql_tenancy`.* TO 'aip_t_writer'@'%'").await;
    check().await.unwrap();
    // `disable` returns plain views and a server whose declaration still says tenancy refuses to start.
    cli(aip_service::TenancyCommand::Disable).await.unwrap();
    assert!(check().await.is_err());
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn a_tenant_header_sent_to_a_server_without_tenancy_is_refused_not_ignored() {
    let _serial = SERIAL.lock().await;
    let f = Fixture::start(options()).await;
    f.sql(&format!(
        "INSERT INTO `{META}`.aip_principals (issuer, subject, actor_id, enabled, min_iat) VALUES ('https://issuer.test','user-1',1,1,0)"
    ))
    .await;
    let reply = call(&f, 1, Some("1"), "/read", &read_notes()).await;
    assert_eq!(reply["code"], "WIRE.TENANT_UNSUPPORTED", "{reply}");
    assert_eq!(ids(&call(&f, 1, None, "/read", &read_notes()).await), vec![11, 12, 21, 22]);
    f.server.shutdown().await.unwrap();
}

/// SEC-12 x SEC-02 on MySQL: a `tenant` policy counts the active tenant's requests across its members, and a request the tenant fence
/// refuses never reaches admission, so it cannot spend the tenant's window.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn a_tenant_rate_policy_is_shared_by_its_members_and_not_by_other_tenants() {
    let _serial = SERIAL.lock().await;
    let policy: spike_v6_transport::admission::RatePolicy =
        serde_json::from_value(json!({"name": "tenant-reads", "scope": "tenant", "routes": ["read"], "actions": [], "limit": 4, "window_ms": 60000}))
            .unwrap();
    let f = start_with(Infrastructure { rate_policies: vec![policy], ..Default::default() }).await;
    for actor in [1, 3, 3, 1] {
        assert_eq!(ids(&call(&f, actor, Some("1"), "/read", &read_notes()).await), vec![11, 12]);
    }
    for actor in [1, 3] {
        let refused = call(&f, actor, Some("1"), "/read", &read_notes()).await;
        assert_eq!(refused["code"], "WIRE.RATE_LIMITED", "{refused}");
    }
    // Another tenant has its own window, also for a caller who is a member of the exhausted one.
    assert_eq!(ids(&call(&f, 3, Some("2"), "/read", &read_notes()).await), vec![21, 22]);
    assert_eq!(ids(&call(&f, 2, Some("2"), "/read", &read_notes()).await), vec![21, 22]);
    let spent = f.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_rate_limits")).await;
    let forged = call(&f, 2, Some("1"), "/read", &read_notes()).await;
    assert_eq!(forged["code"], "WIRE.TENANT_FORBIDDEN", "{forged}");
    assert_eq!(f.count(&format!("SELECT COUNT(*) FROM `{META}`.aip_rate_limits")).await, spent);
    f.server.shutdown().await.unwrap();
}

async fn settled(f: &Fixture, id: &str, tenant: &str) -> Value {
    for _ in 0..300 {
        let status = call(f, 3, Some(tenant), "/jobs/status", &json!({"id": id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

/// A queued run executes inside the fence of its own tenant, and what it leaves (result, file, event) belongs to that tenant only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL and node"]
async fn jobs_files_and_events_belong_to_the_tenant_they_were_made_under() {
    let _serial = SERIAL.lock().await;
    let f = start_jobs().await;
    let probe = |key: &str| json!({"operation": "tenantProbe", "input": {}, "key": key, "delayMs": 0});
    let (a, b) = (call(&f, 3, Some("1"), "/jobs/enqueue", &probe("p1")).await, call(&f, 3, Some("2"), "/jobs/enqueue", &probe("p1")).await);
    let id = |reply: &Value| reply["run"]["id"].as_str().unwrap_or_else(|| panic!("{reply}")).to_owned();
    let (a_id, b_id) = (id(&a), id(&b));
    assert_ne!(a_id, b_id, "the same key under another tenant is a separate run");
    assert_eq!(settled(&f, &a_id, "1").await["run"]["state"], "SUCCEEDED");
    assert_eq!(settled(&f, &b_id, "2").await["run"]["state"], "SUCCEEDED");
    let result_a = call(&f, 3, Some("1"), "/jobs/result", &json!({"id": a_id})).await;
    let result_b = call(&f, 3, Some("2"), "/jobs/result", &json!({"id": b_id})).await;
    assert_eq!((result_a["output"]["seen"].clone(), result_b["output"]["seen"].clone()), (json!(2), json!(2)), "{result_a} {result_b}");
    let unknown = call(&f, 3, Some("1"), "/jobs/status", &json!({"id": "00000000-0000-4000-8000-000000000000"})).await;
    for (path, tenant) in [("/jobs/status", Some("2")), ("/jobs/result", Some("2")), ("/jobs/cancel", Some("2")), ("/jobs/status", None)] {
        let reply = call(&f, 3, tenant, path, &json!({"id": a_id})).await;
        assert_eq!((reply["ok"].clone(), reply["code"].clone()), (json!(false), unknown["code"].clone()), "{path} {tenant:?}: {reply}");
    }
    let file_a = result_a["output"]["fileId"].as_str().unwrap().to_owned();
    assert_eq!(call(&f, 3, Some("1"), "/files/get", &json!({"id": file_a})).await["ok"], true);
    for tenant in [Some("2"), None] {
        let foreign = call(&f, 3, tenant, "/files/get", &json!({"id": file_a})).await;
        assert_eq!((foreign["ok"].clone(), foreign["code"].clone()), (json!(false), json!("WIRE.NOT_FOUND")), "{tenant:?}: {foreign}");
    }
    let events = |tenant: Option<&'static str>| {
        let f = &f;
        async move { call(f, 3, tenant, "/events/read", &json!({"stream": "documentReady", "after": "0", "limit": 100})).await }
    };
    for tenant in ["1", "2"] {
        let page = events(Some(tenant)).await;
        assert_eq!(page["events"].as_array().map(Vec::len), Some(1), "{tenant}: {page}");
        assert_eq!(page["events"][0]["payload"], json!({"seen": 2}));
    }
    assert_eq!(events(None).await["events"], json!([]));
    f.sql(&format!("UPDATE `{SOURCE}`.membership SET active = 0 WHERE user_id = 3 AND org_id = 1")).await;
    assert_eq!(call(&f, 3, Some("1"), "/jobs/status", &json!({"id": a_id})).await["code"], "WIRE.TENANT_FORBIDDEN");
    f.server.shutdown().await.unwrap();
}

fn messaging() -> Infrastructure {
    Infrastructure { messaging: true, client_publish: true, client_consume: true, ..Infrastructure::default() }
}

/// An attack on `/messages/*` from every side: another tenant, no tenant, a stranger, a foreign lease, a member who left.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL and node"]
async fn messages_published_in_one_tenant_are_invisible_to_every_other_tenant_and_to_no_tenant() {
    let _serial = SERIAL.lock().await;
    let f = start_jobs_with(messaging()).await;
    let enqueue = |tenant: &'static str, key: &'static str, order: i64| {
        let f = &f;
        async move { call(f, 3, Some(tenant), "/messages/enqueue", &json!({"queue": "orders", "key": key, "payload": {"order": order}})).await }
    };
    let (a, b) = (enqueue("1", "k1", 1).await, enqueue("2", "k1", 2).await);
    assert_eq!((a["ok"].clone(), b["ok"].clone()), (json!(true), json!(true)), "{a} {b}");
    assert_ne!(a["message"]["id"], b["message"]["id"], "the same key in another tenant is another message: {a} {b}");
    let claim = |tenant: Option<&'static str>| {
        let f = &f;
        async move { call(f, 3, tenant, "/messages/claim", &json!({"queue": "orders", "worker": "w1", "leaseMs": 30000})).await }
    };
    assert_eq!(claim(None).await["lease"], Value::Null, "no active tenant, no message");
    let stranger = call(&f, 1, Some("2"), "/messages/claim", &json!({"queue": "orders", "worker": "w1"})).await;
    assert_eq!(stranger["code"], "WIRE.TENANT_FORBIDDEN", "{stranger}");
    let lease_a = claim(Some("1")).await;
    assert_eq!(lease_a["lease"]["payload"], json!({"order": 1}), "{lease_a}");
    let lease_b = claim(Some("2")).await;
    assert_eq!(lease_b["lease"]["payload"], json!({"order": 2}), "{lease_b}");
    assert_eq!(claim(Some("1")).await["lease"], Value::Null);
    assert_eq!(claim(Some("2")).await["lease"], Value::Null);
    // A lease of tenant 1 settles nothing when presented from tenant 2 or from no tenant.
    for tenant in [Some("2"), None] {
        let ack = call(&f, 3, tenant, "/messages/ack", &json!({"queue": "orders", "lease": lease_a["lease"]})).await;
        assert_eq!(ack["acknowledged"], false, "{tenant:?}: {ack}");
        let nack = call(&f, 3, tenant, "/messages/nack", &json!({"queue": "orders", "lease": lease_a["lease"]})).await;
        assert_eq!(nack["released"], false, "{tenant:?}: {nack}");
    }
    assert_eq!(call(&f, 3, Some("1"), "/messages/ack", &json!({"queue": "orders", "lease": lease_a["lease"]})).await["acknowledged"], true);
    let nacked = call(&f, 3, Some("2"), "/messages/nack", &json!({"queue": "orders", "lease": lease_b["lease"], "error": "x"})).await;
    assert_eq!(nacked["released"], true, "{nacked}");
    for tenant in [Some("1"), None] {
        let dead = call(&f, 3, tenant, "/messages/dead", &json!({"queue": "orders"})).await;
        assert_eq!(dead["ok"], true, "{dead}");
        assert_eq!(dead["messages"].as_array().map(Vec::len).unwrap_or(0) + dead["dead"].as_array().map(Vec::len).unwrap_or(0), 0, "{dead}");
    }
    f.sql(&format!("UPDATE `{SOURCE}`.membership SET active = 0 WHERE user_id = 3 AND org_id = 2")).await;
    let gone = call(&f, 3, Some("2"), "/messages/claim", &json!({"queue": "orders", "worker": "w1"})).await;
    assert_eq!(gone["code"], "WIRE.TENANT_FORBIDDEN", "{gone}");
    f.server.shutdown().await.unwrap();
}

/// Surfaces a MySQL deployment does not have keep their documented refusal under tenancy: never `WIRE.TENANT_UNSUPPORTED` (that is the
/// header on a deployment without a tenant model), and never an answer from a store that sits outside the fence.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn surfaces_a_mysql_deployment_does_not_have_keep_their_adapter_refusal_under_tenancy() {
    let _serial = SERIAL.lock().await;
    let f = start().await;
    for path in
        ["/objects/sign", "/rag/search", "/rag/index", "/privacy/export", "/privacy/erase", "/verify/start", "/operation/stream", "/events/subscribe"]
    {
        let tenant = call(&f, 3, Some("1"), path, &json!({})).await;
        let plain = call(&f, 3, None, path, &json!({})).await;
        assert_ne!(tenant["code"], "WIRE.TENANT_UNSUPPORTED", "{path}: {tenant}");
        assert_eq!(tenant["ok"], false, "{path} must not answer: {tenant}");
        // The refusal is the adapter's own and does not depend on the tenant.
        assert_eq!(tenant["code"], plain["code"], "{path}: {tenant} / {plain}");
    }
    f.server.shutdown().await.unwrap();
}

fn principal(subject: &str, tenant: &str) -> spike_v6_transport::triggers::ServicePrincipal {
    spike_v6_transport::triggers::ServicePrincipal { issuer: "https://issuer.test".into(), subject: subject.into(), tenant: Some(tenant.into()) }
}

/// What a handler's job saw, from the events it left in the tenant it ran in (read as the principal itself, `user-N`, through `tN`).
async fn handler_events(f: &Fixture, actor: i64, tenant: &str) -> Vec<(String, Vec<i64>)> {
    try_handler_events(f, actor, tenant).await.unwrap_or_else(|page| panic!("{page}"))
}

async fn try_handler_events(f: &Fixture, actor: i64, tenant: &str) -> Result<Vec<(String, Vec<i64>)>, Value> {
    let page = call(f, actor, Some(tenant), "/events/read", &json!({"stream": "documentReady", "after": "0", "limit": 100})).await;
    if page["events"].as_array().is_none() {
        return Err(page);
    }
    let mut seen: Vec<(String, Vec<i64>)> = page["events"]
        .as_array()
        .unwrap_or_else(|| panic!("{page}"))
        .iter()
        .map(|e| {
            let ids = e["payload"]["ids"]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().map_or_else(|| v.as_i64().unwrap(), |s| s.parse().unwrap())).collect())
                .unwrap_or_default();
            let source = e["payload"]["source"].as_str().unwrap_or(if e["payload"]["order"].is_null() { "" } else { "message" });
            (source.to_owned(), ids)
        })
        .collect();
    seen.sort();
    Ok(seen)
}

async fn wait_for_events(f: &Fixture, actor: i64, tenant: &str, count: usize) -> Vec<(String, Vec<i64>)> {
    let mut last = None;
    for _ in 0..200 {
        // A read that is refused or fails while the deployment is still settling is retried; the last answer is reported on timeout.
        match try_handler_events(f, actor, tenant).await {
            Ok(seen) if seen.len() >= count => return seen,
            other => last = Some(format!("{other:?}")),
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    panic!("no {count} event(s) for actor {actor} in tenant {tenant}: {last:?}");
}

/// Schedules, outbox handlers and message handlers run as a service principal bound to one tenant each: inside its fence, only while
/// the principal is an active member, and an outbox row goes to the handler of the tenant whose row caused it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL and node"]
async fn triggers_run_in_their_tenant_and_fail_closed_without_the_membership() {
    use spike_v6_transport::triggers::{MessageHandler, OutboxHandler, Schedule, Triggers};
    let _serial = SERIAL.lock().await;
    let outbox = |tenant: &str| OutboxHandler { topic: "note.sealed".into(), operation: "onSealed".into(), principal: principal("user-3", tenant) };
    let messages = |tenant: &str| MessageHandler {
        queue: "orders".into(),
        operation: "consumeOrder".into(),
        principal: principal("user-3", tenant),
        owner: None,
    };
    let triggers = Triggers {
        schedules: vec![Schedule {
            name: "tick".into(),
            operation: "tick".into(),
            cron: spike_v6_transport::schedule::Cron::parse("* * * * *", "Asia/Seoul").unwrap(),
            input: json!({}),
            principal: principal("user-1", "1"),
            misfire_grace: std::time::Duration::from_secs(120),
        }],
        outbox: vec![outbox("1"), outbox("2")],
        messages: vec![messages("1"), messages("2")],
        ..Triggers::default()
    };
    let f = start_jobs_with(Infrastructure { triggers: std::sync::Arc::new(triggers), ..messaging() }).await;
    // The schedule's principal is member 1 of tenant 1: the firing saw tenant 1's notes and left its event there.
    let tick = wait_for_events(&f, 1, "1", 1).await;
    assert_eq!(tick, vec![("schedule".to_owned(), vec![11, 12])], "{tick:?}");
    // Each tenant's member seals one of its own notes: each handler gets its own tenant's row only.
    for (actor, tenant, id, key) in [(1, "1", 11, "s1"), (2, "2", 21, "s2")] {
        let sealed =
            call(&f, actor, Some(tenant), "/apply", &json!({"key": key, "request": {"apply": "Note.seal", "target": {"ids": [id.to_string()]}}}))
                .await;
        assert_eq!(sealed["ok"], true, "{sealed}");
    }
    assert_eq!(wait_for_events(&f, 3, "1", 1).await, vec![("outbox".to_owned(), vec![11, 12])]);
    assert_eq!(wait_for_events(&f, 3, "2", 1).await, vec![("outbox".to_owned(), vec![21, 22])]);
    // The service principal publishes into its own scope of each tenant; each tenant's handler consumes only its own message.
    for (tenant, key, order) in [("1", "o1", 1), ("2", "o2", 2)] {
        let sent = call(&f, 3, Some(tenant), "/messages/enqueue", &json!({"queue": "orders", "key": key, "payload": {"order": order}})).await;
        assert_eq!(sent["ok"], true, "{sent}");
    }
    assert_eq!(wait_for_events(&f, 3, "1", 2).await, vec![("message".to_owned(), vec![11, 12]), ("outbox".to_owned(), vec![11, 12])]);
    assert_eq!(wait_for_events(&f, 3, "2", 2).await, vec![("message".to_owned(), vec![21, 22]), ("outbox".to_owned(), vec![21, 22])]);
    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    assert_eq!(handler_events(&f, 3, "1").await.len(), 2, "no handler took a foreign tenant's row or message");
    assert_eq!(handler_events(&f, 3, "2").await.len(), 2);
    // A job a trigger started carries its tenant in its owner.
    let owners = f.sql(&format!("SELECT DISTINCT owner FROM `{META}`.aip_jobs")).await;
    assert!(owners.iter().all(|row| row[0].as_deref().is_some_and(|o| o.contains("|tenant="))), "{owners:?}");
    // The principal leaves tenant 2. What it has in tenant 2's scope waits, because the handler fails closed; tenant 1 is unaffected.
    f.sql(&format!("UPDATE `{SOURCE}`.membership SET active = 0 WHERE user_id = 3 AND org_id = 2")).await;
    let owner = spike_v1_fixture::digest(&json!(["https://issuer.test", "user-3", 3, 0]));
    let waiting = aip_migrate::mysql_messages::MysqlMessageStore::new(META).unwrap();
    let mut conn = f.admin.pool().get_conn().await.unwrap();
    waiting
        .enqueue(
            &mut conn,
            aip_execution::messages::NewMessage {
                owner: format!("{owner}|tenant=2|actor=3"),
                queue: "orders".into(),
                key: "o3".into(),
                payload: json!({"order": 3}),
                max_deliveries: 3,
                ttl_ms: 600_000,
                delay_ms: 0,
            },
        )
        .await
        .unwrap();
    drop(conn);
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    let undelivered = f
        .count(&format!("SELECT COUNT(*) FROM `{META}`.aip_message_queue WHERE CAST(payload AS CHAR) LIKE '%\"order\": 3%' AND deliveries = 0"))
        .await;
    assert_eq!(undelivered, 1, "a message of the tenant the handler's principal left was not delivered to a job");
    f.server.shutdown().await.unwrap();
}
