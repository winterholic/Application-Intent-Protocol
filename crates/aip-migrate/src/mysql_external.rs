//! External MySQL adoption: the AIP schema holds one updatable view per resource that renames the business table's
//! columns to the engine's names, exactly like the PostgreSQL adoption does. The business tables are never altered.
//! Views are `SQL SECURITY INVOKER`, so they cannot raise privileges: the runtime account needs the business table
//! grants itself.
use crate::mysql_catalog::CatalogError;
use serde_json::Value;
use spike_v2_read::external::Mapping;
use spike_v2_read::sqlgen;
use std::collections::BTreeMap;

fn quote(name: &str) -> String {
    format!("`{}`", name.replace('`', "``"))
}

fn valid(name: &str) -> bool {
    !name.is_empty() && name.len() <= 64 && !name.contains('\0')
}

/// SEC-02 on MySQL: MySQL has no row-level security, so the fence lives in the views every generated statement goes through
/// (`Dialect::MySql.table` names the view, never the business table). A scoped view only shows, accepts and keeps rows whose owner
/// is the request's active tenant while the request's actor holds an active membership of it (`WITH CHECK OPTION` makes an INSERT or
/// UPDATE that would leave that set fail). The tenant and actor reach the view through two stored functions that read the session
/// variables the adapter sets on every connection it leases; no variable means no row (fail closed).
#[derive(Clone, Debug)]
pub struct TenantFence {
    /// Numeric tenant ids compare as integers; anything else compares as an exact (binary) string.
    pub numeric_tenant: bool,
    pub membership: MembershipFence,
    /// scoped resource -> its owner field and the scoped references it holds
    pub scoped: BTreeMap<String, ScopedFence>,
}

#[derive(Clone, Debug)]
pub struct MembershipFence {
    pub resource: String,
    pub actor: String,
    pub tenant: String,
    pub active: String,
}

#[derive(Clone, Debug)]
pub struct ScopedFence {
    pub owner: String,
    /// (field, target resource) of references to other scoped resources
    pub refs: Vec<(String, String)>,
}

pub const TENANT_FUNCTION: &str = "aip_tenant";
pub const ACTOR_FUNCTION: &str = "aip_actor";
pub const SEAL_FUNCTION: &str = "aip_tenancy_seal";

fn physical<'a>(mapping: &'a Mapping, resource: &str, field: &str) -> Result<&'a str, CatalogError> {
    mapping
        .tables
        .get(resource)
        .and_then(|table| table.columns.get(field))
        .filter(|name| valid(name))
        .map(String::as_str)
        .ok_or_else(|| CatalogError::new(format!("field {resource}.{field} has no valid column mapping")))
}

fn physical_table(mapping: &Mapping, resource: &str) -> Result<String, CatalogError> {
    let table = mapping.tables.get(resource).filter(|table| valid(&table.table));
    let table = table.ok_or_else(|| CatalogError::new(format!("resource {resource} has no table mapping")))?;
    Ok(format!("{}.{}", quote(&mapping.schema), quote(&table.table)))
}

impl TenantFence {
    fn owner_predicate(&self, meta_schema: &str, mapping: &Mapping, resource: &str, owner: &str, row: &str) -> Result<String, CatalogError> {
        let column = format!("{row}.{}", quote(physical(mapping, resource, owner)?));
        let tenant = format!("{}.{}()", quote(meta_schema), quote(TENANT_FUNCTION));
        Ok(if self.numeric_tenant {
            format!("{column} = CAST({tenant} AS UNSIGNED)")
        } else {
            format!("CAST({column} AS CHAR CHARACTER SET utf8mb4) COLLATE utf8mb4_bin = {tenant}")
        })
    }

    /// The membership test, evaluated by the database for every statement (a revoked member loses access at once).
    fn member_predicate(&self, meta_schema: &str, mapping: &Mapping) -> Result<String, CatalogError> {
        let m = &self.membership;
        let table = physical_table(mapping, &m.resource)?;
        let actor = quote(physical(mapping, &m.resource, &m.actor)?);
        let tenant = quote(physical(mapping, &m.resource, &m.tenant)?);
        let active = quote(physical(mapping, &m.resource, &m.active)?);
        let fn_actor = format!("{}.{}()", quote(meta_schema), quote(ACTOR_FUNCTION));
        let fn_tenant = format!("{}.{}()", quote(meta_schema), quote(TENANT_FUNCTION));
        if !self.numeric_tenant {
            // MySQL 8.4 answers an EXISTS whose subquery compares a CHAR(36) tenant column with the tenant function (a semijoin
            // against the scoped table) with an empty result for every tenant but the first one in index order, although the member
            // exists. A row-constructor IN is planned as a materialised semijoin and answers correctly, so UUID tenants use it.
            return Ok(format!(
                "({fn_actor}, {fn_tenant}) IN (SELECT CAST(aip_m.{actor} AS CHAR CHARACTER SET utf8mb4) COLLATE utf8mb4_bin, \
                 CAST(aip_m.{tenant} AS CHAR CHARACTER SET utf8mb4) COLLATE utf8mb4_bin FROM {table} aip_m WHERE aip_m.{active} <> 0)"
            ));
        }
        Ok(format!(
            "EXISTS (SELECT 1 FROM {table} aip_m WHERE CAST(aip_m.{actor} AS CHAR CHARACTER SET utf8mb4) COLLATE utf8mb4_bin = {fn_actor} \
             AND CAST(aip_m.{tenant} AS CHAR CHARACTER SET utf8mb4) COLLATE utf8mb4_bin = {fn_tenant} AND aip_m.{active} <> 0)"
        ))
    }

    /// The WHERE clause of a scoped resource's view.
    fn predicate(&self, meta_schema: &str, mapping: &Mapping, resource: &str, scoped: &ScopedFence) -> Result<String, CatalogError> {
        let base = physical_table(mapping, resource)?;
        let mut parts =
            vec![self.owner_predicate(meta_schema, mapping, resource, &scoped.owner, &base)?, self.member_predicate(meta_schema, mapping)?];
        for (field, target) in &scoped.refs {
            // A self reference cannot be a subquery of its own updatable view (MySQL 1093); the planner's existence check, which
            // reads through this same view, already resolves it inside the tenant.
            if target == resource {
                continue;
            }
            let target_scoped = self.scoped.get(target).ok_or_else(|| CatalogError::new(format!("reference target {target} is not scoped")))?;
            let reference = format!("{base}.{}", quote(physical(mapping, resource, field)?));
            let target_table = physical_table(mapping, target)?;
            let target_id = format!("aip_r.{}", quote(physical(mapping, target, "id")?));
            let same_tenant = self.owner_predicate(meta_schema, mapping, target, &target_scoped.owner, "aip_r")?;
            parts.push(format!(
                "({reference} IS NULL OR EXISTS (SELECT 1 FROM {target_table} aip_r WHERE {target_id} = {reference} AND {same_tenant}))"
            ));
        }
        Ok(parts.join(" AND "))
    }

    /// Statements that (re)create the two functions the views call.
    pub fn function_statements(meta_schema: &str) -> Vec<String> {
        let mut out = Vec::new();
        for (name, variable) in [(TENANT_FUNCTION, "@aip_tenant"), (ACTOR_FUNCTION, "@aip_actor")] {
            out.push(format!("DROP FUNCTION IF EXISTS {}.{}", quote(meta_schema), quote(name)));
            out.push(format!(
                "CREATE FUNCTION {}.{}() RETURNS VARCHAR(64) CHARACTER SET utf8mb4 COLLATE utf8mb4_bin NO SQL SQL SECURITY DEFINER RETURN {variable}",
                quote(meta_schema),
                quote(name)
            ));
        }
        out
    }
}

/// The view statements with the fence applied to every scoped resource (the others keep their plain view).
pub fn fenced_view_statements(meta_schema: &str, facts: &Value, mapping: &Mapping, fence: &TenantFence) -> Result<Vec<String>, CatalogError> {
    build_views(meta_schema, facts, mapping, Some(fence)).map(|views| views.into_iter().map(|(_, statement)| statement).collect())
}

/// (resource, statement) of the scoped resources' fenced views only, which is what `tenancy enable` replaces.
pub fn scoped_view_statements(
    meta_schema: &str,
    facts: &Value,
    mapping: &Mapping,
    fence: &TenantFence,
) -> Result<Vec<(String, String)>, CatalogError> {
    Ok(build_views(meta_schema, facts, mapping, Some(fence))?.into_iter().filter(|(resource, _)| fence.scoped.contains_key(resource)).collect())
}

/// The plain views of the scoped resources, which is what `tenancy disable` puts back.
pub fn plain_scoped_view_statements(meta_schema: &str, facts: &Value, mapping: &Mapping, fence: &TenantFence) -> Result<Vec<String>, CatalogError> {
    Ok(build_views(meta_schema, facts, mapping, None)?
        .into_iter()
        .filter(|(resource, _)| fence.scoped.contains_key(resource))
        .map(|(_, s)| s)
        .collect())
}

/// The view name of a resource, as the planners spell it.
pub fn view_name(resource: &str) -> String {
    sqlgen::snake(resource)
}

/// One `CREATE VIEW` per resource, in resource-name order. Every field of the resource must be mapped to a physical
/// column; a missing mapping is an error, never a silently dropped column.
pub fn view_statements(meta_schema: &str, facts: &Value, mapping: &Mapping) -> Result<Vec<String>, CatalogError> {
    build_views(meta_schema, facts, mapping, None).map(|views| views.into_iter().map(|(_, statement)| statement).collect())
}

fn build_views(meta_schema: &str, facts: &Value, mapping: &Mapping, fence: Option<&TenantFence>) -> Result<Vec<(String, String)>, CatalogError> {
    if !valid(meta_schema) || !valid(&mapping.schema) || meta_schema == mapping.schema {
        return Err(CatalogError::new("AIP schema and business schema must be distinct valid identifiers"));
    }
    let resources = facts["resources"].as_object().ok_or_else(|| CatalogError::new("facts have no resources"))?;
    let mut statements = Vec::with_capacity(resources.len());
    for (resource, definition) in resources {
        let table = mapping.tables.get(resource).ok_or_else(|| CatalogError::new(format!("resource {resource} has no table mapping")))?;
        if !valid(&table.table) {
            return Err(CatalogError::new(format!("mapped table name for {resource} is invalid")));
        }
        let fields = definition["fields"].as_object().ok_or_else(|| CatalogError::new(format!("resource {resource} has no fields")))?;
        if table.columns.len() != fields.len() {
            return Err(CatalogError::new(format!("resource {resource} must map exactly its declared fields")));
        }
        let mut projection = Vec::with_capacity(fields.len());
        for field in fields.keys() {
            let physical = table
                .columns
                .get(field)
                .filter(|name| valid(name))
                .ok_or_else(|| CatalogError::new(format!("field {resource}.{field} has no valid column mapping")))?;
            let engine_column = sqlgen::column(facts, resource, field).ok_or_else(|| CatalogError::new("field type missing"))?;
            projection.push(format!("{} AS {}", quote(physical), quote(&engine_column)));
        }
        let fenced = match fence.and_then(|fence| fence.scoped.get(resource).map(|scoped| (fence, scoped))) {
            Some((fence, scoped)) => {
                format!(" WHERE {} WITH CASCADED CHECK OPTION", fence.predicate(meta_schema, mapping, resource, scoped)?)
            }
            None => String::new(),
        };
        statements.push((
            resource.clone(),
            format!(
                "CREATE OR REPLACE SQL SECURITY INVOKER VIEW {}.{} AS SELECT {} FROM {}.{}{fenced}",
                quote(meta_schema),
                quote(&sqlgen::snake(resource)),
                projection.join(", "),
                quote(&mapping.schema),
                quote(&table.table),
            ),
        ));
    }
    Ok(statements)
}
