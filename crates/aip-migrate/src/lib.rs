//! PostgreSQL deployment of the V1 execution facts. All database changes are explicit CLI operations.
pub mod adopt;
pub mod backfill_chunks;
pub mod external;
#[cfg(feature = "mysql")]
pub mod mysql_adopt;
#[cfg(feature = "mysql")]
pub mod mysql_auth_sessions;
#[cfg(feature = "mysql")]
pub mod mysql_backend;
pub mod mysql_catalog;
#[cfg(feature = "mysql")]
pub mod mysql_driver;
#[cfg(feature = "mysql")]
mod mysql_durable_codec;
#[cfg(feature = "mysql")]
pub mod mysql_egress;
#[cfg(feature = "mysql")]
pub mod mysql_events;
pub mod mysql_external;
#[cfg(feature = "mysql")]
pub mod mysql_file_scan;
#[cfg(feature = "mysql")]
pub mod mysql_files;
#[cfg(feature = "mysql")]
pub mod mysql_jobs;
#[cfg(feature = "mysql")]
pub mod mysql_messages;
#[cfg(feature = "mysql")]
pub mod mysql_outbox;
#[cfg(feature = "mysql")]
pub mod mysql_rate;
#[cfg(feature = "mysql")]
pub mod mysql_user_oauth;
#[cfg(feature = "mysql")]
pub mod mysql_workflows;
#[cfg(feature = "mysql")]
pub mod mysql_write;
pub mod pg_auth;
mod physical_domain;
pub mod session_policy;
pub mod verify;
mod write_footprint;
use serde_json::{Value, json};
use spike_v1_fixture::digest;
use spike_v2_read::{id_wire::IdWire, sqlgen};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use tokio_postgres::GenericClient;

const VERSION: i32 = 1;
const META: &str = "aip_migrate_meta";
const JOURNAL: &str = "aip_migrate_journal";
static NEXT_SHADOW: AtomicU64 = AtomicU64::new(0);

fn err(code: &str, message: &str) -> Value {
    json!({"ok":false,"code":code,"message":message})
}

fn valid_ident(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty() && bytes.len() <= 63 && bytes[0].is_ascii_alphabetic() && bytes.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

fn valid_field_type(ty: &str) -> bool {
    // The compiler emits at most one nullable suffix.
    let base = ty.strip_suffix('?').unwrap_or(ty);
    if matches!(base, "Text" | "Email" | "Url" | "Time" | "Date" | "Int" | "Bool" | "Json") {
        return true;
    }
    if decimal_type(base).is_some() {
        return true;
    }
    for prefix in ["Id<", "Ref<", "Enum<"] {
        if let Some(inner) = base.strip_prefix(prefix).and_then(|s| s.strip_suffix('>')) {
            return valid_ident(inner);
        }
    }
    false
}

use spike_v2_read::scalar::decimal_type;

fn validate_facts(facts: &Value) -> Result<(), Value> {
    validate_inner(facts, true)?;
    validate_shared_identity_kinds(facts)
}

// Use this for incoming deployment definitions, not historical DDL reproduction.
// Old journal facts may contain the pre-fix shared UUID metadata and must remain
// readable so migration can report the mismatch without silently rewriting data.
fn validate_shared_identity_kinds(facts: &Value) -> Result<(), Value> {
    for (name, resource) in facts["resources"].as_object().into_iter().flatten() {
        let Some(target) = resource["fields"]["id"]["ty"].as_str().and_then(|ty| ty.strip_prefix("Ref<")).and_then(|ty| ty.strip_suffix('>')) else {
            continue;
        };
        let actual = spike_v2_read::id_wire::id_kind(facts, name);
        let expected = spike_v2_read::id_wire::id_kind(facts, target);
        if actual != expected {
            return Err(err("BAD_FACTS", &format!("{name}.id 공유 기본키 종류가 {target}.id와 다름 ({actual} / {expected})")));
        }
    }
    Ok(())
}

/// Structural checks without the encryption runtime gate. Only the verified-adopt path may
/// use this, and only together with a full AEAD cell verification before any mutation.
fn validate_structure(facts: &Value) -> Result<(), Value> {
    validate_inner(facts, false)
}

static ENCRYPTED_FACTS_ALLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Lets this process initialize and migrate a deployment whose facts declare encrypted fields. Only the service CLI calls it, after
/// it has loaded the operator's key source and checked the encryption configuration; the library default stays closed so a
/// caller without that boundary can never create ciphertext columns it cannot serve.
pub fn allow_encrypted_facts() {
    ENCRYPTED_FACTS_ALLOWED.store(true, std::sync::atomic::Ordering::SeqCst);
}

fn validate_inner(facts: &Value, fenced: bool) -> Result<(), Value> {
    if fenced && !ENCRYPTED_FACTS_ALLOWED.load(std::sync::atomic::Ordering::SeqCst) {
        // Header inspection and DDL generation do not authenticate existing cells or make a runtime
        // safe to deploy. Keep initialization, adoption and migrations closed for encrypted facts.
        spike_v1_fixture::sema::require_supported_runtime(facts)
            .map_err(|_| err("BAD_FACTS", "암호화 배포는 키·AEAD 전수 검증·저장 경계가 준비될 때까지 지원하지 않음"))?;
    }
    let resources = facts["resources"].as_object().ok_or_else(|| err("BAD_FACTS", "resources 객체 누락"))?;
    let enums = facts["enums"].as_object().ok_or_else(|| err("BAD_FACTS", "enums 객체 누락"))?;
    let mut tables = BTreeSet::new();
    for (name, values) in enums {
        if !valid_ident(name) || !values.as_array().is_some_and(|a| a.iter().all(|v| v.as_str().is_some_and(valid_ident))) {
            return Err(err("BAD_FACTS", "enum 이름/값 오류"));
        }
    }
    for (name, resource) in resources {
        let table = sqlgen::snake(name);
        if !valid_ident(name) || !valid_ident(&table) || !tables.insert(table) {
            return Err(err("BAD_FACTS", "resource 식별자 오류"));
        }
        if !resource["idKind"].is_null() && resource["idKind"] != "uuid" {
            return Err(err("BAD_FACTS", "지원하지 않는 Id 종류"));
        }
        let fields = resource["fields"].as_object().ok_or_else(|| err("BAD_FACTS", "fields 객체 누락"))?;
        if !resource["unique"].is_array() || !resource["invariants"].is_object() {
            return Err(err("BAD_FACTS", "unique/invariants 형식 오류"));
        }
        let mut columns = BTreeSet::new();
        for (field, desc) in fields {
            if let Some(enc) = desc.get("encrypted") {
                let Some(enc_obj) = enc.as_object() else {
                    return Err(err("BAD_FACTS", "encrypted 메타데이터는 객체여야 함"));
                };
                let Some(scope) = enc_obj.get("scope").and_then(Value::as_object) else {
                    return Err(err("BAD_FACTS", "encrypted scope 객체 누락"));
                };
                let Some(kind) = scope.get("kind").and_then(Value::as_str) else {
                    return Err(err("BAD_FACTS", "encrypted scope kind 누락"));
                };
                match kind {
                    "service" | "owner" => {}
                    "ref" => {
                        let Some(target) = scope.get("target").and_then(Value::as_str) else {
                            return Err(err("BAD_FACTS", "encrypted ref scope target 누락"));
                        };
                        let Some(ref_field) = scope.get("field").and_then(Value::as_str) else {
                            return Err(err("BAD_FACTS", "encrypted ref scope field 누락"));
                        };
                        if !resources.contains_key(target) || !fields.contains_key(ref_field) {
                            return Err(err("BAD_FACTS", "encrypted ref scope 대상 resource/필드 누락"));
                        }
                    }
                    _ => return Err(err("BAD_FACTS", "지원하지 않는 encrypted scope 종류")),
                }
                let lookup = enc_obj.get("lookup").and_then(Value::as_str).unwrap_or("none");
                if lookup != "none" && lookup != "eq" {
                    return Err(err("BAD_FACTS", "지원하지 않는 encrypted lookup 종류"));
                }
                if desc.get("databaseDefault").is_some_and(|v| v == true) {
                    return Err(err("BAD_FACTS", "default database와 encrypted는 함께 사용할 수 없음"));
                }
            }
            let ty = desc["ty"].as_str().ok_or_else(|| err("BAD_FACTS", "필드 타입 누락"))?;
            let base = ty.trim_end_matches('?');
            if desc.get("encrypted").is_some() && !matches!(base, "Text" | "Email" | "Url") && decimal_type(base).is_none() {
                return Err(err("BAD_FACTS", "암호화는 Text, Email, Url, Decimal 타입만 지원함"));
            }
            if let Some(target) = base.strip_prefix("Ref<").and_then(|s| s.strip_suffix('>')) {
                let target_resource = resources.get(target).ok_or_else(|| err("BAD_FACTS", "Ref 대상 resource 누락"))?;
                // The compiler already requires an explicit id for a reference. Imported/stale facts
                // must not reach DDL generation with a foreign key to a nonexistent column.
                if !target_resource["fields"].as_object().is_some_and(|target_fields| target_fields.contains_key("id")) {
                    return Err(err("BAD_FACTS", "Ref 대상 resource에는 명시적 id가 필요함"));
                }
            }
            if let Some(target) = base.strip_prefix("Enum<").and_then(|s| s.strip_suffix('>'))
                && !enums.contains_key(target)
            {
                return Err(err("BAD_FACTS", "Enum 선언 누락"));
            }
            let col = if field != "id" && ty.starts_with("Ref<") { format!("{}_id", sqlgen::snake(field)) } else { sqlgen::snake(field) };
            if !valid_ident(field) || !valid_ident(&col) || !columns.insert(col) || !valid_field_type(ty) {
                return Err(err("BAD_FACTS", "필드 이름/타입 오류"));
            }
            if field == "id" {
                let own = ty == format!("Id<{name}>");
                let shared = !ty.ends_with('?') && ty.strip_prefix("Ref<").and_then(|s| s.strip_suffix('>')).is_some_and(|target| target != name);
                if !own && !shared {
                    return Err(err("BAD_FACTS", "id는 non-null 자기 Id 또는 다른 resource의 공유 기본키 참조여야 함"));
                }
            }
            if !desc["range"].is_null() {
                let Some(range) = desc["range"].as_array().filter(|range| range.len() == 2) else {
                    return Err(err("BAD_FACTS", "range 형식 오류"));
                };
                let (Some(lo), Some(hi)) = (range[0].as_i64(), range[1].as_i64()) else {
                    return Err(err("BAD_FACTS", "range 정수 오류"));
                };
                if !matches!(base, "Text" | "Int") || lo > hi || (base == "Text" && lo < 0) {
                    return Err(err("BAD_FACTS", "range는 Text/Int의 유효 범위여야 함"));
                }
            }
        }
        let mut unique_declarations = BTreeSet::new();
        for item in resource["unique"].as_array().into_iter().flatten() {
            let Some(cols) = item.as_array().filter(|a| !a.is_empty()) else {
                return Err(err("BAD_FACTS", "unique 필드 오류"));
            };
            let mut members = BTreeSet::new();
            let mut ordered = Vec::new();
            for col_val in cols {
                let Some(field_name) = col_val.as_str().filter(|s| fields.contains_key(*s)) else {
                    return Err(err("BAD_FACTS", "unique 필드 오류"));
                };
                if !members.insert(field_name) {
                    return Err(err("BAD_FACTS", "unique 필드 중복"));
                }
                ordered.push(field_name);
                if let Some(enc) = fields[field_name].get("encrypted")
                    && enc.get("lookup").and_then(Value::as_str) != Some("eq")
                {
                    return Err(err("BAD_FACTS", "unique에 포함된 암호화 필드는 lookup: eq 선언이 필요함"));
                }
            }
            if !unique_declarations.insert(ordered) {
                return Err(err("BAD_FACTS", "unique 선언 중복"));
            }
        }
        for key in resource["invariants"].as_object().into_iter().flat_map(|m| m.keys()) {
            if !valid_ident(key) {
                return Err(err("BAD_FACTS", "invariant 이름 오류"));
            }
        }
    }
    if let Some(operations) = facts["operations"].as_object() {
        for operation in operations.values() {
            if let Some(accesses) = operation["access"].as_object() {
                for (access, enabled) in accesses {
                    if let Some(queue) = access.strip_prefix("messages.")
                        && (operation["kind"] != "job"
                            || operation["effect"] != "managed"
                            || *enabled != Value::Bool(true)
                            || !valid_message_queue(queue))
                    {
                        return Err(err("BAD_FACTS", "messages capability는 managed job의 안전한 queue 이름이어야 함"));
                    }
                }
            }
        }
    }
    let mut pending = vec![facts];
    let mut visited = 0usize;
    while let Some(node) = pending.pop() {
        visited += 1;
        if visited > 100_000 {
            return Err(err("BAD_FACTS", "정의 노드 수 초과"));
        }
        match node {
            Value::Array(values) => pending.extend(values),
            Value::Object(values) => {
                if let Some(op) = values.get("cmp")
                    && !op.as_str().is_some_and(|s| matches!(s, "=" | "!=" | "<" | "<=" | ">" | ">="))
                {
                    return Err(err("BAD_FACTS", "정책 비교 연산자 오류"));
                }
                if let Some(target) = values.get("exists")
                    && !target.as_str().is_some_and(|s| resources.contains_key(s))
                {
                    return Err(err("BAD_FACTS", "정책 exists 대상 오류"));
                }
                pending.extend(values.values());
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn configure_schema(schema: &str) -> Result<(), Value> {
    if !aip_execution::storage_identity::valid_managed_schema(schema) {
        return Err(err("BAD_SCHEMA", "schema는 aip_로 시작하는 63바이트 이하 ASCII 식별자여야 함"));
    }
    Ok(())
}

pub fn creation(schema: &str, facts: &Value) -> Result<(Vec<String>, String), Value> {
    creation_inner(schema, facts, true)
}

/// DDL preview for the verified-adopt path. Encrypted facts are structurally validated but
/// the runtime gate is lifted; the caller must verify every cell before mutating anything.
pub fn creation_for_verified_adopt(schema: &str, facts: &Value) -> Result<(Vec<String>, String), Value> {
    creation_inner(schema, facts, false)
}

fn creation_inner(schema: &str, facts: &Value, fenced: bool) -> Result<(Vec<String>, String), Value> {
    configure_schema(schema)?;
    validate_inner(facts, fenced)?;
    if facts["externalStorage"].is_null()
        && facts["resources"]
            .as_object()
            .is_some_and(|rs| rs.values().any(|r| r["fields"].as_object().is_some_and(|fs| fs.values().any(|f| f["databaseDefault"] == true))))
    {
        return Err(err("EXTERNAL_DEFAULT_REQUIRED", "default database는 외부 채택에만 사용한다"));
    }
    let ddl = sqlgen::create_ddl_in(schema, facts).map_err(|reason| {
        if reason.starts_with("invalid or colliding relation name:") || reason.starts_with("invalid or colliding index name:") {
            err("BAD_FACTS", "생성 SQL relation 이름이 AIP 내부 테이블 또는 인덱스와 충돌하거나 길이 제한을 초과함")
        } else {
            err("UNSUPPORTED_SCHEMA", "정의의 SQL 구조를 생성할 수 없음")
        }
    })?;
    validate_generated_relation_names(schema, facts, &ddl)?;
    let hash = digest(&json!(ddl));
    Ok((ddl, hash))
}

/// PostgreSQL tables and indexes share one namespace. Compare the actual generated names,
/// including conditional runtime tables and the server's 63-byte truncation of explicit names.
/// Foreign-key constraints are table-local and do not create indexes; exclusion constraints do.
fn validate_generated_relation_names(schema: &str, facts: &Value, ddl: &[String]) -> Result<(), Value> {
    let mut seen = BTreeSet::new();
    let mut reserve = |name: &str| -> Result<(), Value> {
        // The managed generator emits ASCII identifiers, but reject unexpected names rather than slicing UTF-8.
        if !name.is_ascii() {
            return Err(err("BAD_FACTS", "생성 SQL 식별자가 ASCII가 아님"));
        }
        let physical = &name[..name.len().min(63)];
        if !seen.insert(physical.to_owned()) {
            return Err(err("BAD_FACTS", &format!("생성 SQL relation 이름이 AIP 내부 테이블 또는 인덱스와 충돌함: {physical}")));
        }
        Ok(())
    };
    for name in [META, JOURNAL, "aip_principals", "aip_idem"] {
        reserve(name)?;
    }
    let actor = facts["actor"].as_str().unwrap_or("");
    if spike_v2_read::id_wire::id_kind(facts, actor) == "uuid" {
        reserve("aip_actor_identities")?;
    } else if facts["actorMode"] == "principal" || !facts["externalStorage"].is_null() {
        reserve("aip_actors")?;
    }
    let table_prefix = format!("CREATE TABLE {schema}.");
    for sql in ddl {
        if let Some(rest) = sql.strip_prefix(&table_prefix) {
            let name = rest.split_once(" (").map(|(name, _)| name).ok_or_else(|| err("BAD_FACTS", "생성 CREATE TABLE 형식 오류"))?;
            reserve(name)?;
        } else if let Some(rest) = sql.strip_prefix("CREATE UNIQUE INDEX ").or_else(|| sql.strip_prefix("CREATE INDEX ")) {
            let name = rest.split_whitespace().next().ok_or_else(|| err("BAD_FACTS", "생성 INDEX 이름 누락"))?;
            reserve(name)?;
        } else if let Some((_, rest)) = sql.split_once(" ADD CONSTRAINT ")
            && sql.starts_with("ALTER TABLE ")
            && let Some((name, _)) = rest.split_once(" EXCLUDE USING ")
        {
            reserve(name)?;
        }
    }
    Ok(())
}

fn valid_message_queue(value: &str) -> bool {
    let mut bytes = value.bytes();
    let Some(first) = bytes.next() else { return false };
    value.len() <= 128 && (first.is_ascii_alphabetic() || first == b'_') && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}

async fn connect(db_url: &str) -> Result<spike_v2_read::OwnedConnection, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(db_url))
        .await
        .map_err(|_| err("DB_CONNECT", "DB 연결 시간 초과"))?
        .map_err(|_| err("DB_CONNECT", "DB 연결 실패"))
}

async fn catalog(db: &impl GenericClient, schema: &str) -> Result<Value, Value> {
    db.batch_execute("SET LOCAL search_path TO pg_catalog").await.map_err(|_| err("DB_CATALOG", "catalog 설정 실패"))?;
    let text = spike_v2_read::catalog::relations_v1_text(db, schema).await.map_err(|_| err("DB_CATALOG", "catalog 조회 실패"))?;
    let mut value: Value = serde_json::from_str(&text).map_err(|_| err("DB_CATALOG", "catalog 형식 오류"))?;
    value["functions"] = spike_v2_read::catalog::functions(db, schema, spike_v2_read::catalog::FunctionScope::ProductMigration)
        .await
        .map_err(|_| err("DB_CATALOG", "함수 정의 조회 실패"))?;
    Ok(value)
}

async fn structure(db: &impl GenericClient, schema: &str) -> Result<String, Value> {
    Ok(digest(&json!({"format":"prototype-catalog-v1","catalog":catalog(db,schema).await?})))
}

fn normalized_catalog(mut value: Value, from: &str, to: &str) -> Value {
    if let Some(relations) = value["relations"].as_array_mut() {
        for relation in relations {
            if let Some(columns) = relation.get_mut(5).and_then(Value::as_array_mut) {
                for column in columns.iter_mut() {
                    if let Some(parts) = column.as_array_mut()
                        && parts.len() > 1
                    {
                        parts.remove(1);
                    }
                }
                columns.sort_by(|a, b| a[0].as_str().cmp(&b[0].as_str()));
            }
        }
    }
    fn rewrite(v: &mut Value, from: &str, to: &str) {
        match v {
            Value::String(s) => *s = s.replace(from, to),
            Value::Array(a) => {
                for x in a {
                    rewrite(x, from, to);
                }
            }
            Value::Object(o) => {
                for x in o.values_mut() {
                    rewrite(x, from, to);
                }
            }
            _ => {}
        }
    }
    rewrite(&mut value, from, to);
    value
}

async fn verify_target(db: &impl GenericClient, schema: &str, facts: &Value) -> Result<(), Value> {
    verify_target_inner(db, schema, facts, true).await
}

async fn verify_target_inner(db: &impl GenericClient, schema: &str, facts: &Value, fenced: bool) -> Result<(), Value> {
    let shadow = format!("aip_migration_shadow_{}_{}", std::process::id(), NEXT_SHADOW.fetch_add(1, Ordering::Relaxed));
    if serde_json::to_string(facts).map_err(|_| err("TARGET_CHECK", "정의 직렬화 실패"))?.contains(&shadow) {
        return Err(err("TARGET_CHECK", "임시 schema 이름이 정의와 겹침"));
    }
    let (ddl, _) = creation_inner(&shadow, facts, fenced)?;
    for sql in &ddl {
        db.batch_execute(sql).await.map_err(|_| err("TARGET_CHECK", "목표 구조 생성 실패"))?;
    }
    db.batch_execute(&metadata_sql(&shadow, facts)?).await.map_err(|_| err("TARGET_CHECK", "목표 metadata 생성 실패"))?;
    let expected = normalized_catalog(catalog(db, &shadow).await?, &shadow, schema);
    let actual = normalized_catalog(catalog(db, schema).await?, schema, schema);
    if expected != actual {
        return Err(err("TARGET_MISMATCH", "변경 후 DB 구조가 새 정의의 fresh schema와 다름"));
    }
    db.batch_execute(&format!("DROP SCHEMA {shadow} CASCADE")).await.map_err(|_| err("TARGET_CHECK", "목표 임시 schema 정리 실패"))?;
    Ok(())
}

fn metadata_sql(schema: &str, facts: &Value) -> Result<String, Value> {
    let actor = facts["actor"].as_str().ok_or_else(|| err("UNSUPPORTED_SCHEMA", "운영 actor resource가 필요함"))?;
    let managed = facts["actorMode"] == "principal" && actor == "principal" && !facts["resources"].get(actor).is_some_and(Value::is_object);
    if !managed && (!facts["actorMode"].is_null() || !facts["resources"].get(actor).is_some_and(Value::is_object)) {
        return Err(err("UNSUPPORTED_SCHEMA", "actor resource 누락"));
    }
    let uuid = spike_v2_read::id_wire::id_kind(facts, actor) == "uuid";
    let external = !facts["externalStorage"].is_null();
    let actor_table = if uuid {
        "aip_actor_identities".to_string()
    } else if managed || external {
        "aip_actors".to_string()
    } else {
        sqlgen::snake(actor)
    };
    let identities = if uuid {
        format!(
            "CREATE TABLE {schema}.aip_actor_identities(id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY, resource_id uuid NOT NULL UNIQUE); CREATE FUNCTION {schema}.aip_reject_actor_resource_change() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.resource_id IS DISTINCT FROM OLD.resource_id THEN RAISE EXCEPTION 'actor resource identity is immutable' USING ERRCODE='23514'; END IF; RETURN NEW; END $$; CREATE TRIGGER aip_actor_resource_immutable BEFORE UPDATE OF resource_id ON {schema}.aip_actor_identities FOR EACH ROW EXECUTE FUNCTION {schema}.aip_reject_actor_resource_change(); "
        )
    } else if managed || external {
        format!("CREATE TABLE {schema}.aip_actors (id bigint PRIMARY KEY CHECK(id>0)); ")
    } else {
        String::new()
    };
    Ok(format!(
        "{identities}CREATE TABLE {schema}.{META} (singleton boolean PRIMARY KEY CHECK(singleton), facts jsonb NOT NULL, facts_digest text NOT NULL, ddl_digest text NOT NULL, structure_digest text NOT NULL, generator_version integer NOT NULL, runtime_wire text CHECK(runtime_wire IN ('safe','decimal'))); CREATE TABLE {schema}.{JOURNAL} (id bigint GENERATED BY DEFAULT AS IDENTITY PRIMARY KEY, plan_digest text NOT NULL, old_digest text, new_digest text NOT NULL, steps jsonb NOT NULL, approval text, applied_at timestamptz NOT NULL DEFAULT now()); CREATE TABLE {schema}.aip_principals (issuer text NOT NULL, subject text NOT NULL, actor_id bigint NOT NULL REFERENCES {schema}.{actor_table}(id), enabled boolean NOT NULL DEFAULT true, min_iat bigint NOT NULL DEFAULT 0, PRIMARY KEY (issuer,subject)); CREATE FUNCTION {schema}.aip_reject_principal_actor_change() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN IF NEW.actor_id IS DISTINCT FROM OLD.actor_id THEN RAISE EXCEPTION 'principal actor_id is immutable' USING ERRCODE='23514'; END IF; RETURN NEW; END $$; CREATE TRIGGER aip_principal_actor_immutable BEFORE UPDATE OF actor_id ON {schema}.aip_principals FOR EACH ROW EXECUTE FUNCTION {schema}.aip_reject_principal_actor_change(); CREATE TABLE {schema}.aip_idem (principal text NOT NULL, key text NOT NULL, request text NOT NULL, result jsonb NOT NULL, PRIMARY KEY (principal,key))"
    ))
}

pub async fn init(db_url: &str, schema: &str, facts: &Value) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(25), init_inner(db_url, schema, facts, None))
        .await
        .map_err(|_| err("INIT_UNSETTLED", "초기화 기한 초과; journal과 catalog로 커밋 여부 확인 필요"))?
}

pub async fn init_with_wire(db_url: &str, schema: &str, facts: &Value, wire: &str) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(25), init_inner(db_url, schema, facts, Some(wire)))
        .await
        .map_err(|_| err("INIT_UNSETTLED", "초기화 기한 초과; journal과 catalog로 커밋 여부 확인 필요"))?
}

fn wire_label(wire: &str) -> Result<&'static str, Value> {
    match wire {
        "safe" => Ok(IdWire::SafeNumber.label()),
        "decimal" => Ok(IdWire::DecimalString.label()),
        _ => Err(err("BAD_WIRE_MODE", "wire는 safe 또는 decimal이어야 함")),
    }
}

pub(crate) async fn validate_existing_wire(db: &impl GenericClient, schema: &str, wire: &str) -> Result<(), Value> {
    configure_schema(schema)?;
    let label = wire_label(wire)?;
    let pattern = format!("^(actor:-?[0-9]+|anonymous):ids:{label}$");
    let incompatible: bool = db
        .query_one(&format!("SELECT EXISTS(SELECT 1 FROM {schema}.aip_idem WHERE principal !~ $1)"), &[&pattern])
        .await
        .map_err(|_| err("DB_WIRE_BIND", "기존 멱등성 principal 확인 실패"))?
        .get(0);
    if incompatible {
        return Err(err("WIRE_MODE_MISMATCH", "기존 멱등성 기록에 다른 wire 또는 알 수 없는 principal이 있음"));
    }
    Ok(())
}

/// A failed `init` statement. Only the SQLSTATE class decides the code, never the server's message (it can name objects or
/// values): an object that already exists means the schema was initialized before, which the operator fixes differently from
/// a missing privilege or a broken statement.
fn init_sql_error(error: tokio_postgres::Error) -> Value {
    use tokio_postgres::error::SqlState;
    match error.code() {
        Some(code) if [&SqlState::DUPLICATE_SCHEMA, &SqlState::DUPLICATE_TABLE, &SqlState::DUPLICATE_OBJECT].contains(&code) => {
            err("SCHEMA_EXISTS", "schema 또는 객체가 이미 있음; 새 schema 이름을 쓰거나 migrate를 사용")
        }
        Some(code) if code == &SqlState::INSUFFICIENT_PRIVILEGE => err("DB_PRIVILEGE", "초기화 권한 부족; migration 역할의 CREATE 권한을 확인"),
        _ => err("DB_INIT", "초기화 SQL 실패; 트랜잭션 취소"),
    }
}

async fn init_inner(db_url: &str, schema: &str, facts: &Value, wire: Option<&str>) -> Result<Value, Value> {
    if let Some(wire) = wire {
        wire_label(wire)?;
    }
    validate_facts(facts)?;
    let (ddl, ddl_digest) = creation(schema, facts)?;
    if facts["resources"]
        .as_object()
        .is_some_and(|rs| rs.values().any(|r| r["fields"].as_object().is_some_and(|fs| fs.values().any(|f| f["databaseDefault"] == true))))
    {
        return Err(err("EXTERNAL_DEFAULT_REQUIRED", "default database는 외부 채택에만 사용한다"));
    }
    let mut db = connect(db_url).await?;
    let tx = db.transaction().await.map_err(|_| err("DB_INIT", "초기화 트랜잭션 시작 실패"))?;
    tx.batch_execute("SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='20s'").await.map_err(|_| err("DB_INIT", "초기화 기한 설정 실패"))?;
    for s in &ddl {
        tx.batch_execute(s).await.map_err(init_sql_error)?;
    }
    tx.batch_execute(&metadata_sql(schema, facts)?).await.map_err(init_sql_error)?;
    let structure_digest = structure(&tx, schema).await?;
    let facts_digest = digest(facts);
    tx.execute(
        &format!("INSERT INTO {schema}.{META} (singleton,facts,facts_digest,ddl_digest,structure_digest,generator_version,runtime_wire) VALUES (true,$1,$2,$3,$4,$5,$6)"),
        &[facts, &facts_digest, &ddl_digest, &structure_digest, &VERSION, &wire],
    )
    .await
    .map_err(|_| err("DB_INIT", "metadata 저장 실패"))?;
    tx.execute(
        &format!("INSERT INTO {schema}.{JOURNAL} (plan_digest,old_digest,new_digest,steps) VALUES ($1,NULL,$2,$3)"),
        &[&format!("init:{facts_digest}"), &facts_digest, &json!(ddl)],
    )
    .await
    .map_err(|_| err("DB_INIT", "journal 저장 실패"))?;
    tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "초기화 커밋 결과 불명; preflight로 확인 필요"))?;
    Ok(json!({"ok":true,"schema":schema,"factsDigest":facts_digest,"ddlDigest":ddl_digest,"structureDigest":structure_digest}))
}

#[derive(Clone)]
struct Marker {
    facts: Value,
    facts_digest: String,
    ddl_digest: String,
    structure_digest: String,
    generator_version: i32,
}

async fn marker(db: &impl GenericClient, schema: &str) -> Result<Marker, Value> {
    let row = db
        .query_opt(&format!("SELECT facts,facts_digest,ddl_digest,structure_digest,generator_version FROM {schema}.{META} WHERE singleton=true"), &[])
        .await
        .map_err(|_| err("SCHEMA_NOT_READY", "migration metadata가 없는 schema; 기존 marker 자동 채택 거부"))?
        .ok_or_else(|| err("SCHEMA_NOT_READY", "migration metadata가 비어 있음"))?;
    let m =
        Marker { facts: row.get(0), facts_digest: row.get(1), ddl_digest: row.get(2), structure_digest: row.get(3), generator_version: row.get(4) };
    let journal = db
        .query_opt(&format!("SELECT new_digest FROM {schema}.{JOURNAL} ORDER BY id DESC LIMIT 1"), &[])
        .await
        .map_err(|_| err("SCHEMA_NOT_READY", "migration journal 조회 실패"))?
        .ok_or_else(|| err("SCHEMA_NOT_READY", "migration journal이 비어 있음"))?;
    let journal_digest: String = journal.get(0);
    if journal_digest != m.facts_digest {
        return Err(err("WIRE.SCHEMA_MISMATCH", "metadata와 journal의 마지막 정의가 다름"));
    }
    Ok(m)
}

async fn verified_marker(db: &impl GenericClient, schema: &str) -> Result<Marker, Value> {
    verified_marker_with_gate(db, schema, true).await
}

async fn verified_adopt_marker(db: &impl GenericClient, schema: &str, verified: bool) -> Result<Marker, Value> {
    verified_marker_with_gate(db, schema, !verified).await
}

async fn verified_marker_with_gate(db: &impl GenericClient, schema: &str, fenced: bool) -> Result<Marker, Value> {
    let m = marker(db, schema).await?;
    if m.generator_version != VERSION || m.facts_digest != digest(&m.facts) {
        return Err(err("WIRE.SCHEMA_MISMATCH", "metadata의 facts 또는 생성기 버전 불일치"));
    }
    if m.ddl_digest != creation_inner(schema, &m.facts, fenced)?.1 {
        // The operator has to act in both cases, but differently: an earlier release's schema is upgraded, anything else is drift.
        let known_earlier_release = historical_ddl_kind(schema, &m.facts, &m.ddl_digest).is_some();
        return Err(err(
            "WIRE.SCHEMA_MISMATCH",
            if known_earlier_release {
                "이전 릴리스가 만든 schema라 업그레이드가 필요함: aip service migrate로 계획을 확인하고 --apply로 적용한 뒤 다시 시작"
            } else {
                "metadata의 DDL이 이 릴리스의 생성기와 다르며 알려진 이전 형식도 아님"
            },
        ));
    }
    if m.structure_digest != structure(db, schema).await? {
        return Err(err("WIRE.SCHEMA_MISMATCH", "실제 DB 구조가 journal 구조와 다름"));
    }
    Ok(m)
}

#[derive(Clone, Copy, Default)]
struct HistoricalDdl {
    missing_trace: bool,
    /// `aip_jobs.reject_code` and `reject_message` (the business reason of a rejected job). Always missing when `missing_trace` is.
    missing_reject: bool,
    missing_shared_pk: bool,
}

/// Match exact historical DDL fingerprints, not a guessed generator version or a catalog heuristic.
/// The historical changes may coexist in a deployment: the shared primary key and, newest first, the job reject columns and the
/// job trace column (a schema without the trace column also lacks the reject columns, which were added later).
fn historical_ddl_kind(schema: &str, facts: &Value, stored: &str) -> Option<HistoricalDdl> {
    let (current, _) = creation(schema, facts).ok()?;
    let shared = sqlgen::create_ddl_before_shared_primary_key(schema, facts).ok()?;
    let has_shared_variant = shared != current;
    for missing_shared_pk in [false, true] {
        if missing_shared_pk && !has_shared_variant {
            continue;
        }
        let base = if missing_shared_pk { &shared } else { &current };
        for (missing_reject, missing_trace) in [(false, false), (true, false), (true, true)] {
            if !missing_shared_pk && !missing_reject {
                continue; // the current DDL itself
            }
            let Ok(ddl) = without_job_columns(schema, base.clone(), missing_reject, missing_trace) else { continue };
            if digest(&json!(ddl)) == stored {
                return Some(HistoricalDdl { missing_trace, missing_reject, missing_shared_pk });
            }
        }
    }
    None
}

/// The stored catalog digest still has to match exactly, so other database drift remains fatal.
async fn verified_marker_for_migration(db: &impl GenericClient, schema: &str) -> Result<(Marker, HistoricalDdl), Value> {
    let m = marker(db, schema).await?;
    if m.generator_version != VERSION || m.facts_digest != digest(&m.facts) {
        return Err(err("WIRE.SCHEMA_MISMATCH", "metadata의 facts 또는 생성기 버전 불일치"));
    }
    let current_ddl_digest = creation(schema, &m.facts)?.1;
    let historical = if m.ddl_digest == current_ddl_digest {
        HistoricalDdl::default()
    } else {
        historical_ddl_kind(schema, &m.facts, &m.ddl_digest).ok_or_else(|| err("WIRE.SCHEMA_MISMATCH", "metadata의 facts 또는 생성기 버전 불일치"))?
    };
    if m.structure_digest != structure(db, schema).await? {
        return Err(err("WIRE.SCHEMA_MISMATCH", "실제 DB 구조가 journal 구조와 다름"));
    }
    for (missing, column) in
        [(historical.missing_trace, "trace_id"), (historical.missing_reject, "reject_code"), (historical.missing_reject, "reject_message")]
    {
        if !missing {
            continue;
        }
        let column_exists: bool = db
            .query_one(
                "SELECT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema=$1 AND table_name='aip_jobs' AND column_name=$2)",
                &[&schema, &column],
            )
            .await
            .map_err(|_| err("DB_CATALOG", "durable job catalog 조회 실패"))?
            .get(0);
        if column_exists {
            return Err(err("WIRE.SCHEMA_MISMATCH", "이전 durable job DDL marker와 실제 aip_jobs 열 구조가 다름"));
        }
    }
    Ok((m, historical))
}

#[cfg(test)]
fn parent_job_ddl_digest(schema: &str, facts: &Value) -> Result<String, Value> {
    Ok(digest(&json!(parent_job_ddl(schema, facts)?)))
}

/// The creation statements as the version before `aip_jobs.trace_id` generated them. That version wrote
/// `result_expires_at timestamptz, UNIQUE(...)`, so the column is removed together with its trailing space; leaving the space
/// behind produced a statement no real deployment ever stored, and the upgrade then refused every genuine old schema.
#[cfg(test)]
fn parent_job_ddl(schema: &str, facts: &Value) -> Result<Vec<String>, Value> {
    if !facts["operations"].as_object().is_some_and(|operations| operations.values().any(|operation| operation["kind"] == "job")) {
        return Err(err("WIRE.SCHEMA_MISMATCH", "알 수 없는 migration DDL marker"));
    }
    let (ddl, _) = creation(schema, facts)?;
    without_job_columns(schema, ddl, true, true)
}

/// The creation statements as the version before `aip_jobs.reject_code` and `reject_message` generated them (they follow `trace_id`).
#[cfg(test)]
fn without_reject_ddl(schema: &str, facts: &Value) -> Result<Vec<String>, Value> {
    let (ddl, _) = creation(schema, facts)?;
    without_job_columns(schema, ddl, true, false)
}

/// Removes the job columns a historical release did not have, each together with its trailing space.
fn without_job_columns(schema: &str, mut ddl: Vec<String>, reject: bool, trace: bool) -> Result<Vec<String>, Value> {
    if !reject && !trace {
        return Ok(ddl);
    }
    let jobs = ddl
        .iter_mut()
        .find(|statement| statement.starts_with(&format!("CREATE TABLE {schema}.aip_jobs ")))
        .ok_or_else(|| err("WIRE.SCHEMA_MISMATCH", "알 수 없는 migration DDL marker"))?;
    for (wanted, column) in [(reject, "reject_code text, reject_message text, "), (trace, "trace_id text, ")] {
        if !wanted {
            continue;
        }
        if jobs.matches(column).count() != 1 {
            return Err(err("WIRE.SCHEMA_MISMATCH", "durable job DDL이 알려진 이전 버전과 다름"));
        }
        *jobs = jobs.replace(column, "");
    }
    Ok(ddl)
}

pub async fn preflight(db_url: &str, schema: &str, facts: &Value) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(12), preflight_inner(db_url, schema, facts))
        .await
        .map_err(|_| err("DB_PREFLIGHT_TIMEOUT", "기동 검사 기한 초과"))?
}

async fn preflight_inner(db_url: &str, schema: &str, facts: &Value) -> Result<Value, Value> {
    configure_schema(schema)?;
    let mut db = connect(db_url).await?;
    let tx = db.transaction().await.map_err(|_| err("DB_PREFLIGHT", "트랜잭션 시작 실패"))?;
    tx.batch_execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY; SET LOCAL statement_timeout='10s'")
        .await
        .map_err(|_| err("DB_PREFLIGHT", "snapshot 설정 실패"))?;
    let m = verified_marker(&tx, schema).await?;
    if !spike_v2_read::external::matches(&tx, facts).await.map_err(|_| err("DB_CATALOG", "외부 catalog 조회 실패"))? {
        return Err(err("WIRE.SCHEMA_MISMATCH", "외부 업무 schema에 drift가 있음"));
    }
    validate_facts(facts)?;
    let (_, ddl_digest) = creation(schema, facts)?;
    if m.facts_digest != digest(facts) || m.ddl_digest != ddl_digest {
        return Err(err("WIRE.SCHEMA_MISMATCH", "정의와 배포된 facts/DDL이 다름"));
    }
    tx.commit().await.map_err(|_| err("DB_PREFLIGHT", "snapshot 종료 실패"))?;
    Ok(json!({"ok":true,"schema":schema,"factsDigest":m.facts_digest,"structureDigest":m.structure_digest}))
}

pub async fn bind_wire(db_url: &str, schema: &str, wire: &str) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(25), bind_wire_inner(db_url, schema, wire))
        .await
        .map_err(|_| err("WIRE_BIND_UNSETTLED", "wire 고정 기한 초과; metadata를 조회해 커밋 여부 확인 필요"))?
}

async fn bind_wire_inner(db_url: &str, schema: &str, wire: &str) -> Result<Value, Value> {
    configure_schema(schema)?;
    wire_label(wire)?;
    let mut db = connect(db_url).await?;
    let tx = db.transaction().await.map_err(|_| err("DB_WIRE_BIND", "wire 고정 트랜잭션 시작 실패"))?;
    tx.batch_execute("SET TRANSACTION ISOLATION LEVEL READ COMMITTED; SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='20s'")
        .await
        .map_err(|_| err("DB_WIRE_BIND", "wire 고정 기한 설정 실패"))?;
    tx.execute("SELECT pg_advisory_xact_lock(1095323725, hashtext($1))", &[&schema]).await.map_err(|_| err("DB_LOCK", "wire 고정 잠금 실패"))?;
    let external = !marker(&tx, schema).await?.facts["externalStorage"].is_null();
    if !external {
        lock_managed_tables(&tx, schema).await?;
    }
    verified_marker(&tx, schema).await?;
    let row = tx
        .query_one(&format!("SELECT runtime_wire FROM {schema}.{META} WHERE singleton=true FOR UPDATE"), &[])
        .await
        .map_err(|_| err("SCHEMA_NOT_READY", "wire metadata 조회 실패"))?;
    let bound: Option<String> = row.get(0);
    if let Some(bound) = bound {
        if bound != wire {
            return Err(err("WIRE_MODE_MISMATCH", "기존 배포 wire와 요청 wire가 다름"));
        }
        tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "wire 재조회 종료 결과 불명"))?;
        return Ok(json!({"ok":true,"schema":schema,"wire":wire,"alreadyBound":true}));
    }
    if external {
        return Err(err("WIRE_MODE_MISMATCH", "외부 채택은 배포 시 wire가 고정되어야 함"));
    }
    validate_existing_wire(&tx, schema, wire).await?;
    tx.execute(&format!("UPDATE {schema}.{META} SET runtime_wire=$1 WHERE singleton=true"), &[&wire])
        .await
        .map_err(|_| err("DB_WIRE_BIND", "wire metadata 저장 실패"))?;
    tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "wire 고정 커밋 결과 불명; metadata 조회 필요"))?;
    Ok(json!({"ok":true,"schema":schema,"wire":wire,"alreadyBound":false}))
}

#[derive(Clone)]
struct Step {
    sql: String,
    class: &'static str,
    value: Option<String>,
    reason: String,
}
impl Step {
    fn json(&self) -> Value {
        json!({"sql":self.sql,"class":self.class,"value":self.value,"reason":self.reason})
    }
}

fn split_top(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let (mut depth, mut single, mut double) = (0i32, false, false);
    for c in s.chars() {
        match c {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double => depth -= 1,
            ',' if depth == 0 && !single && !double => {
                out.push(current.trim().to_string());
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    if !current.trim().is_empty() {
        out.push(current.trim().to_string());
    }
    out
}

fn table_defs(ddl: &[String], schema: &str) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for statement in ddl {
        let Some(rest) = statement.strip_prefix(&format!("CREATE TABLE {schema}.")) else { continue };
        let Some((name, body)) = rest.split_once(" (") else { continue };
        let body = body.strip_suffix(')').unwrap_or(body);
        let mut fields = BTreeMap::new();
        for entry in split_top(body) {
            if let Some((name, _)) = entry.split_once(' ') {
                let key = name
                    .strip_prefix('"')
                    .and_then(|quoted| quoted.strip_suffix('"'))
                    .map_or_else(|| name.to_string(), |quoted| quoted.replace("\"\"", "\""));
                fields.insert(key, entry);
            }
        }
        out.insert(name.to_string(), fields);
    }
    out
}

#[derive(Default)]
struct Directives {
    backfill: BTreeMap<(String, String), Value>,
    convert: BTreeMap<(String, String), String>,
}

fn parse_directives(migration: &Option<Value>) -> Result<Directives, Value> {
    let Some(value) = migration else { return Ok(Directives::default()) };
    let obj = value.as_object().ok_or_else(|| err("BAD_MIGRATION", "migration은 객체여야 함"))?;
    if obj.keys().any(|k| k != "backfill" && k != "convert") {
        return Err(err("BAD_MIGRATION", "알 수 없는 migration 지시"));
    }
    let mut out = Directives::default();
    for (key, items) in obj {
        let items = items.as_array().ok_or_else(|| err("BAD_MIGRATION", "migration 지시는 배열이어야 함"))?;
        for item in items {
            let fields = item.as_object().ok_or_else(|| err("BAD_MIGRATION", "migration 항목은 객체여야 함"))?;
            let expected = if key == "backfill" { "value" } else { "to" };
            if fields.len() != 3 || fields.keys().any(|k| k != "resource" && k != "field" && k != expected) {
                return Err(err("BAD_MIGRATION", "migration 항목 필드 오류"));
            }
            let resource = item["resource"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| err("BAD_MIGRATION", "resource 이름 오류"))?;
            let field = item["field"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| err("BAD_MIGRATION", "field 이름 오류"))?;
            let pair = (resource.to_string(), field.to_string());
            if key == "backfill" {
                if !(item["value"].is_string() || item["value"].is_number() || item["value"].is_boolean()) {
                    return Err(err("BAD_MIGRATION", "backfill 값은 정형 scalar여야 함"));
                }
                if out.backfill.insert(pair, item["value"].clone()).is_some() {
                    return Err(err("BAD_MIGRATION", "backfill 중복"));
                }
            } else {
                let to = item["to"].as_str().ok_or_else(|| err("BAD_MIGRATION", "convert 대상 타입 누락"))?;
                if out.convert.insert(pair, to.to_string()).is_some() {
                    return Err(err("BAD_MIGRATION", "convert 중복"));
                }
            }
        }
    }
    Ok(out)
}

/// Validate only a newly supplied, typed constant backfill. Existing rows
/// and conversions retain their established migration semantics; the original
/// valid Time spelling remains in the approved plan's value and digest.
fn typed_literal(facts: &Value, value: Value, field: &str, descriptor: &Value) -> Result<String, Value> {
    let ty = descriptor["ty"].as_str().unwrap_or("");
    let base = ty.trim_end_matches('?');
    let typed = if decimal_type(base).is_some() {
        spike_v2_read::scalar::parse(&json!({"enums":{}}), base, &value)
            .map(|(value, _)| value)
            .map_err(|_| err("BAD_MIGRATION", "backfill 값이 Decimal precision/scale과 맞지 않음"))?
    } else {
        match base {
            "Time" => spike_v2_read::scalar::parse(facts, base, &value).ok().and_then(|_| value.as_str().map(str::to_string)),
            "Text" | "Url" | "Email" | "Date" | "Int" | "Bool" => spike_v2_read::scalar::parse(facts, base, &value).ok().map(|(value, _)| value),
            t if t.starts_with("Enum<") && t.ends_with('>') => spike_v2_read::scalar::parse(facts, base, &value).ok().map(|(value, _)| value),
            t if t.starts_with("Ref<") && t.ends_with('>') => {
                if spike_v2_read::id_wire::id_cast(facts, t) == "uuid" {
                    value.as_str().and_then(|s| spike_v2_read::id_wire::parse_uuid(s).ok().map(|v| v.to_string()))
                } else {
                    value.as_i64().map(|n| n.to_string())
                }
            }
            _ => None,
        }
        .ok_or_else(|| err("BAD_MIGRATION", "backfill 값의 JSON 타입이 필드와 다름"))?
    };
    spike_v2_read::scalar::validate_range(&json!([field, ty, descriptor["range"]]), &value, "BAD_MIGRATION")
        .map_err(|_| err("BAD_MIGRATION", "backfill 값이 선언한 필드 범위와 맞지 않음"))?;
    Ok(typed)
}

fn backfill_cast(facts: &Value, ty: &str) -> Option<String> {
    if let Some((precision, scale)) = decimal_type(ty.trim_end_matches('?')) {
        return Some(format!("numeric({precision},{scale})"));
    }
    match ty.trim_end_matches('?') {
        "Text" | "Email" | "Url" => Some("text".into()),
        "Int" => Some("bigint".into()),
        "Bool" => Some("boolean".into()),
        "Time" => Some("timestamptz".into()),
        "Date" => Some("date".into()),
        "Json" => Some("jsonb".into()),
        t if t.starts_with("Enum<") && t.ends_with('>') => Some("text".into()),
        t if (t.starts_with("Ref<") || t.starts_with("Id<")) && t.ends_with('>') => Some(spike_v2_read::id_wire::id_cast(facts, t).into()),
        _ => None,
    }
}

fn physical_type(facts: &Value, ty: &str) -> Option<String> {
    if let Some((precision, scale)) = decimal_type(ty.trim_end_matches('?')) {
        return Some(format!("numeric({precision},{scale})"));
    }
    match ty.trim_end_matches('?') {
        "Text" | "Email" | "Url" => Some("text".into()),
        "Int" => Some("bigint".into()),
        "Bool" => Some("boolean".into()),
        "Time" => Some("timestamptz".into()),
        "Date" => Some("date".into()),
        "Json" => Some("jsonb".into()),
        t if t.starts_with("Enum<") && t.ends_with('>') => Some("text".into()),
        t if (t.starts_with("Ref<") || t.starts_with("Id<")) && t.ends_with('>') => Some(spike_v2_read::id_wire::id_cast(facts, t).into()),
        _ => None,
    }
}

fn check_clause(def: &str) -> Option<String> {
    let at = def.find(" CHECK (")?;
    Some(def[at + 1..].strip_suffix(" NOT NULL").unwrap_or(&def[at + 1..]).to_string())
}

fn reference_clause(def: &str) -> Option<String> {
    let at = def.find(" REFERENCES ")?;
    Some(def[at + 1..].strip_suffix(" NOT NULL").unwrap_or(&def[at + 1..]).to_string())
}

/// Column names come from `sqlgen::column` unquoted because they double as lookup keys into the generated `CREATE TABLE`; any SQL
/// that interpolates one must quote it the way the generator did, or a field named after a PostgreSQL keyword breaks the migration.
fn pg_ident(name: &str) -> String {
    sqlgen::Dialect::Postgres.ident(name)
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

async fn old_column_constraint_names(db: &impl GenericClient, schema: &str, table: &str, col: &str, kind: char) -> Result<Vec<String>, Value> {
    let rows = db.query("SELECT c.conname FROM pg_constraint c JOIN pg_class t ON t.oid=c.conrelid JOIN pg_namespace n ON n.oid=t.relnamespace JOIN pg_attribute a ON a.attrelid=t.oid AND a.attnum=ANY(c.conkey) WHERE n.nspname=$1 AND t.relname=$2 AND a.attname=$3 AND c.contype::text=$4 ORDER BY c.conname", &[&schema,&table,&col,&kind.to_string()])
        .await.map_err(|_| err("DB_CATALOG", "열 제약 조회 실패"))?;
    Ok(rows.iter().map(|r| r.get(0)).collect())
}

fn extra_object(sql: &str, schema: &str) -> Option<(String, String)> {
    if sql.starts_with("CREATE UNIQUE INDEX ") || sql.starts_with("CREATE INDEX ") {
        let mut words = sql.split_whitespace();
        let _ = words.next();
        let second = words.next()?;
        let name = if second == "UNIQUE" {
            let _ = words.next();
            words.next()?
        } else {
            words.next()?
        };
        if !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return None;
        }
        return Some((format!("index:{name}"), format!("DROP INDEX {schema}.{name}")));
    }
    if let Some(rest) = sql.strip_prefix(&format!("ALTER TABLE {schema}.")) {
        let (table, tail) = rest.split_once(" ADD CONSTRAINT ")?;
        let name = tail.split_whitespace().next()?;
        if !table.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') || !name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
            return None;
        }
        return Some((format!("constraint:{table}:{name}"), format!("ALTER TABLE {schema}.{table} DROP CONSTRAINT {name}")));
    }
    None
}

fn exposed_items(exposure: &Value, part: &str) -> BTreeSet<String> {
    if part == "select" {
        exposure[part].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default()
    } else {
        exposure[part].as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
    }
}

fn classify_exposure(res: &str, old: &Value, new: &Value, changes: &mut Vec<Value>) {
    for part in ["select", "filter", "sort"] {
        let before = exposed_items(old, part);
        let after = exposed_items(new, part);
        for removed in before.difference(&after) {
            changes.push(json!({"class":"Breaking","reason":format!("{res} read {part} {removed} 제거")}));
        }
        for added in after.difference(&before) {
            changes.push(json!({"class":"SecurityReview","reason":format!("{res} read {part} {added} 추가")}));
        }
    }
    let mut before = old.clone();
    let mut after = new.clone();
    for part in ["select", "filter", "sort"] {
        if let Some(m) = before.as_object_mut() {
            m.remove(part);
        }
        if let Some(m) = after.as_object_mut() {
            m.remove(part);
        }
    }
    if before != after
        || old["select"]
            .as_object()
            .zip(new["select"].as_object())
            .is_some_and(|(a, b)| a.iter().any(|(k, v)| b.get(k).is_some_and(|next| next != v)))
    {
        changes.push(json!({"class":"SecurityReview","reason":format!("{res} read 관계/budget/표현 변경")}));
    }
}

async fn lock_managed_tables(db: &impl GenericClient, schema: &str) -> Result<(), Value> {
    let names = db.query("SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=$1 AND c.relkind IN ('r','p') ORDER BY c.relname", &[&schema])
        .await.map_err(|_| err("DB_LOCK", "관리 테이블 목록 조회 실패"))?;
    if names.is_empty() {
        return Err(err("SCHEMA_NOT_READY", "관리 테이블 없음"));
    }
    for row in names {
        let name: String = row.get(0);
        db.batch_execute(&format!("LOCK TABLE {schema}.{} IN ACCESS EXCLUSIVE MODE", quote_ident(&name)))
            .await
            .map_err(|_| err("DB_LOCK", "관리 테이블 잠금 실패"))?;
    }
    Ok(())
}

async fn classify_capacity_changes(
    db: &impl GenericClient,
    schema: &str,
    old_facts: &Value,
    new_facts: &Value,
    directives: &Directives,
    changes: &mut Vec<Value>,
    blocked: &mut bool,
) -> Result<(), Value> {
    for (res, new_resource) in new_facts["resources"].as_object().into_iter().flatten() {
        let Some(old_resource) = old_facts["resources"].get(res) else {
            // A resource added by this migration has no pre-existing rows to violate the new invariant.
            continue;
        };
        let old_invariants = old_facts["resources"][res]["invariants"].as_object();
        for (name, invariant) in new_resource["invariants"].as_object().into_iter().flatten() {
            let enforcement = &invariant["enforcement"];
            if enforcement["kind"] != "lockedCountCheck" || old_invariants.and_then(|invariants| invariants.get(name)) == Some(invariant) {
                continue;
            }
            changes.push(json!({"class":"SecurityReview","reason":format!("{res}.{name} 정원 제약 추가 또는 변경")}));
            let per = invariant["per"].as_str().ok_or_else(|| err("BAD_FACTS", "정원 그룹 필드 누락"))?;
            let col = sqlgen::column(new_facts, res, per).ok_or_else(|| err("BAD_FACTS", "정원 그룹 열 누락"))?;
            let col_sql = pg_ident(&col);
            let max = enforcement["max"].as_i64().filter(|max| *max >= 1).ok_or_else(|| err("BAD_FACTS", "정원 상한 오류"))?;
            let mut cx = sqlgen::Ctx::new(new_facts, None, "");
            let env = sqlgen::Env { this: Some(("t".into(), res.clone())), ..Default::default() };
            let condition = cx.cond(&enforcement["where"], &env).map_err(|_| err("BAD_FACTS", "정원 조건 SQL 생성 실패"))?;
            let old_fields = old_resource["fields"].as_object().ok_or_else(|| err("BAD_FACTS", "기존 fields 객체 누락"))?;
            let new_fields = new_resource["fields"].as_object().ok_or_else(|| err("BAD_FACTS", "새 fields 객체 누락"))?;
            let mut projections = Vec::new();
            let mut params = cx.params.values.clone();
            for (field, descriptor) in new_fields {
                let new_col = sqlgen::column(new_facts, res, field).ok_or_else(|| err("BAD_FACTS", "새 열 이름 오류"))?;
                let new_col_sql = pg_ident(&new_col);
                let new_type =
                    physical_type(new_facts, descriptor["ty"].as_str().unwrap_or("")).ok_or_else(|| err("BAD_FACTS", "정원 검사 물리 타입 오류"))?;
                let expression = if let Some(old_descriptor) = old_fields.get(field) {
                    let old_col = sqlgen::column(old_facts, res, field).ok_or_else(|| err("BAD_FACTS", "기존 열 이름 오류"))?;
                    let old_col_sql = pg_ident(&old_col);
                    let old_type = physical_type(old_facts, old_descriptor["ty"].as_str().unwrap_or(""))
                        .ok_or_else(|| err("BAD_FACTS", "기존 정원 검사 물리 타입 오류"))?;
                    if old_type == new_type { format!("src.{old_col_sql}") } else { format!("src.{old_col_sql}::text::{new_type}") }
                } else if let Some(value) = directives.backfill.get(&(res.clone(), field.clone())) {
                    let typed = typed_literal(new_facts, value.clone(), field, descriptor)?;
                    params.push(Some(typed));
                    format!("${}::text::{new_type}", params.len())
                } else {
                    format!("NULL::{new_type}")
                };
                projections.push(format!("{expression} AS {new_col_sql}"));
            }
            let table = format!("{schema}.{}", sqlgen::snake(res));
            let sql = format!(
                "SELECT EXISTS (SELECT 1 FROM (SELECT {} FROM {table} src) t WHERE t.{col_sql} IS NOT NULL AND ({condition}) IS TRUE GROUP BY t.{col_sql} HAVING count(*) > {max})",
                projections.join(", ")
            );
            let query_params: Vec<&(dyn tokio_postgres::types::ToSql + Sync)> = params.iter().map(|value| value as _).collect();
            let violated: bool = db.query_one(&sql, &query_params).await.map_err(|_| err("DB_CHECK", "기존 정원 데이터 검사 실패"))?.get(0);
            if violated {
                *blocked = true;
                changes.push(json!({"class":"Blocked","reason":format!("{res}.{name} 기존 데이터가 정원 제약을 초과함")}));
            }
        }
        for (name, old_invariant) in old_invariants.into_iter().flatten() {
            if old_invariant["enforcement"]["kind"] == "lockedCountCheck"
                && new_resource["invariants"].get(name) != Some(old_invariant)
                && new_resource["invariants"].get(name).is_none()
            {
                changes.push(json!({"class":"SecurityReview","reason":format!("{res}.{name} 정원 제약 제거로 정책 완화")}));
            }
        }
    }
    Ok(())
}

/// FLOW-02: what a migration may do to the saga compensation table.
///
/// - Removing the last `compensate` declaration while a compensation row is still open (armed for a run in flight, pending, running,
///   failed, unknown, or waiting for an operator) is blocked, as is removing or changing into a non-job the undo operation an open
///   row still names: the undo would lose its way out in the middle of a run. `Unsupported`, the refusal the other "last capability"
///   removals use.
/// - Removing the declaration with nothing open drops the table as a reviewed `Destructive` step (the finished rows are history).
///   The generated schema of the new definition has no such table, and a table that stays behind fails the post-apply structure check.
/// - Declaring it again afterwards creates the table like any new one: removal left nothing behind. A table left by an earlier
///   build's removal is drift against the recorded definition and is refused by the structure check before any plan is made.
async fn classify_compensation_change(
    db: &impl GenericClient,
    schema: &str,
    new_facts: &Value,
    changes: &mut Vec<Value>,
    blocked: &mut bool,
    steps: &mut Vec<Step>,
) -> Result<(), Value> {
    let table = aip_execution::workflow_compensate::TABLE;
    let live: bool = db
        .query_one("SELECT to_regclass($1) IS NOT NULL", &[&format!("{schema}.{table}")])
        .await
        .and_then(|row| row.try_get(0))
        .map_err(|_| err("DB_PLAN", "보상 테이블 확인 실패"))?;
    if !live {
        return Ok(());
    }
    let open = db
        .query(
            &format!(
                "SELECT decl->>'operation',count(*) FROM {schema}.{table} WHERE state NOT IN ('SKIPPED','SUCCEEDED','WAIVED') GROUP BY 1 ORDER BY 1"
            ),
            &[],
        )
        .await
        .map_err(|_| err("DB_PLAN", "열린 보상 행 조회 실패"))?;
    let finished: i64 = db
        .query_one(&format!("SELECT count(*) FROM {schema}.{table} WHERE state IN ('SKIPPED','SUCCEEDED','WAIVED')"), &[])
        .await
        .and_then(|row| row.try_get(0))
        .map_err(|_| err("DB_PLAN", "보상 행 수 조회 실패"))?;
    let mut open_total = 0_i64;
    for row in &open {
        let (operation, count): (Option<String>, i64) = (row.get(0), row.get(1));
        open_total += count;
        let usable = |name: &str| {
            let op = &new_facts["operations"][name];
            op["kind"] == "job" && !op.get("workflow").is_some_and(|workflow| !workflow.is_null())
        };
        if let Some(operation) = operation.filter(|operation| !usable(operation)) {
            *blocked = true;
            changes.push(json!({"class":"Unsupported","reason":format!(
                "열린 보상 행 {count}개가 쓰는 보상 operation `{operation}`을 새 정의에서 제거하거나 job이 아니게 바꿀 수 없음; 보상이 끝나거나 waive될 때까지 유지해야 함")}));
        }
    }
    if !spike_v1_fixture::jobs::declares_compensation_storage(new_facts) {
        if open_total > 0 {
            *blocked = true;
            changes.push(json!({"class":"Unsupported","reason":format!(
                "열린 보상 행 {open_total}개가 있는 동안 마지막 `compensate` 선언을 제거할 수 없음; `aip service jobs compensation list`로 확인하고 끝내거나 waive한 뒤 다시 시도")}));
        } else {
            changes.push(json!({"class":"Destructive","reason":format!("마지막 `compensate` 선언 제거: 보상 테이블 {table}을 삭제하며 끝난 보상 기록 {finished}개가 사라짐")}));
            steps.push(Step {
                sql: format!("DROP TABLE {schema}.{table}"),
                class: "Destructive",
                value: None,
                reason: format!("마지막 `compensate` 선언 제거로 보상 테이블 {table} 삭제(끝난 기록 {finished}개)"),
            });
        }
    }
    Ok(())
}

async fn derive(db: &impl GenericClient, schema: &str, new_facts: &Value, migration: &Option<Value>) -> Result<(Value, Vec<Step>), Value> {
    let mut directives = parse_directives(migration)?;
    let (old, historical) = verified_marker_for_migration(db, schema).await?;
    if !old.facts["externalStorage"].is_null() {
        return Err(err("EXTERNAL_DDL_FORBIDDEN", "외부 배포에는 일반 DDL migration을 실행하지 않음"));
    }
    let (old_ddl, _) = creation(schema, &old.facts)?;
    let (new_ddl, new_ddl_digest) = creation(schema, new_facts)?;
    let old_tables = table_defs(&old_ddl, schema);
    let new_tables = table_defs(&new_ddl, schema);
    let mut steps = Vec::new();
    let mut changes = Vec::new();
    let mut blocked = false;
    if historical.missing_trace {
        changes.push(json!({"class":"SecurityReview","reason":"기존 durable job 행을 유지하며 trace_id 컬럼을 nullable로 추가"}));
        steps.push(Step {
            sql: format!("ALTER TABLE {schema}.aip_jobs ADD COLUMN IF NOT EXISTS trace_id text"),
            class: "SecurityReview",
            value: None,
            reason: "검증된 이전 durable job schema에 trace_id 컬럼 추가".into(),
        });
    }
    if historical.missing_reject {
        changes.push(json!({"class":"SecurityReview","reason":"기존 durable job 행을 유지하며 업무 거절 사유 컬럼(reject_code, reject_message)을 nullable로 추가"}));
        steps.push(Step {
            sql: format!("ALTER TABLE {schema}.aip_jobs ADD COLUMN IF NOT EXISTS reject_code text, ADD COLUMN IF NOT EXISTS reject_message text"),
            class: "SecurityReview",
            value: None,
            reason: "검증된 이전 durable job schema에 reject_code, reject_message 컬럼 추가".into(),
        });
    }
    let old_resources = old.facts["resources"].as_object().ok_or_else(|| err("BAD_FACTS", "기존 resources 오류"))?;
    let new_resources = new_facts["resources"].as_object().ok_or_else(|| err("BAD_FACTS", "새 resources 오류"))?;
    let mut identity_upgrades = Vec::new();
    for (res, old_res) in old_resources {
        let Some(new_res) = new_resources.get(res) else { continue };
        let old_id = &old_res["fields"]["id"]["ty"];
        let new_id = &new_res["fields"]["id"]["ty"];
        let shared = |ty: &Value| ty.as_str().is_some_and(|s| s.starts_with("Ref<"));
        if (shared(old_id) || shared(new_id)) && old_id != new_id {
            blocked = true;
            changes.push(json!({"class":"Unsupported","reason":format!("{res} 공유 기본키 변경은 별도 identity/FK 이관 필요")}));
        }
        if !historical.missing_shared_pk || !shared(old_id) || old_id != new_id {
            continue;
        }
        let table = sqlgen::snake(res);
        let duplicate: bool = db
            .query_one(&format!("SELECT EXISTS (SELECT 1 FROM {schema}.{table} GROUP BY id HAVING count(*) > 1)"), &[])
            .await
            .map_err(|_| err("DB_CHECK", "공유 기본키 중복 검사 실패"))?
            .get(0);
        if duplicate {
            blocked = true;
            changes.push(json!({"class":"Blocked","reason":format!("{res} 공유 기본키 중복; 데이터를 직접 정리해야 함")}));
        } else {
            changes.push(json!({"class":"SecurityReview","reason":format!("{res} 공유 기본키 제약 추가; 기존 행 유지")}));
            identity_upgrades.push(Step {
                sql: format!("ALTER TABLE {schema}.{table} ADD PRIMARY KEY (id)"),
                class: "SecurityReview",
                value: None,
                reason: format!("{res} 공유 기본키 제약 복구"),
            });
        }
    }
    let old_uuid = old_resources.values().any(|r| r["idKind"] == "uuid");
    let new_uuid = new_resources.values().any(|r| r["idKind"] == "uuid");
    if !old_uuid && new_uuid {
        for col in ["recipient_id", "source_id"] {
            steps.push(Step {
                sql: format!("ALTER TABLE {schema}.aip_outbox ALTER COLUMN {col} TYPE text USING {col}::text"),
                class: "Breaking",
                value: None,
                reason: "UUID outbox identity는 손실 없는 text로 보존; 기존 worker 재시작 필요".into(),
            });
        }
        changes.push(json!({"class":"Breaking","reason":"UUID outbox storage 추가; owned migration 후 provision과 worker 재시작 필요"}));
    } else if old_uuid && !new_uuid {
        blocked = true;
        changes.push(json!({"class":"Unsupported","reason":"마지막 UUID resource 제거는 UUID outbox 이력 보존/정리 계획이 필요함"}));
    }
    let had_jobs = spike_v1_fixture::jobs::declares_jobs(&old.facts);
    let has_jobs = spike_v1_fixture::jobs::declares_jobs(new_facts);
    if spike_v1_fixture::jobs::declares_message_storage(&old.facts) && !spike_v1_fixture::jobs::declares_message_storage(new_facts) {
        blocked = true;
        changes.push(
            json!({"class":"Unsupported","reason":"마지막 messages capability 제거는 큐 데이터 보존을 위해 차단됨; 명시적 보존/정리 계획이 필요함"}),
        );
    }
    if had_jobs && !has_jobs {
        blocked = true;
        changes
            .push(json!({"class":"Unsupported","reason":"마지막 durable job 제거는 저장소를 보존하기 위해 차단됨; 명시적 보존/정리 계획이 필요함"}));
    }
    classify_compensation_change(db, schema, new_facts, &mut changes, &mut blocked, &mut steps).await?;
    if old.facts["actor"] != new_facts["actor"] || old.facts["actorMode"] != new_facts["actorMode"] {
        blocked = true;
        changes.push(json!({"class":"Unsupported","reason":"actor 변경은 principal FK 재매핑 계획이 필요함"}));
    }
    for (res, old_resource) in old.facts["resources"].as_object().unwrap() {
        if let Some(new_resource) = new_facts["resources"].get(res)
            && old_resource["idKind"] != new_resource["idKind"]
        {
            blocked = true;
            changes.push(json!({"class":"Unsupported","reason":"Id 종류 변경에는 별도 identity/FK 재매핑 계획이 필요함","resource":res}));
        }
    }
    let mut understood = old.facts.clone();
    understood["resources"] = new_facts["resources"].clone();
    if understood != *new_facts {
        changes.push(json!({"class":"SecurityReview","reason":"정책 또는 실행 facts 변경"}));
    }
    classify_capacity_changes(db, schema, &old.facts, new_facts, &directives, &mut changes, &mut blocked).await?;
    for (res, old_res) in old_resources {
        let name = sqlgen::snake(res);
        let Some(new_res) = new_resources.get(res) else {
            changes.push(json!({"class":"Destructive","reason":format!("resource {res} 제거")}));
            steps.push(Step {
                sql: format!("DROP TABLE {schema}.{name}"),
                class: "Destructive",
                value: None,
                reason: format!("resource {res} 제거"),
            });
            continue;
        };
        classify_exposure(res, &old_res["exposeRead"], &new_res["exposeRead"], &mut changes);
        let mut same_except_fields = old_res.clone();
        if let Some(m) = same_except_fields.as_object_mut() {
            m.remove("fields");
            m.remove("exposeRead");
        }
        let mut new_except_fields = new_res.clone();
        if let Some(m) = new_except_fields.as_object_mut() {
            m.remove("fields");
            m.remove("exposeRead");
        }
        if same_except_fields != new_except_fields {
            changes.push(json!({"class":"SecurityReview","reason":format!("{res} 정책/제약/쓰기 노출 변경")}));
        }
        let old_fields = old_res["fields"].as_object().ok_or_else(|| err("BAD_FACTS", "기존 fields 오류"))?;
        let new_fields = new_res["fields"].as_object().ok_or_else(|| err("BAD_FACTS", "새 fields 오류"))?;
        let old_cols = old_tables.get(&name).ok_or_else(|| err("BAD_FACTS", "기존 CREATE TABLE 누락"))?;
        let new_cols = new_tables.get(&name).ok_or_else(|| err("BAD_FACTS", "새 CREATE TABLE 누락"))?;
        for (field, fd) in old_fields {
            let col = sqlgen::column(&old.facts, res, field).ok_or_else(|| err("BAD_FACTS", "기존 열 이름 오류"))?;
            let col_sql = pg_ident(&col);
            if !new_fields.contains_key(field) {
                changes.push(json!({"class":"Destructive","reason":format!("{res}.{field} 제거")}));
                steps.push(Step {
                    sql: format!("ALTER TABLE {schema}.{name} DROP COLUMN {col_sql}"),
                    class: "Destructive",
                    value: None,
                    reason: format!("{res}.{field} 제거"),
                });
            } else {
                let new_fd = &new_fields[field];
                let new_col = sqlgen::column(new_facts, res, field).ok_or_else(|| err("BAD_FACTS", "새 열 이름 오류"))?;
                let new_col_sql = pg_ident(&new_col);
                let old_def = old_cols.get(&col);
                let new_def = new_cols.get(&new_col);
                if fd != new_fd || old_def != new_def {
                    let old_enc = fd.get("encrypted");
                    let new_enc = new_fd.get("encrypted");
                    if old_enc != new_enc {
                        blocked = true;
                        changes.push(json!({"class":"Blocked","reason":format!("{res}.{field} 암호화 상태·범위 변경은 차단됨: plaintext와 encrypted 간 전환 또는 scope 변경 불가")}));
                    }
                    if old_def == new_def {
                        changes.push(json!({"class":"SecurityReview","reason":format!("{res}.{field} 의미 타입 변경")}));
                    } else if let (Some(a), Some(b)) = (old_def, new_def) {
                        if a.replace(" NOT NULL", "") == b.replace(" NOT NULL", "") {
                            let adding = !a.contains(" NOT NULL") && b.contains(" NOT NULL");
                            if adding {
                                let n: i64 = db
                                    .query_one(&format!("SELECT count(*) FROM {schema}.{name} WHERE {col_sql} IS NULL"), &[])
                                    .await
                                    .map_err(|_| err("DB_CHECK", "NULL 검사 실패"))?
                                    .get(0);
                                if n > 0 {
                                    blocked = true;
                                    changes.push(json!({"class":"Blocked","reason":format!("{res}.{field} NULL {n}행")}));
                                } else {
                                    changes.push(json!({"class":"Safe","reason":format!("{res}.{field} 필수화")}));
                                    steps.push(Step {
                                        sql: format!("ALTER TABLE {schema}.{name} ALTER COLUMN {col_sql} SET NOT NULL"),
                                        class: "Safe",
                                        value: None,
                                        reason: format!("{res}.{field} 필수화"),
                                    });
                                }
                            } else {
                                changes.push(json!({"class":"Safe","reason":format!("{res}.{field} nullable 완화")}));
                                steps.push(Step {
                                    sql: format!("ALTER TABLE {schema}.{name} ALTER COLUMN {col_sql} DROP NOT NULL"),
                                    class: "Safe",
                                    value: None,
                                    reason: format!("{res}.{field} nullable 완화"),
                                });
                            }
                        } else {
                            let old_ty = physical_type(&old.facts, fd["ty"].as_str().unwrap_or(""));
                            let new_ty = physical_type(new_facts, new_fd["ty"].as_str().unwrap_or(""));
                            if let (Some(old_ty), Some(new_ty)) = (old_ty, new_ty) {
                                let reason = format!("{res}.{field} 타입/범위/enum 변경");
                                changes.push(json!({"class":"Destructive","reason":reason}));
                                if check_clause(a).is_some() {
                                    for constraint in old_column_constraint_names(db, schema, &name, &col, 'c').await? {
                                        steps.push(Step {
                                            sql: format!("ALTER TABLE {schema}.{name} DROP CONSTRAINT {}", quote_ident(&constraint)),
                                            class: "Destructive",
                                            value: None,
                                            reason: reason.clone(),
                                        });
                                    }
                                }
                                if reference_clause(a).is_some() {
                                    for constraint in old_column_constraint_names(db, schema, &name, &col, 'f').await? {
                                        steps.push(Step {
                                            sql: format!("ALTER TABLE {schema}.{name} DROP CONSTRAINT {}", quote_ident(&constraint)),
                                            class: "Destructive",
                                            value: None,
                                            reason: reason.clone(),
                                        });
                                    }
                                }
                                if col != new_col {
                                    steps.push(Step {
                                        sql: format!("ALTER TABLE {schema}.{name} RENAME COLUMN {col_sql} TO {new_col_sql}"),
                                        class: "Destructive",
                                        value: None,
                                        reason: reason.clone(),
                                    });
                                }
                                if old_ty != new_ty {
                                    match directives.convert.remove(&(res.clone(), field.clone())) {
                                        Some(to) if to == new_fd["ty"].as_str().unwrap_or("") => {
                                            let target_ty = new_fd["ty"].as_str().unwrap_or("");
                                            let decimal_values_fit = if decimal_type(target_ty.trim_end_matches('?')).is_some() {
                                                let rows = db
                                                    .query(
                                                        &format!("SELECT {new_col_sql}::text FROM {schema}.{name} WHERE {new_col_sql} IS NOT NULL"),
                                                        &[],
                                                    )
                                                    .await
                                                    .map_err(|_| err("DB_CHECK", "Decimal 기존 값 검사 실패"))?;
                                                let invalid = rows.iter().any(|row| {
                                                    let value: String = row.get(0);
                                                    spike_v2_read::scalar::parse(new_facts, target_ty, &Value::String(value)).is_err()
                                                });
                                                if invalid {
                                                    blocked = true;
                                                    changes.push(json!({"class":"Blocked","reason":format!("{res}.{field} 기존 값이 {target_ty} precision/scale을 벗어남")}));
                                                }
                                                !invalid
                                            } else {
                                                true
                                            };
                                            if decimal_values_fit {
                                                steps.push(Step {
                                                    sql: format!(
                                                        "ALTER TABLE {schema}.{name} ALTER COLUMN {new_col_sql} TYPE {new_ty} USING ({new_col_sql}::text::{new_ty})"
                                                    ),
                                                    class: "Destructive",
                                                    value: None,
                                                    reason: reason.clone(),
                                                });
                                            }
                                        }
                                        _ => {
                                            blocked = true;
                                            changes.push(json!({"class":"Blocked","reason":format!("{res}.{field} 명시 convert 필요")}));
                                        }
                                    }
                                }
                                if let Some(reference) = reference_clause(b) {
                                    steps.push(Step {
                                        sql: format!("ALTER TABLE {schema}.{name} ADD FOREIGN KEY ({new_col_sql}) {reference}"),
                                        class: "SecurityReview",
                                        value: None,
                                        reason: reason.clone(),
                                    });
                                }
                                if let Some(check) = check_clause(b) {
                                    steps.push(Step {
                                        sql: format!("ALTER TABLE {schema}.{name} ADD {check}"),
                                        class: "SecurityReview",
                                        value: None,
                                        reason: reason.clone(),
                                    });
                                }
                                if a.contains(" NOT NULL") != b.contains(" NOT NULL") {
                                    if b.contains(" NOT NULL") {
                                        let n: i64 = db
                                            .query_one(&format!("SELECT count(*) FROM {schema}.{name} WHERE {col_sql} IS NULL"), &[])
                                            .await
                                            .map_err(|_| err("DB_CHECK", "NULL 검사 실패"))?
                                            .get(0);
                                        if n > 0 {
                                            blocked = true;
                                            changes.push(json!({"class":"Blocked","reason":format!("{res}.{field} NULL {n}행")}));
                                        } else {
                                            steps.push(Step {
                                                sql: format!("ALTER TABLE {schema}.{name} ALTER COLUMN {new_col_sql} SET NOT NULL"),
                                                class: "Safe",
                                                value: None,
                                                reason: reason.clone(),
                                            });
                                        }
                                    } else {
                                        steps.push(Step {
                                            sql: format!("ALTER TABLE {schema}.{name} ALTER COLUMN {new_col_sql} DROP NOT NULL"),
                                            class: "Safe",
                                            value: None,
                                            reason: reason.clone(),
                                        });
                                    }
                                }
                            } else {
                                blocked = true;
                                changes.push(json!({"class":"Unsupported","reason":format!("{res}.{field} 생성 타입 미지원")}));
                            }
                        }
                    } else {
                        blocked = true;
                        changes.push(json!({"class":"Unsupported","reason":format!("{res}.{field} 생성 SQL 불일치")}));
                    }
                    // Email is a semantic text domain, not a physical PostgreSQL
                    // format constraint. A simultaneous range or nullability
                    // change must not bypass the existing data check. Preserve
                    // the old same-DDL path, and extend only to supported plain
                    // text-backed columns; no new conversion or DDL allowance.
                    let same_ddl = old_def == new_def;
                    let existing_plain_text = old_def.is_some()
                        && new_def.is_some()
                        && old_enc.is_none()
                        && new_enc.is_none()
                        && physical_type(&old.facts, fd["ty"].as_str().unwrap_or("")).as_deref() == Some("text");
                    if (same_ddl || existing_plain_text)
                        && new_fd["ty"].as_str().is_some_and(|ty| ty.trim_end_matches('?') == "Email")
                        && fd["ty"].as_str().is_some_and(|ty| ty.trim_end_matches('?') != "Email")
                    {
                        let rows = db
                            .query(&format!("SELECT {col_sql} FROM {schema}.{name} WHERE {col_sql} IS NOT NULL"), &[])
                            .await
                            .map_err(|_| err("DB_CHECK", "Email 기존 값 검사 실패"))?;
                        let invalid = rows.iter().any(|row| {
                            let value: String = row.get(0);
                            spike_v2_read::scalar::parse(new_facts, "Email", &Value::String(value)).is_err()
                        });
                        if invalid {
                            blocked = true;
                            changes.push(json!({"class":"Blocked","reason":format!("{res}.{field} 기존 값이 Email 형식에 맞지 않음")}));
                        }
                    }
                }
            }
        }
        let has_rows: bool = if new_fields.keys().any(|f| !old_fields.contains_key(f)) {
            db.query_one(&format!("SELECT EXISTS(SELECT 1 FROM {schema}.{name} LIMIT 1)"), &[])
                .await
                .map_err(|_| err("DB_CHECK", "기존 행 검사 실패"))?
                .get(0)
        } else {
            false
        };
        for (field, fd) in new_fields {
            if old_fields.contains_key(field) {
                continue;
            }
            let col = sqlgen::column(new_facts, res, field).ok_or_else(|| err("BAD_FACTS", "새 열 이름 오류"))?;
            let col_sql = pg_ident(&col);
            let def = new_cols.get(&col).ok_or_else(|| err("BAD_FACTS", "새 열 생성 SQL 누락"))?;
            let required = def.contains(" NOT NULL");
            let backfill = directives.backfill.remove(&(res.clone(), field.clone()));
            if required && has_rows && backfill.is_none() {
                blocked = true;
                changes.push(json!({"class":"Blocked","reason":format!("{res}.{field}: 기존 행에 backfill 필요")}));
                continue;
            }
            let class = if backfill.is_some() { "SecurityReview" } else { "Safe" };
            changes.push(json!({"class":class,"reason":format!("{res}.{field} 추가")}));
            if let Some(value) = backfill {
                // A constant backfill is a catalog-only change: ADD COLUMN ... DEFAULT <constant> stores the value
                // once (PostgreSQL 11+) and does not rewrite or update the rows, so the exclusive lock lasts
                // milliseconds on a table of any size. The old ADD / UPDATE / SET NOT NULL sequence rewrote every
                // row inside one transaction and could not finish within the 20s statement limit on large tables.
                let cast = backfill_cast(new_facts, fd["ty"].as_str().unwrap_or("")).ok_or_else(|| err("BAD_MIGRATION", "backfill 타입 미지원"))?;
                let value = typed_literal(new_facts, value, field, fd)?;
                steps.push(Step {
                    sql: format!("ALTER TABLE {schema}.{name} ADD COLUMN {def} DEFAULT $1::text::{cast}"),
                    class,
                    value: Some(value),
                    reason: format!("{res}.{field} 추가와 backfill"),
                });
                steps.push(Step {
                    sql: format!("ALTER TABLE {schema}.{name} ALTER COLUMN {col_sql} DROP DEFAULT"),
                    class,
                    value: None,
                    reason: format!("{res}.{field} backfill 기본값 제거"),
                });
                continue;
            }
            let nullable_def = if required { def.replace(" NOT NULL", "") } else { def.clone() };
            steps.push(Step {
                sql: format!("ALTER TABLE {schema}.{name} ADD COLUMN {nullable_def}"),
                class,
                value: None,
                reason: format!("{res}.{field} 추가"),
            });
            if required {
                steps.push(Step {
                    sql: format!("ALTER TABLE {schema}.{name} ALTER COLUMN {col_sql} SET NOT NULL"),
                    class,
                    value: None,
                    reason: format!("{res}.{field} 필수화"),
                });
            }
        }
    }
    let mut new_table_steps = Vec::new();
    for ddl in &new_ddl {
        let Some(rest) = ddl.strip_prefix(&format!("CREATE TABLE {schema}.")) else { continue };
        let Some((name, _)) = rest.split_once(" (") else { continue };
        if let Some((res, _)) = new_resources.iter().find(|(r, _)| sqlgen::snake(r) == name) {
            if old_resources.contains_key(res) {
                continue;
            }
            changes.push(json!({"class":"SecurityReview","reason":format!("resource {res} 추가 및 새 노출 검토")}));
            new_table_steps.push(Step { sql: ddl.clone(), class: "SecurityReview", value: None, reason: format!("resource {res} 추가") });
        } else if has_jobs && aip_execution::application_schema::is_managed_table(name) && !old_tables.contains_key(name) {
            changes.push(json!({"class":"SecurityReview","reason":format!("durable execution table {name} 추가")}));
            new_table_steps.push(Step {
                sql: ddl.clone(),
                class: "SecurityReview",
                value: None,
                reason: format!("durable execution table {name} 추가"),
            });
        }
    }
    let old_extra: BTreeMap<_, _> = old_ddl
        .iter()
        .filter(|s| !s.starts_with("CREATE SCHEMA ") && !s.starts_with("CREATE TABLE "))
        .filter_map(|s| extra_object(s, schema).map(|(k, d)| (k, (s.clone(), d))))
        .collect();
    let new_extra: BTreeMap<_, _> = new_ddl
        .iter()
        .filter(|s| !s.starts_with("CREATE SCHEMA ") && !s.starts_with("CREATE TABLE "))
        .filter_map(|s| extra_object(s, schema).map(|(k, d)| (k, (s.clone(), d))))
        .collect();
    let old_extra_count = old_ddl.iter().filter(|s| !s.starts_with("CREATE SCHEMA ") && !s.starts_with("CREATE TABLE ")).count();
    let new_extra_count = new_ddl.iter().filter(|s| !s.starts_with("CREATE SCHEMA ") && !s.starts_with("CREATE TABLE ")).count();
    if old_extra.len() != old_extra_count || new_extra.len() != new_extra_count {
        blocked = true;
        changes.push(json!({"class":"Unsupported","reason":"알 수 없는 생성 DDL"}));
    }
    let mut early = Vec::new();
    for (key, (old_sql, drop_sql)) in &old_extra {
        if new_extra.get(key).is_none_or(|(new_sql, _)| new_sql != old_sql) {
            changes.push(json!({"class":"SecurityReview","reason":format!("{key} 제거 또는 변경")}));
            early.push(Step { sql: drop_sql.clone(), class: "SecurityReview", value: None, reason: format!("{key} 제거 또는 변경") });
        }
    }
    // A new table may reference an existing shared id, so repair that key before creating the new table.
    early.extend(identity_upgrades);
    early.extend(new_table_steps);
    early.extend(steps.iter().filter(|s| !s.sql.starts_with("DROP TABLE ")).cloned());
    let mut table_drops: Vec<_> = steps.iter().filter(|s| s.sql.starts_with("DROP TABLE ")).cloned().collect();
    table_drops.sort_by_key(|s| old_ddl.iter().position(|ddl| ddl.starts_with(&s.sql.replace("DROP TABLE ", "CREATE TABLE "))).unwrap_or(0));
    table_drops.reverse();
    early.extend(table_drops);
    steps = early;
    for (key, (new_sql, _)) in &new_extra {
        if old_extra.get(key).is_none_or(|(old_sql, _)| old_sql != new_sql) {
            changes.push(json!({"class":"SecurityReview","reason":format!("{key} 생성 또는 변경")}));
            steps.push(Step { sql: new_sql.clone(), class: "SecurityReview", value: None, reason: format!("{key} 생성 또는 변경") });
        }
    }
    if !directives.backfill.is_empty() || !directives.convert.is_empty() {
        return Err(err("BAD_MIGRATION", "사용되지 않은 backfill/convert 지시"));
    }
    let need_review = changes.iter().any(|c| matches!(c["class"].as_str(), Some("Breaking" | "SecurityReview" | "Destructive")));
    let payload = json!({"version":VERSION,"schema":schema,"oldDigest":old.facts_digest,"oldStructureDigest":old.structure_digest,"newDigest":digest(new_facts),"newDdlDigest":new_ddl_digest,"migration":migration,"steps":steps.iter().map(Step::json).collect::<Vec<_>>(),"changes":changes});
    let plan_digest = digest(&payload);
    let report = json!({"ok":true,"digest":plan_digest,"blocked":blocked,"requiresReview":need_review,"steps":payload["steps"],"changes":payload["changes"],"oldDigest":payload["oldDigest"],"newDigest":payload["newDigest"]});
    Ok((report, steps))
}

pub async fn plan(db_url: &str, schema: &str, new_facts: &Value, migration: &Option<Value>) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(12), plan_inner(db_url, schema, new_facts, migration))
        .await
        .map_err(|_| err("DB_PLAN_TIMEOUT", "계획 조회 기한 초과"))?
}

async fn plan_inner(db_url: &str, schema: &str, new_facts: &Value, migration: &Option<Value>) -> Result<Value, Value> {
    configure_schema(schema)?;
    validate_facts(new_facts)?;
    let mut db = connect(db_url).await?;
    let tx = db.transaction().await.map_err(|_| err("DB_PLAN", "계획 snapshot 시작 실패"))?;
    tx.batch_execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY; SET LOCAL statement_timeout='10s'; SET LOCAL TimeZone TO 'UTC'")
        .await
        .map_err(|_| err("DB_PLAN", "계획 snapshot 설정 실패"))?;
    let (report, _) = derive(&tx, schema, new_facts, migration).await?;
    tx.commit().await.map_err(|_| err("DB_PLAN", "계획 snapshot 종료 실패"))?;
    Ok(report)
}

pub async fn apply(db_url: &str, schema: &str, new_facts: &Value, migration: &Option<Value>, acknowledgement: &str) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(25), apply_inner(db_url, schema, new_facts, migration, acknowledgement))
        .await
        .map_err(|_| err("MIGRATION_UNSETTLED", "적용 기한 초과; journal과 catalog로 커밋 여부 확인 필요"))?
}

async fn apply_inner(db_url: &str, schema: &str, new_facts: &Value, migration: &Option<Value>, acknowledgement: &str) -> Result<Value, Value> {
    configure_schema(schema)?;
    validate_facts(new_facts)?;
    parse_directives(migration)?;
    let mut db = connect(db_url).await?;
    let tx = db.transaction().await.map_err(|_| err("DB_APPLY", "적용 트랜잭션 시작 실패"))?;
    // The advisory lock precedes all state decisions. A session's REPEATABLE READ default
    // would retain the snapshot taken while waiting for the previous operator.
    // UTC makes Time <-> Date conversions (they go through text) mean the same thing in every session that runs a migration.
    tx.batch_execute(
        "SET TRANSACTION ISOLATION LEVEL READ COMMITTED; SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='20s'; SET LOCAL TimeZone TO 'UTC'",
    )
    .await
    .map_err(|_| err("DB_APPLY", "적용 기한 설정 실패"))?;
    tx.execute("SELECT pg_advisory_xact_lock(1095323725, hashtext($1))", &[&schema]).await.map_err(|_| err("DB_LOCK", "migration 잠금 실패"))?;
    if !marker(&tx, schema).await?.facts["externalStorage"].is_null() {
        return Err(err("EXTERNAL_DDL_FORBIDDEN", "외부 배포에는 DDL을 실행하지 않음"));
    }
    lock_managed_tables(&tx, schema).await?;
    let latest = tx
        .query_opt(&format!("SELECT plan_digest,new_digest FROM {schema}.{JOURNAL} ORDER BY id DESC LIMIT 1"), &[])
        .await
        .map_err(|_| err("SCHEMA_NOT_READY", "migration journal 조회 실패"))?;
    if let Some(row) = latest {
        let prior_plan: String = row.get(0);
        let prior_facts: String = row.get(1);
        if prior_plan == acknowledgement {
            let m = verified_marker(&tx, schema).await?;
            if prior_facts == digest(new_facts) && m.facts_digest == prior_facts {
                tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "재조회 종료 결과 불명"))?;
                return Ok(json!({"ok":true,"schema":schema,"alreadyApplied":true,"digest":acknowledgement,"factsDigest":prior_facts}));
            }
            return Err(err("PLAN_CHANGED", "같은 계획 식별자가 다른 정의를 가리킴"));
        }
    }
    let (report, steps) = derive(&tx, schema, new_facts, migration).await?;
    if report["blocked"] == true {
        return Err(err("MIGRATION_BLOCKED", "지원하지 않거나 기존 데이터와 충돌하는 변경"));
    }
    if report["digest"].as_str() != Some(acknowledgement) {
        return Err(err("PLAN_CHANGED", "검토한 계획과 현재 DB/정의가 다름"));
    }
    if steps.is_empty() && report["oldDigest"] == report["newDigest"] {
        tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "무변경 확인 종료 결과 불명"))?;
        return Ok(json!({"ok":true,"schema":schema,"unchanged":true,"digest":acknowledgement,"steps":[]}));
    }
    // After the drift check above, which compares the catalog with the recorded structure, and before the new structure is recorded.
    // Deployments created before this change declared plan_digest UNIQUE, which made A -> B -> A -> B fail on the second
    // A -> B (same plan, same digest). The journal is ordered by id; the digest only has to identify the plan that ran.
    tx.batch_execute(&format!("ALTER TABLE {schema}.{JOURNAL} DROP CONSTRAINT IF EXISTS {JOURNAL}_plan_digest_key"))
        .await
        .map_err(|_| err("DB_APPLY", "journal 제약 정리 실패"))?;
    for step in &steps {
        if let Some(value) = &step.value {
            if step.sql.contains(" DEFAULT $1::text::") {
                // DDL cannot take bind parameters, so the server quotes the value as a literal.
                let literal: String = tx
                    .query_one("SELECT quote_literal($1::text)", &[value])
                    .await
                    .map_err(|_| err("MIGRATION_FAILED", "backfill 값 인용 실패; 트랜잭션 취소"))?
                    .get(0);
                tx.batch_execute(&step.sql.replace("$1::text::", &format!("{literal}::text::")))
                    .await
                    .map_err(|_| err("MIGRATION_FAILED", "backfill 실패; 트랜잭션 취소"))?;
            } else {
                tx.execute(&step.sql, &[value]).await.map_err(|_| err("MIGRATION_FAILED", "backfill 실패; 트랜잭션 취소"))?;
            }
        } else {
            tx.batch_execute(&step.sql).await.map_err(|_| err("MIGRATION_FAILED", "DDL 실패; 트랜잭션 취소"))?;
        }
    }
    verify_target(&tx, schema, new_facts).await?;
    let structure_digest = structure(&tx, schema).await?;
    let (_, ddl_digest) = creation(schema, new_facts)?;
    let new_digest = digest(new_facts);
    tx.execute(
        &format!("UPDATE {schema}.{META} SET facts=$1,facts_digest=$2,ddl_digest=$3,structure_digest=$4,generator_version=$5 WHERE singleton=true"),
        &[new_facts, &new_digest, &ddl_digest, &structure_digest, &VERSION],
    )
    .await
    .map_err(|_| err("MIGRATION_FAILED", "metadata 갱신 실패"))?;
    let old_digest = report["oldDigest"].as_str().ok_or_else(|| err("MIGRATION_FAILED", "기존 digest 누락"))?;
    let step_json = report["steps"].clone();
    tx.execute(
        &format!("INSERT INTO {schema}.{JOURNAL} (plan_digest,old_digest,new_digest,steps,approval) VALUES ($1,$2,$3,$4,$5)"),
        &[&acknowledgement, &old_digest, &new_digest, &step_json, &acknowledgement],
    )
    .await
    .map_err(|_| err("MIGRATION_FAILED", "journal 기록 실패"))?;
    tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "커밋 결과 불명; journal과 catalog 조회 필요"))?;
    Ok(
        json!({"ok":true,"schema":schema,"digest":acknowledgement,"factsDigest":new_digest,"structureDigest":structure_digest,"steps":report["steps"]}),
    )
}

#[cfg(test)]
mod generated_column_lookup_tests {
    use super::*;

    #[test]
    fn generated_quoted_nullable_column_matches_migration_lookup() {
        let facts = json!({
            "resources": {
                "Member": {
                    "fields": {
                        "id": {"ty": "Id<Member>"},
                        "nickname": {"ty": "Text?"},
                        "grant": {"ty": "Text?"},
                        "order": {"ty": "Text?"}
                    },
                    "invariants": {}
                }
            }
        });
        let ddl = sqlgen::create_ddl_in("aip_test", &facts).unwrap();
        let tables = table_defs(&ddl, "aip_test");
        for field in ["nickname", "grant", "order"] {
            let col = sqlgen::column(&facts, "Member", field).unwrap();
            assert!(tables["member"].contains_key(&col), "migration lookup for {col:?} must find its generated CREATE TABLE column");
            let sql = &tables["member"][&col];
            assert!(sql.starts_with(&format!("{} ", pg_ident(&col))), "{sql}");
        }
        assert!(tables["member"]["grant"].starts_with("\"grant\" "));
        assert!(tables["member"]["order"].starts_with("\"order\" "));
    }

    #[test]
    fn imported_unique_keys_follow_compiler_member_and_declaration_rules() {
        let mut facts = json!({"enums":{},"resources":{"Item":{
            "fields":{"id":{"ty":"Id<Item>"},"code":{"ty":"Text"},"owner":{"ty":"Int"}},
            "unique":[["owner","code"]],"invariants":{}
        }}});
        assert!(validate_structure(&facts).is_ok());
        for keys in [json!([[]]), json!([["owner", "owner"]]), json!([["owner"], ["owner"]]), json!([["missing"]]), json!([[1]])] {
            facts["resources"]["Item"]["unique"] = keys;
            assert_eq!(validate_structure(&facts).unwrap_err()["code"], "BAD_FACTS");
        }
        // Preserve ordered index declarations; reversing columns changes the access path.
        facts["resources"]["Item"]["unique"] = json!([["owner", "code"], ["code", "owner"]]);
        assert!(validate_structure(&facts).is_ok());
    }

    #[test]
    fn generated_relation_namespace_detects_conditional_tables_and_explicit_indexes() {
        let schema = "aip_test";
        let facts = json!({"actor":"principal","actorMode":"principal","resources":{}});
        for ddl in [
            vec!["CREATE TABLE aip_test.aip_actors (id bigint)".to_owned()],
            vec!["CREATE TABLE aip_test.aip_jobs (id bigint)".to_owned(), "CREATE TABLE aip_test.aip_jobs (id uuid)".to_owned()],
            vec![
                "CREATE TABLE aip_test.item_unique_0 (id bigint)".to_owned(),
                "CREATE UNIQUE INDEX item_unique_0 ON aip_test.item (name)".to_owned(),
            ],
            vec![
                format!("CREATE UNIQUE INDEX {}a ON aip_test.item (name)", "x".repeat(63)),
                format!("CREATE UNIQUE INDEX {}b ON aip_test.item (name)", "x".repeat(63)),
            ],
            vec![
                "CREATE UNIQUE INDEX item_one ON aip_test.item (name)".to_owned(),
                "ALTER TABLE aip_test.other ADD CONSTRAINT item_one EXCLUDE USING btree (name WITH =)".to_owned(),
            ],
        ] {
            assert_eq!(validate_generated_relation_names(schema, &facts, &ddl).unwrap_err()["code"], "BAD_FACTS", "{ddl:?}");
        }
        let valid = vec![
            "CREATE TABLE aip_test.item (id bigint)".to_owned(),
            "CREATE UNIQUE INDEX item_unique_0 ON aip_test.item (name)".to_owned(),
            "ALTER TABLE aip_test.item ADD CONSTRAINT item_unique_0 FOREIGN KEY (id) REFERENCES aip_test.member(id)".to_owned(),
        ];
        assert!(validate_generated_relation_names(schema, &facts, &valid).is_ok());
    }

    #[test]
    fn incoming_shared_identity_kind_matches_immediate_target_and_root() {
        let facts = json!({"resources":{
            "Root":{"idKind":"uuid","fields":{"id":{"ty":"Id<Root>"}}},
            "Middle":{"idKind":"uuid","fields":{"id":{"ty":"Ref<Root>"}}},
            "Leaf":{"idKind":"uuid","fields":{"id":{"ty":"Ref<Middle>"}}},
            "Numeric":{"fields":{"id":{"ty":"Id<Numeric>"}}},
            "NumericChild":{"fields":{"id":{"ty":"Ref<Numeric>"}}}
        }});
        assert!(validate_shared_identity_kinds(&facts).is_ok());
        for resource in ["Middle", "Leaf"] {
            let mut invalid = facts.clone();
            invalid["resources"][resource].as_object_mut().unwrap().remove("idKind");
            assert_eq!(validate_shared_identity_kinds(&invalid).unwrap_err()["code"], "BAD_FACTS");
        }
        let mut invalid = facts;
        invalid["resources"]["NumericChild"]["idKind"] = json!("uuid");
        assert_eq!(validate_shared_identity_kinds(&invalid).unwrap_err()["code"], "BAD_FACTS");
    }

    #[test]
    fn managed_facts_cannot_bypass_compiler_field_and_identity_rules() {
        let valid = json!({"enums":{},"resources":{
            "Root":{"fields":{"id":{"ty":"Id<Root>"}, "label":{"ty":"Text?","range":[0,20]}},"unique":[],"invariants":{}},
            "Child":{"fields":{"id":{"ty":"Ref<Root>"},"count":{"ty":"Int","range":[-5,5]}},"unique":[],"invariants":{}}
        }});
        assert!(validate_structure(&valid).is_ok());
        for (resource, field, descriptor) in [
            ("Root", "label", json!({"ty":"Text??"})),
            ("Root", "label", json!({"ty":"Text","range":[-1,5]})),
            ("Root", "label", json!({"ty":"Bool","range":[0,1]})),
            ("Root", "label", json!({"ty":"Decimal<5,2>","range":[0,1]})),
            ("Root", "id", json!({"ty":"Id<Root>?"})),
            ("Root", "id", json!({"ty":"Id<Child>"})),
            ("Root", "id", json!({"ty":"Text"})),
            ("Child", "id", json!({"ty":"Ref<Root>?"})),
            ("Child", "id", json!({"ty":"Ref<Child>"})),
        ] {
            let mut invalid = valid.clone();
            invalid["resources"][resource]["fields"][field] = descriptor;
            assert_eq!(validate_structure(&invalid).unwrap_err()["code"], "BAD_FACTS", "{resource}.{field}");
        }
    }

    #[test]
    fn managed_schema_rejects_reference_to_resource_without_id() {
        let facts = json!({
            "enums": {},
            "resources": {
                "Link": {"fields":{"id":{"ty":"Id<Link>"},"target":{"ty":"Ref<JoinRow>"}},"unique":[],"invariants":{}},
                "JoinRow": {"fields":{"label":{"ty":"Text"}},"unique":[],"invariants":{}}
            }
        });
        let result = creation("aip_test", &facts).unwrap_err();
        assert_eq!(result["code"], "BAD_FACTS");
        assert!(result["message"].as_str().unwrap().contains("명시적 id"));
    }

    #[test]
    fn managed_schema_rejects_resource_collision_with_outbox_before_ddl() {
        let facts = json!({
            "enums": {},
            "resources": {
                "AipOutbox": {
                    "fields": {"id": {"ty": "Id<AipOutbox>"}},
                    "unique": [],
                    "invariants": {}
                }
            }
        });
        let result = creation("aip_test", &facts).unwrap_err();
        assert_eq!(result["code"], "BAD_FACTS");
        assert!(result["message"].as_str().unwrap().contains("내부 테이블"));
    }
}

#[cfg(test)]
mod old_journal_tests {
    use super::*;

    /// A deployment created before the journal stopped requiring unique plan digests still has that constraint. It must be
    /// dropped by the next apply, together with a new structure digest, or A -> B -> A -> B keeps failing there.
    #[tokio::test]
    async fn a_deployment_with_the_old_unique_journal_digest_can_cycle() {
        let url = aip_test_support::test_database_url!();
        let schema = format!("aip_oldjournal_{}", std::process::id());
        let a = spike_v1_fixture::load_str(include_str!("../../../product/examples/default-starter/app.aip"), spike_v1_fixture::Form::A)
            .unwrap()
            .execution;
        let mut b = a.clone();
        b["resources"]["Member"]["fields"]["nickname"] = json!({"ty":"Text?"});
        init(url, &schema, &a).await.unwrap();
        let db = connect(url).await.unwrap();
        db.batch_execute(&format!("ALTER TABLE {schema}.{JOURNAL} ADD CONSTRAINT {JOURNAL}_plan_digest_key UNIQUE (plan_digest)")).await.unwrap();
        let old_structure = structure(&*db, &schema).await.unwrap();
        db.execute(&format!("UPDATE {schema}.{META} SET structure_digest=$1"), &[&old_structure]).await.unwrap();

        let mut outcome = Ok(());
        for target in [&b, &a, &b] {
            let step = async {
                let report = plan(url, &schema, target, &None).await?;
                apply(url, &schema, target, &None, report["digest"].as_str().unwrap()).await.map(|_| ())
            }
            .await;
            if step.is_err() {
                outcome = step;
                break;
            }
        }
        db.batch_execute(&format!("DROP SCHEMA IF EXISTS {schema} CASCADE")).await.unwrap();
        assert!(outcome.is_ok(), "{outcome:?}");
    }
}

#[cfg(test)]
mod trace_id_upgrade_tests {
    use super::*;
    use std::{
        fs,
        process::Command,
        sync::atomic::{AtomicU64, Ordering},
    };

    static NEXT: AtomicU64 = AtomicU64::new(0);

    fn database_url() -> String {
        aip_test_support::database_url().to_owned()
    }

    fn job_facts() -> Value {
        let source = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/operations.aip").replace("operation read", "operation job");
        spike_v1_fixture::load_str(&source, spike_v1_fixture::Form::A).unwrap().execution
    }

    fn service_command(cli: &str, args: &[String]) -> Value {
        let output = Command::new(cli).args(args).output().unwrap();
        assert!(output.status.success(), "aip service command failed: {}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice(&output.stdout).unwrap()
    }

    /// The pre-trace statement is pinned to the text the earlier release really stored (commit 4c27040), not derived from the
    /// current generator, so a change to how the column is removed cannot quietly diverge from deployed schemas again.
    #[test]
    fn parent_job_ddl_is_the_statement_the_earlier_release_stored() {
        let schema = "aip_parent_ddl";
        let facts = job_facts();
        let parent = parent_job_ddl(schema, &facts).unwrap();
        let jobs = parent.iter().find(|ddl| ddl.starts_with(&format!("CREATE TABLE {schema}.aip_jobs "))).unwrap();
        assert!(!jobs.contains("trace_id"), "{jobs}");
        assert!(
            jobs.ends_with("result_expires_at timestamptz, UNIQUE(owner,operation,contract_digest,deployment_digest,idempotency_key))"),
            "the earlier release wrote one space between the last column and UNIQUE: {jobs}"
        );
        let (current, _) = creation(schema, &facts).unwrap();
        assert_eq!(parent.len(), current.len());
        assert_eq!(parent.iter().zip(&current).filter(|(old, new)| old != new).count(), 1, "only the aip_jobs statement differs");
    }

    /// Every deployment made before the job reject columns stored one of these digests. The classifier must name the exact combination,
    /// because the upgrade plan adds only what that combination lacks.
    #[test]
    fn historical_kinds_name_the_exact_missing_job_columns() {
        let schema = "aip_hist_kinds";
        let facts = job_facts();
        let stored = |ddl: Vec<String>| digest(&json!(ddl));
        let before_reject = historical_ddl_kind(schema, &facts, &stored(without_reject_ddl(schema, &facts).unwrap())).unwrap();
        assert!(before_reject.missing_reject && !before_reject.missing_trace && !before_reject.missing_shared_pk);
        let before_trace = historical_ddl_kind(schema, &facts, &parent_job_ddl_digest(schema, &facts).unwrap()).unwrap();
        assert!(before_trace.missing_reject && before_trace.missing_trace && !before_trace.missing_shared_pk);
        assert!(historical_ddl_kind(schema, &facts, &creation(schema, &facts).unwrap().1).is_none(), "the current DDL is not historical");
        let shared = sqlgen::create_ddl_before_shared_primary_key(schema, &facts).unwrap();
        if shared != creation(schema, &facts).unwrap().0 {
            let both = historical_ddl_kind(schema, &facts, &stored(without_job_columns(schema, shared, true, false).unwrap())).unwrap();
            assert!(both.missing_reject && both.missing_shared_pk && !both.missing_trace);
        }
        // A stored digest that only resembles history (the reject columns removed from the wrong place) is drift, not an upgrade.
        let mut tampered = without_reject_ddl(schema, &facts).unwrap();
        for statement in &mut tampered {
            if statement.starts_with(&format!("CREATE TABLE {schema}.aip_jobs ")) {
                *statement = statement.replace("trace_id text, ", "trace_id text, extra text, ");
            }
        }
        assert!(historical_ddl_kind(schema, &facts, &stored(tampered)).is_none());
    }

    /// A deployment that already runs the release with `trace_id` upgrades by exactly one statement and keeps its rows.
    #[tokio::test]
    async fn pre_reject_job_schema_upgrade_adds_only_the_reject_columns() {
        let db_url = database_url();
        let schema = format!("aip_reject_up_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let facts = job_facts();
        init(&db_url, &schema, &facts).await.unwrap();
        let db = connect(&db_url).await.unwrap();
        db.batch_execute(&format!("ALTER TABLE {schema}.aip_jobs DROP COLUMN reject_code, DROP COLUMN reject_message")).await.unwrap();
        db.execute(&format!("INSERT INTO {schema}.aip_actors(id) VALUES(17)"), &[]).await.unwrap();
        db.execute(
            &format!("INSERT INTO {schema}.aip_jobs(id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,idempotency_key,state,max_attempts,timeout_ms,run_deadline,result_ttl_ms,initial_delay_ms,trace_id) VALUES('00000000-0000-4000-8000-000000000002','o',17,'{{}}','normalize','c','d','i','{{}}','x','k','QUEUED',3,30000,clock_timestamp()+interval '1 hour',60000,0,'abc')"),
            &[],
        )
        .await
        .unwrap();
        let before = digest(&json!(without_reject_ddl(&schema, &facts).unwrap()));
        let structure_digest = structure(&*db, &schema).await.unwrap();
        db.execute(&format!("UPDATE {schema}.{META} SET ddl_digest=$1,structure_digest=$2"), &[&before, &structure_digest]).await.unwrap();

        let refused = preflight(&db_url, &schema, &facts).await.unwrap_err();
        assert!(refused["message"].as_str().unwrap().contains("aip service migrate"), "{refused}");
        let report = plan(&db_url, &schema, &facts, &None).await.unwrap();
        assert_eq!(report["blocked"], false, "{report}");
        let steps = report["steps"].as_array().unwrap();
        assert_eq!(steps.len(), 1, "{report}");
        assert!(steps[0]["sql"].as_str().unwrap().contains("reject_code") && !steps[0]["sql"].as_str().unwrap().contains("trace_id"), "{report}");
        let applied = apply(&db_url, &schema, &facts, &None, report["digest"].as_str().unwrap()).await.unwrap();
        assert_eq!(applied["ok"], true, "{applied}");
        assert_eq!(preflight(&db_url, &schema, &facts).await.unwrap()["ok"], true);
        assert_eq!(plan(&db_url, &schema, &facts, &None).await.unwrap()["steps"], json!([]));
        let kept: (String, Option<String>) = {
            let row = db.query_one(&format!("SELECT state,reject_message FROM {schema}.aip_jobs WHERE idempotency_key='k'"), &[]).await.unwrap();
            (row.get(0), row.get(1))
        };
        assert_eq!(kept, ("QUEUED".to_owned(), None), "the existing row survives with the new columns empty");
        db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    }

    /// `serve` on a schema the earlier release made must tell the operator what to run, and must not say "drift" for it.
    #[tokio::test]
    async fn serving_a_schema_from_the_earlier_release_names_the_upgrade_command() {
        let db_url = database_url();
        let schema = format!("aip_trace_hint_{}_{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let facts = job_facts();
        make_parent_job_schema(&db_url, &schema, &facts).await;
        let earlier = preflight(&db_url, &schema, &facts).await.unwrap_err();

        let drifted_schema = format!("{schema}_drift");
        make_parent_job_schema(&db_url, &drifted_schema, &facts).await;
        let db = connect(&db_url).await.unwrap();
        db.execute(&format!("UPDATE {drifted_schema}.{META} SET ddl_digest='not-a-known-digest'"), &[]).await.unwrap();
        let drifted = preflight(&db_url, &drifted_schema, &facts).await.unwrap_err();
        db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE; DROP SCHEMA {drifted_schema} CASCADE")).await.unwrap();

        assert_eq!(earlier["code"], "WIRE.SCHEMA_MISMATCH", "{earlier}");
        assert!(earlier["message"].as_str().unwrap().contains("aip service migrate"), "{earlier}");
        assert_eq!(drifted["code"], "WIRE.SCHEMA_MISMATCH", "{drifted}");
        assert!(!drifted["message"].as_str().unwrap().contains("aip service migrate"), "unknown drift is not an upgrade: {drifted}");
    }

    async fn make_parent_job_schema(db_url: &str, schema: &str, facts: &Value) {
        init(db_url, schema, facts).await.unwrap();
        let db = connect(db_url).await.unwrap();
        db.batch_execute(&format!("ALTER TABLE {schema}.aip_jobs DROP COLUMN trace_id, DROP COLUMN reject_code, DROP COLUMN reject_message"))
            .await
            .unwrap();
        let parent_digest = parent_job_ddl_digest(schema, facts).unwrap();
        let structure_digest = structure(&*db, schema).await.unwrap();
        db.execute(&format!("UPDATE {schema}.{META} SET ddl_digest=$1,structure_digest=$2"), &[&parent_digest, &structure_digest]).await.unwrap();
    }

    #[tokio::test]
    #[ignore = "requires a Run-owned isolated PostgreSQL database and a built aip service CLI"]
    async fn explicit_parent_job_schema_upgrade_adds_trace_id_and_rejects_drift() {
        let db_url = database_url();
        let suffix = NEXT.fetch_add(1, Ordering::Relaxed);
        let schema = format!("aip_trace_up_{}_{}", std::process::id(), suffix);
        let drift_schema = format!("aip_trace_drift_{}_{}", std::process::id(), suffix);
        let unknown_schema = format!("aip_trace_unknown_{}_{}", std::process::id(), suffix);
        let inconsistent_schema = format!("aip_trace_inconsistent_{}_{}", std::process::id(), suffix);
        let temp = std::env::temp_dir().join(format!("aip-trace-upgrade-cli-{}-{suffix}", std::process::id()));
        fs::create_dir_all(&temp).unwrap();
        let app = temp.join("jobs.aip");
        let config = temp.join("service.json");
        let app_source = include_str!("../../../spikes/spike-v6-transport/tests/fixtures/operations.aip").replace("operation read", "operation job");
        fs::write(&app, app_source).unwrap();
        fs::write(
            &config,
            serde_json::to_vec(&json!({
                "schema":schema.clone(),
                "database_url_env":"AIP_TRACE_UPGRADE_DATABASE_URL",
                "auth":{"issuer":"https://issuer.example","audience":"aip","jwks":{"kind":"file","path":"jwks.json"}}
            }))
            .unwrap(),
        )
        .unwrap();
        let cli = std::env::var("AIP_SERVICE_CLI").expect("AIP_SERVICE_CLI must point to the built aip CLI");
        let init =
            service_command(&cli, &["service".into(), "init".into(), app.display().to_string(), "--config".into(), config.display().to_string()]);
        assert_eq!(init["ok"], true, "{init}");
        let facts = job_facts();
        // Recreate the exact pre-trace column shape and its original DDL/catalog marker as test fixture setup.
        let db = connect(&db_url).await.unwrap();
        db.batch_execute(&format!("ALTER TABLE {schema}.aip_jobs DROP COLUMN trace_id, DROP COLUMN reject_code, DROP COLUMN reject_message"))
            .await
            .unwrap();
        let parent_digest = parent_job_ddl_digest(&schema, &facts).unwrap();
        let parent_structure = structure(&*db, &schema).await.unwrap();
        db.execute(&format!("UPDATE {schema}.{META} SET ddl_digest=$1,structure_digest=$2"), &[&parent_digest, &parent_structure]).await.unwrap();
        drop(db);
        make_parent_job_schema(&db_url, &drift_schema, &facts).await;
        make_parent_job_schema(&db_url, &unknown_schema, &facts).await;
        make_parent_job_schema(&db_url, &inconsistent_schema, &facts).await;

        let db = connect(&db_url).await.unwrap();
        db.batch_execute(&format!("ALTER TABLE {drift_schema}.aip_jobs ADD COLUMN unrecognized_drift text")).await.unwrap();
        assert_eq!(plan(&db_url, &drift_schema, &facts, &None).await.unwrap_err()["code"], "WIRE.SCHEMA_MISMATCH");
        db.execute(format!("UPDATE {unknown_schema}.{META} SET ddl_digest='unknown-parent-digest'").as_str(), &[]).await.unwrap();
        assert_eq!(plan(&db_url, &unknown_schema, &facts, &None).await.unwrap_err()["code"], "WIRE.SCHEMA_MISMATCH");
        db.batch_execute(&format!("ALTER TABLE {inconsistent_schema}.aip_jobs ADD COLUMN trace_id text")).await.unwrap();
        let inconsistent_structure = structure(&*db, &inconsistent_schema).await.unwrap();
        db.execute(&format!("UPDATE {inconsistent_schema}.{META} SET structure_digest=$1"), &[&inconsistent_structure]).await.unwrap();
        assert_eq!(plan(&db_url, &inconsistent_schema, &facts, &None).await.unwrap_err()["code"], "WIRE.SCHEMA_MISMATCH");

        db.execute(
            &format!("INSERT INTO {schema}.aip_jobs(id,owner,actor_id,grant_data,operation,contract_digest,deployment_digest,implementation_digest,input,input_digest,idempotency_key,state,max_attempts,timeout_ms,run_deadline,result_ttl_ms,initial_delay_ms) VALUES('00000000-0000-4000-8000-000000000001','https://issuer.example|subject-1',17,'{{}}','normalize','contract-a','deployment-a','sha256:impl-a','{{\"x\":1}}','legacy-input','legacy-key','QUEUED',3,30000,clock_timestamp()+interval '1 hour',60000,0)"),
            &[],
        )
        .await
        .unwrap();
        db.execute(&format!("INSERT INTO {schema}.aip_actors(id) VALUES(17)"), &[]).await.unwrap();
        db.execute(
            &format!("INSERT INTO {schema}.aip_principals(issuer,subject,actor_id,min_iat) VALUES('https://issuer.example','subject-1',17,123)"),
            &[],
        )
        .await
        .unwrap();
        db.execute(
            &format!(
                "INSERT INTO {schema}.aip_idem(principal,key,request,result) VALUES('actor:17:ids:decimal-string-v13','idem-key','idem-request',$1)"
            ),
            &[&json!({"kept":true})],
        )
        .await
        .unwrap();

        let plan_output =
            service_command(&cli, &["service".into(), "migrate".into(), app.display().to_string(), "--config".into(), config.display().to_string()]);
        let report = plan_output;
        assert_eq!(report["blocked"], false, "{report}");
        assert!(
            report["steps"]
                .as_array()
                .unwrap()
                .iter()
                .any(|step| step["sql"].as_str().unwrap_or("").contains("aip_jobs") && step["sql"].as_str().unwrap_or("").contains("trace_id")),
            "{report}"
        );
        let result = service_command(
            &cli,
            &[
                "service".into(),
                "migrate".into(),
                app.display().to_string(),
                "--config".into(),
                config.display().to_string(),
                "--apply".into(),
                report["digest"].as_str().unwrap().into(),
            ],
        );
        assert_eq!(result["ok"], true, "{result}");
        let repeated = service_command(
            &cli,
            &[
                "service".into(),
                "migrate".into(),
                app.display().to_string(),
                "--config".into(),
                config.display().to_string(),
                "--apply".into(),
                report["digest"].as_str().unwrap().into(),
            ],
        );
        assert_eq!(repeated["alreadyApplied"], true, "{repeated}");
        assert_eq!(preflight(&db_url, &schema, &facts).await.unwrap()["ok"], true);
        assert_eq!(plan(&db_url, &schema, &facts, &None).await.unwrap()["steps"], json!([]));

        let store = aip_execution::Store::new(schema.clone()).unwrap();
        let legacy_lease = store.claim(&*db, "upgrade-worker").await.unwrap().unwrap();
        assert_eq!(legacy_lease.trace_id, None);
        assert!(store.retry(&*db, &legacy_lease, "TEMPORARY_TEST").await.unwrap());
        let legacy_trace: Option<String> =
            db.query_one(&format!("SELECT trace_id FROM {schema}.aip_jobs WHERE id=$1"), &[&legacy_lease.run_id]).await.unwrap().get(0);
        assert_eq!(legacy_trace, None);

        let mut run = aip_execution::NewRun {
            owner: "https://issuer.example|subject-1".into(),
            actor: 17,
            grant: json!({"scope":"operation:normalize"}),
            operation: "normalize".into(),
            contract: "contract-a".into(),
            deployment: "deployment-a".into(),
            implementation: "sha256:impl-a".into(),
            input: json!({"x":2}),
            key: "new-trace-key".into(),
            timeout_ms: 30_000,
            max_attempts: 3,
            ttl_ms: 60_000,
            delay_ms: 0,
            trace_id: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into()),
        };
        let enqueued = store.enqueue(&*db, run.clone()).await.unwrap();
        run.trace_id = Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into());
        let replay = store.enqueue(&*db, run).await.unwrap();
        assert_eq!(enqueued.id, replay.id);
        let traced_lease = store.claim(&*db, "upgrade-worker").await.unwrap().unwrap();
        assert_eq!(traced_lease.trace_id.as_deref(), Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        assert!(store.retry(&*db, &traced_lease, "TEMPORARY_TEST").await.unwrap());
        let stored_trace: Option<String> =
            db.query_one(&format!("SELECT trace_id FROM {schema}.aip_jobs WHERE id=$1"), &[&traced_lease.run_id]).await.unwrap().get(0);
        assert_eq!(stored_trace.as_deref(), Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
        let actor: i64 = db.query_one(&format!("SELECT id FROM {schema}.aip_actors WHERE id=17"), &[]).await.unwrap().get(0);
        assert_eq!(actor, 17);
        let principal = db.query_one(&format!("SELECT issuer,subject,actor_id,min_iat FROM {schema}.aip_principals"), &[]).await.unwrap();
        assert_eq!(principal.get::<_, String>(0), "https://issuer.example");
        assert_eq!(principal.get::<_, String>(1), "subject-1");
        assert_eq!(principal.get::<_, i64>(2), 17);
        assert_eq!(principal.get::<_, i64>(3), 123);
        let idem: Value = db.query_one(&format!("SELECT result FROM {schema}.aip_idem WHERE key='idem-key'"), &[]).await.unwrap().get(0);
        assert_eq!(idem, json!({"kept":true}));
        let metadata = db.query_one(&format!("SELECT facts,runtime_wire FROM {schema}.{META} WHERE singleton=true"), &[]).await.unwrap();
        assert_eq!(metadata.get::<_, Value>(0), facts);
        assert_eq!(metadata.get::<_, Option<String>>(1).as_deref(), Some("decimal"));

        db.batch_execute(&format!("DROP SCHEMA {drift_schema} CASCADE; DROP SCHEMA {unknown_schema} CASCADE; DROP SCHEMA {inconsistent_schema} CASCADE; DROP SCHEMA {schema} CASCADE"))
            .await
            .unwrap();
        fs::remove_dir_all(temp).unwrap();
    }
}

#[cfg(test)]
mod shared_primary_key_upgrade_tests {
    use super::*;

    fn facts() -> Value {
        spike_v1_fixture::load_str(
            "resource Member { fields { id: Id } rows read when id = actor }\nactor Member\nresource Profile { fields { id: Member; bio: Text? } rows read when id = actor }",
            spike_v1_fixture::Form::A,
        )
        .unwrap()
        .execution
    }

    #[test]
    fn shared_identity_ddl_matches_old_fingerprint_only_in_legacy_mode() {
        let facts = facts();
        let schema = "aip_pk_test";
        let (current, current_hash) = creation(schema, &facts).unwrap();
        let old = sqlgen::create_ddl_before_shared_primary_key(schema, &facts).unwrap();
        let old_hash = digest(&json!(old));
        assert_ne!(current_hash, old_hash);
        let profile = current.iter().find(|s| s.starts_with("CREATE TABLE aip_pk_test.profile ")).unwrap();
        assert!(profile.contains("id bigint REFERENCES aip_pk_test.member(id) PRIMARY KEY"), "{profile}");
        let legacy_profile = old.iter().find(|s| s.starts_with("CREATE TABLE aip_pk_test.profile ")).unwrap();
        assert!(legacy_profile.contains("id bigint REFERENCES aip_pk_test.member(id) NOT NULL"), "{legacy_profile}");
        assert_eq!(current.iter().zip(&old).filter(|(a, b)| a != b).count(), 1);
        assert!(historical_ddl_kind(schema, &facts, &old_hash).unwrap().missing_shared_pk);
        assert!(historical_ddl_kind(schema, &facts, &current_hash).is_none());
        assert!(historical_ddl_kind(schema, &facts, "unknown").is_none());
    }

    #[tokio::test]
    async fn old_shared_identity_migrates_without_losing_rows_and_blocks_duplicates() {
        let url = aip_test_support::test_database_url!();
        let facts = facts();
        let schema = format!("aip_pk_upgrade_{}", std::process::id());
        init(url, &schema, &facts).await.unwrap();
        let db = connect(url).await.unwrap();
        db.batch_execute(&format!(
            "INSERT INTO {schema}.member(id) VALUES (1); INSERT INTO {schema}.profile(id,bio) VALUES (1,'keep'); ALTER TABLE {schema}.profile DROP CONSTRAINT profile_pkey"
        ))
        .await
        .unwrap();
        let old = sqlgen::create_ddl_before_shared_primary_key(&schema, &facts).unwrap();
        let ddl_digest = digest(&json!(old));
        let structure_digest = structure(&*db, &schema).await.unwrap();
        db.execute(&format!("UPDATE {schema}.{META} SET ddl_digest=$1,structure_digest=$2"), &[&ddl_digest, &structure_digest]).await.unwrap();
        let hint = preflight(url, &schema, &facts).await.unwrap_err();
        assert!(hint["message"].as_str().unwrap().contains("aip service migrate"));
        db.batch_execute(&format!("INSERT INTO {schema}.profile(id,bio) VALUES (1,'duplicate')")).await.unwrap();
        let blocked = plan(url, &schema, &facts, &None).await.unwrap();
        assert_eq!(blocked["blocked"], true, "{blocked}");
        assert_eq!(apply(url, &schema, &facts, &None, blocked["digest"].as_str().unwrap()).await.unwrap_err()["code"], "MIGRATION_BLOCKED");
        db.batch_execute(&format!("DELETE FROM {schema}.profile WHERE bio='duplicate'")).await.unwrap();
        let approved = plan(url, &schema, &facts, &None).await.unwrap();
        assert_eq!(approved["blocked"], false, "{approved}");
        assert_eq!(approved["requiresReview"], true);
        apply(url, &schema, &facts, &None, approved["digest"].as_str().unwrap()).await.unwrap();
        preflight(url, &schema, &facts).await.unwrap();
        let bio: String = db.query_one(&format!("SELECT bio FROM {schema}.profile WHERE id=1"), &[]).await.unwrap().get(0);
        assert_eq!(bio, "keep");
        let duplicate = db.batch_execute(&format!("INSERT INTO {schema}.profile(id,bio) VALUES (1,'duplicate')")).await.unwrap_err();
        assert_eq!(duplicate.code().unwrap().code(), "23505");
        db.batch_execute(&format!("DROP SCHEMA {schema} CASCADE")).await.unwrap();
    }
}
