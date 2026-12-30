//! FINAL-02: the generated TypeScript create type marks Time and Url fields `never`, while the generated Python create type and the
//! server accept them. This test pins what the server really does over HTTP, so the difference is a measured fact and not a reading
//! of the type text.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{id_wire::IdWire, sqlgen};
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

const SPEC: &str = r#"
actor Member
resource Member { fields { id: Id } }
resource Note {
  fields { id: Id; owner: Member; title: Text(1..50); link: Url?; at: Time }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, title, link, at }
}
"#;

async fn post(address: SocketAddr, token: &str, body: &Value) -> Value {
    let body = body.to_string();
    let fingerprint = spike_v5_sdk::contract_fingerprint_with_apply(&load_str(SPEC, Form::A).unwrap().execution, IdWire::DecimalString);
    let mut socket = TcpStream::connect(address).await.unwrap();
    socket
        .write_all(
            format!(
                "POST /apply HTTP/1.1\r\nauthorization: Bearer {token}\r\nx-aip-contract: {fingerprint}\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut response = String::new();
    let _ = timeout(Duration::from_secs(10), socket.read_to_string(&mut response)).await.unwrap();
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_accepts_time_and_url_in_an_exposed_create() {
    let facts = load_str(SPEC, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
    let schema = format!("aip_time_url_http_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let db = spike_v2_read::connect().await;
    for statement in sqlgen::create_ddl(&facts).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    spike_v6_transport::prepare(&db).await;
    db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES (1)")).await.unwrap();
    let (port, keys) = spike_v6_transport::start_with_apply_contract(facts, IdWire::DecimalString).await;
    let address: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let token = keys.issue(1, 300);

    let values = json!({"owner": "1", "title": "t", "link": "https://example.test/a", "at": "2026-10-15T09:30:00+09:00"});
    let done = post(address, &token, &json!({"key": "k1", "request": {"atomic": [{"create": "Note", "values": values}]}})).await;
    assert_eq!(done["ok"], true, "{done}");
    let row =
        db.query_one(&format!("SELECT link, to_char(at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS') FROM {schema}.note"), &[]).await.unwrap();
    assert_eq!((row.get::<_, String>(0), row.get::<_, String>(1)), ("https://example.test/a".to_string(), "2026-10-15T00:30:00".to_string()));

    let bad = json!({"owner": "1", "title": "t2", "link": null, "at": "2026-02-30T00:00:00Z"});
    let rejected = post(address, &token, &json!({"key": "k2", "request": {"atomic": [{"create": "Note", "values": bad}]}})).await;
    assert_eq!(rejected["code"], "WIRE.BAD_VALUE", "{rejected}");
}
