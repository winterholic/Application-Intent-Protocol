//! Conservative, offline eligibility for an explicitly approved future routing pair.
//! This is not a server allowlist. Neither fingerprints nor this report authenticate requests.
//! The deployed/current facts digest must remain behind the existing deployment fence.
use serde_json::Value;
use spike_v1_fixture::contract_metadata::IdWire;
use spike_v1_fixture::{digest, load_str, Form};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ineligible {
    OldDefinitionInvalid,
    NewDefinitionInvalid,
    GlobalFactsChanged,
    ExistingOperationChanged,
    ExistingOperationRemoved,
    /// The newer version adds an operation that is neither a synchronous effect-none read nor a durable job.
    NonReadOperationAdded,
    NoAddition,
    FingerprintUnchanged,
}

/// Which contract surface a deployment serves, and therefore which generated fingerprint its clients pin. The PostgreSQL service
/// always serves everything (`AllExtensions`); a MySQL deployment serves the narrowest surface its configuration allows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    /// Reads and `/apply` only.
    Apply,
    /// Plus read extensions and operations.
    Extensions,
    /// Plus write extensions and durable jobs.
    #[default]
    AllExtensions,
}

impl Scope {
    pub fn label(self) -> &'static str {
        match self {
            Scope::Apply => "apply",
            Scope::Extensions => "extensions",
            Scope::AllExtensions => "all-extensions",
        }
    }

    pub fn parse(label: &str) -> Option<Self> {
        [Scope::Apply, Scope::Extensions, Scope::AllExtensions].into_iter().find(|scope| scope.label() == label)
    }

    pub fn fingerprint(self, facts: &Value, wire: IdWire) -> String {
        match self {
            Scope::Apply => crate::contract_fingerprint_with_apply(facts, wire),
            Scope::Extensions => crate::contract_fingerprint_with_extensions(facts, wire),
            Scope::AllExtensions => crate::contract_fingerprint_with_all_extensions(facts, wire),
        }
    }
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
    scope: Scope,
    shared_reads: Vec<String>,
    added_reads: Vec<String>,
    shared_jobs: Vec<String>,
    added_jobs: Vec<String>,
    /// `Resource.transition`, `Resource.$create`, `Resource.$upsert`, `Resource.$compose`: the action names `/apply` carries.
    shared_writes: BTreeSet<String>,
    /// `Resource.name` of the public write extensions both versions declare.
    shared_write_extensions: BTreeSet<String>,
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
    pub fn scope(&self) -> Scope {
        self.scope
    }
    pub fn shared_reads(&self) -> &[String] {
        &self.shared_reads
    }
    pub fn added_reads(&self) -> &[String] {
        &self.added_reads
    }
    pub fn shared_jobs(&self) -> &[String] {
        &self.shared_jobs
    }
    pub fn added_jobs(&self) -> &[String] {
        &self.added_jobs
    }
    pub fn shared_writes(&self) -> &BTreeSet<String> {
        &self.shared_writes
    }
    pub fn shared_write_extensions(&self) -> &BTreeSet<String> {
        &self.shared_write_extensions
    }

    /// Candidate intersection only, in either SDK/server direction. The server's
    /// actual normalized facts digest and generated fingerprint must both match
    /// the selected endpoint. Never use this for discovery or deployment
    /// authorization; actual routing needs explicit configuration and current policy.
    pub fn shared_read_candidate(
        &self,
        client_fingerprint: &str,
        server_fingerprint: &str,
        server_digest: &str,
        wire: IdWire,
        operation: &str,
    ) -> bool {
        self.is_peer_pair(client_fingerprint, server_fingerprint, server_digest, wire) && self.shared_reads.iter().any(|name| name == operation)
    }

    /// Whether (client, server) is exactly this pair in one of its two directions, for the server's real digest and wire.
    pub fn is_peer_pair(&self, client_fingerprint: &str, server_fingerprint: &str, server_digest: &str, wire: IdWire) -> bool {
        self.wire == wire
            && ((client_fingerprint == self.old_fingerprint && server_fingerprint == self.new_fingerprint && server_digest == self.new_digest)
                || (client_fingerprint == self.new_fingerprint && server_fingerprint == self.old_fingerprint && server_digest == self.old_digest))
    }
}

/// The action names `/apply` can carry for these facts.
fn write_action_names(facts: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for (resource, definition) in facts["resources"].as_object().into_iter().flatten() {
        for transition in definition["transitions"].as_object().into_iter().flatten().map(|(name, _)| name) {
            names.insert(format!("{resource}.{transition}"));
        }
        for form in ["$create", "$upsert", "$compose"] {
            names.insert(format!("{resource}.{form}"));
        }
    }
    names
}

fn public_write_extensions(facts: &Value) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for (resource, definition) in facts["resources"].as_object().into_iter().flatten() {
        for (name, extension) in definition["extensions"].as_object().into_iter().flatten() {
            if extension["kind"] == "write" && extension["effect"] == "db" && extension["internal"] != true {
                names.insert(format!("{resource}.{name}"));
            }
        }
    }
    names
}

/// V1 accepts only new named synchronous effect-none operations. Full normalized
/// execution facts, including policies, tenant predicates, storage and defaults,
/// must otherwise be identical. Public shape similarity alone is NOT sufficient.
/// An empty old operation map is allowed but yields no cross-version calls.
///
/// A newer version may also add durable `job` operations. Because every fact except the operation map is identical and every old
/// operation is byte-identical, every transition, extension, bundle step, compose and resource read, and every existing operation,
/// is the same declaration in both versions: that identity is the proof that a write or a job enqueue means the same thing to both.
pub fn additive_operation_pair(old: (&str, Form), new: (&str, Form), wire: IdWire) -> Result<AdditiveOperationPair, Ineligible> {
    additive_operation_pair_scoped(old, new, wire, Scope::AllExtensions)
}

pub fn additive_operation_pair_scoped(old: (&str, Form), new: (&str, Form), wire: IdWire, scope: Scope) -> Result<AdditiveOperationPair, Ineligible> {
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
    let job = |op: &Value| op["kind"] == "job";
    let mut shared_reads = Vec::new();
    let mut shared_jobs = Vec::new();
    for (name, op) in old_ops {
        match new_ops.get(name) {
            None => return Err(Ineligible::ExistingOperationRemoved),
            Some(new_op) if op != new_op => return Err(Ineligible::ExistingOperationChanged),
            Some(_) if read_only(op) => shared_reads.push(name.clone()),
            Some(_) if job(op) => shared_jobs.push(name.clone()),
            Some(_) => {}
        }
    }
    let mut added_reads = Vec::new();
    let mut added_jobs = Vec::new();
    for (name, op) in new_ops {
        if !old_ops.contains_key(name) {
            if read_only(op) {
                added_reads.push(name.clone());
            } else if job(op) {
                added_jobs.push(name.clone());
            } else {
                return Err(Ineligible::NonReadOperationAdded);
            }
        }
    }
    if added_reads.is_empty() && added_jobs.is_empty() {
        return Err(Ineligible::NoAddition);
    }
    let old_fingerprint = scope.fingerprint(&old, wire);
    let new_fingerprint = scope.fingerprint(&new, wire);
    if old_fingerprint == new_fingerprint {
        return Err(Ineligible::FingerprintUnchanged);
    }
    let shared_writes = write_action_names(&old).intersection(&write_action_names(&new)).cloned().collect();
    let shared_write_extensions = public_write_extensions(&old).intersection(&public_write_extensions(&new)).cloned().collect();
    Ok(AdditiveOperationPair {
        old_digest: digest(&old),
        new_digest: digest(&new),
        old_fingerprint,
        new_fingerprint,
        wire,
        scope,
        shared_reads,
        added_reads,
        shared_jobs,
        added_jobs,
        shared_writes,
        shared_write_extensions,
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
        // A new durable job is allowed; a new stream or anything else is not.
        assert!(pair(OLD, &format!("{OLD}{}", ADD.replace("operation read", "operation job")), IdWire::DecimalString).is_ok());
        assert_eq!(
            pair(
                OLD,
                &format!("{OLD}{}", ADD.replace("operation read added { input {}", "operation stream added { input {} chunk { text: Text(0..20) }")),
                IdWire::DecimalString
            ),
            Err(Ineligible::NonReadOperationAdded)
        );
        assert_eq!(pair("invalid", &new, IdWire::DecimalString), Err(Ineligible::OldDefinitionInvalid));
        assert_eq!(pair(OLD, "invalid", IdWire::DecimalString), Err(Ineligible::NewDefinitionInvalid));
    }
}
