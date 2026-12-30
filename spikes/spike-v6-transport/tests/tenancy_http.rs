//! SEC-02 automatic tenant isolation over real HTTP and a real PostgreSQL. The definition's own policies say `rows read when true`:
//! the row-level-security fence installed by `Model::enable` is the only thing that separates the tenants, so every path below is an
//! attack on that fence (read, create, apply, bundle, compose, aggregate, extension-free replay, revocation, startup).
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    admission::{PolicyScope, PolicyUnit, RatePolicy},
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ServerOptions},
    tenancy::{TenancyConfig, TenancyRuntime},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const SOURCE: &str = include_str!("fixtures/tenancy.aip");

struct SchemaCleanup(Vec<String>, String);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let (schemas, role) = (self.0.clone(), self.1.clone());
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    for schema in schemas {
                        let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                    }
                    let _ = db.batch_execute(&format!("DROP ROLE IF EXISTS {role}")).await;
                }
            });
        });
        let _ = cleanup.join();
    }
}

/// A token is the subject of a bound principal; the actor comes from the principal table.
struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(&format!("SELECT actor_id,min_iat FROM {}.aip_principals WHERE issuer='test' AND subject=$1", self.schema), &[&token])
                .await
                .map_err(|_| AuthError::Unavailable)?
                .ok_or(AuthError::BadSignature)?;
            let grant =
                DurablePrincipal { issuer: "test".into(), subject: token.into(), actor_id: row.get(0), issued_at: self.iat, min_iat: row.get(1) };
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
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

async fn post_as(addr: std::net::SocketAddr, token: &str, path: &str, fp: &str, body: Value, tenant: Option<&str>) -> Value {
    let extra = tenant.map(|t| format!("x-aip-tenant: {t}\r\n")).unwrap_or_default();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\n{extra}content-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(out).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    schema: String,
    infra: String,
    role: String,
    owner: spike_v2_read::OwnedConnection,
    fp: String,
    addr: std::net::SocketAddr,
    server: spike_v6_transport::server::Server,
    second: Option<spike_v6_transport::server::Server>,
    _cleanup: SchemaCleanup,
    _serial: tokio::sync::MutexGuard<'static, ()>,
}

fn declaration() -> TenancyConfig {
    serde_json::from_value(json!({
        "root": "Org",
        "membership": {"resource": "Membership", "actor": "user", "tenant": "org", "active": "active"},
        "scoped": {"Note": "org", "Tag": "org"},
        "global": []
    }))
    .unwrap()
}

#[derive(Clone, Copy, PartialEq)]
enum Role {
    /// An unprivileged runtime role: the fence applies.
    Runtime,
    /// The test connection's own superuser role: row-level security does not apply, so the server must refuse to start.
    Superuser,
}

struct Setup {
    role: Role,
    install: bool,
    /// Loosen the installed policy by hand before the server starts.
    tamper: bool,
    /// A deployment with no tenant model at all.
    plain: bool,
}

async fn start(setup: Setup) -> std::io::Result<Fixture> {
    start_rate(setup, None, Vec::new(), false).await
}

#[allow(clippy::too_many_arguments)]
async fn listen(
    facts: Value,
    schema: &str,
    server_url: String,
    iat: i64,
    model: Option<spike_v6_transport::tenancy::Model>,
    rate_limit: Option<aip_execution::rate_limit::Policy>,
    rate_policies: Vec<RatePolicy>,
) -> std::io::Result<spike_v6_transport::server::Server> {
    let auth = Arc::new(Auth { schema: schema.to_owned(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let infrastructure = Infrastructure {
        tenancy: model.map(|model| Arc::new(TenancyRuntime { model, schema: schema.to_owned() })),
        rate_limit,
        rate_policies,
        worker_launch: spike_v4_worker::WorkerLaunchConfig {
            environment: [("AIP_SECGAP_DECLARED".to_owned(), "declared-by-the-operator".to_owned())].into(),
            ..Default::default()
        },
        ..Infrastructure::default()
    };
    listen_with_infrastructure(
        facts,
        IdWire::SafeNumber,
        "127.0.0.1:0".parse().unwrap(),
        server_url,
        Some(spike_v6_transport::server::ReadExtensions {
            lang: spike_v6_transport::server::WorkerLang::Node,
            dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/tenancy").into(),
        }),
        ServerOptions::default(),
        true,
        auth,
        Some(DeploymentFence::new(schema.to_owned(), digest).unwrap()),
        None,
        false,
        infrastructure,
    )
    .await
}

async fn start_rate(
    setup: Setup,
    rate_limit: Option<aip_execution::rate_limit::Policy>,
    rate_policies: Vec<RatePolicy>,
    second_instance: bool,
) -> std::io::Result<Fixture> {
    let guard = SERIAL.lock().await;
    let schema = format!("aip_tenancy_{}", std::process::id());
    let role = format!("aip_tenancy_rt_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()], role.clone());
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let mut owner = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    owner
        .batch_execute(&format!(
            "CREATE SCHEMA IF NOT EXISTS {infra}; {audit}; \
             INSERT INTO {schema}.\"user\"(id) VALUES (1),(2),(3),(4),(5); \
             INSERT INTO {schema}.org(id,name) VALUES (1,'alpha'),(2,'beta'); \
             INSERT INTO {schema}.membership(id,user_id,org_id,active) VALUES (1,1,1,true),(2,2,2,true),(3,3,1,true),(4,3,2,true),(5,4,1,false),(6,4,2,true); \
             INSERT INTO {schema}.note(id,org_id,owner_id,title,seq,closed) VALUES \
               (11,1,1,'shared',5,false),(12,1,1,'a-only',7,false),(21,2,2,'shared',100,false),(22,2,2,'b-secret',200,false); \
             INSERT INTO {schema}.tag(id,org_id,note_id,label) VALUES (31,1,11,'a-tag'),(41,2,21,'b-tag'); \
             INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES ('test','u1',1),('test','u2',2),('test','u3',3),('test','u4',4),('test','u5',5)",
            audit = spike_v3_write::audit_ddl(&infra)
        ))
        .await
        .unwrap();
    let model = declaration().validate(&facts).unwrap();
    if setup.install {
        model.enable(&mut owner, &schema, &infra).await.unwrap();
    }
    if setup.tamper {
        owner
            .batch_execute(&format!(
                "DROP POLICY aip_tenant_fence ON {schema}.note; CREATE POLICY aip_tenant_fence ON {schema}.note AS RESTRICTIVE FOR ALL USING (true)"
            ))
            .await
            .unwrap();
    }
    if rate_limit.is_some() || !rate_policies.is_empty() {
        // The runtime role may not create tables: the operator provisions the limiter's counters.
        owner.batch_execute(&aip_execution::rate_limit::RateLimiter::ddl(&infra).unwrap()).await.unwrap();
    }
    owner.batch_execute(&format!("DROP ROLE IF EXISTS {role}")).await.ok();
    owner
        .batch_execute(&format!(
            "CREATE ROLE {role} LOGIN; GRANT USAGE ON SCHEMA {schema} TO {role}; GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {schema} TO {role}; \
             GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA {schema} TO {role}; GRANT USAGE ON SCHEMA {infra} TO {role}; \
             GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA {infra} TO {role}"
        ))
        .await
        .unwrap();
    let server_url = match setup.role {
        Role::Runtime => aip_test_support::test_database_url!().replace("user=runner", &format!("user={role}")),
        Role::Superuser => aip_test_support::test_database_url!().to_string(),
    };
    let iat = owner.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let tenancy_model = (!setup.plain).then(|| model.clone());
    let second = if second_instance {
        Some(listen(facts.clone(), &schema, server_url.clone(), iat, tenancy_model.clone(), rate_limit, rate_policies.clone()).await?)
    } else {
        None
    };
    let server = listen(facts, &schema, server_url, iat, tenancy_model, rate_limit, rate_policies).await?;
    let addr = server.address;
    Ok(Fixture { schema, infra, role, owner, fp, addr, server, second, _cleanup: cleanup, _serial: guard })
}

fn read_notes() -> Value {
    json!({"query": {"read": "Note", "select": ["id", "org", "title", "seq"], "sort": [{"field": "id"}]}})
}

fn ids(reply: &Value) -> Vec<i64> {
    reply["rows"].as_array().unwrap_or_else(|| panic!("{reply}")).iter().map(|r| r["id"].as_i64().unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reads_see_only_the_active_tenant_even_for_a_member_of_both() {
    let f = start(Setup { role: Role::Runtime, install: true, tamper: false, plain: false }).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    let read = |token: &'static str, tenant: Option<&'static str>| {
        let fp = fp.clone();
        async move { post_as(addr, token, "/read", &fp, read_notes(), tenant).await }
    };
    // Same definition policy (`true`), different active tenant: the fence is the only difference.
    assert_eq!(ids(&read("u1", Some("1")).await), vec![11, 12]);
    assert_eq!(ids(&read("u2", Some("2")).await), vec![21, 22]);
    // A member of both tenants sees exactly one of them per request, never the union.
    assert_eq!(ids(&read("u3", Some("1")).await), vec![11, 12]);
    assert_eq!(ids(&read("u3", Some("2")).await), vec![21, 22]);
    // No active tenant: no scoped row at all (fail closed), not a fallback to a first tenant.
    assert_eq!(ids(&read("u3", None).await), Vec::<i64>::new());
    // A filter that would match the other tenant's natural key matches only the active tenant's row.
    let by_title = post_as(
        addr,
        "u3",
        "/read",
        &fp,
        json!({"query": {"read": "Note", "select": ["id", "org"], "filter": [{"field": "title", "op": "eq", "value": "shared"}], "sort": [{"field": "id"}]}}),
        Some("2"),
    )
    .await;
    assert_eq!(ids(&by_title), vec![21], "{by_title}");
    // A scoped reference to another tenant's row resolves to nothing, not to the foreign id.
    let tags =
        post_as(addr, "u3", "/read", &fp, json!({"query": {"read": "Tag", "select": ["id", "note"], "sort": [{"field": "id"}]}}), Some("1")).await;
    assert_eq!(ids(&tags), vec![31], "{tags}");

    // Unknown tenant, a tenant the caller never joined, a revoked membership and an anonymous caller are one and the same refusal.
    let refusals = [
        read("u1", Some("2")).await,
        read("u1", Some("99")).await,
        read("u4", Some("1")).await,
        read("u5", Some("1")).await,
        post_as(addr, "nobody", "/read", &fp, read_notes(), Some("1")).await,
    ];
    for refusal in &refusals[..4] {
        assert_eq!((refusal["ok"].clone(), refusal["code"].clone()), (json!(false), json!("WIRE.TENANT_FORBIDDEN")), "{refusal}");
        let strip = |v: &Value| {
            let mut v = v.clone();
            v.as_object_mut().unwrap().remove("requestId");
            v
        };
        assert_eq!(strip(refusal), strip(&refusals[0]), "refusals differ");
    }
    assert_eq!(refusals[4]["ok"], false);
    // A malformed intent is rejected as a request error, never reaching a query.
    for bad in ["0", "01", "-1", "1;DROP", "x", "99999999999999999999"] {
        let reply = read("u1", Some(bad)).await;
        assert_eq!(reply["code"], "WIRE.BAD_REQUEST", "{bad}: {reply}");
    }
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn aggregates_count_only_the_active_tenant_and_do_not_move_when_the_other_tenant_changes() {
    let f = start(Setup { role: Role::Runtime, install: true, tamper: false, plain: false }).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    let agg = |name: &'static str, tenant: &'static str| {
        let fp = fp.clone();
        async move { post_as(addr, "u3", "/read", &fp, json!({"query": {"aggregate": format!("Note.{name}")}}), Some(tenant)).await }
    };
    let (total_a, count_a) = (agg("total", "1").await, agg("howMany", "1").await);
    assert_eq!((total_a["rows"][0].clone(), count_a["rows"][0].clone()), (json!(12), json!(2)), "{total_a} {count_a}");
    let (total_b, count_b) = (agg("total", "2").await, agg("howMany", "2").await);
    assert_eq!((total_b["rows"][0].clone(), count_b["rows"][0].clone()), (json!(300), json!(2)), "{total_b} {count_b}");
    // The public count is the legacy "count every row" contract, so without the fence tenant B's inserts would move tenant A's number.
    f.owner
        .batch_execute(&format!("INSERT INTO {}.note(id,org_id,owner_id,title,seq,closed) VALUES (23,2,2,'more',1,false)", f.schema))
        .await
        .unwrap();
    assert_eq!(agg("howMany", "1").await["rows"][0], json!(2));
    assert_eq!(agg("howMany", "2").await["rows"][0], json!(3));
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writes_cannot_place_move_or_reference_rows_across_tenants() {
    let f = start(Setup { role: Role::Runtime, install: true, tamper: false, plain: false }).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    let count = |sql: String| {
        let owner = &f.owner;
        async move { owner.query_one(&sql, &[]).await.unwrap().get::<_, i64>(0) }
    };
    let create = |key: &'static str, org: i64, title: &'static str, tenant: &'static str| {
        let fp = fp.clone();
        async move {
            post_as(
                addr,
                "u3",
                "/apply",
                &fp,
                json!({"key": key, "request": {"atomic": [{"create": "Note", "values": {"org": org, "owner": 3, "title": title, "seq": 1, "closed": false}}]}}),
                Some(tenant),
            )
            .await
        }
    };
    // Active A may create in A, and may reuse a title another tenant already has (uniqueness is per tenant).
    let own = create("c1", 1, "shared", "1").await;
    assert_eq!(own["ok"], false, "title `shared` already exists in A: {own}");
    let fresh = create("c2", 1, "fresh", "1").await;
    assert_eq!(fresh["ok"], true, "{fresh}");
    let other_title = create("c3", 2, "a-only", "2").await;
    assert_eq!(other_title["ok"], true, "tenant B may have the title tenant A has: {other_title}");
    // Active A cannot place a row into B, even though the caller is a member of B.
    let foreign = create("c4", 2, "planted", "1").await;
    assert_eq!((foreign["ok"].clone(), foreign["code"].clone()), (json!(false), json!("WIRE.TENANT_FORBIDDEN")), "{foreign}");
    assert_eq!(count(format!("SELECT count(*) FROM {}.note WHERE title='planted'", f.schema)).await, 0);
    // No active tenant: nothing can be created in any tenant.
    let none = post_as(
        addr,
        "u3",
        "/apply",
        &fp,
        json!({"key": "c5", "request": {"atomic": [{"create": "Note", "values": {"org": 1, "owner": 3, "title": "nowhere", "seq": 1, "closed": false}}]}}),
        None,
    )
    .await;
    assert_eq!(none["code"], "WIRE.TENANT_FORBIDDEN", "{none}");
    // A scoped row may not reference a row of another tenant (the foreign key alone would accept it).
    let cross_ref = post_as(
        addr,
        "u3",
        "/apply",
        &fp,
        json!({"key": "c6", "request": {"atomic": [{"create": "Tag", "values": {"org": 1, "note": 21, "label": "cross"}}]}}),
        Some("1"),
    )
    .await;
    // The reference check of the write path already sees no such row (the foreign row is invisible), the same answer as an absent id.
    assert_eq!(cross_ref["code"], "WIRE.MISSING_TARGET", "{cross_ref}");
    assert_eq!(count(format!("SELECT count(*) FROM {}.tag WHERE label='cross'", f.schema)).await, 0);
    let same_ref = post_as(
        addr,
        "u3",
        "/apply",
        &fp,
        json!({"key": "c7", "request": {"atomic": [{"create": "Tag", "values": {"org": 1, "note": 11, "label": "ok"}}]}}),
        Some("1"),
    )
    .await;
    assert_eq!(same_ref["ok"], true, "{same_ref}");

    // apply: the other tenant's row is missing for the caller, and an absent id answers the same, so ids cannot be probed.
    let close = |key: &'static str, id: i64, tenant: &'static str| {
        let fp = fp.clone();
        async move {
            post_as(addr, "u3", "/apply", &fp, json!({"key": key, "request": {"apply": "Note.close", "target": {"ids": [id]}}}), Some(tenant)).await
        }
    };
    let foreign_target = close("a1", 22, "1").await;
    let absent_target = close("a2", 9999, "1").await;
    assert_eq!(foreign_target["ok"], false, "{foreign_target}");
    assert_eq!((foreign_target["ok"].clone(), foreign_target["code"].clone()), (absent_target["ok"].clone(), absent_target["code"].clone()));
    assert_eq!(foreign_target["msg"], absent_target["msg"]);
    assert_eq!(count(format!("SELECT count(*) FROM {}.note WHERE id=22 AND closed", f.schema)).await, 0);
    assert_eq!(close("a3", 12, "1").await["ok"], true);
    // The same idempotency key under another active tenant is a different request: no receipt crosses tenants.
    let replay_other_tenant = close("a3", 22, "2").await;
    assert_eq!(replay_other_tenant["ok"], true, "{replay_other_tenant}");
    assert_eq!(replay_other_tenant.get("replayed"), None, "{replay_other_tenant}");
    assert_eq!(count(format!("SELECT count(*) FROM {}.note WHERE id IN (12,22) AND closed", f.schema)).await, 2);

    // bundle: a foreign step rolls the whole bundle back, including the valid step before it.
    let bundle = post_as(
        addr,
        "u3",
        "/apply",
        &fp,
        json!({"key": "b1", "request": {"atomic": [
            {"create": "Note", "values": {"org": 1, "owner": 3, "title": "bundle-ok", "seq": 1, "closed": false}},
            {"create": "Note", "values": {"org": 2, "owner": 3, "title": "bundle-foreign", "seq": 1, "closed": false}}
        ]}}),
        Some("1"),
    )
    .await;
    assert_eq!((bundle["ok"].clone(), bundle["code"].clone()), (json!(false), json!("WIRE.TENANT_FORBIDDEN")), "{bundle}");
    assert_eq!(count(format!("SELECT count(*) FROM {}.note WHERE title LIKE 'bundle-%'", f.schema)).await, 0);
    let foreign_apply_in_bundle = post_as(
        addr,
        "u3",
        "/apply",
        &fp,
        json!({"key": "b2", "request": {"atomic": [
            {"apply": "Note.close", "target": {"ids": [11]}},
            {"apply": "Note.close", "target": {"ids": [21]}}
        ]}}),
        Some("1"),
    )
    .await;
    assert_eq!(foreign_apply_in_bundle["ok"], false, "{foreign_apply_in_bundle}");
    assert_eq!(count(format!("SELECT count(*) FROM {}.note WHERE id IN (11,21) AND closed", f.schema)).await, 0);

    // compose: a target of the other tenant is missing for the caller, nothing of the valid target stays.
    let compose = post_as(
        addr,
        "u3",
        "/apply",
        &fp,
        json!({"key": "m1", "request": {"atomic": [{"compose": "Note", "targets": {"ids": [11, 21]}, "steps": [{"transition": "close"}]}]}}),
        Some("1"),
    )
    .await;
    assert_eq!(compose["ok"], false, "{compose}");
    assert_eq!(count(format!("SELECT count(*) FROM {}.note WHERE id IN (11,21) AND closed", f.schema)).await, 0);
    let compose_ok = post_as(
        addr,
        "u3",
        "/apply",
        &fp,
        json!({"key": "m2", "request": {"atomic": [{"compose": "Note", "targets": {"ids": [11]}, "steps": [{"transition": "close"}]}]}}),
        Some("1"),
    )
    .await;
    assert_eq!(compose_ok["ok"], true, "{compose_ok}");

    // The owner column cannot move a row to another tenant by any statement (trigger), whoever runs it.
    let rt_url = aip_test_support::test_database_url!().replace("user=runner", &format!("user={}", f.role));
    let rt = spike_v2_read::connect_owned_with_url(&rt_url).await.unwrap();
    rt.batch_execute("SELECT set_config('aip.tenant','1',false), set_config('aip.actor','3',false)").await.unwrap();
    let moved = rt.batch_execute(&format!("UPDATE {}.note SET org_id = 2 WHERE id = 11", f.schema)).await.unwrap_err();
    assert_eq!(moved.code().map(|c| c.code()), Some("42501"), "{moved}");
    // Even a statement that skips the planners cannot reference the other tenant's row, because the fence itself checks the reference.
    let direct = rt.batch_execute(&format!("INSERT INTO {}.tag(id,org_id,note_id,label) VALUES (99,1,21,'direct')", f.schema)).await.unwrap_err();
    assert_eq!(direct.code().map(|c| c.code()), Some("42501"), "{direct}");
    let planted = rt
        .batch_execute(&format!("INSERT INTO {}.note(id,org_id,owner_id,title,seq,closed) VALUES (98,2,3,'direct',1,false)", f.schema))
        .await
        .unwrap_err();
    assert_eq!(planted.code().map(|c| c.code()), Some("42501"), "{planted}");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn revocation_is_seen_by_the_very_next_statement_of_an_open_transaction() {
    let f = start(Setup { role: Role::Runtime, install: true, tamper: false, plain: false }).await.unwrap();
    let rt_url = aip_test_support::test_database_url!().replace("user=runner", &format!("user={}", f.role));
    let mut rt = spike_v2_read::connect_owned_with_url(&rt_url).await.unwrap();
    rt.batch_execute("SELECT set_config('aip.tenant','1',false), set_config('aip.actor','3',false)").await.unwrap();
    let tx = rt.transaction().await.unwrap();
    let visible = |sql: String| {
        let tx = &tx;
        async move { tx.query_one(&sql, &[]).await.unwrap().get::<_, i64>(0) }
    };
    let sql = format!("SELECT count(*) FROM {}.note", f.schema);
    assert_eq!(visible(sql.clone()).await, 2);
    // Another session revokes the membership and commits while the transaction is still open.
    f.owner.batch_execute(&format!("UPDATE {}.membership SET active=false WHERE user_id=3 AND org_id=1", f.schema)).await.unwrap();
    assert_eq!(visible(sql).await, 0, "the revocation must be seen by the next statement, not at the next request");
    assert_eq!(
        tx.execute(&format!("UPDATE {}.note SET title='x' WHERE id = 11", f.schema), &[]).await.unwrap(),
        0,
        "a write after the revocation touches nothing"
    );
    drop(tx);
    // And at the wire: the same actor is refused as soon as the membership is gone.
    let reply = post_as(f.addr, "u3", "/read", &f.fp, read_notes(), Some("1")).await;
    assert_eq!(reply["code"], "WIRE.TENANT_FORBIDDEN", "{reply}");
    assert_eq!(ids(&post_as(f.addr, "u3", "/read", &f.fp, read_notes(), Some("2")).await), vec![21, 22]);
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_extension_reads_and_writes_only_inside_the_active_tenant() {
    let f = start(Setup { role: Role::Runtime, install: true, tamper: false, plain: false }).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    let run = |key: &'static str, id: i64, tenant: Option<&'static str>| {
        let fp = fp.clone();
        async move {
            post_as(addr, "u3", "/apply", &fp, json!({"key": key, "request": {"extension": "Note.closeNow", "input": {"id": id}}}), tenant).await
        }
    };
    let own = run("e1", 11, Some("1")).await;
    assert_eq!(own["ok"], true, "{own}");
    assert_eq!(own["output"]["seen"], 2, "the worker's ctx.data.read saw only tenant A: {own}");
    // The worker is not a way around the fence: the other tenant's row is as missing for ctx.data.apply as for the caller.
    let foreign = run("e2", 22, Some("1")).await;
    assert_eq!(foreign["ok"], false, "{foreign}");
    let closed: i64 = f.owner.query_one(&format!("SELECT count(*) FROM {}.note WHERE id = 22 AND closed", f.schema), &[]).await.unwrap().get(0);
    assert_eq!(closed, 0);
    // Without an active tenant the worker sees nothing and can change nothing.
    let none = run("e3", 12, None).await;
    assert_eq!(none["ok"], false, "{none}");
    // The same key under the other tenant is a new request, not a replay of tenant A's receipt.
    let other = run("e1", 22, Some("2")).await;
    assert_eq!(other["ok"], true, "{other}");
    assert_eq!(other.get("replayed"), None, "{other}");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_route_names_its_tenant_the_same_way_and_none_answers_unsupported() {
    let f = start(Setup { role: Role::Runtime, install: true, tamper: false, plain: false }).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    // SEC-02 (surfaces): objects, RAG, realtime, operation streams and privacy are inside the fence now. A caller that names a tenant it
    // does not belong to is refused with the one code every other route uses, wherever the route would have led.
    for path in ["/events/subscribe", "/rag/search", "/operation/stream", "/objects/sign", "/privacy/export/request", "/messages/claim"] {
        let stranger = post_as(addr, "u1", path, &fp, json!({}), Some("2")).await;
        assert_ne!(stranger["code"], "WIRE.TENANT_UNSUPPORTED", "{path}: {stranger}");
        // A route may refuse the empty request or a missing capability first; what it never does is run for the stranger.
        let code = stranger["code"].as_str().unwrap_or("");
        assert!(["WIRE.TENANT_FORBIDDEN", "WIRE.BAD_REQUEST", "WIRE.NOT_FOUND", "WIRE.NOT_EXPOSED"].contains(&code), "{path}: {stranger}");
    }
    f.server.shutdown().await.unwrap();
}

async fn settled(addr: std::net::SocketAddr, fp: &str, id: &str, tenant: &str) -> Value {
    for _ in 0..200 {
        let status = post_as(addr, "u3", "/jobs/status", fp, json!({"id": id}), Some(tenant)).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn jobs_files_and_events_belong_to_the_tenant_they_were_made_under() {
    let f = start(Setup { role: Role::Runtime, install: true, tamper: false, plain: false }).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    let enqueue = |key: &'static str, tenant: Option<&'static str>| {
        let fp = fp.clone();
        async move { post_as(addr, "u3", "/jobs/enqueue", &fp, json!({"operation": "tenantProbe", "input": {}, "key": key, "delayMs": 0}), tenant).await }
    };
    // One principal, a member of both tenants. The same key under each tenant is a separate run.
    let (a, b) = (enqueue("p1", Some("1")).await, enqueue("p1", Some("2")).await);
    let (a_id, b_id) =
        (a["run"]["id"].as_str().unwrap_or_else(|| panic!("{a}")).to_owned(), b["run"]["id"].as_str().unwrap_or_else(|| panic!("{b}")).to_owned());
    assert_ne!(a_id, b_id, "a run of tenant 1 must not be the replay of tenant 2's");
    assert_eq!(settled(addr, &fp, &a_id, "1").await["run"]["state"], "SUCCEEDED");
    assert_eq!(settled(addr, &fp, &b_id, "2").await["run"]["state"], "SUCCEEDED");
    // The run read through the fence of its own tenant: two notes each, never the union and never none.
    let result_a = post_as(addr, "u3", "/jobs/result", &fp, json!({"id": a_id}), Some("1")).await;
    let result_b = post_as(addr, "u3", "/jobs/result", &fp, json!({"id": b_id}), Some("2")).await;
    assert_eq!((result_a["output"]["seen"].clone(), result_b["output"]["seen"].clone()), (json!(2), json!(2)), "{result_a} {result_b}");
    // Another tenant, and no tenant at all, cannot see, read or cancel the run, and the answer is the same as for an unknown id.
    let unknown = post_as(addr, "u3", "/jobs/status", &fp, json!({"id": "00000000-0000-4000-8000-000000000000"}), Some("1")).await;
    for (path, tenant) in [("/jobs/status", Some("2")), ("/jobs/result", Some("2")), ("/jobs/cancel", Some("2")), ("/jobs/status", None)] {
        let reply = post_as(addr, "u3", path, &fp, json!({"id": a_id}), tenant).await;
        assert_eq!(reply["code"], unknown["code"], "{path} {tenant:?}: {reply}");
        assert_eq!(reply["ok"], false, "{reply}");
    }
    // Managed files and event streams are per tenant as well.
    let file_a = result_a["output"]["fileId"].as_str().unwrap().to_owned();
    assert_eq!(post_as(addr, "u3", "/files/get", &fp, json!({"id": file_a}), Some("1")).await["ok"], true);
    for tenant in [Some("2"), None] {
        let foreign = post_as(addr, "u3", "/files/get", &fp, json!({"id": file_a}), tenant).await;
        assert_eq!((foreign["ok"].clone(), foreign["code"].clone()), (json!(false), json!("WIRE.NOT_FOUND")), "{tenant:?}: {foreign}");
    }
    let events = |tenant: Option<&'static str>| {
        let fp = fp.clone();
        async move { post_as(addr, "u3", "/events/read", &fp, json!({"stream": "documentReady", "after": "0", "limit": 100}), tenant).await }
    };
    for tenant in ["1", "2"] {
        let page = events(Some(tenant)).await;
        assert_eq!(page["events"].as_array().map(Vec::len), Some(1), "{tenant}: {page}");
        assert_eq!(page["events"][0]["payload"], json!({"seen": 2}));
    }
    assert_eq!(events(None).await["events"], json!([]), "no active tenant, no events");
    // Revoking the membership stops what the run can see: a run of tenant 1 for a member that left finds nothing.
    f.owner.batch_execute(&format!("UPDATE {}.membership SET active=false WHERE user_id=3 AND org_id=1", f.schema)).await.unwrap();
    let gone = post_as(addr, "u3", "/jobs/status", &fp, json!({"id": a_id}), Some("1")).await;
    assert_eq!(gone["code"], "WIRE.TENANT_FORBIDDEN", "{gone}");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_that_cannot_enforce_the_fence_refuses_to_start() {
    // The role bypasses row-level security: starting would silently serve every tenant to every caller.
    let error = match start(Setup { role: Role::Superuser, install: true, tamper: false, plain: false }).await {
        Ok(f) => {
            f.server.shutdown().await.unwrap();
            panic!("a superuser role must be refused");
        }
        Err(e) => e,
    };
    assert!(error.to_string().contains("BYPASSRLS") || error.to_string().contains("superuser"), "{error}");
    // The fence was never installed.
    let error = match start(Setup { role: Role::Runtime, install: false, tamper: false, plain: false }).await {
        Ok(f) => {
            f.server.shutdown().await.unwrap();
            panic!("a missing fence must be refused");
        }
        Err(e) => e,
    };
    assert!(error.to_string().contains("tenancy"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_policy_changed_after_installation_is_detected_at_start() {
    let error = match start(Setup { role: Role::Runtime, install: true, tamper: true, plain: false }).await {
        Ok(f) => {
            f.server.shutdown().await.unwrap();
            panic!("a loosened fence must be refused");
        }
        Err(e) => e,
    };
    assert!(error.to_string().contains("tenancy"), "{error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_header_sent_to_a_server_without_tenancy_is_refused_not_ignored() {
    let f = start(Setup { role: Role::Superuser, install: false, tamper: false, plain: true }).await.unwrap();
    let reply = post_as(f.addr, "u1", "/read", &f.fp, read_notes(), Some("1")).await;
    assert_eq!(reply["code"], "WIRE.TENANT_UNSUPPORTED", "{reply}");
    // Without the header the same server answers as a legacy deployment does.
    assert_eq!(ids(&post_as(f.addr, "u1", "/read", &f.fp, read_notes(), None).await), vec![11, 12, 21, 22]);
    f.server.shutdown().await.unwrap();
}

// ---- SEC-12: tenant, action, global and cost policies on top of the per-principal route limit ----

fn policy(name: &str, scope: PolicyScope, routes: &[&str], actions: &[&str], unit: PolicyUnit, limit: u32) -> RatePolicy {
    RatePolicy {
        name: name.into(),
        scope,
        routes: routes.iter().map(|r| r.to_string()).collect(),
        actions: actions.iter().map(|a| a.to_string()).collect(),
        unit,
        limit,
        window_ms: 60_000,
    }
}

fn is_limited(reply: &Value) -> bool {
    reply["code"] == "WIRE.RATE_LIMITED"
}

async fn rate_rows(f: &Fixture) -> i64 {
    f.owner.query_one(&format!("SELECT count(*) FROM {}.aip_rate_limits", f.infra), &[]).await.unwrap().get(0)
}

fn runtime_setup() -> Setup {
    Setup { role: Role::Runtime, install: true, tamper: false, plain: false }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tenant_policy_is_shared_by_its_members_and_instances_but_not_by_other_tenants() {
    let policies = vec![policy("tenant-reads", PolicyScope::Tenant, &["read"], &[], PolicyUnit::Request, 4)];
    let f = start_rate(runtime_setup(), None, policies, true).await.unwrap();
    let (first, second, fp) = (f.addr, f.second.as_ref().unwrap().address, f.fp.clone());
    // Two members and two server instances spend one window of tenant 1: 2 + 2 requests, then every further one is refused.
    for (addr, token) in [(first, "u1"), (second, "u3"), (first, "u3"), (second, "u1")] {
        let reply = post_as(addr, token, "/read", &fp, read_notes(), Some("1")).await;
        assert_eq!(ids(&reply), vec![11, 12], "{reply}");
    }
    for (addr, token) in [(first, "u1"), (second, "u3")] {
        let refused = post_as(addr, token, "/read", &fp, read_notes(), Some("1")).await;
        assert!(is_limited(&refused), "{refused}");
    }
    // Another tenant has its own window, also for a caller who is a member of the exhausted one.
    assert_eq!(ids(&post_as(first, "u3", "/read", &fp, read_notes(), Some("2")).await), vec![21, 22]);
    assert_eq!(ids(&post_as(second, "u2", "/read", &fp, read_notes(), Some("2")).await), vec![21, 22]);
    // A request that is refused by the tenant fence never reaches admission, so it cannot spend the tenant's window.
    let spent = rate_rows(&f).await;
    let forged = post_as(first, "u2", "/read", &fp, read_notes(), Some("1")).await;
    assert_eq!(forged["code"], "WIRE.TENANT_FORBIDDEN", "{forged}");
    assert_eq!(rate_rows(&f).await, spent);
    // The window ends by itself: moving its end into the past admits the tenant again.
    f.owner.batch_execute(&format!("UPDATE {}.aip_rate_limits SET reset_at = clock_timestamp() - interval '1 second'", f.infra)).await.unwrap();
    assert_eq!(ids(&post_as(second, "u1", "/read", &fp, read_notes(), Some("1")).await), vec![11, 12]);
    f.second.unwrap().shutdown().await.unwrap();
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_action_policy_counts_only_its_actions_and_weighs_a_bundle_by_its_steps() {
    let policies = vec![policy("closes", PolicyScope::Principal, &["write"], &["Note.close"], PolicyUnit::Request, 3)];
    let f = start_rate(runtime_setup(), None, policies, false).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    let close = |key: &'static str, id: i64| {
        let fp = fp.clone();
        async move {
            post_as(addr, "u1", "/apply", &fp, json!({"key": key, "request": {"apply": "Note.close", "target": {"ids": [id]}}}), Some("1")).await
        }
    };
    let create = |key: &'static str, title: &'static str| {
        let fp = fp.clone();
        async move {
            post_as(
                addr,
                "u1",
                "/apply",
                &fp,
                json!({"key": key, "request": {"atomic": [{"create": "Note", "values": {"org": 1, "owner": 1, "title": title, "seq": 1, "closed": false}}]}}),
                Some("1"),
            )
            .await
        }
    };
    // Other actions of the same route are not counted: five creates never touch the close budget.
    for (key, title) in [("n1", "t1"), ("n2", "t2"), ("n3", "t3"), ("n4", "t4"), ("n5", "t5")] {
        assert_eq!(create(key, title).await["ok"], true);
    }
    let first = close("k1", 11).await;
    assert_eq!(first["ok"], true, "{first}");
    // A bundle of three closes needs weight 3 but only 2 remain: refused as a whole, nothing applied, nothing spent.
    let bundle = post_as(
        addr,
        "u1",
        "/apply",
        &fp,
        json!({"key": "kb", "request": {"atomic": [
            {"apply": "Note.close", "target": {"ids": [12]}},
            {"apply": "Note.close", "target": {"ids": [12]}},
            {"apply": "Note.close", "target": {"ids": [12]}}]}}),
        Some("1"),
    )
    .await;
    assert!(is_limited(&bundle), "{bundle}");
    let closed: i64 = f.owner.query_one(&format!("SELECT count(*) FROM {}.note WHERE closed AND org_id=1", f.schema), &[]).await.unwrap().get(0);
    assert_eq!(closed, 1, "only the first single close ran");
    assert_eq!(close("k2", 12).await["ok"], true);
    // A refused attempt still spends: the third close reaches the handler (and fails there, 12 is closed already), the fourth is limited.
    assert_eq!(close("k3", 12).await["code"], "WIRE.INVALID_STATE");
    let after = close("k4", 12).await;
    assert!(is_limited(&after), "the budget of 3 is spent: {after}");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cost_policy_is_a_budget_in_planned_cost_units() {
    sqlgen::try_set_schema(&format!("aip_tenancy_{}", std::process::id())).unwrap();
    let facts = load_str(SOURCE, Form::A).unwrap().execution;
    let cost = spike_v2_read::plan::plan_read_with_wire(
        &facts,
        &read_notes()["query"],
        &spike_v2_read::plan::Caller { actor_id: Some(1), now: "1970-01-01 00:00:00+00".into() },
        IdWire::SafeNumber,
    )
    .unwrap()
    .cost;
    assert!(cost >= 1);
    // Room for exactly two of this read, however many cheaper ones would have fitted.
    let policies = vec![policy("budget", PolicyScope::Principal, &["read"], &[], PolicyUnit::Cost, (cost * 2) as u32)];
    let f = start_rate(runtime_setup(), None, policies, false).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    for _ in 0..2 {
        assert_eq!(ids(&post_as(addr, "u1", "/read", &fp, read_notes(), Some("1")).await), vec![11, 12]);
    }
    let over = post_as(addr, "u1", "/read", &fp, read_notes(), Some("1")).await;
    assert!(is_limited(&over), "{over}");
    // Another principal has its own budget.
    assert_eq!(ids(&post_as(addr, "u3", "/read", &fp, read_notes(), Some("1")).await), vec![11, 12]);
    // A malformed read has no cost to charge and gets its own error, not a rate limit.
    let malformed = post_as(addr, "u3", "/read", &fp, json!({"query": {"read": "Note", "select": ["nope"]}}), Some("1")).await;
    assert!(!is_limited(&malformed) && malformed["ok"] == false, "{malformed}");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_requests_across_two_instances_never_exceed_a_global_policy() {
    let policies = vec![policy("global-reads", PolicyScope::Global, &["read"], &[], PolicyUnit::Request, 7)];
    let f = start_rate(runtime_setup(), None, policies, true).await.unwrap();
    let (first, second, fp) = (f.addr, f.second.as_ref().unwrap().address, f.fp.clone());
    let mut tasks = Vec::new();
    for n in 0..30 {
        let fp = fp.clone();
        tasks.push(tokio::spawn(async move {
            let (addr, token) = if n % 2 == 0 { (first, "u1") } else { (second, "u3") };
            post_as(addr, token, "/read", &fp, read_notes(), Some("1")).await
        }));
    }
    let mut allowed = 0;
    for task in tasks {
        let reply = task.await.unwrap();
        if is_limited(&reply) {
            continue;
        }
        assert_eq!(ids(&reply), vec![11, 12], "{reply}");
        allowed += 1;
    }
    assert_eq!(allowed, 7, "exactly the global limit is admitted, whichever instance and caller asked");
    f.second.unwrap().shutdown().await.unwrap();
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_principal_gets_no_use_of_the_remaining_quota_and_the_policy_set_is_checked_at_start() {
    let policies = vec![policy("tenant-reads", PolicyScope::Tenant, &["read"], &[], PolicyUnit::Request, 100)];
    {
        let f = start_rate(runtime_setup(), Some(aip_execution::rate_limit::Policy { limit: 50, window: Duration::from_secs(60) }), policies, false)
            .await
            .unwrap();
        let (addr, fp) = (f.addr, f.fp.clone());
        assert_eq!(ids(&post_as(addr, "u1", "/read", &fp, read_notes(), Some("1")).await), vec![11, 12]);
        f.owner.batch_execute(&format!("UPDATE {}.aip_principals SET enabled=false WHERE subject='u1'", f.schema)).await.unwrap();
        let revoked = post_as(addr, "u1", "/read", &fp, read_notes(), Some("1")).await;
        assert_eq!(revoked["code"], "WIRE.UNAUTHENTICATED", "{revoked}");
        // Revocation is answered before admission, so it spends nothing from the tenant window either.
        let used: i64 =
            f.owner.query_one(&format!("SELECT coalesce(sum(used),0)::bigint FROM {}.aip_rate_limits", f.infra), &[]).await.unwrap().get(0);
        assert_eq!(used, 2, "one request spent the principal window and the tenant window once each");
        f.server.shutdown().await.unwrap();
    }

    // An unusable policy set refuses to start rather than serving unlimited.
    let mut bad = policy("bad name!", PolicyScope::Global, &["read"], &[], PolicyUnit::Request, 5);
    let error = match start_rate(runtime_setup(), None, vec![bad.clone()], false).await {
        Err(error) => error,
        Ok(_) => panic!("a policy with an invalid name must not start"),
    };
    assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput, "{error}");
    bad.name = "cost-on-writes".into();
    bad.unit = PolicyUnit::Cost;
    bad.routes = vec!["write".into()];
    assert!(start_rate(runtime_setup(), None, vec![bad], false).await.is_err());
}

// ---- SEC-05: the request's principal, its tenant membership and the deployment stay valid until a write commits ----

async fn wait_for_backend(owner: &spike_v2_read::OwnedConnection, condition: &str) {
    let sql = format!("SELECT count(*) FROM pg_stat_activity WHERE pid <> pg_backend_pid() AND datname = current_database() AND {condition}");
    for _ in 0..200 {
        if owner.query_one(&sql, &[]).await.unwrap().get::<_, i64>(0) > 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no backend reached: {condition}");
}

async fn note_closed(f: &Fixture, id: i64) -> bool {
    f.owner.query_one(&format!("SELECT closed FROM {}.note WHERE id = {id}", f.schema), &[]).await.unwrap().get(0)
}

async fn receipts(f: &Fixture, key: &str) -> i64 {
    f.owner.query_one(&format!("SELECT count(*) FROM {}.aip_idem WHERE key = $1", f.schema), &[&key]).await.unwrap().get(0)
}

fn close_request(key: &str, id: i64) -> Value {
    json!({"key": key, "request": {"apply": "Note.close", "target": {"ids": [id]}}})
}

async fn new_owner() -> spike_v2_read::OwnedConnection {
    spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap()
}

/// Holds a row lock on note `id` from another transaction, so a write to it waits at its business statement.
async fn hold_note(f: &Fixture, id: i64) -> spike_v2_read::OwnedConnection {
    let holder = new_owner().await;
    holder.batch_execute(&format!("BEGIN; SELECT 1 FROM {}.note WHERE id = {id} FOR UPDATE", f.schema)).await.unwrap();
    holder
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_principal_revoked_while_a_write_waits_is_refused_with_nothing_stored() {
    let f = start(runtime_setup()).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    // Two ways a durable principal stops being valid: the operator disables it, or bumps `min_iat` past the token's issue time.
    for (case, key, id, revoke, restore) in [
        ("disabled", "r1", 11_i64, "enabled = false", "enabled = true"),
        ("min_iat bumped", "r2", 12_i64, "min_iat = floor(extract(epoch FROM clock_timestamp()))::bigint + 1000", "min_iat = 0"),
    ] {
        let holder = hold_note(&f, id).await;
        let fp = fp.clone();
        let request = tokio::spawn(async move { post_as(addr, "u1", "/apply", &fp, close_request(key, id), Some("1")).await });
        wait_for_backend(&f.owner, "wait_event_type = 'Lock' AND query ILIKE '%note%'").await;
        // The request is inside its transaction, blocked at the business row. The revocation commits now.
        let revoker = new_owner().await;
        revoker.batch_execute(&format!("UPDATE {}.aip_principals SET {revoke} WHERE subject = 'u1'", f.schema)).await.unwrap();
        holder.batch_execute("COMMIT").await.unwrap();
        let reply = request.await.unwrap();
        assert_eq!(reply["code"], "WIRE.UNAUTHENTICATED", "{case}: {reply}");
        assert!(!note_closed(&f, id).await, "{case}: the business row must not change");
        assert_eq!(receipts(&f, key).await, 0, "{case}: no receipt may be left behind");
        f.owner.batch_execute(&format!("UPDATE {}.aip_principals SET {restore} WHERE subject = 'u1'", f.schema)).await.unwrap();
    }
    // Control: with the principal valid the same request commits, so the refusals above were the lease and nothing else.
    let ok = post_as(addr, "u1", "/apply", &f.fp, close_request("r3", 11), Some("1")).await;
    assert_eq!(ok["ok"], true, "{ok}");
    assert!(note_closed(&f, 11).await);
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revocation_that_arrives_during_the_commit_phase_waits_and_orders_after_the_write() {
    let f = start(runtime_setup()).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    // A trigger on the receipt update holds the request inside its transaction after the lease was taken.
    f.owner
        .batch_execute(&format!(
            "CREATE FUNCTION {s}.aip_test_hold() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(0.8); RETURN NEW; END $$; \
             CREATE TRIGGER aip_test_hold AFTER UPDATE ON {s}.aip_idem FOR EACH ROW EXECUTE FUNCTION {s}.aip_test_hold()",
            s = f.schema
        ))
        .await
        .unwrap();
    let request = tokio::spawn({
        let fp = fp.clone();
        async move { post_as(addr, "u1", "/apply", &fp, close_request("h1", 11), Some("1")).await }
    });
    wait_for_backend(&f.owner, "wait_event = 'PgSleep'").await;
    let finished = Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
    let revoke = tokio::spawn({
        let (schema, finished) = (f.schema.clone(), finished.clone());
        async move {
            let revoker = new_owner().await;
            revoker.batch_execute(&format!("UPDATE {schema}.aip_principals SET enabled = false WHERE subject = 'u1'")).await.unwrap();
            *finished.lock().unwrap() = Some(std::time::Instant::now());
        }
    });
    // The operator's revocation is waiting on the principal row the request holds, not finished.
    wait_for_backend(&f.owner, "wait_event_type = 'Lock' AND query ILIKE '%aip_principals%'").await;
    assert!(finished.lock().unwrap().is_none(), "the revocation must wait for the in-flight write");
    assert!(!note_closed(&f, 11).await, "the write is not visible before it commits");
    let reply = request.await.unwrap();
    let write_done = std::time::Instant::now();
    revoke.await.unwrap();
    assert_eq!(reply["ok"], true, "the write was ordered before the revocation: {reply}");
    assert!(note_closed(&f, 11).await);
    assert!(finished.lock().unwrap().unwrap() >= write_done - Duration::from_millis(50), "revocation completes after the write's commit");
    // And the revocation is in force for everything after it.
    let after = post_as(addr, "u1", "/apply", &fp, close_request("h2", 12), Some("1")).await;
    assert_eq!(after["code"], "WIRE.UNAUTHENTICATED", "{after}");
    assert!(!note_closed(&f, 12).await);
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_extension_write_is_leased_too() {
    let f = start(runtime_setup()).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    let holder = hold_note(&f, 11).await;
    let request = tokio::spawn({
        let fp = fp.clone();
        async move {
            post_as(addr, "u1", "/apply", &fp, json!({"key": "x1", "request": {"extension": "Note.closeNow", "input": {"id": 11}}}), Some("1")).await
        }
    });
    wait_for_backend(&f.owner, "wait_event_type = 'Lock' AND query ILIKE '%note%'").await;
    let revoker = new_owner().await;
    revoker.batch_execute(&format!("UPDATE {}.aip_principals SET enabled = false WHERE subject = 'u1'", f.schema)).await.unwrap();
    holder.batch_execute("COMMIT").await.unwrap();
    let reply = request.await.unwrap();
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(!note_closed(&f, 11).await, "the extension's writes are rolled back with the refusal");
    assert_eq!(receipts(&f, "x1").await, 0);

    // Order two: the revocation arrives while the extension's transaction is committing (a deferred trigger holds it there). The
    // revocation waits for the lease and orders after the write instead of slipping in between the last check and the commit.
    f.owner.batch_execute(&format!("UPDATE {}.aip_principals SET enabled = true WHERE subject = 'u1'", f.schema)).await.unwrap();
    f.owner
        .batch_execute(&format!(
            "CREATE FUNCTION {s}.aip_test_hold() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(0.8); RETURN NEW; END $$; \
             CREATE CONSTRAINT TRIGGER aip_test_hold AFTER INSERT ON {s}.aip_idem DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION {s}.aip_test_hold()",
            s = f.schema
        ))
        .await
        .unwrap();
    let request = tokio::spawn({
        let fp = fp.clone();
        async move {
            post_as(addr, "u1", "/apply", &fp, json!({"key": "x2", "request": {"extension": "Note.closeNow", "input": {"id": 12}}}), Some("1")).await
        }
    });
    wait_for_backend(&f.owner, "wait_event = 'PgSleep'").await;
    let finished = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let revoke = tokio::spawn({
        let (schema, finished) = (f.schema.clone(), finished.clone());
        async move {
            new_owner().await.batch_execute(&format!("UPDATE {schema}.aip_principals SET enabled = false WHERE subject = 'u1'")).await.unwrap();
            finished.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    });
    wait_for_backend(&f.owner, "wait_event_type = 'Lock' AND query ILIKE '%aip_principals%'").await;
    assert!(!finished.load(std::sync::atomic::Ordering::SeqCst), "the revocation waits for the extension's transaction");
    let reply = request.await.unwrap();
    revoke.await.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    assert!(note_closed(&f, 12).await);
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_membership_revoked_while_a_write_waits_does_not_let_it_commit() {
    let f = start(runtime_setup()).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    let holder = hold_note(&f, 11).await;
    let request = tokio::spawn({
        let fp = fp.clone();
        async move { post_as(addr, "u3", "/apply", &fp, close_request("m1", 11), Some("1")).await }
    });
    wait_for_backend(&f.owner, "wait_event_type = 'Lock' AND query ILIKE '%note%'").await;
    // u3's membership of tenant 1 is revoked after the write began and before it could take the row.
    f.owner.batch_execute(&format!("UPDATE {}.membership SET active = false WHERE user_id = 3 AND org_id = 1", f.schema)).await.unwrap();
    holder.batch_execute("COMMIT").await.unwrap();
    let reply = request.await.unwrap();
    assert_ne!(reply["ok"], true, "a write must not commit for a membership revoked before its commit: {reply}");
    assert!(!note_closed(&f, 11).await, "{reply}");
    assert_eq!(receipts(&f, "m1").await, 0);
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deployment_change_orders_strictly_before_or_after_an_in_flight_request() {
    let f = start(runtime_setup()).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    let fence_sql = format!("SELECT pg_advisory_xact_lock(1095323725, hashtext('{}'))", f.schema);
    // After: an operator's deployment change (exclusive deployment lock) waits for the request that is already past the fence.
    f.owner
        .batch_execute(&format!(
            "CREATE FUNCTION {s}.aip_test_hold() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN PERFORM pg_sleep(0.8); RETURN NEW; END $$; \
             CREATE TRIGGER aip_test_hold AFTER UPDATE ON {s}.aip_idem FOR EACH ROW EXECUTE FUNCTION {s}.aip_test_hold()",
            s = f.schema
        ))
        .await
        .unwrap();
    let request = tokio::spawn({
        let fp = fp.clone();
        async move { post_as(addr, "u1", "/apply", &fp, close_request("d1", 11), Some("1")).await }
    });
    wait_for_backend(&f.owner, "wait_event = 'PgSleep'").await;
    let migrator = new_owner().await;
    let waited = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let migrate = tokio::spawn({
        let (fence_sql, waited) = (fence_sql.clone(), waited.clone());
        async move {
            migrator.batch_execute(&format!("BEGIN; {fence_sql}")).await.unwrap();
            waited.store(true, std::sync::atomic::Ordering::SeqCst);
            migrator.batch_execute("COMMIT").await.unwrap();
        }
    });
    wait_for_backend(&f.owner, "wait_event_type = 'Lock' AND query ILIKE '%pg_advisory_xact_lock%'").await;
    assert!(!waited.load(std::sync::atomic::Ordering::SeqCst), "the deployment change may not overtake the request in flight");
    let reply = request.await.unwrap();
    assert_eq!(reply["ok"], true, "{reply}");
    migrate.await.unwrap();
    f.owner.batch_execute(&format!("DROP TRIGGER aip_test_hold ON {}.aip_idem", f.schema)).await.unwrap();
    // Before: a change that committed first is seen by the next request, which then does nothing.
    f.owner
        .batch_execute(&format!("UPDATE {}.aip_migrate_meta SET facts_digest = 'changed-by-operator' WHERE singleton = true", f.schema))
        .await
        .unwrap();
    let refused = post_as(addr, "u1", "/apply", &fp, close_request("d2", 12), Some("1")).await;
    assert_eq!(refused["code"], "WIRE.DEPLOYMENT_CHANGED", "{refused}");
    assert!(!note_closed(&f, 12).await);
    assert_eq!(receipts(&f, "d2").await, 0);
    let read = post_as(addr, "u1", "/read", &fp, read_notes(), Some("1")).await;
    assert_eq!(read["code"], "WIRE.DEPLOYMENT_CHANGED", "reads are fenced as well: {read}");
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_read_that_waits_returns_no_rows_to_a_principal_revoked_meanwhile() {
    let f = start(runtime_setup()).await.unwrap();
    let (addr, fp) = (f.addr, f.fp.clone());
    // The table is locked, so the read waits inside its statement; the principal is revoked and committed in the meantime.
    let holder = new_owner().await;
    holder.batch_execute(&format!("BEGIN; LOCK TABLE {}.note IN ACCESS EXCLUSIVE MODE", f.schema)).await.unwrap();
    let request = tokio::spawn({
        let fp = fp.clone();
        async move { post_as(addr, "u1", "/read", &fp, read_notes(), Some("1")).await }
    });
    wait_for_backend(&f.owner, "wait_event_type = 'Lock' AND query ILIKE '%note%'").await;
    new_owner().await.batch_execute(&format!("UPDATE {}.aip_principals SET enabled = false WHERE subject = 'u1'", f.schema)).await.unwrap();
    holder.batch_execute("COMMIT").await.unwrap();
    let reply = request.await.unwrap();
    assert!(reply.get("rows").is_none(), "no rows may reach a revoked principal: {reply}");
    assert_eq!(reply["code"], "WIRE.UNAUTHENTICATED", "{reply}");
    // Control: an unrevoked principal reading through the same wait gets its rows.
    let holder = new_owner().await;
    holder.batch_execute(&format!("BEGIN; LOCK TABLE {}.note IN ACCESS EXCLUSIVE MODE", f.schema)).await.unwrap();
    let request = tokio::spawn({
        let fp = fp.clone();
        async move { post_as(addr, "u3", "/read", &fp, read_notes(), Some("1")).await }
    });
    wait_for_backend(&f.owner, "wait_event_type = 'Lock' AND query ILIKE '%note%'").await;
    holder.batch_execute("COMMIT").await.unwrap();
    assert_eq!(ids(&request.await.unwrap()), vec![11, 12]);
    f.server.shutdown().await.unwrap();
}

// ---- SEC-10: what a worker process inherits ----

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_worker_sees_only_the_environment_the_operator_declared() {
    // Canaries in the service's own environment: a database URL, a provider token, a signing secret, a cloud credential.
    let canaries = [
        ("AIP_SECGAP_CANARY_DB_URL", "postgres://canary-user:canary-password@db.invalid/app"),
        ("AIP_SECGAP_CANARY_VAULT_TOKEN", "hvs.canary-provider-token"),
        ("AIP_SECGAP_CANARY_SIGNING_SECRET", "canary-signing-secret"),
        ("AWS_SECRET_ACCESS_KEY", "canary-aws-secret"),
    ];
    for (name, value) in canaries {
        // SAFETY: set before the server (and its workers) start; nothing else in this test binary reads these names.
        unsafe { std::env::set_var(name, value) };
    }
    let f = start(runtime_setup()).await.unwrap();
    let reply = post_as(f.addr, "u1", "/extension", &f.fp, json!({"extension": "Note.envProbe", "input": {"n": 1}}), Some("1")).await;
    assert_eq!(reply["ok"], true, "{reply}");
    let dump = reply["output"]["dump"].as_str().unwrap();
    let env: std::collections::BTreeMap<String, String> = serde_json::from_str::<Vec<(String, String)>>(dump).unwrap().into_iter().collect();
    for (name, value) in canaries {
        assert!(!env.contains_key(name), "{name} reached the worker");
        assert!(!dump.contains(value), "the value of {name} reached the worker");
    }
    assert!(!dump.contains(aip_test_support::test_database_url!()), "the database DSN reached the worker");
    assert_eq!(env.get("AIP_SECGAP_DECLARED").map(String::as_str), Some("declared-by-the-operator"), "the operator's explicit entry is passed");
    // Beyond PATH and the declared entry the runtime itself may add a few of its own variables; none can look like a credential.
    for name in env.keys() {
        let upper = name.to_ascii_uppercase();
        assert!(
            !["SECRET", "TOKEN", "PASSWORD", "KEY", "DATABASE", "_URL", "CREDENTIAL"].iter().any(|word| upper.contains(word)),
            "unexpected credential-like variable in the worker: {name}"
        );
    }
    f.server.shutdown().await.unwrap();
}
