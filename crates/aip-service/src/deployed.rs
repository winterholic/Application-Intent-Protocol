//! FINAL-03: the one door through which an operator command reads a deployment's recorded facts.
//!
//! `aip_migrate_meta.facts` is a plain `jsonb` column. Eight places of this crate (`principal`, `jobs`, `privacy`, `tenancy`,
//! `delegation`, `rollout` and the pre-flight range check) each ran their own `SELECT facts ...` and then indexed the value
//! (`facts["actorMode"]`, `facts["resources"][name]`, `digest(&facts)`). Indexing a `serde_json::Value` never fails: a marker that is
//! not what the checker produced answers every lookup with `null`, and each command went on with its default (not a principal
//! deployment, bigint ids, "another deployment") and blamed something unrelated. Only the encryption loader verified the recorded
//! digest, and nothing verified the shape.
//!
//! `read` returns the facts only if they have the shape the checker emits (`check_shape`) and are the facts the recorded digest was made
//! from. Otherwise the command stops with its own failure code and `reason: DEPLOYMENT_FACTS_INVALID`. The check covers what the
//! operator commands rely on; it does not re-validate a definition (the definition path goes through `load`, which does).
use super::*;
use tokio_postgres::GenericClient;

/// The `reason` of the failure a command gives when the recorded facts cannot be used.
pub(crate) const INVALID: &str = "DEPLOYMENT_FACTS_INVALID";

/// What a failing read is reported as: the failure code of the calling command and its sentence for an unreadable marker.
#[derive(Clone, Copy)]
pub(crate) struct Caller {
    pub code: &'static str,
    pub unreadable: &'static str,
}

/// The shape every facts document the checker emits has, and every operator command assumes. Named by what a command indexes:
/// `resources` (each with `fields`), optional `operations`, and the two actor markers.
pub(crate) fn check_shape(facts: &Value) -> Result<(), String> {
    let object = facts.as_object().ok_or("facts is not a JSON object")?;
    let resources = object.get("resources").and_then(Value::as_object).ok_or("`resources` is missing or not an object")?;
    if let Some((name, _)) = resources.iter().find(|(_, resource)| !resource["fields"].is_object()) {
        return Err(format!("resource `{name}` has no `fields` object"));
    }
    match object.get("operations") {
        None => {}
        Some(Value::Object(operations)) => {
            if let Some((name, _)) = operations.iter().find(|(_, operation)| !operation.is_object()) {
                return Err(format!("operation `{name}` is not an object"));
            }
        }
        Some(_) => return Err("`operations` is not an object".into()),
    }
    if !matches!(object.get("actor"), None | Some(Value::Null) | Some(Value::String(_))) {
        return Err("`actor` is not a name".into());
    }
    if object.get("actorMode").is_some_and(|mode| mode != "principal") {
        return Err("`actorMode` is not `principal`".into());
    }
    Ok(())
}

/// Shape first (a document that is not a facts document has no meaningful digest), then the recorded digest.
pub(crate) fn check(facts: &Value, recorded_digest: &str) -> Result<(), String> {
    check_shape(facts)?;
    if spike_v1_fixture::digest(facts) != recorded_digest {
        return Err("the recorded facts_digest is not the digest of the stored facts".into());
    }
    Ok(())
}

/// The facts of the deployment in `schema`, checked. `lock` reads the row `FOR SHARE`, for a command that runs inside the
/// transaction that must see a stable marker.
pub(crate) async fn read(db: &impl GenericClient, schema: &str, lock: bool, caller: Caller) -> Result<Value, Value> {
    let sql = format!("SELECT facts, facts_digest FROM {schema}.aip_migrate_meta WHERE singleton=true{}", if lock { " FOR SHARE" } else { "" });
    let row = db.query_one(&sql, &[]).await.map_err(|_| error(caller.code, caller.unreadable))?;
    let invalid = |why: &str| {
        error_with_reason(
            caller.code,
            INVALID,
            &format!(
                "배포 marker(aip_migrate_meta)의 facts를 쓸 수 없음: {why}. 이 marker로 명령을 실행하지 않음; `aip service preflight --live`로 배포 상태를 확인해야 함"
            ),
        )
    };
    let facts: Value = row.try_get(0).map_err(|_| invalid("facts column is not JSON"))?;
    let recorded: String = row.try_get(1).map_err(|_| invalid("facts_digest column is not text"))?;
    check(&facts, &recorded).map_err(|why| invalid(&why))?;
    Ok(facts)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Value {
        json!({
            "actor": "principal", "actorMode": "principal", "enums": {},
            "resources": {"Item": {"fields": {"id": {"ty": "Id"}}}},
            "operations": {"notify": {"kind": "job"}},
        })
    }

    #[test]
    fn the_shape_the_checker_emits_passes_and_optional_parts_may_be_absent() {
        assert_eq!(check_shape(&facts()), Ok(()));
        let mut minimal = facts();
        for key in ["actor", "actorMode", "operations", "enums"] {
            minimal.as_object_mut().unwrap().remove(key);
        }
        assert_eq!(check_shape(&minimal), Ok(()));
        let mut named_actor = facts();
        named_actor["actor"] = json!("Member");
        named_actor.as_object_mut().unwrap().remove("actorMode");
        assert_eq!(check_shape(&named_actor), Ok(()));
        named_actor["actor"] = Value::Null;
        assert_eq!(check_shape(&named_actor), Ok(()));
    }

    /// Each of these used to be indexed into without a word: every lookup answered `null` and the command used its default.
    #[test]
    fn a_document_that_is_not_facts_is_named_instead_of_defaulted() {
        for (case, mutate) in [
            ("null", Value::Null),
            ("array", json!([])),
            ("string", json!("facts")),
            ("empty object", json!({})),
            ("resources array", json!({"resources": []})),
            ("resource without fields", json!({"resources": {"Item": {}}})),
            ("resource not an object", json!({"resources": {"Item": 1}})),
            ("operations array", json!({"resources": {}, "operations": []})),
            ("operation not an object", json!({"resources": {}, "operations": {"x": "job"}})),
            ("actor number", json!({"resources": {}, "actor": 1})),
            ("unknown actor mode", json!({"resources": {}, "actorMode": "member"})),
        ] {
            assert!(check_shape(&mutate).is_err(), "{case} was accepted");
        }
    }

    #[test]
    fn the_recorded_digest_must_belong_to_the_stored_facts() {
        let facts = facts();
        let digest = spike_v1_fixture::digest(&facts);
        assert_eq!(check(&facts, &digest), Ok(()));
        let mut changed = facts.clone();
        changed["actor"] = json!("Someone");
        assert!(check(&changed, &digest).unwrap_err().contains("facts_digest"));
        // A document that is not facts is rejected for its shape even when its own digest is recorded.
        assert!(check(&json!({}), &spike_v1_fixture::digest(&json!({}))).unwrap_err().contains("resources"));
    }
}
