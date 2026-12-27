pub mod backend;
pub mod blind;
pub mod external;
pub mod id_wire;
pub mod mysql_rows;
pub mod opened;
pub mod plan;
pub mod scalar;
pub mod sqlgen;

/// 서버가 정하는 묶음·조합 크기 상한. 실행기(`spike-v3-write`)가 강제하고 생성 계약이 같은 값을 싣는다.
pub mod write_limits {
    /// 묶음 하나가 담을 수 있는 연산 수. 커밋 시점 검사와 잠금이 연산 수만큼 늘기 때문이다.
    pub const BUNDLE_MAX_OPS: usize = 20;
    /// 묶음·조합 하나가 건드릴 수 있는 대상 행 수. 한 트랜잭션이 잠그는 행을 묶는다.
    pub const BUNDLE_MAX_ROWS: usize = 1000;
    /// 조합 하나가 담을 수 있는 단계 수.
    pub const COMPOSE_MAX_STEPS: usize = 10;
}

use plan::{Plan, Reject};
use std::{
    error::Error as StdError,
    fmt,
    io::Cursor,
    net::IpAddr,
    str::FromStr,
    sync::{Arc, OnceLock},
};
use tokio_postgres::{
    config::{Config, Host, SslMode},
    types::ToSql,
    Client, NoTls,
};

const MAX_CA_BUNDLE_BYTES: usize = 64 * 1024;
static DATABASE_CA_BUNDLE: OnceLock<Vec<u8>> = OnceLock::new();

#[derive(Debug)]
pub enum ConnectError {
    Policy(&'static str),
    Postgres(tokio_postgres::Error),
    TlsConfig(String),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Policy(message) => f.write_str(message),
            Self::Postgres(error) => error.fmt(f),
            Self::TlsConfig(error) => write!(f, "TLS configuration failed: {error}"),
        }
    }
}

impl StdError for ConnectError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Policy(_) => None,
            Self::Postgres(error) => Some(error),
            Self::TlsConfig(_) => None,
        }
    }
}

fn is_loopback_name(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.eq_ignore_ascii_case("localhost.")
        || host.parse::<IpAddr>().is_ok_and(|address| address.is_loopback())
}

fn is_local_target(config: &Config) -> bool {
    let hosts = config.get_hosts();
    if hosts.is_empty() {
        return false;
    }

    let hostaddrs = config.get_hostaddrs();
    hosts.iter().enumerate().all(|(index, host)| {
        let named_host_is_local = match host {
            Host::Tcp(name) => is_loopback_name(name),
            Host::Unix(_) => true,
        };
        let address_is_local = hostaddrs.get(index).is_none_or(IpAddr::is_loopback);
        named_host_is_local && address_is_local
    })
}

fn parse_ca_bundle(pem: &[u8]) -> Result<Vec<rustls::pki_types::CertificateDer<'static>>, ConnectError> {
    if pem.len() > MAX_CA_BUNDLE_BYTES {
        return Err(ConnectError::Policy("database CA bundle exceeds 64 KiB"));
    }
    let mut reader = Cursor::new(pem);
    let mut certificates = Vec::new();
    // rustls-pemfile is unmaintained (RUSTSEC-2025-0134); rustls-pki-types reads PEM and is already a dependency of rustls.
    while let Some((kind, der)) =
        rustls::pki_types::pem::from_buf(&mut reader).map_err(|error| ConnectError::TlsConfig(format!("invalid CA PEM: {error}")))?
    {
        match kind {
            rustls::pki_types::pem::SectionKind::Certificate => certificates.push(rustls::pki_types::CertificateDer::from(der)),
            _ => return Err(ConnectError::TlsConfig("CA PEM may contain certificates only".into())),
        }
    }
    if certificates.is_empty() {
        return Err(ConnectError::TlsConfig("CA PEM contains no certificates".into()));
    }
    Ok(certificates)
}

/// Install one process-wide additive CA bundle before opening database connections.
/// Public web PKI roots and rustls hostname verification remain enabled.
pub fn install_ca_bundle(pem: &[u8]) -> Result<(), ConnectError> {
    if let Some(installed) = DATABASE_CA_BUNDLE.get() {
        return if installed.as_slice() == pem { Ok(()) } else { Err(ConnectError::Policy("database CA bundle is already configured differently")) };
    }

    let certificates = parse_ca_bundle(pem)?;
    let mut validation_roots = rustls::RootCertStore::empty();
    validation_roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    for certificate in certificates {
        validation_roots.add(certificate).map_err(|error| ConnectError::TlsConfig(error.to_string()))?;
    }

    match DATABASE_CA_BUNDLE.set(pem.to_vec()) {
        Ok(()) => Ok(()),
        Err(attempted) if DATABASE_CA_BUNDLE.get().is_some_and(|installed| installed == &attempted) => Ok(()),
        Err(_) => Err(ConnectError::Policy("database CA bundle is already configured differently")),
    }
}

fn tls_connector(ca_cert_pem: Option<&[u8]>) -> Result<tokio_postgres_rustls::MakeRustlsConnect, ConnectError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let protocol_builder = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|error| ConnectError::TlsConfig(error.to_string()))?;
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if let Some(pem) = ca_cert_pem {
        for certificate in parse_ca_bundle(pem)? {
            roots.add(certificate).map_err(|error| ConnectError::TlsConfig(error.to_string()))?;
        }
    }
    let config = protocol_builder.with_root_certificates(roots).with_no_client_auth();
    Ok(tokio_postgres_rustls::MakeRustlsConnect::new(config))
}

fn spawn_driver(connection: impl std::future::Future<Output = Result<(), tokio_postgres::Error>> + Send + 'static) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        if connection.await.is_err() {
            eprintln!("AIP DB connection closed with an error");
        }
    })
}

async fn open_connection(url: &str, ca_cert_pem: Option<&[u8]>) -> Result<(Client, tokio::task::JoinHandle<()>), ConnectError> {
    let config = Config::from_str(url).map_err(ConnectError::Postgres)?;
    let local = is_local_target(&config);
    let require_tls = config.get_ssl_mode() == SslMode::Require;
    if !local && !require_tls {
        return Err(ConnectError::Policy("remote PostgreSQL connection requires sslmode=require"));
    }

    let (client, driver) = if local && !require_tls {
        let (client, connection) = config.connect(NoTls).await.map_err(ConnectError::Postgres)?;
        (client, spawn_driver(connection))
    } else {
        let (client, connection) = config.connect(tls_connector(ca_cert_pem)?).await.map_err(ConnectError::Postgres)?;
        (client, spawn_driver(connection))
    };
    Ok((client, driver))
}

pub async fn connect_with_url(url: &str) -> Result<Client, ConnectError> {
    let (client, _driver) = open_connection(url, DATABASE_CA_BUNDLE.get().map(Vec::as_slice)).await?;
    Ok(client)
}

/// Cancelling a query does not drain a silent PostgreSQL response. Keep its driver owned.
pub struct OwnedConnection {
    client: Client,
    driver: tokio::task::JoinHandle<()>,
}

impl std::ops::Deref for OwnedConnection {
    type Target = Client;
    fn deref(&self) -> &Client {
        &self.client
    }
}

impl std::ops::DerefMut for OwnedConnection {
    fn deref_mut(&mut self) -> &mut Client {
        &mut self.client
    }
}

impl Drop for OwnedConnection {
    fn drop(&mut self) {
        // Abort schedules local socket cleanup; it does not establish a database commit outcome.
        self.driver.abort();
    }
}

pub async fn connect_owned_with_url(url: &str) -> Result<OwnedConnection, ConnectError> {
    let (client, driver) = open_connection(url, DATABASE_CA_BUNDLE.get().map(Vec::as_slice)).await?;
    Ok(OwnedConnection { client, driver })
}

/// Connect with a per-call PEM CA bundle in addition to public roots. For a process-wide
/// database CA, install it once with [`install_ca_bundle`] before opening connections.
pub async fn connect_owned_with_url_and_ca(url: &str, ca_cert_pem: &[u8]) -> Result<OwnedConnection, ConnectError> {
    let (client, driver) = open_connection(url, Some(ca_cert_pem)).await?;
    Ok(OwnedConnection { client, driver })
}

/// Resolve the database used by tests. There is deliberately no built-in endpoint: a libpq-style DSN without a port reaches
/// whatever PostgreSQL listens on the default port, which is shared on developer machines.
#[cfg(feature = "test-db")]
pub fn test_database_url_from(raw: Option<&str>) -> Result<String, &'static str> {
    let raw = raw.ok_or("AIP_TEST_DATABASE_URL is required; refusing PostgreSQL defaults")?;
    aip_test_support::validate_database_url(raw)?;
    Ok(raw.to_owned())
}

#[cfg(feature = "test-db")]
pub fn test_database_url() -> String {
    test_database_url_from(std::env::var("AIP_TEST_DATABASE_URL").ok().as_deref())
        .unwrap_or_else(|reason| panic!("AIP_TEST_DATABASE_URL is unusable: {reason}"))
}

#[cfg(feature = "test-db")]
pub async fn connect() -> Client {
    connect_with_url(&test_database_url()).await.expect("테스트 PostgreSQL 연결")
}

/// 읽기 전용 트랜잭션 + statement_timeout으로 실행한다. DB 오류 원문은 호출자에게 보내지 않는다.
pub async fn execute(client: &mut Client, plan: &Plan) -> Result<Vec<serde_json::Value>, Reject> {
    let tx = client.transaction().await.map_err(|_| Reject { code: "WIRE.INTERNAL", msg: "트랜잭션 시작 실패".into() })?;
    // Policy subqueries can trigger hundreds of LLVM functions even for one row.
    // Keep compilation out of reads with at most a 2s budget; longer analytical
    // reads retain the operator's JIT preference. LOCAL also restores it on error.
    let jit = if plan.deadline_ms <= 2000 { "; SET LOCAL jit = off" } else { "" };
    tx.batch_execute(&format!("SET TRANSACTION READ ONLY; SET LOCAL statement_timeout = '{}ms'; SET LOCAL TimeZone = 'UTC'{jit}", plan.deadline_ms))
        .await
        .map_err(|_| Reject { code: "WIRE.INTERNAL", msg: "세션 설정 실패".into() })?;
    let out = rows_of(&tx, plan).await?;
    tx.commit().await.ok();
    Ok(out)
}

/// Runs a read plan inside a transaction its owner opened, so the rows include that transaction's uncommitted writes.
/// The owner keeps the isolation level, timezone and commit; the plan's own deadline is the caller's to enforce, because
/// `SET LOCAL statement_timeout` would also bound the owner's later statements.
pub async fn execute_in(tx: &tokio_postgres::Transaction<'_>, plan: &Plan) -> Result<Vec<serde_json::Value>, Reject> {
    rows_of(tx, plan).await
}

/// The server or the connection went away (admin shutdown 57P01..57P03, connection exception class 08, or a closed socket with no
/// SQLSTATE). Nothing of the statement's transaction is committed, so the caller may retry: this is an unavailable database, not an
/// internal error. A killed backend answers the next statement of a pooled connection this way.
pub fn connection_lost(e: &tokio_postgres::Error) -> bool {
    match e.code().map(|c| c.code()) {
        Some(code) => matches!(code, "57P01" | "57P02" | "57P03") || code.starts_with("08"),
        None => e.is_closed(),
    }
}

async fn rows_of(tx: &tokio_postgres::Transaction<'_>, plan: &Plan) -> Result<Vec<serde_json::Value>, Reject> {
    let params: Vec<&(dyn ToSql + Sync)> = plan.params.iter().map(|p| p as &(dyn ToSql + Sync)).collect();
    // 모든 매개변수는 text로 보내고 SQL 안에서 캐스트한다. 타입을 명시해야 식에서 쓰이지 않은 매개변수도 42P18 없이 실행된다.
    let types = vec![tokio_postgres::types::Type::TEXT; params.len()];
    let result = match tx.prepare_typed(plan.sql.as_str(), &types).await {
        Ok(statement) => tx.query(&statement, &params).await,
        Err(e) => Err(e),
    };
    let rows = match result {
        Ok(r) => r,
        Err(e) => {
            if connection_lost(&e) {
                return Err(Reject { code: "WIRE.DB_UNAVAILABLE", msg: "DB 연결을 잃음. 다시 시도 가능".into() });
            }
            let code = e.code().map(|c| c.code().to_string()).unwrap_or_default();
            return Err(match code.as_str() {
                "57014" => Reject { code: "WIRE.DEADLINE_EXCEEDED", msg: format!("{}ms 안에 끝나지 않음", plan.deadline_ms) },
                // Decimal 집계가 선언한 정밀도를 넘으면 plan::measured_subquery가 22012를 낸다. 읽기 계획에는 다른 나눗셈이 없다.
                "22012" => Reject { code: "WIRE.OUTPUT_INVALID", msg: "집계 값이 선언한 Decimal 정밀도를 넘음".into() },
                // plan::window probes one row past the declared `windowRows` bound with ln(0), which nothing else in a read plan uses.
                "2201E" => Reject { code: "WIRE.WINDOW_INPUT_EXCEEDED", msg: "window 입력 행이 선언한 windowRows 상한을 넘음".into() },
                c if c.starts_with("22") => Reject { code: "WIRE.BAD_VALUE", msg: "값 변환 실패".into() },
                // A read inside a SERIALIZABLE write extension (`ctx.data.read`) is where PostgreSQL may report the dependency; the same
                // SQLSTATEs are the retryable `WIRE.CONFLICT` for every write statement.
                "40001" | "40P01" => {
                    Reject { code: "WIRE.CONFLICT", msg: "동시 쓰기와 충돌(직렬화 실패·교착). 다시 시도 가능".into() }
                }
                _ => Reject { code: "WIRE.INTERNAL", msg: format!("실행 실패(sqlstate {code})") },
            });
        }
    };
    let mut bytes = 0usize;
    let mut out = vec![];
    for r in &rows {
        match r.get::<_, Option<String>>(0) {
            Some(s) => {
                bytes += s.len();
                if bytes > plan::MAX_OUTPUT_BYTES {
                    return Err(Reject {
                        code: "WIRE.OUTPUT_TOO_LARGE", msg: format!("응답이 {} bytes 상한을 넘음", plan::MAX_OUTPUT_BYTES)
                    });
                }
                out.push(serde_json::from_str(&s).unwrap());
            }
            None if plan.null_is_denied => return Err(Reject { code: "WIRE.ACCESS_DENIED", msg: "집계 접근 권한 없음".into() }),
            None => out.push(serde_json::Value::Null),
        }
    }
    Ok(out)
}
