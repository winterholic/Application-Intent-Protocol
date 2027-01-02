//! Operator-only, bounded and immutable contract-pair admission configuration.
//! This module grants no permission. A service (`aip service serve`, config `compatibility`, PostgreSQL and MySQL) builds it from the
//! real preflight receipt and consults it only for the routes the manifest names, after the existing deployment fence.
//!
//! Version 1 (`aip-operation-compatibility/1`) approves shared synchronous reads for `/operation` and the explicit `/capabilities`
//! catalog. Version 2 (`aip-operation-compatibility/2`) keeps that and adds per-pair allow lists for resource reads, writes (`/apply`
//! transitions, create, upsert, compose and bundles of them, public write extensions), and durable jobs. Every entry of every list must
//! be a declaration the old and the new definition share unchanged (`additive_operation_pair` proves it); anything unlisted is refused
//! with a typed code instead of the generic contract mismatch.
use crate::compatibility::{additive_operation_pair_scoped, AdditiveOperationPair, Ineligible, Scope};
use serde::Deserialize;
use serde_json::Value;
use spike_v1_fixture::contract_metadata::IdWire;
use spike_v1_fixture::{digest, Form};
use std::collections::{BTreeMap, BTreeSet};

pub const MANIFEST_VERSION: &str = "aip-operation-compatibility/1";
pub const MANIFEST_VERSION_2: &str = "aip-operation-compatibility/2";
const MAX_MANIFEST_BYTES: usize = 2 * 1024 * 1024;
const MAX_PAIRS: usize = 8;
const MAX_READS: usize = 128;
const MAX_BUNDLE_STEPS: usize = 256;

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
    /// A version 2 list names something the two versions do not share unchanged, repeats a name, or is not allowed in version 1.
    InvalidAllowList,
    InvalidForm,
    InvalidScope,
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
    #[serde(default)]
    allow_shared_reads: Vec<String>,
    // Version 2 only. Absent in version 1 manifests, which keep Code DSL definitions and the shared-read surface.
    #[serde(default)]
    old_form: Option<String>,
    #[serde(default)]
    new_form: Option<String>,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    allow_resource_reads: Option<Vec<String>>,
    #[serde(default)]
    allow_writes: Option<Vec<String>>,
    #[serde(default)]
    allow_write_extensions: Option<Vec<String>>,
    #[serde(default)]
    allow_jobs: Option<Vec<String>>,
}

/// The authoring-form names a manifest uses: the file suffix of each of the five forms.
pub fn form_label(form: Form) -> &'static str {
    match form {
        Form::A => "aip",
        Form::ETs => "e.ts",
        Form::EPy => "e.py",
        Form::HTs => "h.ts",
        Form::HPy => "h.py",
    }
}

pub fn parse_form(label: &str) -> Option<Form> {
    [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy].into_iter().find(|form| form_label(*form) == label)
}

#[derive(Default)]
struct Allowed {
    reads: BTreeSet<String>,
    resource_reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    jobs: BTreeSet<String>,
}

struct ApprovedPair {
    eligibility: AdditiveOperationPair,
    allowed: Allowed,
}

/// What the manifest says about one request from a peer-pinned client.
#[derive(Debug, PartialEq, Eq)]
pub enum Admission<'a> {
    /// The exact (peer, callable) pair is approved: serve it with this server's own definition, policy and validation.
    Allowed(&'a str),
    /// The caller is the approved peer of a version 2 manifest but the callable is not approved: refuse with the typed code.
    Unsupported,
    /// Not an approved peer, a legacy manifest, or the deployment does not match: the ordinary contract mismatch applies.
    NotPeer,
}

/// No public fields, serde constructor, alias insertion, or mutable access.
/// Keep it startup-scoped; replacing a manifest requires a fresh preflight.
pub struct CompatibilityAdmission {
    schema: String,
    deployed_digest: String,
    /// Digest of the definition the service loaded, which the manifest's pairs describe. It differs from the marker digest only when
    /// an external mapping adds storage facts to the deployed facts; the marker is still verified against the deployed facts.
    definition_digest: String,
    deployed_fingerprint: String,
    wire: IdWire,
    scope: Scope,
    version: &'static str,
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

fn list(entries: Option<Vec<String>>, known: impl Fn(&str) -> bool) -> Result<BTreeSet<String>, ManifestError> {
    let entries = entries.unwrap_or_default();
    if entries.len() > MAX_READS {
        return Err(ManifestError::InvalidAllowList);
    }
    let mut out = BTreeSet::new();
    for name in entries {
        if !known(&name) || !out.insert(name) {
            return Err(ManifestError::InvalidAllowList);
        }
    }
    Ok(out)
}

/// The names an `/apply` or `/status` request carries: one action, or one per bundle step.
fn write_actions(request: &Value) -> Option<Vec<String>> {
    fn action(op: &Value) -> Option<String> {
        let op = op.as_object()?;
        for (key, suffix) in [("apply", ""), ("extension", ""), ("create", ".$create"), ("compose", ".$compose"), ("upsert", ".$upsert")] {
            if let Some(name) = op.get(key).and_then(Value::as_str) {
                return Some(format!("{name}{suffix}"));
            }
        }
        None
    }
    match request.get("atomic") {
        Some(steps) => {
            let steps = steps.as_array().filter(|steps| !steps.is_empty() && steps.len() <= MAX_BUNDLE_STEPS)?;
            steps.iter().map(action).collect()
        }
        None => action(request).map(|name| vec![name]),
    }
}

// Pure declared-pair validation, shared by offline client selection and
// startup. It cannot construct admission or assert a live database marker.
struct DeclaredPairs {
    version: &'static str,
    deployed_fingerprint: String,
    peers: BTreeMap<String, ApprovedPair>,
}

fn manifest_bounds(operator_json: &str, wire: IdWire) -> Result<(), ManifestError> {
    if operator_json.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge);
    }
    if !matches!(wire, IdWire::SafeNumber | IdWire::DecimalString) {
        return Err(ManifestError::InvalidWire);
    }
    Ok(())
}
fn declared_pairs(
    operator_json: &str,
    definition_facts: &Value,
    definition_digest: &str,
    wire: IdWire,
    serving: Scope,
) -> Result<DeclaredPairs, ManifestError> {
    let manifest: OperatorManifest = serde_json::from_str(operator_json).map_err(|_| ManifestError::InvalidJson)?;
    let (version, v2) = match manifest.manifest_version.as_str() {
        MANIFEST_VERSION => (MANIFEST_VERSION, false),
        MANIFEST_VERSION_2 => (MANIFEST_VERSION_2, true),
        _ => return Err(ManifestError::InvalidVersion),
    };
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
        let v2_fields = entry.old_form.is_some()
            || entry.new_form.is_some()
            || entry.scope.is_some()
            || entry.allow_resource_reads.is_some()
            || entry.allow_writes.is_some()
            || entry.allow_write_extensions.is_some()
            || entry.allow_jobs.is_some();
        if v2_fields && !v2 {
            return Err(ManifestError::InvalidAllowList);
        }
        let form = |label: &Option<String>| match label {
            None => Ok(Form::A),
            Some(label) => parse_form(label).ok_or(ManifestError::InvalidForm),
        };
        let (old_form, new_form) = (form(&entry.old_form)?, form(&entry.new_form)?);
        let scope = match &entry.scope {
            None => Scope::AllExtensions,
            Some(label) => Scope::parse(label).ok_or(ManifestError::InvalidScope)?,
        };
        if scope != serving {
            return Err(ManifestError::InvalidScope);
        }
        let pair = additive_operation_pair_scoped((&entry.old_definition, old_form), (&entry.new_definition, new_form), wire, scope)
            .map_err(ManifestError::PairIneligible)?;
        if entry.old_facts_digest != pair.old_digest()
            || entry.new_facts_digest != pair.new_digest()
            || entry.old_fingerprint != pair.old_fingerprint()
            || entry.new_fingerprint != pair.new_fingerprint()
        {
            return Err(ManifestError::PinMismatch);
        }
        let (served, peer) = if definition_digest == pair.old_digest() {
            (pair.old_fingerprint().to_owned(), pair.new_fingerprint().to_owned())
        } else if definition_digest == pair.new_digest() {
            (pair.new_fingerprint().to_owned(), pair.old_fingerprint().to_owned())
        } else {
            return Err(ManifestError::PairNotDeployed);
        };
        if deployed_fingerprint.as_deref().is_some_and(|fp| fp != served) {
            return Err(ManifestError::PinMismatch);
        }
        deployed_fingerprint = Some(served);
        if entry.allow_shared_reads.len() > MAX_READS || (!v2 && entry.allow_shared_reads.is_empty()) {
            return Err(ManifestError::InvalidReadList);
        }
        let mut reads = BTreeSet::new();
        for operation in entry.allow_shared_reads {
            if !pair.shared_reads().contains(&operation) || !reads.insert(operation) {
                return Err(ManifestError::InvalidReadList);
            }
        }
        let facts_of_both_versions = definition_facts;
        let resource_reads = list(entry.allow_resource_reads, |name| {
            let resource = name.split_once('.').map_or(name, |(resource, _)| resource);
            let facts = facts_of_both_versions;
            match name.split_once('.') {
                None => facts["resources"][resource].is_object(),
                Some((_, aggregate)) => facts["resources"][resource]["aggregates"][aggregate].is_object(),
            }
        })?;
        let mut writes = list(entry.allow_writes, |name| pair.shared_writes().contains(name))?;
        let extensions = list(entry.allow_write_extensions, |name| pair.shared_write_extensions().contains(name))?;
        if !writes.is_disjoint(&extensions) {
            return Err(ManifestError::InvalidAllowList);
        }
        writes.extend(extensions);
        let jobs = list(entry.allow_jobs, |name| pair.shared_jobs().contains(&name.to_owned()))?;
        if reads.is_empty() && resource_reads.is_empty() && writes.is_empty() && jobs.is_empty() {
            return Err(ManifestError::InvalidReadList);
        }
        // Both exact duplicates and conflicting peer fingerprints are
        // ambiguous. Never union operation sets or silently prefer one.
        let approved = ApprovedPair { eligibility: pair, allowed: Allowed { reads, resource_reads, writes, jobs } };
        if peers.insert(peer, approved).is_some() {
            return Err(ManifestError::DuplicatePeer);
        }
    }
    let deployed_fingerprint = deployed_fingerprint.ok_or(ManifestError::InvalidPairCount)?;
    Ok(DeclaredPairs { version, deployed_fingerprint, peers })
}

/// Existing client selection projection from an explicitly supplied operator
/// manifest, two local definitions, and an explicitly supplied marker digest.
/// No preflight is simulated or constructed, and no admission is returned.
pub fn client_selection(
    operator_json: &str,
    local_facts: &Value,
    server_facts: &Value,
    wire: IdWire,
    scope: Scope,
    server_fingerprint: &str,
    server_marker_digest: &str,
) -> Result<Value, ManifestError> {
    let pin = |value: &str| value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !pin(server_fingerprint) || !pin(server_marker_digest) {
        return Err(ManifestError::PinMismatch);
    }
    manifest_bounds(operator_json, wire)?;
    let server_definition_digest = digest(server_facts);
    let local_definition_digest = digest(local_facts);
    let local_fingerprint = scope.fingerprint(local_facts, wire);
    let DeclaredPairs { version, deployed_fingerprint, peers } = declared_pairs(operator_json, server_facts, &server_definition_digest, wire, scope)?;
    if deployed_fingerprint != server_fingerprint || local_fingerprint == server_fingerprint {
        return Err(ManifestError::PinMismatch);
    }
    let peer = peers.get(&local_fingerprint).ok_or(ManifestError::PinMismatch)?;
    let expected_local_digest =
        if peer.eligibility.old_fingerprint() == local_fingerprint { peer.eligibility.old_digest() } else { peer.eligibility.new_digest() };
    if expected_local_digest != local_definition_digest
        || !peer.eligibility.is_peer_pair(&local_fingerprint, server_fingerprint, &server_definition_digest, wire)
    {
        return Err(ManifestError::PinMismatch);
    }
    let allowed = &peer.allowed;
    // The existing TS/Python clients cap each *combined* list and each name
    // (TS counts UTF-16 units). A valid server manifest can have two separate
    // write lists whose union is too large for a client; refuse projection
    // rather than truncate or change server admission.
    if [&allowed.reads, &allowed.resource_reads, &allowed.writes, &allowed.jobs]
        .into_iter()
        .any(|names| names.len() > MAX_READS || names.iter().any(|name| name.is_empty() || name.encode_utf16().count() > 128))
    {
        return Err(ManifestError::InvalidAllowList);
    }
    // SDK v2 combines write and public write-extension names in the same
    // exact set; startup already rejects overlapping lists.
    let (connector, ts, python) = if version == MANIFEST_VERSION {
        (
            "connectCompatibilityReads",
            serde_json::json!({
                "serverFingerprint":server_fingerprint,"serverFactsDigest":server_marker_digest,
                "allowedOperations":allowed.reads
            }),
            serde_json::json!({
                "server_fingerprint":server_fingerprint,"server_facts_digest":server_marker_digest,
                "allowed_operations":allowed.reads
            }),
        )
    } else {
        (
            "connectCompatibility",
            serde_json::json!({
                "serverFingerprint":server_fingerprint,"serverFactsDigest":server_marker_digest,
                "operations":allowed.reads,"resourceReads":allowed.resource_reads,"writes":allowed.writes,"jobs":allowed.jobs
            }),
            serde_json::json!({
                "server_fingerprint":server_fingerprint,"server_facts_digest":server_marker_digest,
                "operations":allowed.reads,"resource_reads":allowed.resource_reads,"writes":allowed.writes,"jobs":allowed.jobs
            }),
        )
    };
    Ok(serde_json::json!({
        "ok":true,"reportVersion":"aip-compat-client-selection/1","scope":"local-definition","manifestVersion":version,
        "contractScope":scope.label(),"idWire":wire.label(),"connector":connector,
        "localFingerprint":local_fingerprint,"localFactsDigest":local_definition_digest,
        "serverFingerprint":server_fingerprint,"declaredServerFactsDigest":server_definition_digest,
        "serverFactsDigest":server_marker_digest,"serverFactsDigestSource":"operator-supplied-unverified",
        "manifestCreated":false,"allowlistSelected":false,"authorizationChecked":false,"deploymentChecked":false,
        "adapterChecked":false,"executed":false,"operatorApprovalChecked":false,
        "typescript":ts,"python":python
    }))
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
        Self::from_operator_json_scoped(operator_json, schema, deployed_facts, preflight, wire, Scope::AllExtensions)
    }

    /// `serving` is the contract surface this deployment serves; a pair's own `scope` must agree with it, so the fingerprints the
    /// manifest pins are the ones the clients of this deployment actually send.
    pub fn from_operator_json_scoped(
        operator_json: &str,
        schema: &str,
        deployed_facts: &Value,
        preflight: &Value,
        wire: IdWire,
        serving: Scope,
    ) -> Result<Self, ManifestError> {
        Self::from_operator_json_for_deployment(operator_json, schema, deployed_facts, deployed_facts, preflight, wire, serving, None)
    }

    /// The service entry point. `definition_facts` are the facts of the definition file the service loaded (what the manifest's pairs
    /// describe), `deployed_facts` the facts the database marker was verified against (they add the external mapping), and
    /// `served_fingerprint`, when given, the contract fingerprint this process serves: a manifest whose pair does not produce it would
    /// never match a client, so it is refused at startup instead of silently approving nothing.
    #[allow(clippy::too_many_arguments)]
    pub fn from_operator_json_for_deployment(
        operator_json: &str,
        schema: &str,
        definition_facts: &Value,
        deployed_facts: &Value,
        preflight: &Value,
        wire: IdWire,
        serving: Scope,
        served_fingerprint: Option<&str>,
    ) -> Result<Self, ManifestError> {
        manifest_bounds(operator_json, wire)?;
        let deployed_digest = digest(deployed_facts);
        let definition_digest = digest(definition_facts);
        if preflight["ok"] != true
            || preflight["schema"].as_str() != Some(schema)
            || preflight["factsDigest"].as_str() != Some(deployed_digest.as_str())
        {
            return Err(ManifestError::InvalidPreflight);
        }
        let DeclaredPairs { version, deployed_fingerprint, peers } =
            declared_pairs(operator_json, definition_facts, &definition_digest, wire, serving)?;
        if served_fingerprint.is_some_and(|served| served != deployed_fingerprint) {
            return Err(ManifestError::PinMismatch);
        }
        Ok(Self { schema: schema.to_owned(), deployed_digest, definition_digest, deployed_fingerprint, wire, scope: serving, version, peers })
    }

    /// The contract surface this deployment serves, which the manifest's fingerprints were computed for.
    pub fn scope(&self) -> Scope {
        self.scope
    }

    /// The deployment schema the startup receipt was taken for.
    pub fn schema(&self) -> &str {
        &self.schema
    }

    /// The fingerprint and facts digest this deployment serves, as the manifest pins them.
    pub fn served(&self) -> (&str, &str) {
        (&self.deployed_fingerprint, &self.deployed_digest)
    }

    /// Whether a refused callable of an approved peer is answered with the typed `WIRE.COMPAT_UNSUPPORTED` (version 2) or with the
    /// generic contract mismatch (version 1, unchanged behavior).
    pub fn typed_refusal(&self) -> bool {
        self.version == MANIFEST_VERSION_2
    }

    /// The manifest version this deployment was configured with, echoed in the identity of every compatibility reply.
    pub fn version(&self) -> &'static str {
        self.version
    }

    fn current_ok(&self, current: &FencedDeployment<'_>) -> bool {
        current.schema == self.schema
            && current.marker_digest == self.deployed_digest
            && current.fingerprint == self.deployed_fingerprint
            && current.wire == self.wire
    }

    /// Candidate discovery for the explicit compatibility catalog: the shared reads the manifest approves for exactly this peer.
    /// Same gating as `select_operation` (current marker, fingerprint, wire) and the same caveat: not an authorization decision.
    /// The body must be exactly `{"compatibility": "<manifest version>"}`.
    pub fn select_discovery(
        &self,
        method: &str,
        path: &str,
        body: &Value,
        client_fingerprint: &str,
        current: &FencedDeployment<'_>,
    ) -> Option<Vec<String>> {
        if method != "POST" || path != "/capabilities" || !self.current_ok(current) {
            return None;
        }
        let request = body.as_object().filter(|body| body.len() == 1)?;
        if request.get("compatibility")?.as_str()? != self.version {
            return None;
        }
        let pair = self.peers.get(client_fingerprint)?;
        let names: Vec<String> = pair
            .allowed
            .reads
            .iter()
            .filter(|name| {
                pair.eligibility.shared_read_candidate(client_fingerprint, current.fingerprint, &self.definition_digest, current.wire, name)
            })
            .cloned()
            .collect();
        (!names.is_empty() || self.typed_refusal()).then_some(names)
    }

    /// The write, resource-read and job names approved for this peer, for the version 2 catalog.
    pub fn approved_surface(&self, client_fingerprint: &str) -> Option<ApprovedSurface> {
        let pair = self.peers.get(client_fingerprint)?;
        Some(ApprovedSurface {
            resource_reads: pair.allowed.resource_reads.iter().cloned().collect(),
            writes: pair.allowed.writes.iter().cloned().collect(),
            jobs: pair.allowed.jobs.iter().cloned().collect(),
        })
    }

    /// A candidate response fingerprint for a cross-version operation, NOT an
    /// authorization decision. Call only with the actual current marker digest
    /// from the same DB transaction holding the ordinary deployment fence.
    /// Current principal, policy, operation validation, execution and response
    /// must still follow their normal checks.
    pub fn select_operation<'a>(
        &self,
        method: &str,
        path: &str,
        body: &Value,
        client_fingerprint: &'a str,
        current: &FencedDeployment<'_>,
    ) -> Option<&'a str> {
        match self.admit(method, path, body, client_fingerprint, current) {
            Admission::Allowed(client) if path == "/operation" => Some(client),
            _ => None,
        }
    }

    /// The decision for any data route. `Allowed` is a candidate only (see `select_operation`); the request still runs through
    /// authentication, this server's own policy, validation and the deployment fence.
    pub fn admit<'a>(&self, method: &str, path: &str, body: &Value, client_fingerprint: &'a str, current: &FencedDeployment<'_>) -> Admission<'a> {
        let Some(pair) = self.peers.get(client_fingerprint) else { return Admission::NotPeer };
        if method != "POST" || !self.current_ok(current) {
            return Admission::NotPeer;
        }
        let refused = if self.typed_refusal() { Admission::Unsupported } else { Admission::NotPeer };
        if !pair.eligibility.is_peer_pair(client_fingerprint, current.fingerprint, &self.definition_digest, current.wire) {
            return Admission::NotPeer;
        }
        let allowed = &pair.allowed;
        let approved = match path {
            "/operation" => {
                let exact = body.as_object().is_some_and(|body| body.len() == 2 && body.get("input").is_some_and(Value::is_object));
                exact
                    && body["operation"].as_str().is_some_and(|operation| {
                        allowed.reads.contains(operation)
                            && pair.eligibility.shared_read_candidate(
                                client_fingerprint,
                                current.fingerprint,
                                &self.definition_digest,
                                current.wire,
                                operation,
                            )
                    })
            }
            _ if !self.typed_refusal() => false,
            "/read" => {
                let query = &body["query"];
                query["aggregate"].as_str().or_else(|| query["read"].as_str()).is_some_and(|name| allowed.resource_reads.contains(name))
            }
            "/apply" | "/status" => write_actions(&body["request"]).is_some_and(|names| names.iter().all(|name| allowed.writes.contains(name))),
            "/jobs/enqueue" => body["operation"].as_str().is_some_and(|name| allowed.jobs.contains(name)),
            "/jobs/status" | "/jobs/result" | "/jobs/cancel" | "/jobs/signal" => !allowed.jobs.is_empty(),
            _ => false,
        };
        if approved {
            Admission::Allowed(client_fingerprint)
        } else {
            refused
        }
    }
}

/// What a version 2 catalog reports beyond the shared reads.
pub struct ApprovedSurface {
    pub resource_reads: Vec<String>,
    pub writes: Vec<String>,
    pub jobs: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compatibility::additive_operation_pair;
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

    mod v2 {
        use super::*;
        const OLD2: &str = r#"
actor Member
resource Member { fields { id: Id } rows read when id = actor }
resource Item { fields { id: Id; owner: Member; n: Int(0..1000000) } rows read when owner = actor
  expose read { select id, n; filter id.eq; sort id; budget { rows 20; depth 1; deadline 1s; cost 100 } }
  transition bump { allow owner = actor; from true; patch n }
  expose apply bump { target id; bulk maxRows 1 } }
operation read existing { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "r.existing" }
operation job slow { input {} output { length: Int } allow actor != null effect none deadline 60s implementation "p.slow" }
"#;
        const ADD2: &str = r#"operation job later { input {} output { length: Int } allow actor != null effect none deadline 5s implementation "p.slow" }
operation read added { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation "r.existing" }"#;

        fn pair_json(old: &str, new: &str, extra: Value) -> Value {
            let p = additive_operation_pair_scoped((old, Form::A), (new, Form::A), WIRE, Scope::AllExtensions).expect("eligible fixture");
            let mut entry = json!({"oldDefinition":old,"newDefinition":new,"oldFactsDigest":p.old_digest(),"newFactsDigest":p.new_digest(),
                "oldFingerprint":p.old_fingerprint(),"newFingerprint":p.new_fingerprint(),"idWire":WIRE.label(),"allowSharedReads":["existing"],
                "allowResourceReads":["Item"],"allowWrites":["Item.bump","Item.$create"],"allowJobs":["slow"]});
            for (key, value) in extra.as_object().into_iter().flatten() {
                entry[key] = value.clone();
            }
            entry
        }
        fn manifest2(entries: Vec<Value>) -> Value {
            json!({"manifestVersion":MANIFEST_VERSION_2,"pairs":entries})
        }
        fn new_def() -> String {
            format!("{OLD2}\n{ADD2}")
        }

        #[test]
        fn version_2_admits_exactly_the_listed_callables_and_refuses_the_rest_typed() {
            let new = new_def();
            let e = pair_json(OLD2, &new, json!({}));
            let m = manifest2(vec![e.clone()]);
            for (deployed, server, peer) in [(facts(OLD2), "oldFingerprint", "newFingerprint"), (facts(&new), "newFingerprint", "oldFingerprint")] {
                let a = admission(&m, &deployed).expect("valid v2 manifest");
                assert!(a.typed_refusal());
                let (server_fp, peer_fp, marker) = (e[server].as_str().unwrap(), e[peer].as_str().unwrap(), digest(&deployed));
                let current = FencedDeployment { schema: SCHEMA, marker_digest: &marker, fingerprint: server_fp, wire: WIRE };
                let admit = |path: &str, body: Value| a.admit("POST", path, &body, peer_fp, &current);
                let allowed = Admission::Allowed(peer_fp);
                assert_eq!(admit("/operation", body("existing")), allowed);
                assert_eq!(admit("/read", json!({"query":{"read":"Item","select":["id"]}})), allowed);
                assert_eq!(admit("/apply", json!({"key":"k1","request":{"apply":"Item.bump","target":{"ids":["1"]},"values":{"n":1}}})), allowed);
                assert_eq!(admit("/status", json!({"key":"k1","request":{"apply":"Item.bump","target":{"ids":["1"]},"values":{"n":1}}})), allowed);
                assert_eq!(admit("/apply", json!({"key":"k","request":{"create":"Item","values":{}}})), allowed);
                assert_eq!(
                    admit(
                        "/apply",
                        json!({"key":"k","request":{"atomic":[{"apply":"Item.bump","target":{"ids":["1"]}},{"create":"Item","values":{}}]}})
                    ),
                    allowed
                );
                assert_eq!(admit("/jobs/enqueue", json!({"operation":"slow","input":{},"key":"k","delayMs":0})), allowed);
                for path in ["/jobs/status", "/jobs/result", "/jobs/cancel", "/jobs/signal"] {
                    assert_eq!(admit(path, json!({"id":"1"})), allowed, "{path}");
                }
                // One unlisted step refuses the whole bundle.
                for (path, refused) in [
                    ("/operation", body("added")),
                    ("/operation", body("nope")),
                    ("/read", json!({"query":{"read":"Member"}})),
                    ("/read", json!({"query":{"aggregate":"Item.total"}})),
                    ("/apply", json!({"key":"k","request":{"upsert":"Item","values":{}}})),
                    ("/apply", json!({"key":"k","request":{"compose":"Item","values":{}}})),
                    ("/apply", json!({"key":"k","request":{"atomic":[{"apply":"Item.bump","target":{"ids":["1"]}},{"upsert":"Item","values":{}}]}})),
                    ("/apply", json!({"key":"k","request":{"atomic":[]}})),
                    ("/apply", json!({"key":"k","request":{"extension":"Item.run","input":{}}})),
                    ("/apply", json!({"key":"k","request":{}})),
                    ("/jobs/enqueue", json!({"operation":"later","input":{},"key":"k"})),
                    ("/jobs/enqueue", json!({"operation":"existing","input":{},"key":"k"})),
                    ("/extension", json!({"extension":"Item.x","input":{}})),
                    ("/operation/stream", body("existing")),
                    ("/events/read", json!({})),
                    ("/files/sign", json!({})),
                ] {
                    assert_eq!(admit(path, refused.clone()), Admission::Unsupported, "{path} {refused}");
                }
                // The gates are the same as for version 1: wrong method, forged, stale, own fingerprint.
                assert_eq!(a.admit("GET", "/operation", &body("existing"), peer_fp, &current), Admission::NotPeer);
                assert_eq!(a.admit("POST", "/operation", &body("existing"), "forged", &current), Admission::NotPeer);
                assert_eq!(a.admit("POST", "/operation", &body("existing"), server_fp, &current), Admission::NotPeer);
                assert_eq!(
                    a.admit(
                        "POST",
                        "/apply",
                        &json!({"key":"k","request":{"apply":"Item.bump"}}),
                        peer_fp,
                        &FencedDeployment { marker_digest: "stale", ..current }
                    ),
                    Admission::NotPeer
                );
            }
        }

        #[test]
        fn version_1_keeps_its_exact_surface_and_legacy_refusal() {
            let new = format!("{OLD}\n{ADD}");
            let e = entry(OLD, &new);
            let a = admission(&manifest(vec![e.clone()]), &facts(OLD)).expect("v1");
            assert!(!a.typed_refusal());
            let (server_fp, peer_fp, marker) = (e["oldFingerprint"].as_str().unwrap(), e["newFingerprint"].as_str().unwrap(), digest(&facts(OLD)));
            let current = FencedDeployment { schema: SCHEMA, marker_digest: &marker, fingerprint: server_fp, wire: WIRE };
            for path in ["/read", "/apply", "/status", "/jobs/enqueue", "/jobs/status"] {
                assert_eq!(
                    a.admit(
                        "POST",
                        path,
                        &json!({"query":{"read":"Member"},"key":"k","request":{"apply":"Member.x"},"operation":"existing"}),
                        peer_fp,
                        &current
                    ),
                    Admission::NotPeer
                );
            }
        }

        #[test]
        fn version_2_lists_must_name_shared_declarations_and_are_strict() {
            let new = new_def();
            let old = facts(OLD2);
            for (what, extra) in [
                ("an added job", json!({"allowJobs":["later"]})),
                ("an unknown job", json!({"allowJobs":["nope"]})),
                ("a read operation as a job", json!({"allowJobs":["existing"]})),
                ("an unknown transition", json!({"allowWrites":["Item.nope"]})),
                ("an unknown resource", json!({"allowResourceReads":["Nope"]})),
                ("an unknown aggregate", json!({"allowResourceReads":["Item.total"]})),
                ("a repeated write", json!({"allowWrites":["Item.bump","Item.bump"]})),
                ("a repeated job", json!({"allowJobs":["slow","slow"]})),
                ("an unknown extension", json!({"allowWriteExtensions":["Item.run"]})),
                ("a bad form", json!({"oldForm":"rb"})),
            ] {
                let result = admission(&manifest2(vec![pair_json(OLD2, &new, extra)]), &old);
                assert!(result.is_err(), "{what}");
            }
            assert_error(admission(&manifest2(vec![pair_json(OLD2, &new, json!({"scope":"apply"}))]), &old), ManifestError::InvalidScope);
            assert_error(admission(&manifest2(vec![pair_json(OLD2, &new, json!({"oldForm":"x"}))]), &old), ManifestError::InvalidForm);
            // Nothing approved at all is not a manifest.
            let empty = json!({"allowSharedReads":[],"allowResourceReads":[],"allowWrites":[],"allowJobs":[]});
            assert_error(admission(&manifest2(vec![pair_json(OLD2, &new, empty)]), &old), ManifestError::InvalidReadList);
            // Version 1 refuses every version 2 field.
            let mut v1 = manifest2(vec![pair_json(OLD2, &new, json!({}))]);
            v1["manifestVersion"] = json!(MANIFEST_VERSION);
            assert_error(admission(&v1, &old), ManifestError::InvalidAllowList);
            // An added job alone is a valid pair; the added read and job are not callable until listed (they are not shared).
            let only_jobs = json!({"allowSharedReads":[],"allowResourceReads":[],"allowWrites":[],"allowJobs":["slow"]});
            assert!(admission(&manifest2(vec![pair_json(OLD2, &new, only_jobs)]), &old).is_ok());
        }

        #[test]
        fn a_pair_changing_any_shared_declaration_is_never_eligible_for_writes() {
            for (before, after) in [("from true", "from false"), ("allow owner = actor; from", "allow false; from"), ("patch n", "patch n, owner")] {
                let changed_old = OLD2.replace(before, after);
                let new = format!("{OLD2}\n{ADD2}");
                let p = additive_operation_pair_scoped((&changed_old, Form::A), (&new, Form::A), WIRE, Scope::AllExtensions);
                assert_eq!(p.err(), Some(Ineligible::GlobalFactsChanged), "{before}");
            }
        }
    }
}
