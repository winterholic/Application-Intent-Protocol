//! Common composite-write admission and receipt projection.
//! Adapters retain their own transaction, locking, capability and policy execution.
use crate::{BUNDLE_MAX_OPS, BUNDLE_MAX_ROWS, BundleResult, ComposePlan, bad, internal, rej};
use serde_json::{Value, json};
use spike_v2_read::id_wire::{IdWire, emit_entity_id};
use spike_v2_read::plan::Reject;

pub(super) fn validate_operation_count(count: usize) -> Result<(), Reject> {
    if count == 0 {
        return Err(bad("atomic에 연산이 하나는 있어야 함"));
    }
    if count > BUNDLE_MAX_OPS {
        return rej("WIRE.BULK_LIMIT", format!("묶음의 연산 {count}개 > 상한 {BUNDLE_MAX_OPS}"));
    }
    Ok(())
}

fn checked_rows(rows: Option<usize>) -> Result<usize, Reject> {
    match rows {
        Some(n) if n <= BUNDLE_MAX_ROWS => Ok(n),
        _ => rej("WIRE.BULK_LIMIT", format!("묶음·조합의 대상 행 상한 {BUNDLE_MAX_ROWS} 초과")),
    }
}

pub(super) fn compose_row_bound(targets: usize, steps: usize) -> Result<usize, Reject> {
    checked_rows(targets.checked_mul(steps))
}

/// Retain the historical cost convention: each explicit id or prior create
/// counts once, a where target counts by its declared maximum, and a compose
/// counts targets times steps. Count repeated work, not unique identities.
/// Adapter-specific compose validation remains an explicit callback.
pub fn plan_admission<'a>(
    facts: &'a Value,
    ops: &'a [Value],
    wire: IdWire,
    plan_compose: impl Fn(&'a Value, &'a Value, IdWire) -> Result<ComposePlan<'a>, Reject>,
) -> Result<(Vec<Option<ComposePlan<'a>>>, usize), Reject> {
    plan_admission_with_context(facts, ops, wire, |facts, _, _, op, wire| plan_compose(facts, op, wire))
}

/// PostgreSQL nested composition needs prior operation context to resolve a
/// typed created target before execution. The public adapter callback above
/// retains the existing standalone compose form and admission contract.
pub(super) fn plan_admission_with_context<'a>(
    facts: &'a Value,
    ops: &'a [Value],
    wire: IdWire,
    plan_compose: impl Fn(&'a Value, &'a [Value], usize, &'a Value, IdWire) -> Result<ComposePlan<'a>, Reject>,
) -> Result<(Vec<Option<ComposePlan<'a>>>, usize), Reject> {
    validate_operation_count(ops.len())?;
    let mut total = 0usize;
    let mut composes = Vec::with_capacity(ops.len());
    for (at, op) in ops.iter().enumerate() {
        let object = op.as_object().ok_or_else(|| bad("연산은 객체"))?;
        let mut compose = None;
        let bound = if object.contains_key("apply") {
            let name = object.get("apply").and_then(Value::as_str).unwrap_or("");
            let (res, tr) = name.split_once('.').unwrap_or(("", ""));
            match object.get("target").and_then(|t| t.get("ids")).and_then(Value::as_array) {
                Some(ids) => ids.len(),
                None if object.get("target").is_some_and(|t| t.get("created").is_some()) => 1,
                None => {
                    let exposure = &facts["resources"][res]["exposeApply"][tr];
                    match exposure.get("bulkMaxRows") {
                        None => 1,
                        Some(raw) => {
                            let n = raw.as_u64().filter(|n| *n > 0).ok_or_else(|| internal("invalid declared bulk row limit"))?;
                            usize::try_from(n).map_err(|_| internal("declared bulk row limit exceeds platform range"))?
                        }
                    }
                }
            }
        } else if object.contains_key("compose") {
            let planned = plan_compose(facts, ops, at, op, wire)?;
            let count = compose_row_bound(planned.target_count(), planned.steps.len())?;
            compose = Some(planned);
            count
        } else {
            1
        };
        total = checked_rows(total.checked_add(bound))?;
        composes.push(compose);
    }
    Ok((composes, total))
}

pub(super) fn validate_transition_step(facts: &Value, res: &str, transition: &str) -> Result<(), Reject> {
    if ["patch", "expect", "input"].iter().any(|key| facts["resources"][res]["transitions"][transition].get(*key).is_some()) {
        return rej("WIRE.BAD_VALUE", "patch/expect/input 전이는 values/expect/input을 제공하는 bundle.apply로 호출해야 함");
    }
    Ok(())
}

/// A newly declared patch step must remain a normal public id-target apply.
pub(super) fn validate_patch_step<'a>(facts: &'a Value, res: &str, transition: &str) -> Result<&'a Value, Reject> {
    let rf = &facts["resources"][res];
    let t = &rf["transitions"][transition];
    let ex = &rf["exposeApply"][transition];
    let declared = &rf["exposeCompose"]["patchTransitions"][transition];
    let fields = declared.as_array().ok_or_else(|| bad("compose patch declaration missing"))?;
    if declared != &t["patch"]
        || fields.is_empty()
        || t.get("expect").is_some()
        || t.get("input").is_some()
        || t["delete"] == true
        || !t["effects"].as_array().is_some_and(Vec::is_empty)
        || !t["to"].as_object().is_some_and(serde_json::Map::is_empty)
        || ex["internal"] != false
        || !ex["target"].as_array().is_some_and(|targets| targets.iter().any(|target| target == "id"))
        || !ex["targetAccess"].is_null()
        || !fields.iter().all(|name| {
            let Some(name) = name.as_str() else { return false };
            let field = &rf["fields"][name];
            name != "id"
                && field["encrypted"].is_null()
                && rf["fieldRead"][name].is_null()
                && field["ty"].as_str().is_some_and(spike_v1_fixture::contract_metadata::compose_patch_scalar)
        })
    {
        return rej("WIRE.BAD_VALUE", "compose patch requires declared ordinary scalar public apply");
    }
    Ok(ex)
}

/// Invoke only after the step policies have been evaluated. Do not expose
/// the scope comparison ahead of transactional authorization.
pub fn validate_scope(contract: &Value, scopes: &[Option<String>]) -> Result<(), Reject> {
    if contract["sameScope"].is_null() {
        return Ok(());
    }
    let Some(Some(first)) = scopes.first() else {
        return rej("WIRE.NOT_SAME_SCOPE", "대상들이 같은 범위가 아님");
    };
    if scopes.iter().any(|scope| scope.as_ref() != Some(first)) {
        return rej("WIRE.NOT_SAME_SCOPE", "대상들이 같은 범위가 아님");
    }
    Ok(())
}

/// Validate the internal receipt before any journal entry or commit.
/// A span is a half-open interval in the two flattened result arrays.
fn validate_result(out: &BundleResult, request: &Value) -> Result<(), Reject> {
    if out.created != out.created_rows.len() {
        return Err(internal("composite result created count mismatch"));
    }
    let Some(ops) = request["atomic"].as_array() else {
        if !out.ops.is_empty() {
            return Err(internal("standalone compose result contains bundle spans"));
        }
        return Ok(());
    };
    if ops.len() != out.ops.len() {
        return Err(internal("bundle result operation count mismatch"));
    }
    let (mut applied, mut created) = (0usize, 0usize);
    for (at, (op, span)) in ops.iter().zip(&out.ops).enumerate() {
        let kind = if op.get("apply").is_some() {
            "apply"
        } else if op.get("compose").is_some() {
            "compose"
        } else {
            "create"
        };
        if span.kind != kind
            || span.applied.start != applied
            || span.created.start != created
            || span.applied.end < applied
            || span.created.end < created
            || span.applied.end > out.applied.len()
            || span.created.end > out.created_rows.len()
        {
            return Err(internal("invalid bundle result span"));
        }
        let expected = match kind {
            "apply" => (1, 0),
            "create" => (0, 1),
            _ => {
                let steps = op["steps"].as_array().ok_or_else(|| internal("missing composed steps"))?;
                let targets = op["targets"].as_object().ok_or_else(|| internal("missing composed targets"))?;
                let count = if let Some(reference) = targets.get("created") {
                    let index = reference
                        .as_u64()
                        .and_then(|index| usize::try_from(index).ok())
                        .filter(|index| *index < at)
                        .ok_or_else(|| internal("invalid composed created reference"))?;
                    let resource = op["compose"].as_str().ok_or_else(|| internal("missing compose resource"))?;
                    let prior = &out.ops[index];
                    // Earlier spans have already been validated in this same
                    // loop. The exact direct create must have returned a real
                    // id of the same resource, never an inferred result slot.
                    if targets.len() != 1
                        || ops[index]["create"].as_str() != Some(resource)
                        || prior.kind != "create"
                        || prior.created.end - prior.created.start != 1
                        || !out.created_rows.get(prior.created.start).is_some_and(|(name, id)| name == resource && id.is_some())
                    {
                        return Err(internal("invalid composed created target receipt"));
                    }
                    let id =
                        out.created_rows.get(prior.created.start).and_then(|(_, id)| *id).ok_or_else(|| internal("missing composed created id"))?;
                    let mut offset = 0usize;
                    for step in steps {
                        if step.get("transition").is_none() {
                            continue;
                        }
                        let result = out.applied.get(applied + offset).ok_or_else(|| internal("missing composed transition receipt"))?;
                        let mut affected = result.changed.iter().chain(&result.unchanged);
                        let affected_id = affected.next().copied().ok_or_else(|| internal("empty composed created transition receipt"))?;
                        // The existing selfRow step can refer to a different
                        // row, but it still settles exactly one row. A targets
                        // step must settle precisely the earlier created id.
                        if affected.next().is_some() || (step["on"] != "self" && affected_id != id) {
                            return Err(internal("invalid composed created transition receipt"));
                        }
                        offset += 1;
                    }
                    1
                } else {
                    targets.get("ids").and_then(Value::as_array).ok_or_else(|| internal("missing composed targets"))?.len()
                };
                let transitions = steps.iter().filter(|step| step.get("transition").is_some()).count();
                let creates = steps.len() - transitions;
                (transitions, count.checked_mul(creates).ok_or_else(|| internal("compose result count overflow"))?)
            }
        };
        if (span.applied.end - applied, span.created.end - created) != expected {
            return Err(internal("bundle result span size mismatch"));
        }
        applied = span.applied.end;
        created = span.created.end;
    }
    if applied != out.applied.len() || created != out.created_rows.len() {
        return Err(internal("bundle result spans do not cover output"));
    }
    Ok(())
}

/// Identical ID encoding and receipt validation for both adapters. The
/// caller chooses whether to serialize spans to preserve existing wire shape.
pub fn encode_result(out: BundleResult, request: &Value, wire: IdWire, tags: Vec<String>, include_spans: bool) -> Result<Value, Reject> {
    validate_result(&out, request)?;
    let emit = |ids: Vec<_>| ids.into_iter().map(|id| emit_entity_id(id, wire)).collect::<Result<Vec<_>, _>>();
    let mut applied = Vec::with_capacity(out.applied.len());
    for item in out.applied {
        applied.push(json!({"changed":emit(item.changed)?,"unchanged":emit(item.unchanged)?}));
    }
    let mut created = Vec::with_capacity(out.created_rows.len());
    for (resource, id) in out.created_rows {
        created.push(json!({"resource":resource,"id":match id {Some(id) => emit_entity_id(id, wire)?, None => Value::Null}}));
    }
    let mut result = json!({"ok":true,"applied":applied,"created":created,"tags":tags});
    if include_spans {
        result["ops"] = json!(
            out.ops
                .iter()
                .map(|span| json!({
                    "kind":span.kind,"applied":[span.applied.start,span.applied.end],"created":[span.created.start,span.created.end]
                }))
                .collect::<Vec<_>>()
        );
    }
    Ok(result)
}

pub fn write_tags(facts: &Value, name: &str) -> Vec<String> {
    let Some((res, tr)) = name.split_once('.') else { return vec![] };
    let mut out = vec![res.to_string()];
    for e in facts["resources"][res]["transitions"][tr]["effects"].as_array().into_iter().flatten() {
        for k in ["create", "update", "delete"] {
            if let Some(t) = e[k].as_str() {
                out.push(t.to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn compose_tags(facts: &Value, req: &Value) -> Vec<String> {
    let mut out = vec![];
    if let Some(res) = req["compose"].as_str() {
        out.push(res.to_string());
        for step in req["steps"].as_array().into_iter().flatten() {
            if let Some(tr) = step["transition"].as_str() {
                out.extend(write_tags(facts, &format!("{res}.{tr}")));
            } else if let Some(target) = step["create"].as_str() {
                out.push(target.to_string());
            }
        }
    }
    out
}

pub fn bundle_tags(facts: &Value, req: &Value) -> Vec<String> {
    let mut out = compose_tags(facts, req);
    for op in req["atomic"].as_array().into_iter().flatten() {
        if let Some(name) = op["apply"].as_str() {
            out.extend(write_tags(facts, name));
        } else if op.get("compose").is_some() {
            out.extend(compose_tags(facts, op));
        } else if let Some(target) = op["create"].as_str() {
            out.push(target.to_string());
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests;
