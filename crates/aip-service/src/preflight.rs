//! FINAL-04: one deployment pre-flight and one adapter support table.
//!
//! Three places used to decide "can this configuration be served by this adapter and this binary": `serve` (PostgreSQL),
//! `mysql_service::serve` and the encryption refusal of the MySQL path. Each carried its own copy of the rule and its own message,
//! and a definition author learned the answer at start or at the first request. This module owns the one table (`SECTIONS` for
//! the operator configuration, and the registry of `spike_v5_sdk::public_catalog` for what a definition declares) and both the start
//! gates and `aip service preflight` read it, so they cannot disagree.
//!
//! The report is machine readable (`aip-preflight/1`). It never prints a value of a secret or a connection string.
use super::*;
use spike_v5_sdk::public_catalog::features_in_use;
use std::collections::BTreeSet;

pub(crate) const SCHEMA: &str = "aip-preflight/1";

/// A row of SUPPORT.md (`product/SUPPORT.md`, "지원 범위 표") or a statement outside the table.
#[derive(Clone, Copy)]
pub(crate) struct Support {
    pub row: Option<u8>,
    /// `supported`, `conditional`, `excluded` or `not-classified` (SUPPORT.md says nothing about this feature as such).
    pub level: &'static str,
    pub note: &'static str,
}

const fn row(row: u8, level: &'static str) -> Support {
    Support { row: Some(row), level, note: "" }
}
const fn outside(level: &'static str, note: &'static str) -> Support {
    Support { row: None, level, note }
}

/// One operator configuration section (`service.json`) with the adapters that implement it.
pub(crate) struct Section {
    pub id: &'static str,
    pub key: &'static str,
    pub title: &'static str,
    pub adapters: &'static [Adapter],
    /// Feature ids of the public registry this section turns on; their adapters must agree with `adapters` (a test checks it).
    pub registry: &'static [&'static str],
    /// A cargo feature the section needs in addition to the adapter's, and whether this binary has it.
    pub cargo: Option<(&'static str, bool)>,
    pub support: Support,
    /// Infrastructure for the configured mode, without evaluating provider readiness.
    pub infra: fn(&Config) -> &'static [&'static str],
    pub present: fn(&Config) -> bool,
    /// The refusal an adapter that does not implement the section gets: stable code and the sentence an operator reads.
    pub refusals: &'static [(Adapter, &'static str, &'static str)],
    pub fix: &'static str,
}

const PG: &[Adapter] = &[Adapter::Postgres];
const PG_MYSQL: &[Adapter] = &[Adapter::Postgres, Adapter::Mysql];
const MYSQL: &[Adapter] = &[Adapter::Mysql];

const INTEGRATION_RETRY_REFUSAL: &str = "integrations[].retry(제공자 응답 상태로 job 재시도)는 PostgreSQL 배포에서만 지원함: MySQL/MariaDB의 job effect journal은 이 재시도 표시를 아직 갖지 않음";
const PRIVACY_REFUSAL: &str = "privacy(본인 확인·동의·export·erase)는 PostgreSQL 배포에서만 지원함";

/// Order matters: it is the order the start gates report in.
pub(crate) const SECTIONS: &[Section] = &[
    Section {
        id: "config.credentials",
        key: "credentials",
        title: "Password login served by the service itself (/auth/*)",
        adapters: MYSQL,
        registry: &[],
        cargo: None,
        support: outside("excluded", "SUPPORT.md 지원하지 않는 것: 로그인, 가입, refresh는 외부 IdP가 처리한다"),
        infra: |_| &["MySQL auth store", "signing_key_file whose public key is in auth.jwks"],
        present: |c| c.credentials.is_some(),
        refusals: &[(
            Adapter::Postgres,
            "CREDENTIALS_UNSUPPORTED",
            "credentials(비밀번호 로그인)는 MySQL adapter에서만 지원하며 PostgreSQL 배포는 외부 IdP를 사용함",
        )],
        fix: "PostgreSQL 배포는 credentials 섹션을 지우고 외부 IdP(auth.jwks)로 로그인한다",
    },
    Section {
        id: "config.accounts",
        key: "accounts",
        title: "Built-in account provider: signup, login, refresh sessions, mailbox proof and API keys (/auth/*)",
        adapters: PG,
        registry: &[],
        cargo: None,
        support: outside("not-classified", "product/ACCOUNTS.md: PostgreSQL 배포의 내장 계정 provider(AUTH-01~04). SUPPORT.md 표의 행이 아니다"),
        infra: |_| {
            &[
                "PostgreSQL account tables in the infrastructure schema (`aip service provision`)",
                "signing_key_file whose public key is in auth.jwks (token session mode; cookie mode issues no token)",
            ]
        },
        present: |c| c.accounts.is_some(),
        refusals: &[
            (
                Adapter::Mysql,
                "ACCOUNTS_UNSUPPORTED",
                "accounts(내장 계정 provider)는 PostgreSQL 배포에서만 지원함: MySQL 배포의 비밀번호 로그인은 `credentials` 호환 설정이다",
            ),
            (
                Adapter::Mariadb,
                "ACCOUNTS_UNSUPPORTED",
                "accounts(내장 계정 provider)는 PostgreSQL 배포에서만 지원함: MySQL 배포의 비밀번호 로그인은 `credentials` 호환 설정이다",
            ),
        ],
        fix: "accounts 섹션을 지우거나 PostgreSQL adapter로 배포한다",
    },
    Section {
        id: "config.privacy",
        key: "privacy",
        title: "Identity verification, consent, export and erase (SEC-13, SEC-14)",
        adapters: PG,
        registry: &["security.identity-verification", "security.consent", "security.export-erase"],
        cargo: None,
        support: outside("not-classified", "SUPPORT.md PostgreSQL 17 한정 절. 표의 행이 아니다"),
        infra: |_| &["PostgreSQL privacy tables (`aip service privacy enable`)"],
        present: |c| c.privacy.is_some(),
        refusals: &[(Adapter::Mysql, "PRIVACY_UNSUPPORTED", PRIVACY_REFUSAL), (Adapter::Mariadb, "PRIVACY_UNSUPPORTED", PRIVACY_REFUSAL)],
        fix: "privacy 섹션을 지우거나 PostgreSQL adapter로 배포한다",
    },
    Section {
        id: "config.tenancy",
        key: "tenancy",
        title: "Automatic tenant isolation fence (SEC-02)",
        adapters: PG_MYSQL,
        registry: &[],
        cargo: None,
        support: row(13, "conditional"),
        infra: |_| &["row-level-security fence installed by `aip service tenancy enable`"],
        present: |c| c.tenancy.is_some(),
        refusals: &[(Adapter::Mariadb, "TENANCY_UNSUPPORTED", "tenancy(자동 tenant 격리)는 PostgreSQL과 MySQL 배포에서만 지원함")],
        fix: "tenancy 섹션을 지우거나 PostgreSQL 또는 MySQL adapter로 배포한다",
    },
    Section {
        id: "config.objects",
        key: "objects",
        title: "Large-object storage (local, S3, GCS)",
        adapters: PG,
        registry: &[],
        cargo: None,
        support: outside("excluded", "SUPPORT.md PostgreSQL 17 한정 절: 1.0이 보장하는 기능으로 쓰지 않는다"),
        infra: |_| &["object store directory or S3/GCS bucket", "PostgreSQL object ledger"],
        present: |c| c.objects.is_some(),
        refusals: &[(
            Adapter::Mysql,
            "DB_ADAPTER_UNSUPPORTED",
            "MySQL adapter는 `objects` 설정을 아직 지원하지 않음: 객체 저장소 metadata가 PostgreSQL에 있음",
        )],
        fix: "objects 섹션을 지우거나 PostgreSQL adapter로 배포한다",
    },
    Section {
        id: "config.broker",
        key: "broker",
        title: "Kafka / RabbitMQ broker routes",
        adapters: PG,
        registry: &[],
        cargo: Some(("external-brokers", cfg!(feature = "external-brokers"))),
        support: outside("excluded", "SUPPORT.md PostgreSQL 17 한정 절: external-brokers feature가 필요해 출시 묶음에 없다"),
        infra: |_| &["Kafka or RabbitMQ broker", "PostgreSQL broker offsets and outbox"],
        present: |c| c.broker.is_some(),
        refusals: &[(
            Adapter::Mysql,
            "DB_ADAPTER_UNSUPPORTED",
            "MySQL adapter는 `broker` 설정을 아직 지원하지 않음: broker offset·outbox가 PostgreSQL에 있음",
        )],
        fix: "broker 섹션을 지우거나, `--features external-brokers`로 소스 빌드한 PostgreSQL 배포를 쓴다",
    },
    Section {
        id: "config.rag",
        key: "rag",
        title: "RAG index and answer routes",
        adapters: PG,
        registry: &[],
        cargo: None,
        support: outside("not-classified", "SUPPORT.md에 행이 없다"),
        // An explicitly search-only corpus does not need an answer
        // provider. Configured answer providers still require their own
        // setup even when no corpus currently references them.
        infra: |c| {
            if c.rag.as_ref().is_some_and(|rag| {
                !rag.corpora.is_empty()
                    && !rag.embedding_providers.is_empty()
                    && rag.answer_providers.is_empty()
                    && rag.corpora.iter().all(|corpus| corpus.answer_provider.is_none())
            }) {
                &["PostgreSQL JSONB vector store", "embedding provider"]
            } else {
                &["PostgreSQL JSONB vector store", "embedding and answer provider"]
            }
        },
        present: |c| c.rag.is_some(),
        refusals: &[(
            Adapter::Mysql,
            "DB_ADAPTER_UNSUPPORTED",
            "MySQL adapter는 `rag` 설정을 아직 지원하지 않음: RAG 색인이 PostgreSQL JSONB vector 저장소에 있음",
        )],
        fix: "rag 섹션을 지우거나 PostgreSQL adapter로 배포한다",
    },
    Section {
        id: "config.static_mounts",
        key: "static_mounts",
        title: "Static directory hosting",
        adapters: PG,
        registry: &[],
        cargo: None,
        support: outside("not-classified", "SUPPORT.md에 행이 없다"),
        infra: |_| &["server directory"],
        present: |c| !c.static_mounts.is_empty(),
        refusals: &[(
            Adapter::Mysql,
            "DB_ADAPTER_UNSUPPORTED",
            "MySQL adapter는 `static_mounts` 설정을 아직 지원하지 않음: 정적 mount는 아직 연결하지 않음",
        )],
        fix: "static_mounts를 지우거나 PostgreSQL adapter로 배포한다",
    },
    Section {
        id: "config.file_mounts",
        key: "file_mounts",
        title: "Managed file download mounts",
        adapters: PG,
        registry: &[],
        cargo: None,
        support: outside("not-classified", "SUPPORT.md에 행이 없다"),
        infra: |_| &["PostgreSQL managed files"],
        present: |c| !c.file_mounts.is_empty(),
        refusals: &[(
            Adapter::Mysql,
            "DB_ADAPTER_UNSUPPORTED",
            "MySQL adapter는 `file_mounts` 설정을 아직 지원하지 않음: MySQL 관리 파일 mount 경로는 아직 연결하지 않음",
        )],
        fix: "file_mounts를 지우거나 PostgreSQL adapter로 배포한다",
    },
    // The sections below are implemented by every served adapter. They are listed so the report says what is configured and how it is
    // classified; none of them refuses an adapter.
    Section {
        id: "config.workers",
        key: "workers",
        title: "Node/Python worker runtime for extensions and durable jobs",
        adapters: PG_MYSQL,
        registry: &["expose.extension", "operation.job"],
        cargo: None,
        support: row(16, "conditional"),
        infra: |_| &["extension directory", "node or python3 runtime", "Linux bubblewrap or macOS sandbox-exec isolation"],
        present: |c| c.workers.is_some(),
        refusals: &[],
        fix: "",
    },
    Section {
        id: "config.integration_retry",
        key: "workers.integrations[].retry",
        title: "Provider statuses a durable job retries for one integration (D-8b)",
        adapters: PG,
        registry: &[],
        cargo: None,
        support: outside("not-classified", "product/MANAGED-EXECUTION.md: PostgreSQL 배포의 integration별 상태 재시도. SUPPORT.md 표의 행이 아니다"),
        infra: |_| &["workers", "durable job store in PostgreSQL"],
        present: |c| c.workers.as_ref().is_some_and(|workers| workers.integrations.iter().any(|item| item.retry.is_some())),
        refusals: &[
            (Adapter::Mysql, "INTEGRATION_RETRY_UNSUPPORTED", INTEGRATION_RETRY_REFUSAL),
            (Adapter::Mariadb, "INTEGRATION_RETRY_UNSUPPORTED", INTEGRATION_RETRY_REFUSAL),
        ],
        fix: "integrations[].retry를 지우거나 PostgreSQL adapter로 배포한다. MySQL/MariaDB의 job은 제공자 응답 상태로 재시도하지 않으므로 확장이 상태를 읽고 `ctx.retryLater`를 던진다",
    },
    Section {
        id: "config.triggers",
        key: "schedules",
        title: "Schedules, webhooks, outbox and message handlers that start durable jobs",
        adapters: PG_MYSQL,
        registry: &["operation.job"],
        cargo: None,
        support: row(17, "conditional"),
        infra: |_| &["durable job store", "workers"],
        present: |c| !c.schedules.is_empty() || !c.webhooks.is_empty() || !c.outbox_handlers.is_empty() || !c.message_handlers.is_empty(),
        refusals: &[],
        fix: "",
    },
    Section {
        id: "config.rate_policies",
        key: "rate_policies",
        title: "Tenant, action, global and cost rate policies (SEC-12)",
        adapters: PG_MYSQL,
        registry: &[],
        cargo: None,
        support: outside("not-classified", "SUPPORT.md에 행이 없다"),
        infra: |_| &["rate store in the selected database"],
        present: |c| !c.rate_policies.is_empty(),
        refusals: &[],
        fix: "",
    },
    Section {
        id: "config.rollout",
        key: "rollout",
        title: "Operator rollout gates (OPS-11)",
        adapters: PG_MYSQL,
        registry: &[],
        cargo: None,
        support: outside("not-classified", "SUPPORT.md에 행이 없다"),
        infra: |_| &["rollout generations table in the selected database"],
        present: |c| c.rollout.is_some(),
        refusals: &[],
        fix: "",
    },
    Section {
        id: "config.compatibility",
        key: "compatibility",
        title: "Operator-approved coexistence of two adjacent contract versions (OPS-01)",
        adapters: PG_MYSQL,
        registry: &[],
        cargo: None,
        support: outside(
            "not-classified",
            "SUPPORT.md 14행은 구버전 클라이언트 동시 지원이 없다고 적는다. 이 섹션은 운영자가 승인한 인접 두 버전의 예외다",
        ),
        infra: |_| &["manifest from `aip service compat-plan` that matches the verified deployment marker"],
        present: |c| c.compatibility.is_some(),
        refusals: &[],
        fix: "",
    },
    Section {
        id: "config.user_oauth",
        key: "user_oauth",
        title: "Authorization-code links to users' accounts at external providers (HTTP-06)",
        adapters: PG_MYSQL,
        registry: &[],
        cargo: None,
        support: outside("not-classified", "SUPPORT.md에 행이 없다"),
        infra: |_| &["external OAuth provider", "link store in the selected database"],
        present: |c| c.user_oauth.is_some(),
        refusals: &[],
        fix: "",
    },
    Section {
        id: "config.file_scan",
        key: "file_scan",
        title: "Quarantine and malware scanning of managed-file buckets (RT-05)",
        adapters: PG_MYSQL,
        registry: &[],
        cargo: None,
        support: outside("not-classified", "SUPPORT.md에 행이 없다"),
        infra: |_| &["scanner endpoint", "quarantine table in the selected database"],
        present: |c| c.file_scan.is_some(),
        refusals: &[],
        fix: "",
    },
    Section {
        id: "config.observability",
        key: "otlp",
        title: "OTLP export and /metrics",
        adapters: PG_MYSQL,
        registry: &[],
        cargo: None,
        support: row(18, "conditional"),
        // Export and scrape are separately enabled; do not tell an
        // operator that configuring either one requires the other.
        infra: |c| match (c.otlp.is_some(), c.metrics.is_some()) {
            (true, false) => &["OTLP collector"],
            (false, true) => &["scrape token"],
            _ => &["OTLP collector", "scrape token"],
        },
        present: |c| c.otlp.is_some() || c.metrics.is_some(),
        refusals: &[],
        fix: "",
    },
];

/// A problem found before the server starts. `code` is the code `serve` answers with, so a pre-flight and a start agree.
pub(crate) struct Problem {
    pub scope: &'static str,
    pub id: String,
    pub code: String,
    pub message: String,
    pub fix: String,
}

impl Problem {
    fn new(scope: &'static str, id: &str, code: &str, message: impl Into<String>, fix: impl Into<String>) -> Self {
        Self { scope, id: id.to_owned(), code: code.to_owned(), message: message.into(), fix: fix.into() }
    }

    pub(crate) fn into_error(self) -> Value {
        error(&self.code, &self.message)
    }

    fn json(&self) -> Value {
        json!({"scope":self.scope,"id":self.id,"code":self.code,"message":self.message,"fix":self.fix})
    }
}

fn section_problem(section: &Section, adapter: Adapter) -> Option<Problem> {
    if section.adapters.contains(&adapter) {
        return None;
    }
    // A section that lists no refusal for this adapter still has to refuse it. The generic code is the one the MySQL path always used.
    let (code, message) = section.refusals.iter().find(|(a, _, _)| *a == adapter).map_or(
        ("DB_ADAPTER_UNSUPPORTED", format!("{}는 `{}` 설정을 지원하지 않음", adapter.name(), section.key)),
        |(_, code, message)| (*code, (*message).to_owned()),
    );
    Some(Problem::new("adapter", section.id, code, message, section.fix))
}

/// The operator configuration an adapter does not implement, in the order the start gates always reported it. `serve` of both
/// adapters returns the first entry.
/// Shared static auth admission. Keep it separate from adapter support:
/// selecting a supported adapter does not establish a valid issuer or key source.
pub(crate) fn auth_shape_problem(config: &Config) -> Option<Problem> {
    config.auth.validate_shape().err().map(|failure| failure.reason.to_owned()).or_else(|| crate::idp_config::check(config).err()).map(|reason| {
        Problem::new(
            "config",
            "config.auth",
            "AUTH_CONFIG",
            format!("인증 설정 오류: {reason}"),
            "auth.issuer, auth.audience, auth.jwks, auth.issuers, auth.route_policies, auth.provisioning 또는 accounts.issuer 설정을 고친다",
        )
    })
}

pub(crate) fn config_gate(config: &Config, adapter: Adapter) -> Vec<Problem> {
    let mut problems: Vec<Problem> = SECTIONS.iter().filter(|s| (s.present)(config)).filter_map(|s| section_problem(s, adapter)).collect();
    if let Err(e) = spike_v6_transport::admission::validate_policies(&config.rate_policies) {
        problems.push(Problem::new(
            "config",
            "config.rate_policies",
            "BAD_CONFIG",
            format!("rate_policies 설정 오류: {e}"),
            "rate_policies의 형식과 한도를 고친다",
        ));
    }
    if config.tenancy.is_none() && config.rate_policies.iter().any(|policy| policy.scope == spike_v6_transport::admission::PolicyScope::Tenant) {
        problems.push(Problem::new(
            "config",
            "config.rate_policies",
            "BAD_CONFIG",
            "rate_policies의 tenant scope는 tenancy 설정이 있어야 함",
            "tenancy 섹션을 추가하거나 tenant scope 정책을 지운다",
        ));
    }
    problems
}

/// What this binary lacks for the selected adapter and the configured sections: the cargo feature, not the code.
pub(crate) fn build_gate(config: &Config, adapter: Adapter) -> Option<Problem> {
    if let Some(section) = SECTIONS.iter().find(|s| (s.present)(config) && s.cargo.is_some_and(|(_, built)| !built)) {
        let (feature, _) = section.cargo.expect("checked");
        if section.key == "broker" {
            return Some(Problem::new(
                "build",
                section.id,
                "BROKER_FEATURE_DISABLED",
                "broker 설정을 사용하려면 external-brokers feature로 빌드해야 함",
                section.fix,
            ));
        }
        return Some(Problem::new(
            "build",
            section.id,
            "FEATURE_DISABLED",
            format!("{} 설정을 사용하려면 {feature} feature로 빌드해야 함", section.key),
            section.fix,
        ));
    }
    if let Some(("mysql", false)) = adapter.build() {
        return Some(mysql_feature_problem());
    }
    None
}

fn mysql_feature_problem() -> Problem {
    Problem::new(
        "build",
        "adapter.mysql",
        "DB_ADAPTER_FEATURE_DISABLED",
        "MySQL/MariaDB adapter를 사용하려면 mysql feature로 빌드해야 함",
        "`cargo build --features mysql`로 소스에서 빌드한다. 출시 묶음(bin/aip)에는 이 feature가 없다",
    )
}

/// What a definition needs that the adapter lacks (field encryption is a PostgreSQL feature; sealing, blind-index search, key
/// metadata and rekey have no MySQL implementation).
pub(crate) fn facts_gate(facts: &Value, adapter: Adapter) -> Vec<Problem> {
    let mut problems = Vec::new();
    if encryption_runtime::requirements(facts).encrypted && adapter != Adapter::Postgres {
        problems.push(Problem::new(
            "adapter",
            "field.encryption",
            "ENCRYPTION_ADAPTER_UNSUPPORTED",
            "암호화 필드는 PostgreSQL adapter에서만 지원함. MySQL/MariaDB 배포는 encrypted 필드를 서빙하지 않음",
            "encrypted 필드를 정의에서 지우거나 PostgreSQL adapter로 배포한다",
        ));
    }
    problems
}

/// The registry's answer: the definition features that the adapter does not implement. The registry is the public feature catalog
/// (`aip service catalog --public`), so an author sees the same table the SDK and `/capabilities` publish.
pub(crate) fn definition_adapter_problems(facts: &Value, adapter: Adapter) -> Vec<Problem> {
    let registry = registry();
    features_in_use(facts)
        .into_iter()
        .filter_map(|(id, names)| {
            let entry = registry.get(id.as_str())?;
            if entry.adapters.iter().any(|a| a == adapter.name()) {
                return None;
            }
            let supported = entry.adapters.join(", ");
            Some(Problem::new(
                "adapter",
                &id,
                "FEATURE_ADAPTER_UNSUPPORTED",
                format!(
                    "정의가 `{id}`({})를 쓰지만 {} adapter는 이 기능을 구현하지 않음. 지원 adapter: {supported}",
                    names.join(", "),
                    adapter.name()
                ),
                format!(
                    "{} 사용을 정의에서 지우거나 {supported} adapter로 배포한다. 에뮬레이션하지 않고 시작 또는 첫 요청에서 거부된다",
                    names.first().map_or("", String::as_str)
                ),
            ))
        })
        .collect()
}

struct RegistryEntry {
    title: String,
    source: String,
    adapters: Vec<String>,
}

fn registry() -> std::collections::BTreeMap<String, RegistryEntry> {
    spike_v5_sdk::public_catalog::feature_registry()
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|f| {
            Some((
                f["id"].as_str()?.to_owned(),
                RegistryEntry {
                    title: f["title"].as_str()?.to_owned(),
                    source: f["source"].as_str()?.to_owned(),
                    adapters: f["adapters"].as_array()?.iter().filter_map(|a| a.as_str().map(str::to_owned)).collect(),
                },
            ))
        })
        .collect()
}

/// How SUPPORT.md classifies a registry feature. Features with no row are `not-classified`; the report says so instead of guessing.
pub(crate) fn support_of(id: &str) -> Support {
    match id {
        "expose.read" | "expose.aggregate" | "expose.apply" => row(4, "supported"),
        "expose.create" | "expose.compose" | "expose.upsert" | "expose.report" | "expose.window" => {
            Support { row: Some(4), level: "not-classified", note: "별도 opt-in 경로. 정식 지원 판정은 바뀌지 않았다" }
        }
        "aggregate.count-public" => row(9, "conditional"),
        "expose.extension"
        | "operation.read"
        | "operation.access.read"
        | "operation.access.create"
        | "operation.access.apply"
        | "operation.access.http"
        | "operation.access.files"
        | "operation.access.events"
        | "operation.access.mongo"
        | "operation.access.redis" => row(16, "conditional"),
        "operation.job"
        | "operation.workflow"
        | "operation.workflow.fan-out"
        | "operation.workflow.wait"
        | "operation.workflow.compensate"
        | "operation.priority"
        | "operation.queue"
        | "jobs.queue-pools"
        | "jobs.signal"
        | "jobs.settle" => row(17, "conditional"),
        _ => outside("not-classified", "SUPPORT.md에 이 기능의 행이 없다"),
    }
}

fn support_json(support: Support) -> Value {
    json!({"row":support.row,"level":support.level,"note":support.note})
}

fn string_set(values: impl IntoIterator<Item = String>) -> BTreeSet<String> {
    values.into_iter().collect()
}

/// `http.<name>` and `model.<name>` grants of the definition.
fn declared_grants(facts: &Value, prefix: &str) -> BTreeSet<String> {
    string_set(
        facts["operations"]
            .as_object()
            .into_iter()
            .flatten()
            .flat_map(|(_, operation)| operation["access"].as_object().into_iter().flatten())
            .filter_map(|(grant, _)| grant.strip_prefix(prefix).map(str::to_owned)),
    )
}

/// The requirements that tie the definition to the configuration. Each is something the server only notices at start or at the first
/// request (`WIRE.NOT_AVAILABLE` for a route it did not enable).
/// What `serve` does not refuse but the preflight blocks. `serve` collects these before it starts and writes them once on stderr, as one JSON
/// line each with the preflight's own code and fix, only after the `listening` event. A refused start keeps its stderr to the single error
/// line callers parse. Today this is the job or worker implementation declared without a `workers` section.
pub(crate) fn startup_warnings(config: &Config, facts: &Value) -> Vec<Value> {
    cross_checks(config, facts)
        .into_iter()
        .filter(|problem| problem.code == "WORKERS_REQUIRED")
        .map(|problem| json!({"event": "startup_warning", "level": "warn", "code": problem.code, "message": problem.message, "fix": problem.fix}))
        .collect()
}

pub(crate) fn emit_startup_warnings(warnings: &[Value]) {
    for warning in warnings {
        eprintln!("{warning}");
    }
}

fn cross_checks(config: &Config, facts: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    let used = features_in_use(facts);
    let declares_jobs = used.contains_key("operation.job");
    let implementations = worker_extensions(facts);
    if (declares_jobs || !implementations.is_empty()) && config.workers.is_none() {
        let what = if declares_jobs { "durable job" } else { "worker 구현" };
        problems.push(Problem::new(
            "config",
            "config.workers",
            "WORKERS_REQUIRED",
            format!(
                "정의가 {what}을 선언하지만 service.json에 workers 설정이 없음. 서버는 시작하지만 해당 경로는 첫 요청에서 WIRE.NOT_AVAILABLE로 거부됨"
            ),
            "service.json에 `workers`(directory, language)를 추가한다",
        ));
    }
    if let Some(workers) = &config.workers {
        let integrations: BTreeSet<&str> = workers.integrations.iter().map(|i| i.name.as_str()).collect();
        for name in declared_grants(facts, "http.") {
            if !integrations.contains(name.as_str()) {
                problems.push(Problem::new(
                    "config",
                    "operation.access.http",
                    "INTEGRATION_NOT_CONFIGURED",
                    format!("정의가 `http.{name}`을 선언하지만 workers.integrations에 같은 이름이 없음"),
                    format!("workers.integrations에 name이 `{name}`인 항목을 추가하거나 정의의 http.{name} 선언을 지운다"),
                ));
            }
        }
        let models: BTreeSet<&str> = workers.models.iter().map(|m| m.name.as_str()).collect();
        for name in declared_grants(facts, "model.") {
            if !models.contains(name.as_str()) {
                problems.push(Problem::new(
                    "config",
                    "operation.access.model",
                    "MODEL_NOT_CONFIGURED",
                    format!("정의가 `model.{name}`을 선언하지만 workers.models에 같은 이름이 없음"),
                    format!("workers.models에 name이 `{name}`인 항목을 추가하거나 정의의 model.{name} 선언을 지운다"),
                ));
            }
        }
        if !workers.directory.is_dir() {
            problems.push(Problem::new(
                "environment",
                "config.workers",
                "WORKERS_DIRECTORY_MISSING",
                "workers.directory가 디렉터리가 아님(설정 파일 위치 기준 상대 경로로 해석한 결과)",
                "extension 모듈이 있는 디렉터리를 만들거나 workers.directory를 고친다",
            ));
        }
    }
    if let Some((code, message)) = encryption_runtime::configuration_refusal(facts, config.encryption.as_ref(), config.encryption_index.as_ref()) {
        problems.push(Problem::new(
            "config",
            "field.encryption",
            code,
            message,
            "service.json의 encryption(및 lookup eq 필드의 encryption_index)을 설정한다",
        ));
    }
    problems
}

/// The validations the transport runs before it listens, run on the same built objects without opening a socket.
fn static_infrastructure(config: &Config, facts: &Value) -> Vec<Problem> {
    let mut problems = Vec::new();
    let start = |what: &str, message: String| {
        Problem::new("config", what, "SERVER_CONFIG", format!("서버 시작 설정 검증 실패: {message}"), "service.json의 해당 섹션을 고친다")
    };
    let infrastructure = match build_preflight_infrastructure(config) {
        Ok(infrastructure) => infrastructure,
        Err(e) => {
            problems.push(Problem::new(
                "config",
                "config.infrastructure",
                e["code"].as_str().unwrap_or("BAD_CONFIG"),
                e["message"].as_str().unwrap_or("설정 오류").to_owned(),
                "service.json의 해당 섹션을 고친다(메시지가 섹션 이름을 가리킨다)",
            ));
            return problems;
        }
    };
    // The server's own list of what a start refuses, not a copy of it (FINAL-03).
    for (section, message) in spike_v6_transport::server::static_infrastructure_problems(&infrastructure, facts, config.wire.id_wire()) {
        problems.push(start(section, message));
    }
    // The server's readiness check needs a running runtime; what the definition alone can say is whether it declares a job at all.
    if !infrastructure.triggers.is_empty() && !spike_v1_fixture::jobs::declares_jobs(facts) {
        problems.push(start("config.triggers", "schedules and webhooks require durable jobs, workers and authentication".to_owned()));
    }
    if let Err(message) = spike_v6_transport::job_pools::plan(facts, infrastructure.job_pools.as_ref(), infrastructure.resource_limits.jobs) {
        problems.push(start("config.job_pools", message));
    }
    problems
}

/// Prepare the operational infrastructure for serve, without opening a socket
/// or database. This may initialize a configured local object store.
pub(crate) fn build_static_infrastructure(config: &Config) -> Result<spike_v6_transport::infrastructure::Infrastructure, Value> {
    build_configured_infrastructure(config, false)
}

/// Offline and live preflight only inspect local provider paths. The same
/// static transport checks do not require an initialized local object store.
fn build_preflight_infrastructure(config: &Config) -> Result<spike_v6_transport::infrastructure::Infrastructure, Value> {
    build_configured_infrastructure(config, true)
}

fn build_configured_infrastructure(config: &Config, preflight: bool) -> Result<spike_v6_transport::infrastructure::Infrastructure, Value> {
    let mut infrastructure = if preflight { infrastructure::build_for_preflight(config)? } else { infrastructure::build(config)? };
    let mut built =
        triggers::build(&config.schedules, &config.webhooks, &config.outbox_handlers, &config.auth.issuer, &|name| secrets::var(name).ok())
            .map_err(|message| error("TRIGGER_CONFIG", message))?;
    built.messages = triggers::build_message_handlers(&config.message_handlers, &config.auth.issuer);
    infrastructure.triggers = Arc::new(built);
    infrastructure.job_policies = triggers::build_job_policies(&config.job_policies).map_err(|message| error("JOB_POLICY_CONFIG", message))?;
    infrastructure.job_backoffs = triggers::build_job_backoffs(&config.job_policies).map_err(|message| error("JOB_POLICY_CONFIG", message))?;
    infrastructure.file_policies = build_file_policies(&config.file_policies)?;
    infrastructure.file_scan = file_scan_config::build(config.file_scan.as_ref())?;
    Ok(infrastructure)
}

/// The configuration and infrastructure a definition feature needs beyond its adapter. The checks that enforce them are
/// `cross_checks` and `static_infrastructure`; this is what the report says about them.
fn requires_of(id: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match id {
        "expose.extension" | "operation.read" => (&["workers"], &["extension directory", "node or python3 and an isolation launcher on the host"]),
        "operation.job"
        | "operation.workflow"
        | "operation.workflow.fan-out"
        | "operation.workflow.wait"
        | "operation.workflow.compensate"
        | "operation.priority"
        | "operation.queue"
        | "jobs.signal"
        | "jobs.settle"
        | "jobs.queue-pools" => (
            &["workers"],
            &["durable job store in the selected database", "extension directory", "node or python3 and an isolation launcher on the host"],
        ),
        "operation.stream" => (&["workers"], &["extension directory", "node or python3 and an isolation launcher on the host"]),
        "operation.access.http" | "operation.stream.outbound" => {
            (&["workers.integrations"], &["the provider endpoint named by each `http.<name>` grant"])
        }
        "operation.access.model" | "operation.stream.model" => {
            (&["workers.models", "workers.integrations"], &["a streaming model endpoint per `model.<name>` grant"])
        }
        "operation.access.files" => (&["workers"], &["managed file store in the selected database"]),
        "field.encryption" => (
            &["encryption", "encryption_index (for `lookup: eq` fields)"],
            &["key material from the operator's key source", "PostgreSQL encryption metadata tables"],
        ),
        "security.identity-verification" | "security.consent" | "security.export-erase" => {
            (&["privacy"], &["PostgreSQL privacy tables (`aip service privacy enable`)"])
        }
        _ => (&[], &[]),
    }
}

#[allow(clippy::too_many_arguments)]
fn feature_entry(
    config_checked: bool,
    id: &str,
    title: &str,
    source: &str,
    support: Support,
    adapter: Adapter,
    adapters: &[&str],
    names: &[String],
    unmet: &[&Problem],
) -> Value {
    let supported = adapters.iter().any(|a| *a == adapter.name());
    let built = adapter.build().is_none_or(|(_, built)| built);
    let (config, infra) = requires_of(id);
    // Without a configuration only the adapter and the build can be judged; saying `ready` would claim more than was checked.
    let activatable = if !supported || !built || !unmet.is_empty() {
        json!(false)
    } else if config_checked || config.is_empty() {
        json!(true)
    } else {
        Value::Null
    };
    let status = if !unmet.is_empty() || !supported || !built {
        "blocked"
    } else if config_checked || config.is_empty() {
        "ready"
    } else {
        "declared"
    };
    json!({
        "id": id,
        "title": title,
        "source": source,
        "support": support_json(support),
        "usedBy": names,
        "adapters": adapters,
        "adapterSupported": supported,
        "builtIn": built,
        "requires": {"config": config, "infrastructure": infra},
        "activatable": activatable,
        "status": status,
        "unmet": unmet.iter().map(|p| p.json()).collect::<Vec<_>>(),
    })
}

fn section_entry(section: &Section, config: &Config, adapter: Adapter, unmet: &[&Problem]) -> Value {
    let present = (section.present)(config);
    let supported = section.adapters.contains(&adapter);
    let built = section.cargo.is_none_or(|(_, built)| built) && adapter.build().is_none_or(|(_, built)| built);
    json!({
        "id": section.id,
        "title": section.title,
        "source": "operator",
        "configKey": section.key,
        "registryFeatures": section.registry,
        "support": support_json(section.support),
        "configured": present,
        "adapters": section.adapters.iter().map(|a| a.name()).collect::<Vec<_>>(),
        "adapterSupported": supported,
        "cargoFeature": section.cargo.map(|(name, built)| json!({"name":name,"built":built})),
        "builtIn": built,
        "requires": {"infrastructure": (section.infra)(config)},
        "activatable": supported && built && unmet.is_empty(),
        "status": if !unmet.is_empty() { "blocked" } else if !present { "unused" } else { "ready" },
        "unmet": unmet.iter().map(|p| p.json()).collect::<Vec<_>>(),
    })
}

fn binary_json() -> Value {
    json!({"version":env!("CARGO_PKG_VERSION"),"features":{"mysql":cfg!(feature = "mysql"),"external-brokers":cfg!(feature = "external-brokers")}})
}

/// What a definition alone can say, without a configuration: for each adapter, the features of the definition it does not
/// implement and whether this binary can serve the adapter at all.
fn adapter_matrix(facts: &Value) -> Value {
    let mut out = serde_json::Map::new();
    for adapter in Adapter::ALL {
        if adapter == Adapter::Mariadb {
            out.insert(
                adapter.name().to_owned(),
                json!({
                    "built": adapter.build().is_none_or(|(_, built)| built),
                    "cargoFeature": "mysql",
                    "commands": adapter.commands(),
                    "definitionSupported": false,
                    "servable": false,
                    "unsupported": [{"id":"adapter.mariadb","code":"DB_ADAPTER_UNSUPPORTED","message":adapter::MARIADB_UNSUPPORTED}],
                }),
            );
            continue;
        }
        let problems = definition_adapter_problems(facts, adapter);
        let mut gate: Vec<Problem> = facts_gate(facts, adapter);
        gate.extend(problems);
        out.insert(
            adapter.name().to_owned(),
            json!({
                "built": adapter.build().is_none_or(|(_, built)| built),
                "cargoFeature": adapter.build().map(|(name, _)| name),
                "commands": adapter.commands(),
                "definitionSupported": gate.is_empty(),
                "servable": gate.is_empty() && adapter.build().is_none_or(|(_, built)| built),
                "unsupported": gate.iter().map(|p| json!({"id":p.id,"code":p.code,"message":p.message})).collect::<Vec<_>>(),
            }),
        );
    }
    Value::Object(out)
}

fn sdk_json(facts: &Value, wire: Wire) -> Value {
    let mut out = serde_json::Map::new();
    for (name, lang) in [("typescript", BindingLanguage::Ts), ("python", BindingLanguage::Python)] {
        // Generation is pure; running it here finds a definition the SDK generator cannot express before `aip service gen` is part of a build.
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| generate_binding(facts, "@aip/sdk", wire, lang, false)));
        out.insert(
            name.to_owned(),
            match result {
                Ok(Ok((_, fingerprint))) => json!({"ok":true,"fingerprint":fingerprint,"support":support_json(row(7, "supported"))}),
                Ok(Err(e)) => json!({"ok":false,"error":e}),
                Err(_) => json!({"ok":false,"error":{"code":"SDK_GENERATION_FAILED","message":"binding generation panicked"}}),
            },
        );
    }
    Value::Object(out)
}

pub(crate) struct Request {
    pub file: PathBuf,
    pub config: Option<PathBuf>,
    pub adapter: Option<String>,
    pub live: bool,
}

/// `aip service preflight`. The report is always a document; `ok:false` means at least one blocking problem. A definition or
/// configuration that cannot be loaded is reported as the problem it is, together with everything else that can still be checked.
pub(crate) async fn run(request: Request) -> Result<Value, Value> {
    let mut blocking: Vec<Problem> = Vec::new();
    let mut report = json!({"schema":SCHEMA,"binary":binary_json()});
    let mut warnings: Vec<Value> = Vec::new();
    let mut features: Vec<Value> = Vec::new();

    let mut selected = Adapter::Postgres;
    let mut adapter_source = "default";
    if let Some(flag) = &request.adapter {
        selected = Adapter::parse(flag).ok_or_else(|| error("BAD_ARGUMENT", "--adapter는 postgres, mysql 또는 mariadb여야 함"))?;
        adapter_source = "flag";
    }

    let facts = match load(&request.file, false) {
        Ok(checked) => {
            warnings = checked.advisories.iter().map(diagnostics::advisory_json).collect();
            Some(checked.output.execution)
        }
        Err(e) => {
            blocking.push(Problem::new(
                "definition",
                "definition.check",
                e["code"].as_str().unwrap_or("DEF.INVALID_DEFINITION"),
                "정의 검사 실패: definition.error의 diagnostics를 고친다",
                "`aip service check FILE`이 같은 진단을 낸다",
            ));
            report["definition"] = json!({"ok":false,"error":e});
            None
        }
    };

    let mut config: Option<Config> = None;
    if let Some(path) = &request.config {
        match effective_config::load(path) {
            Ok((loaded, effective)) => {
                report["effectiveConfig"] = effective;
                config = Some(loaded);
            }
            Err(e) => blocking.push(Problem::new(
                "config",
                "config.load",
                e["code"].as_str().unwrap_or("BAD_CONFIG"),
                e["message"].as_str().unwrap_or("설정을 읽을 수 없음").to_owned(),
                "service.json을 고친다. 메시지가 키와 위치를 가리키며 값은 출력하지 않는다",
            )),
        }
    }
    if let Some(config) = &config {
        blocking.extend(auth_shape_problem(config));
        match adapter::resolve(config) {
            Ok(resolved) => {
                if request.adapter.is_some() && resolved != selected {
                    blocking.push(Problem::new(
                        "config",
                        "adapter.selection",
                        "DB_ADAPTER_MISMATCH",
                        format!("--adapter {}와 설정이 고른 adapter {}가 다름", selected.name(), resolved.name()),
                        "--adapter를 빼거나 설정과 같은 값을 준다",
                    ));
                }
                selected = resolved;
                adapter_source = "config";
            }
            Err(e) => blocking.push(Problem::new(
                "config",
                "adapter.selection",
                e["code"].as_str().unwrap_or("BAD_CONFIG"),
                e["message"].as_str().unwrap_or("adapter를 정할 수 없음").to_owned(),
                "database_adapter, database_adapter_env와 DB URL의 scheme을 같게 맞춘다",
            )),
        }
    }
    report["target"] = json!({"adapter":selected.name(),"source":adapter_source,"commands":selected.commands(),"configChecked":config.is_some()});

    // What this binary and this adapter cannot do at all.
    match &config {
        Some(config) => blocking.extend(build_gate(config, selected)),
        None => {
            if let Some(("mysql", false)) = selected.build() {
                blocking.push(mysql_feature_problem());
            }
        }
    }
    if selected == Adapter::Mariadb {
        blocking.push(Problem::new(
            "adapter",
            "adapter.mariadb",
            "DB_ADAPTER_UNSUPPORTED",
            adapter::MARIADB_UNSUPPORTED,
            "MySQL 8.4 또는 PostgreSQL을 쓴다. MariaDB는 catalog introspection만 허용된다",
        ));
    }
    if selected == Adapter::Mysql && config.as_ref().is_some_and(|c| c.external_mapping.is_none()) {
        blocking.push(Problem::new(
            "config",
            "config.external_mapping",
            "EXTERNAL_MAPPING_REQUIRED",
            "MySQL adapter는 기존 업무 DB 채택만 지원하므로 external_mapping 설정이 필요함",
            "`aip service introspect`로 mapping을 만들고 service.json의 external_mapping에 지정한다",
        ));
    }

    // Operator configuration the adapter does not implement.
    let mut section_problems: Vec<Problem> = config.as_ref().map(|c| config_gate(c, selected)).unwrap_or_default();
    // Requirements that tie the definition to the configuration; shown on the section they concern and on the features that need it.
    let mut pending: Vec<Problem> = Vec::new();

    if let Some(facts) = &facts {
        report["definition"] = json!({"ok":true,"executionDigest":spike_v1_fixture::digest(facts),"advisoryCount":warnings.len()});
        report["adapters"] = adapter_matrix(facts);
        let registry = registry();
        let adapter_problems = definition_adapter_problems(facts, selected);
        let encryption_problems = facts_gate(facts, selected);
        let mut cross = Vec::new();
        let mut infra = Vec::new();
        if let Some(config) = &config {
            cross = cross_checks(config, facts);
            infra = static_infrastructure(config, facts);
        }
        for (id, names) in features_in_use(facts) {
            let Some(entry) = registry.get(&id) else { continue };
            // A requirement on a configuration section (`config.workers`) belongs to every feature that needs that section.
            let needs = requires_of(&id).0;
            let unmet: Vec<&Problem> = adapter_problems
                .iter()
                .chain(cross.iter())
                .chain(infra.iter())
                .filter(|p| {
                    p.id == id || p.id.strip_prefix("config.").is_some_and(|section| needs.iter().any(|n| n.split('.').next() == Some(section)))
                })
                .collect();
            let adapters: Vec<&str> = entry.adapters.iter().map(String::as_str).collect();
            features.push(feature_entry(config.is_some(), &id, &entry.title, &entry.source, support_of(&id), selected, &adapters, &names, &unmet));
        }
        if encryption_runtime::requirements(facts).encrypted {
            let unmet: Vec<&Problem> = encryption_problems.iter().chain(cross.iter().filter(|p| p.id == "field.encryption")).collect();
            features.push(feature_entry(
                config.is_some(),
                "field.encryption",
                "Encrypted fields: sealing, blind-index search, key metadata and rekey",
                "definition",
                outside("not-classified", "SUPPORT.md PostgreSQL 17 한정 절: 제품 활성화와 운영 rekey gate는 닫혀 있다"),
                selected,
                &["postgres"],
                &[],
                &unmet,
            ));
        }
        blocking.extend(adapter_problems);
        blocking.extend(encryption_problems);
        if let Some(config) = &config
            && let Err(reason) = crate::idp_config::check_against_facts(config, facts)
        {
            blocking.push(Problem::new(
                "config",
                "config.auth",
                "AUTH_CONFIG",
                format!("인증 설정 오류: {reason}"),
                "auth.route_policies의 actions를 정의가 선언한 resource, 전이, 집계, extension, operation 이름으로 고친다",
            ));
        }
        pending.extend(cross);
        pending.extend(infra);
        // Advice, never a blocking problem: calls in the extension sources that the definition's `access` will refuse at run time.
        if let Some(workers) = config.as_ref().and_then(|c| c.workers.as_ref()) {
            warnings
                .extend(extension_scan::undeclared_access(facts, &workers.directory, &workers.language).iter().map(extension_scan::Finding::warning));
        }

        report["sdk"] = sdk_json(facts, config.as_ref().map_or(Wire::Decimal, |c| c.wire));
        for (name, entry) in report["sdk"].as_object().into_iter().flatten() {
            if entry["ok"] == false {
                blocking.push(Problem::new(
                    "sdk",
                    &format!("sdk.{name}"),
                    entry["error"]["code"].as_str().unwrap_or("SDK_GENERATION_FAILED"),
                    "정의에서 SDK binding을 만들 수 없음",
                    "`aip service gen`의 오류를 고친다",
                ));
            }
        }
        if selected == Adapter::Postgres && config.as_ref().is_none_or(|c| c.external_mapping.is_none()) {
            let support = support_json(row(15, "conditional"));
            match aip_migrate::creation("aip_preflight", facts) {
                Ok(_) => report["initCompatibility"] = json!({"checked":true,"ok":true,"support":support}),
                Err(e) => {
                    report["initCompatibility"] = json!({"checked":true,"ok":false,"error":e,"support":support});
                    blocking.push(Problem::new(
                        "migration",
                        "migration.init",
                        e["code"].as_str().unwrap_or("BAD_FACTS"),
                        e["message"].as_str().unwrap_or("관리형 init과 호환되지 않음").to_owned(),
                        "정의를 PostgreSQL 관리형 init이 만들 수 있는 모양으로 고친다(`aip service check --for-postgres-init`와 같은 판단)",
                    ));
                }
            }
        }
    }

    if let Some(config) = &config {
        for section in SECTIONS {
            let unmet: Vec<&Problem> = section_problems.iter().chain(pending.iter()).filter(|p| p.id == section.id).collect();
            if (section.present)(config) || !unmet.is_empty() {
                features.push(section_entry(section, config, selected, &unmet));
            }
        }
        blocking.append(&mut section_problems);
        blocking.append(&mut pending);
        if matches!(&config.objects, Some(infrastructure::ObjectsConfig::Local { .. })) {
            warnings.push(json!({
                "code": "LOCAL_OBJECT_READINESS_NOT_CHECKED",
                "message": "local 객체 저장소의 실제 쓰기 가능 여부·quota lock 초기화는 preflight에서 확인하지 않음",
                "fix": "실제 serve 시작 및 배포 환경에서 local 객체 저장소의 준비 상태를 확인한다",
            }));
        }
        if request.live {
            live(config, facts.as_ref(), selected, &mut report, &mut blocking, &mut warnings).await;
        }
    } else if request.live {
        blocking.push(Problem::new("config", "live", "CONFIG_REQUIRED", "--live는 --config가 필요함", "--config service.json을 함께 준다"));
    }

    features.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
    report["features"] = Value::Array(features);
    report["warnings"] = Value::Array(warnings);
    report["blocking"] = Value::Array(blocking.iter().map(Problem::json).collect());
    report["ok"] = json!(blocking.is_empty());
    if blocking.is_empty() { Ok(report) } else { Err(report) }
}

/// For every `Int` field whose declared range is new or different from the deployed one: how many existing rows lie outside it.
/// A range on an integer is a rule for new writes, not a database constraint, so a migration neither checks nor changes these rows.
/// Read only, one bounded query per field (`statement_timeout` 3s); a table too large to count in that time reports `outOfRange: null`.
async fn range_check(url: &str, schema: &str, facts: &Value) -> Vec<Value> {
    let simple = |name: &str| !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let mut out = Vec::new();
    if !simple(schema) {
        return out;
    }
    let Ok(Ok(db)) = tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_owned_with_url(url)).await else {
        return out;
    };
    // No baseline (not deployed yet, or a marker that cannot be used) means no existing row can be compared with a range.
    let caller = deployed::Caller { code: "PREFLIGHT_LIVE", unreadable: "배포 marker를 읽을 수 없음" };
    let deployed = deployed::read(&*db, schema, false, caller).await.unwrap_or(Value::Null);
    for (resource, body) in facts["resources"].as_object().into_iter().flatten() {
        for (field, desc) in body["fields"].as_object().into_iter().flatten() {
            let Some([lo, hi]) = desc["range"].as_array().map(|range| [range[0].as_i64(), range[1].as_i64()]).and_then(|range| match range {
                [Some(lo), Some(hi)] => Some([lo, hi]),
                _ => None,
            }) else {
                continue;
            };
            if desc["ty"].as_str().map(|ty| ty.trim_end_matches('?')) != Some("Int") || !simple(resource) || !simple(field) {
                continue;
            }
            let before = &deployed["resources"][resource]["fields"][field];
            if before["range"] == desc["range"] || before.is_null() {
                continue;
            }
            let (table, column) = (spike_v2_read::sqlgen::snake(resource), spike_v2_read::sqlgen::snake(field));
            let counted = async {
                db.batch_execute("BEGIN READ ONLY; SET LOCAL statement_timeout = '3000'").await.ok()?;
                let row = db
                    .query_one(&format!("SELECT count(*) FROM \"{schema}\".\"{table}\" WHERE \"{column}\" < {lo} OR \"{column}\" > {hi}"), &[])
                    .await
                    .ok()
                    .map(|row| row.get::<_, i64>(0));
                let _ = db.batch_execute("ROLLBACK").await;
                row
            }
            .await;
            out.push(json!({"resource": resource, "field": field, "range": [lo, hi], "outOfRange": counted}));
        }
    }
    out
}

/// Checks that touch the target environment: the worker launcher of this host, the database, the deployed marker and migration state.
/// PostgreSQL only; the MySQL path has its own adoption checks (`adopt-external` prints the plan).
async fn live(config: &Config, facts: Option<&Value>, adapter: Adapter, report: &mut Value, blocking: &mut Vec<Problem>, warnings: &mut Vec<Value>) {
    let Some(facts) = facts else {
        report["live"] = json!({"checked":false,"reason":"definition did not load"});
        return;
    };
    let mut live = serde_json::Map::new();
    if let Some(workers) = &config.workers {
        let launch = match build_preflight_infrastructure(config) {
            Ok(infrastructure) => Some(infrastructure.worker_launch),
            Err(_) => None,
        };
        if let Some(launch) = launch {
            let lang = match workers.language {
                Language::Node => spike_v6_transport::server::WorkerLang::Node,
                Language::Python => spike_v6_transport::server::WorkerLang::Python,
            };
            match launch.probe(lang, &workers.directory).await {
                Ok(()) => live.insert("workerLauncher".into(), json!({"ok":true})),
                Err(e) => {
                    let problem = server_start_error(&e);
                    blocking.push(Problem::new(
                        "environment",
                        "config.workers",
                        "WORKER_LAUNCHER_UNAVAILABLE",
                        problem["message"].as_str().unwrap_or("worker 실행 환경을 쓸 수 없음").to_owned(),
                        "격리 실행기(Linux bwrap, macOS sandbox-exec)와 node 또는 python3를 이 호스트에 설치하거나 workers.runtime_executable을 지정한다(Python worker는 python3 3.11 이상이 필요하다)",
                    ));
                    live.insert("workerLauncher".into(), json!({"ok":false,"message":problem["message"]}))
                }
            };
        }
    }
    if adapter != Adapter::Postgres {
        live.insert("database".into(), json!({"checked":false,"reason":"live database checks are PostgreSQL only; MySQL adoption is checked by `aip service adopt-external` (plan without --apply)"}));
        report["live"] = Value::Object(live);
        return;
    }
    let runtime_url = match database_url(config) {
        Ok(url) => url,
        Err(e) => {
            blocking.push(Problem::new(
                "environment",
                "database.url",
                e["code"].as_str().unwrap_or("DB_CONFIG"),
                e["message"].as_str().unwrap_or("DB URL 환경 변수를 읽을 수 없음").to_owned(),
                "database_url_env가 가리키는 환경 변수를 설정한다",
            ));
            live.insert("database".into(), json!({"checked":false,"reason":"database url unavailable"}));
            report["live"] = Value::Object(live);
            return;
        }
    };
    let external = config.external_mapping.is_some();
    let mut deployed = facts.clone();
    if external {
        match external_mapping(config) {
            Ok(Some(mapping)) => match aip_migrate::external::deployment_facts(&runtime_url, &config.schema, facts, &mapping).await {
                Ok(f) => deployed = f,
                Err(e) => {
                    blocking.push(Problem::new(
                        "database",
                        "database.external",
                        e["code"].as_str().unwrap_or("DB_CATALOG"),
                        e["message"].as_str().unwrap_or("외부 schema를 읽을 수 없음").to_owned(),
                        "external_mapping과 DB의 실제 구조를 맞춘다",
                    ));
                    report["live"] = Value::Object(live);
                    return;
                }
            },
            Ok(None) => {}
            Err(e) => {
                blocking.push(Problem::new(
                    "config",
                    "config.external_mapping",
                    e["code"].as_str().unwrap_or("EXTERNAL_MAPPING"),
                    e["message"].as_str().unwrap_or("mapping을 읽을 수 없음").to_owned(),
                    "external_mapping 파일을 고친다",
                ));
                report["live"] = Value::Object(live);
                return;
            }
        }
    }
    match aip_migrate::preflight(&runtime_url, &config.schema, &deployed).await {
        Ok(receipt) => {
            live.insert("database".into(), json!({"checked":true,"reachable":true,"deployment":"matches","factsDigest":receipt["factsDigest"]}));
            if let Some(admission) =
                build_compatibility(config.compatibility.as_ref(), &config.schema, config.wire.id_wire(), facts, &deployed, &receipt, SERVED_SCOPE)
                    .err()
            {
                blocking.push(Problem::new(
                    "migration",
                    "config.compatibility",
                    admission["code"].as_str().unwrap_or("COMPAT_CONFIG"),
                    admission["message"].as_str().unwrap_or("compatibility manifest가 이 배포와 맞지 않음").to_owned(),
                    "`aip service compat-plan`으로 현재 두 버전의 manifest를 다시 만든다",
                ));
            }
        }
        Err(e) => {
            let code = e["code"].as_str().unwrap_or("DB_PREFLIGHT").to_owned();
            live.insert("database".into(), json!({"checked":true,"reachable":!matches!(code.as_str(), "DB_CONNECT" | "DB_PREFLIGHT_TIMEOUT"),"deployment":"mismatch","code":code}));
            // A mismatch is the normal state before a deployment; show what applying would do, read only.
            if !external && matches!(code.as_str(), "WIRE.SCHEMA_MISMATCH" | "SCHEMA_NOT_READY") {
                let migrate_url = migrate_database_url(config).unwrap_or(runtime_url.clone());
                let plan = aip_migrate::plan(&migrate_url, &config.schema, facts, &None).await;
                live.insert(
                    "migrationPlan".into(),
                    match &plan {
                        Ok(plan) => json!({"digest":plan["digest"],"blocked":plan["blocked"],"requiresReview":plan["requiresReview"],"steps":plan["steps"].as_array().map_or(0, Vec::len)}),
                        Err(e) => json!({"error":e}),
                    },
                );
                let (fix, message) = match &plan {
                    Ok(plan) if plan["blocked"] == true => (
                        "정의 변경이 기존 데이터나 지원 범위와 충돌한다. `aip service migrate FILE --config CONFIG`의 steps를 읽고 정의 또는 migration 선언을 고친다",
                        "배포된 schema와 정의가 다르고 변경이 차단됨",
                    ),
                    Ok(_) => (
                        "`aip service migrate FILE --config CONFIG`로 계획을 읽고 digest를 `--apply`로 승인해 적용한 뒤 서버를 시작한다",
                        "배포된 schema와 정의가 다름: 서버는 WIRE.SCHEMA_MISMATCH로 시작하지 못함",
                    ),
                    Err(plan_error) if plan_error["code"] == "SCHEMA_NOT_READY" => {
                        ("`aip service init FILE --config CONFIG`로 schema를 처음 만든다", "배포된 schema가 아직 없음")
                    }
                    Err(_) => {
                        ("`aip service migrate FILE --config CONFIG`의 오류를 먼저 확인한다", "배포된 schema와 정의가 다르고 계획을 만들 수 없음")
                    }
                };
                if plan.is_ok() {
                    let found = range_check(&migrate_url, &config.schema, facts).await;
                    for field in found.iter().filter(|field| field["outOfRange"].as_i64().is_some_and(|count| count > 0)) {
                        warnings.push(json!({
                            "code": "RANGE_EXISTING_ROWS",
                            "message": format!(
                                "{}.{}: 기존 행 {}개가 새 범위 {} 밖에 있음. 범위는 새 쓰기에만 적용되고 이 행들은 그대로 남는다",
                                field["resource"].as_str().unwrap_or(""), field["field"].as_str().unwrap_or(""), field["outOfRange"], field["range"]
                            ),
                            "fix": "적용 전에 해당 행을 고치거나, 범위 밖 값이 남아도 되는지 검토한다",
                        }));
                    }
                    live.insert("rangeCheck".into(), Value::Array(found));
                }
                blocking.push(Problem::new("migration", "migration.state", &code, message, fix));
            } else {
                blocking.push(Problem::new(
                    "database",
                    "database.preflight",
                    &code,
                    e["message"].as_str().unwrap_or("DB 기동 검사 실패").to_owned(),
                    "DB 주소·권한·네트워크를 확인한다. 기동 검사와 같은 판단(`aip_migrate::preflight`)이다",
                ));
            }
        }
    }
    report["live"] = Value::Object(live);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SUPPORT.md is owned elsewhere; this only holds this table to it. Row numbers and levels are read from the file.
    fn support_rows() -> std::collections::BTreeMap<u8, String> {
        include_str!("../../../product/SUPPORT.md")
            .lines()
            .filter_map(|line| {
                let cells: Vec<&str> = line.split('|').map(str::trim).collect();
                let row = cells.get(1)?.parse::<u8>().ok()?;
                let level = match *cells.get(3)? {
                    "지원" => "supported",
                    "조건부" => "conditional",
                    "**제외**" | "제외" => "excluded",
                    _ => return None,
                };
                Some((row, level.to_owned()))
            })
            .collect()
    }

    #[test]
    fn support_levels_match_the_support_table() {
        let rows = support_rows();
        assert_eq!(rows.len(), 19, "SUPPORT.md table parsed: {rows:?}");
        let mut checked = 0;
        for id in registry().keys() {
            let support = support_of(id);
            if let Some(n) = support.row.filter(|_| support.level != "not-classified") {
                assert_eq!(rows.get(&n).map(String::as_str), Some(support.level), "{id} claims SUPPORT.md row {n}");
                checked += 1;
            }
        }
        for section in SECTIONS {
            if let Some(n) = section.support.row {
                assert_eq!(rows.get(&n).map(String::as_str), Some(section.support.level), "{} claims SUPPORT.md row {n}", section.id);
                checked += 1;
            }
        }
        assert!(checked > 20, "only {checked} classifications were compared");
    }

    #[test]
    fn sections_agree_with_the_public_feature_registry() {
        let registry = registry();
        for section in SECTIONS {
            for id in section.registry {
                let entry = registry.get(*id).unwrap_or_else(|| panic!("{id} of {} is not in the registry", section.id));
                let adapters: Vec<&str> = entry.adapters.iter().map(String::as_str).collect();
                assert_eq!(adapters, section.adapters.iter().map(|a| a.name()).collect::<Vec<_>>(), "{} and registry entry {id}", section.id);
            }
        }
    }

    #[test]
    fn every_section_that_a_served_adapter_lacks_has_its_own_refusal_and_a_fix() {
        for section in SECTIONS {
            for adapter in [Adapter::Postgres, Adapter::Mysql] {
                if section.adapters.contains(&adapter) {
                    continue;
                }
                let (_, code, message) = section
                    .refusals
                    .iter()
                    .find(|(a, _, _)| *a == adapter)
                    .unwrap_or_else(|| panic!("{} has no refusal for {}", section.id, adapter.name()));
                assert!(!code.is_empty() && !message.is_empty() && !section.fix.is_empty(), "{}", section.id);
            }
        }
    }

    #[test]
    fn section_ids_are_unique() {
        let mut ids: Vec<&str> = SECTIONS.iter().map(|s| s.id).collect();
        let before = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), before);
    }
}
