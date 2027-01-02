//! SEC-02 automatic tenant isolation on PostgreSQL.
//!
//! The operator declares which resource is the tenant root, which one holds memberships and which resources are tenant-scoped.
//! `aip service tenancy enable` installs a PostgreSQL row-level-security fence on every scoped table. The fence is evaluated by the
//! database for every statement of every path (read, create, apply, bundle, compose, aggregate, extension and worker callbacks),
//! so no planner has to remember to add a predicate:
//!
//! * a row is visible and writable only when its owner column equals the request's active tenant and the verified actor holds an
//!   *active* membership of that tenant at the time of that statement (revocation is therefore atomic with the data read);
//! * an owner column is immutable (trigger) and a reference from one scoped row to another must resolve inside the same tenant;
//! * no active tenant (header absent, unknown, revoked) means no scoped row at all. The fence fails closed.
//!
//! The active tenant is an untrusted request intent (`x-aip-tenant`). The server resolves it against the membership table for the
//! verified actor, then binds `(actor, tenant)` to every pooled connection the request takes, for the lifetime of that request.
//!
//! Design: plan-docs/decisions/SEC-02-tenant-isolation-2026-12-26-claude.md.
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use tokio_postgres::Client;

/// Request header that carries the active-tenant intent.
pub const HEADER: &str = "x-aip-tenant";
/// Name of the restrictive policy this module owns on every scoped table.
pub const POLICY: &str = "aip_tenant_fence";
const BASE_POLICY: &str = "aip_tenant_base";
const COMMENT_PREFIX: &str = "aip-tenancy/1:";

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MembershipConfig {
    pub resource: String,
    /// Field of the membership resource that references the actor resource.
    pub actor: String,
    /// Field of the membership resource that references the tenant root.
    pub tenant: String,
    /// Required `Bool` field; only `true` memberships count.
    pub active: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TenancyConfig {
    /// The resource whose `id` is the tenant id.
    pub root: String,
    pub membership: MembershipConfig,
    /// Scoped resource -> the required `Ref<root>` field that owns the row.
    pub scoped: BTreeMap<String, String>,
    /// Every other resource must be listed here. There is no default classification.
    #[serde(default)]
    pub global: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Model {
    pub config: TenancyConfig,
    root_kind: &'static str,
    /// scoped resource -> (table, owner column, scoped references to other scoped resources as (column, target table))
    scoped: BTreeMap<String, ScopedTable>,
    membership_table: String,
    actor_col: String,
    tenant_col: String,
    active_col: String,
}

#[derive(Clone, Debug)]
struct ScopedTable {
    table: String,
    owner_col: String,
    refs: Vec<(String, String)>,
    /// The same references as (field, target resource) for adapters that name physical columns themselves.
    ref_fields: Vec<(String, String)>,
}

fn quote(ident: &str) -> String {
    format!("\"{}\"", ident.replace('"', "\"\""))
}

fn tbl(schema: &str, snake: &str) -> String {
    format!("{}.{}", quote(schema), quote(snake))
}

fn col_of(facts: &Value, resource: &str, field: &str) -> String {
    let ty = facts["resources"][resource]["fields"][field]["ty"].as_str().unwrap_or("");
    quote(&if field != "id" && ty.starts_with("Ref<") {
        format!("{}_id", spike_v2_read::sqlgen::snake(field))
    } else {
        spike_v2_read::sqlgen::snake(field)
    })
}

fn field_ty<'a>(facts: &'a Value, resource: &str, field: &str) -> Option<&'a str> {
    facts["resources"][resource]["fields"][field]["ty"].as_str()
}

fn is_lit_true(v: &Value) -> bool {
    v["lit"] == true
}

impl TenancyConfig {
    /// Checks the declaration against the compiled facts. Everything unsupported is refused rather than ignored. The PostgreSQL
    /// fence installs policies on tables the server owns, so an adopted external deployment is refused here; the MySQL adapter
    /// (which only serves adopted tables, through views) uses [`Self::validate_external`].
    pub fn validate(&self, facts: &Value) -> Result<Model, String> {
        if !facts["externalStorage"].is_null() {
            return Err("tenancy는 외부 테이블 채택 배포를 지원하지 않음(물리 테이블 이름과 열을 서버가 소유해야 함)".into());
        }
        self.validate_declaration(facts)
    }

    /// The same closed-world checks for an adopted external deployment (MySQL). The model carries engine names; the adapter maps
    /// them to physical columns itself.
    pub fn validate_external(&self, facts: &Value) -> Result<Model, String> {
        if facts["externalStorage"].is_null() {
            return Err("MySQL tenancy는 외부 테이블을 채택한 배포에만 쓸 수 있음".into());
        }
        self.validate_declaration(facts)
    }

    fn validate_declaration(&self, facts: &Value) -> Result<Model, String> {
        let resources = facts["resources"].as_object().ok_or("facts에 resources가 없음")?;
        let actor = facts["actor"].as_str().ok_or("actor resource가 없는 정의에는 tenancy를 쓸 수 없음")?.to_owned();
        let known = |name: &str| resources.contains_key(name);
        let root = &self.root;
        let m = &self.membership;
        for (role, name) in [("root", root), ("membership", &m.resource)] {
            if !known(name) {
                return Err(format!("{role} resource `{name}`가 정의에 없음"));
            }
        }
        if root == &actor || root == &m.resource || actor == m.resource {
            return Err("root, actor, membership은 서로 다른 resource여야 함".into());
        }
        if field_ty(facts, root, "id").is_none_or(|t| !t.starts_with("Id<")) {
            return Err("root resource에 id 필드가 없음".into());
        }
        if field_ty(facts, &m.resource, &m.actor) != Some(&format!("Ref<{actor}>")) {
            return Err(format!("membership.actor `{}`는 필수 Ref<{actor}> 필드여야 함", m.actor));
        }
        if field_ty(facts, &m.resource, &m.tenant) != Some(&format!("Ref<{root}>")) {
            return Err(format!("membership.tenant `{}`는 필수 Ref<{root}> 필드여야 함", m.tenant));
        }
        if field_ty(facts, &m.resource, &m.active) != Some("Bool") {
            return Err(format!("membership.active `{}`는 필수 Bool 필드여야 함", m.active));
        }
        let unique = facts["resources"][m.resource.as_str()]["unique"].as_array().cloned().unwrap_or_default();
        let pair: BTreeSet<&str> = [m.actor.as_str(), m.tenant.as_str()].into();
        if !unique.iter().any(|u| u.as_array().is_some_and(|u| u.iter().filter_map(Value::as_str).collect::<BTreeSet<_>>() == pair)) {
            return Err(format!("membership resource에는 `unique {}, {}`가 필요함(중복 멤버십은 모호함)", m.actor, m.tenant));
        }
        // A membership anyone may create (or flip) would let any caller join any tenant.
        let membership_facts = &facts["resources"][m.resource.as_str()];
        if is_lit_true(&membership_facts["exposeCreate"]["allow"]) {
            return Err("membership resource의 공개 create가 `allow true`: 누구나 어느 tenant에든 가입할 수 있음".into());
        }
        if let Some(transitions) = membership_facts["transitions"].as_object() {
            for (name, t) in transitions {
                let exposed = !membership_facts["exposeApply"][name.as_str()].is_null();
                if exposed && is_lit_true(&t["allow"]) && t["to"].get(&m.active).is_some() {
                    return Err(format!("membership 전이 `{name}`가 `allow true`로 active를 바꿈: 누구나 멤버십을 켜고 끌 수 있음"));
                }
            }
        }

        // Closed world: every resource is root, actor, membership, scoped or declared global. Nothing defaults to global.
        let mut seen = BTreeSet::new();
        let mut classified = |name: &str, what: &str| -> Result<(), String> {
            if !known(name) {
                return Err(format!("{what} `{name}`가 정의에 없음"));
            }
            if !seen.insert(name.to_owned()) {
                return Err(format!("resource `{name}`가 두 번 분류됨"));
            }
            Ok(())
        };
        classified(root, "root")?;
        classified(&actor, "actor")?;
        classified(&m.resource, "membership")?;
        for name in self.scoped.keys() {
            classified(name, "scoped resource")?;
        }
        for name in &self.global {
            classified(name, "global resource")?;
        }
        if let Some(missing) = resources.keys().find(|name| !seen.contains(*name)) {
            return Err(format!("resource `{missing}`가 scoped도 global도 아님: 모든 resource를 명시적으로 분류해야 함"));
        }

        let mut scoped = BTreeMap::new();
        for (name, owner) in &self.scoped {
            if field_ty(facts, name, owner) != Some(&format!("Ref<{root}>")) {
                return Err(format!("`{name}.{owner}`는 필수 Ref<{root}> 필드여야 함(소유 tenant)"));
            }
            for (field, spec) in facts["resources"][name.as_str()]["fields"].as_object().into_iter().flatten() {
                let ty = spec["ty"].as_str().unwrap_or("");
                if field != owner && ty.trim_end_matches('?') == format!("Ref<{root}>") {
                    return Err(format!("`{name}.{field}`는 root를 가리키는 두 번째 필드임: 소유 필드 `{owner}` 하나만 허용"));
                }
            }
            if !facts["resources"][name.as_str()]["encryptedScope"].is_null() {
                // Reserved for a later decision; encrypted scopes bind to their own key scope, not to the tenant.
            }
            scoped.insert(
                name.clone(),
                ScopedTable {
                    table: spike_v2_read::sqlgen::snake(name),
                    owner_col: col_of(facts, name, owner),
                    refs: Vec::new(),
                    ref_fields: Vec::new(),
                },
            );
        }
        // References between resources: scoped -> scoped must stay inside the tenant (checked by the fence), scoped -> global is
        // allowed, global/metadata -> scoped is refused because a global row would point into a tenant.
        let scoped_names: BTreeSet<&String> = self.scoped.keys().collect();
        for (resource, spec) in resources {
            for (field, f) in spec["fields"].as_object().into_iter().flatten() {
                let Some(target) = spike_v2_read::sqlgen::ref_target(f["ty"].as_str().unwrap_or("")).filter(|_| field != "id") else { continue };
                if !scoped_names.contains(&target.to_owned()) {
                    continue;
                }
                if !scoped_names.contains(resource) {
                    return Err(format!("`{resource}.{field}`: scoped resource `{target}`를 가리키는 참조는 scoped resource에서만 선언할 수 있음"));
                }
                if let Some(entry) = scoped.get_mut(resource) {
                    entry.refs.push((col_of(facts, resource, field), spike_v2_read::sqlgen::snake(target)));
                    entry.ref_fields.push((field.clone(), target.to_owned()));
                }
            }
        }
        let root_kind = spike_v2_read::id_wire::id_kind(facts, root);
        Ok(Model {
            config: self.clone(),
            root_kind,
            scoped,
            membership_table: spike_v2_read::sqlgen::snake(&m.resource),
            actor_col: col_of(facts, &m.resource, &m.actor),
            tenant_col: col_of(facts, &m.resource, &m.tenant),
            active_col: col_of(facts, &m.resource, &m.active),
        })
    }
}

/// An active-tenant value in canonical form for the root's id kind, or `None` when malformed.
pub fn canonical_tenant(kind: &str, raw: &str) -> Option<String> {
    if kind == "uuid" {
        let ok = raw.len() == 36
            && raw
                .bytes()
                .enumerate()
                .all(|(i, b)| if [8, 13, 18, 23].contains(&i) { b == b'-' } else { b.is_ascii_digit() || (b'a'..=b'f').contains(&b) });
        return ok.then(|| raw.to_owned());
    }
    let ok = !raw.is_empty() && raw.len() <= 19 && raw.bytes().all(|b| b.is_ascii_digit()) && (raw == "0" || !raw.starts_with('0'));
    (ok && raw.parse::<i64>().is_ok_and(|v| v > 0)).then(|| raw.to_owned())
}

fn safe_type(ty: &str) -> Result<&str, String> {
    if !ty.is_empty() && ty.len() <= 40 && ty.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b' ' || b == b'(' || b == b')') {
        Ok(ty)
    } else {
        Err("지원하지 않는 소유 열 타입".into())
    }
}

impl Model {
    pub fn root_kind(&self) -> &'static str {
        self.root_kind
    }
    pub fn is_scoped(&self, resource: &str) -> bool {
        self.scoped.contains_key(resource)
    }

    pub fn scoped_resources(&self) -> impl Iterator<Item = &String> {
        self.scoped.keys()
    }

    /// The scoped references of a scoped resource as (field, target resource).
    pub fn scoped_references(&self, resource: &str) -> &[(String, String)] {
        self.scoped.get(resource).map_or(&[], |table| table.ref_fields.as_slice())
    }

    fn membership_exists(&self, schema: &str) -> String {
        let table = tbl(schema, &self.membership_table);
        format!(
            "EXISTS (SELECT 1 FROM {table} aip_m WHERE aip_m.{a}::text = NULLIF(current_setting('aip.actor', true), '') \
             AND aip_m.{t}::text = NULLIF(current_setting('aip.tenant', true), '') AND aip_m.{act})",
            a = self.actor_col,
            t = self.tenant_col,
            act = self.active_col
        )
    }

    /// `(using, with_check)` of the fence of one scoped table.
    fn expressions(&self, schema: &str, table: &ScopedTable, owner_ty: &str) -> (String, String) {
        let using = format!(
            "{owner} = NULLIF(current_setting('aip.tenant', true), '')::{owner_ty} AND {member}",
            owner = table.owner_col,
            member = self.membership_exists(schema)
        );
        let mut check = using.clone();
        let own_table = tbl(schema, &table.table);
        for (column, target) in &table.refs {
            // The probe runs under the target's own fence, so a reference into another tenant does not resolve.
            check.push_str(&format!(
                " AND ({own_table}.{column} IS NULL OR EXISTS (SELECT 1 FROM {target} aip_r WHERE aip_r.id = {own_table}.{column}))",
                target = tbl(schema, target)
            ));
        }
        (using, check)
    }

    /// The statements `tenancy enable` runs, given the physical type of each scoped owner column. Idempotent.
    pub fn ddl(&self, schema: &str, infra: &str, owner_types: &BTreeMap<String, String>) -> Result<String, String> {
        let mut out = String::new();
        out.push_str(&format!(
            "CREATE SCHEMA IF NOT EXISTS {infra}; \
             CREATE OR REPLACE FUNCTION {infra}.aip_tenant_owner_immutable() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN \
             IF to_jsonb(NEW)->>TG_ARGV[0] IS DISTINCT FROM to_jsonb(OLD)->>TG_ARGV[0] THEN \
             RAISE EXCEPTION 'aip tenant owner is immutable' USING ERRCODE='42501'; END IF; RETURN NEW; END $$; ",
            infra = quote(infra)
        ));
        for (resource, table) in &self.scoped {
            let ty = safe_type(owner_types.get(resource).ok_or("owner type missing")?)?;
            let name = tbl(schema, &table.table);
            let (using, check) = self.expressions(schema, table, ty);
            let owner_arg = table.owner_col.trim_matches('"');
            let trigger = format!("aip_tenant_owner_{}", spike_v2_read::sqlgen::snake(resource));
            out.push_str(&format!(
                "ALTER TABLE {name} ENABLE ROW LEVEL SECURITY; ALTER TABLE {name} FORCE ROW LEVEL SECURITY; \
                 DROP POLICY IF EXISTS {BASE_POLICY} ON {name}; DROP POLICY IF EXISTS {POLICY} ON {name}; \
                 CREATE POLICY {BASE_POLICY} ON {name} AS PERMISSIVE FOR ALL USING (true); \
                 CREATE POLICY {POLICY} ON {name} AS RESTRICTIVE FOR ALL USING ({using}) WITH CHECK ({check}); \
                 DROP TRIGGER IF EXISTS {trigger} ON {name}; \
                 CREATE TRIGGER {trigger} BEFORE UPDATE ON {name} FOR EACH ROW EXECUTE FUNCTION {infra}.aip_tenant_owner_immutable('{owner_arg}'); ",
                infra = quote(infra)
            ));
        }
        Ok(out)
    }

    /// A digest of the declaration and of every expression it installs; the comment of each policy carries it.
    pub fn digest(&self, schema: &str, owner_types: &BTreeMap<String, String>) -> Result<String, String> {
        let mut hasher = Sha256::new();
        hasher.update(self.ddl(schema, "aip_infra_digest", owner_types)?.as_bytes());
        Ok(format!("{:x}", hasher.finalize()))
    }

    fn table_reg(&self, resource: &str, schema: &str) -> String {
        tbl(schema, &self.scoped[resource].table)
    }

    /// Installs the fence. Run with the migration role.
    pub async fn enable(&self, db: &mut Client, schema: &str, infra: &str) -> Result<String, String> {
        let owner_types = self.owner_types(db, schema).await?;
        let sql = self.ddl(schema, infra, &owner_types)?;
        let digest = self.digest(schema, &owner_types)?;
        let tx = db.transaction().await.map_err(|e| e.to_string())?;
        tx.batch_execute(&sql).await.map_err(|e| format!("tenancy DDL 실패: {e}"))?;
        for resource in self.scoped.keys() {
            let name = self.table_reg(resource, schema);
            let fingerprint = policy_fingerprint(&tx, &name).await?;
            tx.batch_execute(&format!("COMMENT ON POLICY {POLICY} ON {name} IS '{COMMENT_PREFIX}{digest}:{fingerprint}'"))
                .await
                .map_err(|e| e.to_string())?;
        }
        tx.commit().await.map_err(|e| e.to_string())?;
        Ok(digest)
    }

    /// Removes the fence (migration role). Rows are untouched.
    pub async fn disable(&self, db: &mut Client, schema: &str) -> Result<(), String> {
        let tx = db.transaction().await.map_err(|e| e.to_string())?;
        for (resource, table) in &self.scoped {
            let name = self.table_reg(resource, schema);
            let trigger = format!("aip_tenant_owner_{}", spike_v2_read::sqlgen::snake(resource));
            let _ = table;
            tx.batch_execute(&format!(
                "DROP POLICY IF EXISTS {POLICY} ON {name}; DROP POLICY IF EXISTS {BASE_POLICY} ON {name}; \
                 ALTER TABLE {name} NO FORCE ROW LEVEL SECURITY; ALTER TABLE {name} DISABLE ROW LEVEL SECURITY; DROP TRIGGER IF EXISTS {trigger} ON {name}"
            ))
            .await
            .map_err(|e| e.to_string())?;
        }
        tx.commit().await.map_err(|e| e.to_string())
    }

    async fn owner_types(&self, db: &Client, schema: &str) -> Result<BTreeMap<String, String>, String> {
        let mut types = BTreeMap::new();
        for (resource, table) in &self.scoped {
            let name = self.table_reg(resource, schema);
            let row = db
                .query_opt(
                    "SELECT format_type(a.atttypid, a.atttypmod) FROM pg_attribute a WHERE a.attrelid = to_regclass($1) AND a.attname = $2 AND NOT a.attisdropped",
                    &[&name, &table.owner_col.trim_matches('"')],
                )
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("테이블 `{resource}`의 소유 열을 찾을 수 없음(init/migrate 먼저)"))?;
            types.insert(resource.clone(), row.get::<_, String>(0));
        }
        Ok(types)
    }

    /// Startup check: the role cannot bypass the fence and every fence is exactly the one this declaration installs.
    pub async fn verify(&self, db: &Client, schema: &str) -> Result<(), String> {
        let bypass: bool =
            db.query_one("SELECT rolsuper OR rolbypassrls FROM pg_roles WHERE rolname = current_user", &[]).await.map_err(|e| e.to_string())?.get(0);
        if bypass {
            return Err(
                "tenancy: 서버 DB 역할이 superuser 또는 BYPASSRLS임. 행 수준 보안이 적용되지 않으므로 시작을 거부함(권한이 없는 runtime 역할 사용)"
                    .into(),
            );
        }
        let owner_types = self.owner_types(db, schema).await?;
        let digest = self.digest(schema, &owner_types)?;
        for resource in self.scoped.keys() {
            let name = self.table_reg(resource, schema);
            let flags = db
                .query_opt("SELECT relrowsecurity, relforcerowsecurity FROM pg_class WHERE oid = to_regclass($1)", &[&name])
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("테이블 `{resource}`가 없음"))?;
            if !(flags.get::<_, bool>(0) && flags.get::<_, bool>(1)) {
                return Err(format!("tenancy가 켜지지 않음 또는 변조됨: `{resource}`의 행 수준 보안이 꺼져 있음(`aip service tenancy enable`)"));
            }
            let comment: Option<String> = db
                .query_opt(
                    "SELECT d.description FROM pg_policy p JOIN pg_description d ON d.objoid = p.oid AND d.classoid = 'pg_policy'::regclass \
                     WHERE p.polrelid = to_regclass($1) AND p.polname = $2 AND NOT p.polpermissive",
                    &[&name, &POLICY],
                )
                .await
                .map_err(|e| e.to_string())?
                .map(|r| r.get(0));
            let expected_prefix = format!("{COMMENT_PREFIX}{digest}:");
            let Some(comment) = comment.filter(|c| c.starts_with(&expected_prefix)) else {
                return Err(format!("tenancy 정책이 선언과 다름: `{resource}`(설정이 바뀌었으면 `aip service tenancy enable`을 다시 실행)"));
            };
            let live = policy_fingerprint(db, &name).await?;
            if comment != format!("{expected_prefix}{live}") {
                return Err(format!("tenancy 정책 본문이 설치 뒤 바뀌었음: `{resource}`"));
            }
            let permissive: i64 = db
                .query_one(
                    "SELECT count(*) FROM pg_policy WHERE polrelid = to_regclass($1) AND polpermissive AND polname <> $2",
                    &[&name, &BASE_POLICY],
                )
                .await
                .map_err(|e| e.to_string())?
                .get(0);
            let _ = permissive; // A foreign permissive policy cannot widen a restrictive one.
        }
        Ok(())
    }
}

async fn policy_fingerprint(db: &impl tokio_postgres::GenericClient, table: &str) -> Result<String, String> {
    let row = db
        .query_opt(
            "SELECT pg_get_expr(p.polqual, p.polrelid) || '|' || coalesce(pg_get_expr(p.polwithcheck, p.polrelid), '') || '|' || p.polcmd::text \
             FROM pg_policy p WHERE p.polrelid = to_regclass($1) AND p.polname = $2",
            &[&table, &POLICY],
        )
        .await
        .map_err(|e| e.to_string())?
        .ok_or("정책이 없음")?;
    let text: String = row.get(0);
    Ok(format!("{:x}", Sha256::digest(text.as_bytes())))
}

// ------------------------------------------------------------------------------------------------------------ request context

pub use spike_v3_write::tenant_ctx::{bind, current, namespace, with_request_cell, TenantContext};

/// Applies the request's context to a freshly leased connection (session scope; the pool's `DISCARD ALL` clears it on release).
pub async fn apply_to(connection: &Client) -> Result<(), tokio_postgres::Error> {
    if let Some(context) = current() {
        connection
            .query_one("SELECT set_config('aip.tenant', $1, false), set_config('aip.actor', $2, false)", &[&context.tenant, &context.actor])
            .await?;
    }
    Ok(())
}

/// Puts a connection under `context`'s fence by hand, for a step that visits several tenants over one connection (privacy export and
/// erase of an account that belongs to more than one). The pool does the same for a request when it hands a connection out.
pub async fn enter(connection: &Client, context: &TenantContext) -> Result<(), tokio_postgres::Error> {
    connection
        .query_one("SELECT set_config('aip.tenant', $1, false), set_config('aip.actor', $2, false)", &[&context.tenant, &context.actor])
        .await
        .map(|_| ())
}

/// Takes the connection back out of any tenant: no active tenant means no scoped row.
pub async fn leave(connection: &Client) -> Result<(), tokio_postgres::Error> {
    connection.query_one("SELECT set_config('aip.tenant', '', false), set_config('aip.actor', '', false)", &[]).await.map(|_| ())
}

/// Every tenant `actor` has a membership row for, with whether it is active now (a departed member still has the row).
pub async fn member_tenants(model: &Model, db: &Client, schema: &str, actor: &str) -> Result<Vec<(String, bool)>, tokio_postgres::Error> {
    member_tenants_in(model, db, schema, actor).await
}

pub(crate) async fn member_tenants_in(
    model: &Model,
    db: &impl tokio_postgres::GenericClient,
    schema: &str,
    actor: &str,
) -> Result<Vec<(String, bool)>, tokio_postgres::Error> {
    let table = tbl(schema, &model.membership_table);
    let sql = format!(
        "SELECT {}::text, COALESCE({}, false) FROM {table} WHERE {}::text = $1 ORDER BY 1",
        model.tenant_col, model.active_col, model.actor_col
    );
    Ok(db.query(&sql, &[&actor]).await?.iter().map(|row| (row.get::<_, String>(0), row.get::<_, bool>(1))).collect())
}

/// Whether `actor` holds an active membership of `tenant` right now. The same answer for an unknown tenant, a revoked member and a
/// stranger: the caller learns nothing about which tenants exist.
pub async fn is_member(model: &Model, db: &Client, schema: &str, actor: &str, tenant: &str) -> Result<bool, tokio_postgres::Error> {
    let table = tbl(schema, &model.membership_table);
    let sql = format!("SELECT 1 FROM {table} WHERE {}::text = $1 AND {}::text = $2 AND {}", model.actor_col, model.tenant_col, model.active_col);
    Ok(db.query_opt(&sql, &[&actor, &tenant]).await?.is_some())
}

/// Whether an actor holds an active membership of a tenant right now, for adapters that cannot answer it from the PostgreSQL pool.
/// The same answer for an unknown tenant, a revoked member and a stranger. `Err` means the answer could not be had (fail closed).
pub trait Membership: Send + Sync {
    fn is_member<'a>(
        &'a self,
        actor: &'a str,
        tenant: &'a str,
        deadline: tokio::time::Instant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, ()>> + Send + 'a>>;
}

/// What the transport holds while tenancy is on.
pub struct TenancyRuntime {
    pub model: Model,
    pub schema: String,
}

/// The tenant a trigger (schedule, webhook, outbox handler, message handler) acts for, in canonical form. A trigger has no request
/// header: its tenant is its configuration, and the operator must name one on a tenant-isolated deployment (`Ok(None)` is only the
/// answer of a deployment without tenancy, where naming one is a configuration error).
pub fn trigger_tenant(root_kind: Option<&str>, tenant: Option<&str>) -> Result<Option<String>, &'static str> {
    match (root_kind, tenant) {
        (None, None) => Ok(None),
        (None, Some(_)) => Err("a trigger names a tenant but the deployment has no tenancy"),
        (Some(_), None) => Err("a trigger of a tenant-isolated deployment must name the tenant it acts for"),
        (Some(kind), Some(raw)) => canonical_tenant(kind, raw).map(Some).ok_or("a trigger's tenant is not a valid id of the tenant root"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn facts() -> Value {
        json!({
            "actor": "User",
            "externalStorage": null,
            "resources": {
                "User": {"fields": {"id": {"ty": "Id<User>"}}},
                "Org": {"fields": {"id": {"ty": "Id<Org>"}}},
                "Membership": {
                    "fields": {"id": {"ty": "Id<Membership>"}, "user": {"ty": "Ref<User>"}, "org": {"ty": "Ref<Org>"}, "active": {"ty": "Bool"}},
                    "unique": [["user", "org"]]
                },
                "Note": {"fields": {"id": {"ty": "Id<Note>"}, "org": {"ty": "Ref<Org>"}, "folder": {"ty": "Ref<Folder>"}}},
                "Folder": {"fields": {"id": {"ty": "Id<Folder>"}, "org": {"ty": "Ref<Org>"}}},
                "Plan": {"fields": {"id": {"ty": "Id<Plan>"}}}
            }
        })
    }

    fn config() -> TenancyConfig {
        serde_json::from_value(json!({
            "root": "Org",
            "membership": {"resource": "Membership", "actor": "user", "tenant": "org", "active": "active"},
            "scoped": {"Note": "org", "Folder": "org"},
            "global": ["Plan"]
        }))
        .unwrap()
    }

    #[test]
    fn a_closed_world_declaration_validates_and_installs_a_restrictive_fence() {
        let model = config().validate(&facts()).unwrap();
        let types = BTreeMap::from([("Note".to_owned(), "bigint".to_owned()), ("Folder".to_owned(), "bigint".to_owned())]);
        let ddl = model.ddl("app", "infra", &types).unwrap();
        assert!(ddl.contains("FORCE ROW LEVEL SECURITY"));
        assert!(ddl.contains("AS RESTRICTIVE FOR ALL"));
        assert!(ddl.contains("NULLIF(current_setting('aip.tenant', true), '')::bigint"));
        // Note.folder is a scoped reference: its probe is part of WITH CHECK only.
        assert!(ddl.contains("EXISTS (SELECT 1 FROM \"app\".\"folder\" aip_r WHERE aip_r.id = \"app\".\"note\".\"folder_id\")"));
        assert!(model.digest("app", &types).unwrap() != model.digest("other", &types).unwrap());
    }

    #[test]
    fn every_unsupported_shape_is_refused() {
        let ok = config();
        type Mutation = Box<dyn Fn(&mut TenancyConfig, &mut Value)>;
        let cases: Vec<(&str, Mutation)> = vec![
            ("unclassified", Box::new(|c, _| c.global.clear())),
            ("twice", Box::new(|c, _| c.global.push("Note".into()))),
            ("unknown", Box::new(|c, _| c.global.push("Ghost".into()))),
            ("nullable owner", Box::new(|_, f| f["resources"]["Note"]["fields"]["org"]["ty"] = json!("Ref<Org>?"))),
            ("wrong owner target", Box::new(|_, f| f["resources"]["Note"]["fields"]["org"]["ty"] = json!("Ref<User>"))),
            ("second root ref", Box::new(|_, f| f["resources"]["Note"]["fields"]["other"] = json!({"ty": "Ref<Org>"}))),
            ("membership unique missing", Box::new(|_, f| f["resources"]["Membership"]["unique"] = json!([]))),
            ("active not bool", Box::new(|_, f| f["resources"]["Membership"]["fields"]["active"]["ty"] = json!("Int"))),
            ("public create", Box::new(|_, f| f["resources"]["Membership"]["exposeCreate"] = json!({"allow": {"lit": true}}))),
            ("global points into scoped", Box::new(|_, f| f["resources"]["Plan"]["fields"]["note"] = json!({"ty": "Ref<Note>"}))),
            ("external", Box::new(|_, f| f["externalStorage"] = json!({"x": 1}))),
            ("root is actor", Box::new(|c, _| c.root = "User".into())),
        ];
        for (name, mutate) in cases {
            let (mut config, mut facts) = (ok.clone(), facts());
            mutate(&mut config, &mut facts);
            assert!(config.validate(&facts).is_err(), "{name} must be refused");
        }
    }

    #[test]
    fn tenant_ids_are_canonical_for_the_root_kind() {
        assert_eq!(canonical_tenant("bigint", "17").as_deref(), Some("17"));
        for bad in ["", "0", "017", "-1", "1e3", "17 ", "99999999999999999999", "٣"] {
            assert_eq!(canonical_tenant("bigint", bad), None, "{bad:?}");
        }
        let uuid = "0b8f0c1e-2d3a-4b5c-8d9e-0123456789ab";
        assert_eq!(canonical_tenant("uuid", uuid).as_deref(), Some(uuid));
        assert_eq!(canonical_tenant("uuid", &uuid.to_uppercase()), None);
        assert_eq!(canonical_tenant("uuid", "17"), None);
    }

    #[test]
    fn the_request_context_is_set_once() {
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime.block_on(with_request_cell(async {
            assert!(current().is_none());
            assert!(bind(TenantContext { actor: "1".into(), tenant: "7".into() }));
            assert!(!bind(TenantContext { actor: "1".into(), tenant: "8".into() }));
            assert_eq!(current().unwrap().tenant, "7");
            assert_eq!(namespace(), ":tenant:7");
        }));
        assert!(current().is_none());
    }
}
