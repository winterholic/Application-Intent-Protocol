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
  expose create { allow owner = actor; fields org, owner, title, seq, closed }
  expose compose { bulk maxRows 5; transitions close }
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
    let f = Fixture::start_tenant(options(), declaration()).await;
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
