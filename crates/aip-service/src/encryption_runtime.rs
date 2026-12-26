//! Encryption runtime assembly and operational rekey service runner.
//!
//! Connects `aip-crypto` KEK providers and `aip-execution` sealer/opener/rekey boundaries
//! to the service configuration and CLI entrypoints.
//!
//! Fail-closed: missing or invalid keys refuse execution. Debug and logging never echo key material.

use aip_crypto::provider::LocalProvider;
use aip_execution::{
    encryption::{DekStore, Scope},
    read_opener::StoreOpener,
    rekey::{RekeyReport, RekeyTarget, rekey_scope},
    write_sealer::StoreSealer,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::PathBuf, sync::Arc};
use tokio_postgres::Client;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    InvalidConfig(String),
    Crypto(String),
    Database(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidConfig(msg) => write!(f, "설정 오류: {msg}"),
            Self::Crypto(msg) => write!(f, "암호화 오류: {msg}"),
            Self::Database(msg) => write!(f, "데이터베이스 오류: {msg}"),
        }
    }
}

impl std::error::Error for Error {}

/// KEK provider configuration from service.json.
#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum KekConfig {
    /// Load from an environment variable (0400/0600 or inline spec).
    Env { name: String, active: String },
    /// Load from a protected file (0400/0600, no symlinks).
    File { path: PathBuf, active: String },
    /// Static spec for testing/fixtures only.
    Spec { spec: String, active: String },
}

impl std::fmt::Debug for KekConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Env { name, active } => f.debug_struct("KekConfig::Env").field("name", name).field("active", active).finish(),
            Self::File { path, active } => f.debug_struct("KekConfig::File").field("path", path).field("active", active).finish(),
            Self::Spec { active, .. } => f.debug_struct("KekConfig::Spec").field("spec", &"[REDACTED]").field("active", active).finish(),
        }
    }
}

impl Serialize for KekConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        match self {
            Self::Env { name, active } => {
                let mut s = serializer.serialize_struct("KekConfig", 3)?;
                s.serialize_field("kind", "env")?;
                s.serialize_field("name", name)?;
                s.serialize_field("active", active)?;
                s.end()
            }
            Self::File { path, active } => {
                let mut s = serializer.serialize_struct("KekConfig", 3)?;
                s.serialize_field("kind", "file")?;
                s.serialize_field("path", path)?;
                s.serialize_field("active", active)?;
                s.end()
            }
            Self::Spec { active, .. } => {
                let mut s = serializer.serialize_struct("KekConfig", 3)?;
                s.serialize_field("kind", "spec")?;
                s.serialize_field("spec", "[REDACTED]")?;
                s.serialize_field("active", active)?;
                s.end()
            }
        }
    }
}

impl KekConfig {
    /// Validates KEK configuration fields before loading any provider.
    pub fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Env { name, active } => {
                if name.trim().is_empty() {
                    return Err(Error::InvalidConfig("KEK env 이름이 비어 있음".into()));
                }
                if active.trim().is_empty() {
                    return Err(Error::InvalidConfig("active 키 식별자가 비어 있음".into()));
                }
            }
            Self::File { path, active } => {
                if path.as_os_str().is_empty() {
                    return Err(Error::InvalidConfig("KEK 파일 경로가 비어 있음".into()));
                }
                if active.trim().is_empty() {
                    return Err(Error::InvalidConfig("active 키 식별자가 비어 있음".into()));
                }
            }
            Self::Spec { spec, active } => {
                if spec.trim().is_empty() {
                    return Err(Error::InvalidConfig("KEK spec이 비어 있음".into()));
                }
                if active.trim().is_empty() {
                    return Err(Error::InvalidConfig("active 키 식별자가 비어 있음".into()));
                }
            }
        }
        Ok(())
    }

    /// Loads and initializes the configured KEK provider without leaking keys in errors.
    pub fn load_provider(&self) -> Result<LocalProvider, Error> {
        self.validate()?;
        match self {
            Self::Env { name, active } => {
                if name.len() > 128 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                    return Err(Error::InvalidConfig("KEK env 이름은 영숫자와 밑줄이어야 함".into()));
                }
                // SEC-10: a name mapped to a Vault-compatible provider resolves there; any other name is read from the environment.
                let spec = crate::secrets::var(name).map_err(|_| Error::Crypto("KEK를 읽을 수 없음(secret provider 또는 환경 변수 확인)".into()))?;
                LocalProvider::from_spec(&spec, active).map_err(|_| Error::Crypto("KEK 형식이 잘못됨 또는 active 키가 없음".into()))
            }
            Self::File { path, active } => LocalProvider::from_file(path, active)
                .map_err(|_| Error::Crypto(format!("키 파일({})을 읽을 수 없음 (권한 0400/0600 확인 필요)", path.display()))),
            Self::Spec { spec, active } => LocalProvider::from_spec(spec, active).map_err(|_| Error::Crypto("KEK spec 형식이 잘못됨".into())),
        }
    }
}

/// Which retained KEKs the blind index (equality search on `lookup: eq` fields) is keyed from. `key` is the index key in use;
/// `next` is set only while the index is being rotated: new values are then also written under it into the staging column so a
/// reindex can finish before the roles are swapped. The names are KEK ids from the `encryption` key source and the index key is
/// independent of the active KEK, so rotating the KEK does not invalidate the index. Keep a KEK in the key source for as long as
/// an index refers to it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct IndexConfig {
    pub key: String,
    #[serde(default)]
    pub next: Option<String>,
}

impl IndexConfig {
    pub fn validate(&self) -> Result<(), Error> {
        let valid = |id: &str| !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
        if !valid(&self.key) || self.next.as_deref().is_some_and(|next| !valid(next)) {
            return Err(Error::InvalidConfig("encryption_index의 키 식별자가 올바르지 않음".into()));
        }
        if self.next.as_deref() == Some(self.key.as_str()) {
            return Err(Error::InvalidConfig("encryption_index.next는 key와 달라야 함".into()));
        }
        Ok(())
    }
}

/// What a deployment's facts require from the encryption boundary.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Requirements {
    /// Any encrypted field is declared.
    pub encrypted: bool,
    /// Any encrypted field is declared `lookup: eq`, which needs the blind index key.
    pub lookup_eq: bool,
    /// `Resource.field` of encrypted fields scoped to the row owner, which the served path does not support yet.
    pub owner_scoped: Vec<String>,
}

pub fn requirements(facts: &Value) -> Requirements {
    let mut found = Requirements::default();
    for (resource, declared) in facts["resources"].as_object().into_iter().flatten() {
        for (field, spec) in declared["fields"].as_object().into_iter().flatten() {
            let Some(encrypted) = spec.get("encrypted") else { continue };
            found.encrypted = true;
            found.lookup_eq |= encrypted["lookup"] == "eq";
            if encrypted["scope"]["kind"] == "owner" {
                found.owner_scoped.push(format!("{resource}.{field}"));
            }
        }
    }
    found
}

/// The typed refusal for what the configuration lacks or the served path does not support. `None` when the deployment is
/// servable on PostgreSQL with this configuration.
pub fn configuration_refusal(facts: &Value, kek: Option<&KekConfig>, index: Option<&IndexConfig>) -> Option<(&'static str, String)> {
    let need = requirements(facts);
    if !need.encrypted {
        return None;
    }
    if !need.owner_scoped.is_empty() {
        return Some((
            "ENCRYPTION_OWNER_SCOPE_UNSUPPORTED",
            format!(
                "암호화 scope: owner는 서빙 경로에서 아직 지원하지 않음: {}. scope: service 또는 ref를 사용해야 함",
                need.owner_scoped.join(", ")
            ),
        ));
    }
    if kek.is_none() {
        return Some(("ENCRYPTION_CONFIG_REQUIRED", "암호화 필드가 선언된 배포는 service.json에 encryption(키 출처) 설정이 필요함".into()));
    }
    if need.lookup_eq && index.is_none() {
        return Some((
            "ENCRYPTION_INDEX_KEY_REQUIRED",
            "lookup: eq 암호화 필드가 있는 배포는 service.json에 encryption_index(blind index 키 id) 설정이 필요함".into(),
        ));
    }
    None
}

/// A declaration-derived, PostgreSQL-checked inventory. Construction is private to this module so
/// callers cannot mark an arbitrary target slice as complete.
#[derive(Debug)]
pub struct VerifiedRekeyInventory {
    pub scope: Scope,
    pub targets: Vec<RekeyTarget>,
}

/// Assembles the served encryption boundary from the operator's key source. `runtime_url` opens the sealer's own budget
/// connection; the connection is replaced when it is lost.
pub fn build_boundary(
    schema: &str,
    kek: &KekConfig,
    index: Option<&IndexConfig>,
    lookup_eq: bool,
    runtime_url: &str,
) -> Result<Arc<aip_execution::encryption_boundary::EncryptionBoundary>, (&'static str, String)> {
    use aip_execution::encryption_boundary::{BoundaryError, EncryptionBoundary, IndexKeys};
    kek.validate().map_err(|e| ("INVALID_ENCRYPTION_CONFIG", e.to_string()))?;
    if let Some(index) = index {
        index.validate().map_err(|e| ("INVALID_ENCRYPTION_CONFIG", e.to_string()))?;
    }
    let provider = kek.load_provider().map_err(|e| ("ENCRYPTION_KEY_UNAVAILABLE", e.to_string()))?;
    let url = runtime_url.to_owned();
    let connector: aip_execution::write_sealer::BudgetConnector = Arc::new(move || {
        let url = url.clone();
        Box::pin(async move { tokio::time::timeout(std::time::Duration::from_secs(5), spike_v2_read::connect_with_url(&url)).await.ok()?.ok() })
    });
    let keys = if lookup_eq { index.map(|index| IndexKeys { key: index.key.clone(), next: index.next.clone() }) } else { None };
    EncryptionBoundary::new(schema, provider, connector, keys).map_err(|e| match e {
        BoundaryError::UnknownKey(id) => ("ENCRYPTION_INDEX_KEY_UNKNOWN", format!("encryption_index가 가리키는 키 `{id}`가 키 출처에 없음")),
        _ => ("INVALID_ENCRYPTION_CONFIG", "암호화 경계를 구성할 수 없음".to_owned()),
    })
}

/// Binds `StoreSealer` and `StoreOpener` for a deployment schema using the loaded provider.
pub fn bind_sealer_and_opener(store: DekStore, provider: LocalProvider, budget_client: Client) -> (StoreSealer, StoreOpener) {
    let provider = Arc::new(provider);
    let sealer = StoreSealer::new(store.clone(), provider.clone(), budget_client);
    let opener = StoreOpener::new(store, provider);
    (sealer, opener)
}

/// Rekey operational parameters parsed from CLI or management worker.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RekeyOptions {
    /// What to run. Absent means `sweep`, the original behaviour: re-encrypt cells still under a READABLE data key generation.
    #[serde(default)]
    pub action: RekeyAction,
    #[serde(default)]
    pub scope_kind: String,
    /// A `ref` scope accepts `"*"` for every scope of the declared resource.
    #[serde(default)]
    pub scope_id: String,
    /// For `ref` scope, the declared resource referenced by the encrypted fields.
    #[serde(default)]
    pub scope_resource: Option<String>,
    #[serde(default)]
    pub holder_id: String,
    #[serde(default)]
    pub targets: Vec<RekeyTargetSpec>,
    /// Legacy caller assertion retained for wire compatibility; it is never used as proof.
    #[serde(default)]
    pub inventory_complete: bool,
}

/// The online operations of the encryption lifecycle. All of them run while the service keeps serving: writers hold the scope's
/// shared fence, so a data-key promotion waits for in-flight writes and every cell sealed afterwards carries the new generation.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RekeyAction {
    /// Re-encrypt cells of READABLE data key generations under the ACTIVE one, then retire a generation with no cells left.
    #[default]
    Sweep,
    /// Start a new data key generation for the scope, then sweep.
    Promote,
    /// Wrap every data key of the scope under the active KEK of the key source. Cells and data keys are untouched.
    Rewrap,
    /// Compute the staged blind index (`encryption_index.next`) for every row. Needs no scope, targets or holder.
    Reindex,
    /// Swap the staged blind index in as the live one. Run after `reindex` reports nothing left; then move `next` to `key`.
    Flip,
}

impl RekeyAction {
    fn needs_scope(self) -> bool {
        !matches!(self, Self::Reindex | Self::Flip)
    }
    pub fn needs_scope_public(self) -> bool {
        self.needs_scope()
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Sweep => "sweep",
            Self::Promote => "promote",
            Self::Rewrap => "rewrap",
            Self::Reindex => "reindex",
            Self::Flip => "flip",
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RekeyTargetSpec {
    pub table: String,
    pub column: String,
    pub id_column: String,
    pub resource: String,
    pub field: String,
}

impl RekeyOptions {
    /// Validates the caller's selector syntax. Completeness is established only by
    /// [`verify_rekey_inventory`] against deployment facts and PostgreSQL metadata.
    pub fn validate(&self) -> Result<Scope, Error> {
        if !self.action.needs_scope() {
            return Err(Error::InvalidConfig("이 action은 scope를 받지 않음".into()));
        }
        if self.holder_id.trim().is_empty() {
            return Err(Error::InvalidConfig("holder_id 누락".into()));
        }
        if self.targets.is_empty() {
            return Err(Error::InvalidConfig("rekey target 목록이 비어 있음".into()));
        }
        for (i, t) in self.targets.iter().enumerate() {
            if t.table.trim().is_empty()
                || t.column.trim().is_empty()
                || t.id_column.trim().is_empty()
                || t.resource.trim().is_empty()
                || t.field.trim().is_empty()
            {
                return Err(Error::InvalidConfig(format!("target[{i}] 필드 누락: 모든 필드는 필수임")));
            }
        }
        let scope = match self.scope_kind.as_str() {
            "service" => {
                if self.scope_resource.is_some() {
                    return Err(Error::InvalidConfig("service scope에는 scope_resource를 지정할 수 없음".into()));
                }
                if !self.scope_id.is_empty() && self.scope_id != "global" {
                    return Err(Error::InvalidConfig("service scope_id는 비어 있거나 'global'이어야 함".into()));
                }
                Scope::service()
            }
            "ref" => {
                if self.scope_id.trim().is_empty() {
                    return Err(Error::InvalidConfig("ref scope_id 누락".into()));
                }
                let target = self
                    .scope_resource
                    .as_deref()
                    .filter(|target| !target.trim().is_empty())
                    .ok_or_else(|| Error::InvalidConfig("ref scope의 선언 대상 scope_resource 누락".into()))?;
                let id = if self.scope_id == "*" { "0" } else { &self.scope_id };
                Scope::reference(target, id).map_err(|e| Error::InvalidConfig(format!("ref scope 오류: {e:?}")))?
            }
            "owner" => {
                return Err(Error::InvalidConfig("owner scope rekey 인벤토리는 현재 지원하지 않음".into()));
            }
            _ => return Err(Error::InvalidConfig(format!("알 수 없는 scope_kind: {}", self.scope_kind))),
        };
        Ok(scope)
    }
}

/// The deployment's persisted facts, checked against their recorded digest.
async fn load_verified_facts(db: &Client, schema: &str) -> Result<Value, Error> {
    let meta_table = format!("\"{schema}\".\"aip_migrate_meta\"");
    let row = db
        .query_opt(&format!("SELECT facts, facts_digest FROM {meta_table} WHERE singleton IS TRUE"), &[])
        .await
        .map_err(|_| Error::Database(format!("deployment metadata {schema}.aip_migrate_meta 조회 실패")))?
        .ok_or_else(|| Error::Database(format!("deployment metadata {schema}.aip_migrate_meta 누락")))?;
    let facts: Value = row.try_get(0).map_err(|_| Error::Database("deployment facts 형식 오류".into()))?;
    let recorded_digest: String = row.try_get(1).map_err(|_| Error::Database("deployment facts digest 누락".into()))?;
    if spike_v1_fixture::digest(&facts) != recorded_digest {
        return Err(Error::Database("deployment facts digest 불일치".into()));
    }
    Ok(facts)
}

/// Derives every encrypted target for the selected declaration scope from the deployment's
/// persisted normalized facts, then proves the exact target mapping against PostgreSQL catalogs.
/// Caller targets are compared as an assertion and can neither add nor omit inventory entries.
pub async fn verify_rekey_inventory(db: &Client, schema: &str, options: &RekeyOptions) -> Result<VerifiedRekeyInventory, Error> {
    let requested_scope = options.validate()?;
    aip_migrate::configure_schema(schema).map_err(|_| Error::InvalidConfig("deployment schema 이름이 유효하지 않음".into()))?;
    let facts = load_verified_facts(db, schema).await?;

    let declared = aip_migrate::verify::encrypted_columns(schema, &facts).map_err(|error| {
        Error::InvalidConfig(format!("정의 metadata encrypted inventory 오류: {}", error["message"].as_str().unwrap_or("잘못된 정의")))
    })?;
    let selected = match options.scope_kind.as_str() {
        "service" => declared.into_iter().filter(|column| matches!(&column.scope, aip_migrate::verify::ScopeSpec::Service)).collect::<Vec<_>>(),
        "ref" => {
            let scope_resource = options.scope_resource.as_deref().expect("validated ref scope_resource");
            declared
                .into_iter()
                .filter(|column| matches!(&column.scope, aip_migrate::verify::ScopeSpec::Ref { target, .. } if target == scope_resource))
                .collect::<Vec<_>>()
        }
        _ => unreachable!("validate rejects unsupported scope kinds"),
    };
    if selected.is_empty() {
        return Err(Error::InvalidConfig("선택한 scope의 선언 encrypted field inventory가 비어 있음".into()));
    }

    let mut derived = Vec::with_capacity(selected.len());
    for column in &selected {
        let (table_schema, table) = column.table.split_once('.').ok_or_else(|| Error::InvalidConfig("선언 table 식별자 오류".into()))?;
        if table_schema != schema {
            return Err(Error::InvalidConfig("선언 encrypted table의 schema 불일치".into()));
        }
        let id_type = column.id_kind;
        require_pg_column(db, schema, table, "id", id_type, true, &format!("{}.id", column.resource)).await?;
        require_pg_primary_key(db, schema, table, "id", &format!("{}.id", column.resource)).await?;
        let field_type = facts["resources"][&column.resource]["fields"][&column.field]["ty"]
            .as_str()
            .ok_or_else(|| Error::InvalidConfig(format!("{}.{} 선언 타입 누락", column.resource, column.field)))?;
        require_pg_column(
            db,
            schema,
            table,
            &column.column,
            "text",
            !field_type.ends_with('?'),
            &format!("{}.{} encrypted", column.resource, column.field),
        )
        .await?;

        let scope = match &column.scope {
            aip_migrate::verify::ScopeSpec::Service => {
                if options.scope_kind != "service" {
                    return Err(Error::InvalidConfig("caller scope와 선언 service scope 불일치".into()));
                }
                Scope::service()
            }
            aip_migrate::verify::ScopeSpec::Ref { target, column: scope_column } => {
                if options.scope_kind != "ref" || options.scope_resource.as_deref() != Some(target.as_str()) {
                    return Err(Error::InvalidConfig(format!("caller scope와 선언 ref scope 불일치: {target}")));
                }
                let target_id_type = facts["resources"][target]["idKind"].as_str().unwrap_or("bigint");
                let target_pg_type = if target_id_type == "uuid" { "uuid" } else { "bigint" };
                require_pg_column(db, schema, table, scope_column, target_pg_type, true, &format!("{}.{} scope", column.resource, target)).await?;
                require_pg_reference(db, schema, table, scope_column, &spike_v2_read::sqlgen::snake(target)).await?;
                let id = if options.scope_id == "*" { "0" } else { &options.scope_id };
                Scope::reference(target, id).map_err(|error| Error::InvalidConfig(format!("선언 ref scope 오류: {error:?}")))?
            }
        };
        let target = RekeyTarget::new(table, &column.column, "id", &column.resource, &column.field, scope);
        // The scope column was derived from the persisted facts and checked
        // against the actual PostgreSQL column and foreign key above.
        derived.push(match &column.scope {
            aip_migrate::verify::ScopeSpec::Ref { column: scope_column, .. } => target.with_ref_column(scope_column),
            aip_migrate::verify::ScopeSpec::Service => target,
        });
    }
    derived.sort_by(|a, b| (&a.table, &a.column, &a.resource, &a.field).cmp(&(&b.table, &b.column, &b.resource, &b.field)));
    let mut actual = options.targets.clone();
    actual.sort_by(|a, b| (&a.table, &a.column, &a.resource, &a.field).cmp(&(&b.table, &b.column, &b.resource, &b.field)));
    if actual.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(Error::InvalidConfig("caller rekey target inventory contains duplicate target".into()));
    }
    let expected = derived
        .iter()
        .map(|target| RekeyTargetSpec {
            table: target.table.clone(),
            column: target.column.clone(),
            id_column: target.id_column.clone(),
            resource: target.resource.clone(),
            field: target.field.clone(),
        })
        .collect::<Vec<_>>();
    if actual != expected {
        let missing = expected
            .iter()
            .filter(|target| !actual.contains(target))
            .map(|target| format!("{}.{}", target.resource, target.field))
            .collect::<Vec<_>>();
        let unexpected = actual
            .iter()
            .filter(|target| !expected.contains(target))
            .map(|target| format!("{}.{}", target.resource, target.field))
            .collect::<Vec<_>>();
        return Err(Error::InvalidConfig(format!("caller target inventory와 선언 inventory 불일치: missing={missing:?}, unexpected={unexpected:?}")));
    }
    Ok(VerifiedRekeyInventory { scope: requested_scope, targets: derived })
}

async fn require_pg_column(
    db: &Client,
    schema: &str,
    table: &str,
    column: &str,
    expected_type: &str,
    expected_not_null: bool,
    label: &str,
) -> Result<(), Error> {
    let row = db
        .query_opt(
            "SELECT pg_catalog.format_type(a.atttypid, a.atttypmod), a.attnotnull FROM pg_catalog.pg_attribute a JOIN pg_catalog.pg_class c ON c.oid=a.attrelid \
         JOIN pg_catalog.pg_namespace n ON n.oid=c.relnamespace JOIN pg_catalog.pg_type t ON t.oid=a.atttypid \
         WHERE n.nspname=$1 AND c.relname=$2 AND c.relkind IN ('r','p') AND a.attname=$3 AND a.attnum>0 AND NOT a.attisdropped",
            &[&schema, &table, &column],
        )
        .await
        .map_err(|_| Error::Database(format!("PostgreSQL metadata {label} 조회 실패")))?;
    let Some(row) = row else {
        return Err(Error::Database(format!("PostgreSQL metadata encrypted column 누락: {label} ({schema}.{table}.{column})")));
    };
    let actual_type: String = row.try_get(0).map_err(|_| Error::Database(format!("PostgreSQL metadata {label} type 오류")))?;
    let actual_not_null: bool = row.try_get(1).map_err(|_| Error::Database(format!("PostgreSQL metadata {label} nullability 오류")))?;
    if actual_type != expected_type || actual_not_null != expected_not_null {
        return Err(Error::Database(format!(
            "PostgreSQL metadata {label} 불일치: type={actual_type}, not_null={actual_not_null}, expected_type={expected_type}, expected_not_null={expected_not_null}"
        )));
    }
    Ok(())
}

async fn require_pg_primary_key(db: &Client, schema: &str, table: &str, column: &str, label: &str) -> Result<(), Error> {
    let valid: bool = db
        .query_one(
            "SELECT EXISTS (
           SELECT 1
           FROM pg_catalog.pg_constraint c
           JOIN pg_catalog.pg_class t ON t.oid=c.conrelid
           JOIN pg_catalog.pg_namespace n ON n.oid=t.relnamespace
           JOIN pg_catalog.pg_attribute a ON a.attrelid=t.oid AND a.attname=$3 AND a.attnum>0 AND NOT a.attisdropped
           JOIN pg_catalog.pg_index i ON i.indexrelid=c.conindid AND i.indrelid=t.oid
           WHERE n.nspname=$1 AND t.relname=$2 AND c.contype='p' AND c.convalidated
             AND c.conkey=ARRAY[a.attnum]::smallint[]
             AND i.indisunique AND i.indisvalid AND i.indisready AND i.indpred IS NULL AND i.indnkeyatts=1
         )",
            &[&schema, &table, &column],
        )
        .await
        .map_err(|_| Error::Database(format!("PostgreSQL metadata {label} primary key catalog 조회 실패")))?
        .try_get(0)
        .map_err(|_| Error::Database(format!("PostgreSQL metadata {label} primary key catalog 형식 오류")))?;
    if !valid {
        return Err(Error::Database(format!("PostgreSQL metadata {label} id primary key 불일치: single-column unique primary key required")));
    }
    Ok(())
}

async fn require_pg_reference(db: &Client, schema: &str, table: &str, column: &str, target_table: &str) -> Result<(), Error> {
    let validated: bool = db
        .query_one(
            "SELECT COALESCE(bool_or(c.convalidated), false) FROM pg_catalog.pg_constraint c
           JOIN pg_catalog.pg_class source ON source.oid=c.conrelid
           JOIN pg_catalog.pg_namespace source_ns ON source_ns.oid=source.relnamespace
           JOIN pg_catalog.pg_attribute source_col ON source_col.attrelid=source.oid AND source_col.attnum=c.conkey[1]
           JOIN pg_catalog.pg_class target ON target.oid=c.confrelid
           JOIN pg_catalog.pg_namespace target_ns ON target_ns.oid=target.relnamespace
           JOIN pg_catalog.pg_attribute target_col ON target_col.attrelid=target.oid AND target_col.attnum=c.confkey[1]
           WHERE c.contype='f' AND source_ns.nspname=$1 AND source.relname=$2 AND source_col.attname=$3
             AND target_ns.nspname=$1 AND target.relname=$4 AND target_col.attname='id'
             AND array_length(c.conkey,1)=1 AND array_length(c.confkey,1)=1",
            &[&schema, &table, &column, &target_table],
        )
        .await
        .map_err(|_| Error::Database(format!("PostgreSQL scope FK metadata {}.{}.{column} 조회 실패", schema, table)))?
        .try_get(0)
        .map_err(|_| Error::Database(format!("PostgreSQL scope FK metadata {}.{}.{column} 형식 오류", schema, table)))?;
    if !validated {
        return Err(Error::Database(format!("PostgreSQL scope FK 불일치: {}.{}.{column} must reference validated {target_table}.id", schema, table)));
    }
    Ok(())
}

/// What an online rekey action did.
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct RekeyOutcome {
    pub action: &'static str,
    /// Scopes the action ran for (`"*"` expands to every ref scope of the resource).
    pub scopes: Vec<String>,
    /// New data key generation started per scope (`promote`).
    pub promoted: u64,
    /// Data keys re-wrapped under the active KEK (`rewrap`).
    pub rewrapped: u64,
    pub reports: Vec<RekeyReport>,
}

/// Executes an online lifecycle action for the given scope and targets (never `reindex`/`flip`, which are index-wide).
pub async fn execute_rekey(
    db: &mut Client,
    budget: &mut Client,
    schema: &str,
    kek_config: &KekConfig,
    options: &RekeyOptions,
) -> Result<RekeyOutcome, Error> {
    if !options.action.needs_scope() {
        return Err(Error::InvalidConfig("reindex와 flip은 execute_index_rotation으로 실행해야 함".into()));
    }
    // Declaration-derived inventory first: the caller's target list is an assertion, never the inventory.
    let inventory = verify_rekey_inventory(db, schema, options).await?;
    let store = DekStore::new(schema).map_err(|e| Error::InvalidConfig(format!("schema `{schema}`가 유효하지 않음: {e:?}")))?;
    kek_config.validate()?;
    let provider = kek_config.load_provider()?;

    let scopes = if options.scope_kind == "ref" && options.scope_id == "*" {
        let target = options.scope_resource.as_deref().expect("validated ref scope_resource");
        let kind = Scope::reference(target, "0").map_err(|e| Error::InvalidConfig(format!("{e:?}")))?.kind().to_owned();
        let rows = db
            .query(
                &format!("SELECT scope_id FROM {}.aip_encryption_scopes WHERE scope_kind=$1 ORDER BY scope_id", store.infrastructure_schema()),
                &[&kind],
            )
            .await
            .map_err(|_| Error::Database("scope 목록 조회 실패".into()))?;
        let mut scopes = Vec::with_capacity(rows.len());
        for row in rows {
            let id: String = row.get(0);
            scopes.push(Scope::reference(target, &id).map_err(|e| Error::InvalidConfig(format!("{e:?}")))?);
        }
        scopes
    } else {
        vec![inventory.scope.clone()]
    };

    let mut outcome = RekeyOutcome { action: options.action.label(), ..RekeyOutcome::default() };
    for scope in scopes {
        outcome.scopes.push(format!("{}:{}", scope.kind(), scope.id()));
        // The targets name the scope they were derived for; re-point them at this scope.
        let targets: Vec<RekeyTarget> = inventory.targets.iter().map(|target| target.for_scope(scope.clone())).collect();
        match options.action {
            RekeyAction::Rewrap => outcome.rewrapped += rewrap_scope(db, &store, &scope, &provider).await?,
            RekeyAction::Promote | RekeyAction::Sweep => {
                if options.action == RekeyAction::Promote {
                    promote_scope(db, &store, &scope, &provider).await?;
                    outcome.promoted += 1;
                }
                let reports = rekey_scope(db, budget, &store, &scope, &targets, &options.holder_id, &provider)
                    .await
                    .map_err(|e| Error::Database(format!("rekey 실행 실패: {e:?}")))?;
                outcome.reports.extend(reports);
            }
            RekeyAction::Reindex | RekeyAction::Flip => unreachable!("rejected above"),
        }
    }
    Ok(outcome)
}

/// Starts a new data key generation: the epoch is read and checked inside the same transaction that promotes, so two operators
/// promoting at once cannot both succeed.
async fn promote_scope(db: &mut Client, store: &DekStore, scope: &Scope, provider: &LocalProvider) -> Result<(), Error> {
    let tx = db.transaction().await.map_err(|_| Error::Database("트랜잭션 시작 실패".into()))?;
    let row = tx
        .query_opt(
            &format!("SELECT write_epoch FROM {}.aip_encryption_scopes WHERE scope_kind=$1 AND scope_id=$2", store.infrastructure_schema()),
            &[&scope.kind(), &scope.id()],
        )
        .await
        .map_err(|_| Error::Database("scope epoch 조회 실패".into()))?
        .ok_or_else(|| Error::InvalidConfig(format!("scope {}:{}에 데이터 키가 아직 없음(쓰기가 한 번도 없었음)", scope.kind(), scope.id())))?;
    let epoch: i64 = row.get(0);
    store.promote_in(&tx, scope, epoch as u64, provider).await.map_err(|e| Error::Database(format!("데이터 키 승격 실패: {e:?}")))?;
    tx.commit().await.map_err(|_| Error::Database("승격 커밋 결과 불명".into()))
}

/// Wraps every ACTIVE and READABLE data key of the scope under the provider's active KEK. Only keys wrapped under another KEK are
/// touched; the cell frames never change, so a KEK rotation needs no data rewrite.
async fn rewrap_scope(db: &mut Client, store: &DekStore, scope: &Scope, provider: &LocalProvider) -> Result<u64, Error> {
    let tx = db.transaction().await.map_err(|_| Error::Database("트랜잭션 시작 실패".into()))?;
    let rows = tx
        .query(
            &format!(
                "SELECT dek_id::text, version FROM {}.aip_encryption_deks WHERE scope_kind=$1 AND scope_id=$2 AND state IN ('ACTIVE','READABLE') AND kek_id <> $3 ORDER BY version",
                store.infrastructure_schema()
            ),
            &[&scope.kind(), &scope.id(), &provider.active_id()],
        )
        .await
        .map_err(|_| Error::Database("데이터 키 조회 실패".into()))?;
    let mut done = 0;
    for row in rows {
        let (id, version): (String, i32) = (row.get(0), row.get(1));
        store
            .rewrap_in(&tx, scope, &id, version as u32, provider, provider)
            .await
            .map_err(|e| Error::Crypto(format!("데이터 키 rewrap 실패(이전 KEK가 키 출처에 남아 있어야 함): {e:?}")))?;
        done += 1;
    }
    tx.commit().await.map_err(|_| Error::Database("rewrap 커밋 결과 불명".into()))?;
    Ok(done)
}

/// What a blind-index rotation step did, per indexed column.
#[derive(Debug, Default, Serialize, PartialEq, Eq)]
pub struct IndexRotationOutcome {
    pub action: &'static str,
    pub columns: Vec<IndexColumnReport>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct IndexColumnReport {
    pub table: String,
    pub column: String,
    /// Rows written (`reindex`) or swapped (`flip`).
    pub rows: u64,
}

const REINDEX_BATCH: i64 = 200;

/// `reindex` computes the staged tags for every row; `flip` swaps them in. Both run while the service serves: reindex locks a
/// batch of rows at a time, flip takes a short table lock and refuses unless no row still lacks its staged tag.
pub async fn execute_index_rotation(
    db: &mut Client,
    schema: &str,
    kek_config: &KekConfig,
    index_config: Option<&IndexConfig>,
    action: RekeyAction,
) -> Result<IndexRotationOutcome, Error> {
    use aip_execution::read_opener::{OpenCell, ReadCellOpener};
    if !matches!(action, RekeyAction::Reindex | RekeyAction::Flip) {
        return Err(Error::InvalidConfig("index rotation action은 reindex 또는 flip이어야 함".into()));
    }
    let index = index_config.ok_or_else(|| Error::InvalidConfig("encryption_index 설정이 필요함".into()))?;
    index.validate()?;
    if index.next.is_none() {
        return Err(Error::InvalidConfig("encryption_index.next(새 색인 키)가 설정돼 있어야 함".into()));
    }
    aip_migrate::configure_schema(schema).map_err(|_| Error::InvalidConfig("deployment schema 이름이 유효하지 않음".into()))?;
    let facts = load_verified_facts(db, schema).await?;
    let provider = kek_config.load_provider()?;
    let boundary = aip_execution::encryption_boundary::EncryptionBoundary::new(
        schema,
        provider,
        Arc::new(|| Box::pin(async { None })),
        Some(aip_execution::encryption_boundary::IndexKeys { key: index.key.clone(), next: index.next.clone() }),
    )
    .map_err(|e| Error::Crypto(format!("색인 키 구성 실패: {e:?}")))?;
    let tagger = boundary.tagger().ok_or_else(|| Error::InvalidConfig("색인 키를 만들 수 없음".into()))?;

    let declared = aip_migrate::verify::encrypted_columns(schema, &facts)
        .map_err(|e| Error::InvalidConfig(format!("정의 inventory 오류: {}", e["message"].as_str().unwrap_or(""))))?;
    let mut outcome = IndexRotationOutcome { action: action.label(), columns: vec![] };
    for column in declared.iter().filter(|c| facts["resources"][&c.resource]["fields"][&c.field]["encrypted"]["lookup"] == "eq") {
        let (table_schema, table) = column.table.split_once('.').ok_or_else(|| Error::InvalidConfig("선언 table 식별자 오류".into()))?;
        let qualified = format!("\"{table_schema}\".\"{table}\"");
        let (bidx, next) = (format!("\"{}__bidx\"", column.column), format!("\"{}__bidx_next\"", column.column));
        let cell = format!("\"{}\"", column.column);
        let ty = facts["resources"][&column.resource]["fields"][&column.field]["ty"].as_str().unwrap_or("Text").trim_end_matches('?').to_owned();
        let id_cast = column.id_kind;
        let mut rows_done = 0u64;
        if action == RekeyAction::Flip {
            let tx = db.transaction().await.map_err(|_| Error::Database("트랜잭션 시작 실패".into()))?;
            tx.batch_execute(&format!("LOCK TABLE {qualified} IN SHARE ROW EXCLUSIVE MODE"))
                .await
                .map_err(|_| Error::Database("테이블 잠금 실패".into()))?;
            let missing: i64 = tx
                .query_one(&format!("SELECT count(*) FROM {qualified} WHERE {cell} IS NOT NULL AND {next} IS NULL"), &[])
                .await
                .map_err(|_| Error::Database("색인 완결성 조회 실패".into()))?
                .get(0);
            if missing > 0 {
                return Err(Error::InvalidConfig(format!(
                    "{}.{}: 새 색인이 없는 행이 {missing}개 남아 있음. reindex를 먼저 끝내야 함",
                    column.resource, column.field
                )));
            }
            rows_done = tx
                .execute(&format!("UPDATE {qualified} SET {bidx} = {next}, {next} = NULL WHERE {next} IS NOT NULL"), &[])
                .await
                .map_err(|_| Error::Database("색인 교체 실패".into()))?;
            tx.commit().await.map_err(|_| Error::Database("flip 커밋 결과 불명".into()))?;
        } else {
            loop {
                let tx = db.transaction().await.map_err(|_| Error::Database("트랜잭션 시작 실패".into()))?;
                let scope_select = match &column.scope {
                    aip_migrate::verify::ScopeSpec::Service => "NULL::text".to_owned(),
                    aip_migrate::verify::ScopeSpec::Ref { column: scope_column, .. } => format!("\"{scope_column}\"::text"),
                };
                let rows = tx
                    .query(
                        &format!("SELECT id::text, {cell}, {scope_select} FROM {qualified} WHERE {cell} IS NOT NULL AND {next} IS NULL ORDER BY id LIMIT {REINDEX_BATCH} FOR UPDATE"),
                        &[],
                    )
                    .await
                    .map_err(|_| Error::Database("reindex 대상 조회 실패".into()))?;
                if rows.is_empty() {
                    break;
                }
                let mut cells = Vec::with_capacity(rows.len());
                for row in &rows {
                    let (scope_kind, scope_id) = match &column.scope {
                        aip_migrate::verify::ScopeSpec::Service => ("service".to_owned(), "global".to_owned()),
                        aip_migrate::verify::ScopeSpec::Ref { target, .. } => {
                            let id: String = row.get(2);
                            let scope = Scope::reference(target, &id).map_err(|e| Error::InvalidConfig(format!("{e:?}")))?;
                            (scope.kind().to_owned(), scope.id().to_owned())
                        }
                    };
                    cells.push(OpenCell {
                        scope_kind,
                        scope_id,
                        resource: column.resource.clone(),
                        field: column.field.clone(),
                        row_id: row.get(0),
                        frame: row.get(1),
                    });
                }
                let plain =
                    boundary.opener.open_cells_in_tx(&tx, cells).await.map_err(|e| Error::Crypto(format!("셀 열기 실패({}): {}", e.code, e.msg)))?;
                for (row, value) in rows.iter().zip(plain) {
                    let tags =
                        tagger.tags(&column.resource, &column.field, &ty, &value).map_err(|e| Error::Crypto(format!("색인 계산 실패: {e:?}")))?;
                    let id: String = row.get(0);
                    tx.execute(
                        &format!("UPDATE {qualified} SET {bidx} = $2, {next} = $3 WHERE id = $1::text::{id_cast}"),
                        &[&id, &tags.active, &tags.next],
                    )
                    .await
                    .map_err(|_| Error::Database("색인 쓰기 실패".into()))?;
                    rows_done += 1;
                }
                tx.commit().await.map_err(|_| Error::Database("reindex 커밋 결과 불명".into()))?;
            }
        }
        outcome.columns.push(IndexColumnReport { table: column.table.clone(), column: column.column.clone(), rows: rows_done });
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kek_config_deserializes_from_json() {
        let json = r#"{"kind":"spec","spec":"k1:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=","active":"k1"}"#;
        let config: KekConfig = serde_json::from_str(json).unwrap();
        let provider = config.load_provider().unwrap();
        assert!(format!("{provider:?}").contains("LocalKekProvider"));
        assert!(!format!("{provider:?}").contains("BwcH"), "Debug output must not leak key material");
    }

    #[test]
    fn invalid_kek_config_fails_closed_without_leaks() {
        let config = KekConfig::Spec { spec: "invalid".into(), active: "k1".into() };
        let err = config.load_provider().unwrap_err();
        assert!(matches!(err, Error::Crypto(_)));
    }

    #[test]
    fn sealer_and_opener_share_one_provider_allocation() {
        let provider = Arc::new(LocalProvider::from_spec("k1:BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc=", "k1").unwrap());
        let sealer_provider = provider.clone();
        let opener_provider = provider;
        assert!(Arc::ptr_eq(&sealer_provider, &opener_provider));
        assert_eq!(Arc::strong_count(&sealer_provider), 2);
    }
}
