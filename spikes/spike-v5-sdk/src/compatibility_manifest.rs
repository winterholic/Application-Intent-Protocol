//! Operator-only, bounded and immutable contract-pair admission configuration.
//! This module is not wired to HTTP and grants no permission. Integrators must
//! use the real preflight receipt and current marker under the existing DB fence.
use crate::compatibility::{additive_operation_pair, AdditiveOperationPair, Ineligible};
use serde::Deserialize;
use serde_json::{json, Value};
use spike_v1_fixture::{digest, Form};
use spike_v2_read::id_wire::IdWire;
use std::collections::{BTreeMap, BTreeSet};

pub const COMPATIBILITY_VERSION: &str = "aip-operation-compatibility/1";
const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_PAIRS: usize = 8;
const MAX_READS: usize = 128;

#[derive(Debug, PartialEq, Eq)]
pub enum ManifestError {
    TooLarge,
    InvalidJson,
    InvalidVersion,
    InvalidPairCount,
    InvalidWire,
    InvalidPreflight,
    PairIneligible(Ineligible),
    PinMismatch,
    PairNotDeployed,
    InvalidReadList,
    DuplicatePeer,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OperatorManifest {
    manifest_version: String,
    pairs: Vec<OperatorPair>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OperatorPair {
    old_definition: String,
    new_definition: String,
    old_facts_digest: String,
    new_facts_digest: String,
    old_fingerprint: String,
    new_fingerprint: String,
    id_wire: String,
    allow_shared_reads: Vec<String>,
}

struct ApprovedPair {
    eligibility: AdditiveOperationPair,
    allowed: BTreeSet<String>,
}

/// No public fields, serde constructor, alias insertion, or mutable access.
/// Keep it startup-scoped; replacing a manifest requires a fresh preflight.
pub struct CompatibilityAdmission {
    schema: String,
    deployed_digest: String,
    deployed_fingerprint: String,
    wire: IdWire,
    peers: BTreeMap<String, ApprovedPair>,
}

/// Internal server context. Only construct from the verified current database
/// marker while the normal request deployment fence is held. Not an auth token.
pub struct FencedDeployment<'a> {
    pub schema: &'a str,
    pub marker_digest: &'a str,
    pub fingerprint: &'a str,
    pub wire: IdWire,
}

/// Immutable selected identity borrowed from the trusted manifest, not from
/// the caller's header. Must only be used while the same fence is held and
/// after the normal operation policy/worker/principal checks succeed.
pub struct SelectedOperation<'a> {
    selected: &'a str,
    deployment: &'a CompatibilityAdmission,
}

impl SelectedOperation<'_> {
    fn metadata(&self) -> Value {
        json!({"version": COMPATIBILITY_VERSION, "serverFingerprint": self.deployment.deployed_fingerprint,
            "serverFactsDigest": self.deployment.deployed_digest})
    }

    /// Only decorate a successful current-runtime result. Never change errors
    /// into successes, do not accept missing output, and do not copy metadata
    /// from a worker or client. The caller must not send the success if this
    /// method refuses it; the normal authorization/deployment fence still applies.
    pub fn stamp_success(&self, result: &mut Value) -> bool {
        if result["ok"] != true || !result.get("output").is_some_and(Value::is_object) {
            return false;
        }
        // The output came from current operation execution. Discard any other
        // result metadata rather than projecting arbitrary worker fields.
        *result = json!({"ok":true,"output":result["output"],"contractFingerprint":self.selected,
            "idWire":self.deployment.wire.label(),"compatibility":self.metadata()});
        true
    }
}

impl CompatibilityAdmission {
    /// `operator_json` must come from a trusted private deployment configuration,
    /// never a request, SDK, database row or untrusted remote service. `preflight`
    /// must be the successful receipt from the real current database's
    /// `aip_migrate::preflight`, not a manifest or client assertion.
    /// Runtime must also retain its ordinary request-level deployment fence.
    pub fn from_operator_json(
        operator_json: &str,
        schema: &str,
        deployed_facts: &Value,
        preflight: &Value,
        wire: IdWire,
    ) -> Result<Self, ManifestError> {
        if operator_json.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge);
        }
        if !matches!(wire, IdWire::SafeNumber | IdWire::DecimalString) {
            return Err(ManifestError::InvalidWire);
        }
        let deployed_digest = digest(deployed_facts);
        if preflight["ok"] != true
            || preflight["schema"].as_str() != Some(schema)
            || preflight["factsDigest"].as_str() != Some(deployed_digest.as_str())
        {
            return Err(ManifestError::InvalidPreflight);
        }
        let manifest: OperatorManifest = serde_json::from_str(operator_json).map_err(|_| ManifestError::InvalidJson)?;
        if manifest.manifest_version != COMPATIBILITY_VERSION {
            return Err(ManifestError::InvalidVersion);
        }
        if manifest.pairs.is_empty() || manifest.pairs.len() > MAX_PAIRS {
            return Err(ManifestError::InvalidPairCount);
        }
        let mut peers = BTreeMap::new();
        // A matching validated pair establishes the runtime fingerprint. Do not
        // generate from arbitrary malformed facts passed as a forged receipt.
        let mut deployed_fingerprint = None;
        for entry in manifest.pairs {
            if entry.id_wire != wire.label() {
                return Err(ManifestError::InvalidWire);
            }
            let pair = additive_operation_pair((&entry.old_definition, Form::A), (&entry.new_definition, Form::A), wire)
                .map_err(ManifestError::PairIneligible)?;
            if entry.old_facts_digest != pair.old_digest()
                || entry.new_facts_digest != pair.new_digest()
                || entry.old_fingerprint != pair.old_fingerprint()
                || entry.new_fingerprint != pair.new_fingerprint()
            {
                return Err(ManifestError::PinMismatch);
            }
            let (served, peer) = if deployed_digest == pair.old_digest() {
                (pair.old_fingerprint(), pair.new_fingerprint())
            } else if deployed_digest == pair.new_digest() {
                (pair.new_fingerprint(), pair.old_fingerprint())
            } else {
                return Err(ManifestError::PairNotDeployed);
            };
            if deployed_fingerprint.as_deref().is_some_and(|fp| fp != served) {
                return Err(ManifestError::PinMismatch);
            }
            deployed_fingerprint = Some(served.to_owned());
            if entry.allow_shared_reads.is_empty() || entry.allow_shared_reads.len() > MAX_READS {
                return Err(ManifestError::InvalidReadList);
            }
            let mut allowed = BTreeSet::new();
            for operation in entry.allow_shared_reads {
                if !pair.shared_reads().contains(&operation) || !allowed.insert(operation) {
                    return Err(ManifestError::InvalidReadList);
                }
            }
            // Both exact duplicates and conflicting peer fingerprints are
            // ambiguous. Never union operation sets or silently prefer one.
            if peers.insert(peer.to_owned(), ApprovedPair { eligibility: pair, allowed }).is_some() {
                return Err(ManifestError::DuplicatePeer);
            }
        }
        Ok(Self {
            schema: schema.to_owned(),
            deployed_digest,
            deployed_fingerprint: deployed_fingerprint.ok_or(ManifestError::InvalidPairCount)?,
            wire,
            peers,
        })
    }

    /// Startup consistency check. This does not read a database marker; the
    /// service must have supplied real preflight and the request fence is still required.
    pub fn matches_deployment(&self, schema: &str, facts: &Value, expected_marker: &str, fingerprint: &str, wire: IdWire) -> bool {
        schema == self.schema
            && expected_marker == self.deployed_digest
            && digest(facts) == self.deployed_digest
            && fingerprint == self.deployed_fingerprint
            && wire == self.wire
    }

    fn peer<'a>(&'a self, client_fingerprint: &str, current: &FencedDeployment<'_>) -> Option<(&'a String, &'a ApprovedPair)> {
        if current.schema != self.schema
            || current.marker_digest != self.deployed_digest
            || current.fingerprint != self.deployed_fingerprint
            || current.wire != self.wire
        {
            return None;
        }
        self.peers.get_key_value(client_fingerprint)
    }

    /// Exact versioned compatibility discovery. Distinct from the ordinary
    /// availability catalog; the response contains only current compiled
    /// descriptors for explicitly approved common read names, with no legacy
    /// facts, policy expressions, infrastructure or unrelated operations.
    /// Must execute after normal authentication, admission and live DB fence.
    pub fn select_discovery(
        &self,
        method: &str,
        path: &str,
        body: &Value,
        client_fingerprint: &str,
        current: &FencedDeployment<'_>,
        current_facts: &Value,
    ) -> Option<Value> {
        if method != "POST"
            || path != "/capabilities"
            || *body != json!({"compatibility":COMPATIBILITY_VERSION})
            || digest(current_facts) != self.deployed_digest
        {
            return None;
        }
        let (selected, pair) = self.peer(client_fingerprint, current)?;
        let descriptors = crate::operation_descriptors(current_facts);
        let mut operations = serde_json::Map::new();
        for name in &pair.allowed {
            let descriptor = descriptors.get(name)?;
            if descriptor["lifetime"] != "sync" || descriptor["effect"] != "none" {
                return None;
            }
            operations.insert(name.clone(), descriptor.clone());
        }
        let identity = SelectedOperation { selected, deployment: self };
        Some(json!({"ok":true,"contractFingerprint":selected,"idWire":self.wire.label(),
            "compatibility":identity.metadata(),"operations":operations}))
    }

    /// Selection of a cross-version operation identity, NOT authorization.
    /// Call only under the ordinary deployment fence, then run the CURRENT
    /// operation validator, current policy and worker. No write or status route.
    pub fn select_operation_identity<'a>(
        &'a self,
        method: &str,
        path: &str,
        body: &Value,
        client_fingerprint: &str,
        current: &FencedDeployment<'_>,
    ) -> Option<SelectedOperation<'a>> {
        if method != "POST" || path != "/operation" {
            return None;
        }
        let request = body.as_object().filter(|body| body.len() == 2 && body.get("input").is_some_and(Value::is_object))?;
        let operation = request.get("operation")?.as_str()?;
        let (selected, pair) = self.peer(client_fingerprint, current)?;
        if pair.allowed.contains(operation)
            && pair.eligibility.shared_read_candidate(selected, current.fingerprint, current.marker_digest, current.wire, operation)
        {
            Some(SelectedOperation { selected, deployment: self })
        } else {
            None
        }
    }

    /// Legacy offline predicate retained for callers/tests. Returns the
    /// manifest-owned selected key rather than a reference to the request.
    pub fn select_operation<'a>(
        &'a self,
        method: &str,
        path: &str,
        body: &Value,
        client_fingerprint: &str,
        current_schema: &str,
        current_marker_digest: &str,
        current_fingerprint: &str,
        wire: IdWire,
    ) -> Option<&'a str> {
        self.select_operation_identity(
            method,
            path,
            body,
            client_fingerprint,
            &FencedDeployment { schema: current_schema, marker_digest: current_marker_digest, fingerprint: current_fingerprint, wire },
        )
        .map(|selection| selection.selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use spike_v1_fixture::load_str;
    const OLD: &str = r#"
actor Member
resource Member { fields { id: Id } rows read when true }
operation read existing { input { text: Text } output { length: Int } allow actor != null effect none deadline 2s implementation "compute.old" }
operation read unlisted { input {} output {} allow actor != null effect none deadline 2s implementation "compute.unlisted" }
operation job background { input {} output {} allow actor != null effect none deadline 2s implementation "compute.background" }
"#;
    const ADD: &str = r#"operation read added { input {} output { length: Int } allow false effect none deadline 2s implementation "compute.new" }"#;
    const WIRE: IdWire = IdWire::DecimalString;
    const SCHEMA: &str = "aip_contract_test";
    fn facts(source: &str) -> Value {
        load_str(source, Form::A).expect("validated test fixture").execution
    }
    fn receipt(facts: &Value) -> Value {
        json!({"ok":true,"schema":SCHEMA,"factsDigest":digest(facts),"structureDigest":"a".repeat(64)})
    }
    fn entry(old: &str, new: &str) -> Value {
        let p = additive_operation_pair((old, Form::A), (new, Form::A), WIRE).expect("eligible fixture");
        json!({"oldDefinition":old,"newDefinition":new,"oldFactsDigest":p.old_digest(),"newFactsDigest":p.new_digest(),
            "oldFingerprint":p.old_fingerprint(),"newFingerprint":p.new_fingerprint(),"idWire":WIRE.label(),"allowSharedReads":["existing"]})
    }
    fn manifest(entries: Vec<Value>) -> Value {
        json!({"manifestVersion":"aip-operation-compatibility/1","pairs":entries})
    }
    fn admission(m: &Value, deployed: &Value) -> Result<CompatibilityAdmission, ManifestError> {
        CompatibilityAdmission::from_operator_json(&m.to_string(), SCHEMA, deployed, &receipt(deployed), WIRE)
    }
    fn body(name: &str) -> Value {
        json!({"operation":name,"input":{"text":"hello"}})
    }
    fn assert_error(result: Result<CompatibilityAdmission, ManifestError>, expected: ManifestError) {
        assert_eq!(result.err(), Some(expected));
    }

    #[test]
    fn explicit_operator_pair_only_allows_exact_listed_read_both_deployments() {
        let new = format!("{OLD}\n{ADD}");
        let e = entry(OLD, &new);
        let m = manifest(vec![e.clone()]);
        for (deployed, server, peer) in [(facts(OLD), "oldFingerprint", "newFingerprint"), (facts(&new), "newFingerprint", "oldFingerprint")] {
            let a = admission(&m, &deployed).expect("valid startup pins");
            let server_fp = e[server].as_str().expect("server fp");
            let peer_fp = e[peer].as_str().expect("peer fp");
            let marker = digest(&deployed);
            let select = |name| a.select_operation("POST", "/operation", &body(name), peer_fp, SCHEMA, &marker, server_fp, WIRE);
            assert_eq!(select("existing"), Some(peer_fp));
            for name in ["unlisted", "added", "background", "unknown", ""] {
                assert_eq!(select(name), None);
            }
            for path in ["/read", "/apply", "/status", "/capabilities", "/jobs/enqueue", "/operation/", "/events/read"] {
                assert_eq!(a.select_operation("POST", path, &body("existing"), peer_fp, SCHEMA, &marker, server_fp, WIRE), None);
            }
            assert_eq!(a.select_operation("GET", "/operation", &body("existing"), peer_fp, SCHEMA, &marker, server_fp, WIRE), None);
            for bad in [
                json!({"operation":"existing"}),
                json!({"operation":"existing","input":[]}),
                json!({"operation":"existing","input":{},"key":"bad"}),
                json!({"operation":7,"input":{}}),
            ] {
                assert_eq!(a.select_operation("POST", "/operation", &bad, peer_fp, SCHEMA, &marker, server_fp, WIRE), None);
            }
            assert_eq!(a.select_operation("POST", "/operation", &body("existing"), peer_fp, "aip_wrong", &marker, server_fp, WIRE), None);
            assert_eq!(a.select_operation("POST", "/operation", &body("existing"), peer_fp, SCHEMA, "stale", server_fp, WIRE), None);
            assert_eq!(a.select_operation("POST", "/operation", &body("existing"), peer_fp, SCHEMA, &marker, "stale", WIRE), None);
            assert_eq!(a.select_operation("POST", "/operation", &body("existing"), "forged", SCHEMA, &marker, server_fp, WIRE), None);
            assert_eq!(a.select_operation("POST", "/operation", &body("existing"), server_fp, SCHEMA, &marker, server_fp, WIRE), None);
            assert_eq!(a.select_operation("POST", "/operation", &body("existing"), peer_fp, SCHEMA, &marker, server_fp, IdWire::SafeNumber), None);
        }
    }

    #[test]
    fn startup_refuses_forged_stale_or_wrong_schema_preflight_and_mismatched_pins() {
        let new = format!("{OLD}\n{ADD}");
        let e = entry(OLD, &new);
        let m = manifest(vec![e.clone()]);
        let old = facts(OLD);
        for receipt in [
            json!({}),
            json!({"ok":false,"schema":SCHEMA,"factsDigest":digest(&old)}),
            json!({"ok":true,"schema":"aip_other","factsDigest":digest(&old)}),
            receipt(&facts(&new)),
        ] {
            assert_error(CompatibilityAdmission::from_operator_json(&m.to_string(), SCHEMA, &old, &receipt, WIRE), ManifestError::InvalidPreflight);
        }
        for name in ["oldFactsDigest", "newFactsDigest", "oldFingerprint", "newFingerprint"] {
            let mut changed = e.clone();
            changed[name] = json!("a".repeat(64));
            assert_error(admission(&manifest(vec![changed]), &old), ManifestError::PinMismatch);
        }
        let mut wrong_wire = e.clone();
        wrong_wire["idWire"] = json!(IdWire::SafeNumber.label());
        assert_error(admission(&manifest(vec![wrong_wire]), &old), ManifestError::InvalidWire);
        let different = facts(&OLD.replace("compute.old", "compute.other"));
        assert_error(admission(&m, &different), ManifestError::PairNotDeployed);
        let mut changed = e;
        changed["newDefinition"] = json!(new.replace("compute.old", "compute.other"));
        assert_error(admission(&manifest(vec![changed]), &old), ManifestError::PairIneligible(Ineligible::ExistingOperationChanged));
    }

    #[test]
    fn duplicate_conflicting_peer_and_unapproved_intersections_refused() {
        let new = format!("{OLD}\n{ADD}");
        let old = facts(OLD);
        let e = entry(OLD, &new);
        assert_error(admission(&manifest(vec![e.clone(), e.clone()]), &old), ManifestError::DuplicatePeer);
        // New-only operation private policy changes keep the same public peer
        // fingerprint, but represent distinct facts digests. No implicit union.
        let conflict = entry(OLD, &new.replace("allow false", "allow true"));
        assert_eq!(conflict["newFingerprint"], e["newFingerprint"]);
        assert_ne!(conflict["newFactsDigest"], e["newFactsDigest"]);
        assert_error(admission(&manifest(vec![e.clone(), conflict]), &old), ManifestError::DuplicatePeer);
        for list in [
            json!([]),
            json!(["existing", "existing"]),
            json!(["added"]),
            json!(["background"]),
            json!(["unknown"]),
            json!(vec!["existing"; MAX_READS + 1]),
        ] {
            let mut changed = e.clone();
            changed["allowSharedReads"] = list;
            assert_error(admission(&manifest(vec![changed]), &old), ManifestError::InvalidReadList);
        }
        let distinct = entry(OLD, &new.replace("operation read added", "operation read other"));
        assert_ne!(distinct["newFingerprint"], e["newFingerprint"]);
        assert!(admission(&manifest(vec![e, distinct]), &old).is_ok());
    }

    #[test]
    fn manifest_is_bounded_strict_and_versioned() {
        let new = format!("{OLD}\n{ADD}");
        let e = entry(OLD, &new);
        let old = facts(OLD);
        let r = receipt(&old);
        assert_error(
            CompatibilityAdmission::from_operator_json(&"x".repeat(MAX_MANIFEST_BYTES + 1), SCHEMA, &old, &r, WIRE),
            ManifestError::TooLarge,
        );
        for raw in ["{", r#"{"manifestVersion":"aip-operation-compatibility/1","manifestVersion":"aip-operation-compatibility/1","pairs":[]}"#] {
            assert_error(CompatibilityAdmission::from_operator_json(raw, SCHEMA, &old, &r, WIRE), ManifestError::InvalidJson);
        }
        let mut bad = manifest(vec![e.clone()]);
        bad["extra"] = json!(true);
        assert_error(admission(&bad, &old), ManifestError::InvalidJson);
        let mut bad = manifest(vec![e.clone()]);
        bad["manifestVersion"] = json!("v2");
        assert_error(admission(&bad, &old), ManifestError::InvalidVersion);
        let mut bad = e.clone();
        bad["alias"] = json!("forged");
        assert_error(admission(&manifest(vec![bad]), &old), ManifestError::InvalidJson);
        assert_error(admission(&manifest(vec![]), &old), ManifestError::InvalidPairCount);
        assert_error(admission(&manifest(vec![e; MAX_PAIRS + 1]), &old), ManifestError::InvalidPairCount);
        assert_error(CompatibilityAdmission::from_operator_json("{}", SCHEMA, &old, &r, IdWire::Legacy), ManifestError::InvalidWire);
    }
    #[test]
    fn explicit_discovery_projects_only_current_allowed_generated_descriptors() {
        let new = format!("{OLD}\n{ADD}");
        let entry = entry(OLD, &new);
        let manifest = manifest(vec![entry.clone()]);
        for (current, server, peer) in [(facts(OLD), "oldFingerprint", "newFingerprint"), (facts(&new), "newFingerprint", "oldFingerprint")] {
            let admission = admission(&manifest, &current).expect("approved manifest");
            let marker = digest(&current);
            let fp = entry[server].as_str().expect("server fingerprint");
            let peer = entry[peer].as_str().expect("peer fingerprint");
            assert!(admission.matches_deployment(SCHEMA, &current, &marker, fp, WIRE));
            assert!(!admission.matches_deployment(SCHEMA, &current, "stale", fp, WIRE));
            let fenced = FencedDeployment { schema: SCHEMA, marker_digest: &marker, fingerprint: fp, wire: WIRE };
            let body = json!({"compatibility":COMPATIBILITY_VERSION});
            let expected = json!({"ok":true,"contractFingerprint":peer,"idWire":WIRE.label(),"compatibility":{
                "version":COMPATIBILITY_VERSION,"serverFingerprint":fp,"serverFactsDigest":marker},"operations":{"existing":crate::operation_descriptors(&current)["existing"]}});
            assert_eq!(admission.select_discovery("POST", "/capabilities", &body, peer, &fenced, &current), Some(expected));
            for invalid in [json!({}), json!({"compatibility":"unknown"}), json!({"compatibility":COMPATIBILITY_VERSION,"extra":true})] {
                assert!(admission.select_discovery("POST", "/capabilities", &invalid, peer, &fenced, &current).is_none());
            }
            assert!(admission.select_discovery("GET", "/capabilities", &body, peer, &fenced, &current).is_none());
            assert!(admission.select_discovery("POST", "/operation", &body, peer, &fenced, &current).is_none());
            assert!(admission.select_discovery("POST", "/capabilities", &body, "forged", &fenced, &current).is_none());
            assert!(admission.select_discovery("POST", "/capabilities", &body, fp, &fenced, &current).is_none());
            let stale = FencedDeployment { marker_digest: "stale", ..fenced };
            assert!(admission.select_discovery("POST", "/capabilities", &body, peer, &stale, &current).is_none());
        }
    }

    #[test]
    fn selected_operation_identity_stamps_only_success_and_never_worker_or_caller_metadata() {
        let new = format!("{OLD}\n{ADD}");
        let old = facts(OLD);
        let entry = entry(OLD, &new);
        let a = admission(&manifest(vec![entry.clone()]), &old).expect("approved manifest");
        let marker = digest(&old);
        let server = entry["oldFingerprint"].as_str().expect("server fingerprint");
        let peer = entry["newFingerprint"].as_str().expect("peer fingerprint").to_owned();
        let f = FencedDeployment { schema: SCHEMA, marker_digest: &marker, fingerprint: server, wire: WIRE };
        let selected = a.select_operation_identity("POST", "/operation", &body("existing"), &peer, &f).expect("listed shared operation");
        // Selection owns no reference to the incoming header.
        drop(peer);
        let mut success = json!({"ok":true,"output":{"length":1},"contractFingerprint":"worker-forged","idWire":"worker-forged","compatibility":{"forged":true},"unrelated":"discard"});
        assert!(selected.stamp_success(&mut success));
        assert_eq!(
            success,
            json!({"ok":true,"output":{"length":1},"contractFingerprint":entry["newFingerprint"],"idWire":WIRE.label(),
            "compatibility":{"version":COMPATIBILITY_VERSION,"serverFingerprint":server,"serverFactsDigest":marker}})
        );
        for mut failure in [
            json!({"ok":false,"code":"WIRE.UNAUTHENTICATED"}),
            json!({"ok":false,"code":"WIRE.DEPLOYMENT_CHANGED"}),
            json!({"ok":true}),
            json!({"ok":true,"output":[]}),
        ] {
            let unchanged = failure.clone();
            assert!(!selected.stamp_success(&mut failure));
            assert_eq!(failure, unchanged);
        }
        let peer = entry["newFingerprint"].as_str().expect("peer fingerprint");
        let stale = FencedDeployment { marker_digest: "stale", ..f };
        assert!(a.select_operation_identity("POST", "/operation", &body("existing"), peer, &stale).is_none());
    }
}
