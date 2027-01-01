//! Live MySQL 8.4 tests of the managed stores a job reaches through `ctx`: event streams, messages and files.
//! Each test owns its schemas and runs in its own process (the service keeps one process-wide schema), so run them with
//! `--ignored --exact` one at a time, like the other live `mysql_jobs` tests.
use super::*;
use aip_migrate::mysql_driver::mysql_async::Conn;

struct Dir(std::path::PathBuf);
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn grant(actor: i64) -> DurablePrincipal {
    DurablePrincipal { issuer: "https://test.example".into(), subject: format!("user-{actor}"), actor_id: actor, issued_at: 1, min_iat: 0 }
}

const PREAMBLE: &str = r#"
resource Member { fields { id: Id } }
actor Member
resource Video {
 fields { id: Id; owner: Member; views: Int(0..100) default database }
 rows read when true
 transition increment { from views < 100; allow owner = actor; to views = views + 1 }
 expose apply increment { target id; bulk maxRows 1 }
 expose read { select id, views; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
"#;

pub(super) struct Fixture {
    pub setup: Conn,
    pub driver: MysqlDriver,
    pub runtime: Arc<MysqlJobs>,
    pub meta: String,
    _dir: Dir,
}

impl Fixture {
    /// A run-owned fixture: its schemas, a DML-only runtime account, one principal (actor 1) and a worker bundle.
    pub(super) async fn start(tag: &str, access: &str) -> Self {
        Self::start_with(tag, access, |_| {}).await
    }

    /// Like `start`, with the infrastructure the service would be configured with.
    pub(super) async fn start_with(tag: &str, access: &str, configure: impl FnOnce(&mut spike_v6_transport::infrastructure::Infrastructure)) -> Self {
        Self::start_full(tag, access, "", false, configure).await
    }

    /// Like `start_with`, with more of the contract appended after the one job the fixture always declares.
    pub(super) async fn start_full(
        tag: &str,
        access: &str,
        extra_definition: &str,
        file_uploads: bool,
        configure: impl FnOnce(&mut spike_v6_transport::infrastructure::Infrastructure),
    ) -> Self {
        let (meta, source) = (format!("aip_t_{tag}"), format!("aip_t_{tag}_src"));
        let url = std::env::var("AIP_TEST_MYSQL_URL").unwrap();
        aip_test_support::validate_mysql_admin_url(&url).unwrap();
        let admin = MysqlDriver::connect(&url).await.unwrap();
        let mut setup = admin.pool().get_conn().await.unwrap();
        for schema in [&meta, &source] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{source}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{source}`.member(id BIGINT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        setup
            .query_drop(format!(
                "CREATE TABLE `{source}`.video(id BIGINT PRIMARY KEY,owner_id BIGINT NOT NULL,views BIGINT NOT NULL DEFAULT 0,\
                 FOREIGN KEY(owner_id) REFERENCES `{source}`.member(id)) ENGINE=InnoDB"
            ))
            .await
            .unwrap();
        setup.query_drop(format!("INSERT INTO `{source}`.member VALUES(1)")).await.unwrap();
        setup.query_drop(format!("INSERT INTO `{source}`.video VALUES(10,1,0)")).await.unwrap();
        let definition = format!(
            "{PREAMBLE}operation job storeJob {{\n input {{ id: Video.Id }}\n output {{ count: Int }}\n allow actor != null\n access {access}\n effect managed\n deadline 5s\n implementation \"worker.jobView\"\n}}\n{extra_definition}"
        );
        let facts = spike_v1_fixture::load_str(&definition, spike_v1_fixture::Form::A).unwrap().execution;
        sqlgen::try_set_schema(&meta).unwrap();
        let digest = spike_v1_fixture::digest(&facts);
        let fingerprint = admin.ensure_meta_schema_bootstrap(&meta, &source, &digest).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.member AS SELECT * FROM `{source}`.member")).await.unwrap();
        setup.query_drop(format!("CREATE VIEW `{meta}`.video AS SELECT * FROM `{source}`.video")).await.unwrap();
        setup
            .query_drop(format!("INSERT INTO `{meta}`.aip_principals(issuer,subject,actor_id) VALUES('https://test.example','user-1',1)"))
            .await
            .unwrap();
        let account = format!("aip_t_{tag}_rt");
        setup.query_drop(format!("DROP USER IF EXISTS '{account}'@'%'")).await.unwrap();
        setup.query_drop(format!("CREATE USER '{account}'@'%' IDENTIFIED BY 'store_test_only'")).await.unwrap();
        for schema in [&source, &meta] {
            setup.query_drop(format!("GRANT SELECT,INSERT,UPDATE,DELETE,CREATE TEMPORARY TABLES ON `{schema}`.* TO '{account}'@'%'")).await.unwrap();
        }
        let endpoint = url.split_once('@').unwrap().1.split('/').next().unwrap();
        let driver = MysqlDriver::from_url(&format!("mysql://{account}:store_test_only@{endpoint}/{source}")).unwrap();
        let fence = MysqlDeploymentFence::from_fingerprint(&meta, &source, &digest, &fingerprint).unwrap();
        let backend = Arc::new(MysqlBackend::new(driver.clone(), fence.clone()));
        let dir = Dir(std::env::temp_dir().join(format!("aip-jobs-store-{tag}-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        std::fs::write(dir.0.join("worker.py"), "async def jobView(input, ctx):\n return {'count': 1}\n").unwrap();
        let workers = ReadExtensions { lang: spike_v6_transport::server::WorkerLang::Python, dir: dir.0.clone() };
        let mut infra = spike_v6_transport::infrastructure::Infrastructure::default();
        configure(&mut infra);
        let runtime = Arc::new(
            MysqlJobs::new(driver.clone(), fence, meta.clone(), digest, Arc::new(facts), IdWire::DecimalString, backend, workers, None, &infra)
                .unwrap()
                .with_file_uploads(file_uploads),
        );
        runtime.check_storage().await.unwrap();
        Self { setup, driver, runtime, meta, _dir: dir }
    }

    /// Enqueues a job as actor 1, claims it and returns a host that acts for that lease.
    pub(super) async fn host(&self, capabilities: &[&str]) -> JobHost {
        let accepted =
            self.runtime.handle("/jobs/enqueue", &json!({"operation":"storeJob","input":{"id":"10"},"key":"store job","delayMs":0}), &grant(1)).await;
        assert_eq!(accepted["ok"], true, "{accepted}");
        let store = self.runtime.store().unwrap();
        let mut conn = self.driver.pool().get_conn().await.unwrap();
        let lease = store.claim(&mut conn, "test-dispatcher").await.unwrap().unwrap();
        JobHost {
            runtime: self.runtime.clone(),
            lease,
            grant: grant(1),
            public_id: None,
            prefix: String::new(),
            depth: 0,
            budget: Arc::new(AtomicUsize::new(0)),
            nested_authorizations: Vec::new(),
            capabilities: capabilities.iter().map(|capability| capability.to_string()).collect(),
        }
    }

    pub(super) async fn count(&self, sql: String) -> i64 {
        self.driver.pool().get_conn().await.unwrap().query_first::<i64, _>(sql).await.unwrap().unwrap()
    }

    pub(super) async fn finish(mut self, tag: &str) {
        let account = format!("aip_t_{tag}_rt");
        self.setup.query_drop(format!("DROP USER '{account}'@'%'")).await.unwrap();
        for schema in [self.meta.clone(), format!("{}_src", self.meta)] {
            self.setup.query_drop(format!("DROP DATABASE `{schema}`")).await.unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; event streams through the store, the job host and /events/read"]
async fn mysql_event_streams_publish_once_replay_in_order_and_expire_explicitly() {
    use aip_execution::events::Error as EventError;
    let mut fixture = Fixture::start("job_events", "events.audit, events.other").await;
    let meta = fixture.meta.clone();
    let store = aip_migrate::mysql_events::MysqlEventStore::new(&meta).unwrap();
    let mut conn = fixture.driver.pool().get_conn().await.unwrap();

    // Idempotent publish: the same key and payload converges on one cursor, another payload under the key is a conflict.
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k1", &json!({"n":1})).await.unwrap(), "1");
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k1", &json!({"n":1})).await.unwrap(), "1");
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k1", &json!({"n":2})).await.unwrap_err(), EventError::IdempotencyConflict);
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k2", &json!({"n":2})).await.unwrap(), "2");
    // Streams are scoped by owner and name.
    assert_eq!(store.publish_in(&mut conn, "owner-b", "audit", "k1", &json!({"n":9})).await.unwrap(), "1");
    assert_eq!(store.publish_in(&mut conn, "owner-a", "other", "k1", &json!({"n":9})).await.unwrap(), "1");
    assert_eq!(store.publish_in(&mut conn, "owner-a", "bad stream", "k", &json!({})).await.unwrap_err(), EventError::InvalidEvent);
    let big = json!({"blob":"x".repeat(70_000)});
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "big", &big).await.unwrap_err(), EventError::InvalidEvent);

    // Replay is ordered and bounded; the next cursor resumes where the page ended.
    let page = store.scan(&mut conn, "owner-a", "audit", "0", 1).await.unwrap();
    assert_eq!((page.events.len(), page.next_cursor.as_str(), page.events[0].payload.clone()), (1, "1", json!({"n":1})));
    let page = store.scan(&mut conn, "owner-a", "audit", &page.next_cursor, 10).await.unwrap();
    assert_eq!((page.events.len(), page.next_cursor.as_str(), page.events[0].payload.clone()), (1, "2", json!({"n":2})));
    let page = store.scan(&mut conn, "owner-a", "audit", "2", 10).await.unwrap();
    assert_eq!((page.events.len(), page.next_cursor.as_str()), (0, "2"));
    assert_eq!(store.scan(&mut conn, "owner-a", "audit", "7", 10).await.unwrap_err(), EventError::InvalidEvent, "a cursor beyond the head");
    assert_eq!(store.scan(&mut conn, "owner-a", "missing", "0", 10).await.unwrap().events.len(), 0);

    // The head is the resync point after expiry: per owner and stream, "0" when nothing was published.
    assert_eq!(store.head(&mut conn, "owner-a", "audit").await.unwrap(), "2");
    assert_eq!(store.head(&mut conn, "owner-b", "audit").await.unwrap(), "1");
    assert_eq!(store.head(&mut conn, "owner-c", "audit").await.unwrap(), "0");
    assert_eq!(store.head(&mut conn, "owner-a", "bad stream").await.unwrap_err(), EventError::InvalidEvent);

    // A pruned window is an explicit error, never a silent gap; the idempotency ledger outlives the payloads.
    store.prune(&mut conn, "owner-a", "audit", "1").await.unwrap();
    assert_eq!(store.scan(&mut conn, "owner-a", "audit", "0", 10).await.unwrap_err(), EventError::CursorExpired);
    assert_eq!(store.scan(&mut conn, "owner-a", "audit", "1", 10).await.unwrap().events.len(), 1);
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k1", &json!({"n":1})).await.unwrap(), "1", "a trimmed event still dedupes its key");
    fixture
        .setup
        .query_drop(format!("UPDATE `{meta}`.aip_event_keys SET cursor_value=99 WHERE owner='owner-a' AND stream='audit' AND idempotency_key='k1'"))
        .await
        .unwrap();
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k1", &json!({"n":1})).await.unwrap_err(), EventError::InvalidEvent);
    assert_eq!(store.scan(&mut conn, "owner-a", "audit", "2", 10).await.unwrap().next_cursor, "2");
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k3", &json!({"n":3})).await.unwrap(), "3");
    fixture
        .setup
        .query_drop(format!("UPDATE `{meta}`.aip_event_streams SET retained_from=5 WHERE owner='owner-a' AND stream='audit'"))
        .await
        .unwrap();
    assert_eq!(store.scan(&mut conn, "owner-a", "audit", "2", 10).await.unwrap_err(), EventError::InvalidEvent);
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k3", &json!({"n":3})).await.unwrap_err(), EventError::InvalidEvent);
    assert_eq!(store.publish_in(&mut conn, "owner-a", "audit", "k4", &json!({"n":4})).await.unwrap_err(), EventError::InvalidEvent);
    assert_eq!(store.prune(&mut conn, "owner-a", "audit", "3").await.unwrap_err(), EventError::InvalidEvent);
    let bounds: Option<(i64, i64)> = fixture
        .setup
        .query_first(format!("SELECT head,retained_from FROM `{meta}`.aip_event_streams WHERE owner='owner-a' AND stream='audit'"))
        .await
        .unwrap();
    assert_eq!(bounds, Some((3, 5)));
    fixture
        .setup
        .query_drop(format!("UPDATE `{meta}`.aip_event_streams SET retained_from=2 WHERE owner='owner-a' AND stream='audit'"))
        .await
        .unwrap();
    assert_eq!(store.scan(&mut conn, "owner-a", "audit", "2", 10).await.unwrap().next_cursor, "3");
    drop(conn);

    // The job host publishes in the lease owner's stream and journals the cursor, so a retry sees the same one.
    let mut host = fixture.host(&["events.audit"]).await;
    let publish = json!({"key":"first","payload":{"video":"10"}});
    let first = host.dispatch("events", "audit", &publish).await.unwrap();
    assert_eq!(first, json!({"cursor":"1"}));
    assert_eq!(host.dispatch("events", "audit", &publish).await.unwrap(), first, "the same effect replays its recorded cursor");
    assert_eq!(
        fixture.count(format!("SELECT COUNT(*) FROM `{meta}`.aip_event_log WHERE stream='audit' AND owner<>'owner-a' AND owner<>'owner-b'")).await,
        1
    );
    assert_eq!(host.dispatch("events", "audit", &json!({"key":"first","payload":{"video":"11"}})).await.unwrap_err(), "WIRE.IDEMPOTENCY_MISMATCH");
    let second = host.dispatch("events", "audit", &json!({"key":"second","payload":{"video":"11"}})).await.unwrap();
    assert_eq!(second, json!({"cursor":"2"}));
    assert_eq!(host.dispatch("events", "other", &publish).await.unwrap_err(), "WIRE.ACCESS_NOT_DECLARED");
    assert_eq!(host.dispatch("events", "audit", &json!({"payload":{}})).await.unwrap_err(), "WIRE.BAD_REQUEST");
    assert_eq!(
        host.dispatch("events", "audit", &json!({"key":"huge","payload":{"blob":"x".repeat(70_000)}})).await.unwrap_err(),
        "WIRE.EVENT_INVALID"
    );

    // A client reads its own stream through the product route (owner scoping itself is covered by the store assertions above).
    let read = |actor: i64, stream: &str, after: &str| {
        let runtime = fixture.runtime.clone();
        let body = json!({"stream":stream,"after":after,"limit":10});
        async move { runtime.handle("/events/read", &body, &grant(actor)).await }
    };
    let mine = read(1, "audit", "0").await;
    assert_eq!(mine["ok"], true, "{mine}");
    assert_eq!(
        (mine["events"][0]["payload"].clone(), mine["events"][1]["payload"].clone(), mine["cursor"].clone()),
        (json!({"video":"10"}), json!({"video":"11"}), json!("2"))
    );
    assert_eq!(read(1, "ghost", "0").await["code"], "WIRE.NOT_EXPOSED", "only a stream a job declares is readable");
    assert_eq!(read(1, "audit", "x").await["code"], "WIRE.BAD_VALUE");
    assert_eq!(fixture.runtime.handle("/events/read", &json!({"stream":"audit"}), &grant(1)).await["code"], "WIRE.BAD_REQUEST");
    let head = |actor: i64, body: serde_json::Value| {
        let runtime = fixture.runtime.clone();
        async move { runtime.handle("/events/head", &body, &grant(actor)).await }
    };
    assert_eq!(head(1, json!({"stream":"audit"})).await["cursor"], "2", "head of the caller's own stream");
    assert_eq!(head(1, json!({"stream":"ghost"})).await["code"], "WIRE.NOT_EXPOSED");
    assert_eq!(head(1, json!({"stream":"audit","after":"0"})).await["code"], "WIRE.BAD_REQUEST");

    // The lease is checked when the event is written: a recovered attempt cannot be written by the old one.
    fixture.setup.query_drop(format!("UPDATE `{meta}`.aip_jobs SET lease_epoch = lease_epoch + 1")).await.unwrap();
    assert_eq!(host.dispatch("events", "audit", &json!({"key":"after","payload":{}})).await.unwrap_err(), "WIRE.LEASE_LOST");
    assert_eq!(
        fixture.count(format!("SELECT COUNT(*) FROM `{meta}`.aip_event_log WHERE stream='audit' AND owner<>'owner-a' AND owner<>'owner-b'")).await,
        2
    );
    fixture.finish("job_events").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; message queues through the job host and the /messages/* routes"]
async fn mysql_message_queues_publish_from_jobs_and_serve_the_client_routes() {
    let mut fixture = Fixture::start_with("job_messages", "messages.orders, messages.audit", |infra| {
        infra.messaging = true;
        infra.client_publish = true;
        infra.client_consume = true;
    })
    .await;
    let meta = fixture.meta.clone();
    let owner = owner(&grant(1));

    // The job host publishes in the lease owner's queue and journals the message, so a retry sees the same one.
    let mut host = fixture.host(&["messages.orders"]).await;
    let publish = json!({"key":"first","payload":{"n":1}});
    let first = host.dispatch("messages", "orders", &publish).await.unwrap();
    assert_eq!((first["message"]["state"].clone(), first["message"]["payload"].clone()), (json!("READY"), json!({"n":1})));
    assert_eq!(host.dispatch("messages", "orders", &publish).await.unwrap(), first, "the same effect replays its recorded message");
    assert_eq!(fixture.count(format!("SELECT COUNT(*) FROM `{meta}`.aip_message_queue WHERE owner='{owner}'")).await, 1);
    assert_eq!(host.dispatch("messages", "orders", &json!({"key":"first","payload":{"n":2}})).await.unwrap_err(), "WIRE.IDEMPOTENCY_MISMATCH");
    assert_eq!(host.dispatch("messages", "audit", &publish).await.unwrap_err(), "WIRE.ACCESS_NOT_DECLARED");
    assert_eq!(host.dispatch("messages", "orders", &json!({"payload":{}})).await.unwrap_err(), "WIRE.BAD_REQUEST");
    assert_eq!(
        host.dispatch("messages", "orders", &json!({"key":"huge","payload":{"blob":"x".repeat(600_000)}})).await.unwrap_err(),
        "WIRE.PAYLOAD_TOO_LARGE"
    );

    // A client consumes what the job published, with a lease only it can settle.
    let call = |path: &'static str, body: Value| {
        let runtime = fixture.runtime.clone();
        async move { runtime.handle(path, &body, &grant(1)).await }
    };
    let claimed = call("/messages/claim", json!({"queue":"orders","worker":"w1","leaseMs":30000})).await;
    assert_eq!(claimed["ok"], true, "{claimed}");
    assert_eq!((claimed["lease"]["payload"].clone(), claimed["lease"]["deliveries"].clone()), (json!({"n":1}), json!(1)), "{claimed}");
    let lease = claimed["lease"].clone();
    let mut forged = lease.clone();
    forged["token"] = json!(uuid::Uuid::new_v4().to_string());
    assert_eq!(call("/messages/ack", json!({"queue":"orders","lease":forged})).await["acknowledged"], false);
    assert_eq!(call("/messages/ack", json!({"queue":"orders","lease":lease.clone()})).await["acknowledged"], true);
    assert_eq!(call("/messages/ack", json!({"queue":"orders","lease":lease})).await["acknowledged"], false, "acknowledged once");
    assert_eq!(call("/messages/claim", json!({"queue":"orders","worker":"w1"})).await["lease"], Value::Null);

    // A client publishes, a consumer fails it to the dead letters, and an operator redrives it.
    let sent = call("/messages/enqueue", json!({"queue":"orders","key":"client-1","payload":{"c":1},"maxDeliveries":1})).await;
    assert_eq!((sent["ok"].clone(), sent["message"]["state"].clone()), (json!(true), json!("READY")), "{sent}");
    let lease = call("/messages/claim", json!({"queue":"orders","worker":"w2"})).await["lease"].clone();
    assert_eq!(call("/messages/nack", json!({"queue":"orders","lease":lease,"error":"BROKEN"})).await["released"], true);
    let dead = call("/messages/dead", json!({"queue":"orders"})).await;
    assert_eq!((dead["items"][0]["last_error"].clone(), dead["items"][0]["payload"].clone()), (json!("BROKEN"), json!({"c":1})), "{dead}");
    let id = dead["items"][0]["id"].as_str().unwrap().to_string();
    // The legacy ASCII PAD SPACE collation may accept a trailing-space
    // state through the CHECK constraint. It is not a valid DLQ receipt.
    let corrupt = fixture.setup.query_drop(format!("UPDATE `{meta}`.aip_message_queue SET state='DEAD ' WHERE id='{id}'")).await;
    if corrupt.is_ok() {
        assert_eq!(call("/messages/dead", json!({"queue":"orders"})).await["items"], json!([]));
        assert_eq!(call("/messages/redrive", json!({"queue":"orders","id":id,"maxDeliveries":2})).await["redriven"], false);
        fixture.setup.query_drop(format!("UPDATE `{meta}`.aip_message_queue SET state='DEAD' WHERE id='{id}'")).await.unwrap();
    }
    assert_eq!(call("/messages/redrive", json!({"queue":"orders","id":id,"maxDeliveries":2})).await["redriven"], true);
    assert_eq!(call("/messages/redrive", json!({"queue":"orders","id":id,"maxDeliveries":2})).await["redriven"], false);
    assert_eq!(call("/messages/claim", json!({"queue":"orders","worker":"w3"})).await["lease"]["max_deliveries"], json!(2));

    // Only a queue a job declares is reachable, and the body must have the documented shape.
    assert_eq!(call("/messages/claim", json!({"queue":"ghost","worker":"w"})).await["code"], "WIRE.NOT_EXPOSED");
    assert_eq!(call("/messages/enqueue", json!({"queue":"orders","key":"k"})).await["code"], "WIRE.BAD_REQUEST");
    assert_eq!(call("/messages/claim", json!({"queue":"orders","worker":"w","leaseMs":5})).await["code"], "WIRE.BAD_VALUE");
    assert_eq!(call("/messages/nothing", json!({"queue":"orders"})).await["code"], "WIRE.NOT_FOUND");

    // The per-owner quota stops a flood but never a replay of a message that already exists.
    fixture
        .setup
        .query_drop(format!(
            "INSERT INTO `{meta}`.aip_message_queue(id,owner,queue,idempotency_key,payload,payload_digest,state,max_deliveries,available_at,expires_at,created_at) \
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<1000) \
             SELECT UUID(),'{owner}','orders',CONCAT('flood-',i),'{{}}',REPEAT('0',64),'READY',3,UTC_TIMESTAMP(6),DATE_ADD(UTC_TIMESTAMP(6),INTERVAL 1 DAY),UTC_TIMESTAMP(6) FROM n"
        ))
        .await
        .unwrap();
    assert_eq!(call("/messages/enqueue", json!({"queue":"orders","key":"one-too-many","payload":{}})).await["code"], "WIRE.QUOTA_EXCEEDED");
    let replay = call("/messages/enqueue", json!({"queue":"orders","key":"client-1","payload":{"c":1},"maxDeliveries":1})).await;
    assert_eq!(replay["ok"], true, "a replay is not a new message: {replay}");
    assert_eq!(call("/messages/enqueue", json!({"queue":"orders","key":"client-1 ","payload":{"c":1}})).await["code"], "WIRE.QUOTA_EXCEEDED");
    // Different stored owner bytes must not count toward this owner's quota.
    fixture
        .setup
        .query_drop(format!("UPDATE `{meta}`.aip_message_queue SET owner=CONCAT(owner,' ') WHERE idempotency_key LIKE 'flood-%'"))
        .await
        .unwrap();
    let accepted = call("/messages/enqueue", json!({"queue":"orders","key":"exact-owner-slot","payload":{}})).await;
    assert_eq!(accepted["ok"], true, "{accepted}");

    // The lease is checked when the message is written: a recovered attempt cannot be written by the old one.
    fixture.setup.query_drop(format!("UPDATE `{meta}`.aip_jobs SET lease_epoch = lease_epoch + 1")).await.unwrap();
    assert_eq!(host.dispatch("messages", "orders", &json!({"key":"after","payload":{}})).await.unwrap_err(), "WIRE.LEASE_LOST");
    fixture.finish("job_messages").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; message handlers turn ready messages into jobs, at least once"]
async fn mysql_message_handlers_turn_messages_into_jobs_and_ack_with_the_acceptance() {
    use spike_v6_transport::triggers::Triggers;
    let handler_job = "operation job handleMessage {\n input { message: Text }\n output { count: Int }\n allow actor != null\n access messages.orders\n effect managed\n \
                       deadline 5s\n implementation \"worker.jobView\"\n}\n";
    let mut fixture = Fixture::start_full("job_msg_handler", "messages.orders", handler_job, false, |infra| {
        infra.messaging = true;
        let config: crate::triggers::MessageHandlerConfig =
            serde_json::from_value(json!({"queue":"orders","operation":"handleMessage","principal":"svc"})).unwrap();
        infra.triggers =
            Arc::new(Triggers { messages: crate::triggers::build_message_handlers(&[config], "https://test.example"), ..Default::default() });
    })
    .await;
    let meta = fixture.meta.clone();
    let svc = DurablePrincipal { issuer: "https://test.example".into(), subject: "svc".into(), actor_id: 1, issued_at: 1, min_iat: 0 };
    let svc_owner = owner(&svc);
    let store = aip_migrate::mysql_messages::MysqlMessageStore::new(&meta).unwrap();
    let mut conn = fixture.driver.pool().get_conn().await.unwrap();
    let new = |owner: &str, key: &str| aip_execution::messages::NewMessage {
        owner: owner.into(),
        queue: "orders".into(),
        key: key.into(),
        payload: json!({"order": key}),
        max_deliveries: 3,
        ttl_ms: 60_000,
        delay_ms: 0,
    };
    let sent = store.enqueue(&mut conn, new(&svc_owner, "o-1")).await.unwrap();
    let other = store.enqueue(&mut conn, new("someone-else", "o-2")).await.unwrap();
    let jobs = |sql: &str| format!("SELECT COUNT(*) FROM `{meta}`.aip_jobs WHERE {sql}");
    let state = |id: &str| format!("SELECT COUNT(*) FROM `{meta}`.aip_message_queue WHERE id='{id}' AND state='ACKED'");

    // An unbound service principal accepts nothing and reports the failed route.
    assert_eq!(fixture.runtime.relay_messages("test-relay", 0).await, Err("WIRE.PRINCIPAL_UNAVAILABLE"));
    assert_eq!(fixture.count(jobs("1=1")).await, 0);
    assert_eq!(
        fixture.count(format!("SELECT COUNT(*) FROM `{meta}`.aip_message_queue WHERE id='{}' AND state='READY' AND deliveries=0", sent.id)).await,
        1
    );

    // A bound principal turns its own scope's message into one job, and the ack commits with it.
    fixture
        .setup
        .query_drop(format!("INSERT INTO `{meta}`.aip_principals(issuer,subject,actor_id) VALUES('https://test.example','svc',1)"))
        .await
        .unwrap();
    fixture.runtime.relay_messages("test-relay", 0).await.unwrap();
    assert_eq!(fixture.count(jobs(&format!("operation='handleMessage' AND idempotency_key='message:{}'", sent.id))).await, 1);
    assert_eq!(fixture.count(state(&sent.id)).await, 1, "the message is acknowledged with the job's acceptance");
    assert_eq!(fixture.count(state(&other.id)).await, 0, "another owner's scope is not consumed");
    let input: String = conn
        .query_first(format!("SELECT CAST(input AS CHAR) FROM `{meta}`.aip_jobs WHERE idempotency_key='message:{}'", sent.id))
        .await
        .unwrap()
        .unwrap();
    let input: Value = serde_json::from_str(&input).unwrap();
    let message: Value = serde_json::from_str(input["message"].as_str().unwrap()).unwrap();
    assert_eq!(
        (message["queue"].clone(), message["payload"].clone(), message["deliveries"].clone()),
        (json!("orders"), json!({"order":"o-1"}), json!(1))
    );

    // A message that comes back after a crash between acceptance and ack converges on the same job.
    fixture
        .setup
        .query_drop(format!(
            "UPDATE `{meta}`.aip_message_queue SET state='READY',lease_owner=NULL,lease_token=NULL,lease_until=NULL,acknowledged_at=NULL WHERE id='{}'",
            sent.id
        ))
        .await
        .unwrap();
    fixture.runtime.relay_messages("test-relay", 0).await.unwrap();
    assert_eq!(fixture.count(jobs("operation='handleMessage'")).await, 1, "a redelivery must not create a second job");
    assert_eq!(fixture.count(state(&sent.id)).await, 1);

    // A disabled principal stops future messages without a restart, and they stay ready for when it is bound again.
    let later = store.enqueue(&mut conn, new(&svc_owner, "o-3")).await.unwrap();
    fixture.setup.query_drop(format!("UPDATE `{meta}`.aip_principals SET enabled=0 WHERE subject='svc'")).await.unwrap();
    assert_eq!(fixture.runtime.relay_messages("test-relay", 0).await, Err("WIRE.PRINCIPAL_UNAVAILABLE"));
    assert_eq!(fixture.count(jobs("operation='handleMessage'")).await, 1);
    assert_eq!(
        fixture.count(format!("SELECT COUNT(*) FROM `{meta}`.aip_message_queue WHERE id='{}' AND state='READY' AND deliveries=0", later.id)).await,
        1
    );

    // A job another consumer already owns cannot be acked by a stale lease: the acceptance rolls back.
    fixture.setup.query_drop(format!("UPDATE `{meta}`.aip_principals SET enabled=1 WHERE subject='svc'")).await.unwrap();
    let lease = store.claim(&mut conn, &svc_owner, "orders", "intruder", 30_000).await.unwrap().unwrap();
    assert_eq!(lease.id, later.id);
    let mut fenced = fixture.runtime.begin(&svc).await.unwrap();
    let tx = fenced.as_mut().unwrap();
    let mut stale = lease.clone();
    stale.epoch += 1;
    let trigger = Trigger { outbox_id: None, message: Some(stale) };
    let refused = fixture.runtime.submit(tx, &svc, "handleMessage", &json!({"message":"{}"}), "message:stale", 0, Some(&trigger)).await;
    assert_eq!(refused.unwrap_err(), "WIRE.LEASE_LOST");
    drop(fenced);
    assert_eq!(fixture.count(jobs("idempotency_key='message:stale'")).await, 0, "a lost lease leaves no job behind");
    fixture.finish("job_msg_handler").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; managed files through the job host and the /files/* routes"]
async fn mysql_managed_files_are_put_and_read_by_jobs_and_clients_under_quota() {
    use base64::Engine as _;
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut fixture = Fixture::start_full("job_files", "files.docs, files.private", "", true, |_| {}).await;
    let meta = fixture.meta.clone();
    let owner = owner(&grant(1));

    // A job puts a file under its own run and effect, so a retry sees the same one; a read has no journal.
    let mut host = fixture.host(&["files.docs"]).await;
    let put = json!({"action":"put","key":"f1","name":"a.txt","mediaType":"text/plain","base64":b64(b"hello")});
    let first = host.dispatch("files", "docs", &put).await.unwrap();
    assert_eq!(
        (first["bucket"].clone(), first["name"].clone(), first["mediaType"].clone(), first["size"].clone()),
        (json!("docs"), json!("a.txt"), json!("text/plain"), json!(5))
    );
    assert_eq!(host.dispatch("files", "docs", &put).await.unwrap(), first, "the same effect replays its recorded file");
    assert_eq!(fixture.count(format!("SELECT COUNT(*) FROM `{meta}`.aip_managed_files WHERE owner='{owner}'")).await, 1);
    let other = json!({"action":"put","key":"f2","name":"a.txt","mediaType":"text/plain","base64":b64(b"another")});
    let second = host.dispatch("files", "docs", &other).await.unwrap();
    assert!(second["id"] != first["id"], "another effect is another file even under the same name");
    assert_eq!(
        host.dispatch("files", "docs", &json!({"action":"put","key":"f1","name":"a.txt","mediaType":"text/plain","base64":b64(b"changed")}))
            .await
            .unwrap_err(),
        "WIRE.IDEMPOTENCY_MISMATCH"
    );
    let read = host.dispatch("files", "docs", &json!({"action":"get","id":first["id"]})).await.unwrap();
    assert_eq!((read["file"]["name"].clone(), read["base64"].clone()), (json!("a.txt"), json!(b64(b"hello"))));
    assert_eq!(host.dispatch("files", "docs", &json!({"action":"get","id":uuid::Uuid::new_v4().to_string()})).await.unwrap_err(), "WIRE.NOT_FOUND");
    assert_eq!(host.dispatch("files", "private", &put).await.unwrap_err(), "WIRE.ACCESS_NOT_DECLARED");
    assert_eq!(
        host.dispatch("files", "docs", &json!({"action":"delete","key":"x","name":"a","mediaType":"text/plain","base64":""})).await.unwrap_err(),
        "WIRE.BAD_REQUEST"
    );
    assert_eq!(
        host.dispatch("files", "docs", &json!({"action":"put","key":"bad","name":"..","mediaType":"text/plain","base64":b64(b"x")}))
            .await
            .unwrap_err(),
        "WIRE.BAD_VALUE"
    );
    assert_eq!(
        host.dispatch("files", "docs", &json!({"action":"put","key":"b64","name":"n","mediaType":"text/plain","base64":"***"})).await.unwrap_err(),
        "WIRE.BAD_VALUE"
    );
    assert_eq!(
        host.dispatch("files", "docs", &json!({"action":"put","key":"big","name":"n","mediaType":"text/plain","base64":b64(&vec![0u8; 800_000])}))
            .await
            .unwrap_err(),
        "WIRE.PAYLOAD_TOO_LARGE"
    );

    // A client reads what the job stored, puts and deletes its own files, and sees only the buckets a job declares.
    let call = |path: &'static str, body: Value| {
        let runtime = fixture.runtime.clone();
        async move { runtime.handle(path, &body, &grant(1)).await }
    };
    let fetched = call("/files/get", json!({"id":first["id"]})).await;
    assert_eq!((fetched["ok"].clone(), fetched["base64"].clone()), (json!(true), json!(b64(b"hello"))), "{fetched}");
    let upload = json!({"bucket":"docs","name":"b.txt","mediaType":"text/plain","base64":b64(b"client")});
    let uploaded = call("/files/put", upload.clone()).await;
    assert_eq!((uploaded["ok"].clone(), uploaded["file"]["size"].clone()), (json!(true), json!(6)), "{uploaded}");
    assert_eq!(call("/files/put", upload).await["file"]["id"], uploaded["file"]["id"], "an identical re-put is the same file");
    let changed = call("/files/put", json!({"bucket":"docs","name":"b.txt","mediaType":"text/plain","base64":b64(b"different")})).await;
    assert_eq!(changed["code"], "WIRE.IDEMPOTENCY_MISMATCH", "{changed}");
    assert_eq!(
        call("/files/put", json!({"bucket":"nope","name":"b.txt","mediaType":"text/plain","base64":b64(b"x")})).await["code"],
        "WIRE.NOT_EXPOSED"
    );
    assert_eq!(call("/files/put", json!({"bucket":"docs","name":"b.txt"})).await["code"], "WIRE.BAD_REQUEST");
    let id = uploaded["file"]["id"].clone();
    assert_eq!(call("/files/delete", json!({"id":id.clone()})).await["deleted"], true);
    assert_eq!(call("/files/get", json!({"id":id})).await["code"], "WIRE.NOT_FOUND");
    assert_eq!(call("/files/get", json!({"id":"not-a-uuid"})).await["code"], "WIRE.BAD_VALUE");

    // Simulate out-of-band storage corruption only in the disposable fixture.
    // The store must not return the oversized content or acknowledge a replay.
    let store = aip_migrate::mysql_files::MysqlFileStore::new(&meta).unwrap();
    let mut conn = fixture.driver.pool().get_conn().await.unwrap();
    let corrupt =
        store.put_scoped(&mut conn, &owner, "docs", "corrupt.bin", "application/octet-stream", b"x", None, "corruption-test").await.unwrap();
    fixture.setup.query_drop(format!("ALTER TABLE `{meta}`.aip_managed_files DROP CHECK aip_managed_files_size")).await.unwrap();
    fixture
        .setup
        .exec_drop(format!("UPDATE `{meta}`.aip_managed_files SET content=REPEAT('x',1048577) WHERE handle=?"), (corrupt.handle.to_string(),))
        .await
        .unwrap();
    assert_eq!(store.get(&mut conn, &owner, &corrupt.handle, None).await.unwrap_err(), aip_execution::files::Error::InvalidFile);
    assert_eq!(store.get(&mut conn, "other-owner", &corrupt.handle, None).await.unwrap(), None);
    assert_eq!(
        store.put_scoped(&mut conn, &owner, "docs", "corrupt.bin", "application/octet-stream", b"x", None, "corruption-test").await.unwrap_err(),
        aip_execution::files::Error::FileConflict
    );
    assert!(store.delete(&mut conn, &owner, &corrupt.handle).await.unwrap());
    fixture
        .setup
        .query_drop(format!("ALTER TABLE `{meta}`.aip_managed_files ADD CONSTRAINT aip_managed_files_size CHECK (LENGTH(content)<=1048576)"))
        .await
        .unwrap();
    drop(conn);

    // The per-owner quota stops a flood but never an identical re-put of a name that already exists.
    fixture
        .setup
        .query_drop(format!(
            "INSERT INTO `{meta}`.aip_managed_files(handle,owner,bucket,name,object_key,media_type,content,expires_at,created_at) \
             WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<100) \
             SELECT UUID(),'{owner}','docs',CONCAT('flood-',i),'','text/plain','x',DATE_ADD(UTC_TIMESTAMP(6),INTERVAL 1 DAY),UTC_TIMESTAMP(6) FROM n"
        ))
        .await
        .unwrap();
    let flooded = call("/files/put", json!({"bucket":"docs","name":"one-too-many","mediaType":"text/plain","base64":b64(b"x")})).await;
    assert_eq!(flooded["code"], "WIRE.QUOTA_EXCEEDED", "{flooded}");

    // The lease is checked when the file is written: a recovered attempt cannot be written by the old one.
    fixture.setup.query_drop(format!("UPDATE `{meta}`.aip_jobs SET lease_epoch = lease_epoch + 1")).await.unwrap();
    assert_eq!(
        host.dispatch("files", "docs", &json!({"action":"put","key":"after","name":"z","mediaType":"text/plain","base64":b64(b"z")}))
            .await
            .unwrap_err(),
        "WIRE.LEASE_LOST"
    );
    fixture.finish("job_files").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; the RT-05 bucket content policy on client and job writes"]
async fn mysql_bucket_file_policy_refuses_forged_and_unsafe_files_for_clients_and_jobs() {
    use base64::Engine as _;
    let b64 = |bytes: &[u8]| base64::engine::general_purpose::STANDARD.encode(bytes);
    let policy: aip_execution::file_policy::FilePolicy = serde_json::from_value(json!({
        "bucket": "docs",
        "types": [{"media_type":"text/plain","extensions":["txt"]},{"media_type":"image/png","extensions":["png"]}],
        "max_bytes": 1024,
    }))
    .unwrap();
    let fixture = Fixture::start_full("file_policy", "files.docs", "", true, |infra| {
        infra.file_policies.insert("docs".into(), policy.clone());
    })
    .await;
    let meta = fixture.meta.clone();
    let owner = owner(&grant(1));
    let stored = || format!("SELECT COUNT(*) FROM `{meta}`.aip_managed_files WHERE owner='{owner}'");
    let call = |body: Value| {
        let runtime = fixture.runtime.clone();
        async move { runtime.handle("/files/put", &body, &grant(1)).await }
    };
    let put = |name: &str, media: &str, bytes: &[u8]| json!({"bucket":"docs","name":name,"mediaType":media,"base64":b64(bytes)});
    let mut png = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 0];
    png.extend_from_slice(&[0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xae, 0x42, 0x60, 0x82]);

    assert_eq!(call(put("ok.txt", "text/plain", b"hello")).await["ok"], true);
    assert_eq!(call(put("ok.png", "image/png", &png)).await["ok"], true);
    let mut appended = png.clone();
    appended.extend_from_slice(b"<?php ?>");
    for (label, body) in [
        ("script as png", put("x.png", "image/png", b"<script>1</script>")),
        ("appended payload", put("x.png", "image/png", &appended)),
        ("double extension", put("x.php.png", "image/png", &png)),
        ("forged extension", put("x.txt", "image/png", &png)),
        ("type not allowed", put("x.gif", "image/gif", b"GIF89a;")),
        ("binary as text", put("x.txt", "text/plain", &png)),
        ("over the policy cap", put("big.txt", "text/plain", &vec![b'a'; 2000])),
    ] {
        assert_eq!(call(body).await["code"], "WIRE.FILE_REJECTED", "{label}");
    }
    assert_eq!(fixture.count(stored()).await, 2, "refused uploads store nothing");

    // The job path applies the same policy at `ctx.files.put`.
    let mut host = fixture.host(&["files.docs"]).await;
    let bad = json!({"action":"put","key":"p1","name":"j.txt","mediaType":"text/plain","base64":b64(b"\x1b[31mred")});
    assert_eq!(host.dispatch("files", "docs", &bad).await.unwrap_err(), "WIRE.FILE_REJECTED");
    let good = json!({"action":"put","key":"p2","name":"j.txt","mediaType":"text/plain","base64":b64(b"fine")});
    assert_eq!(host.dispatch("files", "docs", &good).await.unwrap()["name"], "j.txt");
    assert_eq!(fixture.count(stored()).await, 3);
    fixture.finish("file_policy").await;
}

/// Loopback OAuth provider on blocking threads: single-use codes, rotating refresh tokens, a counter per grant type.
mod oauth_idp {
    use serde_json::{Value, json};
    use std::{
        collections::HashMap,
        io::{Read, Write},
        net::TcpListener,
        sync::{Arc, Mutex},
    };

    #[derive(Default)]
    pub struct State {
        pub next: u32,
        pub codes: HashMap<String, (String, bool)>,
        pub current: HashMap<String, (String, String)>,
        pub refreshes: usize,
        pub exchanges: usize,
        pub revoked: Vec<String>,
        pub down: bool,
        pub reject_refresh: bool,
        pub access_ttl: i64,
    }

    fn form(body: &str) -> HashMap<String, String> {
        url::form_urlencoded::parse(body.as_bytes()).map(|(k, v)| (k.into_owned(), v.into_owned())).collect()
    }

    fn reply(status: &str, body: Value) -> String {
        let body = body.to_string();
        format!("HTTP/1.1 {status}\r\ncontent-type: application/json\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len())
    }

    pub fn start(state: Arc<Mutex<State>>) -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let state = state.clone();
                std::thread::spawn(move || {
                    let (mut data, mut chunk) = (Vec::new(), [0u8; 4096]);
                    let (head, body) = loop {
                        let n = stream.read(&mut chunk).unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        data.extend_from_slice(&chunk[..n]);
                        if let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&data[..at]).to_string();
                            let length: usize = head
                                .to_ascii_lowercase()
                                .split("content-length:")
                                .nth(1)
                                .and_then(|rest| rest.split("\r\n").next())
                                .and_then(|value| value.trim().parse().ok())
                                .unwrap_or(0);
                            if data.len() >= at + 4 + length {
                                break (head, String::from_utf8_lossy(&data[at + 4..at + 4 + length]).to_string());
                            }
                        }
                    };
                    let path = head.lines().next().unwrap_or("").split(' ').nth(1).unwrap_or("").to_owned();
                    let mut st = state.lock().unwrap();
                    let fields = form(&body);
                    let out = if path == "/api" {
                        let bearer = head
                            .lines()
                            .find_map(|l| l.to_ascii_lowercase().starts_with("authorization: bearer ").then(|| l[22..].to_owned()))
                            .unwrap_or_default();
                        match st.current.iter().find(|(_, (access, _))| *access == bearer) {
                            Some((user, _)) => reply("200 OK", json!({"user":user})),
                            None => reply("401 Unauthorized", json!({})),
                        }
                    } else if st.down {
                        reply("503 Service Unavailable", json!({}))
                    } else if path == "/revoke" {
                        st.revoked.push(fields.get("token").cloned().unwrap_or_default());
                        reply("200 OK", json!({}))
                    } else {
                        let grant = fields.get("grant_type").cloned().unwrap_or_default();
                        let user = if grant == "authorization_code" {
                            st.exchanges += 1;
                            let code = fields.get("code").cloned().unwrap_or_default();
                            match st.codes.get_mut(&code) {
                                Some((user, used)) if !*used && fields.contains_key("code_verifier") => {
                                    *used = true;
                                    Some(user.clone())
                                }
                                _ => None,
                            }
                        } else {
                            st.refreshes += 1;
                            let presented = fields.get("refresh_token").cloned().unwrap_or_default();
                            st.current
                                .iter()
                                .find(|(_, (_, refresh))| *refresh == presented)
                                .map(|(user, _)| user.clone())
                                .filter(|_| !st.reject_refresh)
                        };
                        match user {
                            None => reply("400 Bad Request", json!({"error":"invalid_grant"})),
                            Some(user) => {
                                st.next += 1;
                                let (access, refresh) = (format!("at-{user}-{}", st.next), format!("rt-{user}-{}", st.next));
                                st.current.insert(user, (access.clone(), refresh.clone()));
                                reply(
                                    "200 OK",
                                    json!({"access_token":access,"token_type":"Bearer","expires_in":st.access_ttl,"refresh_token":refresh}),
                                )
                            }
                        }
                    };
                    drop(st);
                    let _ = stream.write_all(out.as_bytes());
                });
            }
        });
        address
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; HTTP-06 user OAuth links, refresh and revocation on the MySQL store"]
async fn mysql_user_oauth_links_are_per_principal_single_use_and_refreshed_once() {
    use aip_execution::user_oauth::{ProviderConfig, UserOAuth};
    let idp_state = Arc::new(std::sync::Mutex::new(oauth_idp::State { access_ttl: 3600, ..Default::default() }));
    let idp = oauth_idp::start(idp_state.clone());
    let base = format!("http://127.0.0.1:{}", idp.port());
    let provider = ProviderConfig {
        name: "acme".into(),
        authorize_url: "http://127.0.0.1:9/authorize".into(),
        token_url: format!("{base}/token"),
        token_resolved: vec![idp],
        revoke_url: Some(format!("{base}/revoke")),
        revoke_resolved: vec![idp],
        client_id: "aip-client".into(),
        client_secret: "client-secret-value".into(),
        scopes: vec!["read".into()],
        redirect_uri: "http://127.0.0.1:9/callback".into(),
        basic_auth: true,
        allow_loopback: true,
        allow_private_networks: false,
        timeout: std::time::Duration::from_secs(3),
        flow_ttl: std::time::Duration::from_secs(120),
        id_token: None,
        dns_refresh: std::time::Duration::ZERO,
    };
    let key = aip_crypto::cell::DataKey::new("user-oauth", 1, [3u8; 32]).unwrap();
    let service = Arc::new(UserOAuth::new(vec![provider], key, "aip_t_user_oauth").unwrap());
    let configured = service.clone();
    let fixture = Fixture::start_full("user_oauth", "files.docs", "", false, |infra| infra.user_oauth = Some(configured)).await;
    let meta = fixture.meta.clone();
    let run = |sql: String| {
        let driver = fixture.driver.clone();
        async move { driver.pool().get_conn().await.unwrap().query_drop(sql).await.unwrap() }
    };
    let first = |sql: String| {
        let driver = fixture.driver.clone();
        async move { driver.pool().get_conn().await.unwrap().query_first::<String, _>(sql).await.unwrap().unwrap() }
    };
    service.install_store(Arc::new(aip_migrate::mysql_user_oauth::MysqlUserOAuthStore::new(fixture.driver.clone(), &meta).unwrap()));
    run(format!(
        "INSERT INTO `{meta}`.aip_principals(issuer,subject,actor_id) VALUES('https://test.example','user-2',1),('https://test.example','user-3',1)"
    ))
    .await;
    let principal = |n: i64| DurablePrincipal { subject: format!("user-{n}"), ..grant(1) };
    let call = |who: i64, path: &'static str, body: Value| {
        let runtime = fixture.runtime.clone();
        async move { runtime.handle(path, &body, &principal(who)).await }
    };
    let browser = |url: &str, user: &str| {
        let q: std::collections::HashMap<String, String> =
            url::Url::parse(url).unwrap().query_pairs().map(|(k, v)| (k.into_owned(), v.into_owned())).collect();
        assert_eq!((q["client_id"].as_str(), q["code_challenge_method"].as_str()), ("aip-client", "S256"));
        let mut st = idp_state.lock().unwrap();
        st.next += 1;
        let code = format!("code-{user}-{}", st.next);
        st.codes.insert(code.clone(), (user.to_owned(), false));
        (code, q["state"].clone())
    };
    let link = |who: i64| {
        let (runtime, idp_state) = (fixture.runtime.clone(), idp_state.clone());
        let browser = &browser;
        async move {
            let begun = runtime.handle("/oauth/begin", &json!({"provider":"acme"}), &principal(who)).await;
            assert_eq!(begun["ok"], true, "{begun}");
            let (code, state) = browser(begun["authorizeUrl"].as_str().unwrap(), &format!("u{who}"));
            let done = runtime.handle("/oauth/complete", &json!({"state":state,"code":code}), &principal(who)).await;
            let _ = &idp_state;
            (done, code, state)
        }
    };

    // Two principals link concurrently.
    let ((done_1, code_1, state_1), (done_2, _, _)) = tokio::join!(link(1), link(2));
    assert_eq!((done_1["ok"].as_bool(), done_2["ok"].as_bool()), (Some(true), Some(true)), "{done_1} {done_2}");
    let stored = first(format!("SELECT GROUP_CONCAT(CONCAT_WS('|',access_token,refresh_token)) FROM `{meta}`.aip_oauth_links")).await;
    assert!(!stored.contains("at-u") && !stored.contains("rt-u"), "tokens are stored sealed: {stored}");
    assert_eq!(fixture.count(format!("SELECT COUNT(*) FROM `{meta}`.aip_oauth_flows")).await, 0, "consumed states leave nothing");

    // Replay, foreign principal, malformed.
    let exchanges = idp_state.lock().unwrap().exchanges;
    assert_eq!(call(1, "/oauth/complete", json!({"state":state_1,"code":code_1})).await["code"], "WIRE.OAUTH_STATE_INVALID");
    let begun = call(1, "/oauth/begin", json!({"provider":"acme"})).await;
    let (code, state) = browser(begun["authorizeUrl"].as_str().unwrap(), "u1");
    assert_eq!(call(3, "/oauth/complete", json!({"state":state,"code":"stolen"})).await["code"], "WIRE.OAUTH_STATE_INVALID");
    assert_eq!(call(1, "/oauth/complete", json!({"state":"short","code":"x"})).await["code"], "WIRE.OAUTH_STATE_INVALID");
    assert_eq!(call(1, "/oauth/complete", json!({"state":state})).await["code"], "WIRE.BAD_REQUEST");
    assert_eq!(idp_state.lock().unwrap().exchanges, exchanges, "no refused callback reached the provider");
    assert_eq!(call(1, "/oauth/complete", json!({"state":state,"code":code})).await["ok"], true, "the owner's flow survived the foreign attempt");
    // An expired flow is refused.
    let begun = call(2, "/oauth/begin", json!({"provider":"acme"})).await;
    let (code, state) = browser(begun["authorizeUrl"].as_str().unwrap(), "u2");
    run(format!("UPDATE `{meta}`.aip_oauth_flows SET expires_at=expires_at-100000")).await;
    assert_eq!(call(2, "/oauth/complete", json!({"state":state,"code":code})).await["code"], "WIRE.OAUTH_STATE_INVALID");
    // Pending cap.
    let mut last = Value::Null;
    for _ in 0..12 {
        last = call(3, "/oauth/begin", json!({"provider":"acme"})).await;
    }
    assert_eq!(last["code"], "WIRE.QUOTA_EXCEEDED", "{last}");

    // Refresh: both expire; eight concurrent bearers for user 1 cost one refresh, user 2's link is untouched.
    run(format!("UPDATE `{meta}`.aip_oauth_links SET expires_at=UNIX_TIMESTAMP()+5")).await;
    let owner_1 = owner(&principal(1));
    let bearers: Vec<_> = (0..8)
        .map(|_| {
            let (service, owner_1) = (service.clone(), owner_1.clone());
            tokio::spawn(async move { service.bearer(&owner_1, "acme").await })
        })
        .collect();
    for bearer in bearers {
        assert!(bearer.await.unwrap().unwrap().starts_with("Bearer at-u1-"));
    }
    assert_eq!(idp_state.lock().unwrap().refreshes, 1, "one refresh for eight concurrent callers");
    // Outage keeps the stored row identical; a refused refresh requires re-authorization and does not touch the other user.
    let snapshot = |who: &str| {
        let sql =
            format!("SELECT CONCAT_WS('|',access_token,refresh_token,expires_at,needs_reauth) FROM `{meta}`.aip_oauth_links WHERE owner='{who}'");
        first(sql)
    };
    let owner_2 = owner(&principal(2));
    let before = snapshot(&owner_2).await;
    idp_state.lock().unwrap().down = true;
    assert!(service.bearer(&owner_2, "acme").await.is_err());
    idp_state.lock().unwrap().down = false;
    assert_eq!(snapshot(&owner_2).await, before, "an outage changes nothing");
    idp_state.lock().unwrap().reject_refresh = true;
    assert_eq!(service.bearer(&owner_2, "acme").await, Err(aip_execution::user_oauth::Error::ReauthRequired));
    let status = call(2, "/oauth/status", json!({"provider":"acme"})).await;
    assert_eq!(status["link"]["needsReauthorization"], true, "{status}");
    idp_state.lock().unwrap().reject_refresh = false;
    assert!(service.bearer(&owner_1, "acme").await.is_ok(), "user 1 is unaffected");

    // Unlink revokes at the provider and deletes locally.
    let refresh_1 = idp_state.lock().unwrap().current["u1"].1.clone();
    let unlinked = call(1, "/oauth/unlink", json!({"provider":"acme"})).await;
    assert_eq!((unlinked["unlinked"].as_bool(), unlinked["revoked"].as_bool()), (Some(true), Some(true)), "{unlinked}");
    assert_eq!(idp_state.lock().unwrap().revoked, vec![refresh_1]);
    assert_eq!(service.bearer(&owner_1, "acme").await, Err(aip_execution::user_oauth::Error::NotLinked));
    assert_eq!(fixture.count(format!("SELECT COUNT(*) FROM `{meta}`.aip_oauth_links")).await, 1);
    fixture.finish("user_oauth").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; job identity, lease and replay quota"]
async fn mysql_job_runtime_requires_exact_grant_lease_and_replay_identity() {
    let mut fixture = Fixture::start("job_exact", "Video.increment").await;
    let principal = grant(1);
    let host = fixture.host(&["Video.increment"]).await;
    let rt = &fixture.runtime;

    // utf8mb4_bin is a PAD SPACE collation: a different stored subject must
    // not authenticate as the original principal.
    for alias in [
        DurablePrincipal { subject: format!("{} ", principal.subject), ..principal.clone() },
        DurablePrincipal { issuer: format!("{} ", principal.issuer), ..principal.clone() },
    ] {
        let denied = rt.handle("/jobs/status", &json!({"id":host.lease.run_id.to_string()}), &alias).await;
        assert_eq!(denied["code"], "WIRE.UNAUTHENTICATED", "{denied}");
        let service = spike_v6_transport::triggers::ServicePrincipal { issuer: alias.issuer, subject: alias.subject, tenant: None };
        assert!(matches!(rt.service_grant(&service).await, Err("WIRE.PRINCIPAL_UNAVAILABLE")));
    }

    // A worker alias is not the live lease, even if the SQL collation says so.
    let mut alias_lease = host.lease.clone();
    alias_lease.worker.push(' ');
    let mut fenced = rt.begin(&principal).await.unwrap();
    assert_eq!(rt.locked_lease(fenced.as_mut().unwrap(), &alias_lease).await.unwrap_err(), "WIRE.LEASE_LOST");
    drop(fenced);

    // Fill the owner's active-job quota without running a worker.
    for n in 0..99 {
        let body = json!({"operation":"storeJob","input":{"id":"10"},"key":format!("quota-{n}"),"delayMs":60_000});
        let accepted = rt.handle("/jobs/enqueue", &body, &principal).await;
        assert_eq!(accepted["ok"], true, "{accepted}");
    }
    let body = |key: &str| json!({"operation":"storeJob","input":{"id":"10"},"key":key,"delayMs":60_000});
    let exact = rt.handle("/jobs/enqueue", &body("quota-0"), &principal).await;
    assert_eq!(exact["ok"], true, "{exact}");
    for alias in ["quota-0 ", "Quota-0", "new-key"] {
        let denied = rt.handle("/jobs/enqueue", &body(alias), &principal).await;
        assert_eq!(denied["code"], "WIRE.QUOTA_EXCEEDED", "{alias}: {denied}");
    }
    assert_eq!(fixture.count(format!("SELECT COUNT(*) FROM `{}`.aip_jobs", fixture.meta)).await, 100);
    // A stored owner that compares equal under PAD SPACE must not consume
    // the authenticated owner's remaining slot. Simulate a historical row.
    fixture
        .setup
        .query_drop(format!("UPDATE `{}`.aip_jobs SET owner=CONCAT(owner,' ') WHERE idempotency_key='quota-98'", fixture.meta))
        .await
        .unwrap();
    let accepted = rt.handle("/jobs/enqueue", &body("exact-owner-slot"), &principal).await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    assert_eq!(rt.handle("/jobs/enqueue", &body("exact-owner-full"), &principal).await["code"], "WIRE.QUOTA_EXCEEDED");
    fixture.finish("job_exact").await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; terminal uncertainty and canonical job IDs"]
async fn mysql_job_status_keeps_uncertainty_after_expiry_and_id_normalization() {
    let mut fixture = Fixture::start("job_uncertain", "Video.increment").await;
    let principal = grant(1);
    let host = fixture.host(&["Video.increment"]).await;
    let rt = &fixture.runtime;
    let id = host.lease.run_id.to_string();
    let alias = id.replace('-', "").to_uppercase();
    let store = rt.store().unwrap();
    let mut conn = fixture.driver.pool().get_conn().await.unwrap();
    assert!(store.fail(&mut conn, &host.lease, "WIRE.CANCELLATION_UNCONFIRMED").await.unwrap());
    fixture
        .setup
        .query_drop(format!(
            "INSERT INTO `{}`.aip_effects(run_id,effect_key,request_digest,state,result) VALUES('{id}','{}','{}','UNKNOWN',NULL)",
            fixture.meta,
            "a".repeat(64),
            "b".repeat(64)
        ))
        .await
        .unwrap();
    for request_id in [&id, &alias] {
        let status = rt.handle("/jobs/status", &json!({"id":request_id}), &principal).await;
        assert_eq!(status["run"]["error"], "WIRE.CANCELLATION_UNCONFIRMED", "{status}");
    }
    fixture
        .setup
        .query_drop(format!(
            "UPDATE `{}`.aip_jobs SET error='WIRE.COMMIT_UNKNOWN',result_expires_at=DATE_SUB(UTC_TIMESTAMP(6),INTERVAL 1 SECOND) WHERE id='{id}'",
            fixture.meta
        ))
        .await
        .unwrap();
    // ascii_bin is PAD SPACE: a noncanonical terminal-looking state can
    // compare equal to FAILED under SQL collation. Retention must not erase it.
    for (key, state) in [("c", "FAILED "), ("d", "FAILED")] {
        fixture.setup.exec_drop(
            format!("INSERT INTO `{}`.aip_effects(run_id,effect_key,request_digest,state,result) VALUES(?,?,?,?,JSON_OBJECT('code','WIRE.BAD_VALUE'))", fixture.meta),
            (&id, key.repeat(64), "b".repeat(64), state),
        ).await.unwrap();
    }
    assert!(store.expire_payloads(&mut conn).await.unwrap().contains(&id));
    assert_eq!(
        fixture
            .count(format!(
                "SELECT COUNT(*) FROM `{}`.aip_effects WHERE run_id='{id}' AND CAST(state AS BINARY)='FAILED ' AND result IS NULL",
                fixture.meta
            ))
            .await,
        1
    );
    assert_eq!(
        fixture.count(format!("SELECT COUNT(*) FROM `{}`.aip_effects WHERE run_id='{id}' AND CAST(state AS BINARY)='FAILED'", fixture.meta)).await,
        0
    );
    assert_eq!(
        fixture.count(format!("SELECT COUNT(*) FROM `{}`.aip_effects WHERE run_id='{id}' AND CAST(state AS BINARY)='UNKNOWN'", fixture.meta)).await,
        1
    );
    assert!(!store.expire_payloads(&mut conn).await.unwrap().contains(&id), "unknown state is retained without repeated cleanup");
    let status = rt.handle("/jobs/status", &json!({"id":alias}), &principal).await;
    assert_eq!(status["run"]["error"], "WIRE.COMMIT_UNKNOWN", "{status}");
    let cancelled = rt.handle("/jobs/cancel", &json!({"id":id}), &principal).await;
    assert_eq!(cancelled["run"]["error"], "WIRE.CANCELLATION_UNCONFIRMED", "{cancelled}");

    let accepted = rt.handle("/jobs/enqueue", &json!({"operation":"storeJob","input":{"id":"10"},"key":"second","delayMs":0}), &principal).await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    let next = store.claim(&mut conn, "test-dispatcher").await.unwrap().unwrap();
    assert!(store.finish(&mut conn, &next, json!({"count":1})).await.unwrap());
    let alternate = next.run_id.to_string().replace('-', "").to_uppercase();
    let result = rt.handle("/jobs/result", &json!({"id":alternate}), &principal).await;
    assert_eq!(result["output"], json!({"count":1}), "{result}");
    // Do not adopt a job whose persisted lifecycle only compares equal
    // to QUEUED because of the database's PAD SPACE collation.
    let accepted =
        rt.handle("/jobs/enqueue", &json!({"operation":"storeJob","input":{"id":"10"},"key":"noncanonical-state","delayMs":0}), &principal).await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    fixture
        .setup
        .query_drop(format!("UPDATE `{}`.aip_jobs SET state='QUEUED ' WHERE idempotency_key='noncanonical-state'", fixture.meta))
        .await
        .unwrap();
    assert!(store.claim(&mut conn, "test-dispatcher").await.unwrap().is_none());
    assert_eq!(fixture.count(format!("SELECT COUNT(*) FROM `{}`.aip_jobs WHERE idempotency_key='noncanonical-state' AND CAST(state AS BINARY)='QUEUED ' AND attempt=0 AND lease_epoch=0", fixture.meta)).await, 1);
    drop(conn);
    fixture.finish("job_uncertain").await;
}

/// Exercise the production transaction completion and retry loop with actual
/// database writes, injecting a classified pre-commit conflict after attempt 1.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a run-owned MySQL 8.4 fixture"]
async fn mysql_owned_request_retry_rolls_back_before_replaying() {
    use std::cell::Cell;
    let mut fixture = Fixture::start("owned_retry", "events.audit").await;
    let runtime = &fixture.runtime;
    let actor = grant(1);
    let attempts = Cell::new(0u32);
    let query = format!("UPDATE {} SET views=views+1 WHERE id=10", runtime.table("video"));
    let result = retry_request("/jobs/enqueue", || async {
        let mut fenced = runtime.begin(&actor).await?;
        let tx = fenced.as_mut().map_err(db)?;
        tx.query_drop(&query).await.map_err(db)?;
        attempts.set(attempts.get() + 1);
        let response = if attempts.get() == 1 { Err(store_error(aip_execution::Error::SnapshotConflict)) } else { Ok(json!({"ok":true})) };
        MysqlJobs::finish_request(fenced, response).await
    })
    .await
    .unwrap();
    assert_eq!(result, json!({"ok":true}));
    assert_eq!(attempts.get(), 2);
    let views: Option<i64> = fixture.setup.query_first(format!("SELECT views FROM {} WHERE id=10", runtime.table("video"))).await.unwrap();
    assert_eq!(views, Some(1), "only the second transaction committed");
    let mut fenced = runtime.begin(&actor).await.unwrap();
    fenced.as_mut().unwrap().query_drop(&query).await.unwrap();
    let result = LAST_ERRNO
        .scope(Cell::new(None), async {
            let failure = MysqlJobs::finish_request(fenced, Err(unavailable(Some(ER_LOCK_DEADLOCK)))).await;
            (failure, LAST_ERRNO.with(Cell::get))
        })
        .await;
    assert_eq!(result, (Err("WIRE.DB_UNAVAILABLE"), Some(ER_LOCK_DEADLOCK)));
    let views: Option<i64> = fixture.setup.query_first(format!("SELECT views FROM {} WHERE id=10", runtime.table("video"))).await.unwrap();
    assert_eq!(views, Some(1), "failed request explicitly rolled back");
}

/// Both participants own the transaction they replay. Force a genuine InnoDB
/// deadlock by taking two rows in reverse order, then assert exactly-once writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture"]
async fn mysql_owned_request_retry_recovers_actual_deadlock() {
    use std::cell::Cell;
    let mut fixture = Fixture::start("owned_deadlock", "events.audit").await;
    let runtime = &fixture.runtime;
    fixture.setup.query_drop(format!("INSERT INTO {} (id,owner_id,views) VALUES(20,1,0)", runtime.table("video"))).await.unwrap();
    let actor = grant(1);
    let barrier = tokio::sync::Barrier::new(2);
    let one_attempts = Cell::new(0u32);
    let two_attempts = Cell::new(0u32);
    let participant = async |first: i64, second: i64, attempts: &Cell<u32>| {
        retry_request("/jobs/enqueue", || async {
            let mut fenced = runtime.begin(&actor).await?;
            let tx = fenced.as_mut().map_err(db)?;
            attempts.set(attempts.get() + 1);
            let response = async {
                tx.query_drop(format!("UPDATE {} SET views=views+1 WHERE id={first}", runtime.table("video"))).await.map_err(db)?;
                if attempts.get() == 1 {
                    barrier.wait().await;
                }
                tx.query_drop(format!("UPDATE {} SET views=views+1 WHERE id={second}", runtime.table("video"))).await.map_err(db)?;
                Ok(json!({"ok":true}))
            }
            .await;
            MysqlJobs::finish_request(fenced, response).await
        })
        .await
    };
    let (one, two) = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        tokio::join!(participant(10, 20, &one_attempts), participant(20, 10, &two_attempts))
    })
    .await
    .unwrap();
    assert_eq!(one, Ok(json!({"ok":true})));
    assert_eq!(two, Ok(json!({"ok":true})));
    assert_eq!(one_attempts.get() + two_attempts.get(), 3, "one real deadlock victim should replay");
    let rows: Vec<(i64, i64)> = fixture.setup.query(format!("SELECT id,views FROM {} ORDER BY id", runtime.table("video"))).await.unwrap();
    assert_eq!(rows, vec![(10, 2), (20, 2)], "each successful transaction updated each row once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires a run-owned MySQL 8.4 fixture; actual coordinator and job routes, no worker launch"]
async fn mysql_deferred_workflow_failfast_and_poison_recovery_use_the_managed_host() {
    const TAG: &str = "workflow_delay";
    const DEFINITION: &str = r#"
operation job reviewCheck {
 input { n: Int }
 output { count: Int }
 allow actor != null and input.n >= 10
 effect none
 deadline 5s
 implementation "worker.jobView"
}
operation job reviewFast {
 input { first: Int; later: Int; approver: Member.Id }
 output { approved: Bool }
 allow actor != null
 effect none
 workflow {
   expire 1 hours
   failure failFast
   step aFirst { operation reviewCheck; with { n: input.first } }
   step bLater { operation reviewCheck; with { n: input.later } }
   step zWait { wait approve timeout 30s; payload { approved: Bool }; allow actor != null and actor.id = input.approver }
   result { approved: zWait.approved }
 }
}
operation job reviewFan {
 input { values: List(Int,4); approver: Member.Id }
 output { approved: Bool }
 allow actor != null
 effect none
 workflow {
   expire 1 hours
   failure failFast
   step aFan { each input.values as item max 2; operation reviewCheck; with { n: item } }
   step zWait { wait approve timeout 30s; payload { approved: Bool }; allow actor != null and actor.id = input.approver }
   result { approved: zWait.approved }
 }
}
"#;
    let mut f = Fixture::start_full(TAG, "events.audit", DEFINITION, false, |_| {}).await;
    let actor = grant(1);
    let request = json!({"operation":"reviewFast","input":{"first":1,"later":10,"approver":"1"},"key":"deferred-native","delayMs":2000});
    let accepted = f.runtime.handle("/jobs/enqueue", &request, &actor).await;
    assert_eq!(accepted["ok"], true, "{accepted}");
    let id = accepted["run"]["id"].as_str().unwrap().to_owned();
    let replay = f.runtime.handle("/jobs/enqueue", &request, &actor).await;
    assert_eq!(replay["run"]["id"], id);
    assert_eq!(replay["run"]["replayed"], true);
    let mut mismatch = request.clone();
    mismatch["delayMs"] = json!(2001);
    assert_eq!(f.runtime.handle("/jobs/enqueue", &mismatch, &actor).await["code"], "WIRE.IDEMPOTENCY_MISMATCH");
    let mut invalid = request.clone();
    invalid["key"] = json!("delay-expiry");
    invalid["delayMs"] = json!(3_600_000);
    assert_eq!(f.runtime.handle("/jobs/enqueue", &invalid, &actor).await["code"], "WIRE.BAD_VALUE");
    f.runtime.workflow_sweep().await.unwrap();
    assert_eq!(f.count(format!("SELECT COUNT(*) FROM {}.aip_workflow_steps WHERE run_id='{id}' AND state='PENDING'", f.meta)).await, 3);
    assert_eq!(f.count(format!("SELECT COUNT(*) FROM {}.aip_jobs WHERE idempotency_key LIKE 'wf:{id}:%'", f.meta)).await, 0);
    let early = f.runtime.handle("/jobs/signal", &json!({"id":id,"signal":"approve","key":"early","payload":{"approved":true}}), &actor).await;
    assert_eq!(early["code"], "WIRE.JOB_NOT_READY");
    tokio::time::sleep(Duration::from_millis(2_050)).await;
    f.runtime.workflow_sweep().await.unwrap();
    let rows: Vec<(String, String, i64, i64)> = f
        .setup
        .query(format!(
            "SELECT step,state,wait_until IS NOT NULL,job_id IS NOT NULL FROM {}.aip_workflow_steps WHERE run_id='{id}' ORDER BY step,idx",
            f.meta
        ))
        .await
        .unwrap();
    assert_eq!(
        rows,
        vec![("aFirst".into(), "FAILED".into(), 0, 0), ("bLater".into(), "SKIPPED".into(), 0, 0), ("zWait".into(), "SKIPPED".into(), 0, 0)]
    );
    assert_eq!(f.count(format!("SELECT COUNT(*) FROM {}.aip_jobs WHERE idempotency_key LIKE 'wf:{id}:%'", f.meta)).await, 0);

    let mut cancel_request = request.clone();
    cancel_request["key"] = json!("deferred-cancel");
    cancel_request["delayMs"] = json!(60_000);
    let run = f.runtime.handle("/jobs/enqueue", &cancel_request, &actor).await;
    assert_eq!(run["ok"], true, "{run}");
    let cancelled = run["run"]["id"].as_str().unwrap().to_owned();
    assert_eq!(f.runtime.handle("/jobs/cancel", &json!({"id":cancelled}), &actor).await["run"]["state"], "CANCEL_REQUESTED");
    f.runtime.workflow_sweep().await.unwrap();
    assert_eq!(f.runtime.handle("/jobs/status", &json!({"id":cancelled}), &actor).await["run"]["state"], "CANCELLED");
    assert_eq!(
        f.count(format!(
            "SELECT COUNT(*) FROM {}.aip_workflow_steps WHERE run_id='{cancelled}' AND (wait_until IS NOT NULL OR job_id IS NOT NULL)",
            f.meta
        ))
        .await,
        0
    );

    let poison = f
        .runtime
        .handle("/jobs/enqueue", &json!({"operation":"reviewFan","input":{"values":[1,2],"approver":"1"},"key":"poison","delayMs":0}), &actor)
        .await;
    assert_eq!(poison["ok"], true, "{poison}");
    let poison = poison["run"]["id"].as_str().unwrap().to_owned();
    f.setup.exec_drop(format!("UPDATE {}.aip_jobs SET grant_data='{{}}' WHERE id=?", f.meta), (&poison,)).await.unwrap();
    let mut healthy = request.clone();
    healthy["key"] = json!("healthy-after-poison");
    healthy["delayMs"] = json!(0);
    let healthy = f.runtime.handle("/jobs/enqueue", &healthy, &actor).await;
    assert_eq!(healthy["ok"], true, "{healthy}");
    let healthy = healthy["run"]["id"].as_str().unwrap().to_owned();
    assert_eq!(f.runtime.workflow_sweep().await, Err("WIRE.DB_UNAVAILABLE"));
    assert_eq!(f.count(format!("SELECT COUNT(*) FROM {}.aip_workflow_steps WHERE run_id='{poison}' AND state='PENDING'", f.meta)).await, 2);
    assert_eq!(f.count(format!("SELECT COUNT(*) FROM {}.aip_workflows WHERE run_id='{poison}' AND next_check_at>UTC_TIMESTAMP(6)", f.meta)).await, 1);
    assert_eq!(f.runtime.handle("/jobs/status", &json!({"id":healthy}), &actor).await["run"]["state"], "FAILED");
    f.setup
        .exec_drop(format!("UPDATE {}.aip_jobs SET grant_data=? WHERE id=?", f.meta), (serde_json::to_string(&actor).unwrap(), &poison))
        .await
        .unwrap();
    let mut conn = f.driver.pool().get_conn().await.unwrap();
    f.runtime.workflow_store().unwrap().wake(&mut conn, &poison).await.unwrap();
    drop(conn);
    f.runtime.workflow_sweep().await.unwrap();
    assert_eq!(f.runtime.handle("/jobs/status", &json!({"id":poison}), &actor).await["run"]["state"], "FAILED");
    assert_eq!(f.count(format!("SELECT COUNT(*) FROM {}.aip_jobs WHERE idempotency_key LIKE 'wf:{poison}:%'", f.meta)).await, 0);
    f.finish(TAG).await;
}
