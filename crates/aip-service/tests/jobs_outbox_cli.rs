//! D-9 B: `aip service jobs outbox` shows which outbox topic stopped advancing, on a real PostgreSQL schema, without changing
//! delivery. Rows and dispatch records are written by the test; the relay itself is proven against a real server in
//! `spikes/spike-v6-transport/tests/outbox_stalled.rs`.
use aip_service::{Command, Jobs};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, load_str};

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_JOBS_OUTBOX_CLI_TEST_DATABASE";
/// `spike_v2_read::sqlgen` fixes one schema per process, so the tests of this file take turns on that one schema.
static SCHEMA_TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct Fixture {
    schema: String,
    infra: String,
    config: std::path::PathBuf,
    db: spike_v2_read::OwnedConnection,
    _turn: tokio::sync::MutexGuard<'static, ()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for name in [&self.schema, &self.infra] {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {name} CASCADE")]).output();
        }
        let _ = std::fs::remove_file(&self.config);
    }
}

impl Fixture {
    async fn new(handlers: Value) -> Self {
        let turn = SCHEMA_TURN.lock().await;
        let schema = format!("aip_outboxcli_{}", std::process::id());
        let infra = aip_execution::infrastructure_schema(&schema).unwrap();
        for name in [&schema, &infra] {
            let _ = std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {name} CASCADE")]).output();
        }
        // SAFETY: every test of this file sets the same value.
        unsafe { std::env::set_var(DB_ENV, DB) };
        spike_v2_read::sqlgen::try_set_schema(&schema).unwrap();
        let facts = load_str(include_str!("../../../spikes/spike-v6-transport/tests/fixtures/outbox.aip"), Form::A).unwrap().execution;
        aip_migrate::init_with_wire(DB, &schema, &facts, "safe").await.unwrap();
        let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
        db.batch_execute(&format!("CREATE SCHEMA IF NOT EXISTS {infra}")).await.unwrap();
        let config = std::env::temp_dir().join(format!("{schema}.json"));
        let fixture = Self { schema, infra, config, db, _turn: turn };
        fixture.configure(handlers);
        fixture
    }

    fn configure(&self, handlers: Value) {
        std::fs::write(
            &self.config,
            json!({"schema":self.schema,"database_url_env":DB_ENV,"outbox_handlers":handlers,
                "auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}})
            .to_string(),
        )
        .unwrap();
    }

    async fn install_dispatch_table(&self) {
        self.db
            .batch_execute(&format!(
                "CREATE TABLE IF NOT EXISTS {}.aip_outbox_dispatch(outbox_id bigint NOT NULL, outbox_created_at timestamptz NOT NULL, run_id uuid NOT NULL, \
                 dispatched_at timestamptz NOT NULL DEFAULT clock_timestamp(), PRIMARY KEY(outbox_id,outbox_created_at))",
                self.infra
            ))
            .await
            .unwrap();
    }

    /// One committed outbox row of `topic`, created `age_seconds` ago. Returns its id.
    async fn row(&self, topic: &str, age_seconds: i64) -> i64 {
        self.db
            .query_one(
                &format!(
                    "INSERT INTO {}.aip_outbox(topic,source,source_id,recipient_id,created_at) VALUES($1,'Order',1,1,clock_timestamp()-make_interval(secs=>$2::bigint)) RETURNING id",
                    self.schema
                ),
                &[&topic, &age_seconds],
            )
            .await
            .unwrap()
            .get(0)
    }

    async fn dispatched(&self, id: i64) {
        self.db
            .execute(
                &format!(
                    "INSERT INTO {}.aip_outbox_dispatch(outbox_id,outbox_created_at,run_id) SELECT id,created_at,gen_random_uuid() FROM {}.aip_outbox WHERE id=$1",
                    self.infra, self.schema
                ),
                &[&id],
            )
            .await
            .unwrap();
    }

    async fn status(&self, stalled_after_seconds: i64) -> Result<Value, Value> {
        aip_service::run(Command::Jobs { config: self.config.clone(), command: Jobs::Outbox { stalled_after_seconds } }).await
    }

    async fn counts(&self) -> (i64, i64) {
        let outbox: i64 = self.db.query_one(&format!("SELECT count(*) FROM {}.aip_outbox", self.schema), &[]).await.unwrap().get(0);
        let dispatch: i64 = self.db.query_one(&format!("SELECT count(*) FROM {}.aip_outbox_dispatch", self.infra), &[]).await.unwrap().get(0);
        (outbox, dispatch)
    }
}

fn handler(topic: &str) -> Value {
    json!({"topic":topic,"operation":"fulfil","principal":"svc-relay"})
}

fn topic<'a>(status: &'a Value, name: &str) -> &'a Value {
    status["topics"].as_array().unwrap().iter().find(|t| t["topic"] == name).unwrap_or_else(|| panic!("{name} in {status}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_topic_whose_oldest_waiting_row_is_too_old_is_reported_stalled_and_nothing_is_changed() {
    let fixture = Fixture::new(json!([handler("order.paid"), handler("order.deferred"), handler("order.idle")])).await;
    fixture.install_dispatch_table().await;
    // order.paid: two rows already became jobs, one fresh row is on its way (a healthy relay takes it within a second).
    let (done_a, done_b) = (fixture.row("order.paid", 4000).await, fixture.row("order.paid", 3000).await);
    fixture.dispatched(done_a).await;
    fixture.dispatched(done_b).await;
    fixture.row("order.paid", 2).await;
    // order.deferred: its oldest row waited an hour (the relay cannot accept it), two newer rows wait behind it.
    let blocked = [fixture.row("order.deferred", 3600).await, fixture.row("order.deferred", 900).await, fixture.row("order.deferred", 1).await];
    // A topic without a handler is kept by design and is not reported.
    fixture.row("order.unhandled", 99_999).await;
    let before = fixture.counts().await;

    let status = fixture.status(300).await.unwrap();
    assert_eq!(status["stalledAfterSeconds"], 300);
    assert_eq!(status["stalledTopics"], 1, "{status}");
    assert_eq!(status["topics"].as_array().unwrap().len(), 3, "one entry per configured handler, in configuration order: {status}");
    let paid = topic(&status, "order.paid");
    assert_eq!((paid["waitingRows"].clone(), paid["stalled"].clone()), (json!(1), json!(false)), "{paid}");
    assert!(paid["oldestWaitingAgeSeconds"].as_i64().is_some_and(|age| (2..60).contains(&age)), "{paid}");
    let deferred = topic(&status, "order.deferred");
    assert_eq!((deferred["waitingRows"].clone(), deferred["stalled"].clone()), (json!(3), json!(true)), "{deferred}");
    assert!(deferred["oldestWaitingAgeSeconds"].as_i64().is_some_and(|age| (3600..3700).contains(&age)), "{deferred}");
    assert_eq!((deferred["operation"].clone(), deferred["principal"].clone()), (json!("fulfil"), json!("svc-relay")));
    let idle = topic(&status, "order.idle");
    assert_eq!(
        (idle["waitingRows"].clone(), idle["oldestWaitingAgeSeconds"].clone(), idle["stalled"].clone()),
        (json!(0), Value::Null, json!(false))
    );

    // The threshold decides: one hour and one second more makes nothing stalled, one second makes every waiting topic stalled.
    assert_eq!(fixture.status(3601 + 100).await.unwrap()["stalledTopics"], 0);
    let strict = fixture.status(1).await.unwrap();
    assert_eq!(strict["stalledTopics"], 2, "{strict}");
    assert_eq!(topic(&strict, "order.idle")["stalled"], false, "a topic with nothing waiting is never stalled");

    // Read only: every row and every dispatch record is exactly where it was, and the command can be repeated.
    assert_eq!(fixture.counts().await, before);
    assert_eq!(fixture.status(300).await.unwrap()["stalledTopics"], 1);

    // Once the relay accepts the blocked rows (the cause was fixed) the topic stops being reported.
    for id in &blocked[..2] {
        fixture.dispatched(*id).await;
    }
    let after = fixture.status(300).await.unwrap();
    assert_eq!(topic(&after, "order.deferred")["waitingRows"], 1, "{after}");
    assert_eq!(after["stalledTopics"], 0, "{after}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_command_refuses_a_bad_threshold_and_names_a_missing_dispatch_table_and_handles_no_handlers() {
    let fixture = Fixture::new(json!([handler("order.paid")])).await;
    for bad in [0, -5, 2_592_001] {
        assert_eq!(fixture.status(bad).await.unwrap_err()["code"], "BAD_OUTBOX_QUERY", "{bad}");
    }
    // Handlers are configured but `aip service provision` has not created the dispatch table: say so instead of reporting zero.
    assert_eq!(fixture.status(300).await.unwrap_err()["code"], "OUTBOX_UNAVAILABLE");
    fixture.install_dispatch_table().await;
    assert_eq!(fixture.status(300).await.unwrap()["stalledTopics"], 0);
    // No handlers: an empty, successful answer.
    fixture.configure(json!([]));
    let status = fixture.status(300).await.unwrap();
    assert_eq!((status["ok"].clone(), status["topics"].clone(), status["stalledTopics"].clone()), (json!(true), json!([]), json!(0)));
}
