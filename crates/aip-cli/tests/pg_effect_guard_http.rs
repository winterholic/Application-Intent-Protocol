//! BIZ-01 (effect half) on PostgreSQL through the real `aip service serve` server: `when` on every transition effect kind
//! (create, update, delete, notify), with the transition's declared `input` readable in the guard. A false guard skips only that effect;
//! `allow`, validation and the rollback on a later failing effect are unchanged. Two unrelated domains (fulfilment and library loans) each
//! run every effect kind with the guard true and false, an input-referencing guard, a later failure that rolls everything back, and a caller
//! who is not allowed and must leave no trace.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use rsa::{RsaPrivateKey, pkcs1::EncodeRsaPrivateKey, traits::PublicKeyParts};
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

const DB: &str = aip_test_support::test_database_url!();
const ORIGIN: &str = "https://app.example.com";

/// Domain 1: order fulfilment. `settle` reads the declared `qty` in three guards and a row flag in the fourth.
const FULFILMENT: &str = r#"
actor Member
resource Member { fields { id: Id; name: Text } rows read when true }
resource Stock { fields { id: Id; low: Int(0..1000) } rows read when true }
resource Receipt { fields { id: Id; purchase: Purchase; qty: Int(1..100) } rows read when true }
resource Hold { fields { id: Id; purchase: Purchase } rows read when true }

resource Purchase {
  fields { id: Id; owner: Member; stock: Stock; rush: Bool; done: Bool }
  rows read when true
  transition settle {
    input { qty: Int(1..100) }
    from done = false
    allow owner = actor
    to done = true
    create Receipt when input.qty >= 10 { purchase = this.id; qty = input.qty }
    update Stock when input.qty < 10 where id = this.stock { low = low + 1 }
    delete Hold when this.rush = false where purchase = this.id
    notify owner "settled" when input.qty >= 10
  }
  transition settleStrict {
    input { qty: Int(1..100) }
    from done = false
    allow owner = actor
    to done = true
    create Receipt when input.qty >= 10 { purchase = this.id; qty = input.qty }
    notify owner "strict" when input.qty >= 10
    update Stock where id = this.stock { low = low + 1 }
  }
  transition tidy {
    from done = false
    allow owner = actor
    to done = true
    delete Hold when this.rush = false where purchase = this.id
    create Receipt when this.rush = true { purchase = this.id; qty = 1 }
    notify owner "rushed" when this.rush = true
  }
  expose apply settle { target id; bulk maxRows 1 }
  expose apply settleStrict { target id; bulk maxRows 1 }
  expose apply tidy { target id; bulk maxRows 3 }
}
"#;

/// Domain 2: library loans. The `update` guard reads the absence of waiters, which makes the transition SERIALIZABLE.
const LIBRARY: &str = r#"
actor Reader
resource Reader { fields { id: Id; name: Text } rows read when true }
resource Book { fields { id: Id; copies: Int(0..50) } rows read when true }
resource Waiter { fields { id: Id; book: Book } rows read when true }
resource Fine { fields { id: Id; loan: Loan; cents: Int(1..10000) } rows read when true }
resource Reminder { fields { id: Id; loan: Loan } rows read when true }

predicate noWaiters(b: Book) = not exists Waiter where book = b

resource Loan {
  fields { id: Id; reader: Reader; book: Book; returned: Bool; overdue: Bool }
  rows read when true
  transition giveBack {
    input { days: Int(1..365) }
    from returned = false
    allow reader = actor
    to returned = true
    create Fine when input.days > 14 { loan = this.id; cents = 100 }
    update Book when noWaiters(this.book) where id = this.book { copies = copies + 1 }
    delete Reminder when this.overdue = false where loan = this.id
    notify reader "late" when input.days > 14 and this.overdue = true
  }
  transition giveBackStrict {
    input { days: Int(1..365) }
    from returned = false
    allow reader = actor
    to returned = true
    create Fine when input.days > 14 { loan = this.id; cents = 100 }
    update Book where id = this.book { copies = copies + 1 }
  }
  expose apply giveBack { target id; bulk maxRows 1 }
  expose apply giveBackStrict { target id; bulk maxRows 1 }
}
"#;

/// Domain 3: ticket handling. Guards that differ per row in one bulk request, a guard that is NULL on some rows, and a guard that reads the
/// pre-transition `phase` while the created row's value reads the post-transition one.
const TICKETS: &str = r#"
actor Member
enum Phase { OPEN, DONE }
resource Member { fields { id: Id; name: Text } rows read when true }
resource Trail { fields { id: Id; ticket: Ticket; phase: Phase } rows read when true }
resource Mark { fields { id: Id; ticket: Ticket } rows read when true }

resource Ticket {
  fields { id: Id; owner: Member; phase: Phase; urgent: Bool; weight: Int(0..100)? }
  rows read when true
  transition close {
    from phase = OPEN
    allow owner = actor
    to phase = DONE
    create Trail when this.phase = OPEN { ticket = this.id; phase = this.phase }
  }
  transition sweep {
    from phase = OPEN
    allow owner = actor
    to phase = DONE
    create Trail when this.urgent = true { ticket = this.id; phase = this.phase }
    delete Mark when this.urgent = false where ticket = this.id
    notify owner "sweep" when this.urgent = true
  }
  transition weigh {
    from phase = OPEN
    allow owner = actor
    to phase = DONE
    create Trail when this.weight > 5 { ticket = this.id; phase = this.phase }
    delete Mark when this.weight > 5 where ticket = this.id
    notify owner "weighed" when this.weight > 5
  }
  expose apply close { target id; bulk maxRows 1 }
  expose apply sweep { target id; bulk maxRows 4 }
  expose apply weigh { target id; bulk maxRows 4 }
}
"#;

async fn service(config: &Path, args: &[&str]) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_aip"));
    child.arg("service");
    if args.first() == Some(&"principal") {
        child.arg("principal").arg("--config").arg(config).args(&args[1..]);
    } else {
        child.args(args).arg("--config").arg(config);
    }
    let output = child.env("AIP_TEST_DATABASE", DB).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).unwrap()
}

async fn post(address: &str, path: &str, headers: &[(&str, &str)], body: &Value) -> Value {
    let text = body.to_string();
    let extra: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();
    let mut socket = tokio::net::TcpStream::connect(address).await.expect("connect");
    socket
        .write_all(format!("POST {path} HTTP/1.1\r\nHost: {address}\r\n{extra}Content-Length: {}\r\n\r\n{text}", text.len()).as_bytes())
        .await
        .unwrap();
    let mut response = String::new();
    tokio::time::timeout(Duration::from_secs(30), socket.read_to_string(&mut response)).await.expect("response deadline").expect("read response");
    let (_, body) = response.split_once("\r\n\r\n").expect("HTTP response");
    serde_json::from_str(body).unwrap_or_else(|_| json!({"raw": body}))
}

struct Server {
    address: String,
    fingerprint: String,
    tokens: Vec<(String, String)>,
    _child: tokio::process::Child,
}

impl Server {
    async fn apply(&self, subject: &str, key: &str, request: Value) -> Value {
        let token = self.tokens.iter().find(|(name, _)| name == subject).map(|(_, token)| token.clone()).unwrap();
        let bearer = format!("Bearer {token}");
        let headers = [("x-aip-contract", self.fingerprint.as_str()), ("Origin", ORIGIN), ("Authorization", bearer.as_str())];
        post(&self.address, "/apply", &headers, &json!({"key": key, "request": request})).await
    }

    /// One transition apply on one row.
    async fn transition(&self, subject: &str, key: &str, name: &str, id: i64, input: Option<Value>) -> Value {
        let mut request = json!({"apply": name, "target": {"ids": [id.to_string()]}});
        if let Some(input) = input {
            request["input"] = input;
        }
        self.apply(subject, key, request).await
    }
}

fn code(reply: &Value) -> String {
    reply["error"]["code"].as_str().or_else(|| reply["code"].as_str()).unwrap_or("").to_owned()
}

fn succeeded(reply: &Value) -> bool {
    reply["ok"] == true || (reply.get("error").is_none() && reply.get("code").is_none() && reply.get("raw").is_none())
}

async fn rows(db: &spike_v2_read::OwnedConnection, schema: &str, table: &str) -> Vec<Value> {
    db.query(&format!("SELECT row_to_json(t)::text FROM {schema}.{table} t ORDER BY id"), &[])
        .await
        .unwrap()
        .iter()
        .map(|row| serde_json::from_str(row.get::<_, &str>(0)).unwrap())
        .collect()
}

/// Boots `aip service serve` on a fresh schema, seeds rows, binds `(subject, actor id)` principals and runs `scenario`.
async fn run<F, Fut>(app: &str, seed: &str, principals: &[(&str, i64)], scenario: F)
where
    F: FnOnce(Server, spike_v2_read::OwnedConnection, String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let dir = tempfile::tempdir().unwrap();
    let schema = format!("aip_eg_{}", uuid::Uuid::new_v4().simple());
    let config = dir.path().join("service.json");
    let file = dir.path().join("app.aip");
    std::fs::write(&file, app).unwrap();
    let private = RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
    let public = private.to_public_key();
    let n = URL_SAFE_NO_PAD.encode(public.n().to_bytes_be());
    let e = URL_SAFE_NO_PAD.encode(public.e().to_bytes_be());
    std::fs::write(dir.path().join("jwks.json"), json!({"keys":[{"kty":"RSA","kid":"current","alg":"RS256","use":"sig","n":n,"e":e}]}).to_string())
        .unwrap();
    std::fs::write(
        &config,
        json!({"schema":schema,"database_url_env":"AIP_TEST_DATABASE","listen":"127.0.0.1:0","wire":"decimal","allowed_origins":[ORIGIN],
            "auth":{"issuer":"https://issuer.example","audience":"aip-api","jwks":{"kind":"file","path":"jwks.json"}}})
        .to_string(),
    )
    .unwrap();
    service(&config, &["init", file.to_str().unwrap()]).await;
    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&seed.replace("{S}", &schema)).await.unwrap();
    for (subject, actor) in principals {
        service(&config, &["principal", "bind", "--subject", subject, "--actor", &actor.to_string()]).await;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
    let mut header = Header::new(Algorithm::RS256);
    header.typ = Some("at+jwt".into());
    header.kid = Some("current".into());
    let der = private.to_pkcs1_der().unwrap();
    let key = EncodingKey::from_rsa_der(der.as_bytes());
    let token_for = |subject: &str| {
        let claims = json!({"iss":"https://issuer.example","aud":"aip-api","sub":subject,"iat":now,"nbf":now,"exp":now+300});
        encode(&header, &claims, &key).unwrap()
    };
    let mut child = Command::new(env!("CARGO_BIN_EXE_aip"))
        .args(["service", "serve"])
        .arg(&file)
        .arg("--config")
        .arg(&config)
        .env("AIP_TEST_DATABASE", DB)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    tokio::time::timeout(Duration::from_secs(20), reader.read_line(&mut line)).await.unwrap().unwrap();
    let listening: Value = serde_json::from_str(&line).expect("server started");
    let server = Server {
        address: listening["address"].as_str().unwrap().to_owned(),
        fingerprint: listening["fingerprint"].as_str().unwrap().to_owned(),
        tokens: principals.iter().map(|(subject, _)| (subject.to_string(), token_for(subject))).collect(),
        _child: child,
    };
    let verify = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    let outcome = {
        use futures_util::FutureExt;
        std::panic::AssertUnwindSafe(scenario(server, verify, schema.clone())).catch_unwind().await
    };
    let _ = db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await;
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
}

fn flag(row: &Value, field: &str) -> bool {
    row[field].as_bool().unwrap_or_else(|| panic!("{field} in {row}"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn fulfilment_effect_guards_read_declared_input_and_skip_only_their_effect() {
    let seed = "INSERT INTO {S}.member(id,name) VALUES (42,'a'),(99,'b');
        INSERT INTO {S}.stock(id,low) VALUES (1,0),(2,1000);
        INSERT INTO {S}.purchase(id,owner_id,stock_id,rush,done) VALUES (1,42,1,false,false),(2,42,1,true,false),(3,42,1,false,false),(4,42,2,false,false),(5,42,1,false,false),(6,42,1,false,false),(7,42,1,true,false);
        INSERT INTO {S}.hold(id,purchase_id) VALUES (1,1),(2,2),(3,3),(5,5),(6,6),(7,7);";
    run(FULFILMENT, seed, &[("user-42", 42), ("user-99", 99)], |server, db, schema| async move {
        let s = schema.as_str();
        // 1. qty 20 on a non-rush purchase: create (input guard true) runs, update (input guard false) is skipped,
        //    delete (row guard true) runs, notify (input guard true) runs.
        let first = server.transition("user-42", "g1", "Purchase.settle", 1, Some(json!({"qty": 20}))).await;
        assert!(succeeded(&first), "{first}");
        let receipts = rows(&db, s, "receipt").await;
        assert_eq!(receipts.len(), 1, "{receipts:?}");
        assert_eq!((receipts[0]["purchase_id"].as_i64(), receipts[0]["qty"].as_i64()), (Some(1), Some(20)), "the guarded create copies the input");
        assert_eq!(rows(&db, s, "stock").await[0]["low"], 0, "update guard `input.qty < 10` is false: skipped");
        assert_eq!(rows(&db, s, "hold").await.iter().filter(|h| h["purchase_id"] == 1).count(), 0, "delete guard true: the hold is gone");
        let outbox = rows(&db, s, "aip_outbox").await;
        assert_eq!(outbox.len(), 1, "{outbox:?}");
        assert_eq!((outbox[0]["topic"].as_str(), outbox[0]["recipient_id"].as_i64()), (Some("settled"), Some(42)));
        assert!(flag(&rows(&db, s, "purchase").await[0], "done"));

        // 2. qty 5 on a rush purchase: every guard flips. create and notify skipped, update runs, delete skipped.
        let second = server.transition("user-42", "g2", "Purchase.settle", 2, Some(json!({"qty": 5}))).await;
        assert!(succeeded(&second), "{second}");
        assert_eq!(rows(&db, s, "receipt").await.len(), 1, "create guard false: no second receipt");
        assert_eq!(rows(&db, s, "stock").await[0]["low"], 1, "update guard true: low + 1");
        assert_eq!(rows(&db, s, "hold").await.iter().filter(|h| h["purchase_id"] == 2).count(), 1, "delete guard false: the hold stays");
        assert_eq!(rows(&db, s, "aip_outbox").await.len(), 1, "notify guard false: no second notification");
        assert!(flag(&rows(&db, s, "purchase").await[1], "done"), "the transition itself still applied");

        // 3. A guard on the edge: qty 10 is `>= 10` (create, notify) and not `< 10` (update).
        let edge = server.transition("user-42", "g3", "Purchase.settle", 5, Some(json!({"qty": 10}))).await;
        assert!(succeeded(&edge), "{edge}");
        assert_eq!(rows(&db, s, "receipt").await.len(), 2);
        assert_eq!(rows(&db, s, "stock").await[0]["low"], 1);
        assert_eq!(rows(&db, s, "aip_outbox").await.len(), 2);

        // 4. An effect without input in its guard: row flags only, every kind guarded.
        let tidy = server.transition("user-42", "g4", "Purchase.tidy", 3, None).await;
        assert!(succeeded(&tidy), "{tidy}");
        assert_eq!(rows(&db, s, "hold").await.iter().filter(|h| h["purchase_id"] == 3).count(), 0, "row guard true on delete");
        assert_eq!(rows(&db, s, "receipt").await.len(), 2, "row guard false on create (not rush)");
        assert_eq!(rows(&db, s, "aip_outbox").await.len(), 2, "row guard false on notify (not rush)");

        // 4b. One request over two rows: the guard is decided per row, so the effect runs for the rush row only and the delete for the other.
        let both = server.apply("user-42", "g4b", json!({"apply": "Purchase.tidy", "target": {"ids": ["6", "7"]}})).await;
        assert!(succeeded(&both), "{both}");
        let receipts = rows(&db, s, "receipt").await;
        assert_eq!(receipts.iter().filter(|r| r["purchase_id"] == 7).count(), 1, "rush row: create guard true");
        assert_eq!(receipts.iter().filter(|r| r["purchase_id"] == 6).count(), 0, "non-rush row: create guard false");
        assert_eq!(receipts.len(), 3);
        let holds = rows(&db, s, "hold").await;
        assert_eq!(holds.iter().filter(|h| h["purchase_id"] == 6).count(), 0, "non-rush row: delete guard true");
        assert_eq!(holds.iter().filter(|h| h["purchase_id"] == 7).count(), 1, "rush row: delete guard false");
        let outbox = rows(&db, s, "aip_outbox").await;
        assert_eq!((outbox.len(), outbox[2]["topic"].as_str(), outbox[2]["source_id"].as_i64()), (3, Some("rushed"), Some(7)));

        // 5. The same key replays the first answer and changes nothing.
        let replay = server.transition("user-42", "g1", "Purchase.settle", 1, Some(json!({"qty": 20}))).await;
        assert_eq!(code(&replay), code(&first));
        assert_eq!(rows(&db, s, "receipt").await.len(), 3);
        assert_eq!(rows(&db, s, "aip_outbox").await.len(), 3);

        // 6. Unauthorized: a caller who is not the owner is refused by `allow` before any guard matters. Nothing changes.
        let (receipts, outbox, holds) = (rows(&db, s, "receipt").await, rows(&db, s, "aip_outbox").await, rows(&db, s, "hold").await);
        let forbidden = server.transition("user-99", "g5", "Purchase.settle", 4, Some(json!({"qty": 20}))).await;
        assert_eq!(code(&forbidden), "WIRE.FORBIDDEN", "{forbidden}");
        assert_eq!((rows(&db, s, "receipt").await, rows(&db, s, "aip_outbox").await, rows(&db, s, "hold").await), (receipts, outbox, holds));
        assert!(!flag(&rows(&db, s, "purchase").await[3], "done"));

        // 7. Validation is unchanged: the declared input is still required and range-checked, before any effect.
        for (key, input) in [("g6", json!({"qty": 0})), ("g7", json!({"qty": 101})), ("g8", json!({})), ("g9", json!({"qty": "20"}))] {
            let refused = server.transition("user-42", key, "Purchase.settle", 4, Some(input.clone())).await;
            assert!(!succeeded(&refused), "{input}: {refused}");
        }
        let missing = server.transition("user-42", "g10", "Purchase.settle", 4, None).await;
        assert!(!succeeded(&missing), "{missing}");
        assert_eq!(rows(&db, s, "receipt").await.len(), 3);
        assert!(!flag(&rows(&db, s, "purchase").await[3], "done"));

        // 8. Rollback: the guarded create and notify run, then the unguarded update leaves its range. Nothing stays.
        let strict = server.transition("user-42", "g11", "Purchase.settleStrict", 4, Some(json!({"qty": 20}))).await;
        assert_eq!(code(&strict), "WIRE.BAD_VALUE", "{strict}");
        assert_eq!(rows(&db, s, "receipt").await.len(), 3, "the guarded create was rolled back");
        assert_eq!(rows(&db, s, "aip_outbox").await.len(), 3, "the guarded notify was rolled back");
        assert!(!flag(&rows(&db, s, "purchase").await[3], "done"), "the transition itself was rolled back");
        assert_eq!(rows(&db, s, "stock").await[1]["low"], 1000);
        // With a false guard the same transition commits nothing extra and still fails on the update: the failure is the update's.
        let quiet = server.transition("user-42", "g12", "Purchase.settleStrict", 4, Some(json!({"qty": 3}))).await;
        assert_eq!(code(&quiet), "WIRE.BAD_VALUE", "{quiet}");
        assert_eq!(rows(&db, s, "receipt").await.len(), 3);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn library_effect_guards_cover_absence_reads_and_compound_input_conditions() {
    let seed = "INSERT INTO {S}.reader(id,name) VALUES (7,'r'),(8,'s');
        INSERT INTO {S}.book(id,copies) VALUES (1,10),(2,10),(3,50);
        INSERT INTO {S}.waiter(id,book_id) VALUES (1,2);
        INSERT INTO {S}.loan(id,reader_id,book_id,returned,overdue) VALUES (1,7,1,false,true),(2,7,2,false,false),(3,8,1,false,false),(4,7,3,false,false),(5,7,1,false,false);
        INSERT INTO {S}.reminder(id,loan_id) VALUES (1,1),(2,2),(3,3),(4,5);";
    run(LIBRARY, seed, &[("reader-7", 7), ("reader-8", 8)], |server, db, schema| async move {
        let s = schema.as_str();
        // 1. Overdue loan returned 20 days late, nobody waits for the book: fine created (input guard), copies + 1 (absence guard true),
        //    reminder kept (`overdue = false` is false), notify sent (compound input + row guard true).
        let late = server.transition("reader-7", "l1", "Loan.giveBack", 1, Some(json!({"days": 20}))).await;
        assert!(succeeded(&late), "{late}");
        let fines = rows(&db, s, "fine").await;
        assert_eq!((fines.len(), fines[0]["loan_id"].as_i64(), fines[0]["cents"].as_i64()), (1, Some(1), Some(100)), "{fines:?}");
        assert_eq!(rows(&db, s, "book").await[0]["copies"], 11);
        assert_eq!(rows(&db, s, "reminder").await.iter().filter(|r| r["loan_id"] == 1).count(), 1);
        let outbox = rows(&db, s, "aip_outbox").await;
        assert_eq!((outbox.len(), outbox[0]["topic"].as_str(), outbox[0]["recipient_id"].as_i64()), (1, Some("late"), Some(7)), "{outbox:?}");

        // 2. Timely loan, but another reader waits for the book: no fine, copies unchanged (absence guard false),
        //    reminder deleted (`overdue = false` true), no notify.
        let timely = server.transition("reader-7", "l2", "Loan.giveBack", 2, Some(json!({"days": 3}))).await;
        assert!(succeeded(&timely), "{timely}");
        assert_eq!(rows(&db, s, "fine").await.len(), 1);
        assert_eq!(rows(&db, s, "book").await[1]["copies"], 10, "a waiter exists, so the copy is not put back on the shelf");
        assert_eq!(rows(&db, s, "reminder").await.iter().filter(|r| r["loan_id"] == 2).count(), 0);
        assert_eq!(rows(&db, s, "aip_outbox").await.len(), 1);

        // 3. Late but not flagged overdue: the fine is created, the compound notify guard is false on its row half.
        let mixed = server.transition("reader-7", "l3", "Loan.giveBack", 5, Some(json!({"days": 30}))).await;
        assert!(succeeded(&mixed), "{mixed}");
        assert_eq!(rows(&db, s, "fine").await.len(), 2);
        assert_eq!(rows(&db, s, "aip_outbox").await.len(), 1, "input half true, row half false: skipped");
        assert_eq!(rows(&db, s, "book").await[0]["copies"], 12);

        // 4. Unauthorized: loan 3 belongs to reader 8.
        let (fines, books, reminders) = (rows(&db, s, "fine").await, rows(&db, s, "book").await, rows(&db, s, "reminder").await);
        let forbidden = server.transition("reader-7", "l4", "Loan.giveBack", 3, Some(json!({"days": 40}))).await;
        assert_eq!(code(&forbidden), "WIRE.FORBIDDEN", "{forbidden}");
        assert_eq!((rows(&db, s, "fine").await, rows(&db, s, "book").await, rows(&db, s, "reminder").await), (fines, books, reminders));
        assert!(!flag(&rows(&db, s, "loan").await[2], "returned"));

        // 5. Bad input is refused before any guard runs.
        for (key, input) in [("l5", json!({"days": 0})), ("l6", json!({"days": 366})), ("l7", json!({}))] {
            let refused = server.transition("reader-8", key, "Loan.giveBack", 3, Some(input.clone())).await;
            assert!(!succeeded(&refused), "{input}: {refused}");
        }
        assert!(!flag(&rows(&db, s, "loan").await[2], "returned"));

        // 6. Rollback: the guarded fine is created, then the unguarded copies + 1 leaves Int(0..50). Everything is undone.
        let strict = server.transition("reader-7", "l8", "Loan.giveBackStrict", 4, Some(json!({"days": 20}))).await;
        assert_eq!(code(&strict), "WIRE.BAD_VALUE", "{strict}");
        assert_eq!(rows(&db, s, "fine").await.len(), 2, "the guarded create was rolled back");
        assert!(!flag(&rows(&db, s, "loan").await[3], "returned"));
        assert_eq!(rows(&db, s, "book").await[2]["copies"], 50);
    })
    .await;
}

const TICKET_SEED: &str = "INSERT INTO {S}.member(id,name) VALUES (5,'m');
    INSERT INTO {S}.ticket(id,owner_id,phase,urgent,weight) VALUES (1,5,'OPEN',true,9),(2,5,'OPEN',false,NULL),(3,5,'OPEN',true,5),(4,5,'OPEN',false,6),(5,5,'OPEN',false,1);
    INSERT INTO {S}.mark(id,ticket_id) VALUES (1,1),(2,2),(3,3),(4,4),(5,5);";

fn ids_of(rows: &[Value], column: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = rows.iter().map(|row| row[column].as_i64().unwrap()).collect();
    ids.sort_unstable();
    ids
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bulk_transition_decides_each_effect_guard_per_row_for_create_delete_and_notify() {
    run(TICKETS, TICKET_SEED, &[("member-5", 5)], |server, db, schema| async move {
        let s = schema.as_str();
        // Rows 1 and 3 are urgent, 2 and 4 are not. One request judges all four rows and each guard decides per row.
        let reply = server.apply("member-5", "t1", json!({"apply": "Ticket.sweep", "target": {"ids": ["1", "2", "3", "4"]}})).await;
        assert!(succeeded(&reply), "{reply}");
        assert_eq!(ids_of(&rows(&db, s, "trail").await, "ticket_id"), vec![1, 3], "create ran for the urgent rows only");
        assert_eq!(
            ids_of(&rows(&db, s, "mark").await, "ticket_id"),
            vec![1, 3, 5],
            "delete ran for the non-urgent rows only (row 5 was not in the request)"
        );
        let outbox = rows(&db, s, "aip_outbox").await;
        assert_eq!(ids_of(&outbox, "source_id"), vec![1, 3], "notify went out for the urgent rows only: {outbox:?}");
        assert!(outbox.iter().all(|row| row["topic"] == "sweep" && row["recipient_id"] == 5), "{outbox:?}");
        let tickets = rows(&db, s, "ticket").await;
        assert_eq!(tickets.iter().filter(|t| t["phase"] == "DONE").count(), 4, "the transition applied to every judged row");
        assert_eq!(tickets[4]["phase"], "OPEN");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_null_effect_guard_skips_the_effect_for_that_row_only() {
    run(TICKETS, TICKET_SEED, &[("member-5", 5)], |server, db, schema| async move {
        let s = schema.as_str();
        // weight: row 1 = 9 (true), row 2 = NULL (unknown), row 3 = 5 (false), row 4 = 6 (true). Unknown is not true: row 2 skips like row 3.
        let reply = server.apply("member-5", "t2", json!({"apply": "Ticket.weigh", "target": {"ids": ["1", "2", "3", "4"]}})).await;
        assert!(succeeded(&reply), "{reply}");
        assert_eq!(ids_of(&rows(&db, s, "trail").await, "ticket_id"), vec![1, 4], "create skipped on NULL and on false");
        assert_eq!(ids_of(&rows(&db, s, "mark").await, "ticket_id"), vec![2, 3, 5], "delete skipped on NULL and on false");
        assert_eq!(ids_of(&rows(&db, s, "aip_outbox").await, "source_id"), vec![1, 4], "notify skipped on NULL and on false");
        let tickets = rows(&db, s, "ticket").await;
        assert_eq!(tickets.iter().filter(|t| t["phase"] == "DONE").count(), 4, "a NULL guard never blocks the transition itself");

        // The single NULL row alone: nothing runs and the request still succeeds.
        let only = server.apply("member-5", "t3", json!({"apply": "Ticket.weigh", "target": {"ids": ["5"]}})).await;
        assert!(succeeded(&only), "{only}");
        assert_eq!(ids_of(&rows(&db, s, "trail").await, "ticket_id"), vec![1, 4], "weight 1 is false: still no trail");
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_guard_reads_the_pre_transition_row_while_a_created_value_reads_the_post_transition_row() {
    run(TICKETS, TICKET_SEED, &[("member-5", 5)], |server, db, schema| async move {
        let s = schema.as_str();
        // `close` sets phase = DONE. The guard `this.phase = OPEN` is true only on the pre-transition row, so the trail exists;
        // its `phase = this.phase` is copied after the update, so it holds DONE.
        let reply = server.transition("member-5", "t4", "Ticket.close", 1, None).await;
        assert!(succeeded(&reply), "{reply}");
        let trails = rows(&db, s, "trail").await;
        assert_eq!(trails.len(), 1, "guard read the pre-transition OPEN: {trails:?}");
        assert_eq!((trails[0]["ticket_id"].as_i64(), trails[0]["phase"].as_str()), (Some(1), Some("DONE")), "value read the post-transition row");
    })
    .await;
}
