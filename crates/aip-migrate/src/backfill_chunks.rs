//! Explicit, operator-only PostgreSQL backfill of an existing nullable scalar.
//! One transaction per chunk; independent, private progress namespace. Never changes
//! the managed deployment marker or journal or weakens the existing runtime fence.
use super::*;

const MAX_ROWS: i64 = 1000;
const FORMAT: &str = "pg-owned-null-int-backfill-v1";
const SAFE_INT: i64 = 9_007_199_254_740_991;

#[derive(Clone, Debug)]
pub struct Request {
    pub resource: String,
    pub field: String,
    pub value: i64,
    pub max_rows: i64,
}

fn unsupported() -> Value {
    err(
        "BACKFILL_UNSUPPORTED",
        "v1 supports only an existing owned nullable Int with a stable bigint primary key and no dependent policy or constraint",
    )
}

fn mentions(value: &Value, field: &str) -> bool {
    match value {
        Value::String(s) => s.split('.').any(|part| part == field),
        Value::Array(a) => a.iter().any(|v| mentions(v, field)),
        Value::Object(o) => o.iter().any(|(k, v)| k == field || mentions(v, field)),
        _ => false,
    }
}

fn validate_request(facts: &Value, request: &Request) -> Result<(String, String), Value> {
    validate_facts(facts)?;
    if !valid_ident(&request.resource)
        || !valid_ident(&request.field)
        || request.field == "id"
        || !(1..=MAX_ROWS).contains(&request.max_rows)
        || !(-SAFE_INT..=SAFE_INT).contains(&request.value)
    {
        return Err(err("BAD_BACKFILL", "resource/field identifier, Int value or chunk bound is invalid"));
    }
    if !facts["externalStorage"].is_null() {
        return Err(unsupported());
    }
    let resource = &facts["resources"][&request.resource];
    let field = &resource["fields"][&request.field];
    if resource["fields"]["id"]["ty"] != format!("Id<{}>", request.resource)
        || !resource["idKind"].is_null()
        || field["ty"] != "Int?"
        || !field["encrypted"].is_null()
        || field["databaseDefault"] == true
        || !field["range"].is_null()
        || !resource["invariants"].as_object().is_some_and(|m| m.is_empty())
        || mentions(&resource["unique"], &request.field)
    {
        return Err(unsupported());
    }
    // This is an operator backfill, not a transition. Calls in resource
    // policies resolve named predicates/accesses and limits in top-level facts;
    // sameScope is part of exposeApply, and aggregates can depend on field
    // values as well. Conservatively scan every non-field policy/capability
    // member and all non-identity top-level facts, not just local predicates.
    // A plain exposeRead capability does not itself decide row visibility.
    for (_, r) in facts["resources"].as_object().into_iter().flatten() {
        for (name, value) in r.as_object().into_iter().flatten() {
            if !matches!(name.as_str(), "fields" | "idKind" | "exposeRead") && mentions(value, &request.field) {
                return Err(unsupported());
            }
        }
    }
    for (name, value) in facts.as_object().into_iter().flatten() {
        if !matches!(name.as_str(), "resources" | "actor" | "actorMode" | "enums" | "externalStorage") && mentions(value, &request.field) {
            return Err(unsupported());
        }
    }
    let table = sqlgen::snake(&request.resource);
    let column = sqlgen::snake(&request.field);
    if !valid_ident(&table) || !valid_ident(&column) {
        return Err(unsupported());
    }
    Ok((table, column))
}

fn key_valid(key: &str) -> bool {
    !key.is_empty() && key.len() <= 128 && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

fn digest_valid(digest: &str) -> bool {
    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn bad_sidecar() -> Value {
    err("BACKFILL_METADATA_MISMATCH", "private backfill namespace is occupied or its ownership, identity, catalog or binding changed")
}

fn sidecar_name(deployment: &Value) -> String {
    // Namespace includes the actual database/schema OIDs and owner; a recreated
    // deployment can never silently assume an earlier deployment's receipts.
    format!("aip_backfill_{}", &digest(deployment)[..48])
}

fn sidecar_ddl(name: &str) -> Vec<String> {
    vec![
        format!("CREATE SCHEMA {name} AUTHORIZATION CURRENT_USER"),
        format!("REVOKE ALL ON SCHEMA {name} FROM PUBLIC"),
        format!(
            "CREATE TABLE {name}.binding(id boolean NOT NULL CONSTRAINT binding_pk PRIMARY KEY, deployment jsonb NOT NULL, identity jsonb NOT NULL, catalog_digest text NOT NULL, generation text NOT NULL)"
        ),
        format!(
            "CREATE TABLE {name}.jobs(digest text NOT NULL CONSTRAINT jobs_pk PRIMARY KEY, descriptor jsonb NOT NULL, updated_rows bigint NOT NULL)"
        ),
        format!(
            "CREATE TABLE {name}.receipts(plan_digest text NOT NULL CONSTRAINT receipts_job_fk REFERENCES {name}.jobs(digest), step_key text NOT NULL, request_digest text NOT NULL, result jsonb NOT NULL, CONSTRAINT receipts_pk PRIMARY KEY(plan_digest,step_key))"
        ),
        format!("REVOKE ALL ON ALL TABLES IN SCHEMA {name} FROM PUBLIC"),
    ]
}

async fn deployment_identity(db: &impl GenericClient, schema: &str) -> Result<Value, Value> {
    let row = db.query_opt(
        "SELECT jsonb_build_object('database',d.datname,'databaseOid',d.oid::text,'schema',n.nspname,'schemaOid',n.oid::text,'ownerOid',n.nspowner::text)
         FROM pg_database d CROSS JOIN pg_namespace n WHERE d.datname=current_database() AND n.nspname=$1 AND n.nspowner=current_user::regrole::oid",
        &[&schema],
    ).await.map_err(|_| err("DB_BACKFILL", "deployment identity unavailable"))?
        .ok_or_else(|| err("BACKFILL_OWNER_REQUIRED", "migration schema owner is required"))?;
    Ok(row.get(0))
}

async fn sidecar_exists(db: &impl GenericClient, name: &str) -> Result<bool, Value> {
    db.query_one("SELECT EXISTS(SELECT 1 FROM pg_namespace WHERE nspname=$1)", &[&name]).await.map(|r| r.get(0)).map_err(|_| bad_sidecar())
}

// An occupied arbitrary schema is never adopted. Verify the known layout without
// trusting its own binding row first; then verify exact recorded catalog and OIDs.
fn canonical_layout(value: &Value, name: &str) -> bool {
    let Some(relations) = value["relations"].as_array() else { return false };
    let expected: &[(&str, &[(&str, &str)])] = &[
        ("binding", &[("id", "boolean"), ("deployment", "jsonb"), ("identity", "jsonb"), ("catalog_digest", "text"), ("generation", "text")]),
        ("jobs", &[("digest", "text"), ("descriptor", "jsonb"), ("updated_rows", "bigint")]),
        ("receipts", &[("plan_digest", "text"), ("step_key", "text"), ("request_digest", "text"), ("result", "jsonb")]),
    ];
    if relations.len() != expected.len()
        || !relations.iter().zip(expected).all(|(r, (table, columns))| {
            r[0] == *table
                && r[1] == "r"
                && r[2] == "p"
                && r[3] == false
                && r[4] == false
                && r[5].as_array().is_some_and(|c| {
                    c.len() == columns.len()
                        && c.iter().zip(columns.iter()).enumerate().all(|(i, (v, (col, ty)))| {
                            v[0] == *col && v[1] == i + 1 && v[2] == *ty && v[3] == true && v[4].is_null() && v[5] == "" && v[6] == ""
                        })
                })
        })
    {
        return false;
    }
    let fk = format!("FOREIGN KEY (plan_digest) REFERENCES {name}.jobs(digest)");
    let constraints = [
        ("binding", "binding_pk", "p", "PRIMARY KEY (id)"),
        ("jobs", "jobs_pk", "p", "PRIMARY KEY (digest)"),
        ("receipts", "receipts_job_fk", "f", fk.as_str()),
        ("receipts", "receipts_pk", "p", "PRIMARY KEY (plan_digest, step_key)"),
    ];
    if !value["constraints"].as_array().is_some_and(|c| {
        c.len() == constraints.len()
            && c.iter().zip(constraints).all(|(v, (table, cname, kind, definition))| {
                v[0] == table && v[1] == cname && v[2] == kind && v[3] == false && v[4] == false && v[5] == true && v[7] == definition
            })
    }) {
        return false;
    }
    // FK enforcement creates exactly the expected internal triggers, which the
    // shared catalog excludes. No user triggers, rules, functions or RLS.
    if !["sequences", "triggers", "rules", "policies", "inheritance", "functions"].iter().all(|k| value[*k].as_array().is_some_and(|a| a.is_empty()))
    {
        return false;
    }
    let indexes = [("binding", "binding_pk", "id"), ("jobs", "jobs_pk", "digest"), ("receipts", "receipts_pk", "plan_digest, step_key")];
    value["indexes"].as_array().is_some_and(|a| {
        a.len() == indexes.len()
            && a.iter().zip(indexes).all(|(v, (table, index, cols))| {
                v[0] == table
                    && v[1] == index
                    && v[2] == format!("CREATE UNIQUE INDEX {index} ON {name}.{table} USING btree ({cols})")
                    && v[3] == true
                    && v[4] == true
                    && v[5] == false
                    && v[6] == true
                    && v[7] == true
                    && v[8] == true
                    && v[9] == true
            })
    })
}

async fn sidecar_identity(db: &impl GenericClient, name: &str) -> Result<Value, Value> {
    let row = db
        .query_opt(
            "SELECT jsonb_build_object('schemaOid',n.oid::text,'ownerOid',n.nspowner::text,'relations',
         (SELECT jsonb_agg(jsonb_build_array(c.relname,c.oid::text) ORDER BY c.relname) FROM pg_class c WHERE c.relnamespace=n.oid))
         FROM pg_namespace n WHERE n.nspname=$1 AND n.nspowner=current_user::regrole::oid
         AND NOT EXISTS(SELECT 1 FROM aclexplode(COALESCE(n.nspacl,acldefault('n',n.nspowner))) a WHERE a.grantee<>n.nspowner)
         AND NOT EXISTS(SELECT 1 FROM pg_class c WHERE c.relnamespace=n.oid AND
             (c.relowner<>n.nspowner OR c.relkind NOT IN ('r','i') OR
              (c.relkind='r' AND EXISTS(SELECT 1 FROM aclexplode(COALESCE(c.relacl,acldefault('r',c.relowner))) a WHERE a.grantee<>c.relowner)) OR
              EXISTS(SELECT 1 FROM pg_attribute f, LATERAL aclexplode(f.attacl) a WHERE f.attrelid=c.oid AND a.grantee<>c.relowner)))
         AND (SELECT count(*) FROM pg_class c WHERE c.relnamespace=n.oid)=6
         AND NOT EXISTS(SELECT 1 FROM pg_type t WHERE t.typnamespace=n.oid AND t.typrelid=0
             AND NOT EXISTS(SELECT 1 FROM pg_type r JOIN pg_class c ON c.oid=r.typrelid WHERE c.relnamespace=n.oid AND r.typarray=t.oid))",
            &[&name],
        )
        .await
        .map_err(|_| bad_sidecar())?
        .ok_or_else(bad_sidecar)?;
    Ok(row.get(0))
}

async fn sidecar_fingerprint(db: &impl GenericClient, name: &str) -> Result<(Value, String), Value> {
    let identity = sidecar_identity(db, name).await?;
    let value = catalog(db, name).await.map_err(|_| bad_sidecar())?;
    if !canonical_layout(&value, name) {
        return Err(bad_sidecar());
    }
    Ok((identity, digest(&json!({"format":"prototype-catalog-v1","catalog":value}))))
}

fn valid_generation(generation: &str) -> bool {
    generation.len() == 36
        && generation.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'4',
            19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
            _ => b.is_ascii_digit() || (b'a'..=b'f').contains(&b),
        })
}

async fn verify_sidecar(db: &impl GenericClient, name: &str, deployment: &Value) -> Result<Value, Value> {
    let (identity, structure_digest) = sidecar_fingerprint(db, name).await?;
    let rows = db
        .query(&format!("SELECT id,deployment,identity,catalog_digest,generation FROM {name}.binding LIMIT 2"), &[])
        .await
        .map_err(|_| bad_sidecar())?;
    if rows.len() != 1
        || !rows[0].try_get::<_, bool>(0).map_err(|_| bad_sidecar())?
        || rows[0].try_get::<_, Value>(1).map_err(|_| bad_sidecar())? != *deployment
        || rows[0].try_get::<_, Value>(2).map_err(|_| bad_sidecar())? != identity
        || rows[0].try_get::<_, String>(3).map_err(|_| bad_sidecar())? != structure_digest
    {
        return Err(bad_sidecar());
    }
    let generation = rows[0].try_get::<_, String>(4).map_err(|_| bad_sidecar())?;
    if !valid_generation(&generation) {
        return Err(bad_sidecar());
    }
    Ok(json!({"identity":identity,"generation":generation,"structureDigest":structure_digest}))
}

async fn private_layout_lock(db: &impl GenericClient, name: &str) -> Result<(), Value> {
    // Prevent sidecar replacement between verification and durable receipt.
    db.batch_execute(&format!("LOCK TABLE {name}.binding,{name}.jobs,{name}.receipts IN ACCESS SHARE MODE")).await.map_err(|_| bad_sidecar())
}

async fn provision(db: &impl GenericClient, name: &str, deployment: &Value) -> Result<Value, Value> {
    for sql in sidecar_ddl(name) {
        db.batch_execute(&sql)
            .await
            .map_err(|_| err("BACKFILL_PROVISION_FAILED", "approved progress metadata creation failed; transaction rolled back"))?;
    }
    let (identity, structure_digest) = sidecar_fingerprint(db, name).await?;
    db.execute(
        &format!(
            "INSERT INTO {name}.binding(id,deployment,identity,catalog_digest,generation) VALUES(true,$1,$2,$3,pg_catalog.gen_random_uuid()::text)"
        ),
        &[deployment, &identity, &structure_digest],
    )
    .await
    .map_err(|_| bad_sidecar())?;
    verify_sidecar(db, name, deployment).await
}

async fn target_identity(db: &impl GenericClient, schema: &str, table: &str, column: &str) -> Result<Value, Value> {
    let row = db.query_opt(
        "SELECT jsonb_build_object('tableOid',c.oid::text,'columnNumber',a.attnum,'pkColumnNumber',i.attnum)
         FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace
         JOIN pg_attribute a ON a.attrelid=c.oid AND a.attname=$3 AND a.attnum>0 AND NOT a.attisdropped
         JOIN pg_attribute i ON i.attrelid=c.oid AND i.attname='id' AND i.attnum>0 AND NOT i.attisdropped
         WHERE n.nspname=$1 AND c.relname=$2 AND c.relkind='r' AND c.relpersistence='p' AND c.relowner=current_user::regrole::oid
         AND NOT c.relrowsecurity AND NOT c.relforcerowsecurity AND NOT c.relispartition
         AND a.atttypid='int8'::regtype AND NOT a.attnotnull AND NOT a.atthasdef AND a.attgenerated='' AND a.attidentity=''
         AND i.atttypid='int8'::regtype AND i.attnotnull
         AND EXISTS(SELECT 1 FROM pg_constraint k WHERE k.conrelid=c.oid AND k.contype='p' AND k.conkey=ARRAY[i.attnum] AND k.convalidated AND NOT k.condeferrable)
         AND NOT EXISTS(SELECT 1 FROM pg_constraint k WHERE k.conrelid=c.oid AND a.attnum=ANY(k.conkey))
         AND NOT EXISTS(SELECT 1 FROM pg_index x WHERE x.indrelid=c.oid AND NOT x.indisprimary AND (x.indisunique OR x.indexprs IS NOT NULL OR x.indpred IS NOT NULL))
         AND NOT EXISTS(SELECT 1 FROM pg_trigger t WHERE t.tgrelid=c.oid AND NOT t.tgisinternal)
         AND NOT EXISTS(SELECT 1 FROM pg_rewrite r WHERE r.ev_class=c.oid)
         AND NOT EXISTS(SELECT 1 FROM pg_inherits h WHERE h.inhrelid=c.oid OR h.inhparent=c.oid)",
        &[&schema,&table,&column],
    ).await.map_err(|_| err("DB_BACKFILL", "target catalog inspection failed"))?.ok_or_else(unsupported)?;
    Ok(row.get(0))
}

async fn latest_journal(db: &impl GenericClient, schema: &str) -> Result<Value, Value> {
    let row = db.query_one(&format!("SELECT jsonb_build_object('id',id::text,'planDigest',plan_digest,'oldDigest',old_digest,'newDigest',new_digest,'steps',steps,'approval',approval,'appliedEpoch',extract(epoch FROM applied_at)::text) FROM {schema}.{JOURNAL} ORDER BY id DESC LIMIT 1"), &[])
        .await.map_err(|_| err("DB_BACKFILL", "latest migration journal unavailable"))?;
    let value: Value = row.get(0);
    // The complete journal row is bound by digest; plan output never needs to
    // repeat SQL from earlier migrations.
    Ok(json!({"id":value["id"],"digest":digest(&value)}))
}

async fn current_wire(db: &impl GenericClient, schema: &str) -> Result<Value, Value> {
    let row = db
        .query_one(&format!("SELECT runtime_wire FROM {schema}.{META} WHERE singleton=true"), &[])
        .await
        .map_err(|_| err("DB_BACKFILL", "runtime wire marker unavailable"))?;
    Ok(json!(row.get::<_, Option<String>>(0)))
}

async fn descriptor_current(db: &impl GenericClient, schema: &str, desc: &Value, marker: &Marker) -> Result<bool, Value> {
    Ok(desc["factsDigest"] == marker.facts_digest
        && desc["ddlDigest"] == marker.ddl_digest
        && desc["structureDigest"] == marker.structure_digest
        && desc["runtimeWire"] == current_wire(db, schema).await?
        && desc["journal"] == latest_journal(db, schema).await?)
}

async fn lock_migration(db: &impl GenericClient, schema: &str, exclusive: bool) -> Result<(), Value> {
    // Metadata provisioning and new-job publication take the same exclusive
    // migration key. Chunks take the shared key like ordinary runtime requests:
    // no concurrent migration can publish, but compatible requests may continue.
    let sql = if exclusive {
        "SELECT pg_advisory_xact_lock(1095323725, hashtext($1))"
    } else {
        "SELECT pg_advisory_xact_lock_shared(1095323725, hashtext($1))"
    };
    db.execute(sql, &[&schema]).await.map_err(|_| err("DB_LOCK", "backfill migration lock timed out"))?;
    // Compatible with raw concurrent DML. Keep the verified metadata identities
    // stable during work; no ACCESS EXCLUSIVE lock of all managed relations.
    db.batch_execute(&format!("LOCK TABLE {schema}.{META},{schema}.{JOURNAL} IN ACCESS SHARE MODE"))
        .await
        .map_err(|_| err("DB_LOCK", "backfill metadata lock failed"))
}

async fn lock_target(db: &impl GenericClient, schema: &str, table: &str) -> Result<(), Value> {
    // Protect the target from concurrent structural/index changes, including
    // CREATE INDEX CONCURRENTLY, without blocking ordinary RowExclusive writes.
    db.batch_execute(&format!("LOCK TABLE {schema}.{} IN SHARE UPDATE EXCLUSIVE MODE", quote_ident(table)))
        .await
        .map_err(|_| err("DB_LOCK", "backfill target lock timed out"))
}

async fn verified_definition(db: &impl GenericClient, schema: &str, facts: &Value) -> Result<Marker, Value> {
    let marker = verified_marker(db, schema).await?;
    if marker.facts != *facts || marker.facts_digest != digest(facts) || !marker.facts["externalStorage"].is_null() {
        return Err(err("PLAN_CHANGED", "current compiled definition does not match verified owned deployment"));
    }
    Ok(marker)
}

async fn descriptor(db: &impl GenericClient, schema: &str, facts: &Value, request: &Request) -> Result<Value, Value> {
    let (table, column) = validate_request(facts, request)?;
    let marker = verified_definition(db, schema, facts).await?;
    let deployment = deployment_identity(db, schema).await?;
    let name = sidecar_name(&deployment);
    let target = target_identity(db, schema, &table, &column).await?;
    Ok(json!({
        "format":FORMAT, "deployment":deployment, "factsDigest":marker.facts_digest, "ddlDigest":marker.ddl_digest,
        "structureDigest":marker.structure_digest, "runtimeWire":current_wire(db,schema).await?, "journal":latest_journal(db,schema).await?,
        "target":target, "resource":request.resource, "field":request.field, "table":table, "column":column,
        "scalar":"Int?", "value":request.value, "maxRows":request.max_rows, "progressSchema":name,
        "approvedInfrastructureDdl":sidecar_ddl(&name),
    }))
}

// Infrastructure permission never implies execution approval. A generated
// sidecar's immutable identity and random, persisted generation bind the second
// read-only review. Losing/dropping this metadata cannot recreate the old job.
fn provision_descriptor(base: &Value) -> Value {
    let mut desc = base.clone();
    desc["phase"] = json!("provision");
    desc
}

fn execution_descriptor(base: &Value, progress: &Value) -> Value {
    let mut desc = base.clone();
    desc["phase"] = json!("execution");
    desc["progressBinding"] = progress.clone();
    desc["provisionDigest"] = json!(digest(&provision_descriptor(base)));
    desc
}

fn same_phase_conflict() -> Value {
    err(
        "BACKFILL_PLAN_CONFLICT",
        "another immutable backfill job exists for this deployment journal; finish the reviewed phase before selecting a different plan",
    )
}

async fn reject_other_job(db: &impl GenericClient, name: &str, desc: &Value, ack: &str) -> Result<(), Value> {
    let conflict: bool = db
        .query_one(&format!("SELECT EXISTS(SELECT 1 FROM {name}.jobs WHERE descriptor->'journal'=$1 AND digest<>$2)"), &[&desc["journal"], &ack])
        .await
        .map_err(|_| bad_sidecar())?
        .get(0);
    if conflict { Err(same_phase_conflict()) } else { Ok(()) }
}

async fn load_job(db: &impl GenericClient, name: &str, ack: &str, progress: &Value, for_update: bool) -> Result<(Value, i64), Value> {
    // Shared migration locks let runtime writers through. Serialize same-job
    // worker counters and deduplication using its exact durable progress row.
    let lock = if for_update { " FOR UPDATE" } else { "" };
    let row = db
        .query_opt(&format!("SELECT descriptor,updated_rows FROM {name}.jobs WHERE digest=$1{lock}"), &[&ack])
        .await
        .map_err(|_| bad_sidecar())?
        .ok_or_else(|| err("BACKFILL_NOT_STARTED", "approved backfill job has not been started"))?;
    let desc: Value = row.get(0);
    let updated: i64 = row.get(1);
    if digest(&desc) != ack
        || desc["format"] != FORMAT
        || desc["phase"] != "execution"
        || desc["progressSchema"] != name
        || desc["progressBinding"] != *progress
        || updated < 0
    {
        return Err(bad_sidecar());
    }
    Ok((desc, updated))
}

fn request_from(desc: &Value) -> Result<Request, Value> {
    Ok(Request {
        resource: desc["resource"].as_str().ok_or_else(bad_sidecar)?.to_owned(),
        field: desc["field"].as_str().ok_or_else(bad_sidecar)?.to_owned(),
        value: desc["value"].as_i64().ok_or_else(bad_sidecar)?,
        max_rows: desc["maxRows"].as_i64().ok_or_else(bad_sidecar)?,
    })
}

fn step_request_digest(ack: &str, key: &str, max_rows: i64) -> String {
    digest(&json!({"format":FORMAT,"digest":ack,"stepKey":key,"maxRows":max_rows}))
}

async fn receipt(db: &impl GenericClient, name: &str, ack: &str, key: &str) -> Result<Option<(String, Value)>, Value> {
    let row = db
        .query_opt(&format!("SELECT request_digest,result FROM {name}.receipts WHERE plan_digest=$1 AND step_key=$2"), &[&ack, &key])
        .await
        .map_err(|_| bad_sidecar())?;
    let Some(row) = row else { return Ok(None) };
    let request_digest: String = row.get(0);
    let result: Value = row.get(1);
    let max_rows = result["maxRows"].as_i64().ok_or_else(bad_sidecar)?;
    let updated_rows = result["updatedRows"].as_i64().ok_or_else(bad_sidecar)?;
    let total_text = result["totalUpdatedRows"].as_str().ok_or_else(bad_sidecar)?;
    let total = total_text.parse::<i64>().map_err(|_| bad_sidecar())?;
    let canonical_total = total.to_string();
    if result.as_object().is_none_or(|o| o.len() != 8)
        || result["digest"] != ack
        || result["stepKey"] != key
        || result["ok"] != true
        || result["completionCertified"] != false
        || !(1..=MAX_ROWS).contains(&max_rows)
        || !(0..=max_rows).contains(&updated_rows)
        || total < updated_rows
        || total_text != canonical_total.as_str()
        || (if updated_rows == max_rows { !result["remainingNullsObserved"].is_null() } else { !result["remainingNullsObserved"].is_boolean() })
        || step_request_digest(ack, key, max_rows) != request_digest
    {
        return Err(bad_sidecar());
    }
    Ok(Some((request_digest, result)))
}

async fn snapshot(db: &impl GenericClient) -> Result<(), Value> {
    db.batch_execute("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY; SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='8s'; SET LOCAL search_path=pg_catalog").await.map_err(|_| err("DB_BACKFILL","backfill snapshot setup failed"))
}

async fn bounded_write(db: &impl GenericClient) -> Result<(), Value> {
    // Owner/deployment checks and advisory/row locks require fresh post-wait state.
    // Keep the read-only planning/status snapshot distinct from this write lane.
    db.batch_execute("SET TRANSACTION ISOLATION LEVEL READ COMMITTED; SET LOCAL lock_timeout='2s'; SET LOCAL statement_timeout='5s'; SET LOCAL search_path=pg_catalog")
        .await
        .map_err(|_| err("DB_BACKFILL", "backfill transaction setup failed"))
}

/// SEC-11: records an operator maintenance write in the business audit table inside the transaction that makes it. A deployment
/// without the audit table (no server ever started on it) is not audited; a table without the operator columns refuses the write.
async fn audit_operator(
    tx: &tokio_postgres::Transaction<'_>,
    schema: &str,
    resource: &str,
    transition: &str,
    key: &str,
    detail: Value,
) -> Result<(), Value> {
    let trace = aip_execution::operator_audit::command_trace();
    aip_execution::operator_audit::record(tx, schema, resource, transition, Some(key), &detail, trace.trace_id())
        .await
        .map(|_| ())
        .map_err(|why| err("AUDIT_FAILED", &format!("operator audit row could not be recorded; transaction rolled back: {why}")))
}

pub async fn plan(db_url: &str, schema: &str, facts: &Value, request: &Request) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(12), plan_inner(db_url, schema, facts, request))
        .await
        .map_err(|_| err("DB_PLAN_TIMEOUT", "backfill planning timed out"))?
}

async fn plan_inner(db_url: &str, schema: &str, facts: &Value, request: &Request) -> Result<Value, Value> {
    configure_schema(schema)?;
    let mut db = connect(db_url).await?;
    let tx = db.transaction().await.map_err(|_| err("DB_BACKFILL", "backfill snapshot could not start"))?;
    snapshot(&tx).await?;
    let base = descriptor(&tx, schema, facts, request).await?;
    let name = base["progressSchema"].as_str().ok_or_else(bad_sidecar)?;
    let exists = sidecar_exists(&tx, name).await?;
    let desc = if exists {
        let progress = verify_sidecar(&tx, name, &base["deployment"]).await?;
        let desc = execution_descriptor(&base, &progress);
        reject_other_job(&tx, name, &desc, &digest(&desc)).await?;
        desc
    } else {
        provision_descriptor(&base)
    };
    let ack = digest(&desc);
    tx.commit().await.map_err(|_| err("DB_BACKFILL", "backfill snapshot could not end"))?;
    Ok(json!({"ok":true,"phase":desc["phase"],"digest":ack,"descriptor":desc,"requiresProvision":!exists,"completionCertified":false}))
}

pub async fn start(db_url: &str, schema: &str, facts: &Value, request: &Request, ack: &str) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(20), start_inner(db_url, schema, facts, request, ack))
        .await
        .map_err(|_| err("BACKFILL_UNSETTLED", "start timed out; inspect status and replay the same approval"))?
}

async fn start_inner(db_url: &str, schema: &str, facts: &Value, request: &Request, ack: &str) -> Result<Value, Value> {
    configure_schema(schema)?;
    let (table, _) = validate_request(facts, request)?;
    if !digest_valid(ack) {
        return Err(err("PLAN_CHANGED", "invalid approved backfill digest"));
    }
    let mut db = connect(db_url).await?;
    let tx = db.transaction().await.map_err(|_| err("DB_BACKFILL", "backfill start transaction could not begin"))?;
    bounded_write(&tx).await?;
    deployment_identity(&tx, schema).await?; // refuse non-owner before taking migration/target locks
    lock_migration(&tx, schema, true).await?;
    lock_target(&tx, schema, &table).await?;
    let base = descriptor(&tx, schema, facts, request).await?;
    let name = base["progressSchema"].as_str().ok_or_else(bad_sidecar)?;
    let exists = sidecar_exists(&tx, name).await?;
    // Bootstrap is only infrastructure approval. It never creates a durable
    // job. A new read-only plan must bind the actual progress generation.
    if digest(&provision_descriptor(&base)) == ack {
        if exists {
            private_layout_lock(&tx, name).await?;
            verify_sidecar(&tx, name, &base["deployment"]).await?;
        } else {
            provision(&tx, name, &base["deployment"]).await?;
        }
        audit_operator(&tx, schema, &request.resource, "$backfill.provision", ack, json!({"field": request.field, "alreadyProvisioned": exists}))
            .await?;
        tx.commit()
            .await
            .map_err(|_| err("COMMIT_UNSETTLED", "backfill provisioning acknowledgement lost; review or replay provisioning approval"))?;
        return Ok(
            json!({"ok":true,"phase":"provision","digest":ack,"alreadyProvisioned":exists,"requiresExecutionPlan":true,"progressSchema":name,"completionCertified":false}),
        );
    }
    // In particular, never use an old execution approval to recreate missing
    // progress metadata. Its lost receipts cannot safely be inferred.
    if !exists {
        return Err(err("PLAN_CHANGED", "progress metadata missing; execution approval cannot provision or resume it"));
    }
    private_layout_lock(&tx, name).await?;
    let progress = verify_sidecar(&tx, name, &base["deployment"]).await?;
    let desc = execution_descriptor(&base, &progress);
    if digest(&desc) != ack {
        return Err(err("PLAN_CHANGED", "approved execution plan no longer matches this deployment and progress generation"));
    }
    reject_other_job(&tx, name, &desc, ack).await?;
    let existing =
        tx.query_opt(&format!("SELECT descriptor,updated_rows FROM {name}.jobs WHERE digest=$1"), &[&ack]).await.map_err(|_| bad_sidecar())?;
    let already_started = existing.is_some();
    if let Some(row) = existing {
        if row.get::<_, Value>(0) != desc || row.get::<_, i64>(1) < 0 {
            return Err(bad_sidecar());
        }
    } else {
        tx.execute(&format!("INSERT INTO {name}.jobs(digest,descriptor,updated_rows) VALUES($1,$2,0)"), &[&ack, &desc])
            .await
            .map_err(|_| bad_sidecar())?;
        audit_operator(
            &tx,
            schema,
            &request.resource,
            "$backfill.start",
            ack,
            json!({"field": request.field, "value": request.value, "maxRows": request.max_rows}),
        )
        .await?;
    }
    tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "backfill start acknowledgement lost; replay same approved execution plan"))?;
    Ok(json!({"ok":true,"phase":"execution","digest":ack,"alreadyStarted":already_started,"progressSchema":name,"completionCertified":false}))
}

pub async fn step(db_url: &str, schema: &str, facts: &Value, ack: &str, key: &str, max_rows: Option<i64>) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(15), step_inner(db_url, schema, facts, ack, key, max_rows))
        .await
        .map_err(|_| err("BACKFILL_UNSETTLED", "chunk timed out; inspect status and replay the same step key"))?
}

async fn step_inner(db_url: &str, schema: &str, facts: &Value, ack: &str, key: &str, max_rows: Option<i64>) -> Result<Value, Value> {
    configure_schema(schema)?;
    validate_facts(facts)?;
    if !key_valid(key) || !digest_valid(ack) {
        return Err(err("BAD_BACKFILL", "invalid plan digest or step key"));
    }
    let mut db = connect(db_url).await?;
    let tx = db.transaction().await.map_err(|_| err("DB_BACKFILL", "backfill step transaction could not begin"))?;
    bounded_write(&tx).await?;
    deployment_identity(&tx, schema).await?; // verified again under the shared migration lock
    lock_migration(&tx, schema, false).await?;
    let marker = verified_definition(&tx, schema, facts).await?;
    let deployment = deployment_identity(&tx, schema).await?;
    let name = sidecar_name(&deployment);
    if !sidecar_exists(&tx, &name).await? {
        return Err(err("BACKFILL_NOT_STARTED", "approved backfill job has not been started"));
    }
    private_layout_lock(&tx, &name).await?;
    let progress = verify_sidecar(&tx, &name, &deployment).await?;
    let (desc, total) = load_job(&tx, &name, ack, &progress, true).await?;
    if desc["deployment"] != deployment {
        return Err(bad_sidecar());
    }
    let request = request_from(&desc)?;
    let limit = max_rows.unwrap_or(request.max_rows);
    if !(1..=MAX_ROWS).contains(&request.max_rows) || !(1..=request.max_rows).contains(&limit) {
        return Err(err("BAD_BACKFILL", "step rows exceed the approved chunk bound"));
    }
    let request_digest = step_request_digest(ack, key, limit);
    if let Some((prior, result)) = receipt(&tx, &name, ack, key).await? {
        if prior != request_digest {
            return Err(err("BACKFILL_KEY_MISMATCH", "step key already committed with different inputs"));
        }
        if result["totalUpdatedRows"].as_str().and_then(|s| s.parse::<i64>().ok()).is_none_or(|n| n > total) {
            return Err(bad_sidecar());
        }
        tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "receipt read ended unsuccessfully; replay same step key"))?;
        return Ok(result);
    }
    // Historical exact receipt replay is read-only even after contraction. New
    // keys must still match the current phase and physical target; no stale DML.
    if !descriptor_current(&tx, schema, &desc, &marker).await? {
        return Err(err("PLAN_CHANGED", "backfill plan belongs to a prior deployment phase; inspect status, no chunk executed"));
    }
    let (table, column) = validate_request(facts, &request)?;
    lock_target(&tx, schema, &table).await?;
    if execution_descriptor(&descriptor(&tx, schema, facts, &request).await?, &progress) != desc {
        return Err(err("PLAN_CHANGED", "deployment or target changed; no chunk executed"));
    }
    reject_other_job(&tx, &name, &desc, ack).await?;
    let table = format!("{schema}.{}", quote_ident(&table));
    let column = quote_ident(&column);
    let sql = format!(
        "WITH picked AS MATERIALIZED (SELECT id FROM {table} WHERE {column} IS NULL ORDER BY id LIMIT $1 FOR UPDATE SKIP LOCKED), changed AS (UPDATE {table} AS t SET {column}=$2 FROM picked WHERE t.id=picked.id AND t.{column} IS NULL RETURNING t.id) SELECT count(*) FROM changed"
    );
    let changed: i64 = tx
        .query_one(&sql, &[&limit, &request.value])
        .await
        .map_err(|_| err("BACKFILL_CHUNK_FAILED", "bounded chunk failed; transaction rolled back"))?
        .get(0);
    if changed < 0 || changed > limit {
        return Err(err("BACKFILL_CHUNK_FAILED", "unexpected chunk row count"));
    }
    let total = total.checked_add(changed).ok_or_else(bad_sidecar)?;
    // A zero/short batch may have skipped locked rows; never authorize contraction
    // from this observation (later NULL writers may also race it).
    let remaining: Option<bool> = if changed < limit {
        Some(
            tx.query_one(&format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE {column} IS NULL)"), &[])
                .await
                .map_err(|_| err("BACKFILL_CHUNK_FAILED", "bounded NULL observation failed; transaction rolled back"))?
                .get(0),
        )
    } else {
        None
    };
    let result = json!({"ok":true,"digest":ack,"stepKey":key,"maxRows":limit,"updatedRows":changed,"totalUpdatedRows":total.to_string(),"remainingNullsObserved":remaining,"completionCertified":false});
    let updated = tx.execute(&format!("UPDATE {name}.jobs SET updated_rows=$2 WHERE digest=$1"), &[&ack, &total]).await.map_err(|_| bad_sidecar())?;
    if updated != 1 {
        return Err(bad_sidecar());
    }
    tx.execute(
        &format!("INSERT INTO {name}.receipts(plan_digest,step_key,request_digest,result) VALUES($1,$2,$3,$4)"),
        &[&ack, &key, &request_digest, &result],
    )
    .await
    .map_err(|_| bad_sidecar())?;
    // The audit row commits with the chunk it describes: a rolled back chunk leaves none, a committed one always has it.
    audit_operator(
        &tx,
        schema,
        &request.resource,
        "$backfill.step",
        key,
        json!({"digest": ack, "field": request.field, "updatedRows": changed, "totalUpdatedRows": total.to_string(), "maxRows": limit}),
    )
    .await?;
    // A second guard catches detectable out-of-band drift before publication.
    // Other DDL operators must still honor the shared migration advisory lock.
    if execution_descriptor(&descriptor(&tx, schema, facts, &request).await?, &progress) != desc {
        return Err(err("PLAN_CHANGED", "deployment changed during chunk; transaction rolled back"));
    }
    if verify_sidecar(&tx, &name, &deployment).await? != progress {
        return Err(bad_sidecar());
    }
    tx.commit().await.map_err(|_| err("COMMIT_UNSETTLED", "chunk acknowledgement lost; inspect status and replay same step key"))?;
    Ok(result)
}

pub async fn status(db_url: &str, schema: &str, facts: &Value, ack: &str, key: Option<&str>) -> Result<Value, Value> {
    tokio::time::timeout(std::time::Duration::from_secs(12), status_inner(db_url, schema, facts, ack, key))
        .await
        .map_err(|_| err("DB_PLAN_TIMEOUT", "backfill status timed out"))?
}

async fn status_inner(db_url: &str, schema: &str, facts: &Value, ack: &str, key: Option<&str>) -> Result<Value, Value> {
    configure_schema(schema)?;
    validate_facts(facts)?;
    if !digest_valid(ack) || key.is_some_and(|k| !key_valid(k)) {
        return Err(err("BAD_BACKFILL", "invalid digest or step key"));
    }
    let mut db = connect(db_url).await?;
    let tx = db.transaction().await.map_err(|_| err("DB_BACKFILL", "backfill status snapshot could not begin"))?;
    snapshot(&tx).await?;
    let marker = verified_definition(&tx, schema, facts).await?;
    let deployment = deployment_identity(&tx, schema).await?;
    let name = sidecar_name(&deployment);
    if !sidecar_exists(&tx, &name).await? {
        return Err(err("BACKFILL_NOT_STARTED", "approved backfill job has not been started"));
    }
    let progress = verify_sidecar(&tx, &name, &deployment).await?;
    let (desc, total) = load_job(&tx, &name, ack, &progress, false).await?;
    let result = match key {
        Some(k) => receipt(&tx, &name, ack, k).await?.map(|(_, r)| r),
        None => None,
    };
    if desc["deployment"] != deployment
        || result.as_ref().is_some_and(|r| r["totalUpdatedRows"].as_str().and_then(|s| s.parse::<i64>().ok()).is_none_or(|n| n > total))
    {
        return Err(bad_sidecar());
    }
    // A recreated table can have an identical shape digest but a different
    // physical identity. Expose historical evidence without implying resumption.
    let current = if descriptor_current(&tx, schema, &desc, &marker).await? {
        execution_descriptor(&descriptor(&tx, schema, facts, &request_from(&desc)?).await?, &progress) == desc
    } else {
        false
    };
    tx.commit().await.map_err(|_| err("DB_BACKFILL", "backfill status snapshot could not end"))?;
    Ok(
        json!({"ok":true,"digest":ack,"currentDeployment":current,"descriptor":desc,"totalUpdatedRows":total.to_string(),"stepKey":key,"receipt":result,"completionCertified":false}),
    )
}
