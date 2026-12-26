//! The assembled product encryption boundary of one deployment: data-key store, sealer, opener, blind index and the
//! idempotency fingerprint ring, all derived from one operator key source.
//!
//! The serving path receives this value from the service (never from a request, an environment of the worker, or a
//! process-local key map) and uses it for every encrypted write, read, journal entry and search. Without it a deployment that
//! declares encrypted fields is refused at startup.
use crate::blind_index::{BlindIndexer, BlindTagger};
use crate::encryption::DekStore;
use crate::read_opener::StoreOpener;
use crate::write_sealer::{BudgetConnector, StoreSealer, WriteCellSealer};
use aip_crypto::fingerprint::Keys;
use aip_crypto::provider::LocalProvider;
use std::sync::Arc;
use tokio_postgres::Client;

/// Domain of the idempotency-journal ring and of the blind-index roots, derived from each retained KEK.
pub const FINGERPRINT_PURPOSE: &[u8] = b"aip.fp.root.v1";
pub const BLIND_INDEX_PURPOSE: &[u8] = b"aip.bidx.root.v1";

#[derive(Debug, PartialEq, Eq)]
pub enum BoundaryError {
    /// A key id named by the configuration is not in the key source.
    UnknownKey(String),
    /// Key derivation failed.
    Crypto,
    /// Encryption tables are missing (run `aip service provision` or `init`).
    NotProvisioned,
    /// Stored data keys name KEKs the key source no longer supplies.
    MissingKeks(Vec<String>),
    /// Stored data keys wrapped under these KEK ids do not unwrap with the supplied key material.
    WrongKeks(Vec<String>),
    Database,
}

/// Which retained KEKs the blind index is keyed from. `key` seals new values; `next` is set only during an index rotation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexKeys {
    pub key: String,
    pub next: Option<String>,
}

pub struct EncryptionBoundary {
    pub schema: String,
    pub store: DekStore,
    pub provider: Arc<LocalProvider>,
    pub sealer: Arc<StoreSealer>,
    pub opener: Arc<StoreOpener>,
    /// `None` when no encrypted field is declared `lookup: eq`.
    pub blind: Option<Arc<BlindIndexer>>,
    /// Idempotency journal markers use a ring with one key per retained KEK, the active KEK first for new markers.
    pub fingerprints: Arc<Keys>,
}

impl std::fmt::Debug for EncryptionBoundary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptionBoundary").field("schema", &self.schema).field("kek", &self.provider.active_id()).finish_non_exhaustive()
    }
}

impl EncryptionBoundary {
    pub fn new(schema: &str, provider: LocalProvider, connector: BudgetConnector, index: Option<IndexKeys>) -> Result<Arc<Self>, BoundaryError> {
        let store = DekStore::new(schema).map_err(|_| BoundaryError::Crypto)?;
        let provider = Arc::new(provider);
        let ring = provider.derive_ring(FINGERPRINT_PURPOSE).map_err(|_| BoundaryError::Crypto)?;
        let fingerprints =
            Keys::new(provider.active_id(), ring.iter().map(|(id, key)| (id.as_str(), **key)).collect()).map_err(|_| BoundaryError::Crypto)?;
        let blind = match index {
            None => None,
            Some(index) => {
                let roots = provider.derive_ring(BLIND_INDEX_PURPOSE).map_err(|_| BoundaryError::Crypto)?;
                let mut wanted = vec![index.key.as_str()];
                wanted.extend(index.next.as_deref());
                let mut selected = Vec::new();
                for id in wanted {
                    let (_, root) = roots.iter().find(|(known, _)| known == id).ok_or_else(|| BoundaryError::UnknownKey(id.to_owned()))?;
                    selected.push((id, **root));
                }
                let keys = Keys::new(&index.key, selected).map_err(|_| BoundaryError::Crypto)?;
                Some(BlindIndexer::new(schema, keys, index.next.clone()).map_err(|_| BoundaryError::Crypto)?)
            }
        };
        let sealer = Arc::new(StoreSealer::with_connector(store.clone(), provider.clone(), connector));
        let opener = Arc::new(StoreOpener::new(store.clone(), provider.clone()));
        Ok(Arc::new(Self { schema: schema.to_owned(), store, provider, sealer, opener, blind, fingerprints: Arc::new(fingerprints) }))
    }

    pub fn sealer(&self) -> Arc<dyn WriteCellSealer> {
        self.sealer.clone()
    }

    pub fn tagger(&self) -> Option<Arc<dyn BlindTagger>> {
        self.blind.clone().map(|blind| blind as Arc<dyn BlindTagger>)
    }

    /// Startup check, before any request: the metadata tables exist and every KEK that wraps a stored data key is still supplied.
    /// A restored backup without its key source, or a rotation that dropped a retained KEK too early, stops here with the key ids
    /// (which are labels, not secrets) instead of failing request by request.
    pub async fn verify_ready(&self, db: &Client) -> Result<(), BoundaryError> {
        let infra = self.store.infrastructure_schema();
        let present: bool = db
            .query_one(
                "SELECT to_regclass($1) IS NOT NULL AND to_regclass($2) IS NOT NULL",
                &[&format!("{infra}.aip_encryption_deks"), &format!("{infra}.aip_encryption_scopes")],
            )
            .await
            .map_err(|_| BoundaryError::Database)?
            .get(0);
        if !present {
            return Err(BoundaryError::NotProvisioned);
        }
        let rows = db
            .query(&format!("SELECT DISTINCT kek_id FROM {infra}.aip_encryption_deks WHERE state IN ('ACTIVE','READABLE') ORDER BY 1"), &[])
            .await
            .map_err(|_| BoundaryError::Database)?;
        let missing: Vec<String> = rows.iter().map(|row| row.get::<_, String>(0)).filter(|id| !self.provider.has_key(id)).collect();
        if !missing.is_empty() {
            return Err(BoundaryError::MissingKeks(missing));
        }
        let wrong = self.store.probe_keys(db, self.provider.as_ref()).await.map_err(|_| BoundaryError::Database)?;
        if !wrong.is_empty() {
            return Err(BoundaryError::WrongKeks(wrong));
        }
        Ok(())
    }
}

/// A random uuid for a row the server identifies (a uuid-keyed resource with encrypted cells), without every writer crate
/// linking its own generator.
pub fn new_row_uuid() -> String {
    uuid::Uuid::new_v4().to_string()
}
