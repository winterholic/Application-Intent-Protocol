//! DX-01 / DX-02: the opt-in `aip-public-declarations/1` projection of `POST /capabilities` (PostgreSQL adapter path).
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::public_catalog::{public_declarations, VERSION};
use spike_v6_transport::server::listen_with_extensions;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

const SOURCE: &str = include_str!("fixtures/public-catalog.aip");

async fn post(address: std::net::SocketAddr, token: Option<&str>, body: &str) -> Value {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let auth = token.map(|token| format!("authorization: Bearer {token}\r\n")).unwrap_or_default();
    stream
        .write_all(format!("POST /capabilities HTTP/1.1\r\nhost: localhost\r\n{auth}content-length: {}\r\n\r\n{body}", body.len()).as_bytes())
        .await
        .unwrap();
    let mut output = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut output)).await.unwrap().unwrap();
    let output = String::from_utf8(output).unwrap();
    serde_json::from_str(output.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_projection_is_opt_in_exact_and_the_default_reply_is_unchanged() {
    for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
        // Outbound and model streams need a deployment fence at startup, which this fixture has no schema for.
        let source = SOURCE
            .replace("  effect managed\n  access http.billingProviderSecretName\n", "  effect none\n")
            .replace("  effect managed\n  access model.assistantSecretName\n", "  effect none\n");
        let facts = load_str(&source, Form::A).unwrap().execution;
        let expected = public_declarations(&facts, wire);
        let server =
            listen_with_extensions(facts, wire, "127.0.0.1:0".parse().unwrap(), aip_test_support::test_database_url!().into(), None).await.unwrap();
        let token = server.keys.issue(1, 30);

        let plain = post(server.address, Some(&token), "{}").await;
        assert_eq!(plain["ok"], true, "{plain}");
        assert!(plain.get("declarations").is_none() && plain.get("runtime").is_none(), "default reply must not grow: {plain}");

        let body = json!({"projection":VERSION}).to_string();
        let full = post(server.address, Some(&token), &body).await;
        assert_eq!(full["ok"], true, "{full}");
        assert_eq!(full["declarations"], expected, "HTTP projection equals the shared projector's value");
        assert_eq!(full["contractFingerprint"], plain["contractFingerprint"]);
        assert_eq!(full["operations"], plain["operations"], "the legacy operations block is untouched");
        // No worker is configured: the runtime block says so rather than claiming the feature.
        assert_eq!(full["runtime"]["configured"]["operation.stream"], false, "{}", full["runtime"]);
        assert_eq!(full["runtime"]["configured"]["security.consent"], false);
        let rendered = full["declarations"].to_string();
        for private in ["hiddenTopic", "private.", "executionDigest", "owner = actor"] {
            assert!(!rendered.contains(private), "{private} leaked over HTTP");
        }

        for bad in [
            json!({"projection":"aip-public-declarations/2"}),
            json!({"projection":VERSION,"extra":true}),
            json!({"projection":1}),
            json!({"compatibility":"aip-operation-compatibility/1"}),
            json!({"extra":true}),
        ] {
            let refused = post(server.address, Some(&token), &bad.to_string()).await;
            assert_eq!(refused["code"], "WIRE.BAD_REQUEST", "{bad} -> {refused}");
            assert!(refused.get("declarations").is_none());
        }
        let anonymous = post(server.address, None, &body).await;
        assert_eq!(anonymous["code"], "WIRE.UNAUTHENTICATED", "{anonymous}");
        assert!(anonymous.get("declarations").is_none());
        server.shutdown().await.unwrap();
    }
}
