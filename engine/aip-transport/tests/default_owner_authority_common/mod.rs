//! Existing SEC-07 bound create-owner rule versus approved WP3 server defaults.
//! Test-only audit: separate numeric/UUID actor processes, no auth issuance.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v3_write::delegation::{self, DelegationTables, NewGrant};
use spike_v6_transport::{
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    server::{listen_with_infrastructure, DeploymentFence, ServerOptions},
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const DB: &str = aip_test_support::test_database_url!();
const OWN_UUID: &str = "00000000-0000-4000-8000-000000000101";
const OTHER_UUID: &str = "00000000-0000-4000-8000-000000000202";
const SOURCE: &str = r#"
resource Member { fields { id: ACTOR_ID_KIND } rows read when actor != null }
actor Member
resource Memo {
  fields { id: Id; owner: Member default actor; label: Text(1..80) }
  rows read when actor != null
  expose create { allow actor != null; fields owner, label }
}
"#;

struct Cleanup(Vec<(String, u32)>);
impl Cleanup {
    async fn claim_absent(db: &tokio_postgres::Client, name: &str) {
        assert!(name.starts_with("aip_") && name.len() <= 63 && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'));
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
        let _ = std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                rt.block_on(async move {
                    if let Ok(db) = spike_v2_read::connect_owned_with_url(DB).await {
                        for (name, oid) in owned {
                            let sql = format!("DO $$ BEGIN IF EXISTS (SELECT 1 FROM pg_namespace WHERE nspname='{name}' AND oid={oid}::oid AND nspowner=(SELECT oid FROM pg_roles WHERE rolname=current_user)) THEN EXECUTE 'DROP SCHEMA {name} CASCADE'; END IF; END $$");
                            let _ = db.batch_execute(&sql).await;
                        }
                    }
                });
            }
        }).join();
    }
}

// No external IdP or test bypass of principal lookup/recheck. The token
// only selects the synthetic real durable principal from the owned database.
struct Auth {
    schema: String,
    iat: i64,
    uuid_actor: bool,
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
            let mut session = Session::new_durable(grant, self.iat + 600)?;
            if self.uuid_actor {
                let row = db
                    .query_opt(&format!("SELECT resource_id::text FROM {}.aip_actor_identities WHERE id=$1", self.schema), &[&session.actor_id])
                    .await
                    .map_err(|_| AuthError::Unavailable)?
                    .ok_or(AuthError::BadSignature)?;
                session.actor_resource_id = Some(row.get(0));
            }
            Ok(session)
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

struct Harness<'a> {
    db: &'a tokio_postgres::Client,
    schema: &'a str,
    infra: &'a str,
    addr: SocketAddr,
    fp: &'a str,
    handle: i64,
}
impl Harness<'_> {
    async fn create(&self, key: &str, subject: Option<&str>, owner: Option<Value>) -> Value {
        let mut values = json!({"label":key});
        if let Some(value) = owner {
            values["owner"] = value;
        }
        let body = json!({"key":key,"request":{"atomic":[{"create":"Memo","values":values}]}}).to_string();
        let header = subject.map(|s| format!("x-aip-on-behalf-of: {s}\r\n")).unwrap_or_default();
        let mut socket = TcpStream::connect(self.addr).await.unwrap();
        socket.write_all(format!(
            "POST /apply HTTP/1.1\r\nhost: {}\r\nconnection: close\r\nauthorization: Bearer grantee\r\nx-aip-contract: {}\r\n{header}content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            self.addr,self.fp,body.len(),
        ).as_bytes()).await.unwrap();
        let mut received = Vec::new();
        tokio::time::timeout(Duration::from_secs(8), socket.read_to_end(&mut received)).await.unwrap().unwrap();
        let response = String::from_utf8(received).unwrap();
        serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
    }
    async fn rows(&self) -> Value {
        let s: String = self
            .db
            .query_one(
                &format!(
                    "SELECT coalesce(jsonb_agg(jsonb_build_array(id,label,owner_id::text) ORDER BY id),'[]'::jsonb)::text FROM {}.memo",
                    self.schema
                ),
                &[],
            )
            .await
            .unwrap()
            .get(0);
        serde_json::from_str(&s).unwrap()
    }
    async fn counts(&self, key: &str) -> (i64, i64) {
        let journal = self.db.query_one(&format!("SELECT count(*) FROM {}.aip_idem WHERE key=$1", self.schema), &[&key]).await.unwrap().get(0);
        let audit = self.db.query_one(&format!("SELECT count(*) FROM {}.aip_audit WHERE request_key=$1", self.infra), &[&key]).await.unwrap().get(0);
        (journal, audit)
    }
    async fn deny(&self, key: &str, subject: Option<&str>, owner: Option<Value>, code: &str) {
        let before = self.rows().await;
        let result = self.create(key, subject, owner).await;
        let after = self.rows().await;
        let counts = self.counts(key).await;
        // Report all actual observations even when the expected refusal is
        // falsified, so the audit never hides a committed default-owner row.
        assert_eq!(
            (result["ok"].as_bool(), result["code"].as_str(), &after, counts),
            (Some(false), Some(code), &before, (0, 0)),
            "{key}: actual response={result}, before={before}, after={after}, (journal,audit)={counts:?}"
        );
    }
    async fn assert_created(&self, key: &str, subject: Option<&str>, grant: Option<i64>, expected_owner: &str, result: &Value) {
        assert_eq!(result["ok"], true, "{key}: {result}");
        assert_eq!(self.counts(key).await, (1, 1), "{key}: actual receipt and audit");
        let row = self.db.query_one(&format!("SELECT owner_id::text FROM {}.memo WHERE label=$1", self.schema), &[&key]).await.unwrap();
        assert_eq!(row.get::<_, String>(0), expected_owner);
        let audit = self
            .db
            .query_one(&format!("SELECT actor_id,subject_id,delegation_id FROM {}.aip_audit WHERE request_key=$1", self.infra), &[&key])
            .await
            .unwrap();
        assert_eq!(audit.get::<_, Option<i64>>(0), Some(self.handle));
        assert_eq!(audit.get::<_, Option<String>>(1).as_deref(), subject);
        assert_eq!(audit.get::<_, Option<i64>>(2), grant);
    }
}

async fn issue(db: &tokio_postgres::Client, tables: &DelegationTables, handle: i64, subject: &str) -> Result<i64, String> {
    delegation::create_grant(
        db,
        tables,
        &NewGrant {
            grantee_actor: handle,
            subject,
            audience: "apply",
            resource: "Memo",
            operation: delegation::CREATE_OPERATION,
            valid_for_secs: 600,
            not_before_in_secs: 0,
            created_by: "fixture-operator",
        },
    )
    .await
}

pub async fn run(uuid_actor: bool) {
    aip_test_support::validate_database_url(DB).expect("explicit dedicated test database");
    let schema = format!("aip_defowner_{}", uuid::Uuid::new_v4().simple());
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    let mut cleanup = Cleanup(vec![]);
    Cleanup::claim_absent(&db, &schema).await;
    Cleanup::claim_absent(&db, &infra).await;
    sqlgen::try_set_schema(&schema).unwrap();
    let facts =
        load_str(&SOURCE.replace("ACTOR_ID_KIND", if uuid_actor { "Uuid" } else { "Id" }), Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    assert_eq!(facts["resources"]["Memo"]["fields"]["owner"]["default"], json!({"actor":true}));
    let wire = IdWire::SafeNumber;
    aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
    cleanup.created(&db, &schema).await;
    db.batch_execute(&format!("CREATE SCHEMA {infra}")).await.unwrap();
    cleanup.created(&db, &infra).await;
    db.batch_execute(&spike_v3_write::audit_ddl(&infra)).await.unwrap();
    db.batch_execute(&delegation::audit_migration_ddl(&infra)).await.unwrap();
    db.batch_execute(&delegation::delegation_ddl(&infra)).await.unwrap();

    let (handle, own_identity, other_identity, own_wire, other_wire) = if uuid_actor {
        db.batch_execute(&format!(
            "INSERT INTO {schema}.member(id) VALUES('{OWN_UUID}'),('{OTHER_UUID}'); \
                                  INSERT INTO {schema}.aip_actor_identities(resource_id) VALUES('{OWN_UUID}'),('{OTHER_UUID}')"
        ))
        .await
        .unwrap();
        let handle: i64 =
            db.query_one(&format!("SELECT id FROM {schema}.aip_actor_identities WHERE resource_id::text=$1"), &[&OWN_UUID]).await.unwrap().get(0);
        (handle, OWN_UUID.to_owned(), OTHER_UUID.to_owned(), json!(OWN_UUID), json!(OTHER_UUID))
    } else {
        db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES(1),(2)")).await.unwrap();
        (1, "1".to_owned(), "2".to_owned(), json!(1), json!(2))
    };
    db.execute(&format!("INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES('test','grantee',$1)"), &[&handle]).await.unwrap();
    let tables = DelegationTables {
        grants: format!("{infra}.aip_delegations"),
        required: format!("{infra}.aip_delegation_required"),
        owner: Some(format!("{infra}.aip_delegation_owner")),
    };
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
        Arc::new(Auth { schema: schema.clone(), iat, uuid_actor }),
        Some(DeploymentFence::new(schema.clone(), spike_v1_fixture::digest(&facts)).unwrap()),
        None,
        false,
        Infrastructure::default(),
    )
    .await
    .unwrap();
    let h = Harness { db: &db, schema: &schema, infra: &infra, addr: server.address, fp: &fp, handle };

    // The opt-in field default remains legitimate for ordinary nondelegated
    // creates; an explicitly listed owner may also be overridden.
    let normal = h.create("ordinary-omitted", None, None).await;
    h.assert_created("ordinary-omitted", None, None, &own_identity, &normal).await;
    let normal_override = h.create("ordinary-override", None, Some(other_wire.clone())).await;
    h.assert_created("ordinary-override", None, None, &other_identity, &normal_override).await;
    h.deny("ordinary-null", None, Some(Value::Null), "WIRE.BAD_VALUE").await;

    // Ordinary valid cross-subject delegation has no owner restriction until
    // explicitly bound. After binding, a matching supplied reference succeeds;
    // a missing or different reference cannot be made valid by default actor.
    let other_grant = issue(&db, &tables, handle, &other_identity).await.unwrap();
    // With no owner binding, existing grant semantics use the grantee's own
    // policy and the default actor remains the grantee (not the subject).
    let unbound = h.create("other-unbound-omitted", Some(&other_identity), None).await;
    h.assert_created("other-unbound-omitted", Some(&other_identity), Some(other_grant), &own_identity, &unbound).await;
    delegation::bind_owner(&db, &tables, &facts, "Memo", delegation::CREATE_OPERATION, "owner", false).await.unwrap();
    // Owner binding is only a delegated gate; it must not change the
    // ordinary caller's approved default and listed-field override.
    let bound_ordinary = h.create("bound-ordinary-omitted", None, None).await;
    h.assert_created("bound-ordinary-omitted", None, None, &own_identity, &bound_ordinary).await;
    let bound_override = h.create("bound-ordinary-override", None, Some(other_wire.clone())).await;
    h.assert_created("bound-ordinary-override", None, None, &other_identity, &bound_override).await;
    h.deny("bound-ordinary-null", None, Some(Value::Null), "WIRE.BAD_VALUE").await;
    h.deny("other-null-owner", Some(&other_identity), Some(Value::Null), "WIRE.BAD_VALUE").await;
    h.deny("other-omitted", Some(&other_identity), None, "WIRE.FORBIDDEN").await;
    h.deny("other-wrong-owner", Some(&other_identity), Some(own_wire.clone()), "WIRE.FORBIDDEN").await;
    let other = h.create("other-explicit-owner", Some(&other_identity), Some(other_wire)).await;
    h.assert_created("other-explicit-owner", Some(&other_identity), Some(other_grant), &other_identity, &other).await;

    // The existing grant API explicitly refuses subject equal to the numeric
    // grantee handle. For UUID identity the business UUID and handle differ;
    // we do not assert here that the operator API must choose either same-UUID
    // result. The separately approved bound-owner rule still requires a
    // request-given literal, regardless of that unresolved representation edge.
    let handle_subject = handle.to_string();
    let self_handle = issue(&db, &tables, handle, &handle_subject).await;
    assert_eq!(
        self_handle.expect_err("self handle grant must be refused"),
        "invalid subject",
        "only the existing subject validator is evidence of deliberate refusal; an infrastructure error is not"
    );
    eprintln!("numeric self-handle grant refused by explicit subject validator");
    h.deny("self-handle-omitted", Some(&handle_subject), None, "WIRE.FORBIDDEN").await;
    h.deny("self-handle-explicit", Some(&handle_subject), Some(own_wire.clone()), "WIRE.FORBIDDEN").await;
    if uuid_actor {
        assert_ne!(own_identity, handle_subject);
        assert!(delegation::valid_subject(&own_identity), "synthetic business UUID must be a valid wire subject");
        match issue(&db, &tables, handle, &own_identity).await {
            Err(reason) => {
                // Do not classify a DB, transport, or fixture failure as
                // a successful operator-policy refusal.
                assert_eq!(reason, "invalid subject", "unexpected operator error; UUID self-grant audit inconclusive");
                eprintln!("UUID same-business-subject grant refused by explicit subject validator: {reason}");
                h.deny("self-uuid-explicit", Some(&own_identity), Some(own_wire), "WIRE.FORBIDDEN").await;
                h.deny("self-uuid-omitted", Some(&own_identity), None, "WIRE.FORBIDDEN").await;
                eprintln!("same-business-UUID grant not admitted; literal-owner gate not exercised for this specific subject");
            }
            Ok(id) => {
                eprintln!("UUID same-business-subject grant admitted by operator; testing independent explicit-owner invariant");
                let before_explicit = h.rows().await;
                let explicit = h.create("self-uuid-explicit", Some(&own_identity), Some(own_wire)).await;
                if explicit["ok"] == true {
                    h.assert_created("self-uuid-explicit", Some(&own_identity), Some(id), &own_identity, &explicit).await;
                    // This is the isolated hypothesis: the same admitted
                    // grant and explicitly supplied owner work. An omitted
                    // owner must not become an equivalent request literal.
                    h.deny("self-uuid-omitted", Some(&own_identity), None, "WIRE.FORBIDDEN").await;
                } else {
                    // A grant API admission is not proof the literal-owner
                    // route was executable. Record both outcomes rather than
                    // mistakenly accepting two refusals as a causal proof.
                    let explicit_counts = h.counts("self-uuid-explicit").await;
                    let before = h.rows().await;
                    let omitted = h.create("self-uuid-omitted", Some(&own_identity), None).await;
                    let after = h.rows().await;
                    let omitted_counts = h.counts("self-uuid-omitted").await;
                    panic!("INCONCLUSIVE UUID literal-owner control: admitted grant={id}; explicit={explicit}, explicit (journal,audit)={explicit_counts:?}; before explicit={before_explicit}; omitted={omitted}, omitted (journal,audit)={omitted_counts:?}; before omitted={before}, after={after}. Explicit owner did not establish a successful comparison; do not classify the omitted outcome as proof");
                }
            }
        }
    }
    server.shutdown().await.unwrap();
}
