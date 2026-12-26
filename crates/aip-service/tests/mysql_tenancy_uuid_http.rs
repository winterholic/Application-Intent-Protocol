#![cfg(feature = "mysql")]
//! SEC-02 on MySQL 8.4 with UUID tenant ids. The fence compares the owner column with the active tenant, and a UUID tenant is a `CHAR(36)`
//! `ascii_bin` column: the comparison must be exact (never case- or accent-folded) and the header must name a canonical UUID. Same
//! attacks as `mysql_tenancy_http`, against tenants that are UUIDs. Run with `-- --ignored` against a run-owned container.
mod support;
use serde_json::{Value, json};
use support::{Fixture, Options, SERIAL};

const META: &str = "aip_t_mysql_tenuuid";
const SOURCE: &str = "aip_t_mysql_tenuuid_src";

const DEFINITION: &str = r#"
resource User { fields { id: Id } }
actor User
access anyone(a: User) = true
resource Org {
  fields { id: Uuid; name: Text(1..40) }
  rows read when true
}
resource Membership {
  fields { id: Uuid; user: User; org: Org; active: Bool }
  unique user, org
  rows read when user = actor
  expose read { select id, org, active; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
}
resource Note {
  fields { id: Uuid; org: Org; owner: User; title: Text(1..40); seq: Int(0..1000); closed: Bool }
  unique org, title
  rows read when true
  expose read {
    select id, org, title, seq, closed
    filter id.eq, title.eq
    sort id
    budget { rows 20; depth 1; deadline 1s; cost 100 }
  }
  aggregate total: Int { source Note; sourceAccess anyone(actor); callerFilter none; rowOutput none; release sum(seq) }
  expose aggregate total
  transition close { from closed = false; allow true; to closed = true }
  expose apply close { target id; bulk maxRows 5 }
  expose create { allow owner = actor; fields org, owner, title, seq, closed }
}
resource Tag {
  fields { id: Uuid; org: Org; note: Note; label: Text(1..20) }
  rows read when true
  expose read { select id, org, note, label; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
  expose create { allow true; fields org, note, label }
}
"#;

fn uuid(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

fn declaration() -> Value {
    json!({
        "root": "Org",
        "membership": {"resource": "Membership", "actor": "user", "tenant": "org", "active": "active"},
        "scoped": {"Note": "org", "Tag": "org"},
        "global": []
    })
}

fn options() -> Options {
    let (a, b) = (uuid(1), uuid(2));
    Options {
        meta: META,
        source: SOURCE,
        definition: DEFINITION,
        seed: vec![
            "INSERT INTO `{SOURCE}`.`user` (id) VALUES (1),(2),(3),(4),(5)".into(),
            format!("INSERT INTO `{{SOURCE}}`.`org` (id, name) VALUES ('{a}','alpha'),('{b}','beta')"),
            format!(
                "INSERT INTO `{{SOURCE}}`.`membership` (id, user_id, org_id, active) VALUES \
                 ('{}','1','{a}',1),('{}','2','{b}',1),('{}','3','{a}',1),('{}','3','{b}',1),('{}','4','{a}',0),('{}','4','{b}',1)",
                uuid(101),
                uuid(102),
                uuid(103),
                uuid(104),
                uuid(105),
                uuid(106)
            ),
            format!(
                "INSERT INTO `{{SOURCE}}`.`note` (id, org_id, owner_id, title, seq, closed) VALUES \
                 ('{}','{a}',1,'shared',5,0),('{}','{a}',1,'a-only',7,0),('{}','{b}',2,'shared',100,0),('{}','{b}',2,'b-secret',200,0)",
                uuid(11),
                uuid(12),
                uuid(21),
                uuid(22)
            ),
            format!(
                "INSERT INTO `{{SOURCE}}`.`tag` (id, org_id, note_id, label) VALUES ('{}','{a}','{}','tag-a'),('{}','{b}','{}','tag-b')",
                uuid(31),
                uuid(11),
                uuid(32),
                uuid(21)
            ),
        ],
        infrastructure: spike_v6_transport::infrastructure::Infrastructure::default(),
    }
}

async fn start() -> Fixture {
    let f = Fixture::start_tenant(options(), declaration()).await;
    f.sql(&format!(
        "INSERT INTO `{META}`.aip_principals (issuer, subject, actor_id, enabled, min_iat) VALUES \
         ('https://issuer.test','user-1',1,1,0), ('https://issuer.test','user-2',2,1,0), ('https://issuer.test','user-3',3,1,0), \
         ('https://issuer.test','user-4',4,1,0), ('https://issuer.test','user-5',5,1,0)"
    ))
    .await;
    f
}

async fn call(f: &Fixture, actor: i64, tenant: Option<&str>, path: &str, body: &Value) -> Value {
    let headers = tenant.map(|t| format!("x-aip-tenant: {t}\r\n")).unwrap_or_default();
    f.post_with(path, Some(actor), &headers, body).await.1
}

fn read_notes() -> Value {
    json!({"query": {"read": "Note", "select": ["id", "org", "title", "seq"], "sort": [{"field": "id"}]}})
}

fn ids(reply: &Value) -> Vec<String> {
    reply["rows"].as_array().unwrap_or_else(|| panic!("{reply}")).iter().map(|r| r["id"].as_str().unwrap().to_owned()).collect()
}

fn strip(v: &Value) -> Value {
    let mut v = v.clone();
    v.as_object_mut().unwrap().remove("requestId");
    v
}

fn create(key: &str, org: &str, title: &str) -> Value {
    json!({"key": key, "request": {"atomic": [{"create": "Note", "values": {"org": org, "owner": "3", "title": title, "seq": 1, "closed": false}}]}})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn reads_see_only_the_active_uuid_tenant_and_every_refusal_looks_the_same() {
    let _serial = SERIAL.lock().await;
    let f = start().await;
    let (a, b) = (uuid(1), uuid(2));
    assert_eq!(ids(&call(&f, 1, Some(&a), "/read", &read_notes()).await), vec![uuid(11), uuid(12)]);
    assert_eq!(ids(&call(&f, 2, Some(&b), "/read", &read_notes()).await), vec![uuid(21), uuid(22)]);
    // A member of both tenants sees one per request, never the union, and none without an active tenant.
    assert_eq!(ids(&call(&f, 3, Some(&a), "/read", &read_notes()).await), vec![uuid(11), uuid(12)]);
    assert_eq!(ids(&call(&f, 3, Some(&b), "/read", &read_notes()).await), vec![uuid(21), uuid(22)]);
    assert_eq!(ids(&call(&f, 3, None, "/read", &read_notes()).await), Vec::<String>::new());
    // The header must be the canonical (lower case) form: a different spelling is a malformed id, never another tenant.
    assert_eq!(call(&f, 3, Some("0000000A-0000-4000-8000-000000000001"), "/read", &read_notes()).await["code"], "WIRE.BAD_REQUEST");
    // A filter matching the other tenant's natural key matches only the active tenant's row.
    let by_title = json!({"query": {"read": "Note", "select": ["id", "org"], "filter": [{"field": "title", "op": "eq", "value": "shared"}], "sort": [{"field": "id"}]}});
    assert_eq!(ids(&call(&f, 3, Some(&b), "/read", &by_title).await), vec![uuid(21)]);
    // Unknown tenant, a tenant the caller never joined and a revoked membership are one and the same refusal.
    let refusals = [
        call(&f, 1, Some(&b), "/read", &read_notes()).await,
        call(&f, 1, Some(&uuid(99)), "/read", &read_notes()).await,
        call(&f, 4, Some(&a), "/read", &read_notes()).await,
        call(&f, 5, Some(&a), "/read", &read_notes()).await,
    ];
    for refusal in &refusals {
        assert_eq!((refusal["ok"].clone(), refusal["code"].clone()), (json!(false), json!("WIRE.TENANT_FORBIDDEN")), "{refusal}");
        assert_eq!(strip(refusal), strip(&refusals[0]), "refusals differ");
    }
    // Malformed ids never reach a query: not a UUID, a numeric id, wrong length, a SQL fragment, whitespace.
    for bad in
        ["1", "x", "00000000-0000-4000-8000-00000000000", "00000000-0000-4000-8000-0000000000011", "' OR '1'='1", "00000000000040008000000000000001"]
    {
        assert_eq!(call(&f, 1, Some(bad), "/read", &read_notes()).await["code"], "WIRE.BAD_REQUEST", "{bad}");
    }
    let total = json!({"query": {"aggregate": "Note.total"}});
    assert_eq!(call(&f, 3, Some(&a), "/read", &total).await["rows"][0], json!(12));
    assert_eq!(call(&f, 3, Some(&b), "/read", &total).await["rows"][0], json!(300));
    // Revocation: the next request is refused.
    f.sql(&format!("UPDATE `{SOURCE}`.membership SET active = 0 WHERE user_id = 3 AND org_id = '{a}'")).await;
    assert_eq!(call(&f, 3, Some(&a), "/read", &read_notes()).await["code"], "WIRE.TENANT_FORBIDDEN");
    assert_eq!(ids(&call(&f, 3, Some(&b), "/read", &read_notes()).await), vec![uuid(21), uuid(22)]);
    f.server.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn writes_cannot_place_or_move_rows_across_uuid_tenants() {
    let _serial = SERIAL.lock().await;
    let f = start().await;
    let (a, b) = (uuid(1), uuid(2));
    assert_eq!(call(&f, 3, Some(&a), "/apply", &create("c1", &a, "shared")).await["ok"], false, "an own duplicate is refused");
    assert_eq!(call(&f, 3, Some(&a), "/apply", &create("c2", &a, "fresh")).await["ok"], true);
    let foreign = call(&f, 3, Some(&a), "/apply", &create("c3", &b, "planted")).await;
    assert_eq!((foreign["ok"].clone(), foreign["code"].clone()), (json!(false), json!("WIRE.TENANT_FORBIDDEN")), "{foreign}");
    assert_eq!(f.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.note WHERE title='planted'")).await, 0);
    let none = call(&f, 3, None, "/apply", &create("c4", &a, "nowhere")).await;
    assert_eq!(none["code"], "WIRE.TENANT_FORBIDDEN", "{none}");
    // Applying a transition to another tenant's row finds nothing, and the row is untouched.
    let close = |key: &str, id: String| json!({"key": key, "request": {"apply": "Note.close", "target": {"ids": [id]}}});
    let miss = call(&f, 3, Some(&a), "/apply", &close("k1", uuid(21))).await;
    assert_eq!(miss["ok"], false, "{miss}");
    assert_eq!(f.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.note WHERE id='{}' AND closed=1", uuid(21))).await, 0);
    assert_eq!(call(&f, 3, Some(&b), "/apply", &close("k1", uuid(21))).await["ok"], true, "the same key in the owning tenant is a new request");
    // The row of tenant A whose id differs from another only by case is not reachable from the other tenant: ids compare exactly.
    f.sql(&format!(
        "INSERT INTO `{SOURCE}`.note (id, org_id, owner_id, title, seq, closed) VALUES ('{}','{b}',2,'upper',1,0)",
        uuid(21).replace("000000000021", "00000000AAAA")
    ))
    .await;
    assert_eq!(ids(&call(&f, 3, Some(&a), "/read", &read_notes()).await).len(), 3, "tenant A sees its own three rows and nothing of B");
    f.server.shutdown().await.unwrap();
}

/// A scoped reference is checked inside the tenant too: reading through it shows only the tenant's own rows, and a row cannot point into
/// another tenant's row although the caller is a member of both.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires a run-owned MySQL 8.4 fixture on AIP_TEST_MYSQL_URL"]
async fn scoped_references_stay_inside_their_uuid_tenant() {
    let _serial = SERIAL.lock().await;
    let f = start().await;
    let (a, b) = (uuid(1), uuid(2));
    let tags = json!({"query": {"read": "Tag", "select": ["id", "note"], "sort": [{"field": "id"}]}});
    assert_eq!(ids(&call(&f, 3, Some(&a), "/read", &tags).await), vec![uuid(31)]);
    assert_eq!(ids(&call(&f, 3, Some(&b), "/read", &tags).await), vec![uuid(32)]);
    let tag = |key: &str, org: &str, note: String, label: &str| json!({"key": key, "request": {"atomic": [{"create": "Tag", "values": {"org": org, "note": note, "label": label}}]}});
    let cross = call(&f, 3, Some(&a), "/apply", &tag("t1", &a, uuid(21), "cross")).await;
    assert_eq!(cross["ok"], false, "{cross}");
    assert_eq!(f.count(&format!("SELECT COUNT(*) FROM `{SOURCE}`.tag WHERE label='cross'")).await, 0);
    let own = call(&f, 3, Some(&a), "/apply", &tag("t2", &a, uuid(12), "own")).await;
    assert_eq!(own["ok"], true, "{own}");
    f.server.shutdown().await.unwrap();
}
