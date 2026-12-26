//! SEC-07 over HTTP: `x-aip-on-behalf-of` needs an exact live grant on every path (apply, read, extension, job), and the audit row
//! keeps the original actor next to the subject and the grant.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    server::{listen_with_managed, DeploymentFence, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

/// Drops the deployment schema and its infrastructure schema after the test, also on panic.
struct SchemaCleanup(Vec<String>);
impl Drop for SchemaCleanup {
    fn drop(&mut self) {
        let schemas = self.0.clone();
        let cleanup = std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            runtime.block_on(async move {
                if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                    for schema in schemas {
                        let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await;
                    }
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
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == g.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

async fn post(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value) -> Value {
    post_h(addr, path, fp, body, &[]).await
}

async fn post_h(addr: std::net::SocketAddr, path: &str, fp: &str, body: Value, headers: &[&str]) -> Value {
    let extra: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let body = body.to_string();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer owner\r\nx-aip-contract: {fp}\r\n{extra}content-length: {}\r\n\r\n{body}",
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
    for _ in 0..200 {
        let status = post(addr, "/jobs/status", fp, json!({"id":id})).await;
        if !["QUEUED", "RUNNING", "CANCEL_REQUESTED"].contains(&status["run"]["state"].as_str().unwrap_or("")) {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("job did not settle");
}

const ON: &str = "x-aip-on-behalf-of: 2";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn x_aip_on_behalf_of_needs_a_live_grant_on_every_path() {
    let schema = format!("aip_deleg_http_{}", std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let _cleanup = SchemaCleanup(vec![schema.clone(), infra.clone()]);
    let facts = load_str(include_str!("fixtures/audit.aip"), Form::A).unwrap().execution;
    aip_migrate::init_with_wire(aip_test_support::test_database_url!(), &schema, &facts, "safe").await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2); \
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','owner',1); \
         INSERT INTO {schema}.\"order\"(id,member_id,paid) VALUES(11,1,false),(12,1,false),(13,1,false),(14,1,false),(15,1,false),(16,1,false),(17,1,false),(21,1,false),(22,1,false)"
    ))
    .await
    .unwrap();
    // The operator side: audit table with its columns, then the delegation tables (`aip service delegation enable` does the same).
    db.batch_execute(&format!("CREATE SCHEMA IF NOT EXISTS {infra}; {}", spike_v3_write::audit_ddl(&infra))).await.unwrap();
    // A server started before delegation was enabled refuses a delegated request instead of ignoring the header.
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let auth = Arc::new(Auth { schema: schema.clone(), iat });
    let digest = spike_v1_fixture::digest(&facts);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, IdWire::SafeNumber);
    let start = || {
        let (facts, auth, schema, digest) = (facts.clone(), auth.clone(), schema.clone(), digest.clone());
        async move {
            listen_with_managed(
                facts,
                IdWire::SafeNumber,
                "127.0.0.1:0".parse().unwrap(),
                aip_test_support::test_database_url!().into(),
                Some(ReadExtensions { lang: WorkerLang::Node, dir: concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/audit").into() }),
                ServerOptions::default(),
                true,
                auth,
                Some(DeploymentFence::new(schema, digest).unwrap()),
                None,
                false,
            )
            .await
            .unwrap()
        }
    };
    let server = start().await;
    let off = post_h(server.address, "/apply", &fp, json!({"key":"off","request":{"apply":"Order.pay","target":{"ids":[11]}}}), &[ON]).await;
    assert_eq!((off["ok"].clone(), off["code"].clone()), (json!(false), json!("WIRE.FORBIDDEN")), "{off}");
    server.shutdown().await.unwrap();

    db.batch_execute(&spike_v3_write::delegation::delegation_ddl(&infra)).await.unwrap();
    let tables = spike_v3_write::delegation::DelegationTables {
        grants: format!("{infra}.aip_delegations"),
        required: format!("{infra}.aip_delegation_required"),
        owner: Some(format!("{infra}.aip_delegation_owner")),
    };
    let grant = |audience: &'static str, resource: &'static str, operation: &'static str| {
        let (db, tables) = (&db, &tables);
        async move {
            spike_v3_write::delegation::create_grant(
                db,
                tables,
                &spike_v3_write::delegation::NewGrant {
                    grantee_actor: 1,
                    subject: "2",
                    audience,
                    resource,
                    operation,
                    valid_for_secs: 600,
                    not_before_in_secs: 0,
                    created_by: "test",
                },
            )
            .await
            .unwrap()
        }
    };
    let server = start().await;
    let addr = server.address;
    let paid = |id: i64| {
        let db = &db;
        let sql = format!("SELECT paid FROM {schema}.\"order\" WHERE id={id}");
        async move { db.query_one(&sql, &[]).await.unwrap().get::<_, bool>(0) }
    };
    let apply = |key: &str, id: i64, headers: Vec<&'static str>| {
        let (fp, key) = (fp.clone(), key.to_string());
        async move { post_h(addr, "/apply", &fp, json!({"key":key,"request":{"apply":"Order.pay","target":{"ids":[id]}}}), &headers).await }
    };

    // Without the header nothing changes for the existing contract.
    assert_eq!(apply("plain", 11, vec![]).await["changed"], json!([11]));
    // Naming a subject without a grant: one uniform refusal, no row changes; malformed or repeated headers are bad requests.
    let none = apply("no-grant", 12, vec![ON]).await;
    assert_eq!((none["code"].as_str(), none["msg"].as_str()), (Some("WIRE.FORBIDDEN"), Some("위임 권한 없음")), "{none}");
    let other_subject = apply("other-subject", 12, vec!["x-aip-on-behalf-of: 3"]).await;
    assert_eq!((other_subject["code"].clone(), other_subject["msg"].clone()), (none["code"].clone(), none["msg"].clone()), "no differential error");
    assert_eq!(apply("bad", 12, vec!["x-aip-on-behalf-of: 2;DROP"]).await["code"], "WIRE.BAD_REQUEST");
    assert_eq!(apply("dup", 12, vec![ON, ON]).await["code"], "WIRE.BAD_REQUEST");
    assert!(!paid(12).await);

    // Apply grant: the transition runs as the grantee; the audit row has both identities.
    let apply_grant = grant("apply", "Order", "pay").await;
    assert_eq!(apply("granted", 12, vec![ON]).await["changed"], json!([12]));
    let row = db
        .query_one(&format!("SELECT actor_id, via, request_key, subject_id, delegation_id FROM {infra}.aip_audit WHERE target_id=12"), &[])
        .await
        .unwrap();
    assert_eq!(
        (
            row.get::<_, Option<i64>>(0),
            row.get::<_, String>(1),
            row.get::<_, Option<String>>(2),
            row.get::<_, Option<String>>(3),
            row.get::<_, Option<i64>>(4)
        ),
        (Some(1), "apply".to_string(), Some("granted".to_string()), Some("2".to_string()), Some(apply_grant))
    );
    let plain_row = db.query_one(&format!("SELECT subject_id, delegation_id FROM {infra}.aip_audit WHERE target_id=11"), &[]).await.unwrap();
    assert_eq!((plain_row.get::<_, Option<String>>(0), plain_row.get::<_, Option<i64>>(1)), (None, None));

    // Ownership binding (operator-declared, read per transaction): the grant is live, but order 17 belongs to member 1, not to subject 2, so
    // a delegated apply is refused with the same uniform answer and changes nothing; an ordinary request by its owner is not narrowed.
    spike_v3_write::delegation::bind_owner(&db, &tables, &facts, "Order", "pay", "member", false).await.unwrap();
    let confined = apply("not-the-subjects-row", 17, vec![ON]).await;
    assert_eq!((confined["code"].as_str(), confined["msg"].as_str()), (Some("WIRE.FORBIDDEN"), Some("위임 권한 없음")), "{confined}");
    assert!(!paid(17).await);
    assert_eq!(apply("owner-itself", 17, vec![]).await["changed"], json!([17]));
    spike_v3_write::delegation::bind_owner(&db, &tables, &facts, "Order", "pay", "member", true).await.unwrap();

    // Revocation reaches the next request on the same running server.
    assert!(spike_v3_write::delegation::revoke_grant(&db, &tables, apply_grant).await.unwrap());
    assert_eq!(apply("revoked", 13, vec![ON]).await["code"], "WIRE.FORBIDDEN");
    assert!(!paid(13).await);

    // Required: once Order.pay is delegation-only, an ordinary request is refused too (the server reads this per transaction).
    spike_v3_write::delegation::require_operation(&db, &tables, "Order", "pay", true).await.unwrap();
    assert_eq!(apply("required", 13, vec![]).await["code"], "WIRE.FORBIDDEN");
    spike_v3_write::delegation::require_operation(&db, &tables, "Order", "pay", false).await.unwrap();
    assert_eq!(apply("not-required", 13, vec![]).await["changed"], json!([13]));

    // Read needs its own audience grant.
    let read = json!({"query":{"read":"Order","select":["id","paid"]}});
    assert_eq!(post_h(addr, "/read", &fp, read.clone(), &[ON]).await["code"], "WIRE.FORBIDDEN");
    grant("read", "Order", "$read").await;
    assert_eq!(post_h(addr, "/read", &fp, read.clone(), &[ON]).await["ok"], true);
    // An apply grant does not open a different audience, and a read grant does not open writes.
    assert_eq!(apply("read-grant-only", 14, vec![ON]).await["code"], "WIRE.FORBIDDEN");

    // A write extension needs a grant for the call and one for each transition it performs (no hidden amplification).
    let call = |key: &'static str, id: i64| {
        let fp = fp.clone();
        async move { post_h(addr, "/apply", &fp, json!({"key":key,"request":{"extension":"Order.payNow","input":{"id":id}}}), &[ON]).await }
    };
    assert_eq!(call("ext-1", 14).await["code"], "WIRE.FORBIDDEN");
    grant("extension", "Order", "payNow").await;
    let inner_missing = call("ext-2", 14).await;
    assert_ne!(inner_missing["ok"], true, "{inner_missing}");
    assert!(!paid(14).await, "the inner transition had no grant: {inner_missing}");
    let inner_grant = grant("extension", "Order", "pay").await;
    let done = call("ext-3", 14).await;
    assert_eq!(done["output"], json!({"id":14}), "{done}");
    let row = db.query_one(&format!("SELECT actor_id, via, subject_id, delegation_id FROM {infra}.aip_audit WHERE target_id=14"), &[]).await.unwrap();
    assert_eq!(
        (row.get::<_, Option<i64>>(0), row.get::<_, String>(1), row.get::<_, Option<String>>(2), row.get::<_, Option<i64>>(3)),
        (Some(1), "extension".to_string(), Some("2".to_string()), Some(inner_grant))
    );

    // Jobs: enqueue needs a job grant; the lease carries it and every effect re-resolves it.
    let enqueue = |key: &'static str, delay: i64| {
        let fp = fp.clone();
        async move { post_h(addr, "/jobs/enqueue", &fp, json!({"operation":"settle","input":{"other":99},"key":key,"delayMs":delay}), &[ON]).await }
    };
    assert_eq!(enqueue("job-0", 0).await["code"], "WIRE.FORBIDDEN");
    let job_grant = grant("job", "$job", "settle").await;
    let queued = enqueue("job-1", 600).await;
    let id = queued["run"]["id"].as_str().unwrap_or_else(|| panic!("enqueue: {queued}")).to_string();
    // Revoked while the run waits: it never executes an effect.
    assert!(spike_v3_write::delegation::revoke_grant(&db, &tables, job_grant).await.unwrap());
    let status = settle(addr, &fp, &id).await;
    assert_eq!((status["run"]["state"].as_str(), status["run"]["error"].as_str()), (Some("FAILED"), Some("WIRE.FORBIDDEN")), "{status}");
    let effects: i64 = db.query_one(&format!("SELECT count(*) FROM {schema}.aip_effects"), &[]).await.unwrap().get(0);
    assert_eq!(effects, 0, "no effect ran under a revoked grant");
    let audited: i64 = db.query_one(&format!("SELECT count(*) FROM {infra}.aip_audit WHERE via='job'"), &[]).await.unwrap().get(0);
    assert_eq!(audited, 0, "a revoked grant stops a queued job before any effect");
    // A live grant: the effects are audited with the subject and the grant.
    let live = grant("job", "$job", "settle").await;
    // The fixture job pays the first visible row twice (the second is a journal replay), so it needs that row unpaid.
    db.execute(&format!("UPDATE {schema}.\"order\" SET paid=false WHERE id=11"), &[]).await.unwrap();
    let queued = enqueue("job-2", 0).await;
    let id = queued["run"]["id"].as_str().unwrap().to_string();
    let status = settle(addr, &fp, &id).await;
    assert_eq!(status["run"]["state"], "SUCCEEDED", "{status}");
    let rows = db.query(&format!("SELECT actor_id, subject_id, delegation_id FROM {infra}.aip_audit WHERE via='job'"), &[]).await.unwrap();
    assert!(!rows.is_empty());
    for r in &rows {
        assert_eq!(
            (r.get::<_, Option<i64>>(0), r.get::<_, Option<String>>(1), r.get::<_, Option<i64>>(2)),
            (Some(1), Some("2".to_string()), Some(live))
        );
    }

    // Routes that cannot honor a delegation refuse the header.
    assert_eq!(post_h(addr, "/status", &fp, json!({"key":"plain"}), &[ON]).await["code"], "WIRE.FORBIDDEN");
    server.shutdown().await.unwrap();
}
