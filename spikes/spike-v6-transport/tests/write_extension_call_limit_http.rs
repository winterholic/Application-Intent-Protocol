//! FINAL-16 gap 6: a transactional write extension may make 20 ctx calls unless the deployment raises `limits.write_calls`
//! (at most 200). Over the limit the call fails as `WIRE.CALL_LIMIT`-caused `WIRE.EXTENSION_ERROR`, nothing is committed; within a raised
//! limit the same call commits all of its writes in one transaction. Real PostgreSQL and the official Node and Python workers.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::IdWire, sqlgen};
use spike_v5_sdk::contract_fingerprint_with_all_extensions;
use spike_v6_transport::{
    idempotency_ddl,
    server::{listen_with_prototype_launch, ReadExtensions, ServerOptions, WorkerLang, WorkerLaunchConfig},
};
use std::{fs, net::SocketAddr, path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

const SPEC: &str = include_str!("fixtures/write-extension-calls.aip");
const NODE: &str = r#"
export async function toggle(input, ctx) {
  for (let i = 0; i < input.times; i++) await ctx.data.apply('Event', i % 2 === 0 ? 'mark' : 'other', [input.id]);
  return { ok: true };
}
"#;
const PYTHON: &str = r#"
async def toggle(input, ctx):
    for i in range(input['times']):
        await ctx.data.apply('Event', 'mark' if i % 2 == 0 else 'other', [input['id']])
    return {'ok': True}
"#;

struct OwnedDir(PathBuf);
impl Drop for OwnedDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn post(address: SocketAddr, token: &str, fp: &str, body: &Value) -> Value {
    let mut socket = TcpStream::connect(address).await.unwrap();
    let body = body.to_string();
    socket
        .write_all(
            format!("POST /apply HTTP/1.1\r\nhost: {address}\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}", body.len())
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut bytes = vec![];
    timeout(Duration::from_secs(12), socket.read_to_end(&mut bytes)).await.unwrap().unwrap();
    let response = String::from_utf8(bytes).unwrap();
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test]
async fn the_write_extension_call_limit_is_twenty_unless_the_deployment_raises_it() {
    let unique = format!("{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let path = std::env::temp_dir().join(format!("aip-write-calls-http-{unique}"));
    fs::create_dir(&path).unwrap();
    let owned = OwnedDir(path);
    fs::write(owned.0.join("calls.mjs"), NODE).unwrap();
    fs::write(owned.0.join("calls.py"), PYTHON).unwrap();
    let facts: Value = load_str(SPEC, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_write_calls_http_{unique}");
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
        db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.event(id,member_id,checked) VALUES(11,1,false)"))
            .await?;
        let wire = IdWire::DecimalString;
        let fp = contract_fingerprint_with_all_extensions(&facts, wire);
        let checked = || format!("SELECT checked FROM {schema}.event WHERE id=11");
        for lang in [WorkerLang::Node, WorkerLang::Python] {
            // (limit, calls made, whether the call commits)
            for (limit, times, commits) in [(None, 20, true), (None, 21, false), (Some(50), 21, true), (Some(50), 51, false), (Some(200), 199, true)]
            {
                let mut launch = WorkerLaunchConfig::default();
                if let Some(limit) = limit {
                    launch.max_write_ctx_calls = limit;
                }
                let server = listen_with_prototype_launch(
                    facts.clone(),
                    wire,
                    "127.0.0.1:0".parse().unwrap(),
                    aip_test_support::test_database_url!().into(),
                    Some(ReadExtensions { lang, dir: owned.0.clone() }),
                    ServerOptions { developer_diagnostics: true, ..ServerOptions::default() },
                    true,
                    launch,
                )
                .await
                .unwrap();
                let token = server.keys.issue(1, 60);
                let tag = format!("{lang:?} limit={limit:?} times={times}");
                db.batch_execute(&format!("UPDATE {schema}.event SET checked=false; TRUNCATE {schema}.aip_idem")).await?;
                let body = json!({"key": format!("k-{times}"), "request": {"extension": "Event.toggle", "input": {"id": "11", "times": times}}});
                let result = post(server.address, &token, &fp, &body).await;
                let expect_checked = commits && times % 2 == 1;
                let now_checked: bool = db.query_one(&checked(), &[]).await?.get(0);
                if commits {
                    if result["ok"] != true || now_checked != expect_checked {
                        failures.push(format!("{tag}: expected the call to commit ({expect_checked}): {result}"));
                    }
                } else if result["ok"] != false || result["code"] != "WIRE.EXTENSION_ERROR" || now_checked {
                    failures.push(format!("{tag}: expected a refused call with nothing committed: {result}"));
                } else if result["cause"] != "ctx.apply.call_limit" {
                    failures.push(format!("{tag}: the cause must name the limit: {result}"));
                }
                server.shutdown().await.unwrap();
            }
        }
        Ok(())
    }
    .await;
    let cleanup = db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await;
    assert!(run.is_ok(), "database: {run:?}");
    assert!(cleanup.is_ok(), "cleanup: {cleanup:?}");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
