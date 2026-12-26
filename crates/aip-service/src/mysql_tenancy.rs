//! SEC-02 on MySQL: the tenant fence of an adopted MySQL deployment.
//!
//! MySQL has no row-level security, so the fence is part of the SQL the adapter generates: every statement names the engine view of a
//! resource (`aip_meta.note`), and `aip service tenancy enable` replaces the view of each scoped resource with one that only
//! shows and accepts rows of the request's active tenant while the request's actor holds an active membership of it
//! (`WITH CASCADED CHECK OPTION` keeps writes inside that set; an owner column therefore cannot move to another tenant). The
//! tenant and actor reach the views through two stored functions reading session variables, which the adapter sets on every connection
//! it leases (`MysqlDriver::with_tenant_fence`). A connection without them sees no scoped row.
//!
//! The runtime role needs `EXECUTE` on the AIP schema (the views call the functions) and `SHOW VIEW` (the startup check reads the
//! installed definitions back and compares them with a seal made at install time). Design:
//! plan-docs/decisions/SEC-02-mysql-tenancy-2026-12-26-claude.md.
use super::*;
use aip_migrate::mysql_driver::{MysqlDriver, mysql_async};
use aip_migrate::mysql_external::{
    ACTOR_FUNCTION, MembershipFence, SEAL_FUNCTION, ScopedFence, TENANT_FUNCTION, TenantFence, plain_scoped_view_statements, scoped_view_statements,
};
use mysql_async::prelude::Queryable;
use sha2::{Digest, Sha256};
use spike_v2_read::external::Mapping;
use spike_v6_transport::tenancy::{Membership, Model};
use std::collections::BTreeMap;
use std::time::Duration;

const DB_TIMEOUT: Duration = Duration::from_secs(5);

fn hex(bytes: impl AsRef<[u8]>) -> String {
    bytes.as_ref().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The model of a MySQL deployment (an adopted external one).
pub(crate) fn model(config: &Config, facts: &Value) -> Result<Model, Value> {
    let declared = config.tenancy.as_ref().ok_or_else(|| error("TENANCY_UNAVAILABLE", "service.json에 tenancy 설정이 없음"))?;
    declared.validate_external(facts).map_err(|message| error("BAD_TENANCY", &format!("tenancy 설정 오류: {message}")))
}

pub fn fence(model: &Model) -> TenantFence {
    let membership = &model.config.membership;
    TenantFence {
        numeric_tenant: model.root_kind() != "uuid",
        membership: MembershipFence {
            resource: membership.resource.clone(),
            actor: membership.actor.clone(),
            tenant: membership.tenant.clone(),
            active: membership.active.clone(),
        },
        scoped: model
            .config
            .scoped
            .iter()
            .map(|(resource, owner)| (resource.clone(), ScopedFence { owner: owner.clone(), refs: model.scoped_references(resource).to_vec() }))
            .collect(),
    }
}

/// What the install is expected to produce for this declaration.
struct Expected {
    views: Vec<(String, String)>,
    declaration: String,
}

fn expected(meta: &str, facts: &Value, mapping: &Mapping, fence: &TenantFence) -> Result<Expected, Value> {
    let views = scoped_view_statements(meta, facts, mapping, fence).map_err(|e| error("TENANCY_FAILED", &format!("tenant view 생성 실패: {e}")))?;
    let mut hash = Sha256::new();
    for statement in TenantFence::function_statements(meta) {
        hash.update(statement.as_bytes());
        hash.update([0]);
    }
    for (_, statement) in &views {
        hash.update(statement.as_bytes());
        hash.update([0]);
    }
    Ok(Expected { views, declaration: hex(hash.finalize()) })
}

type Definitions = BTreeMap<String, (String, String, String)>;

/// Check option, security type and body of every scoped view as the server stores them now. (A function body is visible only to
/// roles with SHOW_ROUTINE, so the functions are checked by behavior in `verify`.)
async fn read_definitions(conn: &mut mysql_async::Conn, meta: &str, fence: &TenantFence) -> Result<Definitions, Value> {
    let mut found = Definitions::new();
    let views: Vec<(String, Option<String>, String, String)> = conn
        .exec("SELECT TABLE_NAME, VIEW_DEFINITION, CHECK_OPTION, SECURITY_TYPE FROM information_schema.VIEWS WHERE TABLE_SCHEMA = ?", (meta,))
        .await
        .map_err(|_| error("TENANCY_FAILED", "view 정의 조회 실패"))?;
    for (name, definition, check, security) in views {
        if fence.scoped.keys().any(|resource| aip_migrate::mysql_external::view_name(resource) == name) {
            found.insert(format!("view:{name}"), (check, security, definition.unwrap_or_default()));
        }
    }
    Ok(found)
}

fn seal(declaration: &str, definitions: &Definitions) -> String {
    let mut hash = Sha256::new();
    hash.update(declaration.as_bytes());
    for (name, (check, security, body)) in definitions {
        for part in [name, check, security, body] {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
    }
    hex(hash.finalize())
}

async fn install(conn: &mut mysql_async::Conn, meta: &str, facts: &Value, mapping: &Mapping, fence: &TenantFence) -> Result<String, Value> {
    let expected = expected(meta, facts, mapping, fence)?;
    let fail = |what: &str| error("TENANCY_FAILED", &format!("{what} 실패(migration 역할의 CREATE ROUTINE·CREATE VIEW·DROP 권한 확인)"));
    for statement in TenantFence::function_statements(meta) {
        conn.query_drop(statement).await.map_err(|_| fail("tenant 함수 생성"))?;
    }
    for (_, statement) in &expected.views {
        conn.query_drop(statement.as_str()).await.map_err(|_| fail("tenant view 생성"))?;
    }
    let definitions = read_definitions(conn, meta, fence).await?;
    let seal = seal(&expected.declaration, &definitions);
    conn.query_drop(format!("DROP FUNCTION IF EXISTS `{meta}`.`{SEAL_FUNCTION}`")).await.map_err(|_| fail("seal 갱신"))?;
    conn.query_drop(format!(
        "CREATE FUNCTION `{meta}`.`{SEAL_FUNCTION}`() RETURNS CHAR(64) CHARACTER SET ascii NO SQL SQL SECURITY DEFINER RETURN '{seal}'"
    ))
    .await
    .map_err(|_| fail("seal 생성"))?;
    Ok(expected.declaration)
}

/// Startup check (and `status`): the fence installed in the database is exactly the one this declaration produces.
pub async fn verify(driver: &MysqlDriver, meta: &str, facts: &Value, mapping: &Mapping, fence: &TenantFence) -> Result<(), String> {
    let expected = expected(meta, facts, mapping, fence).map_err(|e| e["message"].as_str().unwrap_or("tenancy 선언 오류").to_owned())?;
    let mut conn = driver.get_conn_with_timeout().await.map_err(|_| "tenancy: DB 연결 실패".to_owned())?;
    let stored: Option<String> = conn.query_first(format!("SELECT `{meta}`.`{SEAL_FUNCTION}`()")).await.map_err(|_| {
        "tenancy가 켜지지 않음 또는 런타임 역할에 EXECUTE가 없음(`aip service tenancy enable`, 런타임 역할에 EXECUTE 부여)".to_owned()
    })?;
    let definitions = read_definitions(&mut conn, meta, fence).await.map_err(|_| "tenancy 정의 조회 실패".to_owned())?;
    if definitions.len() != fence.scoped.len() {
        return Err("tenancy 정의가 일부 없음(`aip service tenancy enable`을 다시 실행)".into());
    }
    if let Some(name) = definitions.iter().find(|(_, (_, _, body))| body.is_empty()).map(|(name, _)| name) {
        return Err(format!("tenancy 정의를 읽을 수 없음: {name}(런타임 역할에 SHOW VIEW·EXECUTE 필요)"));
    }
    if let Some(name) =
        definitions.iter().find(|(name, (check, security, _))| name.starts_with("view:") && (check != "CASCADED" || security != "INVOKER"))
    {
        return Err(format!("tenancy view가 변조됨: {}", name.0));
    }
    // The two functions must answer exactly what the adapter put into the session variables, and nothing without them.
    let probe: Option<(Option<String>, Option<String>)> = {
        conn.query_drop("SET @aip_tenant = 'probe-tenant', @aip_actor = 'probe-actor'").await.map_err(|_| "tenancy 함수 확인 실패".to_owned())?;
        conn.query_first(format!("SELECT `{meta}`.`{TENANT_FUNCTION}`(), `{meta}`.`{ACTOR_FUNCTION}`()"))
            .await
            .map_err(|_| "tenancy 함수 확인 실패".to_owned())?
    };
    if probe != Some((Some("probe-tenant".into()), Some("probe-actor".into()))) {
        return Err("tenancy 함수가 세션 변수와 다르게 답함(변조됨, `aip service tenancy enable`을 다시 실행)".into());
    }
    conn.query_drop("SET @aip_tenant = NULL, @aip_actor = NULL").await.map_err(|_| "tenancy 함수 확인 실패".to_owned())?;
    if stored.as_deref() != Some(seal(&expected.declaration, &definitions).as_str()) {
        return Err("tenancy 정의가 선언과 다르거나 설치 뒤 바뀌었음(설정이 바뀌었으면 `aip service tenancy enable`을 다시 실행)".into());
    }
    Ok(())
}

/// Active-membership answer from the database, the same for an unknown tenant, a revoked member and a stranger.
pub struct MysqlMembership {
    driver: MysqlDriver,
    sql: String,
}

impl MysqlMembership {
    pub fn new(driver: MysqlDriver, meta: &str, facts: &Value, model: &Model) -> Self {
        let m = &model.config.membership;
        let column = |field: &str| format!("`{}`", sqlgen::column(facts, &m.resource, field).unwrap_or_default().replace('`', "``"));
        let sql = format!(
            "SELECT 1 FROM `{meta}`.`{}` t WHERE CAST(t.{} AS CHAR) = ? AND CAST(t.{} AS CHAR) = ? AND t.{} <> 0 LIMIT 1",
            sqlgen::snake(&m.resource),
            column(&m.actor),
            column(&m.tenant),
            column(&m.active)
        );
        Self { driver, sql }
    }
}

impl Membership for MysqlMembership {
    fn is_member<'a>(
        &'a self,
        actor: &'a str,
        tenant: &'a str,
        deadline: tokio::time::Instant,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<bool, ()>> + Send + 'a>> {
        Box::pin(async move {
            let work = async {
                let mut conn = self.driver.get_conn_with_timeout().await.map_err(|_| ())?;
                let row: Option<i64> = conn.exec_first(self.sql.as_str(), (actor, tenant)).await.map_err(|_| ())?;
                Ok(row.is_some())
            };
            tokio::time::timeout_at(deadline, work).await.map_err(|_| ())?
        })
    }
}

/// `aip service tenancy enable|status|disable` for a MySQL deployment. Runs with the migration role.
pub(crate) async fn run(config: Config, command: TenancyCommand) -> Result<Value, Value> {
    let meta = config.schema.clone();
    let mapping = external_mapping(&config)?.ok_or_else(|| error("EXTERNAL_MAPPING_REQUIRED", "external_mapping 설정이 필요함"))?;
    let url = migrate_database_url(&config)?;
    let driver = super::mysql_service::driver_for(&config, &url)?;
    let work = async {
        let mut conn = driver.get_conn_with_timeout().await.map_err(|_| error("DB_CONNECT", "DB 연결 실패"))?;
        let facts: Value = conn
            .query_first::<String, _>(format!("SELECT facts FROM `{meta}`.`aip_migrate_meta` WHERE singleton = 1"))
            .await
            .map_err(|_| error("TENANCY_FAILED", "배포 facts 읽기 실패(adopt-external --apply 먼저)"))?
            .and_then(|text| serde_json::from_str(&text).ok())
            .ok_or_else(|| error("TENANCY_FAILED", "배포 facts 없음(adopt-external --apply 먼저)"))?;
        let model = model(&config, &facts)?;
        let fence = fence(&model);
        match command {
            TenancyCommand::Enable => {
                let digest = install(&mut conn, &meta, &facts, &mapping, &fence).await?;
                Ok(json!({
                    "ok": true, "digest": digest, "scoped": model.scoped_resources().collect::<Vec<_>>(), "root": model.config.root,
                    "note": "런타임 역할에 AIP schema의 EXECUTE와 SHOW VIEW를 부여해야 서버가 시작됨",
                }))
            }
            TenancyCommand::Disable => {
                for statement in plain_scoped_view_statements(&meta, &facts, &mapping, &fence)
                    .map_err(|e| error("TENANCY_FAILED", &format!("view 생성 실패: {e}")))?
                {
                    conn.query_drop(statement).await.map_err(|_| error("TENANCY_FAILED", "tenant view 되돌리기 실패"))?;
                }
                for name in [TENANT_FUNCTION, ACTOR_FUNCTION, SEAL_FUNCTION] {
                    conn.query_drop(format!("DROP FUNCTION IF EXISTS `{meta}`.`{name}`"))
                        .await
                        .map_err(|_| error("TENANCY_FAILED", "tenant 함수 삭제 실패"))?;
                }
                Ok(json!({"ok": true, "disabled": true}))
            }
            TenancyCommand::Status => {
                let verdict = verify(&driver, &meta, &facts, &mapping, &fence).await;
                Ok(json!({"ok": true, "installed": verdict.is_ok(), "detail": verdict.err()}))
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30) + DB_TIMEOUT, work).await.map_err(|_| error("TENANCY_FAILED", "tenancy 작업 기한 초과"))?
}

/// Attaches the MySQL durable-job adapter to a test server (the adapter itself is crate-private). Worker files come from `dir`.
#[doc(hidden)]
#[allow(clippy::too_many_arguments)]
pub async fn attach_jobs_for_tests(
    infrastructure: &mut spike_v6_transport::infrastructure::Infrastructure,
    driver: MysqlDriver,
    fence: aip_migrate::mysql_driver::MysqlDeploymentFence,
    meta: &str,
    facts_digest: String,
    facts: &Value,
    wire: spike_v2_read::id_wire::IdWire,
    backend: std::sync::Arc<aip_migrate::mysql_backend::MysqlBackend>,
    dir: std::path::PathBuf,
) -> Result<(), Value> {
    let workers = spike_v6_transport::server::ReadExtensions { lang: spike_v6_transport::server::WorkerLang::Node, dir };
    let jobs = super::mysql_jobs::MysqlJobs::new(
        driver,
        fence,
        meta.to_owned(),
        facts_digest,
        std::sync::Arc::new(facts.clone()),
        wire,
        backend,
        workers,
        None,
        infrastructure,
    )?
    .with_file_uploads(true);
    jobs.check_storage().await.map_err(|_| error("JOB_STORAGE_NOT_READY", "MySQL job 저장소 미준비"))?;
    infrastructure.relational_jobs = Some(std::sync::Arc::new(jobs));
    Ok(())
}
