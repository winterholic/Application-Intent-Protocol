//! Broker process restart proofs for the formal Kafka/RabbitMQ path (JOB-11).
//!
//! Each test restarts the real broker through an operator-supplied command, because the test harness cannot
//! know how the fixture is hosted (a CI service container, a local container, a VM). The command comes from
//! `AIP_TEST_KAFKA_RESTART_COMMAND` / `AIP_TEST_RABBITMQ_RESTART_COMMAND` and is run with `sh -c`.
//! A restart must not lose a confirmed message, must not re-import a settled source record, and must redeliver
//! a source record whose settlement did not happen before the restart.
#![cfg(feature = "external-brokers")]

use aip_execution::{
    brokers::{
        BrokerConfig, Destination, ImportSource, InboundRoute, KafkaConfig, KafkaSecurity, OutboundRoute, ProviderConfig, RabbitMqConfig, Relay,
        RelayOutcome,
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
use serde_json::{Value, json};
use std::{
    sync::atomic::{AtomicU64, Ordering},
    time::{Duration, Instant},
};
use tokio_postgres::{Client, NoTls};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn variable(name: &str) -> String {
    std::env::var(name).ok().filter(|value| !value.is_empty()).unwrap_or_else(|| panic!("{name} is required"))
}

fn restart_broker(command_variable: &str) {
    let command = variable(command_variable);
    let status = std::process::Command::new("sh").args(["-c", &command]).status().expect("run the broker restart command");
    assert!(status.success(), "broker restart command failed: {status}");
}

struct Fixture {
    client: Client,
    schema: String,
    db: String,
}

impl Fixture {
    async fn new() -> Self {
        let db = aip_test_support::database_url().to_owned();
        let schema = format!("aip_broker_restart_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let client = Self::connect(&db).await;
        client.batch_execute(&format!("CREATE SCHEMA {schema}")).await.unwrap();
        client.batch_execute(&ddl(&schema).unwrap()).await.unwrap();
        Self { client, schema, db }
    }
    async fn connect(db: &str) -> Client {
        let (client, connection) = tokio_postgres::connect(db, NoTls).await.expect("connect disposable CI Postgres");
        tokio::spawn(async move {
            let _ = connection.await;
        });
        client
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
    async fn imported_payloads(&self, queue: &str) -> Vec<Value> {
        self.client
            .query(&format!("SELECT payload FROM {}.aip_messages WHERE queue=$1 ORDER BY created_at", self.schema), &[&queue])
            .await
            .unwrap()
            .iter()
            .map(|row| row.get(0))
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let schema = self.schema.clone();
        let _ =
            std::process::Command::new("psql").args(["-X", "-q", "-d", &self.db, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).status();
    }
}

/// A service reconnects with a fresh `Relay` after a provider error; mirror that with a bounded wait for the broker.
async fn reconnect(config: &BrokerConfig, deadline: Duration) -> Relay {
    let started = Instant::now();
    loop {
        match Relay::connect(config.clone()).await {
            Ok(relay) => return relay,
            Err(error) => {
                assert!(started.elapsed() < deadline, "broker did not come back within {deadline:?}: {error:?}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

async fn publish_until_confirmed(relay: &Relay, fixture: &Fixture, owner: &str, queue: &str, deadline: Duration) -> usize {
    let started = Instant::now();
    let mut retries = 0;
    loop {
        match relay.relay_once(&fixture.client, &fixture.store(), owner, queue, "restart-publisher", 10_000).await.unwrap() {
            RelayOutcome::Published { .. } => return retries,
            RelayOutcome::Empty => {
                assert!(started.elapsed() < deadline, "message never became claimable again");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            RelayOutcome::RetryScheduled { .. } | RelayOutcome::PublishedAfterLeaseExpired { .. } => {
                retries += 1;
                assert!(started.elapsed() < deadline, "publish was not confirmed within {deadline:?}");
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
}

/// Imports until `wanted` is stored. The shared topic can hold records from earlier fixtures, so only tagged rows are judged.
async fn import_until_stored(relay: &mut Relay, fixture: &mut Fixture, owner: &str, queue: &str, wanted: &Value, deadline: Duration) {
    let started = Instant::now();
    while !fixture.imported_payloads(queue).await.contains(wanted) {
        assert!(started.elapsed() < deadline, "source record {wanted} was not imported within {deadline:?}");
        let store = fixture.store();
        if relay.import_once_with_wait(&mut fixture.client, &store, owner, queue, Duration::from_secs(2)).await.is_err() {
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

async fn import_until(relay: &mut Relay, fixture: &mut Fixture, owner: &str, queue: &str, deadline: Duration) {
    let started = Instant::now();
    loop {
        let store = fixture.store();
        match relay.import_once_with_wait(&mut fixture.client, &store, owner, queue, Duration::from_secs(2)).await {
            Ok(true) => return,
            Ok(false) | Err(_) => {
                assert!(started.elapsed() < deadline, "source record was not imported within {deadline:?}");
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        }
    }
}

#[tokio::test]
#[ignore = "requires real Kafka, PostgreSQL and AIP_TEST_KAFKA_RESTART_COMMAND; executed by brokers workflow"]
async fn kafka_broker_restart_keeps_confirmed_publications_and_redelivers_unsettled_imports() {
    let bootstrap = variable("AIP_TEST_KAFKA_BOOTSTRAP");
    let outbound_topic = variable("AIP_TEST_KAFKA_OUT_TOPIC");
    let inbound_topic = variable("AIP_TEST_KAFKA_IN_TOPIC");
    let mut fixture = Fixture::new().await;
    let owner = "restart-owner";
    let config = BrokerConfig {
        providers: vec![ProviderConfig::Kafka(KafkaConfig {
            name: "restart-kafka".into(),
            bootstrap_servers: vec![bootstrap.clone()],
            security: KafkaSecurity::Plaintext { allow_insecure_transport: true },
            timeout_ms: 5_000,
            allow_private_networks: true,
        })],
        outbound: vec![OutboundRoute {
            owner: owner.into(),
            queue: "outgoing".into(),
            destination: Destination::Kafka { provider: "restart-kafka".into(), topic: outbound_topic.clone() },
        }],
        inbound: vec![InboundRoute {
            provider: "restart-kafka".into(),
            source: ImportSource::Kafka {
                topic: inbound_topic.clone(),
                group_id: format!("aip-restart-{}", uuid::Uuid::new_v4()),
                dead_letter_topic: format!("{inbound_topic}-dead"),
            },
            owner: owner.into(),
            queue: "incoming".into(),
            max_deliveries: 3,
            ttl_ms: 60_000,
        }],
    };
    let tag = uuid::Uuid::new_v4().to_string();
    let (before_out, after_out) = (format!("before-{tag}"), format!("after-{tag}"));
    let (settled_in, unsettled_in) = (json!({"source":"kafka-restart","settled":tag}), json!({"source":"kafka-restart","unsettled":tag}));

    let mut relay = reconnect(&config, Duration::from_secs(30)).await;
    fixture.enqueue(owner, "outgoing", &before_out).await;
    assert_eq!(publish_until_confirmed(&relay, &fixture, owner, "outgoing", Duration::from_secs(30)).await, 0);

    let producer: FutureProducer = ClientConfig::new()
        .set("bootstrap.servers", &bootstrap)
        .set("message.timeout.ms", "30000")
        .set("enable.idempotence", "true")
        .create()
        .unwrap();
    let send = |payload: Value| {
        let producer = producer.clone();
        let topic = inbound_topic.clone();
        async move {
            let payload = payload.to_string();
            producer.send(FutureRecord::to(&topic).key("restart-key").payload(&payload), Timeout::After(Duration::from_secs(30))).await.unwrap();
        }
    };
    send(settled_in.clone()).await;
    import_until_stored(&mut relay, &mut fixture, owner, "incoming", &settled_in, Duration::from_secs(60)).await;
    // Produced and confirmed, never imported by the first relay: the offset is not committed.
    send(unsettled_in.clone()).await;

    restart_broker("AIP_TEST_KAFKA_RESTART_COMMAND");
    drop(relay);

    let mut relay = reconnect(&config, Duration::from_secs(120)).await;
    fixture.enqueue(owner, "outgoing", &after_out).await;
    publish_until_confirmed(&relay, &fixture, owner, "outgoing", Duration::from_secs(120)).await;
    import_until_stored(&mut relay, &mut fixture, owner, "incoming", &unsettled_in, Duration::from_secs(120)).await;
    // The settled record must not return after the restart; allow time for a wrongly replayed offset to arrive.
    let store = fixture.store();
    let _ = relay.import_once_with_wait(&mut fixture.client, &store, owner, "incoming", Duration::from_secs(5)).await;
    let rows = fixture.imported_payloads("incoming").await;
    assert_eq!(
        rows.iter().filter(|row| row["settled"] == tag.as_str() || row["unsettled"] == tag.as_str()).count(),
        2,
        "exactly the settled and the redelivered record: {rows:?}"
    );
    assert_eq!(rows.iter().filter(|row| **row == settled_in).count(), 1);
    assert_eq!(rows.iter().filter(|row| **row == unsettled_in).count(), 1);

    let verifier: StreamConsumer = ClientConfig::new()
        .set("bootstrap.servers", &bootstrap)
        .set("group.id", format!("verify-{}", uuid::Uuid::new_v4()))
        .set("enable.auto.commit", "false")
        .set("auto.offset.reset", "earliest")
        .set("allow.auto.create.topics", "false")
        .create()
        .unwrap();
    verifier.subscribe(&[&outbound_topic]).unwrap();
    let (mut before_seen, mut after_seen) = (0, 0);
    let started = Instant::now();
    while after_seen == 0 && started.elapsed() < Duration::from_secs(60) {
        let Ok(Ok(record)) = tokio::time::timeout(Duration::from_secs(5), verifier.recv()).await else { continue };
        let Some(payload) = record.payload() else { continue };
        let envelope: Value = serde_json::from_slice(payload).unwrap();
        if envelope["payload"]["sample"] == before_out.as_str() {
            before_seen += 1;
        }
        if envelope["payload"]["sample"] == after_out.as_str() {
            after_seen += 1;
        }
    }
    // Drain the remainder briefly so a duplicate of the pre-restart record would be noticed.
    while let Ok(Ok(record)) = tokio::time::timeout(Duration::from_secs(3), verifier.recv()).await {
        let envelope: Value = serde_json::from_slice(record.payload().unwrap_or(b"null")).unwrap_or(Value::Null);
        before_seen += usize::from(envelope["payload"]["sample"] == before_out.as_str());
        after_seen += usize::from(envelope["payload"]["sample"] == after_out.as_str());
    }
    assert_eq!(before_seen, 1, "a publication confirmed before the restart survives it exactly once");
    assert!(after_seen >= 1, "the publication made after the restart is confirmed and present (at-least-once)");
    let states: Vec<String> = fixture
        .client
        .query(&format!("SELECT state FROM {}.aip_messages WHERE queue='outgoing'", fixture.schema), &[])
        .await
        .unwrap()
        .iter()
        .map(|row| row.get(0))
        .collect();
    assert_eq!(states, vec!["ACKED".to_owned(); 2], "both outbound rows are acknowledged only after a confirmed publish");
}

#[tokio::test]
#[ignore = "requires real RabbitMQ, PostgreSQL and AIP_TEST_RABBITMQ_RESTART_COMMAND; executed by brokers workflow"]
async fn rabbitmq_broker_restart_keeps_confirmed_publications_and_redelivers_unsettled_imports() {
    use lapin::{
        BasicProperties, Connection, ConnectionProperties,
        options::{BasicAckOptions, BasicGetOptions, BasicPublishOptions, QueueDeclareOptions},
        types::FieldTable,
    };
    let uri = variable("AIP_TEST_RABBITMQ_URI");
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let (outbound_queue, inbound_queue) = (format!("aip-restart-out-{suffix}"), format!("aip-restart-in-{suffix}"));
    let declare = |channel: lapin::Channel| {
        let queues = [outbound_queue.clone(), inbound_queue.clone()];
        async move {
            for queue in queues {
                channel
                    .queue_declare(queue.into(), QueueDeclareOptions { durable: true, ..QueueDeclareOptions::default() }, FieldTable::default())
                    .await
                    .unwrap();
            }
        }
    };
    let setup = Connection::connect(&uri, ConnectionProperties::default()).await.unwrap();
    let channel = setup.create_channel().await.unwrap();
    declare(channel.clone()).await;

    let mut fixture = Fixture::new().await;
    let owner = "restart-owner";
    let config = BrokerConfig {
        providers: vec![ProviderConfig::RabbitMq(RabbitMqConfig {
            name: "restart-rabbit".into(),
            uri: uri.clone(),
            timeout_ms: 5_000,
            allow_private_networks: true,
            allow_insecure_transport: true,
        })],
        outbound: vec![OutboundRoute {
            owner: owner.into(),
            queue: "outgoing".into(),
            destination: Destination::RabbitMq { provider: "restart-rabbit".into(), exchange: String::new(), routing_key: outbound_queue.clone() },
        }],
        inbound: vec![InboundRoute {
            provider: "restart-rabbit".into(),
            source: ImportSource::RabbitMq {
                queue_name: inbound_queue.clone(),
                dead_letter_exchange: String::new(),
                dead_letter_routing_key: outbound_queue.clone(),
            },
            owner: owner.into(),
            queue: "incoming".into(),
            max_deliveries: 3,
            ttl_ms: 60_000,
        }],
    };
    let (before_out, after_out) = (format!("before-{suffix}"), format!("after-{suffix}"));
    let (settled_in, unsettled_in) = (json!({"source":"rabbit-restart","settled":suffix}), json!({"source":"rabbit-restart","unsettled":suffix}));
    let inbound = |channel: lapin::Channel, queue: String, id: String, payload: Value| async move {
        channel
            .basic_publish(
                String::new().into(),
                queue.into(),
                BasicPublishOptions::default(),
                payload.to_string().as_bytes(),
                BasicProperties::default().with_message_id(id.into()).with_delivery_mode(2),
            )
            .await
            .unwrap()
            .await
            .unwrap();
    };

    let mut relay = reconnect(&config, Duration::from_secs(30)).await;
    fixture.enqueue(owner, "outgoing", &before_out).await;
    assert_eq!(publish_until_confirmed(&relay, &fixture, owner, "outgoing", Duration::from_secs(30)).await, 0);
    inbound(channel.clone(), inbound_queue.clone(), format!("settled-{suffix}"), settled_in.clone()).await;
    import_until(&mut relay, &mut fixture, owner, "incoming", Duration::from_secs(30)).await;
    // The consumer holds this delivery (prefetch) unacknowledged, or has not yet received it, when the broker stops.
    inbound(channel.clone(), inbound_queue.clone(), format!("unsettled-{suffix}"), unsettled_in.clone()).await;

    restart_broker("AIP_TEST_RABBITMQ_RESTART_COMMAND");
    drop(relay);
    drop(channel);
    drop(setup);

    let mut relay = reconnect(&config, Duration::from_secs(120)).await;
    let setup = Connection::connect(&uri, ConnectionProperties::default()).await.unwrap();
    let channel = setup.create_channel().await.unwrap();
    declare(channel.clone()).await;
    fixture.enqueue(owner, "outgoing", &after_out).await;
    publish_until_confirmed(&relay, &fixture, owner, "outgoing", Duration::from_secs(120)).await;
    import_until(&mut relay, &mut fixture, owner, "incoming", Duration::from_secs(120)).await;
    let store = fixture.store();
    let _ = relay.import_once_with_wait(&mut fixture.client, &store, owner, "incoming", Duration::from_secs(3)).await;
    let rows = fixture.imported_payloads("incoming").await;
    assert_eq!(rows.len(), 2, "exactly the settled and the redelivered record: {rows:?}");
    assert_eq!(rows.iter().filter(|row| **row == settled_in).count(), 1);
    assert_eq!(rows.iter().filter(|row| **row == unsettled_in).count(), 1);

    let mut seen = Vec::new();
    while let Some(delivery) = channel.basic_get(outbound_queue.clone().into(), BasicGetOptions::default()).await.unwrap() {
        let envelope: Value = serde_json::from_slice(&delivery.data).unwrap();
        seen.push(envelope["payload"]["sample"].as_str().unwrap().to_owned());
        delivery.ack(BasicAckOptions::default()).await.unwrap();
    }
    seen.sort();
    let mut expected = vec![before_out, after_out];
    expected.sort();
    assert_eq!(seen, expected, "the persistent publication confirmed before the restart and the one after it are both queued exactly once");
    for queue in [&outbound_queue, &inbound_queue] {
        channel.queue_delete(queue.clone().into(), lapin::options::QueueDeleteOptions::default()).await.unwrap();
    }
}
