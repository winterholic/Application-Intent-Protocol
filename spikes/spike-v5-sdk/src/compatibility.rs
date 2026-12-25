//! Conservative, offline eligibility for an explicitly approved future routing pair.
//! This is not a server allowlist. Neither fingerprints nor this report authenticate requests.
//! The deployed/current facts digest must remain behind the existing deployment fence.
use serde_json::Value;
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::id_wire::IdWire;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ineligible {
    OldDefinitionInvalid,
    NewDefinitionInvalid,
    GlobalFactsChanged,
    ExistingOperationChanged,
    ExistingOperationRemoved,
    NonReadOperationAdded,
    NoAddition,
    FingerprintUnchanged,
}

/// Constructed only from two semantically validated local definitions. Private fields
/// intentionally prevent constructing a report from caller-supplied fingerprint aliases.
#[derive(Debug, PartialEq, Eq)]
pub struct AdditiveOperationPair {
    old_digest: String,
    new_digest: String,
    old_fingerprint: String,
    new_fingerprint: String,
    wire: IdWire,
    shared_reads: Vec<String>,
    added_reads: Vec<String>,
}

impl AdditiveOperationPair {
    pub fn old_digest(&self) -> &str {
        &self.old_digest
    }
    pub fn new_digest(&self) -> &str {
        &self.new_digest
    }
    pub fn old_fingerprint(&self) -> &str {
        &self.old_fingerprint
    }
    pub fn new_fingerprint(&self) -> &str {
        &self.new_fingerprint
    }
    pub fn id_wire(&self) -> IdWire {
        self.wire
    }
    pub fn shared_reads(&self) -> &[String] {
        &self.shared_reads
    }
    pub fn added_reads(&self) -> &[String] {
        &self.added_reads
    }

    /// Candidate intersection only, in either SDK/server direction. The server's
    /// actual normalized facts digest and generated fingerprint must both match
    /// the selected endpoint. Never use this for writes, discovery, or deployment
    /// authorization; actual routing needs explicit configuration and current policy.
    pub fn shared_read_candidate(
        &self,
        client_fingerprint: &str,
        server_fingerprint: &str,
        server_digest: &str,
        wire: IdWire,
        operation: &str,
    ) -> bool {
        self.wire == wire
            && ((client_fingerprint == self.old_fingerprint && server_fingerprint == self.new_fingerprint && server_digest == self.new_digest)
                || (client_fingerprint == self.new_fingerprint && server_fingerprint == self.old_fingerprint && server_digest == self.old_digest))
            && self.shared_reads.iter().any(|name| name == operation)
    }
}

/// V1 accepts only new named synchronous effect-none operations. Full normalized
/// execution facts, including policies, tenant predicates, storage and defaults,
/// must otherwise be identical. Public shape similarity alone is NOT sufficient.
/// An empty old operation map is allowed but yields no cross-version calls.
pub fn additive_operation_pair(old: (&str, Form), new: (&str, Form), wire: IdWire) -> Result<AdditiveOperationPair, Ineligible> {
    let old = load_str(old.0, old.1).map_err(|_| Ineligible::OldDefinitionInvalid)?.execution;
    let new = load_str(new.0, new.1).map_err(|_| Ineligible::NewDefinitionInvalid)?.execution;
    let old_global = old.as_object().expect("validated normalized facts are an object");
    let new_global = new.as_object().expect("validated normalized facts are an object");
    if old_global.iter().filter(|(k, _)| k.as_str() != "operations").ne(new_global.iter().filter(|(k, _)| k.as_str() != "operations")) {
        return Err(Ineligible::GlobalFactsChanged);
    }
    let empty = serde_json::Map::new();
    let old_ops = old["operations"].as_object().unwrap_or(&empty);
    let new_ops = new["operations"].as_object().unwrap_or(&empty);
    let read_only = |op: &Value| op["kind"] == "read" && op["effect"] == "none";
    let mut shared_reads = Vec::new();
    for (name, op) in old_ops {
        match new_ops.get(name) {
            None => return Err(Ineligible::ExistingOperationRemoved),
            Some(new_op) if op != new_op => return Err(Ineligible::ExistingOperationChanged),
            Some(_) if read_only(op) => shared_reads.push(name.clone()),
            Some(_) => {}
        }
    }
    let mut added_reads = Vec::new();
    for (name, op) in new_ops {
        if !old_ops.contains_key(name) {
            if !read_only(op) {
                return Err(Ineligible::NonReadOperationAdded);
            }
            added_reads.push(name.clone());
        }
    }
    if added_reads.is_empty() {
        return Err(Ineligible::NoAddition);
    }
    let old_fingerprint = crate::contract_fingerprint_with_all_extensions(&old, wire);
    let new_fingerprint = crate::contract_fingerprint_with_all_extensions(&new, wire);
    if old_fingerprint == new_fingerprint {
        return Err(Ineligible::FingerprintUnchanged);
    }
    Ok(AdditiveOperationPair {
        old_digest: digest(&old),
        new_digest: digest(&new),
        old_fingerprint,
        new_fingerprint,
        wire,
        shared_reads,
        added_reads,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const OLD: &str = r#"
actor Member
resource Member { fields { id: Id } rows read when true }
resource Item { fields { id: Id; owner: Member; label: Text } rows read when owner = actor expose read { select id, label } }
operation read existing { input { text: Text } output { length: Int } allow actor != null effect none deadline 2s implementation "compute.old" }
operation job background { input {} output {} allow actor != null effect none deadline 2s implementation "compute.background" }
"#;
    const ADD: &str = r#"
operation read added { input {} output { length: Int } allow false effect none deadline 2s implementation "compute.new" }
"#;
    fn pair(old: &str, new: &str, wire: IdWire) -> Result<AdditiveOperationPair, Ineligible> {
        additive_operation_pair((old, Form::A), (new, Form::A), wire)
    }

    #[test]
    fn exact_pair_and_shared_intersection_both_directions() {
        let new = format!("{OLD}{ADD}");
        for wire in [IdWire::DecimalString, IdWire::SafeNumber] {
            let p = pair(OLD, &new, wire).expect("valid additive pair");
            let old_facts = load_str(OLD, Form::A).expect("old facts").execution;
            let new_facts = load_str(&new, Form::A).expect("new facts").execution;
            assert_eq!(p.old_digest(), digest(&old_facts));
            assert_eq!(p.new_digest(), digest(&new_facts));
            assert_eq!(p.old_fingerprint(), crate::contract_fingerprint_with_all_extensions(&old_facts, wire));
            assert_eq!(p.new_fingerprint(), crate::contract_fingerprint_with_all_extensions(&new_facts, wire));
            assert_ne!(p.old_fingerprint(), p.new_fingerprint());
            assert_ne!(p.old_digest(), p.new_digest());
            assert_eq!(p.id_wire(), wire);
            assert_eq!(p.shared_reads(), &["existing"]);
            assert_eq!(p.added_reads(), &["added"]);
            for (client, server, facts) in
                [(p.old_fingerprint(), p.new_fingerprint(), p.new_digest()), (p.new_fingerprint(), p.old_fingerprint(), p.old_digest())]
            {
                assert!(p.shared_read_candidate(client, server, facts, wire, "existing"));
                for name in ["added", "background", "unknown", ""] {
                    assert!(!p.shared_read_candidate(client, server, facts, wire, name));
                }
                assert!(!p.shared_read_candidate("forged", server, facts, wire, "existing"));
                assert!(!p.shared_read_candidate(client, "forged", facts, wire, "existing"));
                assert!(!p.shared_read_candidate(client, server, "forged", wire, "existing"));
                let wrong_facts = if facts == p.old_digest() { p.new_digest() } else { p.old_digest() };
                assert!(!p.shared_read_candidate(client, server, wrong_facts, wire, "existing"));
                assert!(!p.shared_read_candidate(client, server, facts, IdWire::Legacy, "existing"));
                assert!(!p.shared_read_candidate(client, client, facts, wire, "existing"));
            }
        }
    }

    #[test]
    fn all_existing_operation_facts_must_match_not_just_public_shape() {
        for (before, after) in [
            ("allow actor != null", "allow false"),
            ("compute.old", "compute.other"),
            ("length: Int", "length: Text"),
            ("text: Text", "text: Text?"),
            ("deadline 2s", "deadline 3s"),
        ] {
            let new = format!("{}{ADD}", OLD.replace(before, after));
            assert_eq!(pair(OLD, &new, IdWire::DecimalString), Err(Ineligible::ExistingOperationChanged), "{before} -> {after}");
        }
        let same_shape = OLD.replace("allow actor != null", "allow false");
        let old_facts = load_str(OLD, Form::A).expect("old").execution;
        let changed = load_str(&same_shape, Form::A).expect("changed").execution;
        assert_eq!(
            crate::contract_fingerprint_with_all_extensions(&old_facts, IdWire::DecimalString),
            crate::contract_fingerprint_with_all_extensions(&changed, IdWire::DecimalString)
        );
        assert_ne!(digest(&old_facts), digest(&changed));
    }

    #[test]
    fn resource_policy_field_exposure_and_global_changes_refused() {
        for (before, after) in [
            ("owner = actor", "false"),
            ("label: Text", "label: Text?"),
            ("label: Text", "label: Text default database"),
            ("select id, label", "select id"),
            ("rows read when true", "rows read when false"),
        ] {
            let new = format!("{}{ADD}", OLD.replace(before, after));
            assert_eq!(pair(OLD, &new, IdWire::DecimalString), Err(Ineligible::GlobalFactsChanged), "{before} -> {after}");
        }
    }

    #[test]
    fn removal_identity_noop_new_job_and_invalid_definitions_refused() {
        let new = format!("{OLD}{ADD}");
        assert_eq!(pair(&new, OLD, IdWire::DecimalString), Err(Ineligible::ExistingOperationRemoved));
        assert_eq!(pair(OLD, OLD, IdWire::DecimalString), Err(Ineligible::NoAddition));
        assert_eq!(
            pair(OLD, &format!("{OLD}{}", ADD.replace("operation read", "operation job")), IdWire::DecimalString),
            Err(Ineligible::NonReadOperationAdded)
        );
        assert_eq!(pair("invalid", &new, IdWire::DecimalString), Err(Ineligible::OldDefinitionInvalid));
        assert_eq!(pair(OLD, "invalid", IdWire::DecimalString), Err(Ineligible::NewDefinitionInvalid));
    }
}
