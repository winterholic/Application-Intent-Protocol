//! FINAL-01 step 3: `/capabilities` reports `canonicalContractFingerprint` (64 lowercase hex) next to the unchanged `contractFingerprint`.
//! The pinned member keeps its legacy value and meaning; the canonical one is the same value `aip service catalog --canonical` prints for
//! the scope the server pinned. Nothing reads it for admission.
use serde_json::Value;
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::{canonical, compatibility::Scope};
use spike_v6_transport::server::listen_with_extensions;
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

async fn capabilities(address: std::net::SocketAddr, token: &str) -> Value {
    let mut stream = TcpStream::connect(address).await.unwrap();
    let body = "{}";
    stream
        .write_all(
            format!(
                "POST /capabilities HTTP/1.1\r\nhost: localhost\r\nauthorization: Bearer {token}\r\ncontent-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut output = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut output)).await.unwrap().unwrap();
    serde_json::from_str(String::from_utf8(output).unwrap().split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn capabilities_adds_the_canonical_fingerprint_without_changing_the_pinned_one() {
    for wire in [IdWire::SafeNumber, IdWire::DecimalString] {
        let facts = load_str(include_str!("fixtures/operations.aip"), Form::A).unwrap().execution;
        let server = listen_with_extensions(facts.clone(), wire, "127.0.0.1:0".parse().unwrap(), aip_test_support::test_database_url!().into(), None)
            .await
            .unwrap();
        let token = server.keys.issue(1, 30);
        let catalog = capabilities(server.address, &token).await;
        assert_eq!(catalog["ok"], true, "{catalog}");

        let pinned = catalog["contractFingerprint"].as_str().expect("the pinned fingerprint is still reported");
        let canonical_served = catalog["canonicalContractFingerprint"].as_str().expect("the canonical fingerprint is reported");
        assert_eq!(canonical_served.len(), 64, "{catalog}");
        assert!(canonical_served.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)), "{catalog}");
        assert_ne!(canonical_served, pinned, "the canonical value is a different identity, not a copy of the pinned one");

        // The pinned member is exactly one of the three legacy scopes, unchanged, and the canonical one is that scope's canonical value.
        let scope = [Scope::Apply, Scope::Extensions, Scope::AllExtensions]
            .into_iter()
            .find(|scope| scope.fingerprint(&facts, wire) == pinned)
            .expect("pinned fingerprint is a legacy scope value");
        assert_eq!(canonical_served, canonical::fingerprint(&facts, wire, scope), "{catalog}");
        server.shutdown().await.unwrap();
    }
}
