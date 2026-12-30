//! FINAL-16 gap 4: `ctx.actor` (experimental ABI): a read and a write extension see the verified caller's id in the server's id wire, an
//! operation sees none, and the information adds no power: a ctx read still runs with the caller's own row policy. Real PostgreSQL
//! and the official Node and Python workers.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::IdWire, sqlgen};
use spike_v5_sdk::contract_fingerprint_with_all_extensions;
use spike_v6_transport::{
    idempotency_ddl,
    server::{listen_with_prototype_options, ReadExtensions, ServerOptions, WorkerLang},
};
use std::{fs, net::SocketAddr, path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

const SPEC: &str = include_str!("fixtures/extension-actor.aip");
const NODE: &str = r#"
const body = async (input, ctx) => {
  const rows = await ctx.data.read({ read: 'Event', select: ['id'], limit: 10 });
  return { who: String(ctx.actor.id), kind: typeof ctx.actor.id, visible: rows.rows.length };
};
export const read = body;
export const write = body;
export function plain(input, ctx) { return { actor: String(ctx.actor) }; }
"#;
const PYTHON: &str = r#"
async def _body(input, ctx):
    rows = await ctx.data.read({'read': 'Event', 'select': ['id'], 'limit': 10})
    return {'who': str(ctx.actor['id']), 'kind': type(ctx.actor['id']).__name__, 'visible': len(rows['rows'])}

read = _body
write = _body

def plain(input, ctx):
    return {'actor': str(ctx.actor)}
"#;

struct OwnedDir(PathBuf);
impl Drop for OwnedDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn post(address: SocketAddr, path: &str, token: &str, fp: &str, body: &Value) -> Value {
    let mut socket = TcpStream::connect(address).await.unwrap();
    let body = body.to_string();
    socket
        .write_all(
            format!("POST {path} HTTP/1.1\r\nhost: {address}\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}", body.len())
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut bytes = vec![];
    timeout(Duration::from_secs(8), socket.read_to_end(&mut bytes)).await.unwrap().unwrap();
    let response = String::from_utf8(bytes).unwrap();
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test]
async fn an_extension_sees_its_caller_and_nothing_more() {
    let unique = format!("{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let path = std::env::temp_dir().join(format!("aip-actor-http-{unique}"));
    fs::create_dir(&path).unwrap();
    let owned = OwnedDir(path);
    fs::write(owned.0.join("who.mjs"), NODE).unwrap();
    fs::write(owned.0.join("who.py"), PYTHON).unwrap();
    let facts: Value = load_str(SPEC, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_actor_http_{unique}");
    sqlgen::set_schema(&schema);
    let db = connect_with_url(aip_test_support::test_database_url!()).await.unwrap();
    let ddl = sqlgen::create_ddl(&facts).unwrap();
    db.batch_execute(&ddl[0]).await.expect("fresh schema ownership");
    let mut failures: Vec<String> = vec![];
    let run: Result<(), tokio_postgres::Error> = async {
        for statement in ddl.iter().skip(1) {
            db.batch_execute(statement).await?;
        }
        db.batch_execute(&idempotency_ddl()).await?;
        db.batch_execute(&format!(
            "INSERT INTO {schema}.member(id) VALUES(1),(2); INSERT INTO {schema}.event(id,member_id,checked) VALUES(11,1,false),(12,2,false),(13,2,false)"
        ))
        .await?;
        let wire = IdWire::DecimalString;
        let fp = contract_fingerprint_with_all_extensions(&facts, wire);
        for lang in [WorkerLang::Node, WorkerLang::Python] {
            let config = ReadExtensions { lang, dir: owned.0.clone() };
            let server = listen_with_prototype_options(
                facts.clone(),
                wire,
                "127.0.0.1:0".parse().unwrap(),
                aip_test_support::test_database_url!().into(),
                Some(config),
                ServerOptions::default(),
                true,
            )
            .await
            .unwrap();
            for (actor, visible) in [(1, 1), (2, 2)] {
                let token = server.keys.issue(actor, 60);
                let tag = format!("{lang:?} actor={actor}");
                let read = post(server.address, "/extension", &token, &fp, &json!({"extension": "Event.whoami", "input": {"id": "11"}})).await;
                let expected = json!({"who": actor.to_string(), "kind": if matches!(lang, WorkerLang::Node) { "string" } else { "str" }, "visible": visible});
                if read["ok"] != true || read["output"] != expected {
                    failures.push(format!("{tag} read extension: {read}"));
                }
                let write = post(
                    server.address,
                    "/apply",
                    &token,
                    &fp,
                    &json!({"key": format!("k-{lang:?}-{actor}-{unique}"), "request": {"extension": "Event.whoamiW", "input": {"id": "11"}}}),
                )
                .await;
                if write["ok"] != true || write["output"] != expected {
                    failures.push(format!("{tag} write extension: {write}"));
                }
                let plain = post(server.address, "/operation", &token, &fp, &json!({"operation": "plain", "input": {"n": 1}})).await;
                // An operation has no actor: `ctx.actor` is null there, never a caller id.
                if plain["output"]["actor"] != if matches!(lang, WorkerLang::Node) { "null" } else { "None" } {
                    failures.push(format!("{tag} operation must not see an actor: {plain}"));
                }
            }
            server.shutdown().await.unwrap();
        }
        Ok(())
    }
    .await;
    let cleanup = db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await;
    assert!(run.is_ok(), "database: {run:?}");
    assert!(cleanup.is_ok(), "cleanup: {cleanup:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
