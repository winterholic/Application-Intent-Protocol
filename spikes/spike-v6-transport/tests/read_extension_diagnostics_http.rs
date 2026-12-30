//! FINAL-16 gap 1: a failed READ extension names its cause the way a failed write extension does. The cause class is always in the
//! request log and, only on a server that runs with `developer_diagnostics`, in the response (`cause`, `detail`); a production
//! response is the generic one, unchanged. Real PostgreSQL and the official Node and Python workers.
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

const SPEC: &str = include_str!("fixtures/read-extension-dx.aip");
const NODE: &str = r#"
export async function fine(input, ctx) { await ctx.data.read({ read: 'Event', select: ['id'], limit: 1 }); return { ok: true }; }
export async function unexposed_field(input, ctx) { await ctx.data.read({ read: 'Event', select: ['id', 'note'], limit: 1 }); return { ok: true }; }
export async function undeclared_read(input, ctx) { await ctx.data.read({ read: 'Member', select: ['id'], limit: 1 }); return { ok: true }; }
export async function crashes(input, ctx) { throw new Error('boom: secret-token-123'); }
export async function rejects(input, ctx) { throw ctx.reject('NOT_READY', '아직 준비되지 않았습니다'); }
"#;
const PYTHON: &str = r#"
async def fine(input, ctx):
    await ctx.data.read({'read': 'Event', 'select': ['id'], 'limit': 1})
    return {'ok': True}

async def unexposed_field(input, ctx):
    await ctx.data.read({'read': 'Event', 'select': ['id', 'note'], 'limit': 1})
    return {'ok': True}

async def undeclared_read(input, ctx):
    await ctx.data.read({'read': 'Member', 'select': ['id'], 'limit': 1})
    return {'ok': True}

async def crashes(input, ctx):
    raise RuntimeError('boom: secret-token-123')

async def rejects(input, ctx):
    raise ctx.reject('NOT_READY', '아직 준비되지 않았습니다')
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
            format!("POST /extension HTTP/1.1\r\nhost: {address}\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fp}\r\ncontent-length: {}\r\n\r\n{body}", body.len())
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
async fn a_failed_read_extension_names_its_cause_only_in_development_mode() {
    let unique = format!("{}_{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos());
    let path = std::env::temp_dir().join(format!("aip-read-dx-http-{unique}"));
    fs::create_dir(&path).unwrap();
    let owned = OwnedDir(path);
    fs::write(owned.0.join("rdx.mjs"), NODE).unwrap();
    fs::write(owned.0.join("rdx.py"), PYTHON).unwrap();
    let facts: Value = load_str(SPEC, Form::A).unwrap_or_else(|errors| panic!("{errors:?}")).execution;
    let schema = format!("aip_read_dx_http_{unique}");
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
        for lang in [WorkerLang::Node, WorkerLang::Python] {
            for developer in [false, true] {
                let config = ReadExtensions { lang, dir: owned.0.clone() };
                let server = listen_with_prototype_options(
                    facts.clone(),
                    wire,
                    "127.0.0.1:0".parse().unwrap(),
                    aip_test_support::test_database_url!().into(),
                    Some(config),
                    ServerOptions { developer_diagnostics: developer, ..ServerOptions::default() },
                    true,
                )
                .await
                .unwrap();
                let token = server.keys.issue(1, 60);
                let tag = format!("{lang:?} dev={developer}");
                let call = |name: &str| json!({"extension": format!("Event.{name}"), "input": {"id": "11"}});

                let fine = post(server.address, &token, &fp, &call("fine")).await;
                if fine["ok"] != true || fine.get("cause").is_some() {
                    failures.push(format!("{tag} fine: {fine}"));
                }
                for (name, cause) in [
                    ("unexposedField", "ctx.read.field_not_exposed"),
                    ("undeclaredRead", "ctx.read.access_not_declared"),
                    ("crashes", "extension.exception"),
                ] {
                    let failed = post(server.address, &token, &fp, &call(name)).await;
                    let body = failed.to_string();
                    let shaped = failed["ok"] == false
                        && failed["code"] == "WIRE.EXTENSION_ERROR"
                        && failed["msg"] == "공식 읽기 확장 호출 거부"
                        && failed["retry"] == "never"
                        && failed.get("appCode").is_none();
                    let named = if developer {
                        failed["cause"] == cause && failed["detail"].is_string()
                    } else {
                        failed.get("cause").is_none() && failed.get("detail").is_none()
                    };
                    if !shaped || !named {
                        failures.push(format!("{tag} {name}: {failed}"));
                    }
                    if !developer && (body.contains("secret-token-123") || body.contains(cause) || body.contains("note")) {
                        failures.push(format!("{tag} {name}: production response leaks internals: {failed}"));
                    }
                    if developer && name == "crashes" && !failed["detail"].as_str().unwrap_or("").contains("boom") {
                        failures.push(format!("{tag} {name}: development detail lacks the exception text: {failed}"));
                    }
                }
                // A business refusal keeps its own code and text and carries no cause in either mode.
                let rejected = post(server.address, &token, &fp, &call("rejects")).await;
                if rejected["code"] != "WIRE.EXTENSION_REJECTED"
                    || rejected["appCode"] != "NOT_READY"
                    || rejected.get("cause").is_some()
                    || rejected.get("detail").is_some()
                {
                    failures.push(format!("{tag} rejects: {rejected}"));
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
