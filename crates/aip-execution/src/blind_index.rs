//! Blind-index equality search for encrypted fields declared `lookup: eq`.
//!
//! A tag is an HMAC-SHA-256 of the canonical value under an index key derived from the operator's key source, bound to
//! `(deployment, resource, field)`. The same function runs when a value is written and when a filter value is looked up,
//! so equal values always meet. A tag reveals only which rows hold the same value in one field: equal values have equal
//! tags regardless of the cell's scope, which is what makes a filter without a scope id and a `unique` constraint possible.
//! Ordering, range, prefix, pattern and aggregate queries are not supported and are refused by the definition and the planner.
//!
//! Key versions: the index key is independent of data keys. `active` seals new values; `next`, while an index key is being
//! rotated, is written beside it into the staging column so a reindex can finish before the roles are swapped. A filter
//! matches under every key that is configured.
use aip_crypto::fingerprint::{BlindIndexContext, Keys};
use std::sync::Arc;
use unicode_normalization::UnicodeNormalization;

#[derive(Debug, PartialEq, Eq)]
pub enum BlindError {
    /// A configured key is missing or the value cannot be bound to a tag.
    Unavailable,
    /// The field type cannot be indexed.
    Unsupported,
}

/// Tags of one value: the one stored, the staged one while rotating, and every tag a filter must accept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexTags {
    pub active: String,
    pub next: Option<String>,
    pub all: Vec<String>,
}

/// What the planner and the writer need from an index. Implemented by [`BlindIndexer`]; tests may substitute.
pub trait BlindTagger: Send + Sync {
    /// `base_type` is the field's declared type without nullability (`Text`, `Email`, `Url`, `Decimal<p,s>`).
    fn tags(&self, resource: &str, field: &str, base_type: &str, value: &str) -> Result<IndexTags, BlindError>;
    /// Whether an index key rotation is in progress (a `next` key is configured), so filters must also search the staging column.
    fn rotating(&self) -> bool;
}

pub struct BlindIndexer {
    schema: String,
    keys: Keys,
    next: Option<String>,
}

impl std::fmt::Debug for BlindIndexer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BlindIndexer").field("schema", &self.schema).field("active", &self.keys.active_id()).field("next", &self.next).finish()
    }
}

impl BlindIndexer {
    /// `keys` holds exactly the index keys in play: its active key and, while rotating, `next`.
    pub fn new(schema: &str, keys: Keys, next: Option<String>) -> Result<Arc<Self>, BlindError> {
        let ids = keys.key_ids();
        let expected = 1 + usize::from(next.is_some());
        let next_ok = next.as_deref().is_none_or(|id| id != keys.active_id() && ids.contains(&id));
        if ids.len() != expected || !next_ok {
            return Err(BlindError::Unavailable);
        }
        Ok(Arc::new(Self { schema: schema.to_owned(), keys, next }))
    }

    pub fn active_id(&self) -> &str {
        self.keys.active_id()
    }
}

/// One canonical form per type, applied on the write and the lookup side alike.
pub fn canonical(base_type: &str, value: &str) -> Result<Vec<u8>, BlindError> {
    let normalized: String = value.nfc().collect();
    match base_type {
        "Text" | "Url" => Ok(normalized.into_bytes()),
        "Email" => Ok(normalized.to_lowercase().into_bytes()),
        decimal if decimal.starts_with("Decimal<") => Ok(canonical_decimal(value).into_bytes()),
        _ => Err(BlindError::Unsupported),
    }
}

/// `1.50` and `1.5` are the same number; so are `-0` and `0`. The validated input has no sign other than `-` and no exponent.
fn canonical_decimal(value: &str) -> String {
    let (negative, digits) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value),
    };
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let whole = whole.trim_start_matches('0');
    let whole = if whole.is_empty() { "0" } else { whole };
    let fraction = fraction.trim_end_matches('0');
    let zero = whole == "0" && fraction.is_empty();
    let mut out = String::new();
    if negative && !zero {
        out.push('-');
    }
    out.push_str(whole);
    if !fraction.is_empty() {
        out.push('.');
        out.push_str(fraction);
    }
    out
}

impl BlindTagger for BlindIndexer {
    fn tags(&self, resource: &str, field: &str, base_type: &str, value: &str) -> Result<IndexTags, BlindError> {
        let canonical = canonical(base_type, value)?;
        let ctx = BlindIndexContext { schema: &self.schema, resource, field, scope_kind: "service", scope_id: "global" };
        let tag = |id: &str| self.keys.blind_tag(&ctx, &canonical, id).map_err(|_| BlindError::Unavailable);
        let active = tag(self.keys.active_id())?;
        let next = self.next.as_deref().map(tag).transpose()?;
        let mut all = vec![active.clone()];
        all.extend(next.clone());
        Ok(IndexTags { active, next, all })
    }

    fn rotating(&self) -> bool {
        self.next.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn indexer(next: bool) -> Arc<BlindIndexer> {
        let mut ring = vec![("i1", [1_u8; 32])];
        if next {
            ring.push(("i2", [2_u8; 32]));
        }
        BlindIndexer::new("aip_t", Keys::new("i1", ring).unwrap(), next.then(|| "i2".to_owned())).unwrap()
    }

    #[test]
    fn equal_values_share_a_tag_and_one_canonical_form_per_type() {
        let index = indexer(false);
        let a = index.tags("User", "email", "Email", "Ada@Example.COM").unwrap();
        let b = index.tags("User", "email", "Email", "ada@example.com").unwrap();
        assert_eq!(a, b);
        // NFC: a precomposed and a decomposed spelling are the same text.
        let composed = index.tags("User", "name", "Text", "\u{e9}").unwrap();
        let decomposed = index.tags("User", "name", "Text", "e\u{301}").unwrap();
        assert_eq!(composed, decomposed);
        assert_ne!(index.tags("User", "name", "Text", "a").unwrap(), index.tags("User", "name", "Text", "A").unwrap(), "Text keeps case");
        let one = index.tags("Pay", "amount", "Decimal<10,2>", "1.50").unwrap();
        assert_eq!(one, index.tags("Pay", "amount", "Decimal<10,2>", "1.5").unwrap());
        assert_eq!(index.tags("Pay", "amount", "Decimal<10,2>", "-0.00").unwrap(), index.tags("Pay", "amount", "Decimal<10,2>", "0").unwrap());
        assert_ne!(one, index.tags("Pay", "amount", "Decimal<10,2>", "-1.5").unwrap());
    }

    #[test]
    fn a_tag_is_bound_to_deployment_resource_and_field_and_carries_no_value() {
        let index = indexer(false);
        let tag = index.tags("User", "email", "Text", "secret-value").unwrap().active;
        assert!(tag.starts_with("bidx_v1:i1:") && !tag.contains("secret"));
        assert_ne!(tag, index.tags("User", "other", "Text", "secret-value").unwrap().active);
        assert_ne!(tag, index.tags("Other", "email", "Text", "secret-value").unwrap().active);
        let other = BlindIndexer::new("aip_u", Keys::new("i1", vec![("i1", [1_u8; 32])]).unwrap(), None).unwrap();
        assert_ne!(tag, other.tags("User", "email", "Text", "secret-value").unwrap().active);
    }

    #[test]
    fn rotation_adds_a_staged_tag_and_a_filter_accepts_both() {
        let index = indexer(true);
        let tags = index.tags("User", "email", "Text", "v").unwrap();
        assert!(tags.active.starts_with("bidx_v1:i1:") && tags.next.as_deref().is_some_and(|t| t.starts_with("bidx_v1:i2:")));
        assert_eq!(tags.all.len(), 2);
        assert!(index.rotating() && !indexer(false).rotating());
    }

    #[test]
    fn unsupported_types_and_bad_rings_are_refused() {
        let index = indexer(false);
        assert_eq!(index.tags("User", "age", "Int", "5").unwrap_err(), BlindError::Unsupported);
        assert!(
            BlindIndexer::new("aip_t", Keys::new("i1", vec![("i1", [1; 32]), ("i2", [2; 32])]).unwrap(), None).is_err(),
            "unused key in the ring"
        );
        assert!(BlindIndexer::new("aip_t", Keys::new("i1", vec![("i1", [1; 32])]).unwrap(), Some("i2".into())).is_err(), "next without a key");
        assert!(BlindIndexer::new("aip_t", Keys::new("i1", vec![("i1", [1; 32])]).unwrap(), Some("i1".into())).is_err(), "next equal to active");
    }
}
