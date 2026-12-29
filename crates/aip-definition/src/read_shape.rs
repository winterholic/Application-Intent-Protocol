//! Structural read projection reachability, not authorization, cost or execution.
//! Definition facts supply all edges. The planner and developer advice share
//! the same nested edge allowlist and hard to-one depth limit.
use serde_json::Value;
use std::collections::BTreeSet;

/// The root resource is depth 1.
pub const MAX_TO_ONE_DEPTH: i64 = 4;

/// A nested to-one edge must be listed by both enclosing and target exposures.
/// The caller supplies compiler-validated normalized facts.
pub fn nested_to_one_allowed(incoming: &Value, target_read: &Value, name: &str) -> bool {
    incoming["select"].as_array().unwrap().iter().any(|field| field.as_str() == Some(name))
        && !target_read["traverse"][name].is_null()
}

/// Resources that are structurally reachable from an exposed read root, via
/// the declared projection paths. This deliberately does not attest any
/// caller's row/field permissions, adapter availability, cost or row existence.
/// To-many projections terminate at the direct child; only to-one paths nest.
pub fn structurally_reachable_reads(facts: &Value) -> BTreeSet<String> {
    let Some(resources) = facts["resources"].as_object() else { return BTreeSet::new() };
    let mut reachable = BTreeSet::new();
    let mut pending = Vec::new();
    for (name, resource) in resources {
        let read = &resource["exposeRead"];
        if read["rootQueryable"] != true {
            continue;
        }
        reachable.insert(name.clone());
        let depth = read["budget"]["depth"].as_i64().unwrap_or(1).min(MAX_TO_ONE_DEPTH);
        if depth < 2 {
            continue;
        }
        for (edge, _) in read["traverse"].as_object().into_iter().flatten() {
            pending.push((name.as_str(), edge.as_str(), depth - 2));
        }
        for (_, edge) in read["traverseMany"].as_object().into_iter().flatten() {
            if let Some(target) = edge["target"].as_str() {
                reachable.insert(target.to_owned());
            }
        }
    }
    // An edge is identified by its origin resource and declaration name, not
    // just its target: separate incoming select allowlists can admit different
    // nested edges. Remaining depth is part of the state. This bounds the
    // search even for cyclic resource graphs and multiple root budgets.
    let mut visited = BTreeSet::new();
    while let Some((origin, edge, remaining)) = pending.pop() {
        if !visited.insert((origin, edge, remaining)) {
            continue;
        }
        let Some(resource) = resources.get(origin) else { continue };
        let incoming = &resource["exposeRead"]["traverse"][edge];
        let Some(target) = incoming["target"].as_str() else { continue };
        reachable.insert(target.to_owned());
        if remaining == 0 {
            continue;
        }
        let Some(resource) = resources.get(target) else { continue };
        let target_read = &resource["exposeRead"];
        for (next, _) in target_read["traverse"].as_object().into_iter().flatten() {
            if nested_to_one_allowed(incoming, target_read, next) {
                pending.push((target, next.as_str(), remaining - 1));
            }
        }
    }
    reachable
}
