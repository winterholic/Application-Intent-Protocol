//! JOB-11: authenticated and encrypted broker connections against disposable brokers. Kafka listens only with SASL_SSL (SCRAM-SHA-512
//! and PLAIN, certificate signed by a throwaway CA); RabbitMQ listens only with TLS. The product config must connect with the right
//! credentials and CA, and must refuse (never fall back to plaintext or skip verification) with a wrong password, an untrusted CA or
//! no CA at all. A consumer group also hands its partition over when a member joins and when one leaves.
//!
//! Environment (see `.github/workflows/brokers.yml`, step "Verify SASL_SSL Kafka and TLS RabbitMQ"):
//! `AIP_TEST_KAFKA_TLS_BOOTSTRAP`, `AIP_TEST_KAFKA_TLS_CA`, `AIP_TEST_KAFKA_TLS_OTHER_CA`, `AIP_TEST_KAFKA_SCRAM_USER`/`_PASSWORD`,
//! `AIP_TEST_KAFKA_PLAIN_USER`/`_PASSWORD`, topics `AIP_TEST_KAFKA_TLS_OUT_TOPIC`, `AIP_TEST_KAFKA_TLS_IN_TOPIC`; and
//! `AIP_TEST_RABBITMQ_TLS_URI` (amqps, signed by the same throwaway CA). RabbitMQ trust comes from the platform store, so the
//! positive RabbitMQ test only runs when `AIP_TEST_RABBITMQ_TLS_TRUSTED=1` says the CA was installed there (Linux: `SSL_CERT_FILE`).
#![cfg(feature = "external-brokers")]

use aip_execution::{
    brokers::{
        BrokerConfig, Destination, ImportSource, InboundRoute, KafkaConfig, KafkaSecurity, OutboundRoute, ProviderConfig, RabbitMqConfig, Relay,
        RelayError, RelayOutcome,
    },
    messages::{MessageStore, NewMessage, ddl},
};
use rdkafka::{
    ClientConfig,
    consumer::{Consumer, StreamConsumer},
    message::Message,
    producer::{FutureProducer, FutureRecord},
    util::Timeout,
};
use serde_json::json;
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};
use tokio_postgres::{Client, NoTls};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn variable(name: &str) -> String {
    std::env::var(name).ok().filter(|value| !value.is_empty()).unwrap_or_else(|| panic!("{name} is required; see the file header"))
}

struct Fixture {
    client: Client,
    schema: String,
    db: String,
}

impl Fixture {
    async fn new() -> Self {
        let db = aip_test_support::database_url().to_owned();
        let schema = format!("aip_broker_tls_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let (client, connection) = tokio_postgres::connect(&db, NoTls).await.expect("connect disposable CI Postgres");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
        Self { client, schema, db }
    }
    fn store(&self) -> MessageStore {
        MessageStore::new(&self.schema).unwrap()
    }
    async fn enqueue(&self, owner: &str, queue: &str, key: &str) {
        self.store()
            .enqueue(
                &self.client,
                NewMessage {
                    owner: owner.into(),
                    queue: queue.into(),
                    key: key.into(),
                    payload: json!({"sample": key}),
                    max_deliveries: 3,
                    ttl_ms: 60_000,
                    delay_ms: 0,
                },
            )
            .await
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let schema = self.schema.clone();
        let _ =
            std::process::Command::new("psql").args(["-X", "-q", "-d", &self.db, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).status();
    }
}

struct Kafka {
    bootstrap: String,
    ca: String,
    other_ca: String,
    out_topic: String,
    in_topic: String,
}

impl Kafka {
    fn from_env() -> Self {
        Self {
            bootstrap: variable("AIP_TEST_KAFKA_TLS_BOOTSTRAP"),
            ca: variable("AIP_TEST_KAFKA_TLS_CA"),
            other_ca: variable("AIP_TEST_KAFKA_TLS_OTHER_CA"),
            out_topic: variable("AIP_TEST_KAFKA_TLS_OUT_TOPIC"),
            in_topic: variable("AIP_TEST_KAFKA_TLS_IN_TOPIC"),
        }
    }
    fn scram(&self, password: Option<&str>, ca: Option<&str>) -> KafkaSecurity {
        KafkaSecurity::SaslTls {
            mechanism: "SCRAM-SHA-512".into(),
            username: variable("AIP_TEST_KAFKA_SCRAM_USER"),
            password: password.map_or_else(|| variable("AIP_TEST_KAFKA_SCRAM_PASSWORD"), str::to_owned),
            ca_location: ca.map(str::to_owned),
        }
    }
    fn plain(&self) -> KafkaSecurity {
        KafkaSecurity::SaslTls {
            mechanism: "PLAIN".into(),
            username: variable("AIP_TEST_KAFKA_PLAIN_USER"),
            password: variable("AIP_TEST_KAFKA_PLAIN_PASSWORD"),
            ca_location: Some(self.ca.clone()),
        }
    }
    fn config(&self, owner: &str, group: &str, security: KafkaSecurity) -> BrokerConfig {
        BrokerConfig {
            providers: vec![ProviderConfig::Kafka(KafkaConfig {
                name: "tls-kafka".into(),
                bootstrap_servers: vec![self.bootstrap.clone()],
                security,
                timeout_ms: 5_000,
                allow_private_networks: true,
            })],
            outbound: vec![OutboundRoute {
                owner: owner.into(),
                queue: "outgoing".into(),
                destination: Destination::Kafka { provider: "tls-kafka".into(), topic: self.out_topic.clone() },
            }],
            inbound: vec![InboundRoute {
                provider: "tls-kafka".into(),
                source: ImportSource::Kafka {
                    topic: self.in_topic.clone(),
                    group_id: group.into(),
                    dead_letter_topic: format!("{}-dead", self.in_topic),
                },
                owner: owner.into(),
                queue: "incoming".into(),
                max_deliveries: 3,
                ttl_ms: 60_000,
            }],
        }
    }
    /// A client config that authenticates exactly like the product does, for the test's own producer and consumers.
    fn client(&self, security: &KafkaSecurity) -> ClientConfig {
        let KafkaSecurity::SaslTls { mechanism, username, password, ca_location } = security else { unreachable!("SASL_SSL fixture") };
        let mut config = ClientConfig::new();
        config
            .set("bootstrap.servers", &self.bootstrap)
            .set("security.protocol", "sasl_ssl")
            .set("sasl.mechanisms", mechanism)
            .set("sasl.username", username)
            .set("sasl.password", password)
            .set("ssl.ca.location", ca_location.as_deref().unwrap_or(&self.ca))
            .set("socket.timeout.ms", "5000");
        config
    }
}

#[tokio::test]
#[ignore = "requires the SASL_SSL Kafka fixture; executed by the brokers workflow"]
async fn kafka_sasl_tls_round_trips_with_scram_and_plain_and_refuses_bad_credentials_or_trust() {
    let kafka = Kafka::from_env();
    let mut fixture = Fixture::new().await;
    let owner = "broker-tls-owner";
    let store = fixture.store();

    for (label, security) in [("SCRAM-SHA-512", kafka.scram(None, Some(&kafka.ca))), ("PLAIN", kafka.plain())] {
        let group = format!("aip-tls-{}", uuid::Uuid::new_v4());
        let mut relay = Relay::connect(kafka.config(owner, &group, security.clone())).await.unwrap_or_else(|e| panic!("{label}: connect: {e:?}"));

        // Outbound: confirmed by the broker over TLS, visible to an independently authenticated consumer.
        let key = format!("out-{label}-{}", uuid::Uuid::new_v4());
        fixture.enqueue(owner, "outgoing", &key).await;
        let outcome = relay.relay_once(&fixture.client, &store, owner, "outgoing", "tls-publisher", 10_000).await.unwrap();
        assert!(matches!(outcome, RelayOutcome::Published { .. }), "{label}: {outcome:?}");
        let mut verify = kafka.client(&security);
        verify.set("group.id", format!("verify-{}", uuid::Uuid::new_v4())).set("auto.offset.reset", "earliest").set("enable.auto.commit", "false");
        let consumer: StreamConsumer = verify.create().unwrap();
        consumer.subscribe(&[&kafka.out_topic]).unwrap();
        let mut seen = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        while !seen && tokio::time::Instant::now() < deadline {
            if let Ok(Ok(record)) = tokio::time::timeout(Duration::from_secs(3), consumer.recv()).await {
                let envelope: serde_json::Value = serde_json::from_slice(record.payload().unwrap()).unwrap();
                seen = envelope["payload"]["sample"] == key;
            }
        }
        assert!(seen, "{label}: the confirmed record is on the broker");

        // Inbound: a record produced over SASL_SSL is imported once.
        let producer: FutureProducer = kafka.client(&security).create().unwrap();
        let unique = uuid::Uuid::new_v4().to_string();
        let body = json!({"source":"tls-ci","unique":unique}).to_string();
        producer.send(FutureRecord::to(&kafka.in_topic).key("external").payload(&body), Timeout::After(Duration::from_secs(5))).await.unwrap();
        // The topic is shared with other runs and a new group starts at the beginning, so drain until this run's record has arrived.
        let mut imported = false;
        for _ in 0..200 {
            let _ = relay.import_once(&mut fixture.client, &store, owner, "incoming").await.unwrap();
            if imported_count(&fixture, &unique).await == 1 {
                imported = true;
                break;
            }
        }
        assert!(imported, "{label}: inbound import over SASL_SSL");
    }

    // Refusals. Each must fail at connect (the provider is not usable) and publish nothing.
    let group = format!("aip-tls-{}", uuid::Uuid::new_v4());
    let attempts = [
        ("wrong password", kafka.scram(Some("not-the-password"), Some(&kafka.ca))),
        ("CA that did not sign the broker", kafka.scram(None, Some(&kafka.other_ca))),
        ("system roots only", kafka.scram(None, None)),
    ];
    let before = fixture.client.query_one(&format!("SELECT count(*) FROM {}.aip_messages", fixture.schema), &[]).await.unwrap().get::<_, i64>(0);
    for (label, security) in attempts {
        let started = std::time::Instant::now();
        let refused = Relay::connect(kafka.config(owner, &group, security)).await;
        assert!(refused.is_err(), "{label}: the connection must be refused");
        assert!(started.elapsed() < Duration::from_secs(30), "{label}: refusal stays bounded: {:?}", started.elapsed());
    }
    let after = fixture.client.query_one(&format!("SELECT count(*) FROM {}.aip_messages", fixture.schema), &[]).await.unwrap().get::<_, i64>(0);
    assert_eq!(before, after, "a refused provider touches no message");
}

async fn imported_count(fixture: &Fixture, tag: &str) -> i64 {
    let sql = format!("SELECT count(*) FROM {}.aip_messages WHERE queue='incoming' AND payload->>'unique'=$1", fixture.schema);
    fixture.client.query_one(&sql, &[&tag]).await.unwrap().get::<_, i64>(0)
}

#[tokio::test]
#[ignore = "requires the SASL_SSL Kafka fixture; executed by the brokers workflow"]
async fn kafka_consumer_group_hands_its_partition_over_when_a_member_joins_and_leaves() {
    let kafka = Kafka::from_env();
    let mut fixture = Fixture::new().await;
    let owner = "broker-tls-rebalance";
    let store = fixture.store();
    let security = kafka.scram(None, Some(&kafka.ca));
    let group = format!("aip-rebalance-{}", uuid::Uuid::new_v4());
    let producer: FutureProducer = kafka.client(&security).create().unwrap();
    let send = |tag: String| {
        let producer = producer.clone();
        let topic = kafka.in_topic.clone();
        async move {
            let body = json!({"source":"rebalance","unique":tag}).to_string();
            producer.send(FutureRecord::to(&topic).key("rebalance").payload(&body), Timeout::After(Duration::from_secs(5))).await.unwrap();
        }
    };
    let mut first = Relay::connect(kafka.config(owner, &group, security.clone())).await.expect("first member");
    let tag = format!("one-{}", uuid::Uuid::new_v4());
    send(tag.clone()).await;
    let mut imported = false;
    for _ in 0..200 {
        let _ = first.import_once(&mut fixture.client, &store, owner, "incoming").await.unwrap();
        if imported_count(&fixture, &tag).await == 1 {
            imported = true;
            break;
        }
    }
    assert!(imported, "the only member owns the partition");
    assert_eq!(imported_count(&fixture, &tag).await, 1);

    // A second member joins the same group: the single partition is owned by exactly one of them afterwards, and nothing is imported twice
    // or lost while the assignment moves.
    let mut second_client = {
        let (client, connection) = tokio_postgres::connect(&fixture.db, NoTls).await.unwrap();
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client
    };
    let mut second = Relay::connect(kafka.config(owner, &group, security.clone())).await.expect("second member");
    let tags: Vec<String> = (0..3).map(|n| format!("joined-{n}-{}", uuid::Uuid::new_v4())).collect();
    for tag in &tags {
        send(tag.clone()).await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    loop {
        let _ = first.import_once_with_wait(&mut fixture.client, &store, owner, "incoming", Duration::from_millis(50)).await;
        let _ = second.import_once_with_wait(&mut second_client, &store, owner, "incoming", Duration::from_millis(50)).await;
        let mut all = true;
        for tag in &tags {
            all &= imported_count(&fixture, &tag).await >= 1;
        }
        if all {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "records stayed unimported while the group rebalanced");
    }
    for tag in &tags {
        assert_eq!(imported_count(&fixture, &tag).await, 1, "{tag}: a rebalance must not import a record twice");
    }

    // The member that is polling leaves; the remaining one takes the partition over and keeps importing.
    drop(second);
    let tag = format!("left-{}", uuid::Uuid::new_v4());
    send(tag.clone()).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    while imported_count(&fixture, &tag).await == 0 {
        let _ = first.import_once_with_wait(&mut fixture.client, &store, owner, "incoming", Duration::from_millis(100)).await;
        assert!(tokio::time::Instant::now() < deadline, "the remaining member did not take the partition over");
    }
    assert_eq!(imported_count(&fixture, &tag).await, 1);
}

fn rabbit_config(uri: &str, owner: &str, in_queue: &str, out_queue: &str) -> BrokerConfig {
    BrokerConfig {
        providers: vec![ProviderConfig::RabbitMq(RabbitMqConfig {
            name: "tls-rabbit".into(),
            uri: uri.into(),
            timeout_ms: 5_000,
            allow_private_networks: true,
            // TLS is the point: plaintext stays refused.
            allow_insecure_transport: false,
        })],
        outbound: vec![OutboundRoute {
            owner: owner.into(),
            queue: "outgoing".into(),
            destination: Destination::RabbitMq { provider: "tls-rabbit".into(), exchange: String::new(), routing_key: out_queue.into() },
        }],
        inbound: vec![InboundRoute {
            provider: "tls-rabbit".into(),
            source: ImportSource::RabbitMq {
                queue_name: in_queue.into(),
                dead_letter_exchange: String::new(),
                dead_letter_routing_key: out_queue.into(),
            },
            owner: owner.into(),
            queue: "incoming".into(),
            max_deliveries: 3,
            ttl_ms: 60_000,
        }],
    }
}

#[tokio::test]
#[ignore = "requires the TLS RabbitMQ fixture; executed by the brokers workflow"]
async fn rabbitmq_tls_refuses_a_server_certificate_the_platform_does_not_trust_and_plaintext_downgrade() {
    if std::env::var("AIP_TEST_RABBITMQ_TLS_TRUSTED").is_ok_and(|v| v == "1") {
        eprintln!("the fixture CA is trusted on this host; the refusal test applies only where it is not");
        return;
    }
    let uri = variable("AIP_TEST_RABBITMQ_TLS_URI");
    let refused = Relay::connect(rabbit_config(&uri, "owner", "tls-refused-in", "tls-refused-out")).await;
    assert!(refused.is_err(), "an untrusted server certificate must be refused, never skipped");
    // The same endpoint spelled as plaintext is refused by validation before any connection: it never downgrades.
    let plaintext = uri.replacen("amqps://", "amqp://", 1);
    assert_eq!(
        Relay::connect(rabbit_config(&plaintext, "owner", "tls-refused-in", "tls-refused-out")).await.err(),
        Some(RelayError::InvalidConfiguration)
    );
}

#[tokio::test]
#[ignore = "requires the TLS RabbitMQ fixture and its CA in the platform store; executed by the brokers workflow"]
async fn rabbitmq_tls_round_trips_when_the_ca_is_trusted() {
    if !std::env::var("AIP_TEST_RABBITMQ_TLS_TRUSTED").is_ok_and(|v| v == "1") {
        eprintln!("skipped: AIP_TEST_RABBITMQ_TLS_TRUSTED=1 states the fixture CA is in the platform trust store");
        return;
    }
    use lapin::{
        BasicProperties, Connection, ConnectionProperties,
        options::{BasicGetOptions, QueueDeclareOptions},
        types::FieldTable,
    };
    let uri = variable("AIP_TEST_RABBITMQ_TLS_URI");
    let (in_queue, out_queue) = ("aip-tls-in", "aip-tls-out");
    let setup = Connection::connect(&uri, ConnectionProperties::default()).await.expect("TLS connection with the trusted CA");
    let channel = setup.create_channel().await.unwrap();
    for queue in [in_queue, out_queue] {
        channel
            .queue_declare(queue.into(), QueueDeclareOptions { durable: true, ..QueueDeclareOptions::default() }, FieldTable::default())
            .await
            .unwrap();
    }
    let mut fixture = Fixture::new().await;
    let owner = "broker-tls-owner";
    let store = fixture.store();
    let mut relay = Relay::connect(rabbit_config(&uri, owner, in_queue, out_queue)).await.expect("amqps relay");
    let key = format!("out-{}", uuid::Uuid::new_v4());
    fixture.enqueue(owner, "outgoing", &key).await;
    let outcome = relay.relay_once(&fixture.client, &store, owner, "outgoing", "tls-publisher", 10_000).await.unwrap();
    assert!(matches!(outcome, RelayOutcome::Published { .. }), "{outcome:?}");
    let delivery = channel.basic_get(out_queue.into(), BasicGetOptions::default()).await.unwrap().expect("published message");
    let envelope: serde_json::Value = serde_json::from_slice(&delivery.data).unwrap();
    assert_eq!(envelope["payload"]["sample"], key);
    delivery.ack(lapin::options::BasicAckOptions::default()).await.unwrap();
    let incoming = json!({"source":"rabbit-tls","unique":uuid::Uuid::new_v4().to_string()}).to_string();
    channel
        .basic_publish(
            String::new().into(),
            in_queue.into(),
            lapin::options::BasicPublishOptions::default(),
            incoming.as_bytes(),
            BasicProperties::default().with_message_id(format!("tls-{}", uuid::Uuid::new_v4()).into()),
        )
        .await
        .unwrap()
        .await
        .unwrap();
    assert!(relay.import_once(&mut fixture.client, &store, owner, "incoming").await.unwrap());
}
