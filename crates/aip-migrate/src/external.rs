//! Explicit adoption of a PostgreSQL schema that AIP does not own.
//! Physical names are translated through security-invoker, automatically updatable views.
use super::*;
pub use spike_v2_read::external::{Mapping, Table, quote, snapshot};

fn failure(msg: &str) -> Value {
    err("EXTERNAL_SCHEMA", msg)
}
#[derive(Clone)]
struct Column {
    name: String,
    ty: String,
    nullable: bool,
    default: Option<String>,
    generated: bool,
}
async fn columns(db: &impl GenericClient, schema: &str, table: &str) -> Result<Vec<Column>, Value> {
    let rows=db.query("SELECT a.attname,pg_catalog.format_type(a.atttypid,a.atttypmod),NOT a.attnotnull,pg_catalog.pg_get_expr(d.adbin,d.adrelid),(a.attgenerated<>'' OR a.attidentity='a') FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace LEFT JOIN pg_catalog.pg_attrdef d ON d.adrelid=c.oid AND d.adnum=a.attnum WHERE n.nspname=$1 AND c.relname=$2 AND c.relkind IN ('r','p') AND a.attnum>0 AND NOT a.attisdropped ORDER BY a.attnum",&[&schema,&table]).await.map_err(|_|failure("컬럼 catalog 조회 실패"))?;
    Ok(rows.into_iter().map(|r| Column { name: r.get(0), ty: r.get(1), nullable: r.get(2), default: r.get(3), generated: r.get(4) }).collect())
}
async fn keys(db: &impl GenericClient, schema: &str, table: &str) -> Result<Value, Value> {
    let rows=db.query("SELECT c.contype::text,ARRAY(SELECT a.attname::text FROM unnest(c.conkey) WITH ORDINALITY k(attnum,ord) JOIN pg_catalog.pg_attribute a ON a.attrelid=c.conrelid AND a.attnum=k.attnum ORDER BY k.ord),tn.nspname,t.relname,ARRAY(SELECT a.attname::text FROM unnest(c.confkey) WITH ORDINALITY k(attnum,ord) JOIN pg_catalog.pg_attribute a ON a.attrelid=c.confrelid AND a.attnum=k.attnum ORDER BY k.ord) FROM pg_catalog.pg_constraint c JOIN pg_catalog.pg_class r ON r.oid=c.conrelid JOIN pg_catalog.pg_namespace n ON n.oid=r.relnamespace LEFT JOIN pg_catalog.pg_class t ON t.oid=c.confrelid LEFT JOIN pg_catalog.pg_namespace tn ON tn.oid=t.relnamespace WHERE n.nspname=$1 AND r.relname=$2 AND c.contype IN ('p','f','u') ORDER BY c.conname",&[&schema,&table]).await.map_err(|_|failure("키 catalog 조회 실패"))?;
    Ok(json!(rows.into_iter().map(|r|json!({"kind":r.get::<_,String>(0),"columns":r.get::<_,Vec<String>>(1),"schema":r.get::<_,Option<String>>(2),"table":r.get::<_,Option<String>>(3),"target":r.get::<_,Vec<String>>(4)})).collect::<Vec<_>>()))
}
fn logical(s: &str) -> String {
    s.split('_')
        .filter(|s| !s.is_empty())
        .map(|part| {
            let mut c = part.chars();
            c.next().map(|x| x.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
        })
        .collect()
}
/// PostgreSQL's format_type returns bounded numeric as numeric(p,s).
/// Reuse the existing canonical Decimal domain; do not infer a domain for
/// unconstrained numeric or PostgreSQL-only negative/overscale typmods.
fn pg_decimal_type(ty: &str) -> Option<(u8, u8)> {
    let inner = ty.strip_prefix("numeric(")?.strip_suffix(')')?;
    spike_v2_read::scalar::decimal_type(&format!("Decimal<{inner}>"))
}

fn scalar(ty: &str) -> Option<&'static str> {
    match ty {
        "text" => Some("Text"),
        "boolean" => Some("Bool"),
        "bigint" | "integer" | "smallint" => Some("Int"),
        "timestamp with time zone" => Some("Time"),
        "date" => Some("Date"),
        "jsonb" => Some("Json"),
        _ if ty.starts_with("character varying") || ty.starts_with("character(") => Some("Text"),
        _ => None,
    }
}
/// Introspection may only describe AIP's single-column identity references.
struct IntrospectionTable {
    columns: Vec<Column>,
    keys: Value,
    primary_key: String,
}

fn introspection_primary_key(keys: &Value) -> Result<String, Value> {
    let pk =
        keys.as_array().unwrap().iter().find(|k| k["kind"] == "p").ok_or_else(|| failure("단일 Id 기본키가 없는 테이블은 자동 채택할 수 없음"))?;
    let pks = pk["columns"].as_array().unwrap();
    if pks.len() != 1 {
        return Err(failure("복합 기본키는 아직 지원하지 않음"));
    }
    Ok(pks[0].as_str().unwrap().to_owned())
}

fn introspection_reference<'a>(
    keys: &'a Value,
    field: &str,
    source: &str,
    catalog: &BTreeMap<String, IntrospectionTable>,
) -> Result<Option<&'a str>, Value> {
    let mut target = None;
    for fk in keys.as_array().unwrap().iter().filter(|k| k["kind"] == "f" && k["columns"].as_array().unwrap().iter().any(|v| v == field)) {
        if fk["columns"].as_array().unwrap().len() != 1 || fk["target"].as_array().unwrap().len() != 1 || fk["schema"] != source {
            return Err(failure("복합·다른 schema FK는 수동 정의/매핑이 필요함"));
        }
        let table = fk["table"].as_str().ok_or_else(|| failure("FK 대상 테이블 누락; 수동 매핑 필요"))?;
        let destination = catalog.get(table).ok_or_else(|| failure("FK 대상 resource 누락; 수동 매핑 필요"))?;
        if fk["target"][0] != destination.primary_key.as_str() {
            return Err(failure("FK 대상은 resource의 단일 기본키여야 함; 수동 매핑 필요"));
        }
        // Repeated equivalent constraints still describe the same reference;
        // a column referring to distinct resources has no unique AIP type.
        if target.is_some_and(|prior| prior != table) {
            return Err(failure("하나의 컬럼에 서로 다른 FK 대상; 수동 매핑 필요"));
        }
        target = Some(table);
    }
    Ok(target)
}

/// Read-only discovery. Unsupported keys/types fail with an actionable report, never disappear from the draft.
pub async fn introspect(url: &str, source: &str) -> Result<Value, Value> {
    introspect_with_ca(url, source, None).await
}

/// Read-only discovery with the configured database CA forwarded to the selected driver.
pub async fn introspect_with_ca(url: &str, source: &str, _database_ca_file: Option<&std::path::Path>) -> Result<Value, Value> {
    if !spike_v2_read::external::valid_name(source) {
        return Err(failure("원본 schema 식별자 오류"));
    }
    if let Some((scheme, _)) = url.split_once("://") {
        let s = scheme.trim().to_ascii_lowercase();
        if s == "mysql" || s == "mariadb" {
            #[cfg(feature = "mysql")]
            {
                return crate::mysql_driver::introspect_draft_with_ca(url, source, _database_ca_file)
                    .await
                    .map_err(|e| err(if e.code == "CATALOG_ERROR" { "DB_INTROSPECT" } else { &e.code }, &e.message));
            }
            #[cfg(not(feature = "mysql"))]
            {
                return Err(err("DB_ADAPTER_UNSUPPORTED", "MySQL/MariaDB adapter가 아직 지원되지 않음"));
            }
        }
    }
    let mut db = connect(url).await?;
    let tx = db.transaction().await.map_err(|_| failure("introspection transaction 실패"))?;
    tx.batch_execute(
        "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY; SET LOCAL statement_timeout='10s'; SET LOCAL search_path=pg_catalog",
    )
    .await
    .map_err(|_| failure("introspection snapshot 실패"))?;
    let tables=tx.query("SELECT c.relname FROM pg_catalog.pg_class c JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname=$1 AND c.relkind IN ('r','p') ORDER BY c.relname",&[&source]).await.map_err(|_|failure("테이블 조회 실패"))?;
    if tables.is_empty() {
        return Err(failure("원본 schema에 채택할 테이블이 없음"));
    }
    let mut mapping = Mapping { schema: source.into(), tables: BTreeMap::new() };
    for r in &tables {
        let table: String = r.get(0);
        let name = logical(&table);
        if !valid_ident(&name) || name.starts_with("Aip") || mapping.tables.contains_key(&name) {
            return Err(failure("resource 이름을 안전하게 만들 수 없음; 수동 매핑 필요"));
        }
        mapping.tables.insert(name, Table { table, columns: BTreeMap::new(), shared_pk_without_fk: false });
    }
    // Load actual singleton primary keys before translating any FK, so
    // references cannot accidentally describe a UNIQUE non-identity column.
    let mut catalog = BTreeMap::new();
    for t in mapping.tables.values() {
        let columns = columns(&tx, source, &t.table).await?;
        let keys = keys(&tx, source, &t.table).await?;
        let primary_key = introspection_primary_key(&keys)?;
        catalog.insert(t.table.clone(), IntrospectionTable { columns, keys, primary_key });
    }
    // A shared identity must ultimately refer to a real identity root.
    // Introspection must not guess the kind of a cyclic shared-key graph.
    let mut resolved = BTreeSet::new();
    for table in catalog.keys() {
        let mut visited = BTreeSet::new();
        let mut current = table.as_str();
        loop {
            if resolved.contains(current) {
                break;
            }
            if !visited.insert(current) {
                return Err(failure("순환 공유 기본키는 수동 정의/매핑이 필요함"));
            }
            let metadata = &catalog[current];
            let Some(parent) = introspection_reference(&metadata.keys, &metadata.primary_key, source, &catalog)? else { break };
            current = parent;
        }
        resolved.extend(visited);
    }
    let mut definition = String::from("// Introspection draft: review authorization before publishing read/write.\nactor principal\n");
    for (name, t) in &mut mapping.tables {
        let metadata = &catalog[&t.table];
        let pk = metadata.primary_key.as_str();
        definition.push_str(&format!("resource {name} {{\n  fields {{\n"));
        for c in &metadata.columns {
            let fk = introspection_reference(&metadata.keys, &c.name, source, &catalog)?;
            let field = if c.name == pk {
                "id".into()
            } else if fk.is_some() {
                c.name.strip_suffix("_id").unwrap_or(&c.name).to_owned()
            } else {
                c.name.clone()
            };
            if !valid_ident(&field) || t.columns.contains_key(&field) || field == "xmin" {
                return Err(failure("필드 이름 충돌; 수동 매핑 필요"));
            }
            let ty = if c.name == pk {
                let own_type = match c.ty.as_str() {
                    "uuid" => "Uuid",
                    "bigint" | "integer" | "smallint" => "Id",
                    _ => return Err(failure("기본키는 숫자 또는 UUID여야 함(자연키는 후속 확장)")),
                };
                // The same physical column is a PK and FK. Do not replace
                // its target identity with an independently generated id.
                fk.map(logical).unwrap_or_else(|| own_type.to_owned())
            } else if let Some(fk) = fk {
                logical(fk)
            } else if let Some((precision, scale)) = pg_decimal_type(&c.ty) {
                format!("Decimal({precision},{scale})")
            } else if c.ty == "jsonb" && c.default.is_some() {
                // Do not infer a default-backed Json field from a physical
                // default: this adoption slice is strictly read-only.
                return Err(failure("Json 기본값 매핑은 아직 지원하지 않음"));
            } else {
                scalar(&c.ty).ok_or_else(|| failure(&format!("지원하지 않는 컬럼 타입: {}.{} ({})", t.table, c.name, c.ty)))?.into()
            };
            definition.push_str(&format!(
                "    {field}: {ty}{}{};\n",
                if c.nullable { "?" } else { "" },
                if c.default.is_some() && (c.name != pk || fk.is_some()) { " default database" } else { "" }
            ));
            t.columns.insert(field, c.name.clone());
        }
        definition.push_str("  }\n  rows read when false\n}\n");
    }
    spike_v1_fixture::load_str(&definition, spike_v1_fixture::Form::A)
        .map_err(|_| failure("생성 정의가 유효하지 않음; 수동 resource/필드 이름 매핑 필요"))?;
    let cat = snapshot(&tx, source).await.map_err(|_| failure("구조 snapshot 실패"))?;
    tx.commit().await.map_err(|_| failure("introspection 종료 실패"))?;
    Ok(json!({"ok":true,"definition":definition,"mapping":mapping,"structureDigest":digest(&cat),"catalog":cat}))
}

#[allow(clippy::too_many_arguments)]
async fn validate_encrypted_rows(
    db: &impl GenericClient,
    schema: &str,
    table: &str,
    pk_col: &str,
    col: &str,
    res: &str,
    field: &str,
    expected_tag: &str,
) -> Result<(), Value> {
    const BATCH_SIZE: i64 = 500;
    let mut offset: i64 = 0;
    loop {
        let query_str = format!(
            "SELECT {} FROM {}.{} WHERE {} IS NOT NULL ORDER BY {} ASC LIMIT {} OFFSET {}",
            quote(col),
            quote(schema),
            quote(table),
            quote(col),
            quote(pk_col),
            BATCH_SIZE,
            offset
        );
        let rows = db.query(&query_str, &[]).await.map_err(|_| failure("암호화 컬럼 검증 질의 실패"))?;
        let count = rows.len();
        for r in rows {
            let val: String = r.get(0);
            let header = aip_crypto::cell::parse_header(&val).map_err(|_| failure(&format!("암호화 셀 포맷 오류: {res}.{field}")))?;
            if header.tag != expected_tag {
                return Err(failure(&format!("암호화 셀 태그 불일치: {res}.{field}")));
            }
        }
        if (count as i64) < BATCH_SIZE {
            break;
        }
        offset += count as i64;
    }
    Ok(())
}

async fn validate(db: &impl GenericClient, target: &str, facts: &Value, mapping: &Mapping) -> Result<(), Value> {
    if spike_v1_fixture::contract_metadata::has_prospective_storage(facts) {
        return Err(failure("prospective stored scalars do not support external adoption"));
    }
    if !spike_v2_read::external::valid_name(&mapping.schema)
        || mapping.schema == target
        || mapping.tables.len() != facts["resources"].as_object().unwrap().len()
    {
        return Err(failure("원본/인프라 schema는 서로 달라야 하며 모든 resource 매핑이 필요함"));
    }
    let footprint = crate::write_footprint::WriteFootprint::from_facts(facts);
    let mut used = BTreeSet::new();
    for (res, rf) in facts["resources"].as_object().unwrap() {
        let t = mapping.tables.get(res).ok_or_else(|| failure("resource 테이블 매핑 누락"))?;
        if !spike_v2_read::external::valid_name(&t.table) || !used.insert(&t.table) || sqlgen::snake(res).starts_with("aip_") {
            return Err(failure("테이블 매핑 충돌·식별자 오류"));
        }
        let cols = columns(db, &mapping.schema, &t.table).await?;
        if cols.is_empty() || t.columns.len() != rf["fields"].as_object().unwrap().len() {
            return Err(failure("테이블/필드 매핑 누락"));
        }
        let ks = keys(db, &mapping.schema, &t.table).await?;
        let pk = ks.as_array().unwrap().iter().find(|k| k["kind"] == "p").ok_or_else(|| failure("기본키 누락"))?;
        if pk["columns"].as_array().unwrap().len() != 1 || pk["columns"][0] != t.columns.get("id").map(|s| json!(s)).unwrap_or(Value::Null) {
            return Err(failure("매핑 id가 단일 기본키와 다름"));
        }
        let mut mapped = BTreeSet::new();
        for (field, fd) in rf["fields"].as_object().unwrap() {
            let physical = t.columns.get(field).ok_or_else(|| failure("컬럼 매핑 누락"))?;
            if !spike_v2_read::external::valid_name(physical) || !mapped.insert(physical) {
                return Err(failure("컬럼 매핑 중복·식별자 오류"));
            }
            let col = cols.iter().find(|c| &c.name == physical).ok_or_else(|| failure("매핑 컬럼이 없음"))?;
            let ty = fd["ty"].as_str().unwrap();
            let base = ty.trim_end_matches('?');
            let expected = if field == "id" || sqlgen::ref_target(base).is_some() { spike_v2_read::id_wire::id_cast(facts, base) } else { base };
            let ok = if expected == "Json" {
                // Existing opaque read-only Json only; do not adopt SQL json,
                // resource creation (including implicit NULL), field assignments,
                // default-backed writes, or encrypted fields.
                col.ty == "jsonb"
                    && col.default.is_none()
                    && fd["databaseDefault"] != true
                    && fd.get("encrypted").is_none()
                    && !footprint.creates(res)
                    && !footprint.assigns(res, field)
            } else if let Some(decimal) = spike_v2_read::scalar::decimal_type(expected) {
                // A declared Decimal must match the exact physical precision
                // and scale. The existing encrypted-frame path is not expanded.
                fd.get("encrypted").is_none() && pg_decimal_type(&col.ty) == Some(decimal)
            } else {
                match expected {
                    "uuid" => col.ty == "uuid",
                    "bigint" => matches!(col.ty.as_str(), "bigint" | "integer" | "smallint"),
                    _ => scalar(&col.ty) == Some(expected),
                }
            };
            if fd["databaseDefault"] == true && col.default.is_none() {
                return Err(failure("default database 선언에 실제 DB default가 없음"));
            }
            if !ok || col.nullable != ty.ends_with('?') {
                return Err(failure(&format!("타입·nullable 불일치: {res}.{field}")));
            }
            let capacity_problem = match base {
                "Int" => match col.ty.as_str() {
                    "smallint" => crate::physical_domain::integer_problem(fd, 16, false),
                    "integer" => crate::physical_domain::integer_problem(fd, 32, false),
                    "bigint" => crate::physical_domain::integer_problem(fd, 64, false),
                    _ => None,
                },
                // Encrypted physical text holds a frame, not the declared plaintext.
                "Text" if fd.get("encrypted").is_none() => {
                    crate::physical_domain::pg_character_capacity(&col.ty).and_then(|max| crate::physical_domain::text_problem(fd, max))
                }
                _ => None,
            };
            if let Some(problem) = capacity_problem {
                return Err(failure(&format!("{res}.{field}: {problem}")));
            }
            let writes = footprint.assigns(res, field);
            if col.generated && writes {
                return Err(failure(&format!("generated 컬럼에 직접 또는 effect 쓰기를 선언할 수 없음: {res}.{field}")));
            }
            if let Some(target_res) = base.strip_prefix("Ref<").and_then(|x| x.strip_suffix('>')) {
                let other = mapping.tables.get(target_res).ok_or_else(|| failure("참조 resource 매핑 누락"))?;
                let correct = ks.as_array().unwrap().iter().any(|k| {
                    k["kind"] == "f"
                        && k["columns"] == json!([physical])
                        && k["schema"] == mapping.schema
                        && k["table"] == other.table
                        && k["target"] == json!([other.columns.get("id").unwrap()])
                });
                if !correct {
                    return Err(failure("Ref 매핑과 기존 FK가 다름"));
                }
            }
            if let Some(enc) = fd.get("encrypted") {
                let expected_tag = match enc["scope"]["kind"].as_str() {
                    Some("service") => "s",
                    Some("ref") => "r",
                    Some("owner") => "o",
                    _ => return Err(failure("지원하지 않거나 누락된 scope kind")),
                };
                let pk_col = pk["columns"][0].as_str().unwrap();
                validate_encrypted_rows(db, &mapping.schema, &t.table, pk_col, physical, res, field, expected_tag).await?;
            }
        }
        for unique in rf["unique"].as_array().into_iter().flatten() {
            let mut want: Vec<_> = unique.as_array().unwrap().iter().map(|f| t.columns[f.as_str().unwrap()].clone()).collect();
            want.sort();
            let existing = ks.as_array().unwrap().iter().any(|k| {
                if k["kind"] != "u" && k["kind"] != "p" {
                    return false;
                }
                let mut actual: Vec<_> = k["columns"].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_owned()).collect();
                actual.sort();
                actual == want
            });
            if !existing {
                return Err(failure("AIP unique 선언에 대응하는 기존 PK/UNIQUE 제약이 없음; 원본 DBA가 관리해야 함"));
            }
        }
        if rf["invariants"].as_object().is_some_and(|xs| xs.values().any(|x| x["enforcement"]["kind"] == "partialUniqueIndex")) {
            return Err(failure("외부 schema의 AIP 부분 unique index 매핑은 아직 지원하지 않음"));
        }
        if footprint.creates(res) {
            for c in &cols {
                if !mapped.contains(&c.name) && !c.nullable && c.default.is_none() && !c.generated {
                    return Err(failure("생성에 필요한 기존 NOT NULL 컬럼이 매핑되지 않음"));
                }
            }
        }
    }
    Ok(())
}

pub async fn plan_external(url: &str, schema: &str, facts: &Value, mapping: &Mapping, wire: &str) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(12), plan_external_inner(url, schema, facts, mapping, wire))
        .await
        .map_err(|_| err("DB_PLAN_TIMEOUT", "외부 채택 계획 조회 기한 초과"))?
}

async fn plan_external_inner(url: &str, schema: &str, facts: &Value, mapping: &Mapping, wire: &str) -> Result<Value, Value> {
    configure_schema(schema)?;
    wire_label(wire)?;
    validate_facts(facts)?;
    if spike_v1_fixture::contract_metadata::has_prospective_storage(facts) {
        return Err(failure("prospective stored scalars do not support external adoption"));
    }
    let mut db = connect(url).await?;
    let tx = db.transaction().await.map_err(|_| failure("계획 transaction 실패"))?;
    tx.batch_execute(
        "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY; SET LOCAL statement_timeout='10s'; SET LOCAL search_path=pg_catalog",
    )
    .await
    .map_err(|_| failure("계획 snapshot 실패"))?;
    let p = derive_external(&tx, schema, facts, mapping, wire).await?;
    tx.commit().await.map_err(|_| failure("계획 종료 실패"))?;
    Ok(p)
}
async fn derive_external(db: &impl GenericClient, schema: &str, facts: &Value, mapping: &Mapping, wire: &str) -> Result<Value, Value> {
    validate(db, schema, facts, mapping).await?;
    let structure = digest(&snapshot(db, &mapping.schema).await.map_err(|_| failure("원본 구조 조회 실패"))?);
    let storage = json!({"mapping":mapping,"structureDigest":structure,"mode":"external-v1"});
    let mut deployed = facts.clone();
    deployed["externalStorage"] = storage;
    let exists: bool = db
        .query_one("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname=$1)", &[&schema])
        .await
        .map_err(|_| failure("AIP schema 확인 실패"))?
        .get(0);
    let old = if exists { Some(verified_marker(db, schema).await?) } else { None };
    if let Some(old) = &old {
        if old.facts["externalStorage"]["mode"] != "external-v1"
            || old.facts["externalStorage"]["mapping"] != json!(mapping)
            || old.facts["actor"] != facts["actor"]
            || old.facts["actorMode"] != facts["actorMode"]
        {
            return Err(failure("owned schema 또는 다른 매핑·actor를 외부 채택으로 덮을 수 없음"));
        }
        let shapes = |v: &Value| {
            v["resources"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, r)| (name.clone(), json!({"fields":r["fields"],"idKind":r["idKind"]})))
                .collect::<BTreeMap<_, _>>()
        };
        if shapes(&old.facts) != shapes(facts) || old.facts["enums"] != facts["enums"] {
            return Err(failure("외부 resource/컬럼 타입·Id 종류 변경은 새 AIP schema의 매핑 채택이 필요함"));
        }
        let infrastructure = |v: &Value| {
            v["operations"].as_object().map(|ops| {
                ops.iter()
                    .map(|(name, o)| (name.clone(), json!({"kind":o["kind"],"input":o["input"],"output":o["output"],"access":o["access"]})))
                    .collect::<BTreeMap<_, _>>()
            })
        };
        if infrastructure(&old.facts) != infrastructure(facts) {
            return Err(failure("외부 배포의 operation 구조 변경은 새 AIP schema 채택이 필요함"));
        }
        let bound: Option<String> = db
            .query_one(&format!("SELECT runtime_wire FROM {schema}.{META} WHERE singleton"), &[])
            .await
            .map_err(|_| failure("wire 조회 실패"))?
            .get(0);
        if bound.as_deref() != Some(wire) {
            return Err(err("WIRE_MODE_MISMATCH", "외부 배포 wire 변경 거부"));
        }
    }
    let old_digest = old.as_ref().map(|m| m.facts_digest.clone());
    let digest = digest(&json!({"schema":schema,"facts":deployed,"wire":wire,"mode":"external-v1","oldFactsDigest":old_digest}));
    Ok(
        json!({"ok":true,"mode":"external","schema":schema,"sourceSchema":mapping.schema,"facts":deployed,"wire":wire,"digest":digest,"businessDDL":[],"structureDigest":structure,"oldFactsDigest":old_digest,"factsDigest":super::digest(&deployed)}),
    )
}
fn source_lock_order(mapping: &Mapping) -> Result<Vec<&str>, Value> {
    if !spike_v2_read::external::valid_name(&mapping.schema) || mapping.tables.values().any(|t| !spike_v2_read::external::valid_name(&t.table)) {
        return Err(failure("매핑 식별자 오류"));
    }
    let mut names: Vec<_> = mapping.tables.values().map(|t| t.table.as_str()).collect();
    names.sort_unstable();
    names.dedup();
    Ok(names)
}

/// Applies to a fresh AIP schema or a metadata-only policy update; no external table ALTER/CREATE/DROP exists here.
pub async fn adopt_external(url: &str, schema: &str, facts: &Value, mapping: &Mapping, wire: &str, ack: &str) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(25), adopt_external_inner(url, schema, facts, mapping, wire, ack))
        .await
        .map_err(|_| err("MIGRATION_UNSETTLED", "외부 채택 기한 초과; marker와 journal로 커밋 여부 확인 필요"))?
}

async fn adopt_external_inner(url: &str, schema: &str, facts: &Value, mapping: &Mapping, wire: &str, ack: &str) -> Result<Value, Value> {
    configure_schema(schema)?;
    wire_label(wire)?;
    validate_facts(facts)?;
    if spike_v1_fixture::contract_metadata::has_prospective_storage(facts) {
        return Err(failure("prospective stored scalars do not support external adoption"));
    }
    let mut db = connect(url).await?;
    let tx = db.transaction().await.map_err(|_| failure("채택 transaction 실패"))?;
    tx.batch_execute("SET LOCAL statement_timeout='15s'; SET LOCAL lock_timeout='2s'; SET LOCAL search_path=pg_catalog")
        .await
        .map_err(|_| failure("채택 기한 설정 실패"))?;
    tx.execute("SELECT pg_advisory_xact_lock(1095323725,hashtext($1))", &[&schema]).await.map_err(|_| failure("채택 잠금 실패"))?;
    // ACCESS SHARE keeps source DDL from changing between validation and the view snapshot.
    // Lock physical names once in stable order, not logical resource declaration order.
    for table in source_lock_order(mapping)? {
        tx.batch_execute(&format!("LOCK TABLE {}.{} IN ACCESS SHARE MODE", quote(&mapping.schema), quote(table)))
            .await
            .map_err(|_| failure("기존 테이블 snapshot 잠금 실패"))?;
    }
    let p = derive_external(&tx, schema, facts, mapping, wire).await?;
    let exists: bool = tx
        .query_one("SELECT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname=$1)", &[&schema])
        .await
        .map_err(|_| failure("인프라 schema 확인 실패"))?
        .get(0);
    let deployed = &p["facts"];
    let (ddl, ddl_digest) = creation(schema, deployed)?;
    if exists {
        let old = verified_marker(&tx, schema).await?;
        let prior: String = tx
            .query_one(&format!("SELECT plan_digest FROM {schema}.{JOURNAL} ORDER BY id DESC LIMIT 1"), &[])
            .await
            .map_err(|_| failure("채택 journal 조회 실패"))?
            .get(0);
        if prior == ack && old.facts == *deployed {
            tx.commit().await.map_err(|_| failure("채택 재조회 종료 실패"))?;
            return Ok(json!({"ok":true,"schema":schema,"alreadyApplied":true,"digest":ack}));
        }
        if p["digest"] != ack {
            return Err(err("PLAN_CHANGED", "이전 배포·원본 구조·정의·매핑·wire가 계획 뒤 바뀜"));
        }
        let facts_digest = digest(deployed);
        tx.execute(
            &format!("UPDATE {schema}.{META} SET facts=$1,facts_digest=$2,ddl_digest=$3 WHERE singleton"),
            &[deployed, &facts_digest, &ddl_digest],
        )
        .await
        .map_err(|_| failure("외부 정책 metadata 갱신 실패"))?;
        tx.execute(
            &format!("INSERT INTO {schema}.{JOURNAL}(plan_digest,old_digest,new_digest,steps,approval) VALUES($1,$2,$3,$4,$1)"),
            &[&ack, &old.facts_digest, &facts_digest, &json!({"mode":"external-policy","businessDDL":[]})],
        )
        .await
        .map_err(|_| failure("외부 정책 journal 기록 실패"))?;
        tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "외부 정책 배포 커밋 결과 불명; 같은 plan으로 재조회"))?;
        return Ok(json!({"ok":true,"schema":schema,"digest":ack,"factsDigest":facts_digest,"businessDDL":[],"policyUpdated":true}));
    }
    if p["digest"] != ack {
        return Err(err("PLAN_CHANGED", "원본 구조·정의·매핑·wire가 계획 뒤 바뀜"));
    }
    for statement in ddl.iter().filter(|s| s.starts_with("CREATE SCHEMA ") || s.starts_with(&format!("CREATE TABLE {schema}.aip_"))) {
        tx.batch_execute(statement).await.map_err(|_| failure("AIP 인프라 생성 실패"))?;
    }
    for (res, t) in &mapping.tables {
        let fields = deployed["resources"][res]["fields"].as_object().unwrap();
        let mut pairs = Vec::new();
        for field in fields.keys() {
            pairs.push(format!("{} AS {}", quote(&t.columns[field]), quote(&sqlgen::column(deployed, res, field).unwrap())));
        }
        pairs.push("xmin".into());
        tx.batch_execute(&format!(
            "CREATE VIEW {schema}.{} WITH (security_invoker=true) AS SELECT {} FROM {}.{}",
            sqlgen::snake(res),
            pairs.join(","),
            quote(&mapping.schema),
            quote(&t.table)
        ))
        .await
        .map_err(|_| failure("테이블/컬럼 매핑 view 생성 실패(PG15 이상·원본 SELECT 권한 필요)"))?;
    }
    tx.batch_execute(&metadata_sql(schema, deployed)?).await.map_err(|_| failure("AIP 신원 metadata 생성 실패"))?;
    let structure = structure(&tx, schema).await?;
    let facts_digest = digest(deployed);
    tx.execute(&format!("INSERT INTO {schema}.{META}(singleton,facts,facts_digest,ddl_digest,structure_digest,generator_version,runtime_wire) VALUES(true,$1,$2,$3,$4,$5,$6)"),&[deployed,&facts_digest,&ddl_digest,&structure,&VERSION,&wire]).await.map_err(|_|failure("채택 marker 기록 실패"))?;
    tx.execute(
        &format!("INSERT INTO {schema}.{JOURNAL}(plan_digest,new_digest,steps,approval) VALUES($1,$2,$3,$1)"),
        &[&ack, &facts_digest, &json!({"mode":"external","businessDDL":[]})],
    )
    .await
    .map_err(|_| failure("채택 journal 기록 실패"))?;
    tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "외부 채택 커밋 결과 불명; marker 조회 필요"))?;
    Ok(json!({"ok":true,"schema":schema,"sourceSchema":mapping.schema,"digest":ack,"factsDigest":facts_digest,"businessDDL":[]}))
}
/// Load the saved baseline, never re-baseline drift at serve time.
pub async fn deployment_facts(url: &str, schema: &str, facts: &Value, mapping: &Mapping) -> Result<Value, Value> {
    configure_schema(schema)?;
    validate_facts(facts)?;
    let db = connect(url).await?;
    let row =
        db.query_one(&format!("SELECT facts FROM {schema}.{META} WHERE singleton"), &[]).await.map_err(|_| failure("외부 채택 marker가 없음"))?;
    let deployed: Value = row.get(0);
    let mut logical = deployed.clone();
    logical.as_object_mut().unwrap().remove("externalStorage");
    if logical != *facts || deployed["externalStorage"]["mapping"] != json!(mapping) {
        return Err(err("WIRE.SCHEMA_MISMATCH", "채택된 정의·매핑과 다름"));
    }
    Ok(deployed)
}

#[cfg(test)]
mod lock_order_tests {
    use super::*;

    #[test]
    fn only_physical_jsonb_maps_to_existing_opaque_json() {
        assert_eq!(scalar("jsonb"), Some("Json"));
        assert_eq!(scalar("json"), None);
        assert_eq!(scalar("text"), Some("Text"));
        assert_eq!(scalar("jsonb[]"), None);
    }

    #[test]
    fn bounded_postgres_numeric_uses_the_exact_canonical_decimal_domain() {
        for (physical, expected) in [
            ("numeric(1,0)", Some((1, 0))),
            ("numeric(6,2)", Some((6, 2))),
            ("numeric(38,38)", Some((38, 38))),
            ("numeric(38,0)", Some((38, 0))),
            ("numeric", None),
            ("numeric(6,-2)", None),
            ("numeric(2,3)", None),
            ("numeric(39,2)", None),
            ("numeric(0,0)", None),
            ("numeric(06,2)", None),
            ("numeric(6,02)", None),
            ("numeric(6, 2)", None),
            ("double precision", None),
            ("money", None),
            ("text", None),
        ] {
            assert_eq!(pg_decimal_type(physical), expected, "{physical}");
        }
    }

    #[test]
    fn source_locks_are_sorted_by_physical_name_and_deduplicated() {
        let mut mapping: Mapping = serde_json::from_value(json!({
            "schema": "business",
            "tables": {
                "A": {"table": "z_table", "columns": {}},
                "B": {"table": "a_table", "columns": {}},
                "C": {"table": "z_table", "columns": {}}
            }
        }))
        .expect("valid mapping fixture");
        assert_eq!(source_lock_order(&mapping).expect("valid lock order"), ["a_table", "z_table"]);
        mapping.tables.get_mut("B").expect("fixture table B").table = String::new();
        assert!(source_lock_order(&mapping).is_err());
    }
}
