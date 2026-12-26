//! Operator-only, bounded and immutable contract-pair admission configuration.
//! This module grants no permission. The PostgreSQL service (`aip service serve`, config `compatibility`) builds it from the real
//! preflight receipt and consults it only for `/operation` and the explicit `/capabilities` catalog, after the existing DB fence.
use crate::compatibility::{additive_operation_pair, AdditiveOperationPair, Ineligible};
use serde::Deserialize;
use serde_json::Value;
use spike_v1_fixture::{digest, Form};
use spike_v2_read::id_wire::IdWire;
use std::collections::{BTreeMap, BTreeSet};

pub const MANIFEST_VERSION: &str = "aip-operation-compatibility/1";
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
        if manifest.manifest_version != MANIFEST_VERSION {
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

    /// The fingerprint and facts digest this deployment serves, as the manifest pins them.
    pub fn served(&self) -> (&str, &str) {
        (&self.deployed_fingerprint, &self.deployed_digest)
    }

    /// Candidate discovery for the explicit compatibility catalog: the shared reads the manifest approves for exactly this peer.
    /// Same gating as `select_operation` (current marker, fingerprint, wire) and the same caveat: not an authorization decision.
    /// The body must be exactly `{"compatibility": "aip-operation-compatibility/1"}`.
    pub fn select_discovery(
        &self,
        method: &str,
        path: &str,
        body: &Value,
        client_fingerprint: &str,
        current: &FencedDeployment<'_>,
    ) -> Option<Vec<String>> {
        if method != "POST"
            || path != "/capabilities"
            || current.schema != self.schema
            || current.marker_digest != self.deployed_digest
            || current.fingerprint != self.deployed_fingerprint
            || current.wire != self.wire
        {
            return None;
        }
        let request = body.as_object().filter(|body| body.len() == 1)?;
        if request.get("compatibility")?.as_str()? != MANIFEST_VERSION {
            return None;
        }
        let pair = self.peers.get(client_fingerprint)?;
        let names: Vec<String> = pair
            .allowed
            .iter()
            .filter(|name| pair.eligibility.shared_read_candidate(client_fingerprint, current.fingerprint, current.marker_digest, current.wire, name))
            .cloned()
            .collect();
        (!names.is_empty()).then_some(names)
    }

    /// A candidate response fingerprint for a cross-version operation, NOT an
    /// authorization decision. Call only with the actual current marker digest
    /// from the same DB transaction holding the ordinary deployment fence.
    /// Current principal, policy, operation validation, execution and response
    /// must still follow their normal checks; this method cannot admit writes.
    pub fn select_operation<'a>(
        &self,
        method: &str,
        path: &str,
        body: &Value,
        client_fingerprint: &'a str,
        current: &FencedDeployment<'_>,
    ) -> Option<&'a str> {
        if method != "POST"
            || path != "/operation"
            || current.schema != self.schema
            || current.marker_digest != self.deployed_digest
            || current.fingerprint != self.deployed_fingerprint
            || current.wire != self.wire
        {
            return None;
        }
        let request = body.as_object().filter(|body| body.len() == 2 && body.get("input").is_some_and(Value::is_object))?;
        let operation = request.get("operation")?.as_str()?;
        let pair = self.peers.get(client_fingerprint)?;
        if pair.allowed.contains(operation)
            && pair.eligibility.shared_read_candidate(client_fingerprint, current.fingerprint, current.marker_digest, current.wire, operation)
        {
            Some(client_fingerprint)
        } else {
            None
        }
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
            let current = FencedDeployment { schema: SCHEMA, marker_digest: &marker, fingerprint: server_fp, wire: WIRE };
            let select = |name| a.select_operation("POST", "/operation", &body(name), peer_fp, &current);
            assert_eq!(select("existing"), Some(peer_fp));
            for name in ["unlisted", "added", "background", "unknown", ""] {
                assert_eq!(select(name), None);
            }
            for path in ["/read", "/apply", "/status", "/capabilities", "/jobs/enqueue", "/operation/", "/events/read"] {
                assert_eq!(a.select_operation("POST", path, &body("existing"), peer_fp, &current), None);
            }
            assert_eq!(a.select_operation("GET", "/operation", &body("existing"), peer_fp, &current), None);
            for bad in [
                json!({"operation":"existing"}),
                json!({"operation":"existing","input":[]}),
                json!({"operation":"existing","input":{},"key":"bad"}),
                json!({"operation":7,"input":{}}),
            ] {
                assert_eq!(a.select_operation("POST", "/operation", &bad, peer_fp, &current), None);
            }
            assert_eq!(
                a.select_operation("POST", "/operation", &body("existing"), peer_fp, &FencedDeployment { schema: "aip_wrong", ..current }),
                None
            );
            assert_eq!(
                a.select_operation("POST", "/operation", &body("existing"), peer_fp, &FencedDeployment { marker_digest: "stale", ..current }),
                None
            );
            assert_eq!(
                a.select_operation("POST", "/operation", &body("existing"), peer_fp, &FencedDeployment { fingerprint: "stale", ..current }),
                None
            );
            assert_eq!(a.select_operation("POST", "/operation", &body("existing"), "forged", &current), None);
            assert_eq!(a.select_operation("POST", "/operation", &body("existing"), server_fp, &current), None);
            assert_eq!(
                a.select_operation("POST", "/operation", &body("existing"), peer_fp, &FencedDeployment { wire: IdWire::SafeNumber, ..current }),
                None
            );
        }
    }

    #[test]
    fn discovery_lists_exactly_the_approved_shared_reads_under_the_same_gates() {
        let new = format!("{OLD}\n{ADD}");
        let e = entry(OLD, &new);
        let m = manifest(vec![e.clone()]);
        let ask = json!({"compatibility":"aip-operation-compatibility/1"});
        for (deployed, server, peer) in [(facts(OLD), "oldFingerprint", "newFingerprint"), (facts(&new), "newFingerprint", "oldFingerprint")] {
            let a = admission(&m, &deployed).expect("valid startup pins");
            let (server_fp, peer_fp, marker) = (e[server].as_str().unwrap(), e[peer].as_str().unwrap(), digest(&deployed));
            assert_eq!(a.served(), (server_fp, marker.as_str()));
            let current = FencedDeployment { schema: SCHEMA, marker_digest: &marker, fingerprint: server_fp, wire: WIRE };
            assert_eq!(a.select_discovery("POST", "/capabilities", &ask, peer_fp, &current), Some(vec!["existing".to_owned()]));
            for (method, path, body, client, cur) in [
                ("GET", "/capabilities", &ask, peer_fp, &current),
                ("POST", "/operation", &ask, peer_fp, &current),
                ("POST", "/capabilities", &json!({"compatibility":"aip-operation-compatibility/2"}), peer_fp, &current),
                ("POST", "/capabilities", &json!({"compatibility":"aip-operation-compatibility/1","projection":"x"}), peer_fp, &current),
                ("POST", "/capabilities", &json!({}), peer_fp, &current),
                ("POST", "/capabilities", &ask, "forged", &current),
                ("POST", "/capabilities", &ask, server_fp, &current),
                ("POST", "/capabilities", &ask, peer_fp, &FencedDeployment { marker_digest: "stale", ..current }),
                ("POST", "/capabilities", &ask, peer_fp, &FencedDeployment { fingerprint: "stale", ..current }),
                ("POST", "/capabilities", &ask, peer_fp, &FencedDeployment { schema: "aip_wrong", ..current }),
                ("POST", "/capabilities", &ask, peer_fp, &FencedDeployment { wire: IdWire::SafeNumber, ..current }),
            ] {
                assert_eq!(a.select_discovery(method, path, body, client, cur), None, "{method} {path} {body}");
            }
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
}
