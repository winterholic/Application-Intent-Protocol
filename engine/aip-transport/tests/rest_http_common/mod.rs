//! Actual native REST aliases and their direct wire equivalents against a
//! disposable PostgreSQL deployment, no worker or external app gateway.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use spike_v6_transport::{
    admission::{PolicyScope, PolicyUnit, RatePolicy},
    auth::{AuthError, Authenticator, DurablePrincipal, Session},
    infrastructure::Infrastructure,
    rest_transport::RestRoute,
    server::{listen_with_infrastructure, DeploymentFence, ServerOptions},
};
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const SOURCE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Project {
  fields { id: Id; owner: Member; name: Text(1..50); archived: Bool }
  rows read when owner = actor
  transition archive { allow owner = actor; from archived = false; to archived = true }
  expose apply archive { target id; bulk maxRows 1 }
  transition secret { allow owner = actor; from true; to archived = true }
  expose apply secret { target id; bulk maxRows 1; internal }
}
resource Note {
  fields { id: Id; owner: Member; label: Text(1..50); detail: Text? }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, label, detail }
}
predicate owns(m: Member, p: Project) = p.owner = m
predicate isArchived(p: Project) = p.archived = true
operation read inspectProject {
  input { project: Project.Id }
  output { archived: Bool }
  allow owns(actor, this)
  effect none
  deadline 2s
  native keyed Project { key project = id; predicate archived = isArchived }
}
"#;

struct Cleanup(String);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let schema = self.0.clone();
        let worker = std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() {
                rt.block_on(async move {
                    if let Ok(db) = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await {
                        let infra = aip_execution::infrastructure_schema(&schema).unwrap();
                        let _ = db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE; DROP SCHEMA IF EXISTS {infra} CASCADE")).await;
                    }
                });
            }
        });
        let _ = worker.join();
    }
}

// Real durable principal records and rechecks in the disposable DB. The
// test-only authenticator represents a verified subject without an IdP.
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
        grant: &'a DurablePrincipal,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let db = spike_v2_read::connect_owned_with_url(aip_test_support::test_database_url!()).await.map_err(|_| AuthError::Unavailable)?;
            let row = db
                .query_opt(
                    &format!("SELECT enabled,min_iat FROM {}.aip_principals WHERE issuer=$1 AND subject=$2 AND actor_id=$3", self.schema),
                    &[&grant.issuer, &grant.subject, &grant.actor_id],
                )
                .await
                .map_err(|_| AuthError::Unavailable)?;
            if row.is_some_and(|row| row.get::<_, bool>(0) && row.get::<_, i64>(1) == grant.min_iat) {
                Ok(())
            } else {
                Err(AuthError::BadSignature)
            }
        })
    }
}

struct Reply {
    status: String,
    head: String,
    body: Value,
}
async fn raw(
    addr: SocketAddr,
    method: &str,
    target: &str,
    token: Option<&str>,
    fingerprint: Option<&str>,
    headers: &str,
    body: Option<&str>,
) -> Reply {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let auth = token.map(|token| format!("authorization: Bearer {token}\r\n")).unwrap_or_default();
    let contract = fingerprint.map(|fp| format!("x-aip-contract: {fp}\r\n")).unwrap_or_default();
    let content = body.map(|body| format!("content-type: application/json\r\ncontent-length: {}\r\n", body.len())).unwrap_or_default();
    let request =
        format!("{method} {target} HTTP/1.1\r\nhost: {addr}\r\nconnection: close\r\n{auth}{contract}{headers}{content}\r\n{}", body.unwrap_or(""));
    s.write_all(request.as_bytes()).await.unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(15), s.read_to_string(&mut response)).await.unwrap().unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or_else(|| panic!("missing HTTP response for {target}"));
    Reply { status: head.lines().next().unwrap().to_owned(), head: head.to_owned(), body: serde_json::from_str(body).unwrap() }
}

fn routes() -> Vec<RestRoute> {
    serde_json::from_value(json!([
        {"kind":"read","path":"/rest/projects/{project}","operation":"inspectProject"},
        {"kind":"read","path":"/rest/inspect","operation":"inspectProject"},
        {"kind":"apply","path":"/rest/projects/{id}/archive","transition":"Project.archive"},
        {"kind":"create","path":"/rest/notes","resource":"Note"}
    ]))
    .unwrap()
}
fn id(wire: IdWire, n: i64) -> Value {
    if wire == IdWire::SafeNumber {
        json!(n)
    } else {
        json!(n.to_string())
    }
}
fn assert_code(reply: &Reply, code: &str) {
    assert_eq!(reply.body["code"], code, "{:?} {}", reply.body, reply.status);
}

pub async fn run(wire: IdWire, wire_name: &str) {
    let schema = format!("aip_rest_{}_{}", wire_name, std::process::id());
    sqlgen::try_set_schema(&schema).unwrap();
    let _cleanup = Cleanup(schema.clone());
    let facts = load_str(SOURCE, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    assert!(spike_v6_transport::rest_transport::validate_facts(&routes(), &facts).is_ok());
    // Independently consume the offline document produced for the actual
    // compiled facts and the exact route configuration we will serve.
    let openapi = spike_v6_transport::rest_openapi::generate(&routes(), &facts, wire, false).unwrap();
    assert_eq!(openapi["openapi"], "3.1.0");
    assert_eq!(openapi["paths"].as_object().unwrap().len(), 4);
    let get = &openapi["paths"]["/rest/projects/{project}"]["get"];
    let q = &openapi["paths"]["/rest/inspect"]["get"];
    assert_eq!(get["parameters"][1]["in"], "path");
    assert_eq!(q["parameters"][1]["in"], "query");
    assert_eq!(get["parameters"][1]["schema"]["type"], "string");
    assert_eq!(get["parameters"][0]["schema"]["const"], spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire));
    assert_eq!(get["security"], json!([{"aipBearer":[]}]));
    assert!(get.get("requestBody").is_none());
    let create = &openapi["paths"]["/rest/notes"]["post"];
    let body = &create["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(body["required"], json!(["label", "owner"]));
    assert_eq!(body["properties"]["owner"]["type"], if wire == IdWire::SafeNumber { "integer" } else { "string" });
    assert_eq!(create["parameters"][1]["name"], "Idempotency-Key");
    assert!(openapi["paths"].get("/operation").is_none());
    assert!(openapi["paths"].get("/apply").is_none());
    assert!(!openapi.to_string().contains("secret"));
    let cross: Vec<RestRoute> = serde_json::from_value(json!([
        {"kind":"read","path":"/rest/projects/{project}","operation":"inspectProject"},
        {"kind":"apply","path":"/rest/projects/{id}","transition":"Project.archive"}
    ]))
    .unwrap();
    let cross = spike_v6_transport::rest_openapi::generate(&cross, &facts, wire, false).unwrap();
    assert_eq!(cross["paths"].as_object().unwrap().len(), 1);
    assert_eq!(cross["paths"]["/rest/projects/{id}"]["get"]["parameters"][1]["name"], "id");
    assert_eq!(cross["paths"]["/rest/projects/{id}"]["get"]["parameters"][1]["x-aip-input-name"], "project");
    assert!(cross["paths"]["/rest/projects/{id}"]["post"].is_object());
    let url = aip_test_support::test_database_url!();
    aip_migrate::init_with_wire(url, &schema, &facts, wire_name).await.unwrap();
    let db = spike_v2_read::connect_owned_with_url(url).await.unwrap();
    db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES (1),(2); INSERT INTO {schema}.project(id,owner_id,name,archived) VALUES (10,1,'one',false),(20,2,'two',false); INSERT INTO {schema}.aip_principals(issuer,subject,actor_id) VALUES ('test','u1',1),('test','u2',2)")).await.unwrap();
    let iat = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let fp = spike_v5_sdk::contract_fingerprint_with_all_extensions(&facts, wire);
    let infrastructure = Infrastructure {
        rest_routes: routes(),
        rate_policies: vec![RatePolicy {
            name: "rest-shared-operation".into(),
            scope: PolicyScope::Principal,
            routes: vec!["operation".into()],
            actions: vec!["inspectProject".into()],
            unit: PolicyUnit::Request,
            limit: 5,
            window_ms: 60_000,
        }],
        ..Default::default()
    };
    let server = listen_with_infrastructure(
        facts.clone(),
        wire,
        "127.0.0.1:0".parse().unwrap(),
        url.to_owned(),
        None,
        ServerOptions { allowed_origins: vec!["https://client.example".into()], ..Default::default() },
        false,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema.clone(), spike_v1_fixture::digest(&facts)).unwrap()),
        None,
        false,
        infrastructure,
    )
    .await
    .unwrap();
    let addr = server.address;
    // Unknown and malformed target, method, auth/current contract, disabled
    // tenant, query duplication and strict CORS before a successful call.
    assert_code(&raw(addr, "GET", "/rest/unknown", Some("u1"), Some(&fp), "", None).await, "WIRE.NOT_FOUND");
    assert_code(&raw(addr, "GET", "/rest/projects/%2f", Some("u1"), Some(&fp), "", None).await, "WIRE.BAD_REQUEST");
    assert!(raw(addr, "DELETE", "/rest/projects/10", Some("u1"), Some(&fp), "", None).await.status.contains("405"));
    assert_code(&raw(addr, "GET", "/rest/projects/10", None, Some(&fp), "", None).await, "WIRE.UNAUTHENTICATED");
    assert_code(&raw(addr, "GET", "/rest/projects/10", Some("u1"), None, "", None).await, "WIRE.CONTRACT_REQUIRED");
    assert_code(&raw(addr, "GET", "/rest/projects/10", Some("u1"), Some(&"0".repeat(64)), "", None).await, "WIRE.CONTRACT_MISMATCH");
    assert_code(&raw(addr, "GET", "/rest/projects/10", Some("u1"), Some(&fp), "x-aip-tenant: 1\r\n", None).await, "WIRE.TENANT_UNSUPPORTED");
    assert_code(&raw(addr, "GET", "/rest/inspect?project=10&project=20", Some("u1"), Some(&fp), "", None).await, "WIRE.BAD_REQUEST");
    let cors = "origin: https://client.example\r\naccess-control-request-method: POST\r\naccess-control-request-headers: authorization,content-type,x-aip-contract,idempotency-key\r\n";
    let pre = raw(addr, "OPTIONS", "/rest/notes", None, None, cors, None).await;
    assert_eq!(pre.body["ok"], true);
    assert!(pre.head.to_ascii_lowercase().contains("idempotency-key"));
    assert_code(&raw(addr, "OPTIONS", "/apply", None, None, cors, None).await, "WIRE.BAD_REQUEST");
    assert_code(
        &raw(addr, "GET", "/rest/projects/10", Some("u1"), Some(&fp), "origin: https://other.example\r\n", None).await,
        "WIRE.ORIGIN_NOT_ALLOWED",
    );

    let p = raw(addr, "GET", "/rest/projects/10", Some("u1"), Some(&fp), "", None).await;
    assert_eq!(p.body["ok"], true, "{}", p.body);
    assert_eq!(p.body["output"]["archived"], false);
    let q = raw(addr, "GET", "/rest/inspect?project=10", Some("u1"), Some(&fp), "", None).await;
    assert_eq!(q.body, p.body);
    let native = json!({"operation":"inspectProject","input":{"project":id(wire,10)}}).to_string();
    let direct = raw(addr, "POST", "/operation", Some("u1"), Some(&fp), "", Some(&native)).await;
    assert_eq!(direct.body, p.body);
    // Same opaque authorization failure on both routes, and no hidden row.
    let hidden = raw(addr, "GET", "/rest/projects/20", Some("u1"), Some(&fp), "", None).await;
    // Use u2's hidden project for direct comparison so u1's action quota
    // remains deterministic below; both are denied under the same policy.
    assert_code(&hidden, "WIRE.ACCESS_DENIED");
    let other_native = json!({"operation":"inspectProject","input":{"project":id(wire,10)}}).to_string();
    assert_code(&raw(addr, "POST", "/operation", Some("u2"), Some(&fp), "", Some(&other_native)).await, "WIRE.ACCESS_DENIED");

    // Typed create body, omitted versus explicit null, shared native
    // idempotence and identity scope, no caller targets or hidden fields.
    let values = json!({"owner":id(wire,1),"label":"alias-created"});
    assert_code(&raw(addr, "POST", "/rest/notes", Some("u1"), Some(&fp), "", Some(&values.to_string())).await, "WIRE.BAD_REQUEST");
    assert_code(
        &raw(addr, "POST", "/rest/notes", Some("u1"), Some(&fp), "idempotency-key: k\r\nidempotency-key: k\r\n", Some(&values.to_string())).await,
        "WIRE.BAD_REQUEST",
    );
    assert_code(
        &raw(addr, "POST", "/rest/notes", Some("u1"), Some(&fp), "idempotency-key: duplicate\r\n", Some(r#"{"label":"one","label":"two"}"#)).await,
        "WIRE.BAD_REQUEST",
    );
    assert_code(
        &raw(addr, "POST", "/rest/notes", Some("u1"), Some(&fp), "idempotency-key: hidden\r\n", Some(r#"{"hidden":true}"#)).await,
        "WIRE.BAD_REQUEST",
    );
    let created = raw(addr, "POST", "/rest/notes", Some("u1"), Some(&fp), "idempotency-key: create-key\r\n", Some(&values.to_string())).await;
    assert_eq!(created.body["ok"], true, "{}", created.body);
    let equivalent = json!({"key":"create-key","request":{"atomic":[{"create":"Note","values":values}]}}).to_string();
    let replay = raw(addr, "POST", "/apply", Some("u1"), Some(&fp), "", Some(&equivalent)).await;
    assert_eq!(replay.body["ok"], true);
    assert_eq!(replay.body["replayed"], true);
    assert_eq!(replay.body["created"], created.body["created"]);
    let different = json!({"owner":id(wire,1),"label":"alias-created","detail":null}).to_string();
    assert_code(
        &raw(addr, "POST", "/rest/notes", Some("u1"), Some(&fp), "idempotency-key: create-key\r\n", Some(&different)).await,
        "WIRE.IDEMPOTENCY_MISMATCH",
    );
    assert_eq!(
        raw(addr, "POST", "/rest/notes", Some("u2"), Some(&fp), "idempotency-key: forbidden\r\n", Some(&values.to_string())).await.body["ok"],
        false
    );

    // The only target is the one bound from the path, and its public
    // transition retains native auth, transaction and replay.
    assert_code(
        &raw(addr, "POST", "/rest/projects/10/archive", Some("u1"), Some(&fp), "idempotency-key: inj\r\n", Some(r#"{"target":{"ids":[20]}}"#)).await,
        "WIRE.BAD_REQUEST",
    );
    assert_eq!(
        raw(addr, "POST", "/rest/projects/20/archive", Some("u1"), Some(&fp), "idempotency-key: deny-archive\r\n", Some("{}")).await.body["ok"],
        false
    );
    let archived = raw(addr, "POST", "/rest/projects/10/archive", Some("u1"), Some(&fp), "idempotency-key: archive-key\r\n", Some("{}")).await;
    assert_eq!(archived.body["ok"], true, "{}", archived.body);
    let same = json!({"key":"archive-key","request":{"apply":"Project.archive","target":{"ids":[id(wire,10)]}}}).to_string();
    let replay = raw(addr, "POST", "/apply", Some("u1"), Some(&fp), "", Some(&same)).await;
    assert_eq!(replay.body["ok"], true);
    assert_eq!(replay.body["replayed"], true);

    // Four u1 operation attempts so far (three successful, one denied).
    // Fifth through alias sees the native state change, sixth via original
    // endpoint is limited by the same principal action counter.
    let after = raw(addr, "GET", "/rest/projects/10", Some("u1"), Some(&fp), "", None).await;
    assert_eq!(after.body["ok"], true, "{}", after.body);
    assert_eq!(after.body["output"]["archived"], true);
    assert_code(&raw(addr, "POST", "/operation", Some("u1"), Some(&fp), "", Some(&native)).await, "WIRE.RATE_LIMITED");
    let rows = db.query_one(&format!("SELECT count(*)::bigint FROM {schema}.note"), &[]).await.unwrap().get::<_, i64>(0);
    assert_eq!(rows, 1);
    let states = db.query(&format!("SELECT id,archived FROM {schema}.project ORDER BY id"), &[]).await.unwrap();
    assert!(states[0].get::<_, bool>(1));
    assert!(!states[1].get::<_, bool>(1));
    server.shutdown().await.unwrap();
    // The same exact deployment without opt-in gives its old route answer.
    let disabled = listen_with_infrastructure(
        facts.clone(),
        wire,
        "127.0.0.1:0".parse().unwrap(),
        url.to_owned(),
        None,
        ServerOptions::default(),
        false,
        Arc::new(Auth { schema: schema.clone(), iat }),
        Some(DeploymentFence::new(schema.clone(), spike_v1_fixture::digest(&facts)).unwrap()),
        None,
        false,
        Infrastructure::default(),
    )
    .await
    .unwrap();
    assert_code(&raw(disabled.address, "GET", "/rest/projects/10", Some("u1"), Some(&fp), "", None).await, "WIRE.NOT_FOUND");
    disabled.shutdown().await.unwrap();
}
