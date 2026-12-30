//! Shared PostgreSQL catalog observation, not schema mutation or authority.
//! The v1 relation query is compatibility-sensitive: historical adoption
//! markers and existing product structure digests must use the original bytes.
use serde_json::{json, Value};
use tokio_postgres::GenericClient;

/// Frozen structural query shared by normal migration, external storage and
/// legacy adoption. Callers retain parsing, transaction and error policy.
const RELATIONS_V1: &str = include_str!("schema_catalog_v1.sql");

pub async fn relations_v1_text(db: &impl GenericClient, schema: &str) -> Result<String, tokio_postgres::Error> {
    Ok(db.query_one(RELATIONS_V1, &[&schema]).await?.get(0))
}

/// These intentionally distinct observations preserve the existing contracts.
/// Product migration uses a caller-established pg_catalog search path and
/// observes all members; external storage uses qualified names and only normal
/// functions. Legacy adoption's recorded v1 digest excludes functions.
pub enum FunctionScope {
    ProductMigration,
    ExternalStorage,
}

pub async fn functions(db: &impl GenericClient, schema: &str, scope: FunctionScope) -> Result<Value, tokio_postgres::Error> {
    let sql = match scope {
        FunctionScope::ProductMigration => "SELECT p.proname,pg_get_function_identity_arguments(p.oid),pg_get_functiondef(p.oid) FROM pg_proc p JOIN pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname=$1 ORDER BY p.proname,pg_get_function_identity_arguments(p.oid)",
        FunctionScope::ExternalStorage => "SELECT p.proname,pg_get_function_identity_arguments(p.oid),pg_get_functiondef(p.oid) FROM pg_catalog.pg_proc p JOIN pg_catalog.pg_namespace n ON n.oid=p.pronamespace WHERE n.nspname=$1 AND p.prokind='f' ORDER BY p.proname,pg_get_function_identity_arguments(p.oid)",
    };
    let rows = db.query(sql, &[&schema]).await?;
    Ok(Value::Array(rows.iter().map(|row| json!([row.get::<_, String>(0), row.get::<_, String>(1), row.get::<_, String>(2)])).collect()))
}
