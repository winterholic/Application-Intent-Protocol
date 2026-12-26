#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]
//! A MySQL 8.4 deployment served in process through the library calls the CLI uses, for the adapter's HTTP tests. One schema per
//! test process (the planner's namespace is process-wide), so a test file takes the `SERIAL` lock around each scenario.
use aip_migrate::mysql_adopt;
use aip_migrate::mysql_backend::MysqlBackend;
use aip_migrate::mysql_driver::mysql_async::{Row, prelude::Queryable};
use aip_migrate::mysql_driver::{MysqlDeploymentFence, MysqlDriver};
use serde_json::Value;
use spike_v1_fixture::{Form, load_str};
use spike_v2_read::external::{Mapping, Table};
use spike_v2_read::id_wire::IdWire;
use spike_v2_read::sqlgen;
use spike_v6_transport::auth::{AuthError, Authenticator, DurablePrincipal, Session};
use spike_v6_transport::infrastructure::Infrastructure;
use spike_v6_transport::server::ServerOptions;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// `t<actor>` is the token of durable principal `actor`. Revoking a principal is `disable(actor)`: the next verification refuses it.
#[derive(Default)]
pub struct StubAuth {
    pub disabled: std::sync::Mutex<std::collections::HashSet<i64>>,
}

impl StubAuth {
    pub fn token(actor: i64) -> String {
        format!("t{actor}")
    }
}

impl Authenticator for StubAuth {
    fn verify_session<'a>(&'a self, token: &'a str) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Session, AuthError>> + Send + 'a>> {
        Box::pin(async move {
            let actor: i64 = token.strip_prefix('t').and_then(|n| n.parse().ok()).ok_or(AuthError::Malformed)?;
            if self.disabled.lock().unwrap().contains(&actor) {
                return Err(AuthError::BadSignature);
            }
            let grant = DurablePrincipal {
                issuer: "https://issuer.test".into(),
                subject: format!("user-{actor}"),
                actor_id: actor,
                issued_at: 1,
                min_iat: 0,
            };
            Session::new_durable(grant, i64::MAX / 4)
        })
    }
}

/// Test-only DDL for the engine's field types. Real deployments bring their own tables.
pub fn ddl_for(source: &str, facts: &Value) -> Vec<String> {
    let mut statements = vec![];
    for (resource, definition) in facts["resources"].as_object().unwrap() {
        let mut columns = vec![];
        let mut constraints = vec![];
        for (field, fd) in definition["fields"].as_object().unwrap() {
            let ty = fd["ty"].as_str().unwrap();
            let base = ty.trim_end_matches('?');
            let column = sqlgen::column(facts, resource, field).unwrap();
            let uuid_key = |res: &str| facts["resources"][res]["idKind"] == "uuid";
            let sql_ty = if field == "id" && uuid_key(resource) {
                "CHAR(36) CHARACTER SET ascii COLLATE ascii_bin NOT NULL PRIMARY KEY".to_string()
            } else if field == "id" {
                "BIGINT NOT NULL AUTO_INCREMENT PRIMARY KEY".to_string()
            } else {
                let physical = if let Some(target) = base.strip_prefix("Ref<").and_then(|rest| rest.strip_suffix('>')) {
                    constraints.push(format!(
                        "CONSTRAINT `fk_{}_{column}` FOREIGN KEY (`{column}`) REFERENCES `{}` (`id`)",
                        sqlgen::snake(resource),
                        sqlgen::snake(target)
                    ));
                    if uuid_key(target) { "CHAR(36) CHARACTER SET ascii COLLATE ascii_bin".to_string() } else { "BIGINT".to_string() }
                } else if base.starts_with("Enum<") {
                    "VARCHAR(16)".to_string()
                } else if let Some(inner) = base.strip_prefix("Decimal<").and_then(|rest| rest.strip_suffix('>')) {
                    format!("DECIMAL({inner})")
                } else {
                    match base {
                        "Text" | "Email" | "Url" => "VARCHAR(255)".to_string(),
                        "Int" => "BIGINT".to_string(),
                        "Bool" => "TINYINT(1)".to_string(),
                        "Time" => "DATETIME(6)".to_string(),
                        other => panic!("test DDL has no type for {other}"),
                    }
                };
                let default = if base == "Bool" || base == "Int" { " DEFAULT 0".to_string() } else { String::new() };
                format!("{physical}{}{default}", if ty.ends_with('?') { " NULL" } else { " NOT NULL" })
            };
            columns.push(format!("`{column}` {sql_ty}"));
        }
        columns.extend(constraints);
        for (index, unique) in definition["unique"].as_array().into_iter().flatten().enumerate() {
            let fields: Vec<String> = unique
                .as_array()
                .unwrap()
                .iter()
                .map(|field| format!("`{}`", sqlgen::column(facts, resource, field.as_str().unwrap()).unwrap()))
                .collect();
            columns.push(format!("UNIQUE KEY `uq_{index}` ({})", fields.join(", ")));
        }
        statements.push(format!("CREATE TABLE `{source}`.`{}` ({}) ENGINE=InnoDB", sqlgen::snake(resource), columns.join(", ")));
    }
    // Referenced tables first.
    let mut done: Vec<String> = vec![];
    let mut ordered = vec![];
    while !statements.is_empty() {
        let before = statements.len();
        statements.retain(|statement| {
            let mine = statement.split('`').nth(3).unwrap().to_string();
            let parents: Vec<&str> = statement.split("REFERENCES `").skip(1).map(|rest| rest.split('`').next().unwrap()).collect();
            if parents.iter().all(|parent| *parent == mine || done.iter().any(|d| d == parent)) {
                done.push(mine);
                ordered.push(statement.clone());
                false
            } else {
                true
            }
        });
        assert!(statements.len() < before, "reference cycle in test DDL");
    }
    ordered
}

pub async fn http(addr: std::net::SocketAddr, path: &str, token: Option<&str>, fingerprint: &str, extra_headers: &str, body: &Value) -> (u16, Value) {
    let body = body.to_string();
    let auth = token.map(|token| format!("authorization: Bearer {token}\r\n")).unwrap_or_default();
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nhost: localhost\r\n{auth}x-aip-contract: {fingerprint}\r\n{extra_headers}content-length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut out = Vec::new();
    tokio::time::timeout(std::time::Duration::from_secs(20), stream.read_to_end(&mut out)).await.unwrap().unwrap();
    let text = String::from_utf8(out).unwrap();
    let status = text.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap_or_else(|_| panic!("not JSON: {text}")))
}

pub struct Options {
    pub meta: &'static str,
    pub source: &'static str,
    pub definition: &'static str,
    /// SQL run on the business schema before adoption; `{SOURCE}` stands for its name.
    pub seed: Vec<String>,
    pub infrastructure: Infrastructure,
}

/// Removes the operator config files of a tenant fixture when the test ends.
pub struct TempDir(pub std::path::PathBuf);
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Fixture {
    /// `service.json` of a tenant fixture, for running `aip service tenancy` again.
    pub config: Option<std::path::PathBuf>,
    pub mapping: Mapping,
    _dir: Option<TempDir>,
    pub addr: std::net::SocketAddr,
    pub contract: String,
    pub admin: MysqlDriver,
    pub facts: Value,
    pub backend: Arc<MysqlBackend>,
    pub runtime: MysqlDriver,
    pub fence: MysqlDeploymentFence,
    pub auth: Arc<StubAuth>,
    pub meta: &'static str,
    pub source: &'static str,
    pub admin_url: String,
    pub server: spike_v6_transport::server::Server,
}

impl Fixture {
    pub async fn start(options: Options) -> Self {
        Self::start_inner(options, None, None).await
    }

    /// The same deployment with the SEC-02 tenant fence installed by `aip service tenancy enable` (the migration role) and served
    /// with the tenant context on every connection. The runtime role gets what the operator guide asks for: EXECUTE and SHOW VIEW.
    pub async fn start_tenant(options: Options, declaration: Value) -> Self {
        Self::start_inner(options, Some(declaration), None).await
    }

    /// `start_tenant` with the durable-job adapter and its Node workers from `dir`.
    pub async fn start_tenant_jobs(options: Options, declaration: Value, dir: std::path::PathBuf) -> Self {
        Self::start_inner(options, Some(declaration), Some(dir)).await
    }

    async fn start_inner(options: Options, tenancy: Option<Value>, jobs_dir: Option<std::path::PathBuf>) -> Self {
        let (meta, source) = (options.meta, options.source);
        let admin_url = std::env::var("AIP_TEST_MYSQL_URL").expect("set AIP_TEST_MYSQL_URL to a run-owned MySQL 8.4 container");
        aip_test_support::validate_mysql_admin_url(&admin_url).unwrap_or_else(|reason| panic!("AIP_TEST_MYSQL_URL is unsafe: {reason}"));
        let facts = load_str(options.definition, Form::A).unwrap_or_else(|e| panic!("{e:?}")).execution;
        sqlgen::try_set_schema(meta).unwrap();
        let admin = MysqlDriver::connect(&admin_url).await.expect("admin connection");
        let mut setup = admin.pool().get_conn().await.unwrap();
        for schema in [meta, source] {
            setup.query_drop(format!("DROP DATABASE IF EXISTS `{schema}`")).await.unwrap();
        }
        setup.query_drop(format!("CREATE DATABASE `{source}`")).await.unwrap();
        for statement in ddl_for(source, &facts) {
            setup.query_drop(&statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
        }
        for statement in &options.seed {
            let statement = statement.replace("{SOURCE}", source);
            setup.query_drop(&statement).await.unwrap_or_else(|e| panic!("{statement}: {e}"));
        }
        let mut mapping = Mapping { schema: source.into(), tables: Default::default() };
        for (resource, definition) in facts["resources"].as_object().unwrap() {
            let columns = definition["fields"]
                .as_object()
                .unwrap()
                .keys()
                .map(|field| (field.clone(), sqlgen::column(&facts, resource, field).unwrap()))
                .collect();
            mapping.tables.insert(resource.clone(), Table { table: sqlgen::snake(resource), columns, shared_pk_without_fk: false });
        }
        setup.query_drop("DROP USER IF EXISTS 'aip_t_writer'@'%'").await.unwrap();
        setup.query_drop("CREATE USER 'aip_t_writer'@'%' IDENTIFIED BY 'writer_test_only'").await.unwrap();
        setup.query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE ON `{meta}`.* TO 'aip_t_writer'@'%'")).await.unwrap();
        setup
            .query_drop(format!("GRANT SELECT, INSERT, UPDATE, DELETE, CREATE TEMPORARY TABLES ON `{source}`.* TO 'aip_t_writer'@'%'"))
            .await
            .unwrap();
        drop(setup);
        let plan = mysql_adopt::plan_external(&admin_url, meta, &facts, &mapping, "decimal").await.unwrap_or_else(|e| panic!("plan: {e}"));
        let digest = plan["digest"].as_str().unwrap();
        mysql_adopt::adopt_external(&admin_url, meta, &facts, &mapping, "decimal", digest).await.unwrap_or_else(|e| panic!("adopt: {e}"));
        let mut tenant_config = None;
        let mut tenant_dir = None;
        if let Some(declaration) = &tenancy {
            let dir = std::env::temp_dir().join(format!("aip-mysql-tenancy-{meta}-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let mapping_path = dir.join("mapping.json");
            std::fs::write(&mapping_path, serde_json::to_string(&mapping).unwrap()).unwrap();
            let config = dir.join("service.json");
            std::fs::write(
                &config,
                serde_json::json!({
                    "schema": meta, "database_adapter": "mysql", "database_url_env": "AIP_TEST_MYSQL_URL", "external_mapping": mapping_path,
                    "rate_limit": null, "tenancy": declaration,
                    "auth": {"issuer": "https://issuer.test", "audience": "aip", "jwks": {"kind": "file", "path": "jwks.json"}}
                })
                .to_string(),
            )
            .unwrap();
            let enabled = aip_service::run(aip_service::Command::Tenancy { config: config.clone(), command: aip_service::TenancyCommand::Enable })
                .await
                .unwrap_or_else(|e| panic!("tenancy enable: {e}"));
            assert_eq!(enabled["ok"], true, "{enabled}");
            let mut grants = admin.pool().get_conn().await.unwrap();
            grants.query_drop(format!("GRANT EXECUTE, SHOW VIEW ON `{meta}`.* TO 'aip_t_writer'@'%'")).await.unwrap();
            tenant_config = Some(config);
            tenant_dir = Some(TempDir(dir));
        }
        let host = admin_url.split_once('@').unwrap().1.split('/').next().unwrap();
        let runtime_url = format!("mysql://aip_t_writer:writer_test_only@{host}/{source}");
        let deployment = mysql_adopt::deployment(&runtime_url, meta, &facts, &mapping, "decimal").await.unwrap_or_else(|e| panic!("deployment: {e}"));
        let runtime = MysqlDriver::from_url(&runtime_url).unwrap().with_tenant_fence(tenancy.is_some());
        let fence =
            MysqlDeploymentFence::new(meta, source, &deployment.source_tables, &deployment.facts_digest, &deployment.structure_digest).unwrap();
        let backend = Arc::new(MysqlBackend::new(runtime.clone(), fence.clone()));
        backend.check_server_profile().await.expect("MySQL 8.4 strict profile");
        let wire = IdWire::DecimalString;
        let deployed = deployment.facts;
        let contract = if jobs_dir.is_some() {
            spike_v5_sdk::contract_fingerprint_with_all_extensions(&deployed, wire)
        } else {
            spike_v5_sdk::contract_fingerprint_with_apply(&deployed, wire)
        };
        let auth = Arc::new(StubAuth::default());
        let mut infrastructure = options.infrastructure;
        if let Some(declaration) = &tenancy {
            let declared: spike_v6_transport::tenancy::TenancyConfig = serde_json::from_value(declaration.clone()).unwrap();
            let model = declared.validate_external(&deployed).unwrap_or_else(|e| panic!("tenancy declaration: {e}"));
            let tenant_fence = aip_service::mysql_tenancy::fence(&model);
            aip_service::mysql_tenancy::verify(&runtime, meta, &deployed, &mapping, &tenant_fence).await.unwrap_or_else(|e| panic!("verify: {e}"));
            infrastructure.tenant_membership =
                Some(Arc::new(aip_service::mysql_tenancy::MysqlMembership::new(runtime.clone(), meta, &deployed, &model)));
            infrastructure.tenancy = Some(Arc::new(spike_v6_transport::tenancy::TenancyRuntime { model, schema: meta.to_owned() }));
        }
        if infrastructure.rate_limit.is_some() || !infrastructure.rate_policies.is_empty() {
            infrastructure.rate_store = Some(Arc::new(aip_migrate::mysql_rate::MysqlRateStore::new(runtime.clone(), meta).unwrap()));
        }
        // A trigger needs the same worker configuration the served binary hands the listener.
        let extensions =
            jobs_dir.clone().map(|dir| spike_v6_transport::server::ReadExtensions { lang: spike_v6_transport::server::WorkerLang::Node, dir });
        if let Some(dir) = jobs_dir {
            aip_service::mysql_tenancy::attach_jobs_for_tests(
                &mut infrastructure,
                runtime.clone(),
                fence.clone(),
                meta,
                deployment.facts_digest.clone(),
                &deployed,
                wire,
                backend.clone(),
                dir,
            )
            .await
            .unwrap_or_else(|e| panic!("jobs: {e}"));
        }
        let server = spike_v6_transport::server::listen_relational_with_extensions(
            deployed.clone(),
            wire,
            "127.0.0.1:0".parse().unwrap(),
            backend.clone(),
            extensions,
            ServerOptions::default(),
            infrastructure,
            Some(auth.clone()),
        )
        .await
        .expect("listen");
        Fixture {
            config: tenant_config,
            mapping,
            _dir: tenant_dir,
            addr: server.address,
            contract,
            admin,
            facts: deployed,
            backend,
            runtime,
            fence,
            auth,
            meta,
            source,
            admin_url,
            server,
        }
    }

    pub async fn post(&self, path: &str, actor: Option<i64>, body: &Value) -> Value {
        self.post_with(path, actor, "", body).await.1
    }

    pub async fn post_with(&self, path: &str, actor: Option<i64>, headers: &str, body: &Value) -> (u16, Value) {
        let token = actor.map(StubAuth::token);
        http(self.addr, path, token.as_deref(), &self.contract, headers, body).await
    }

    pub async fn sql(&self, sql: &str) -> Vec<Vec<Option<String>>> {
        let mut conn = self.admin.pool().get_conn().await.unwrap();
        let rows: Vec<Row> = conn.query(sql).await.unwrap();
        rows.into_iter().map(|row| (0..row.len()).map(|i| row.get::<Option<String>, _>(i).unwrap_or(None)).collect()).collect()
    }

    pub async fn count(&self, sql: &str) -> i64 {
        self.sql(sql).await[0][0].clone().unwrap().parse().unwrap()
    }
}
