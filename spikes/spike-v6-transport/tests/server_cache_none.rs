//! DATA-22 decision evidence: the server keeps no query-result cache. Every /read re-evaluates the policy against the
//! database, so an external write, a data-driven permission change, a different actor, a later `now` and a redeploy are
//! all visible on the very next request. Authenticated JSON is never storable by a shared HTTP cache either. Caching is
//! the client's opt-in (`spikes/spike-v5-sdk/sdk/cache.ts`), driven by the `deps` and `maxAgeMs` of the /read reply.
use serde_json::{json, Value};
use spike_v1_fixture::{load_str, Form};
use spike_v2_read::{connect_with_url, id_wire::IdWire, plan::Caller, sqlgen};
use spike_v6_transport::{handle, READ_CACHE_MS};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const DB: &str = aip_test_support::test_database_url!();
const READ: &str = "expose read { select id, title; sort id; budget { rows 100; depth 1; deadline 1s; cost 100 } }";

fn spec(policy: &str) -> String {
    format!(
        "
resource Member {{ fields {{ id: Id }} }}
actor Member
resource Doc {{
  fields {{ id: Id; owner: Member; shared: Bool; title: Text(1..20); until: Time }}
  rows read when {policy}
  {READ}
}}
"
    )
}

fn facts(policy: &str) -> Value {
    load_str(&spec(policy), Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution
}

fn caller(actor: i64, now: &str) -> Caller {
    Caller { actor_id: Some(actor), now: now.into() }
}

async fn titles(db: &mut tokio_postgres::Client, facts: &Value, caller: &Caller) -> (Vec<String>, Value) {
    let reply =
        handle(db, facts, "/read", &json!({"query":{"read":"Doc","select":["id","title"],"sort":[{"field":"id"}]}}), caller, IdWire::DecimalString)
            .await;
    assert_eq!(reply["ok"], true, "{reply}");
    let rows = reply["rows"].as_array().unwrap().iter().map(|r| r["title"].as_str().unwrap().to_string()).collect();
    (rows, reply)
}

// The schema is process-wide state, so both scenarios share one test.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_keeps_no_result_cache() {
    let schema = format!("aip_nocache_{}", std::process::id());
    sqlgen::set_schema(&schema);
    reads_always_see_the_current_database_policy_and_actor(&schema).await;
    every_json_reply_is_private_no_store(&schema).await;
}

async fn reads_always_see_the_current_database_policy_and_actor(schema: &str) {
    let own = facts("owner = actor or shared = true");
    let mut db = connect_with_url(DB).await.unwrap();
    for statement in sqlgen::create_ddl(&own).unwrap() {
        db.batch_execute(&statement).await.unwrap();
    }
    spike_v6_transport::prepare(&db).await;
    db.batch_execute(&format!(
        "INSERT INTO {schema}.member(id) VALUES (1),(2);
         INSERT INTO {schema}.doc(id, owner_id, shared, title, until) VALUES
           (1, 1, false, 'one-private', '2030-01-01T00:00:00Z'), (2, 2, false, 'two-private', '2030-01-01T00:00:00Z')"
    ))
    .await
    .unwrap();
    let now = "2026-12-26T00:00:00Z";
    let (one, two) = (caller(1, now), caller(2, now));

    // Same query, different actors, interleaved: no result is reused across actors.
    assert_eq!(titles(&mut db, &own, &one).await.0, ["one-private"]);
    assert_eq!(titles(&mut db, &own, &two).await.0, ["two-private"]);
    assert_eq!(titles(&mut db, &own, &one).await.0, ["one-private"]);

    // A write that bypasses the server (an external job, or an adopted database's own application) is visible at once.
    db.batch_execute(&format!(
        "INSERT INTO {schema}.doc(id, owner_id, shared, title, until) VALUES (3, 1, false, 'external', '2030-01-01T00:00:00Z')"
    ))
    .await
    .unwrap();
    assert_eq!(titles(&mut db, &own, &one).await.0, ["one-private", "external"]);
    assert_eq!(titles(&mut db, &own, &two).await.0, ["two-private"]);

    // A data-driven permission change (a row becomes shared, then private again) takes effect on the next read in both directions.
    db.batch_execute(&format!("UPDATE {schema}.doc SET shared = true WHERE id = 1")).await.unwrap();
    assert_eq!(titles(&mut db, &own, &two).await.0, ["one-private", "two-private"]);
    db.batch_execute(&format!("UPDATE {schema}.doc SET shared = false WHERE id = 1")).await.unwrap();
    assert_eq!(titles(&mut db, &own, &two).await.0, ["two-private"]);

    // A redeploy that tightens the policy applies to the next request even though the database is unchanged.
    let strict = facts("owner = actor and shared = true");
    assert_eq!(titles(&mut db, &strict, &one).await.0, Vec::<String>::new());
    assert_eq!(titles(&mut db, &own, &one).await.0, ["one-private", "external"]);

    // A policy that reads `now` is re-evaluated per request, and its reply tells clients not to reuse it.
    let timed = facts("until >= now");
    let (early, early_reply) = titles(&mut db, &timed, &one).await;
    assert_eq!(early.len(), 3);
    assert_eq!(early_reply["maxAgeMs"], 0, "a time-dependent read must not be cacheable: {early_reply}");
    db.batch_execute(&format!("UPDATE {schema}.doc SET until = '2027-01-01T00:00:00Z' WHERE id = 1")).await.unwrap();
    let late = caller(1, "2028-01-01T00:00:00Z");
    assert_eq!(titles(&mut db, &timed, &late).await.0, ["two-private", "external"], "the row whose `until` passed must drop out with the later now");

    // A read that does not depend on `now` says which resources it depends on and for how long the client may keep it.
    let (_, plain) = titles(&mut db, &own, &one).await;
    assert_eq!(plain["maxAgeMs"], READ_CACHE_MS);
    assert_eq!(plain["deps"], json!(["Doc"]));
}

async fn raw(port: u16, path: &str, token: Option<&str>, contract: Option<&str>, body: &str) -> (String, String) {
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let auth = token.map(|t| format!("authorization: Bearer {t}\r\n")).unwrap_or_default();
    let contract = contract.map(|fp| format!("x-aip-contract: {fp}\r\n")).unwrap_or_default();
    stream.write_all(format!("POST {path} HTTP/1.1\r\n{auth}{contract}content-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).await.unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (head.to_string(), body.to_string())
}

async fn every_json_reply_is_private_no_store(_schema: &str) {
    let facts = facts("owner = actor or shared = true");
    let (port, keys) = spike_v6_transport::start(facts).await;
    let token = keys.issue(1, 600);
    let (_, capabilities) = raw(port, "/capabilities", Some(&token), None, "{}").await;
    let fingerprint = serde_json::from_str::<Value>(&capabilities).unwrap()["contractFingerprint"].as_str().unwrap().to_string();
    let read = json!({"query":{"read":"Doc","select":["id","title"],"sort":[{"field":"id"}]}}).to_string();
    let cases: [(&str, Option<&str>, Option<&str>, String); 7] = [
        ("/capabilities", Some(&token), None, "{}".into()),
        ("/read", Some(&token), Some(&fingerprint), read.clone()),
        ("/read", Some(&token), None, read.clone()),
        ("/read", None, Some(&fingerprint), read.clone()),
        ("/read", Some("not-a-token"), Some(&fingerprint), read),
        ("/apply", Some(&token), None, r#"{"key":"k","request":{"apply":"Nope.x","target":{"ids":["1"]}}}"#.into()),
        ("/status", Some(&token), None, r#"{"key":"missing","request":{}}"#.into()),
    ];
    for (path, token, contract, body) in cases {
        let (head, _) = raw(port, path, token, contract, &body).await;
        let lines: Vec<String> = head.lines().map(str::to_ascii_lowercase).collect();
        assert!(lines.iter().any(|l| l == "cache-control: private, no-store" || l == "cache-control: no-store"), "{path} {token:?}: {head}");
        assert!(!lines.iter().any(|l| l.starts_with("etag:") || l.starts_with("last-modified:") || l.starts_with("expires:")), "{path}: {head}");
    }
}
