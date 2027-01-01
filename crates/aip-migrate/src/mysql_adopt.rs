//! Explicit adoption of a MySQL 8.4 business schema that AIP does not own (WBS 7.2.1.1).
//!
//! Same shape as the PostgreSQL adoption: validate the mapping against the live catalog, show a plan digest, and on
//! `--apply <digest>` create a separate AIP schema holding the engine-named views, the identity tables and the deployment
//! marker. The business tables are never altered.
//!
//! MySQL DDL commits implicitly, so the apply cannot be one transaction. The marker is therefore written `MIGRATING` first
//! and flipped to `READY` together with the journal row only after every object exists; a crash in between leaves a marker
//! the runtime refuses, and running the same apply again converges.
use super::*;
use crate::mysql_catalog::{CatalogDefault, CatalogError, LogicalType};
use crate::mysql_driver::{META_TABLE, MysqlDriver, begin_meta_bootstrap, catalog_fingerprint_on_conn, pin_bound_tables_on_conn, validate_ident};
use crate::mysql_external::view_statements;
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Row, TxOpts, from_row_opt};
use spike_v2_read::external::Mapping;

const MODE: &str = "mysql-external-v1";
const JOURNAL_TABLE: &str = "aip_journal";

fn failure(msg: &str) -> Value {
    err("EXTERNAL_SCHEMA", msg)
}

fn unavailable(what: &str) -> Value {
    err("DB_CONNECT", what)
}

fn from_catalog(error: CatalogError) -> Value {
    err(&error.code, &error.message)
}

#[derive(Clone, Debug)]
struct ColumnInfo {
    name: String,
    data_type: String,
    column_type: String,
    /// Case preserved: ENUM members are case-sensitive values, unlike the type words compared through `column_type`.
    column_type_raw: String,
    nullable: bool,
    max_chars: Option<u64>,
    generated: bool,
    auto_increment: bool,
    has_default: bool,
}

async fn columns<Q: Queryable>(conn: &mut Q, schema: &str, table: &str) -> Result<Vec<ColumnInfo>, Value> {
    let rows: Vec<Row> = conn
        .exec(
            "SELECT COLUMN_NAME, DATA_TYPE, COLUMN_TYPE, IS_NULLABLE, COLUMN_DEFAULT, EXTRA, CHARACTER_MAXIMUM_LENGTH, COALESCE(GENERATION_EXPRESSION, '') \
             FROM INFORMATION_SCHEMA.COLUMNS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? ORDER BY ORDINAL_POSITION",
            (schema, table),
        )
        .await
        .map_err(|_| failure("컬럼 catalog 조회 실패"))?;
    rows.into_iter()
        .map(|row| {
            from_row_opt::<(String, String, String, String, Option<String>, String, Option<u64>, String)>(row)
                .map(|(name, data_type, column_type, nullable, default, extra, max_chars, generation)| {
                    let extra = extra.to_ascii_lowercase();
                    ColumnInfo {
                        name,
                        data_type: data_type.to_ascii_lowercase(),
                        column_type: column_type.to_ascii_lowercase(),
                        column_type_raw: column_type,
                        nullable: nullable == "YES",
                        max_chars,
                        generated: !generation.is_empty() || crate::mysql_catalog::extra_is_generated(&extra),
                        auto_increment: extra.contains("auto_increment"),
                        has_default: default.is_some(),
                    }
                })
                .map_err(|_| failure("컬럼 catalog 행 형식 오류"))
        })
        .collect()
}

async fn engine<Q: Queryable>(conn: &mut Q, schema: &str, table: &str) -> Result<Option<String>, Value> {
    let row: Option<(Option<String>,)> = conn
        .exec_first(
            "SELECT ENGINE FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? AND TABLE_TYPE = 'BASE TABLE'",
            (schema, table),
        )
        .await
        .map_err(|_| failure("테이블 catalog 조회 실패"))?;
    Ok(row.and_then(|(engine,)| engine))
}

// The normalized catalog intentionally omits expression members. Its column list alone
// cannot prove a complete unique key, and prefix indexes compare only part of a value.
async fn full_unique_indexes<Q: Queryable>(conn: &mut Q, schema: &str, table: &str) -> Result<BTreeSet<String>, Value> {
    let names: Vec<String> = conn
        .exec(
            "SELECT INDEX_NAME FROM INFORMATION_SCHEMA.STATISTICS WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ? \
             GROUP BY INDEX_NAME HAVING MAX(NON_UNIQUE) = 0 \
             AND SUM(CASE WHEN COLUMN_NAME IS NULL OR SUB_PART IS NOT NULL THEN 1 ELSE 0 END) = 0",
            (schema, table),
        )
        .await
        .map_err(|_| failure("유일 제약 catalog 조회 실패"))?;
    Ok(names.into_iter().collect())
}

const INTEGER_TYPES: [&str; 5] = ["smallint", "mediumint", "int", "integer", "bigint"];
const TEXT_TYPES: [&str; 6] = ["char", "varchar", "tinytext", "text", "mediumtext", "longtext"];

/// Why a physical column cannot carry a declared field, or `None` when it can. Every refusal names the mismatch; nothing is
/// coerced silently.
fn type_problem(facts: &Value, field: &Value, column: &ColumnInfo) -> Option<String> {
    let ty = field["ty"].as_str().unwrap_or("");
    let base = ty.trim_end_matches('?');
    let is_id_like = base.starts_with("Id<") || base.starts_with("Ref<");
    if is_id_like {
        return match spike_v2_read::id_wire::id_cast(facts, base) {
            "uuid" => {
                let fits = match column.data_type.as_str() {
                    "char" => column.max_chars == Some(36),
                    "varchar" => column.max_chars.is_some_and(|n| n >= 36),
                    _ => false,
                };
                (!fits).then(|| format!("UUID는 CHAR(36) 또는 VARCHAR(36 이상) 컬럼이어야 함(실제 {})", column.column_type))
            }
            _ => (!INTEGER_TYPES.contains(&column.data_type.as_str()) || column.column_type.contains("unsigned") && column.data_type == "bigint")
                .then(|| format!("숫자 Id는 부호 있는 정수 컬럼이어야 함(실제 {})", column.column_type)),
        };
    }
    if let Some(members) = base.strip_prefix("Enum<").and_then(|rest| rest.strip_suffix('>')) {
        let Some(declared) = facts["enums"][members].as_array() else {
            return Some("AIP enum 선언 누락".into());
        };
        let Some(declared): Option<Vec<&str>> = declared.iter().map(Value::as_str).collect() else {
            return Some("AIP enum 값 형식 오류".into());
        };
        if declared.is_empty() {
            return Some("AIP enum 선언이 비어 있음".into());
        }
        return match column.data_type.as_str() {
            "enum" => {
                let live = match crate::mysql_catalog::logical_type_of(&column.data_type, &column.column_type_raw) {
                    LogicalType::Enum(values) => values,
                    _ => return Some("ENUM 정의를 해석할 수 없음".into()),
                };
                let mut live_sorted: Vec<&str> = live.iter().map(String::as_str).collect();
                let mut declared_sorted = declared.clone();
                live_sorted.sort_unstable();
                declared_sorted.sort_unstable();
                (live_sorted != declared_sorted).then(|| format!("ENUM 값 집합이 AIP enum 선언과 다름(DB {live_sorted:?}, 선언 {declared_sorted:?})"))
            }
            "char" | "varchar" => {
                let longest = declared.iter().map(|value| value.chars().count() as u64).max().unwrap_or(0);
                column.max_chars.is_some_and(|n| n < longest).then(|| "문자열 컬럼이 AIP enum의 가장 긴 값보다 짧음".to_string())
            }
            _ => Some(format!("enum은 ENUM·CHAR·VARCHAR 컬럼이어야 함(실제 {})", column.column_type)),
        };
    }
    if let Some((precision, scale)) = spike_v2_read::scalar::decimal_type(base) {
        let expected = format!("decimal({precision},{scale})");
        return (column.column_type != expected).then(|| format!("{expected} 컬럼이어야 함(실제 {})", column.column_type));
    }
    match base {
        "Json" => (column.data_type != "json").then(|| format!("Json은 JSON 컬럼이어야 함(실제 {})", column.column_type)),
        "Text" | "Email" | "Url" => {
            if !TEXT_TYPES.contains(&column.data_type.as_str()) {
                return Some(format!("문자열 컬럼이어야 함(실제 {})", column.column_type));
            }
            // A declared maximum longer than the column would make writes fail (or truncate under a lax sql_mode).
            column.max_chars.and_then(|max| crate::physical_domain::text_problem(field, max))
        }
        "Int" => {
            let unsigned = column.column_type.contains("unsigned");
            let bits = match column.data_type.as_str() {
                "smallint" => 16,
                "mediumint" => 24,
                "int" | "integer" => 32,
                "bigint" if !unsigned => 64,
                _ => return Some(format!("정수 컬럼이어야 함(실제 {})", column.column_type)),
            };
            crate::physical_domain::integer_problem(field, bits, unsigned)
        }
        "Bool" => (!column.column_type.starts_with("tinyint(1)") || column.column_type.contains("unsigned"))
            .then(|| format!("Bool은 TINYINT(1) 컬럼이어야 함(실제 {})", column.column_type)),
        "Time" => (!matches!(column.data_type.as_str(), "datetime" | "timestamp"))
            .then(|| format!("Time은 DATETIME 또는 TIMESTAMP여야 함(실제 {})", column.column_type)),
        "Date" => (column.data_type != "date").then(|| format!("Date는 DATE 컬럼이어야 함(실제 {})", column.column_type)),
        other => Some(format!("타입 {other}은 MySQL 채택에서 지원하지 않음")),
    }
}

async fn validate<Q: Queryable>(
    conn: &mut Q,
    meta_schema: &str,
    facts: &Value,
    mapping: &Mapping,
    catalog: &crate::mysql_catalog::CanonicalSchemaCatalog,
) -> Result<(), Value> {
    if spike_v1_fixture::contract_metadata::has_prospective_storage(facts) {
        return Err(failure("prospective stored scalars do not support MySQL adoption"));
    }
    let resources = facts["resources"].as_object().ok_or_else(|| failure("facts에 resources가 없음"))?;
    if !spike_v2_read::external::valid_name(&mapping.schema) || mapping.schema == meta_schema || mapping.tables.len() != resources.len() {
        return Err(failure("원본/인프라 schema는 서로 달라야 하며 모든 resource 매핑이 필요함"));
    }
    let footprint = crate::write_footprint::WriteFootprint::from_facts(facts);
    let mut used = BTreeSet::new();
    for (res, rf) in resources {
        let table = mapping.tables.get(res).ok_or_else(|| failure("resource 테이블 매핑 누락"))?;
        if !spike_v2_read::external::valid_name(&table.table) || !used.insert(&table.table) || sqlgen::snake(res).starts_with("aip_") {
            return Err(failure("테이블 매핑 충돌·식별자 오류"));
        }
        let (manifest, foreign_keys) = catalog.get(&table.table).ok_or_else(|| failure(&format!("매핑 테이블이 원본 schema에 없음: {res}")))?;
        crate::mysql_catalog::require_single_column_keys(manifest, foreign_keys).map_err(from_catalog)?;
        match engine(conn, &mapping.schema, &table.table).await?.as_deref() {
            Some(engine) if engine.eq_ignore_ascii_case("InnoDB") => {}
            _ => return Err(failure(&format!("InnoDB 테이블만 채택할 수 있음: {res}"))),
        }
        let live = columns(conn, &mapping.schema, &table.table).await?;
        let fields = rf["fields"].as_object().ok_or_else(|| failure("resource fields 누락"))?;
        if live.is_empty() || table.columns.len() != fields.len() {
            return Err(failure("테이블/필드 매핑 누락"));
        }
        let primary = manifest.indexes.iter().find(|index| index.primary).ok_or_else(|| failure("기본키 누락"))?;
        if primary.columns.len() != 1 || Some(&primary.columns[0]) != table.columns.get("id") {
            return Err(failure("매핑 id가 단일 기본키와 다름"));
        }
        let mut mapped = BTreeSet::new();
        for (field, fd) in fields {
            let physical = table.columns.get(field).ok_or_else(|| failure("컬럼 매핑 누락"))?;
            if !spike_v2_read::external::valid_name(physical) || !mapped.insert(physical.clone()) {
                return Err(failure("컬럼 매핑 중복·식별자 오류"));
            }
            let column = live.iter().find(|column| &column.name == physical).ok_or_else(|| failure("매핑 컬럼이 없음"))?;
            let ty = fd["ty"].as_str().unwrap_or("");
            if let Some(problem) = type_problem(facts, fd, column) {
                return Err(failure(&format!("{res}.{field}: {problem}")));
            }
            if column.nullable != ty.ends_with('?') {
                return Err(failure(&format!("nullable 불일치: {res}.{field}")));
            }
            if fd["databaseDefault"] == true && !column.has_default && !column.auto_increment && !column.generated {
                return Err(failure("default database 선언에 실제 DB default가 없음"));
            }
            let writes = footprint.assigns(res, field);
            if column.generated && writes {
                return Err(failure(&format!("generated 컬럼에 직접 또는 effect 쓰기를 선언할 수 없음: {res}.{field}")));
            }
            if let Some(target) = ty.trim_end_matches('?').strip_prefix("Ref<").and_then(|x| x.strip_suffix('>')) {
                let other = mapping.tables.get(target).ok_or_else(|| failure("참조 resource 매핑 누락"))?;
                let other_id = other.columns.get("id").ok_or_else(|| failure("참조 대상 id 매핑 누락"))?;
                let correct = foreign_keys.iter().any(|fk| {
                    fk.columns == [physical.clone()]
                        && fk.referenced_schema == mapping.schema
                        && fk.referenced_table == other.table
                        && fk.referenced_columns == [other_id.clone()]
                });
                // A missing source FK is tolerated only when the external mapping opts in for this table,
                // the shared id is the physical PK, and no FK actually exists on that column. Any present
                // FK must still point to the declared target and target id.
                let shared_pk_without_fk = field == "id"
                    && rf["sharedPrimaryKey"] == target
                    && primary.columns == [physical.clone()]
                    && table.shared_pk_without_fk
                    && !foreign_keys.iter().any(|fk| fk.columns == [physical.clone()]);
                if !correct && !shared_pk_without_fk {
                    return Err(failure("Ref 매핑과 기존 FK가 다름"));
                }
            }
        }
        let full_keys = if rf["unique"].as_array().is_some_and(|keys| !keys.is_empty()) {
            full_unique_indexes(conn, &mapping.schema, &table.table).await?
        } else {
            BTreeSet::new()
        };
        for unique in rf["unique"].as_array().into_iter().flatten() {
            let mut wanted: Vec<String> = unique
                .as_array()
                .ok_or_else(|| failure("unique 선언 형식 오류"))?
                .iter()
                .map(|f| f.as_str().and_then(|name| table.columns.get(name)).cloned().ok_or_else(|| failure("unique 필드 매핑 누락")))
                .collect::<Result<_, _>>()?;
            wanted.sort();
            let existing = manifest.indexes.iter().any(|index| {
                let mut columns = index.columns.clone();
                columns.sort();
                (index.unique || index.primary) && full_keys.contains(&index.name) && columns == wanted
            });
            if !existing {
                return Err(failure("AIP unique 선언에 대응하는 기존 전체 컬럼 PK/UNIQUE 제약이 없음; 원본 DBA가 관리해야 함"));
            }
        }
        if rf["invariants"].as_object().is_some_and(|xs| xs.values().any(|x| x["enforcement"]["kind"] == "partialUniqueIndex")) {
            return Err(failure("외부 schema의 AIP 부분 unique index 매핑은 아직 지원하지 않음"));
        }
        if footprint.creates(res) {
            for column in &manifest.columns {
                if !mapped.contains(&column.name) && !column.nullable && !column.generated && matches!(column.default, CatalogDefault::NullOrAbsent) {
                    return Err(failure("생성에 필요한 기존 NOT NULL 컬럼이 매핑되지 않음"));
                }
            }
        }
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
struct Marker {
    facts: Value,
    facts_digest: String,
    structure_digest: String,
    status: String,
    runtime_wire: Option<String>,
    ddl_digest: Option<String>,
    generator_version: Option<i32>,
}

impl Marker {
    fn pristine_interruption(&self) -> bool {
        self.status == "MIGRATING"
            && self.facts.is_null()
            && self.facts_digest.is_empty()
            && self.structure_digest.is_empty()
            && self.runtime_wire.is_none()
            && self.ddl_digest.is_none()
            && self.generator_version.is_none()
    }

    fn verify_ready(&self, schema: &str, mapping: &Mapping, live_structure: &str) -> Result<(), Value> {
        if self.status != "READY"
            || self.generator_version != Some(1)
            || self.facts_digest != digest(&self.facts)
            || self.facts["externalStorage"]["mode"] != MODE
            || self.facts["externalStorage"]["mapping"] != json!(mapping)
            || self.facts["externalStorage"]["structureDigest"].as_str() != Some(self.structure_digest.as_str())
        {
            return Err(err("WIRE.SCHEMA_MISMATCH", "기존 외부 채택 marker의 무결성 불일치"));
        }
        let ddl = digest(&json!(view_statements(schema, &self.facts, mapping).map_err(from_catalog)?));
        if self.ddl_digest.as_deref() != Some(ddl.as_str()) {
            return Err(err("WIRE.SCHEMA_MISMATCH", "기존 외부 채택 DDL digest 불일치"));
        }
        if self.structure_digest != live_structure {
            return Err(err("WIRE.DEPLOYMENT_CHANGED", "원본 schema drift: 기존 채택을 자동으로 덮어쓰지 않음"));
        }
        Ok(())
    }
}

/// The deployment marker, or `None` when the AIP schema or its marker row does not exist yet.
async fn marker<Q: Queryable>(conn: &mut Q, meta_schema: &str, lock: bool) -> Result<Option<Marker>, Value> {
    let exists: Option<(String,)> = conn
        .exec_first("SELECT TABLE_NAME FROM INFORMATION_SCHEMA.TABLES WHERE TABLE_SCHEMA = ? AND TABLE_NAME = ?", (meta_schema, META_TABLE))
        .await
        .map_err(|_| failure("AIP schema 확인 실패"))?;
    if exists.is_none() {
        return Ok(None);
    }
    type MarkerRow = (String, String, String, Option<String>, Option<String>, Option<String>, Option<i32>);
    let suffix = if lock { " FOR UPDATE" } else { "" };
    let row: Option<MarkerRow> = conn
        .query_first(format!(
            "SELECT facts_digest, schema_sha256, status, CAST(facts AS CHAR), runtime_wire, ddl_digest, generator_version FROM `{meta_schema}`.`{META_TABLE}` WHERE singleton = 1{suffix}"
        ))
        .await
        .map_err(|_| failure("배포 marker 조회 실패"))?;
    let Some((facts_digest, structure_digest, status, facts, runtime_wire, ddl_digest, generator_version)) = row else { return Ok(None) };
    let facts = match facts {
        Some(text) => serde_json::from_str(&text).map_err(|_| err("WIRE.SCHEMA_MISMATCH", "marker facts를 읽을 수 없음"))?,
        None => Value::Null,
    };
    Ok(Some(Marker { facts, facts_digest, structure_digest, status, runtime_wire, ddl_digest, generator_version }))
}

struct Plan {
    value: Value,
    deployed: Value,
    structure: String,
    source_tables: Vec<String>,
    old: Option<Marker>,
}

async fn derive(conn: &mut Conn, driver_mariadb: bool, meta_schema: &str, facts: &Value, mapping: &Mapping, wire: &str) -> Result<Plan, Value> {
    let fingerprint = catalog_fingerprint_on_conn(conn, &mapping.schema, driver_mariadb).await.map_err(from_catalog)?;
    validate(conn, meta_schema, facts, mapping, &fingerprint.catalog).await?;
    let structure = fingerprint.digest;
    let source_tables = fingerprint.catalog.keys().cloned().collect();
    let mut deployed = facts.clone();
    deployed["externalStorage"] = json!({"mapping": mapping, "structureDigest": structure, "mode": MODE});
    // Only an empty first-bootstrap marker is recoverable as a fresh adoption.
    // A non-READY marker with deployed facts must never be silently overwritten.
    let old = match marker(conn, meta_schema, false).await? {
        Some(marker) if marker.pristine_interruption() => None,
        Some(marker) if marker.status == "READY" => Some(marker),
        Some(_) => return Err(err("WIRE.SCHEMA_MISMATCH", "기존 배포 marker가 미확정 상태임; 복구 확인 필요")),
        None => None,
    };
    if let Some(old) = &old {
        old.verify_ready(meta_schema, mapping, &structure)?;
        verify_journal(conn, meta_schema, &old.facts_digest).await?;
        let old_facts = &old.facts;
        if old_facts["externalStorage"]["mode"] != MODE
            || old_facts["externalStorage"]["mapping"] != json!(mapping)
            || old_facts["actor"] != facts["actor"]
            || old_facts["actorMode"] != facts["actorMode"]
        {
            return Err(failure("다른 매핑·actor로 만든 배포를 외부 채택으로 덮을 수 없음"));
        }
        let shapes = |v: &Value| {
            v["resources"].as_object().map(|resources| {
                resources.iter().map(|(name, r)| (name.clone(), json!({"fields": r["fields"], "idKind": r["idKind"]}))).collect::<BTreeMap<_, _>>()
            })
        };
        if shapes(old_facts) != shapes(facts) || old_facts["enums"] != facts["enums"] {
            return Err(failure("외부 resource/컬럼 타입·Id 종류 변경은 새 AIP schema의 매핑 채택이 필요함"));
        }
        if old.runtime_wire.as_deref() != Some(wire) {
            return Err(err("WIRE_MODE_MISMATCH", "외부 배포 wire 변경 거부"));
        }
    }
    let old_digest = old.as_ref().map(|marker| marker.facts_digest.clone());
    let plan_digest = digest(&json!({"schema": meta_schema, "facts": deployed, "wire": wire, "mode": MODE, "oldFactsDigest": old_digest}));
    let value = json!({
        "ok": true, "mode": "external", "schema": meta_schema, "sourceSchema": mapping.schema, "facts": deployed, "wire": wire,
        "digest": plan_digest, "businessDDL": [], "structureDigest": structure, "oldFactsDigest": old_digest, "factsDigest": digest(&deployed),
    });
    Ok(Plan { value, deployed, structure, source_tables, old })
}

async fn verify_journal<Q: Queryable>(conn: &mut Q, schema: &str, facts_digest: &str) -> Result<(), Value> {
    let latest: Option<String> = conn
        .query_first(format!("SELECT new_digest FROM `{schema}`.`{JOURNAL_TABLE}` ORDER BY id DESC LIMIT 1"))
        .await
        .map_err(|_| failure("채택 journal 조회 실패"))?;
    if latest.as_deref() != Some(facts_digest) {
        return Err(err("WIRE.SCHEMA_MISMATCH", "외부 채택 marker와 journal 불일치"));
    }
    Ok(())
}

async fn verify_source_snapshot<Q: Queryable>(
    conn: &mut Q,
    mariadb: bool,
    meta_schema: &str,
    facts: &Value,
    mapping: &Mapping,
    plan: &Plan,
) -> Result<(), Value> {
    let schema = mapping.schema.as_str();
    let tables: Vec<_> = plan.source_tables.iter().map(|table| (schema.to_owned(), table.clone())).collect();
    for (schema, table) in &tables {
        validate_ident("source schema", schema).map_err(from_catalog)?;
        validate_ident("source table", table).map_err(from_catalog)?;
    }
    pin_bound_tables_on_conn(conn, &tables).await.map_err(from_catalog)?;
    let live = catalog_fingerprint_on_conn(conn, schema, mariadb).await.map_err(from_catalog)?;
    if live.digest != plan.structure || live.catalog.keys().ne(plan.source_tables.iter()) {
        return Err(err("PLAN_CHANGED", "채택 중 원본 schema 구조가 바뀜"));
    }
    validate(conn, meta_schema, facts, mapping, &live.catalog).await
}

fn prepare(meta_schema: &str, facts: &Value, wire: &str) -> Result<&'static str, Value> {
    configure_schema(meta_schema)?;
    let label = wire_label(wire)?;
    validate_facts(facts)?;
    validate_ident("AIP schema", meta_schema).map_err(from_catalog)?;
    Ok(label)
}

async fn connect(driver: &MysqlDriver) -> Result<Conn, Value> {
    let mut conn = driver.get_conn_with_timeout().await.map_err(|_| unavailable("MySQL 연결 실패"))?;
    // Catalog statistics are cached by default; the plan digest must see the DDL that just ran.
    let _ = conn.query_drop("SET SESSION information_schema_stats_expiry = 0").await;
    conn.query_drop("SET SESSION lock_wait_timeout = 2, innodb_lock_wait_timeout = 2").await.map_err(|_| failure("채택 lock budget 설정 실패"))?;
    Ok(conn)
}

pub async fn plan_external(url: &str, meta_schema: &str, facts: &Value, mapping: &Mapping, wire: &str) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(12), plan_external_inner(url, meta_schema, facts, mapping, wire))
        .await
        .map_err(|_| err("DB_PLAN_TIMEOUT", "외부 채택 계획 조회 기한 초과"))?
}

async fn plan_external_inner(url: &str, meta_schema: &str, facts: &Value, mapping: &Mapping, wire: &str) -> Result<Value, Value> {
    prepare(meta_schema, facts, wire)?;
    let driver = MysqlDriver::from_url(url).map_err(from_catalog)?;
    let mut conn = connect(&driver).await?;
    conn.query_drop("START TRANSACTION READ ONLY, WITH CONSISTENT SNAPSHOT").await.map_err(|_| failure("계획 snapshot 실패"))?;
    let plan = derive(&mut conn, driver.is_mariadb(), meta_schema, facts, mapping, wire).await?;
    conn.query_drop("ROLLBACK").await.map_err(|_| failure("계획 snapshot 종료 실패"))?;
    Ok(plan.value)
}

pub async fn adopt_external(url: &str, meta_schema: &str, facts: &Value, mapping: &Mapping, wire: &str, ack: &str) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(25), adopt_external_inner(url, meta_schema, facts, mapping, wire, ack))
        .await
        .map_err(|_| err("MIGRATION_UNSETTLED", "외부 채택 기한 초과; marker와 journal 조회 필요"))?
}

async fn adopt_external_inner(url: &str, meta_schema: &str, facts: &Value, mapping: &Mapping, wire: &str, ack: &str) -> Result<Value, Value> {
    prepare(meta_schema, facts, wire)?;
    let driver = MysqlDriver::from_url(url).map_err(from_catalog)?;
    let mut conn = connect(&driver).await?;
    // One adoption of a schema at a time, across processes.
    let lock = adoption_lock_name(meta_schema);
    let locked: Option<Option<i64>> = conn.exec_first("SELECT GET_LOCK(?, 5)", (lock.as_str(),)).await.map_err(|_| failure("채택 잠금 실패"))?;
    if locked.flatten() != Some(1) {
        return Err(failure("다른 채택이 진행 중임"));
    }
    let result = apply_locked(&driver, &mut conn, meta_schema, facts, mapping, wire, ack).await;
    let _ = conn.exec_drop("SELECT RELEASE_LOCK(?)", (lock.as_str(),)).await;
    result
}

fn adoption_lock_name(schema: &str) -> String {
    let legacy = format!("aip_adopt:{schema}");
    if legacy.len() <= 64 {
        legacy
    } else {
        // GET_LOCK names have a 64-character limit. Keep existing short
        // lock names to interoperate with earlier clients.
        let hash = digest(&json!(schema));
        format!("aip_adopt:{}", &hash[..54])
    }
}

#[allow(clippy::too_many_arguments)]
async fn apply_locked(
    driver: &MysqlDriver,
    conn: &mut Conn,
    meta_schema: &str,
    facts: &Value,
    mapping: &Mapping,
    wire: &str,
    ack: &str,
) -> Result<Value, Value> {
    let plan = derive(conn, driver.is_mariadb(), meta_schema, facts, mapping, wire).await?;
    let deployed = &plan.deployed;
    let facts_digest = digest(deployed);
    let statements = view_statements(meta_schema, deployed, mapping).map_err(from_catalog)?;
    let ddl_digest = digest(&json!(statements));
    if let Some(old) = &plan.old {
        let prior: Option<(String,)> = conn
            .query_first(format!("SELECT plan_digest FROM `{meta_schema}`.`{JOURNAL_TABLE}` ORDER BY id DESC LIMIT 1"))
            .await
            .map_err(|_| failure("채택 journal 조회 실패"))?;
        if prior.as_ref().is_some_and(|(digest,)| digest == ack) && old.facts == *deployed {
            install_additive(conn, meta_schema).await?;
            let mut tx = conn.start_transaction(TxOpts::default()).await.map_err(|_| failure("채택 재확인 transaction 실패"))?;
            verify_source_snapshot(&mut tx, driver.is_mariadb(), meta_schema, facts, mapping, &plan).await?;
            if marker(&mut tx, meta_schema, true).await?.as_ref() != Some(old) {
                return Err(err("PLAN_CHANGED", "채택 중 기존 marker가 바뀜"));
            }
            verify_journal(&mut tx, meta_schema, &old.facts_digest).await?;
            tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "채택 재확인 종료 결과 불명"))?;
            return Ok(json!({"ok": true, "schema": meta_schema, "alreadyApplied": true, "digest": ack}));
        }
    }
    if plan.value["digest"] != ack {
        return Err(err("PLAN_CHANGED", "이전 배포·원본 구조·정의·매핑·wire가 계획 뒤 바뀜"));
    }
    let facts_text = serde_json::to_string(deployed).map_err(|_| failure("facts 직렬화 실패"))?;
    let steps =
        if plan.old.is_some() { json!({"mode": "external-policy", "businessDDL": []}) } else { json!({"mode": "external", "businessDDL": []}) };
    if let Some(old) = &plan.old {
        // Additive AIP metadata is installed with the adoption role before publishing the new policy.
        // Existing deployments keep their source schema and synchronous write fence unchanged.
        install_additive(conn, meta_schema).await?;
        // Policy-only update: shapes are unchanged, so the views stay. Marker and journal change in one transaction.
        let mut tx = conn.start_transaction(TxOpts::default()).await.map_err(|_| failure("정책 갱신 transaction 실패"))?;
        verify_source_snapshot(&mut tx, driver.is_mariadb(), meta_schema, facts, mapping, &plan).await?;
        if marker(&mut tx, meta_schema, true).await?.as_ref() != Some(old) {
            return Err(err("PLAN_CHANGED", "채택 중 기존 marker가 바뀜"));
        }
        verify_journal(&mut tx, meta_schema, &old.facts_digest).await?;
        tx.exec_drop(
            format!("UPDATE `{meta_schema}`.`{META_TABLE}` SET facts = ?, facts_digest = ?, ddl_digest = ? WHERE singleton = 1"),
            (facts_text.as_str(), facts_digest.as_str(), ddl_digest.as_str()),
        )
        .await
        .map_err(|_| failure("외부 정책 metadata 갱신 실패"))?;
        tx.exec_drop(
            format!("INSERT INTO `{meta_schema}`.`{JOURNAL_TABLE}` (plan_digest, old_digest, new_digest, steps, approval) VALUES (?, ?, ?, ?, ?)"),
            (ack, old.facts_digest.as_str(), facts_digest.as_str(), steps.to_string(), ack),
        )
        .await
        .map_err(|_| failure("외부 정책 journal 기록 실패"))?;
        tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "외부 정책 배포 커밋 결과 불명; 같은 plan으로 재조회"))?;
        return Ok(json!({"ok": true, "schema": meta_schema, "digest": ack, "factsDigest": facts_digest, "businessDDL": [], "policyUpdated": true}));
    }

    begin_meta_bootstrap(conn, meta_schema).await.map_err(from_catalog)?;
    for statement in &statements {
        conn.query_drop(statement.as_str())
            .await
            .map_err(|_| failure("테이블/컬럼 매핑 view 생성 실패(원본 SELECT 권한과 CREATE VIEW 권한 필요)"))?;
    }
    // Pin and recheck the source inside the publishing transaction, not
    // in a separate autocommit catalog read before it.
    let mut tx = conn.start_transaction(TxOpts::default()).await.map_err(|_| failure("채택 확정 transaction 실패"))?;
    verify_source_snapshot(&mut tx, driver.is_mariadb(), meta_schema, facts, mapping, &plan).await?;
    if !marker(&mut tx, meta_schema, true).await?.is_some_and(|marker| marker.pristine_interruption()) {
        return Err(err("PLAN_CHANGED", "채택 중 bootstrap marker가 바뀜"));
    }
    let structure = &plan.structure;
    tx.exec_drop(
        format!(
            "UPDATE `{meta_schema}`.`{META_TABLE}` SET facts = ?, facts_digest = ?, schema_sha256 = ?, ddl_digest = ?, runtime_wire = ?, generator_version = 1, status = 'READY' \
             WHERE singleton = 1"
        ),
        (facts_text.as_str(), facts_digest.as_str(), structure.as_str(), ddl_digest.as_str(), wire),
    )
    .await
    .map_err(|_| failure("배포 marker 확정 실패"))?;
    tx.exec_drop(
        format!("INSERT INTO `{meta_schema}`.`{JOURNAL_TABLE}` (plan_digest, new_digest, steps, approval) VALUES (?, ?, ?, ?)"),
        (ack, facts_digest.as_str(), steps.to_string(), ack),
    )
    .await
    .map_err(|_| failure("채택 journal 기록 실패"))?;
    tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "외부 채택 커밋 결과 불명; marker 조회 필요"))?;
    Ok(json!({"ok": true, "schema": meta_schema, "sourceSchema": mapping.schema, "digest": ack, "factsDigest": facts_digest, "businessDDL": []}))
}

/// What `serve` needs from a completed adoption.
pub struct Deployment {
    pub facts: Value,
    pub facts_digest: String,
    pub structure_digest: String,
    pub source_tables: Vec<String>,
}

/// Load the saved deployment. It never re-baselines drift: the structure digest comes from the marker, and the live
/// catalog must still match it before the server starts.
pub async fn deployment(url: &str, meta_schema: &str, facts: &Value, mapping: &Mapping, wire: &str) -> Result<Deployment, Value> {
    configure_schema(meta_schema)?;
    wire_label(wire)?;
    let driver = MysqlDriver::from_url(url).map_err(from_catalog)?;
    let mut conn = connect(&driver).await?;
    // facts_digest, schema_sha256, status, facts, runtime_wire
    type MarkerRow = (String, String, String, Option<String>, Option<String>);
    let row: Option<MarkerRow> = conn
        .query_first(format!(
            "SELECT facts_digest, schema_sha256, status, CAST(facts AS CHAR), runtime_wire FROM `{meta_schema}`.`{META_TABLE}` WHERE singleton = 1"
        ))
        .await
        .map_err(|_| failure("외부 채택 marker가 없음"))?;
    let (facts_digest, structure_digest, status, stored, stored_wire) = row.ok_or_else(|| failure("외부 채택 marker가 없음"))?;
    if status != "READY" {
        return Err(err("WIRE.SCHEMA_MISMATCH", "채택이 끝나지 않음(marker가 READY가 아님); 같은 계획으로 다시 적용해야 함"));
    }
    let deployed: Value = serde_json::from_str(&stored.ok_or_else(|| err("WIRE.SCHEMA_MISMATCH", "marker facts 없음"))?)
        .map_err(|_| err("WIRE.SCHEMA_MISMATCH", "marker facts를 읽을 수 없음"))?;
    let mut logical = deployed.clone();
    logical.as_object_mut().ok_or_else(|| err("WIRE.SCHEMA_MISMATCH", "marker facts 형식 오류"))?.remove("externalStorage");
    if logical != *facts || deployed["externalStorage"]["mapping"] != json!(mapping) {
        return Err(err("WIRE.SCHEMA_MISMATCH", "채택된 정의·매핑과 다름"));
    }
    if digest(&deployed) != facts_digest || stored_wire.as_deref() != Some(wire) {
        return Err(err("WIRE.SCHEMA_MISMATCH", "marker의 facts digest 또는 wire가 일치하지 않음"));
    }
    let live = catalog_fingerprint_on_conn(&mut conn, &mapping.schema, driver.is_mariadb()).await.map_err(from_catalog)?;
    if live.digest != structure_digest {
        return Err(err("WIRE.DEPLOYMENT_CHANGED", "채택 뒤 원본 schema 구조가 바뀜"));
    }
    // An older marker may match the catalog but precede stricter write
    // footprint/type validation. Never rebaseline it or skip today's gate.
    validate(&mut conn, meta_schema, facts, mapping, &live.catalog).await?;
    Ok(Deployment { facts: deployed, facts_digest, structure_digest, source_tables: live.catalog.keys().cloned().collect() })
}

/// The additive AIP tables an existing deployment needs before the new policy is published.
async fn install_additive(conn: &mut Conn, meta_schema: &str) -> Result<(), Value> {
    for statement in crate::mysql_driver::additive_ddl(meta_schema) {
        conn.query_drop(statement).await.map_err(|_| failure("MySQL job effect journal·event stream·message queue 준비 실패"))?;
    }
    // Columns a job table made by an earlier release lacks (`CREATE TABLE IF NOT EXISTS` leaves that table as it was).
    crate::mysql_driver::upgrade_job_columns(conn, meta_schema).await.map_err(|_| failure("MySQL job 테이블 열 준비 실패"))?;
    Ok(())
}

#[cfg(test)]
mod adopted_enum_domain_tests {
    use super::*;

    fn ready_marker() -> (Mapping, Marker) {
        let mapping = Mapping { schema: "source".into(), tables: Default::default() };
        let facts = json!({"resources":{},"externalStorage":{"mode":MODE,"mapping":mapping,"structureDigest":"old-structure"}});
        let marker = Marker {
            facts_digest: digest(&facts),
            ddl_digest: Some(digest(&json!(view_statements("aip_meta", &facts, &mapping).unwrap()))),
            facts,
            structure_digest: "old-structure".into(),
            status: "READY".into(),
            runtime_wire: Some("decimal-string".into()),
            generator_version: Some(1),
        };
        (mapping, marker)
    }

    #[test]
    fn ready_marker_rejects_corruption_and_source_drift() {
        let (mapping, mut marker) = ready_marker();
        assert!(marker.verify_ready("aip_meta", &mapping, "old-structure").is_ok());
        assert_eq!(marker.verify_ready("aip_meta", &mapping, "changed").unwrap_err()["code"], "WIRE.DEPLOYMENT_CHANGED");
        marker.facts["resources"]["unexpected"] = json!({});
        assert!(marker.verify_ready("aip_meta", &mapping, "old-structure").is_err());
        let (mapping, mut marker) = ready_marker();
        marker.ddl_digest = Some("wrong".into());
        assert!(marker.verify_ready("aip_meta", &mapping, "old-structure").is_err());
        let (mapping, mut marker) = ready_marker();
        marker.generator_version = None;
        assert!(marker.verify_ready("aip_meta", &mapping, "old-structure").is_err());
    }

    #[test]
    fn only_a_pristine_initial_bootstrap_is_recoverable_as_new() {
        let (_, mut marker) = ready_marker();
        marker.status = "MIGRATING".into();
        assert!(!marker.pristine_interruption());
        let mut empty = Marker {
            facts: Value::Null,
            facts_digest: String::new(),
            structure_digest: String::new(),
            status: "MIGRATING".into(),
            runtime_wire: None,
            ddl_digest: None,
            generator_version: None,
        };
        assert!(empty.pristine_interruption());
        empty.facts_digest = "old-digest".into();
        assert!(!empty.pristine_interruption());
        empty.facts_digest.clear();
        empty.status = "UNKNOWN".into();
        assert!(!empty.pristine_interruption());
    }

    #[test]
    fn adoption_lock_names_preserve_short_names_and_bound_long_names() {
        assert_eq!(adoption_lock_name("aip_app"), "aip_adopt:aip_app");
        let one = "a".repeat(63);
        let two = format!("{}b", "a".repeat(62));
        assert_eq!(adoption_lock_name(&one).len(), 64);
        assert_eq!(adoption_lock_name(&one), adoption_lock_name(&one));
        assert_ne!(adoption_lock_name(&one), adoption_lock_name(&two));
    }

    #[tokio::test]
    #[ignore = "requires run-owned MySQL/MariaDB fixture via AIP_TEST_MYSQL_URL"]
    async fn publication_snapshot_blocks_existing_table_ddl_and_rejects_drift() {
        let url = std::env::var("AIP_TEST_MYSQL_URL").expect("run-owned database URL");
        aip_test_support::validate_mysql_admin_url(&url).unwrap();
        let driver = MysqlDriver::connect(&url).await.unwrap();
        let schema = "aip_adopt_publication_probe";
        let mut setup = connect(&driver).await.unwrap();
        setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        setup.query_drop(format!("CREATE DATABASE `{schema}`")).await.unwrap();
        setup.query_drop(format!("CREATE TABLE `{schema}`.items (id BIGINT PRIMARY KEY) ENGINE=InnoDB")).await.unwrap();
        let live = catalog_fingerprint_on_conn(&mut setup, schema, driver.is_mariadb()).await.unwrap();
        // Empty logical mapping isolates the schema-wide metadata pin; the
        // actual source still has a physical table and fingerprint.
        let mapping = Mapping { schema: schema.into(), tables: Default::default() };
        let facts = json!({"resources":{}});
        let plan = Plan {
            value: Value::Null,
            deployed: facts.clone(),
            structure: live.digest,
            source_tables: live.catalog.keys().cloned().collect(),
            old: None,
        };
        let mut publication = connect(&driver).await.unwrap();
        let mut tx = publication.start_transaction(TxOpts::default()).await.unwrap();
        verify_source_snapshot(&mut tx, driver.is_mariadb(), "aip_adopt_meta_probe", &facts, &mapping, &plan).await.unwrap();
        setup.query_drop("SET SESSION lock_wait_timeout=1").await.unwrap();
        let alter = format!("ALTER TABLE `{schema}`.items ADD COLUMN extra BIGINT");
        assert!(setup.query_drop(&alter).await.is_err(), "source DDL must wait until publication transaction ends");
        tx.rollback().await.unwrap();
        setup.query_drop(&alter).await.unwrap();
        let mut tx = publication.start_transaction(TxOpts::default()).await.unwrap();
        let rejected = verify_source_snapshot(&mut tx, driver.is_mariadb(), "aip_adopt_meta_probe", &facts, &mapping, &plan).await.unwrap_err();
        assert_eq!(rejected["code"], "PLAN_CHANGED");
        tx.rollback().await.unwrap();
        setup.query_drop(format!("DROP DATABASE `{schema}`")).await.unwrap();
    }

    #[test]
    fn missing_or_malformed_enum_declarations_are_not_accepted() {
        let column = ColumnInfo {
            name: "state".into(),
            data_type: "varchar".into(),
            column_type: "varchar(16)".into(),
            column_type_raw: "varchar(16)".into(),
            nullable: false,
            max_chars: Some(16),
            generated: false,
            auto_increment: false,
            has_default: false,
        };
        let field = json!({"ty":"Enum<State>"});
        for facts in [json!({}), json!({"enums":{"State":[]}}), json!({"enums":{"State":["open",1]}})] {
            assert!(type_problem(&facts, &field, &column).is_some());
        }
        assert!(type_problem(&json!({"enums":{"State":["open","closed"]}}), &field, &column).is_none());
    }
}
