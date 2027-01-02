//! Neutral PostgreSQL composition uses the same operator authority as apply.
//! Each wire has its own process because deployment and audit setup is global.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v3_write::{
    consent_gate::{self, ConsentTables},
    delegation::{self, DelegationTables, NewGrant},
};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    privacy::{self, PrivacyConfig, PrivacyRuntime},
    server::{listen_with_infrastructure, DeploymentFence, ServerOptions},
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const SOURCE: &str = r#"
resource Member { fields { id: Id } rows read when actor != null expose create { fields id; allow actor != null } }
actor Member
resource Zone { fields { id: Id } rows read when actor != null }
resource Ticket {
  fields { id: Id; owner: Member; assigned: Member; zone: Zone; touches: Int(0..99); closed: Bool; visible: Bool }
  rows read when actor != null and visible = true
  transition touch { from true; allow actor != null; to touches = touches + 1 }
  expose apply touch { target id; bulk maxRows 1 }
  transition close { from closed = false; allow actor != null; to closed = true; repeat unchanged }
  expose apply close { target id; bulk maxRows 5 }
  transition reassign { from true; allow actor != null; to owner = assigned }
  transition restricted { from true; allow owner = actor; to touches = touches + 1 }
  expose compose { bulk maxRows 5; sameScope zone; selfRow owner by zone; transitions touch, close, reassign, restricted; create Note from owner,zone }
}
resource Note {
  fields { id: Id; owner: Member; zone: Zone; label: Text(1..80) }
  rows read when actor != null
  expose create { allow actor != null; fields owner,zone,label }
}
resource Shelf { fields { id: Id; visible: Bool } rows read when actor != null and visible = true }
resource Memo {
  fields { id: Id; owner: Member default actor; shelf: Shelf; label: Text(1..80); reviewed: Bool }
  unique label
  rows read when actor != null
  expose create { allow actor != null; fields owner, shelf, label, reviewed }
  transition mark { from reviewed = false; allow actor != null; to reviewed = true; repeat unchanged }
  expose apply mark { target id; bulk maxRows 1 }
  expose upsert { key label; onConflict mark }
}
"#;
const DB: &str = aip_test_support::test_database_url!();

struct Cleanup(Vec<(String, u32)>);
impl Cleanup {
    async fn claim_absent(db: &tokio_postgres::Client, name: &str) {
        assert!(name.len() <= 63 && name.starts_with("aip_") && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
        assert!(db.query_one("SELECT to_regnamespace($1) IS NULL", &[&name]).await.unwrap().get::<_, bool>(0));
    }
    async fn created(&mut self, db: &tokio_postgres::Client, name: &str) {
        let oid: u32 = db
            .query_one("SELECT oid FROM pg_namespace WHERE nspname=$1 AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)", &[&name])
            .await
            .unwrap()
            .get(0);
        self.0.push((name.to_string(), oid));
    }
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        let mut owned = self.0.clone();
        owned.reverse();
        let _=std::thread::spawn(move || {
            if let Ok(rt)=tokio::runtime::Builder::new_current_thread().enable_all().build() {
                rt.block_on(async move {
                    if let Ok(db)=spike_v2_read::connect_owned_with_url(DB).await {
                        for (name,oid) in owned {
                            let sql=format!("DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname='{name}' AND oid={oid}::oid AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)) THEN EXECUTE 'DROP SCHEMA {name} CASCADE'; END IF; END $$");
                            let _=db.batch_execute(&sql).await;
                        }
                    }
                });
            }
        }).join();
    }
}

// Test-only authenticated subject with real durable principal lookup/recheck.
// No account issuance, external IdP, worker or provider is tested here.
struct Auth {
    schema: String,
    iat: i64,
}
impl Authenticator for Auth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(DB).await.map_err(|_| AuthError::Unavailable)?;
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
        grant: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(DB).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&grant.issuer, &grant.subject, &grant.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|r| r.get::<_, bool>(0) && r.get::<_, i64>(1) == grant.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

async fn post(addr: SocketAddr, fp: &str, token: &str, path: &str, subject: Option<&str>, body: Value) -> Value {
    let mut socket = TcpStream::connect(addr).await.unwrap();
    let header = subject.map(|s| format!("x-aip-on-behalf-of: {s}\r\n")).unwrap_or_default();
    let body = body.to_string();
    socket.write_all(format!("POST {path} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\n{header}content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
    let mut received = Vec::new();
    tokio::time::timeout(Duration::from_secs(8), socket.read_to_end(&mut received)).await.unwrap().unwrap();
    let response = String::from_utf8(received).unwrap();
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

fn entity(wire: IdWire, id: i64) -> Value {
    if wire == IdWire::SafeNumber {
        json!(id)
    } else {
        json!(id.to_string())
    }
}
fn compose(wire: IdWire, nested: bool, ids: &[i64], steps: Vec<Value>) -> Value {
    let op = json!({"compose":"Ticket","targets":{"ids":ids.iter().map(|id|entity(wire,*id)).collect::<Vec<_>>()},"steps":steps});
    if nested {
        json!({"atomic":[op]})
    } else {
        op
    }
}
fn transition(name: &str) -> Value {
    json!({"transition":name})
}
fn on_self(name: &str) -> Value {
    json!({"transition":name,"on":"self"})
}

struct Harness<'a> {
    db: &'a tokio_postgres::Client,
    schema: &'a str,
    infra: &'a str,
    addr: SocketAddr,
    fp: &'a str,
}
impl Harness<'_> {
    async fn apply(&self, key: &str, subject: Option<&str>, request: Value) -> Value {
        post(self.addr, self.fp, "admin", "/apply", subject, json!({"key":key,"request":request})).await
    }
    async fn snapshot(&self) -> String {
        self.db
            .query_one(&format!("SELECT jsonb_build_array((SELECT jsonb_agg(jsonb_build_array(id,owner_id,touches,closed) ORDER BY id) FROM {0}.ticket),(SELECT jsonb_agg(jsonb_build_array(id,owner_id,shelf_id,label,reviewed) ORDER BY id) FROM {0}.memo),(SELECT jsonb_agg(jsonb_build_array(id,owner_id,zone_id,label) ORDER BY id) FROM {0}.note),(SELECT jsonb_agg(id ORDER BY id) FROM {0}.member))::text", self.schema), &[])
            .await
            .unwrap()
            .get(0)
    }
    async fn receipt_count(&self, key: &str) -> i64 {
        self.db.query_one(&format!("SELECT count(*) FROM {}.aip_idem WHERE key=$1", self.schema), &[&key]).await.unwrap().get(0)
    }
    async fn audit_count(&self, key: &str) -> i64 {
        self.db.query_one(&format!("SELECT count(*) FROM {}.aip_audit WHERE request_key=$1", self.infra), &[&key]).await.unwrap().get(0)
    }
    async fn deny(&self, key: &str, subject: Option<&str>, request: Value, expected: &str) {
        let before = self.snapshot().await;
        let result = self.apply(key, subject, request).await;
        assert_eq!((result["ok"].as_bool(), result["code"].as_str()), (Some(false), Some(expected)), "{key}: {result}");
        if expected == "WIRE.FORBIDDEN" && !key.starts_with("policy-") {
            assert_eq!(result["msg"], "위임 권한 없음", "{key}: {result}");
        }
        assert_eq!(self.snapshot().await, before, "{key}: refused write changed rows");
        assert_eq!(self.receipt_count(key).await, 0, "{key}: refused write settled");
        assert_eq!(self.audit_count(key).await, 0, "{key}: refused write left business audit");
    }
    async fn attributed(&self, key: &str, grant: i64, expected: usize) {
        let rows = self
            .db
            .query(&format!("SELECT actor_id,subject_id,delegation_id FROM {}.aip_audit WHERE request_key=$1 ORDER BY id", self.infra), &[&key])
            .await
            .unwrap();
        assert_eq!(rows.len(), expected, "{key}");
        for row in rows {
            assert_eq!(row.get::<_, Option<i64>>(0), Some(1));
            assert_eq!(row.get::<_, Option<String>>(1).as_deref(), Some("2"));
            assert_eq!(row.get::<_, Option<i64>>(2), Some(grant));
        }
    }
    async fn consent(&self, who: &str, version: &str, action: &str) {
        let result = post(self.addr, self.fp, who, "/privacy/consent", None, json!({"purpose":"processing","version":version,"action":action})).await;
        assert_eq!(result["ok"], true, "{result}");
    }
}
async fn grant(db: &tokio_postgres::Client, tables: &DelegationTables, subject: &str, operation: &str) -> i64 {
    delegation::create_grant(
        db,
        tables,
        &NewGrant {
            grantee_actor: 1,
            subject,
            audience: "apply",
            resource: "Ticket",
            operation,
            valid_for_secs: 600,
            not_before_in_secs: 0,
            created_by: "fixture-operator",
        },
    )
    .await
    .unwrap()
}

pub async fn run(wire: IdWire, wire_name: &str) {
    aip_test_support::validate_database_url(DB).expect("explicit dedicated test database");
    let schema = format!("aip_compgate_{}", uuid::Uuid::new_v4().simple());
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    let mut cleanup = Cleanup(vec![]);
    Cleanup::claim_absent(&db, &schema).await;
    Cleanup::claim_absent(&db, &infra).await;
    sqlgen::try_set_schema(&schema).unwrap();
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    aip_migrate::init_with_wire(DB, &schema, &facts, wire_name).await.unwrap();
    cleanup.created(&db, &schema).await;
    db.batch_execute(&format!("CREATE SCHEMA {infra}")).await.unwrap();
    cleanup.created(&db, &infra).await;
    db.batch_execute(&spike_v3_write::audit_ddl(&infra)).await.unwrap();
    db.batch_execute(&delegation::audit_migration_ddl(&infra)).await.unwrap();
    db.batch_execute(&delegation::delegation_ddl(&infra)).await.unwrap();
    db.batch_execute(&privacy::privacy_ddl(&infra)).await.unwrap();
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES(1),(2),(3); INSERT INTO {schema}.zone(id) VALUES(1),(2); \
         INSERT INTO {schema}.shelf(id,visible) VALUES(1,true),(2,false); \
         INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','admin',1),('test','other',2); \
         INSERT INTO {schema}.ticket(id,owner_id,assigned_id,zone_id,touches,closed,visible) VALUES \
         (10,1,2,1,0,false,true),(11,2,2,1,0,false,true),(12,2,2,1,0,false,true), \
         (13,3,2,1,0,false,true),(14,3,2,1,0,false,true),(15,3,2,1,0,true,true), \
         (16,2,2,1,0,false,true),(17,2,2,1,0,false,false),(18,2,2,2,0,false,true)"
    ))
    .await
    .unwrap();
    let tables = DelegationTables {
        grants: format!("{infra}.aip_delegations"),
        required: format!("{infra}.aip_delegation_required"),
        owner: Some(format!("{infra}.aip_delegation_owner")),
    };
    let consent = ConsentTables { required: format!("{infra}.aip_consent_required"), events: format!("{infra}.aip_consent_events") };
    let config: PrivacyConfig = serde_json::from_value(json!({"consent":{"purposes":{"processing":{"versions":["v1","v2"]}}}})).unwrap();
    config.validate().unwrap();
    let iat = db.query_one("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint", &[]).await.unwrap().get(0);
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire);
    let server = listen_with_infrastructure(
        facts.clone(),
        wire,
        "127.0.0.1:0".parse().unwrap(),
        DB.into(),
        None,
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema.clone(), spike_v1_fixture::digest(&facts)).unwrap()),
        None,
        false,
        Infrastructure { privacy: Some(Arc::new(PrivacyRuntime { config, delivery_secret: None })), ..Default::default() },
    )
    .await
    .unwrap();
    let h = Harness { db: &db, schema: &schema, infra: &infra, addr: server.address, fp: &fp };
    // No scope or authority policy declaration is silently applied. A legacy
    // compose-only transition may have a broader compose bound than direct apply.
    assert_eq!(h.apply("ordinary", None, compose(wire, false, &[11, 12], vec![transition("touch")])).await["ok"], true);

    // Unknown subject or operation grant: uniform refusal even before root
    // visibility, and both standalone/nested composition roll back completely.
    let close_grant = grant(&db, &tables, "2", "close").await;
    for (nested, suffix) in [(false, "direct"), (true, "nested")] {
        for (ids, label) in [(&[11][..], "visible"), (&[17][..], "hidden"), (&[999][..], "missing")] {
            h.deny(&format!("no-grant-{suffix}-{label}"), Some("2"), compose(wire, nested, ids, vec![transition("touch")]), "WIRE.FORBIDDEN").await;
        }
    }
    delegation::require_operation(&db, &tables, "Ticket", "touch", true).await.unwrap();
    for (nested, suffix) in [(false, "direct"), (true, "nested")] {
        h.deny(&format!("required-{suffix}"), None, compose(wire, nested, &[11], vec![transition("touch")]), "WIRE.FORBIDDEN").await;
    }
    let expired = grant(&db, &tables, "3", "touch").await;
    db.execute(
        &format!(
            "UPDATE {} SET not_before=clock_timestamp()-interval '2 hours',expires_at=clock_timestamp()-interval '1 hour' WHERE id=$1",
            tables.grants
        ),
        &[&expired],
    )
    .await
    .unwrap();
    h.deny("expired", Some("3"), compose(wire, false, &[11], vec![transition("touch")]), "WIRE.FORBIDDEN").await;
    let touch_grant = grant(&db, &tables, "2", "touch").await;
    assert_eq!(h.apply("bulk", Some("2"), compose(wire, false, &[11, 12], vec![transition("touch")])).await["ok"], true);
    h.attributed("bulk", touch_grant, 2).await;
    assert_eq!(h.apply("self-unbound", Some("2"), compose(wire, true, &[11], vec![on_self("touch")])).await["ok"], true);
    h.attributed("self-unbound", touch_grant, 1).await;
    assert_eq!(db.query_one(&format!("SELECT touches FROM {schema}.ticket WHERE id=10"), &[]).await.unwrap().get::<_, i64>(0), 1);

    delegation::bind_owner(&db, &tables, &facts, "Ticket", "touch", "owner", false).await.unwrap();
    delegation::bind_owner(&db, &tables, &facts, "Ticket", "close", "owner", false).await.unwrap();
    for (nested, suffix) in [(false, "direct"), (true, "nested")] {
        h.deny(&format!("mixed-owner-{suffix}"), Some("2"), compose(wire, nested, &[11, 13], vec![transition("touch")]), "WIRE.FORBIDDEN").await;
        h.deny(&format!("wrong-self-{suffix}"), Some("2"), compose(wire, nested, &[11], vec![on_self("touch")]), "WIRE.FORBIDDEN").await;
        h.deny(&format!("unchanged-other-{suffix}"), Some("2"), compose(wire, nested, &[15], vec![transition("close")]), "WIRE.FORBIDDEN").await;
        // With a live grant, the original grantee's root visibility still decides.
        h.deny(&format!("invisible-{suffix}"), Some("2"), compose(wire, nested, &[17], vec![transition("touch")]), "WIRE.MISSING_TARGET").await;
    }
    assert_eq!(h.apply("own-close", Some("2"), compose(wire, true, &[16], vec![transition("close")])).await["ok"], true);
    h.attributed("own-close", close_grant, 1).await;

    // Do not pre-check future-step ownership from stale pre-compose state:
    // an authorized previous step can change the row before the next judge.
    let assign_grant = grant(&db, &tables, "2", "reassign").await;
    let sequential = compose(wire, true, &[14], vec![transition("reassign"), transition("touch")]);
    assert_eq!(h.apply("sequential-owner", Some("2"), sequential).await["ok"], true);
    let rows = db
        .query(&format!("SELECT transition,delegation_id FROM {infra}.aip_audit WHERE request_key='sequential-owner' ORDER BY id"), &[])
        .await
        .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].get::<_, String>(0), rows[0].get::<_, i64>(1)), ("reassign".into(), assign_grant));
    assert_eq!((rows[1].get::<_, String>(0), rows[1].get::<_, i64>(1)), ("touch".into(), touch_grant));
    assert_eq!(db.query_one(&format!("SELECT owner_id FROM {schema}.ticket WHERE id=14"), &[]).await.unwrap().get::<_, i64>(0), 2);

    // A grant for every step is still not a substitute for the grantee's
    // actual transition policy. The earlier successful update rolls back.
    grant(&db, &tables, "2", "restricted").await;
    for (nested, suffix) in [(false, "direct"), (true, "nested")] {
        h.deny(
            &format!("policy-{suffix}"),
            Some("2"),
            compose(wire, nested, &[11], vec![transition("touch"), transition("restricted")]),
            "WIRE.FORBIDDEN",
        )
        .await;
        h.deny(&format!("scope-{suffix}"), Some("2"), compose(wire, nested, &[11, 18], vec![transition("touch")]), "WIRE.NOT_SAME_SCOPE").await;
    }
    let failing_compose = compose(wire, false, &[11], vec![transition("restricted")]);
    h.deny(
        "policy-earlier-bundle-apply",
        Some("2"),
        json!({"atomic":[{"apply":"Ticket.touch","target":{"ids":[entity(wire,12)]}},failing_compose]}),
        "WIRE.FORBIDDEN",
    )
    .await;
    delegation::revoke_grant(&db, &tables, touch_grant).await.unwrap();
    // Existing founder-approved old-key replay is explicitly exempt. It is
    // no new effect and never re-executes a revoked grant.
    let before = h.snapshot().await;
    let replay = h.apply("bulk", Some("2"), compose(wire, false, &[11, 12], vec![transition("touch")])).await;
    assert_eq!(replay["ok"], true, "{replay}");
    assert_eq!(replay["replayed"], true, "{replay}");
    assert_eq!(h.snapshot().await, before);
    h.attributed("bulk", touch_grant, 2).await;
    for (nested, suffix) in [(false, "direct"), (true, "nested")] {
        h.deny(&format!("revoked-{suffix}"), Some("2"), compose(wire, nested, &[11], vec![transition("touch")]), "WIRE.FORBIDDEN").await;
    }

    // Consent is a separate operator gate, also run inside each transition.
    // A grantee cannot substitute their consent for the delegate's.
    grant(&db, &tables, "2", "touch").await;
    delegation::require_operation(&db, &tables, "Ticket", "touch", false).await.unwrap();
    consent_gate::require(&db, &consent, "Ticket", "touch", "processing", Some("v2"), false).await.unwrap();
    h.consent("other", "v2", "give").await;
    for (nested, suffix) in [(false, "direct"), (true, "nested")] {
        for (ids, label) in [(&[11][..], "visible"), (&[17][..], "hidden"), (&[999][..], "missing")] {
            // Operation consent is decided before any target visibility.
            h.deny(&format!("no-consent-{suffix}-{label}"), None, compose(wire, nested, ids, vec![transition("touch")]), "WIRE.CONSENT_REQUIRED")
                .await;
            h.deny(
                &format!("delegate-no-consent-{suffix}-{label}"),
                Some("2"),
                compose(wire, nested, ids, vec![transition("touch")]),
                "WIRE.CONSENT_REQUIRED",
            )
            .await;
            h.deny(
                &format!("no-grant-consent-{suffix}-{label}"),
                Some("99"),
                compose(wire, nested, ids, vec![transition("touch")]),
                "WIRE.FORBIDDEN",
            )
            .await;
        }
    }
    h.consent("admin", "v1", "give").await;
    for (nested, suffix) in [(false, "direct"), (true, "nested")] {
        h.deny(&format!("wrong-version-{suffix}"), None, compose(wire, nested, &[11], vec![transition("touch")]), "WIRE.CONSENT_REQUIRED").await;
    }
    h.consent("admin", "v2", "give").await;
    for (nested, suffix) in [(false, "direct"), (true, "nested")] {
        let key = format!("given-{suffix}");
        assert_eq!(h.apply(&key, None, compose(wire, nested, &[11], vec![transition("touch")])).await["ok"], true);
        assert_eq!(h.audit_count(&key).await, 1);
        // Once consent is satisfied, the existing grantee's root visibility
        // still controls the operation and hidden/missing are indistinguishable.
        for (ids, label) in [(&[17][..], "hidden"), (&[999][..], "missing")] {
            h.deny(&format!("given-{suffix}-{label}"), None, compose(wire, nested, ids, vec![transition("touch")]), "WIRE.MISSING_TARGET").await;
        }
        for (ids, label) in [(&[11][..], "visible"), (&[17][..], "hidden"), (&[999][..], "missing")] {
            h.deny(
                &format!("delegated-consent-{suffix}-{label}"),
                Some("2"),
                compose(wire, nested, ids, vec![transition("touch")]),
                "WIRE.CONSENT_REQUIRED",
            )
            .await;
        }
    }
    h.consent("admin", "v2", "withdraw").await;
    for (nested, suffix) in [(false, "direct"), (true, "nested")] {
        h.deny(&format!("withdrawn-{suffix}"), None, compose(wire, nested, &[11], vec![transition("touch")]), "WIRE.CONSENT_REQUIRED").await;
    }
    consent_gate::require(&db, &consent, "Ticket", "touch", "processing", None, true).await.unwrap();
    assert_eq!(h.apply("requirement-removed", None, compose(wire, true, &[11], vec![transition("touch")])).await["ok"], true);
    // DATA-05: a caller without the operation grant/consent may not probe
    // even the readable reference target (Shelf has no public read exposure).
    // Both create entry points share the same lower-level owner and policy checks.
    for (upsert, suffix) in [(false, "create"), (true, "upsert")] {
        for (shelf, label) in [(1, "visible"), (2, "hidden"), (999, "missing")] {
            let key = format!("ref-no-grant-{suffix}-{label}");
            h.deny(&key, Some("2"), memo_request(wire, upsert, shelf, Some(2), &key), "WIRE.FORBIDDEN").await;
        }
    }
    delegation::require_operation(&db, &tables, "Memo", delegation::CREATE_OPERATION, true).await.unwrap();
    for (upsert, suffix) in [(false, "create"), (true, "upsert")] {
        for (shelf, label) in [(1, "visible"), (2, "hidden"), (999, "missing")] {
            let key = format!("ref-required-{suffix}-{label}");
            h.deny(&key, None, memo_request(wire, upsert, shelf, Some(2), &key), "WIRE.FORBIDDEN").await;
        }
    }
    let create_grant = delegation::create_grant(&db, &tables, &NewGrant {
        grantee_actor: 1, subject: "2", audience: "apply", resource: "Memo", operation: delegation::CREATE_OPERATION,
        valid_for_secs: 600, not_before_in_secs: 0, created_by: "fixture-operator",
    }).await.unwrap();
    delegation::bind_owner(&db, &tables, &facts, "Memo", delegation::CREATE_OPERATION, "owner", false).await.unwrap();
    for (upsert, suffix) in [(false, "create"), (true, "upsert")] {
        for (shelf, label) in [(1, "visible"), (2, "hidden"), (999, "missing")] {
            for (owner, kind) in [(None, "omitted"), (Some(3), "other")] {
                let key = format!("ref-bound-{suffix}-{label}-{kind}");
                h.deny(&key, Some("2"), memo_request(wire, upsert, shelf, owner, &key), "WIRE.FORBIDDEN").await;
            }
        }
        for (shelf, label) in [(2, "hidden"), (999, "missing")] {
            let key = format!("ref-admitted-{suffix}-{label}");
            h.deny(&key, Some("2"), memo_request(wire, upsert, shelf, Some(2), &key), "WIRE.MISSING_TARGET").await;
        }
        let key = format!("ref-delegated-{suffix}");
        let result = h.apply(&key, Some("2"), memo_request(wire, upsert, 1, Some(2), &key)).await;
        assert_eq!(result["ok"], true, "{key}: {result}");
        h.attributed(&key, create_grant, 1).await;
        assert_eq!(db.query_one(&format!("SELECT owner_id FROM {schema}.memo WHERE label=$1"), &[&key]).await.unwrap().get::<_, i64>(0), 2);
    }
    delegation::require_operation(&db, &tables, "Memo", delegation::CREATE_OPERATION, false).await.unwrap();
    consent_gate::require(&db, &consent, "Memo", delegation::CREATE_OPERATION, "processing", Some("v2"), false).await.unwrap();
    // Admin withdrew v2 at the end of the prior transition controls.
    for (upsert, suffix) in [(false, "create"), (true, "upsert")] {
        for (shelf, label) in [(1, "visible"), (2, "hidden"), (999, "missing")] {
            let key = format!("ref-no-consent-{suffix}-{label}");
            h.deny(&key, None, memo_request(wire, upsert, shelf, None, &key), "WIRE.CONSENT_REQUIRED").await;
            let key = format!("ref-delegate-consent-{suffix}-{label}");
            h.deny(&key, Some("2"), memo_request(wire, upsert, shelf, Some(2), &key), "WIRE.CONSENT_REQUIRED").await;
            let key = format!("ref-no-grant-consent-{suffix}-{label}");
            h.deny(&key, Some("3"), memo_request(wire, upsert, shelf, Some(3), &key), "WIRE.FORBIDDEN").await;
        }
    }
    h.consent("admin", "v2", "give").await;
    for (upsert, suffix) in [(false, "create"), (true, "upsert")] {
        for (shelf, label) in [(2, "hidden"), (999, "missing")] {
            let key = format!("ref-given-{suffix}-{label}");
            h.deny(&key, None, memo_request(wire, upsert, shelf, None, &key), "WIRE.MISSING_TARGET").await;
        }
        let key = format!("ref-default-{suffix}");
        let req = memo_request(wire, upsert, 1, None, &key);
        let result = h.apply(&key, None, req.clone()).await;
        assert_eq!(result["ok"], true, "{key}: {result}");
        assert_eq!(db.query_one(&format!("SELECT owner_id FROM {schema}.memo WHERE label=$1"), &[&key]).await.unwrap().get::<_, i64>(0), 1);
        let replay = h.apply(&key, None, req).await;
        assert_eq!((replay["ok"].as_bool(), replay["replayed"].as_bool()), (Some(true), Some(true)), "{replay}");
        assert_eq!(h.audit_count(&key).await, 1);
        assert_eq!(h.receipt_count(&key).await, 1);
        if upsert {
            let result = h.apply("ref-upsert-conflict", None, memo_request(wire, true, 1, None, &key)).await;
            assert_eq!((result["ok"].as_bool(), result["outcome"].as_str()), (Some(true), Some("updated")), "{result}");
            assert!(db.query_one(&format!("SELECT reviewed FROM {schema}.memo WHERE label=$1"), &[&key]).await.unwrap().get::<_, bool>(0));
        }
    }
    delegation::revoke_grant(&db, &tables, create_grant).await.unwrap();
    // An already committed old-key replay is exempt, not a new authorization.
    for (upsert, suffix) in [(false, "create"), (true, "upsert")] {
        let key = format!("ref-delegated-{suffix}");
        let before = h.snapshot().await;
        let replay = h.apply(&key, Some("2"), memo_request(wire, upsert, 1, Some(2), &key)).await;
        assert_eq!((replay["ok"].as_bool(), replay["replayed"].as_bool()), (Some(true), Some(true)), "{replay}");
        assert_eq!(h.snapshot().await, before);
        h.attributed(&key, create_grant, 1).await;
    }
    // Separate SEC-07 provenance audit. Existing source/earlier-created values
    // still work for ordinary and unbound delegated writes. An operator-bound
    // create, however, demands an original request literal, not a copied Ref
    // later converted into Src::Lit. Record both negative observations before
    // asserting so an unfixed baseline can demonstrate both independent paths.
    let note_grant = provenance_grant(&db, &tables, "2", "Note").await;
    for (subject, label) in [(None, "copy-ordinary"), (Some("2"), "copy-unbound")] {
        let result = h.apply(label, subject, copied_note(wire, false, label)).await;
        assert_eq!(result["ok"], true, "{label}: {result}");
        assert_eq!(db.query_one(&format!("SELECT owner_id FROM {schema}.note WHERE label=$1"), &[&label]).await.unwrap().get::<_, i64>(0), 2);
    }
    delegation::bind_owner(&db, &tables, &facts, "Note", delegation::CREATE_OPERATION, "owner", false).await.unwrap();
    let mut outcomes = Vec::new();
    for (nested, label) in [(false, "copy-bound-direct"), (true, "copy-bound-nested")] {
        outcomes.push(provenance_observation(&h, label, "2", copied_note(wire, nested, label)).await);
    }
    let literal = json!({"atomic":[{"create":"Note","values":{"owner":entity(wire,2),"zone":entity(wire,1),"label":"copy-literal"}}]});
    let result = h.apply("copy-literal", Some("2"), literal).await;
    assert_eq!(result["ok"], true, "{result}");
    h.attributed("copy-literal", note_grant, 1).await;
    let result = h.apply("copy-bound-ordinary", None, copied_note(wire, true, "copy-bound-ordinary")).await;
    assert_eq!(result["ok"], true, "{result}");

    consent_gate::require(&db, &consent, "Memo", delegation::CREATE_OPERATION, "processing", None, true).await.unwrap();
    let member_grant = provenance_grant(&db, &tables, "4", "Member").await;
    let memo_grant = provenance_grant(&db, &tables, "4", "Memo").await;
    outcomes.push(provenance_observation(&h, "created-bound", "4", created_owner(wire, 4, "created-bound")).await);
    // Prove the same grant can use the explicit literal once its target
    // exists. The unfixed baseline may have inserted it in the observed
    // negative request; the corrected path must have rolled that INSERT back.
    if !db.query_one(&format!("SELECT EXISTS(SELECT 1 FROM {schema}.member WHERE id=4)"), &[]).await.unwrap().get::<_, bool>(0) {
        let result = h.apply("member4-control", None, json!({"atomic":[{"create":"Member","values":{"id":entity(wire,4)}}]})).await;
        assert_eq!(result["ok"], true, "{result}");
    }
    let result = h.apply("created-literal", Some("4"), memo_request(wire, false, 1, Some(4), "created-literal")).await;
    assert_eq!(result["ok"], true, "{result}");
    let row = db.query_one(&format!("SELECT actor_id,subject_id,delegation_id FROM {infra}.aip_audit WHERE request_key='created-literal'"), &[]).await.unwrap();
    assert_eq!((row.get::<_,i64>(0),row.get::<_,String>(1),row.get::<_,i64>(2)), (1,"4".into(),memo_grant));
    assert!(member_grant > 0);
    let result = h.apply("created-bound-ordinary", None, created_owner(wire, 5, "created-bound-ordinary")).await;
    assert_eq!(result["ok"], true, "{result}");
    delegation::bind_owner(&db, &tables, &facts, "Memo", delegation::CREATE_OPERATION, "owner", true).await.unwrap();
    provenance_grant(&db, &tables, "6", "Member").await;
    provenance_grant(&db, &tables, "6", "Memo").await;
    let result = h.apply("created-unbound", Some("6"), created_owner(wire, 6, "created-unbound")).await;
    assert_eq!(result["ok"], true, "{result}");
    for (label, expected) in [("created-bound-ordinary",5i64),("created-unbound",6i64)] {
        assert_eq!(db.query_one(&format!("SELECT owner_id FROM {schema}.memo WHERE label=$1"), &[&label]).await.unwrap().get::<_,i64>(0), expected);
    }
    // Old successful copied request receipts remain replayable after binding.
    let replay = h.apply("copy-unbound", Some("2"), copied_note(wire, false, "copy-unbound")).await;
    assert_eq!((replay["ok"].as_bool(), replay["replayed"].as_bool()), (Some(true),Some(true)), "{replay}");
    assert!(outcomes.iter().all(|(_, ok)| *ok), "computed owner accepted or left residue: {outcomes:?}");
    server.shutdown().await.unwrap();
    for (name, oid) in cleanup.0.iter().rev() {
        let valid: bool = db.query_one("SELECT EXISTS(SELECT 1 FROM pg_namespace WHERE nspname=$1 AND oid=$2 AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user))", &[name, oid]).await.unwrap().get(0);
        assert!(valid, "lost owned fixture schema identity");
        db.batch_execute(&format!("DROP SCHEMA {name} CASCADE")).await.unwrap();
        assert!(db.query_one("SELECT to_regnamespace($1) IS NULL", &[name]).await.unwrap().get::<_, bool>(0));
    }
    cleanup.0.clear();
}

fn memo_request(wire: IdWire, upsert: bool, shelf: i64, owner: Option<i64>, label: &str) -> Value {
    let mut values = json!({"shelf":entity(wire,shelf),"label":label,"reviewed":false});
    if let Some(owner) = owner {
        values["owner"] = entity(wire, owner);
    }
    if upsert {
        json!({"upsert":"Memo","values":values,"update":{}})
    } else {
        json!({"atomic":[{"create":"Memo","values":values}]})
    }
}

async fn provenance_grant(db: &tokio_postgres::Client, tables: &DelegationTables, subject: &str, resource: &str) -> i64 {
    delegation::create_grant(db, tables, &NewGrant {
        grantee_actor: 1, subject, audience: "apply", resource, operation: delegation::CREATE_OPERATION,
        valid_for_secs: 600, not_before_in_secs: 0, created_by: "fixture-operator",
    }).await.unwrap()
}

fn copied_note(wire: IdWire, nested: bool, label: &str) -> Value {
    let op = json!({"compose":"Ticket","targets":{"ids":[entity(wire,11)]},"steps":[
        {"create":"Note","values":{"owner":{"item":"owner"},"zone":{"item":"zone"},"label":{"const":label}}}
    ]});
    if nested { json!({"atomic":[op]}) } else { op }
}

fn created_owner(wire: IdWire, owner: i64, label: &str) -> Value {
    json!({"atomic":[
        {"create":"Member","values":{"id":entity(wire,owner)}},
        {"create":"Memo","values":{"shelf":entity(wire,1),"label":label,"reviewed":false},"refs":{"owner":{"created":0}}}
    ]})
}

async fn provenance_observation(h: &Harness<'_>, key: &str, subject: &str, request: Value) -> (String, bool) {
    let before = h.snapshot().await;
    let result = h.apply(key, Some(subject), request).await;
    let unchanged = h.snapshot().await == before;
    let receipts = h.receipt_count(key).await;
    let audit = h.audit_count(key).await;
    eprintln!("owner provenance {key}: {result}; unchanged={unchanged}; receipts={receipts}; audit={audit}");
    (key.into(), result["ok"] == false && result["code"] == "WIRE.FORBIDDEN" && result["msg"] == "위임 권한 없음" && unchanged && receipts == 0 && audit == 0)
}
