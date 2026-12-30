use serde_json::{json, Value};
use spike_v2_read::id_wire::IdWire;
use spike_v6_transport::server::listen_with_apply_contract;
use std::{net::SocketAddr, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

fn facts() -> Value {
    spike_v1_fixture::load_str(include_str!("../../../product/examples/default-starter/app.aip"), spike_v1_fixture::Form::A).unwrap().execution
}

/// /read needs the contract header of the server's definition.
fn fingerprint() -> String {
    spike_v5_sdk::contract_fingerprint_with_apply(&facts(), IdWire::DecimalString)
}

const BAD_DB: &str = "host=127.0.0.1 port=1 dbname=postgres connect_timeout=1";

async fn post(address: SocketAddr, path: &str, token: &str, contract: Option<&str>, fault: bool) -> Value {
    post_body(address, path, token, contract, fault, "{}").await
}

async fn post_body(address: SocketAddr, path: &str, token: &str, contract: Option<&str>, fault: bool, body: &str) -> Value {
    let mut sock = TcpStream::connect(address).await.unwrap();
    let extra = contract.map(|c| format!("x-aip-contract: {c}\r\n")).unwrap_or_default();
    let extra = format!("{extra}{}", if fault { "x-spike-drop-response: 1\r\n" } else { "" });
    sock.write_all(
        format!("POST {path} HTTP/1.1\r\nauthorization: Bearer {token}\r\n{extra}content-length: {}\r\n\r\n{body}", body.len()).as_bytes(),
    )
    .await
    .unwrap();
    let mut response = String::new();
    timeout(Duration::from_secs(3), sock.read_to_string(&mut response)).await.unwrap().unwrap();
    serde_json::from_str(response.split_once("\r\n\r\n").expect("HTTP response, including when fault header is supplied").1).unwrap()
}

#[tokio::test]
async fn ordinary_server_ignores_fault_header_after_a_successful_database_read() {
    use spike_v2_read::sqlgen;
    let schema = format!("aip_proto_server_{}", std::process::id());
    sqlgen::set_schema(&schema);
    let db = spike_v2_read::connect().await;
    for statement in sqlgen::create_ddl(&facts()).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    db.batch_execute(&format!("INSERT INTO {schema}.member(id) VALUES(1); INSERT INTO {schema}.event(id,member_id,checked,title,link,phase,date) VALUES(11,1,false,'title','link','READY','2026-10-04Z')")).await.unwrap();
    let server =
        listen_with_apply_contract(facts(), IdWire::DecimalString, "127.0.0.1:0".parse().unwrap(), aip_test_support::test_database_url!().into())
            .await
            .unwrap();
    let token = server.keys.issue(1, 60);
    let address = server.address;
    let request = tokio::spawn(async move {
        post_body(address, "/read", &token, Some(&fingerprint()), true, r#"{"query":{"read":"Event","select":["id"]}}"#).await
    });
    let outcome = request.await;
    server.shutdown().await.unwrap();
    db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    let result = outcome.expect("ordinary server must return HTTP even when a fault header is supplied");
    assert_eq!(result["ok"], true);
    assert_eq!(result["rows"], json!([{"id":"11"}]));
}

#[tokio::test]
async fn configured_database_and_authentication_order_are_observable() {
    let server = listen_with_apply_contract(facts(), IdWire::DecimalString, "127.0.0.1:0".parse().unwrap(), BAD_DB.into()).await.unwrap();
    let token = server.keys.issue(1, 60);
    assert_eq!(post(server.address, "/session", &token, None, false).await["principal"]["actorId"], "1");
    assert_eq!(post(server.address, "/read", "invalid", None, false).await["code"], "WIRE.UNAUTHENTICATED");
    assert_eq!(post(server.address, "/read", &token, Some(&"0".repeat(64)), false).await["code"], "WIRE.CONTRACT_MISMATCH");
    let result = post(server.address, "/read", &token, Some(&fingerprint()), true).await;
    assert_eq!(result["code"], "WIRE.DB_UNAVAILABLE", "configured failing database cannot silently use the default database");
    assert!(!result.to_string().contains("never_print_me"));
    server.shutdown().await.unwrap();
}

#[tokio::test]
async fn chosen_port_conflict_and_shutdown_close_listener_and_incomplete_request() {
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = reserved.local_addr().unwrap();
    assert!(listen_with_apply_contract(facts(), IdWire::SafeNumber, address, BAD_DB.into()).await.is_err());
    drop(reserved);
    let server = listen_with_apply_contract(facts(), IdWire::SafeNumber, address, BAD_DB.into()).await.unwrap();
    assert_eq!(server.address, address);
    let mut sock = TcpStream::connect(address).await.unwrap();
    sock.write_all(b"POST /read HTTP/1.1\r\ncontent-length: 40\r\n\r\n{").await.unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    // FINAL-06: a request that has begun is drained, not aborted. This one never completes, so it ends with the request time limit
    // (5 s), well inside the shutdown grace, and gets a typed refusal rather than a success.
    let stopping = std::time::Instant::now();
    server.shutdown().await.unwrap();
    assert!(
        stopping.elapsed() < Duration::from_secs(8),
        "shutdown waits for the request's own time limit, not the whole grace: {:?}",
        stopping.elapsed()
    );
    assert!(TcpStream::connect(address).await.is_err());
    let mut buffer = vec![];
    let end = timeout(Duration::from_secs(1), sock.read_to_end(&mut buffer)).await.expect("request task must terminate on shutdown");
    let reply = String::from_utf8_lossy(&buffer);
    assert!(
        end.is_err() || end.unwrap() == 0 || reply.contains("WIRE.REQUEST_TIMEOUT"),
        "incomplete request must not produce a successful response: {reply}"
    );
    assert!(!reply.contains("\"ok\":true"), "{reply}");
}

#[tokio::test]
async fn configured_server_rejects_non_loopback_addresses() {
    assert!(listen_with_apply_contract(json!({}), IdWire::SafeNumber, "0.0.0.0:0".parse().unwrap(), BAD_DB.into()).await.is_err());
}
