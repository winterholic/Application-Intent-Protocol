//! BIZ-02 boundary, failure-injection and concurrency matrix for the existing synchronous bulk `expose apply ... bulk maxRows N`
//! on PostgreSQL through the real `aip service serve` server. A batch is one unit: either every target changes with every effect
//! or nothing is left behind. Two unrelated domains: invoice approval (create + update + notify effects, `id` and `where`
//! targets) and seat booking (a shared counter with a declared range, and a bounded `update many` effect).
//!
//! No new behaviour is asserted: every expectation below is what `spec/definition-syntax.md` (expose apply, update many) and
//! `engine/aip-write` already document or implement. Where a case only records what the server does today, the comment says so.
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

/// Domain 1: invoice approval. Every approved invoice creates a receipt, raises its own ledger's counter and notifies its owner.
const INVOICES: &str = r#"
actor Member
resource Member { fields { id: Id; name: Text } rows read when true }
resource Ledger { fields { id: Id; approved: Int(0..1000) } rows read when true }
resource Receipt { fields { id: Id; invoice: Invoice } rows read when true }

resource Invoice {
  fields { id: Id; owner: Member; ledger: Ledger; done: Bool; tag: Text(1..8) }
  rows read when true
  expose read { select id, done, tag; filter tag.eq; sort id; budget { rows 100; depth 1; deadline 2s; cost 2000 } }
  transition approve {
    from done = false
    allow owner = actor
    to done = true
    create Receipt { invoice = this.id }
    update Ledger where id = this.ledger { approved = approved + 1 }
    notify owner "approved"
  }
  expose apply approve { target id, where; bulk maxRows 4 }
}
"#;

/// Domain 2: seat booking. Every seat has its own `Slot` (`taken` may not pass 1) and its passes; `update many Pass maxRows 3`
/// is bounded over all parents of one request together. `plain` updates the seat's `Show`, which many seats share.
const SEATS: &str = r#"
actor Member
resource Member { fields { id: Id; name: Text } rows read when true }
resource Show { fields { id: Id; taken: Int(0..20) } rows read when true }
resource Slot { fields { id: Id; taken: Int(0..1) } rows read when true }
resource Pass { fields { id: Id; seat: Seat; used: Bool } rows read when true }

resource Seat {
  fields { id: Id; show: Show; slot: Slot; holder: Member; booked: Bool }
  rows read when true
  transition book {
    from booked = false
    allow holder = actor
    to booked = true
    update Slot where id = this.slot { taken = taken + 1 }
    update many Pass maxRows 3 where seat = this.id { used = true }
  }
  transition plain {
    from booked = false
    allow holder = actor
    to booked = true
    update Show where id = this.show { taken = taken + 1 }
  }
  expose apply book { target id; bulk maxRows 3 }
  expose apply plain { target id; bulk maxRows 5 }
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

    async fn ids(&self, subject: &str, key: &str, apply: &str, ids: &[i64]) -> Value {
        self.apply(subject, key, json!({"apply": apply, "target": {"ids": ids.iter().map(ToString::to_string).collect::<Vec<_>>()}})).await
    }

    async fn filter(&self, subject: &str, key: &str, apply: &str, tag: &str) -> Value {
        self.apply(subject, key, json!({"apply": apply, "target": {"where": [{"field": "tag", "op": "eq", "value": tag}]}})).await
    }
}

fn code(reply: &Value) -> String {
    reply["error"]["code"].as_str().or_else(|| reply["code"].as_str()).unwrap_or("").to_owned()
}

fn succeeded(reply: &Value) -> bool {
    reply["ok"] == true || (reply.get("error").is_none() && reply.get("code").is_none() && reply.get("raw").is_none())
}

/// Every row of every table in `tables`, so that "nothing was left behind" is an equality, not a count.
async fn state(db: &spike_v2_read::OwnedConnection, schema: &str, tables: &[&str]) -> Vec<(String, Vec<String>)> {
    let mut all = vec![];
    for table in tables {
        let rows = db
            .query(&format!("SELECT row_to_json(t)::text FROM {schema}.{table} t ORDER BY row_to_json(t)::text"), &[])
            .await
            .unwrap()
            .iter()
            .map(|row| row.get::<_, String>(0))
            .collect();
        all.push((table.to_string(), rows));
    }
    all
}

async fn count(db: &spike_v2_read::OwnedConnection, sql: &str) -> i64 {
    db.query_one(sql, &[]).await.unwrap().get(0)
}

/// Boots `aip service serve` on a fresh schema, seeds rows, binds `(subject, actor id)` principals and runs `scenario`.
async fn run<F, Fut>(app: &str, seed: &str, principals: &[(&str, i64)], scenario: F)
where
    F: FnOnce(Server, spike_v2_read::OwnedConnection, String) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let dir = tempfile::tempdir().unwrap();
    let schema = format!("aip_bulk_{}", uuid::Uuid::new_v4().simple());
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
        let claims = json!({"iss":"https://issuer.example","aud":"aip-api","sub":subject,"iat":now,"nbf":now,"exp":now+600});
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

const INVOICE_TABLES: &[&str] = &["invoice", "receipt", "ledger", "aip_outbox", "aip_idem"];

/// Invoices 1..=80 (owner 42), each with its own ledger of the same id, invoice 101 (owner 99), invoice 102 (owner 42, already
/// done), and invoices 90 and 91 moved onto the shared ledger 200.
fn invoice_seed() -> String {
    "INSERT INTO {S}.member(id,name) VALUES (42,'a'),(99,'b');
     INSERT INTO {S}.ledger(id,approved) SELECT g,0 FROM generate_series(1,91) g;
     INSERT INTO {S}.ledger(id,approved) VALUES (101,0),(102,1),(200,0);
     INSERT INTO {S}.invoice(id,owner_id,ledger_id,done,tag) SELECT g,42,g,false,CASE WHEN g<=4 THEN 'four' WHEN g<=9 THEN 'five' ELSE 'rest' END FROM generate_series(1,91) g;
     UPDATE {S}.invoice SET ledger_id=200 WHERE id IN (90,91);
     INSERT INTO {S}.invoice(id,owner_id,ledger_id,done,tag) VALUES (101,99,101,false,'theirs'),(102,42,102,true,'old');"
        .to_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invoice_batches_are_all_or_nothing_at_the_limit_edges_and_for_every_kind_of_bad_item() {
    run(INVOICES, &invoice_seed(), &[("user-42", 42), ("user-99", 99)], |server, db, schema| async move {
        let s = schema.as_str();
        let pristine = state(&db, s, INVOICE_TABLES).await;
        let fingerprint = |reply: &Value| (succeeded(reply), code(reply));

        // maxRows 4: three, four and five targets. Three and four commit with every effect; five is refused whole.
        let three = server.ids("user-42", "edge-3", "Invoice.approve", &[1, 2, 3]).await;
        assert!(succeeded(&three), "{three}");
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.invoice WHERE done AND id<=3")).await, 3);
        let four = server.ids("user-42", "edge-4", "Invoice.approve", &[4, 5, 6, 7]).await;
        assert!(succeeded(&four), "{four}");
        let after_ok = state(&db, s, INVOICE_TABLES).await;
        assert_eq!(
            count(&db, &format!("SELECT coalesce(sum(approved),0)::bigint FROM {s}.ledger WHERE id<=80")).await,
            7,
            "one ledger update per approved invoice"
        );
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.receipt")).await, 7);
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.aip_outbox")).await, 7);
        let five = server.ids("user-42", "edge-5", "Invoice.approve", &[8, 9, 10, 11, 12]).await;
        assert_eq!(code(&five), "WIRE.BULK_LIMIT", "{five}");
        assert_eq!(state(&db, s, INVOICE_TABLES).await, after_ok, "the limit is checked before any row is touched");

        // Shape refusals, all before any row is touched. The limit is read before duplicates, so an oversized list with a
        // duplicate reports the limit.
        for (key, ids, expected) in [
            ("shape-empty", json!([]), "WIRE.BAD_REQUEST"),
            ("shape-dup", json!(["20", "20"]), "WIRE.DUPLICATE_TARGET"),
            ("shape-dup-at-limit", json!(["20", "21", "22", "20"]), "WIRE.DUPLICATE_TARGET"),
            ("shape-dup-over-limit", json!(["20", "21", "22", "23", "20"]), "WIRE.BULK_LIMIT"),
            ("shape-missing", json!(["20", "9999"]), "WIRE.MISSING_TARGET"),
            ("shape-missing-first", json!(["9999", "20", "21"]), "WIRE.MISSING_TARGET"),
            ("shape-missing-last", json!(["20", "21", "9999"]), "WIRE.MISSING_TARGET"),
        ] {
            let reply = server.apply("user-42", key, json!({"apply": "Invoice.approve", "target": {"ids": ids}})).await;
            assert_eq!(code(&reply), expected, "{key}: {reply}");
            assert_eq!(state(&db, s, INVOICE_TABLES).await, after_ok, "{key} left something behind");
        }
        let not_a_number = server.apply("user-42", "shape-text", json!({"apply": "Invoice.approve", "target": {"ids": ["abc"]}})).await;
        assert!(!succeeded(&not_a_number), "{not_a_number}");
        let not_an_array = server.apply("user-42", "shape-scalar", json!({"apply": "Invoice.approve", "target": {"ids": "20"}})).await;
        assert!(!succeeded(&not_an_array), "{not_an_array}");
        assert_eq!(state(&db, s, INVOICE_TABLES).await, after_ok);

        // One bad item at every position of a full batch decides the whole batch, and the error is the same wherever it sits.
        // 102 is already done (INVALID_STATE), 101 belongs to someone else (FORBIDDEN for user-42), 9999 does not exist.
        for (bad, expected) in [(102, "WIRE.INVALID_STATE"), (101, "WIRE.FORBIDDEN"), (9999, "WIRE.MISSING_TARGET")] {
            for position in 0..4 {
                let mut ids = vec![20, 21, 22];
                ids.insert(position, bad);
                let reply = server.ids("user-42", &format!("bad-{bad}-{position}"), "Invoice.approve", &ids).await;
                assert_eq!(code(&reply), expected, "bad item {bad} at position {position}: {reply}");
                assert_eq!(state(&db, s, INVOICE_TABLES).await, after_ok, "bad item {bad} at position {position} left something behind");
            }
        }
        // Already-approved rows are not silently skipped: a batch naming an approved invoice is refused, even when it is the only bad item.
        let again = server.ids("user-42", "bad-again", "Invoice.approve", &[1, 20]).await;
        assert_eq!(code(&again), "WIRE.INVALID_STATE", "{again}");
        assert_eq!(state(&db, s, INVOICE_TABLES).await, after_ok);
        // A caller who may not touch any item learns nothing beyond the refusal, and nothing changes.
        let stranger = server.ids("user-99", "stranger", "Invoice.approve", &[20, 21]).await;
        assert_eq!(code(&stranger), "WIRE.FORBIDDEN", "{stranger}");
        assert_eq!(state(&db, s, INVOICE_TABLES).await, after_ok);

        // `where` targets obey the same bound on the matched set: a tag nothing carries matches zero rows, four rows are
        // exactly the bound and five are over it.
        let none = server.filter("user-42", "where-0", "Invoice.approve", "nothing").await;
        // Recorded, not judged: what a zero-row match answers today. It is a success with nothing changed; the only trace is the
        // idempotency journal entry of that successful request.
        let zero = fingerprint(&none);
        let without_journal = |mut all: Vec<(String, Vec<String>)>| {
            all.retain(|(table, _)| table != "aip_idem");
            all
        };
        assert_eq!(
            without_journal(state(&db, s, INVOICE_TABLES).await),
            without_journal(after_ok.clone()),
            "zero matched rows changed something: {none}"
        );
        eprintln!("zero-row where target answers {zero:?}");
        // Four matching rows is exactly the bound.
        db.batch_execute(&format!("UPDATE {s}.invoice SET tag='edge' WHERE id BETWEEN 30 AND 33")).await.unwrap();
        let exact = server.filter("user-42", "where-4", "Invoice.approve", "edge").await;
        assert!(succeeded(&exact), "{exact}");
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.invoice WHERE done AND id BETWEEN 30 AND 33")).await, 4);
        db.batch_execute(&format!("UPDATE {s}.invoice SET tag='edge5' WHERE id BETWEEN 40 AND 44")).await.unwrap();
        let before = state(&db, s, INVOICE_TABLES).await;
        let over = server.filter("user-42", "where-5b", "Invoice.approve", "edge5").await;
        assert_eq!(code(&over), "WIRE.BULK_LIMIT", "{over}");
        assert_eq!(state(&db, s, INVOICE_TABLES).await, before);
        assert_ne!(before, pristine);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_invoices_of_one_batch_cannot_share_the_row_their_update_effect_changes() {
    run(INVOICES, &invoice_seed(), &[("user-42", 42)], |server, db, schema| async move {
        let s = schema.as_str();
        let pristine = state(&db, s, INVOICE_TABLES).await;
        // Invoices 90 and 91 both point at ledger 200. A single-target `update` effect must find exactly one row per parent, so
        // the batch is refused whole (the documented `maxRows` cause of this code is not the only one: a row claimed by two
        // parents is refused too, see `effect_child_parents`). Recorded as a product fact for batch authors.
        let together = server.ids("user-42", "shared-both", "Invoice.approve", &[90, 91]).await;
        assert_eq!(code(&together), "WIRE.EFFECT_TARGET_MISSING", "{together}");
        assert_eq!(state(&db, s, INVOICE_TABLES).await, pristine, "the refused batch left nothing behind");
        // The same invoices one request at a time are fine, and the shared counter is their sum.
        for (key, id) in [("shared-90", 90), ("shared-91", 91)] {
            let reply = server.ids("user-42", key, "Invoice.approve", &[id]).await;
            assert!(succeeded(&reply), "{reply}");
        }
        assert_eq!(count(&db, &format!("SELECT approved FROM {s}.ledger WHERE id=200")).await, 2);
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.receipt WHERE invoice_id IN (90,91)")).await, 2);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_injected_database_failure_at_any_item_rolls_back_every_item_and_every_effect_and_leaves_the_key_reusable() {
    run(INVOICES, &invoice_seed(), &[("user-42", 42)], |server, db, schema| async move {
        let s = schema.as_str();
        let pristine = state(&db, s, INVOICE_TABLES).await;
        // The failure is a trigger that refuses the update of one row, so it strikes while the batch is half written.
        db.batch_execute(&format!(
            "CREATE FUNCTION {s}.refuse_row() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN RETURN NEW; END; $f$;
             CREATE TRIGGER refuse BEFORE UPDATE ON {s}.invoice FOR EACH ROW EXECUTE FUNCTION {s}.refuse_row();"
        ))
        .await
        .unwrap();
        for (round, refused) in [21, 22, 23, 24].into_iter().enumerate() {
            db.batch_execute(&format!(
                "CREATE OR REPLACE FUNCTION {s}.refuse_row() RETURNS trigger LANGUAGE plpgsql AS $f$ BEGIN IF NEW.id = {refused} THEN RAISE EXCEPTION 'injected failure'; END IF; RETURN NEW; END; $f$"
            ))
            .await
            .unwrap();
            let key = format!("inject-{round}");
            let reply = server.ids("user-42", &key, "Invoice.approve", &[21, 22, 23, 24]).await;
            assert!(!succeeded(&reply), "item {refused}: {reply}");
            eprintln!("injected failure at item {refused} answers {}", code(&reply));
            assert_eq!(state(&db, s, INVOICE_TABLES).await, pristine, "a failure at item {refused} left a row, receipt, counter, notification, journal or audit entry behind");
        }
        // Nothing was journaled for the refusals, so a repair and a retry under a key that failed before is a first request.
        db.batch_execute(&format!("DROP TRIGGER refuse ON {s}.invoice")).await.unwrap();
        let retried = server.ids("user-42", "inject-0", "Invoice.approve", &[21, 22, 23, 24]).await;
        assert!(succeeded(&retried), "{retried}");
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.invoice WHERE done AND id BETWEEN 21 AND 24")).await, 4);
        assert_eq!(count(&db, &format!("SELECT coalesce(sum(approved),0)::bigint FROM {s}.ledger WHERE id<=80")).await, 4);
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.receipt")).await, 4);

        // Replay: the same key and request answers again without a second set of effects; another request under the key conflicts.
        let after = state(&db, s, INVOICE_TABLES).await;
        let replay = server.ids("user-42", "inject-0", "Invoice.approve", &[21, 22, 23, 24]).await;
        assert!(succeeded(&replay), "{replay}");
        assert_eq!(state(&db, s, INVOICE_TABLES).await, after, "a replay changed something");
        let different = server.ids("user-42", "inject-0", "Invoice.approve", &[25, 26]).await;
        assert!(!succeeded(&different), "{different}");
        eprintln!("same key, different targets answers {}", code(&different));
        assert_eq!(state(&db, s, INVOICE_TABLES).await, after);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overlapping_invoice_batches_sent_at_once_each_commit_whole_or_not_at_all_and_never_deadlock() {
    run(INVOICES, &invoice_seed(), &[("user-42", 42)], |server, db, schema| async move {
        let s = schema.as_str();
        let server = std::sync::Arc::new(server);
        // Ten rounds on fresh rows. Round r uses invoices 10r+1..10r+5: A = [a,b,c] and B = [c,d,e] share one row, and the
        // second batch lists its ids in the opposite order, so a lock order that followed the request would deadlock.
        let mut winners = [0, 0];
        for round in 0..10_i64 {
            let base = round * 5 + 1;
            let a = [base, base + 1, base + 2];
            let b = [base + 4, base + 3, base + 2];
            let (first, second) = {
                let (s1, s2) = (server.clone(), server.clone());
                let (ka, kb) = (format!("race-a-{round}"), format!("race-b-{round}"));
                tokio::join!(
                    tokio::spawn(async move { s1.ids("user-42", &ka, "Invoice.approve", &a).await }),
                    tokio::spawn(async move { s2.ids("user-42", &kb, "Invoice.approve", &b).await })
                )
            };
            let (first, second) = (first.unwrap(), second.unwrap());
            assert_eq!(
                usize::from(succeeded(&first)) + usize::from(succeeded(&second)),
                1,
                "exactly one of two overlapping batches wins: {first} / {second}"
            );
            let loser = if succeeded(&first) { &second } else { &first };
            assert_eq!(code(loser), "WIRE.INVALID_STATE", "the loser fails on the shared row, not on a lock or a deadlock: {loser}");
            let done: Vec<i64> = db
                .query(&format!("SELECT id FROM {s}.invoice WHERE done AND id BETWEEN {base} AND {} ORDER BY id", base + 4), &[])
                .await
                .unwrap()
                .iter()
                .map(|row| row.get(0))
                .collect();
            let (want_a, want_b): (Vec<i64>, Vec<i64>) = (a.to_vec(), {
                let mut b = b.to_vec();
                b.sort();
                b
            });
            assert!(done == want_a || done == want_b, "round {round}: a mixed result {done:?} is neither batch");
            winners[usize::from(done == want_b)] += 1;
        }
        eprintln!("overlap winners A/B over 10 rounds: {winners:?}");
        // Whatever won, the effects agree with the rows: one receipt, one counter step and one notification per approved invoice.
        let done = count(&db, &format!("SELECT count(*) FROM {s}.invoice WHERE done AND id<=50")).await;
        assert_eq!(done, 30, "three invoices per round");
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.receipt")).await, done);
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.aip_outbox")).await, done);
        assert_eq!(
            count(&db, &format!("SELECT coalesce(sum(approved),0)::bigint FROM {s}.ledger WHERE id<=80")).await,
            done,
            "one counter step per approved invoice, none lost or doubled"
        );
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.ledger WHERE approved>1")).await, 0);

        // Disjoint batches in parallel both commit.
        let (x, y) = {
            let (s1, s2) = (server.clone(), server.clone());
            tokio::join!(
                tokio::spawn(async move { s1.ids("user-42", "disjoint-x", "Invoice.approve", &[51, 52, 53, 54]).await }),
                tokio::spawn(async move { s2.ids("user-42", "disjoint-y", "Invoice.approve", &[55, 56, 57, 58]).await })
            )
        };
        assert!(succeeded(&x.unwrap()) && succeeded(&y.unwrap()));
        assert_eq!(count(&db, &format!("SELECT coalesce(sum(approved),0)::bigint FROM {s}.ledger WHERE id<=80")).await, done + 8);

        // Six clients send the same four ids at once: one wins, five are refused as already done, effects are applied once.
        let mut tasks = vec![];
        for client in 0..6 {
            let server = server.clone();
            tasks.push(tokio::spawn(async move { server.ids("user-42", &format!("herd-{client}"), "Invoice.approve", &[59, 60, 61, 62]).await }));
        }
        let replies: Vec<Value> = futures_util::future::join_all(tasks).await.into_iter().map(Result::unwrap).collect();
        assert_eq!(replies.iter().filter(|reply| succeeded(reply)).count(), 1, "{replies:?}");
        assert!(replies.iter().filter(|reply| !succeeded(reply)).all(|reply| code(reply) == "WIRE.INVALID_STATE"), "{replies:?}");
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.receipt WHERE invoice_id BETWEEN 59 AND 62")).await, 4);
        assert_eq!(count(&db, &format!("SELECT coalesce(sum(approved),0)::bigint FROM {s}.ledger WHERE id<=80")).await, done + 12);
    })
    .await;
}

const SEAT_TABLES: &[&str] = &["seat", "show", "slot", "pass", "aip_idem"];

/// Seats 1..=14 (holder 42): 1..=6 belong to show 1 (18 of 20 places taken), 7..=14 to show 2. Every seat has its own slot; slot 3 is
/// already full. Passes: seats 1 and 2 two each, seat 4 three, seat 5 four, seats 11 and 12 two each.
fn seat_seed() -> &'static str {
    "INSERT INTO {S}.member(id,name) VALUES (42,'a'),(99,'b');
     INSERT INTO {S}.show(id,taken) VALUES (1,18),(2,0);
     INSERT INTO {S}.slot(id,taken) SELECT g,CASE WHEN g=3 THEN 1 ELSE 0 END FROM generate_series(1,14) g;
     INSERT INTO {S}.seat(id,show_id,slot_id,holder_id,booked) SELECT g,CASE WHEN g<=6 THEN 1 ELSE 2 END,g,42,false FROM generate_series(1,14) g;
     INSERT INTO {S}.pass(id,seat_id,used) VALUES (1,1,false),(2,1,false),(3,2,false),(4,2,false),(5,4,false),(6,4,false),(7,4,false),(8,5,false),(9,5,false),(10,5,false),(11,5,false),(12,11,false),(13,11,false),(14,12,false),(15,12,false);"
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seat_batches_roll_back_on_a_later_items_range_failure_and_the_bounded_many_effect_counts_all_parents_together() {
    run(SEATS, seat_seed(), &[("user-42", 42), ("user-99", 99)], |server, db, schema| async move {
        let s = schema.as_str();
        let pristine = state(&db, s, SEAT_TABLES).await;

        // maxRows 3: four seats are refused before anything is touched.
        let four = server.ids("user-42", "s-four", "Seat.book", &[7, 8, 9, 10]).await;
        assert_eq!(code(&four), "WIRE.BULK_LIMIT", "{four}");
        assert_eq!(state(&db, s, SEAT_TABLES).await, pristine);

        // Seat 3's slot is full, so the third item's update leaves its range after items 1 and 2 were written, including their
        // passes. Everything goes.
        for (key, ids) in [("s-over-last", [1, 6, 3]), ("s-over-first", [3, 1, 6]), ("s-over-middle", [1, 3, 6])] {
            let overbook = server.ids("user-42", key, "Seat.book", &ids).await;
            assert_eq!(code(&overbook), "WIRE.BAD_VALUE", "{key}: {overbook}");
            assert_eq!(state(&db, s, SEAT_TABLES).await, pristine, "{key}: a range failure left an earlier item behind");
        }
        // The same request with the failing item replaced commits as one: both slots filled and exactly their passes used.
        let two = server.ids("user-42", "s-two", "Seat.book", &[1, 6]).await;
        assert!(succeeded(&two), "{two}");
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.slot WHERE taken=1 AND id IN (1,6)")).await, 2);
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.pass WHERE used")).await, 2, "only seat 1 has passes (two)");

        // `update many ... maxRows 3` is one bound over all parents of the request.
        let exact = server.ids("user-42", "s-many-exact", "Seat.book", &[4]).await;
        assert!(succeeded(&exact), "one parent with exactly three passes is at the bound: {exact}");
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.pass WHERE used AND seat_id=4")).await, 3);
        let before = state(&db, s, SEAT_TABLES).await;
        let over = server.ids("user-42", "s-many-over", "Seat.book", &[5]).await;
        assert_eq!(code(&over), "WIRE.EFFECT_TARGET_MISSING", "four passes are over the bound of three: {over}");
        assert_eq!(state(&db, s, SEAT_TABLES).await, before, "the whole write was cancelled");
        let two_parents = server.ids("user-42", "s-many-two", "Seat.book", &[11, 12]).await;
        assert_eq!(code(&two_parents), "WIRE.EFFECT_TARGET_MISSING", "2 + 2 passes over two parents exceed 3 together: {two_parents}");
        assert_eq!(state(&db, s, SEAT_TABLES).await, before, "a bound broken by the sum of two parents cancels both");
        let one_each = server.ids("user-42", "s-many-one", "Seat.book", &[11]).await;
        assert!(succeeded(&one_each), "the same parents one at a time are within the bound: {one_each}");
        let no_passes = server.ids("user-42", "s-many-zero", "Seat.book", &[7, 8, 9]).await;
        assert!(succeeded(&no_passes), "parents without target rows are fine; zero rows is success: {no_passes}");
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.seat WHERE booked AND id IN (7,8,9)")).await, 3);

        // Another holder: the seat is not theirs, nothing changes.
        let before = state(&db, s, SEAT_TABLES).await;
        let stranger = server.ids("user-99", "s-stranger", "Seat.book", &[13]).await;
        assert_eq!(code(&stranger), "WIRE.FORBIDDEN", "{stranger}");
        assert_eq!(state(&db, s, SEAT_TABLES).await, before);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn seats_of_one_show_cannot_be_booked_in_one_batch_and_the_shared_counters_range_still_rolls_back_a_single_request() {
    run(SEATS, seat_seed(), &[("user-42", 42)], |server, db, schema| async move {
        let s = schema.as_str();
        let pristine = state(&db, s, SEAT_TABLES).await;
        // Seats 13 and 14 share show 2: one row claimed by two parents, so the batch is refused whole (as for shared ledgers).
        let shared = server.ids("user-42", "p-shared", "Seat.plain", &[13, 14]).await;
        assert_eq!(code(&shared), "WIRE.EFFECT_TARGET_MISSING", "{shared}");
        assert_eq!(state(&db, s, SEAT_TABLES).await, pristine);
        // Seats of two different shows do not collide.
        let apart = server.ids("user-42", "p-apart", "Seat.plain", &[5, 13]).await;
        assert!(succeeded(&apart), "{apart}");
        assert_eq!(count(&db, &format!("SELECT taken FROM {s}.show WHERE id=1")).await, 19);
        assert_eq!(count(&db, &format!("SELECT taken FROM {s}.show WHERE id=2")).await, 1);
        // One at a time until the show is full, then one more: the declared range refuses it and nothing of that request stays.
        let sixth = server.ids("user-42", "p-6", "Seat.plain", &[6]).await;
        assert!(succeeded(&sixth), "{sixth}");
        assert_eq!(count(&db, &format!("SELECT taken FROM {s}.show WHERE id=1")).await, 20);
        let before = state(&db, s, SEAT_TABLES).await;
        let full = server.ids("user-42", "p-full", "Seat.plain", &[1]).await;
        assert_eq!(code(&full), "WIRE.BAD_VALUE", "{full}");
        assert_eq!(state(&db, s, SEAT_TABLES).await, before);
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn overlapping_seat_batches_sent_at_once_book_whole_or_not_at_all_with_their_bounded_effects() {
    let seed = "INSERT INTO {S}.member(id,name) VALUES (42,'a');
        INSERT INTO {S}.show(id,taken) VALUES (1,0);
        INSERT INTO {S}.slot(id,taken) SELECT g,0 FROM generate_series(1,60) g;
        INSERT INTO {S}.seat(id,show_id,slot_id,holder_id,booked) SELECT g,1,g,42,false FROM generate_series(1,60) g;
        INSERT INTO {S}.pass(id,seat_id,used) SELECT g,g,false FROM generate_series(1,60) g;";
    run(SEATS, seed, &[("user-42", 42)], |server, db, schema| async move {
        let s = schema.as_str();
        let server = std::sync::Arc::new(server);
        // maxRows 3: A = [a,b,c] and B = [c,d,e] share seat c; B lists its seats in the opposite order.
        for round in 0..8_i64 {
            let base = round * 5 + 1;
            let a = [base, base + 1, base + 2];
            let b = [base + 4, base + 3, base + 2];
            let (first, second) = {
                let (s1, s2) = (server.clone(), server.clone());
                let (ka, kb) = (format!("seat-a-{round}"), format!("seat-b-{round}"));
                tokio::join!(
                    tokio::spawn(async move { s1.ids("user-42", &ka, "Seat.book", &a).await }),
                    tokio::spawn(async move { s2.ids("user-42", &kb, "Seat.book", &b).await })
                )
            };
            let (first, second) = (first.unwrap(), second.unwrap());
            assert_eq!(usize::from(succeeded(&first)) + usize::from(succeeded(&second)), 1, "round {round}: {first} / {second}");
            let loser = if succeeded(&first) { &second } else { &first };
            assert_eq!(code(loser), "WIRE.INVALID_STATE", "round {round}: {loser}");
            let booked: Vec<i64> = db
                .query(&format!("SELECT id FROM {s}.seat WHERE booked AND id BETWEEN {base} AND {} ORDER BY id", base + 4), &[])
                .await
                .unwrap()
                .iter()
                .map(|row| row.get(0))
                .collect();
            let mut want_b = b.to_vec();
            want_b.sort();
            assert!(booked == a.to_vec() || booked == want_b, "round {round}: a mixed result {booked:?}");
        }
        // The bounded effects follow the rows exactly: a slot is filled and a pass used for every booked seat and for no other.
        let booked = count(&db, &format!("SELECT count(*) FROM {s}.seat WHERE booked")).await;
        assert_eq!(booked, 24);
        assert_eq!(
            count(&db, &format!("SELECT count(*) FROM {s}.slot sl JOIN {s}.seat st ON st.slot_id=sl.id WHERE (sl.taken=1) <> st.booked")).await,
            0
        );
        assert_eq!(count(&db, &format!("SELECT count(*) FROM {s}.pass p JOIN {s}.seat st ON st.id=p.seat_id WHERE p.used <> st.booked")).await, 0);
    })
    .await;
}
