//! `aip service delegation` is the only way to create, revoke or require a delegation grant (SEC-07). It runs with the migration role,
//! validates every value, and `aip service audit` shows the subject of delegated writes.
use aip_service::{Audit, AuditQuery, Command, Delegation, DelegationGrant};
use serde_json::{Value, json};

const DB: &str = aip_test_support::test_database_url!();
const DB_ENV: &str = "AIP_DELEGATION_CLI_TEST_DATABASE";

struct Cleanup(Vec<String>, std::path::PathBuf);
impl Drop for Cleanup {
    fn drop(&mut self) {
        for schema in &self.0 {
            let _ =
                std::process::Command::new("psql").args(["-X", "-q", "-d", DB, "-c", &format!("DROP SCHEMA IF EXISTS {schema} CASCADE")]).output();
        }
        let _ = std::fs::remove_file(&self.1);
    }
}

fn grant(audience: &str, operation: &str, valid_for_secs: i64) -> Delegation {
    Delegation::Grant(DelegationGrant {
        grantee: 1,
        subject: "42".into(),
        audience: audience.into(),
        resource: "Order".into(),
        operation: operation.into(),
        valid_for_secs,
        not_before_in_secs: 0,
        created_by: "ops".into(),
    })
}

#[tokio::test]
async fn operator_creates_revokes_and_requires_grants_and_the_audit_shows_the_subject() {
    let schema = format!("aip_deleg_cli_{}", std::process::id());
    let infra = aip_execution::infrastructure_schema(&schema).unwrap();
    let config = std::env::temp_dir().join(format!("{schema}.json"));
    let _cleanup = Cleanup(vec![schema.clone(), infra.clone()], config.clone());
    // SAFETY: this test binary sets one variable no other test reads, before any thread reads it.
    unsafe { std::env::set_var(DB_ENV, DB) };
    std::fs::write(
        &config,
        json!({"schema":schema,"database_url_env":DB_ENV,"auth":{"issuer":"test","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}})
            .to_string(),
    )
    .unwrap();
    let run = |command: Delegation| aip_service::run(Command::Delegation { config: config.clone(), command });
    let audit = |filter: AuditQuery| aip_service::run(Command::Audit { config: config.clone(), command: Audit::List(filter) });

    // Before the server provisioned the audit table there is nothing to attach delegation to.
    let early = run(Delegation::Enable).await.unwrap_err();
    assert_eq!(early["code"], "DELEGATION_UNAVAILABLE", "{early}");

    let db = spike_v2_read::connect_owned_with_url(DB).await.unwrap();
    db.batch_execute(&format!("CREATE SCHEMA {infra}; CREATE TABLE {infra}.aip_audit(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, recorded_at timestamptz NOT NULL DEFAULT now(), actor_id bigint, via text NOT NULL, request_key text, resource text NOT NULL, transition text NOT NULL, target_id bigint NOT NULL, before jsonb NOT NULL, after jsonb NOT NULL)")).await.unwrap();
    let before = run(Delegation::List { limit: 10 }).await.unwrap_err();
    assert_eq!(before["code"], "DELEGATION_UNAVAILABLE", "grants are refused until delegation is enabled: {before}");
    // An audit table that predates SEC-07 still reads, with null subject columns.
    db.execute(
        &format!(
            "INSERT INTO {infra}.aip_audit(actor_id,via,resource,transition,target_id,before,after) VALUES(1,'apply','Order','pay',11,'{{}}','{{}}')"
        ),
        &[],
    )
    .await
    .unwrap();
    let legacy = audit(AuditQuery::default()).await.unwrap();
    assert_eq!((legacy["audit"][0]["subjectId"].clone(), legacy["audit"][0]["delegationId"].clone()), (Value::Null, Value::Null), "{legacy}");

    assert_eq!(run(Delegation::Enable).await.unwrap()["ok"], true);
    assert_eq!(run(Delegation::Enable).await.unwrap()["ok"], true, "enable is idempotent");

    let created = run(grant("apply", "pay", 3600)).await.unwrap();
    let id = created["id"].as_i64().unwrap();
    let listed = run(Delegation::List { limit: 10 }).await.unwrap();
    let g = &listed["grants"][0];
    assert_eq!(
        (g["id"].clone(), g["granteeActor"].clone(), g["subject"].clone(), g["audience"].clone(), g["operation"].clone()),
        (json!(id), json!(1), json!("42"), json!("apply"), json!("pay"))
    );
    assert!(g["revokedAt"].is_null(), "{listed}");

    // Every malformed value is refused with BAD_DELEGATION and creates nothing.
    for bad in [
        grant("admin", "pay", 60),
        grant("apply", "pay;DROP", 60),
        grant("apply", "pay", 0),
        grant("apply", "pay", 31 * 24 * 3600),
        Delegation::Grant(DelegationGrant {
            subject: "1".into(),
            ..match grant("apply", "pay", 60) {
                Delegation::Grant(g) => g,
                _ => unreachable!(),
            }
        }),
        Delegation::Grant(DelegationGrant {
            subject: "42 OR 1=1".into(),
            ..match grant("apply", "pay", 60) {
                Delegation::Grant(g) => g,
                _ => unreachable!(),
            }
        }),
    ] {
        let refused = run(bad).await.unwrap_err();
        assert_eq!(refused["code"], "BAD_DELEGATION", "{refused}");
    }
    assert_eq!(run(Delegation::List { limit: 10 }).await.unwrap()["grants"].as_array().unwrap().len(), 1);

    let required = run(Delegation::Require { resource: "Order".into(), operation: "refund".into(), remove: false }).await.unwrap();
    assert_eq!(required["required"], true, "{required}");
    let n: i64 = db.query_one(&format!("SELECT count(*) FROM {infra}.aip_delegation_required"), &[]).await.unwrap().get(0);
    assert_eq!(n, 1);
    run(Delegation::Require { resource: "Order".into(), operation: "refund".into(), remove: true }).await.unwrap();
    let n: i64 = db.query_one(&format!("SELECT count(*) FROM {infra}.aip_delegation_required"), &[]).await.unwrap().get(0);
    assert_eq!(n, 0);

    // Ownership binding: needs the deployed definition (facts), and validates the field against it.
    let owner = |operation: &str, field: &str, remove: bool| {
        run(Delegation::Owner { resource: "Order".into(), operation: operation.into(), field: field.into(), remove })
    };
    let no_facts = owner("pay", "member", false).await.unwrap_err();
    assert_eq!(no_facts["code"], "DELEGATION_FAILED", "binding without a deployed definition fails closed: {no_facts}");
    // The marker has the columns of the real one: the commands read the digest with the facts and refuse a pair that does not match.
    let deployed = json!({"actor":"Member","resources":{
        "Member":{"fields":{"id":{"ty":"Id"}}},
        "Order":{"fields":{"id":{"ty":"Id"},"member":{"ty":"Ref<Member>"},"other":{"ty":"Ref<Order>"},"note":{"ty":"Text"}},
                 "transitions":{"pay":{}},"exposeCreate":null}}});
    db.batch_execute(&format!(
        "CREATE SCHEMA {schema}; CREATE TABLE {schema}.aip_migrate_meta(singleton boolean PRIMARY KEY DEFAULT true, facts jsonb NOT NULL, facts_digest text NOT NULL); \
         INSERT INTO {schema}.aip_migrate_meta(facts, facts_digest) VALUES('{deployed}', '{}')",
        spike_v1_fixture::digest(&deployed)
    ))
    .await
    .unwrap();
    for (operation, field) in [("pay", "note"), ("pay", "other"), ("pay", "id"), ("pay", "missing"), ("nope", "member"), ("pay", "member; DROP")] {
        let refused = owner(operation, field, false).await.unwrap_err();
        assert_eq!(refused["code"], "BAD_DELEGATION", "{operation}.{field}: {refused}");
    }
    let bound = owner("pay", "member", false).await.unwrap();
    assert_eq!((bound["ownerField"].clone(), bound["resource"].clone()), (json!("member"), json!("Order")), "{bound}");
    let stored: Vec<String> = db
        .query(&format!("SELECT operation||':'||owner_field FROM {infra}.aip_delegation_owner"), &[])
        .await
        .unwrap()
        .iter()
        .map(|r| r.get(0))
        .collect();
    assert_eq!(stored, vec!["pay:member"]);
    owner("pay", "member", true).await.unwrap();
    let n: i64 = db.query_one(&format!("SELECT count(*) FROM {infra}.aip_delegation_owner"), &[]).await.unwrap().get(0);
    assert_eq!(n, 0);

    let revoked = run(Delegation::Revoke { id }).await.unwrap();
    assert_eq!(revoked["revoked"], true, "{revoked}");
    assert_eq!(run(Delegation::Revoke { id }).await.unwrap()["revoked"], false, "revoking twice is harmless");
    assert!(run(Delegation::List { limit: 10 }).await.unwrap()["grants"][0]["revokedAt"].is_string());

    // A delegated audit row shows both identities and can be found by subject.
    db.execute(&format!("INSERT INTO {infra}.aip_audit(actor_id,via,resource,transition,target_id,before,after,subject_id,delegation_id) VALUES(1,'apply','Order','pay',12,'{{}}','{{}}','42',$1)"), &[&id]).await.unwrap();
    let by_subject = audit(AuditQuery { subject: Some("42".into()), ..Default::default() }).await.unwrap();
    let rows = by_subject["audit"].as_array().unwrap();
    assert_eq!(rows.len(), 1, "{by_subject}");
    assert_eq!((rows[0]["actorId"].clone(), rows[0]["subjectId"].clone(), rows[0]["delegationId"].clone()), (json!(1), json!("42"), json!(id)));
}
