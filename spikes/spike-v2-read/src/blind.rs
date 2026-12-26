//! The blind-index tagger the planner uses for equality filters on encrypted `lookup: eq` fields.
//!
//! Installed once by the product server from its encryption boundary. Without one the planner keeps its earlier
//! behaviour (the filter value is compared with the index column as given), which no product listener reaches: a
//! deployment that declares encrypted fields does not start without a boundary.
use aip_execution::blind_index::BlindTagger;
use std::sync::{Arc, RwLock};

static TAGGER: RwLock<Option<Arc<dyn BlindTagger>>> = RwLock::new(None);

pub fn install(tagger: Option<Arc<dyn BlindTagger>>) {
    *TAGGER.write().unwrap_or_else(|poisoned| poisoned.into_inner()) = tagger;
}

pub fn installed() -> Option<Arc<dyn BlindTagger>> {
    TAGGER.read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}
