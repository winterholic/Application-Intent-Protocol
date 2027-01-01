//! Local-only compatibility candidate discovery. It reuses the exact
//! existing additive-pair eligibility gate and public declarations. Never
//! construct a manifest, select an allow-list, or make a deployment decision.
use super::{Wire, error, read_bounded};
use serde_json::{Value, json};
use spike_v1_fixture::{Form, digest, form_of, load_str};
use spike_v5_sdk::compatibility::{Ineligible, Scope, additive_operation_pair_scoped};
use spike_v5_sdk::public_catalog::public_declarations;
use std::{collections::BTreeSet, path::Path};

const VERSION: &str = "aip-compat-inspect/1";
const MAX_DEFINITION: usize = 2 * 1024 * 1024;

#[derive(Default)]
struct PublicNames {
    resource_reads: BTreeSet<String>,
    writes: BTreeSet<String>,
    write_extensions: BTreeSet<String>,
    reads: BTreeSet<String>,
    jobs: BTreeSet<String>,
}

// Compatibility's private shared-write candidates include all transitions and
// possible action names. Never print that broader internal set. Use the
// compiler's existing caller-visible declaration projection and retain only
// names which are public on both sides of the validated pair.
fn names(declarations: &Value) -> PublicNames {
    let mut result = PublicNames::default();
    for (resource, body) in declarations["resources"].as_object().into_iter().flatten() {
        if body["read"]["root"] == true {
            result.resource_reads.insert(resource.clone());
        }
        for (aggregate, _) in body["aggregates"].as_object().into_iter().flatten() {
            result.resource_reads.insert(format!("{resource}.{aggregate}"));
        }
        for (transition, _) in body["apply"].as_object().into_iter().flatten() {
            result.writes.insert(format!("{resource}.{transition}"));
        }
        for action in ["create", "compose", "upsert"] {
            if body[action].is_object() {
                result.writes.insert(format!("{resource}.${action}"));
            }
        }
        for (extension, _) in body["writeExtensions"].as_object().into_iter().flatten() {
            result.write_extensions.insert(format!("{resource}.{extension}"));
        }
    }
    for (name, operation) in declarations["operations"].as_object().into_iter().flatten() {
        if operation["lifetime"] == "sync" && operation["effect"] == "none" {
            result.reads.insert(name.clone());
        }
        if operation["lifetime"] == "durable" {
            result.jobs.insert(name.clone());
        }
    }
    result
}

fn selected<'a>(names: impl IntoIterator<Item = &'a String>, old: &BTreeSet<String>, new: &BTreeSet<String>) -> BTreeSet<String> {
    names.into_iter().filter(|name| old.contains(*name) && new.contains(*name)).cloned().collect()
}

fn added(names: &[String], public: &BTreeSet<String>) -> BTreeSet<String> {
    names.iter().filter(|name| public.contains(*name)).cloned().collect()
}

fn reason_code(reason: &Ineligible) -> &'static str {
    match reason {
        Ineligible::OldDefinitionInvalid => "old-definition-invalid",
        Ineligible::NewDefinitionInvalid => "new-definition-invalid",
        Ineligible::GlobalFactsChanged => "global-facts-changed",
        Ineligible::ExistingOperationChanged => "existing-operation-changed",
        Ineligible::ExistingOperationRemoved => "existing-operation-removed",
        Ineligible::NonReadOperationAdded => "non-read-operation-added",
        Ineligible::NoAddition => "no-addition",
        Ineligible::FingerprintUnchanged => "fingerprint-unchanged",
    }
}

fn empty_candidates() -> Value {
    json!({"sharedReads":[],"resourceReads":[],"writes":[],"writeExtensions":[],"jobs":[]})
}

fn read_definition(path: &Path) -> Result<(String, Form), Value> {
    let form = path.to_str().and_then(form_of).ok_or_else(|| error("UNSUPPORTED_FORM", "지원하는 작성 형식이 아님"))?;
    Ok((read_bounded(path, MAX_DEFINITION, "SOURCE_IO")?, form))
}

pub(super) fn run(old: &Path, new: &Path, wire: Wire, scope: &str) -> Result<Value, Value> {
    let scope = Scope::parse(scope).ok_or_else(|| error("COMPAT_PLAN", "scope는 apply, extensions, all-extensions 중 하나여야 함"))?;
    let ((old_text, old_form), (new_text, new_form)) = (read_definition(old)?, read_definition(new)?);
    let wire = wire.id_wire();
    let pair = additive_operation_pair_scoped((&old_text, old_form), (&new_text, new_form), wire, scope);
    let mut report = json!({
        "ok":true,"reportVersion":VERSION,"scope":"local-definition","contractScope":scope.label(),"idWire":wire.label(),
        "eligible":false,"reason":null,"old":null,"new":null,"candidates":empty_candidates(),
        "added":{"reads":[],"jobs":[]},
        "manifestCreated":false,"allowlistSelected":false,"approvalRequired":true,
        "executed":false,"authorizationChecked":false,"deploymentChecked":false,"adapterChecked":false
    });
    if let Err(reason) = &pair {
        report["reason"] = json!(reason_code(reason));
        if matches!(reason, Ineligible::OldDefinitionInvalid | Ineligible::NewDefinitionInvalid) {
            return Ok(report);
        }
    }
    // Parse the same frozen input bytes with the same semantic loader used by
    // the pair gate. Valid but ineligible definitions still get identity
    // metadata; no candidate names are proposed for an ineligible pair.
    let old_facts = load_str(&old_text, old_form).map_err(|_| error("COMPAT_PLAN", "정의 확인 결과가 일치하지 않음"))?.execution;
    let new_facts = load_str(&new_text, new_form).map_err(|_| error("COMPAT_PLAN", "정의 확인 결과가 일치하지 않음"))?.execution;
    report["old"] = json!({"executionDigest":digest(&old_facts),"contractFingerprint":scope.fingerprint(&old_facts,wire)});
    report["new"] = json!({"executionDigest":digest(&new_facts),"contractFingerprint":scope.fingerprint(&new_facts,wire)});
    let Ok(pair) = pair else { return Ok(report) };
    if report["old"]["executionDigest"] != pair.old_digest()
        || report["new"]["executionDigest"] != pair.new_digest()
        || report["old"]["contractFingerprint"] != pair.old_fingerprint()
        || report["new"]["contractFingerprint"] != pair.new_fingerprint()
    {
        return Err(error("COMPAT_PLAN", "정의 확인 결과가 일치하지 않음"));
    }
    let old = names(&public_declarations(&old_facts, wire));
    let new = names(&public_declarations(&new_facts, wire));
    let (reads, added_reads) = if scope != Scope::Apply {
        (selected(pair.shared_reads(), &old.reads, &new.reads), added(pair.added_reads(), &new.reads))
    } else {
        (BTreeSet::new(), BTreeSet::new())
    };
    let (jobs, added_jobs, write_extensions) = if scope == Scope::AllExtensions {
        (
            selected(pair.shared_jobs(), &old.jobs, &new.jobs),
            added(pair.added_jobs(), &new.jobs),
            selected(pair.shared_write_extensions(), &old.write_extensions, &new.write_extensions),
        )
    } else {
        (BTreeSet::new(), BTreeSet::new(), BTreeSet::new())
    };
    let resource_reads: BTreeSet<_> = old.resource_reads.intersection(&new.resource_reads).cloned().collect();
    report["eligible"] = json!(true);
    report["candidates"] = json!({
        "sharedReads":reads,"resourceReads":resource_reads,
        "writes":selected(pair.shared_writes(), &old.writes, &new.writes),
        "writeExtensions":write_extensions,"jobs":jobs
    });
    report["added"] = json!({"reads":added_reads,"jobs":added_jobs});
    Ok(report)
}
