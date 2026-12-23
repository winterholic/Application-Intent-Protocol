//! Internal candidate planner for bounded durable workflow graphs.
//! No public DSL, persistence, authorization, or execution is provided here.
//! A dispatcher must independently fence claims and validate typed inputs.
use std::collections::{BTreeMap, BTreeSet};

const MAX_STEPS: usize = 64;
const MAX_EDGES: usize = 256;
const MAX_PARALLEL: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub id: String,
    pub after: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidLimit,
    InvalidStep,
    DuplicateStep,
    InvalidDependency,
    Cycle,
    InvalidState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Pending,
    Running,
    Succeeded,
    Failed,
    Cancelled,
    Unknown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Decision<'a> {
    /// Deterministic ready batch; does not claim or enqueue any work.
    pub ready: Vec<&'a str>,
    /// Pending nodes with a failed/cancelled ancestor; never execute them.
    pub blocked: Vec<&'a str>,
}

/// Read-only explanation of one valid snapshot. These groups do not persist
/// state, reserve capacity, authorize retries or attest a worker has stopped.
#[derive(Debug, PartialEq, Eq)]
pub struct Progress<'a> {
    pub decision: Decision<'a>,
    pub running: Vec<&'a str>,
    pub unknown: Vec<&'a str>,
    /// Pending nodes with an unresolved ancestor (unless a failed ancestor blocks them).
    pub waiting_on_unknown: Vec<&'a str>,
    /// Pending nodes whose dependencies have not all succeeded yet.
    pub waiting_on_dependency: Vec<&'a str>,
    /// Eligible nodes omitted from the deterministic ready batch by the capacity bound.
    pub capacity_deferred: Vec<&'a str>,
    /// True only if every declared step has a confirmed succeeded observation.
    /// Quiescence alone can also mean failed, cancelled or blocked work.
    pub all_succeeded: bool,
    /// All remaining pending nodes are blocked and no execution is running or unknown.
    /// This is graph quiescence only, not a durable workflow completion receipt.
    pub quiescent: bool,
}

/// Cancellation candidates grouped by observation, not by durable outcome.
#[derive(Debug, PartialEq, Eq)]
pub struct CancellationPreview<'a> {
    pub pending: Vec<&'a str>,
    pub running: Vec<&'a str>,
    pub unknown: Vec<&'a str>,
}

#[derive(Debug)]
pub struct Plan {
    steps: BTreeMap<String, BTreeSet<String>>,
    order: Vec<String>,
    parallel: usize,
}

impl Plan {
    pub fn new(steps: &[Step], parallel: usize) -> Result<Self, Error> {
        if steps.is_empty() || steps.len() > MAX_STEPS || !(1..=MAX_PARALLEL).contains(&parallel) {
            return Err(Error::InvalidLimit);
        }
        let valid_id = |id: &str| !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'));
        let mut graph = BTreeMap::new();
        let mut edges = 0;
        for step in steps {
            if !valid_id(&step.id) {
                return Err(Error::InvalidStep);
            }
            edges += step.after.len().min(MAX_EDGES + 1);
            if edges > MAX_EDGES {
                return Err(Error::InvalidLimit);
            }
            if step.after.iter().any(|id| !valid_id(id)) {
                return Err(Error::InvalidDependency);
            }
            let dependencies: BTreeSet<_> = step.after.iter().cloned().collect();
            if dependencies.len() != step.after.len() || dependencies.contains(&step.id) {
                return Err(Error::InvalidDependency);
            }
            if graph.insert(step.id.clone(), dependencies).is_some() {
                return Err(Error::DuplicateStep);
            }
        }
        if graph.values().flatten().any(|id| !graph.contains_key(id)) {
            return Err(Error::InvalidDependency);
        }
        // Bounded Kahn traversal; lexical ordering breaks ties consistently.
        let mut remaining = graph.clone();
        let mut order = Vec::with_capacity(steps.len());
        while !remaining.is_empty() {
            let next = remaining.iter().find(|(_, deps)| deps.is_empty()).map(|(id, _)| id.clone()).ok_or(Error::Cycle)?;
            remaining.remove(&next);
            for deps in remaining.values_mut() {
                deps.remove(&next);
            }
            order.push(next);
        }
        Ok(Self { steps: graph, order, parallel })
    }

    /// Pure decision from a complete durable snapshot. Unknown outcomes cannot
    /// unlock descendants or be treated as confirmed failures.
    pub fn decide(&self, states: &BTreeMap<String, State>) -> Result<Decision<'_>, Error> {
        Ok(self.inspect(states)?.decision)
    }

    /// Check a proposed batch against a freshly observed complete snapshot.
    /// This is a pure precondition, not a durable claim or a revision fence.
    /// A future dispatcher must make this check and claim atomically.
    pub fn validate_batch(&self, states: &BTreeMap<String, State>, proposed: &[&str]) -> Result<(), Error> {
        let decision = self.decide(states)?;
        if proposed.is_empty() || proposed.len() > decision.ready.len() {
            return Err(Error::InvalidState);
        }
        let mut seen = BTreeSet::new();
        for id in proposed {
            if !seen.insert(*id) || !decision.ready.contains(id) {
                return Err(Error::InvalidState);
            }
        }
        Ok(())
    }

    /// Classify cancellation work without treating a running or unknown
    /// execution as stopped. No state is mutated or cancellation authorized.
    pub fn cancellation_preview(&self, states: &BTreeMap<String, State>) -> Result<CancellationPreview<'_>, Error> {
        let progress = self.inspect(states)?;
        Ok(CancellationPreview {
            pending: self.order.iter().filter(|id| states[*id] == State::Pending).map(String::as_str).collect(),
            running: progress.running,
            unknown: progress.unknown,
        })
    }

    pub fn inspect(&self, states: &BTreeMap<String, State>) -> Result<Progress<'_>, Error> {
        if states.len() != self.steps.len() || self.steps.keys().any(|id| !states.contains_key(id)) {
            return Err(Error::InvalidState);
        }
        let active = states.values().filter(|state| **state == State::Running).count();
        if active > self.parallel {
            return Err(Error::InvalidState);
        }
        let mut remaining = self.parallel - active;
        let mut failed = BTreeSet::new();
        let mut uncertain = BTreeSet::new();
        let mut ready = Vec::new();
        let mut blocked = Vec::new();
        let mut running = Vec::new();
        let mut unknown = Vec::new();
        let mut waiting_on_unknown = Vec::new();
        let mut waiting_on_dependency = Vec::new();
        let mut capacity_deferred = Vec::new();
        for id in &self.order {
            let state = states[id];
            let deps = &self.steps[id];
            let failed_parent = deps.iter().any(|dep| failed.contains(dep));
            if state != State::Pending && !matches!(state, State::Failed | State::Cancelled) && deps.iter().any(|dep| states[dep] != State::Succeeded)
            {
                return Err(Error::InvalidState);
            }
            if matches!(state, State::Failed | State::Cancelled) || failed_parent {
                failed.insert(id.clone());
                if state == State::Pending {
                    blocked.push(id.as_str());
                }
            } else {
                match state {
                    State::Running => running.push(id.as_str()),
                    State::Unknown => {
                        uncertain.insert(id.clone());
                        unknown.push(id.as_str());
                    }
                    State::Pending if deps.iter().any(|dep| uncertain.contains(dep)) => {
                        uncertain.insert(id.clone());
                        waiting_on_unknown.push(id.as_str());
                    }
                    State::Pending if !deps.iter().all(|dep| states[dep] == State::Succeeded) => {
                        waiting_on_dependency.push(id.as_str());
                    }
                    State::Pending if remaining > 0 => {
                        ready.push(id.as_str());
                        remaining -= 1;
                    }
                    State::Pending => capacity_deferred.push(id.as_str()),
                    _ => {}
                }
            }
        }
        let quiescent = ready.is_empty()
            && running.is_empty()
            && unknown.is_empty()
            && waiting_on_unknown.is_empty()
            && waiting_on_dependency.is_empty()
            && capacity_deferred.is_empty();
        Ok(Progress {
            decision: Decision { ready, blocked },
            running,
            unknown,
            waiting_on_unknown,
            waiting_on_dependency,
            capacity_deferred,
            all_succeeded: states.values().all(|state| *state == State::Succeeded),
            quiescent,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: &str, after: &[&str]) -> Step {
        Step { id: id.into(), after: after.iter().map(|id| (*id).to_owned()).collect() }
    }

    fn states(items: &[(&str, State)]) -> BTreeMap<String, State> {
        items.iter().map(|(id, state)| ((*id).to_owned(), *state)).collect()
    }

    #[test]
    fn stale_or_duplicate_batch_cannot_pass_fresh_snapshot_validation() {
        use State::*;
        let plan = Plan::new(&[step("a", &[]), step("b", &[]), step("c", &[]), step("join", &["a", "b"])], 2).unwrap();
        let mut snapshot = states(&[("a", Pending), ("b", Pending), ("c", Pending), ("join", Pending)]);
        assert_eq!(plan.validate_batch(&snapshot, &["a", "b"]), Ok(()));
        for batch in [&[][..], &["a", "a"][..], &["c"][..], &["join"][..], &["missing"][..]] {
            assert_eq!(plan.validate_batch(&snapshot, batch), Err(Error::InvalidState));
        }
        snapshot.insert("a".into(), Running);
        assert_eq!(plan.validate_batch(&snapshot, &["a", "b"]), Err(Error::InvalidState));
        assert_eq!(plan.validate_batch(&snapshot, &["b"]), Ok(()));
        snapshot.insert("a".into(), Unknown);
        assert_eq!(plan.validate_batch(&snapshot, &["a"]), Err(Error::InvalidState));
        assert_eq!(plan.validate_batch(&snapshot, &["join"]), Err(Error::InvalidState));
        snapshot.insert("a".into(), Succeeded);
        snapshot.insert("b".into(), Succeeded);
        assert_eq!(plan.validate_batch(&snapshot, &["c", "join"]), Ok(()));
    }

    #[test]
    fn cancellation_preview_never_confirms_stop_or_resolves_unknown() {
        use State::*;
        let plan = Plan::new(&[step("a", &[]), step("b", &[]), step("c", &["a"]), step("d", &[])], 2).unwrap();
        let snapshot = states(&[("a", Unknown), ("b", Running), ("c", Pending), ("d", Succeeded)]);
        let before = snapshot.clone();
        let preview = plan.cancellation_preview(&snapshot).unwrap();
        assert_eq!(preview.pending, ["c"]);
        assert_eq!(preview.running, ["b"]);
        assert_eq!(preview.unknown, ["a"]);
        assert_eq!(snapshot, before);
        assert!(!plan.inspect(&snapshot).unwrap().quiescent);
    }

    #[test]
    fn validates_graph_before_execution() {
        assert_eq!(Plan::new(&[step("a", &["b"]), step("b", &["a"])], 1).unwrap_err(), Error::Cycle);
        assert_eq!(Plan::new(&[step("a", &["missing"])], 1).unwrap_err(), Error::InvalidDependency);
        assert_eq!(Plan::new(&[step("a", &[]), step("a", &[])], 1).unwrap_err(), Error::DuplicateStep);
        assert_eq!(Plan::new(&[step("a", &["a"])], 1).unwrap_err(), Error::InvalidDependency);
        assert_eq!(Plan::new(&[step("a", &[])], 17).unwrap_err(), Error::InvalidLimit);
    }

    #[test]
    fn rejects_excess_graph_size_and_dependency_payloads() {
        let oversized: Vec<_> = (0..65).map(|n| step(&format!("s{n}"), &[])).collect();
        assert_eq!(Plan::new(&oversized, 1).unwrap_err(), Error::InvalidLimit);
        let long = "x".repeat(65);
        assert_eq!(Plan::new(&[step("a", &[&long])], 1).unwrap_err(), Error::InvalidDependency);
        let graph = vec![step("a", &[]), step("b", &["a", "a"])];
        assert_eq!(Plan::new(&graph, 1).unwrap_err(), Error::InvalidDependency);
    }

    #[test]
    fn fan_out_then_join_respects_capacity_and_success_dependencies() {
        use State::*;
        let plan = Plan::new(&[step("join", &["b", "a"]), step("b", &[]), step("a", &[])], 2).unwrap();
        let mut snapshot = states(&[("a", Pending), ("b", Pending), ("join", Pending)]);
        assert_eq!(plan.decide(&snapshot).unwrap().ready, ["a", "b"]);
        snapshot.insert("a".into(), Running);
        assert_eq!(plan.decide(&snapshot).unwrap().ready, ["b"]);
        snapshot.insert("a".into(), Succeeded);
        snapshot.insert("b".into(), Succeeded);
        assert_eq!(plan.decide(&snapshot).unwrap().ready, ["join"]);
    }

    #[test]
    fn progress_distinguishes_capacity_dependencies_and_unknown_outcomes() {
        use State::*;
        let plan = Plan::new(
            &[
                step("capture", &["reserve", "delivery"]),
                step("delivery", &[]),
                step("reserve", &[]),
                step("receipt", &["capture"]),
                step("export", &[]),
                step("index", &[]),
                step("join", &["index"]),
            ],
            1,
        )
        .unwrap();
        let mut snapshot = states(&[
            ("capture", Pending),
            ("delivery", Unknown),
            ("reserve", Pending),
            ("receipt", Pending),
            ("export", Pending),
            ("index", Pending),
            ("join", Pending),
        ]);
        let progress = plan.inspect(&snapshot).unwrap();
        assert_eq!(progress.decision.ready, ["export"]);
        assert_eq!(progress.capacity_deferred, ["index", "reserve"]);
        assert_eq!(progress.unknown, ["delivery"]);
        assert_eq!(progress.waiting_on_unknown, ["capture", "receipt"]);
        assert_eq!(progress.waiting_on_dependency, ["join"]);
        assert!(!progress.quiescent);
        snapshot.insert("reserve".into(), Failed);
        let progress = plan.inspect(&snapshot).unwrap();
        assert_eq!(progress.decision.blocked, ["capture", "receipt"]);
        assert!(progress.waiting_on_unknown.is_empty());
        snapshot.insert("export".into(), Running);
        let progress = plan.inspect(&snapshot).unwrap();
        assert_eq!(progress.running, ["export"]);
        assert!(progress.decision.ready.is_empty());
        assert_eq!(progress.capacity_deferred, ["index"]);
    }

    #[test]
    fn graph_quiescence_is_not_inferred_from_an_empty_ready_batch() {
        use State::*;
        let plan = Plan::new(&[step("root", &[]), step("child", &["root"])], 1).unwrap();
        for state in [Running, Unknown] {
            let snapshot = states(&[("root", state), ("child", Pending)]);
            let progress = plan.inspect(&snapshot).unwrap();
            assert!(progress.decision.ready.is_empty());
            assert!(!progress.quiescent);
        }
        for state in [Failed, Cancelled] {
            let snapshot = states(&[("root", state), ("child", Pending)]);
            let progress = plan.inspect(&snapshot).unwrap();
            assert_eq!(progress.decision.blocked, ["child"]);
            assert!(progress.quiescent);
        }
        let completed = plan.inspect(&states(&[("root", Succeeded), ("child", Succeeded)])).unwrap();
        assert!(completed.quiescent && completed.all_succeeded);
        for state in [Failed, Cancelled] {
            let snapshot = states(&[("root", state), ("child", Pending)]);
            let progress = plan.inspect(&snapshot).unwrap();
            assert!(progress.quiescent);
            assert!(!progress.all_succeeded);
        }
        let snapshot = states(&[("root", Succeeded), ("child", Unknown)]);
        let progress = plan.inspect(&snapshot).unwrap();
        assert!(!progress.quiescent && !progress.all_succeeded);
    }

    #[test]
    fn all_small_graph_snapshots_partition_pending_steps_without_unlocking_dependencies() {
        use State::*;
        let plan = Plan::new(&[step("a", &[]), step("b", &["a"]), step("c", &[]), step("join", &["b", "c"])], 2).unwrap();
        let values = [Pending, Running, Succeeded, Failed, Cancelled, Unknown];
        let mut valid = 0;
        for a in values {
            for b in values {
                for c in values {
                    for join in values {
                        let snapshot = states(&[("a", a), ("b", b), ("c", c), ("join", join)]);
                        let Ok(progress) = plan.inspect(&snapshot) else {
                            // A running, succeeded or unknown descendant cannot
                            // exist before its dependencies have succeeded.
                            assert!(
                                (matches!(b, Running | Succeeded | Unknown) && a != Succeeded)
                                    || (matches!(join, Running | Succeeded | Unknown) && (b != Succeeded || c != Succeeded))
                                    || snapshot.values().filter(|state| **state == Running).count() > 2
                            );
                            continue;
                        };
                        valid += 1;
                        let groups = [
                            &progress.decision.ready,
                            &progress.decision.blocked,
                            &progress.waiting_on_dependency,
                            &progress.waiting_on_unknown,
                            &progress.capacity_deferred,
                        ];
                        let pending: BTreeSet<_> = snapshot.iter().filter(|(_, state)| **state == Pending).map(|(id, _)| id.as_str()).collect();
                        let mut classified = BTreeSet::new();
                        for group in groups {
                            for id in group {
                                assert!(classified.insert(*id), "duplicate classification: {id}");
                            }
                        }
                        assert_eq!(classified, pending);
                        assert!(progress.running.len() + progress.decision.ready.len() <= 2);
                        for id in progress.decision.ready.iter().chain(&progress.capacity_deferred) {
                            assert!(plan.steps[*id].iter().all(|dep| snapshot[dep] == Succeeded));
                        }
                        if !progress.capacity_deferred.is_empty() {
                            assert_eq!(progress.running.len() + progress.decision.ready.len(), 2);
                        }
                        assert_eq!(progress.decision, plan.decide(&snapshot).unwrap());
                        assert_eq!(
                            progress.quiescent,
                            progress.running.is_empty() && progress.unknown.is_empty() && progress.decision.blocked.len() == pending.len()
                        );
                    }
                }
            }
        }
        assert!(valid > 0);
    }

    #[test]
    fn graph_limits_accept_exact_bounds_and_reject_one_extra_edge() {
        let mut graph: Vec<_> = (0..16).map(|n| step(&format!("root{n:02}"), &[])).collect();
        let roots: Vec<_> = graph.iter().map(|node| node.id.clone()).collect();
        let deps: Vec<_> = roots.iter().map(String::as_str).collect();
        graph.extend((0..16).map(|n| step(&format!("join{n:02}"), &deps)));
        assert!(Plan::new(&graph, 16).is_ok());
        graph.push(step("extra", &["root00"]));
        assert_eq!(Plan::new(&graph, 16).unwrap_err(), Error::InvalidLimit);
        let independent: Vec<_> = (0..64).map(|n| step(&format!("node{n:02}"), &[])).collect();
        let plan = Plan::new(&independent, 16).unwrap();
        let snapshot = independent.iter().map(|node| (node.id.clone(), State::Pending)).collect();
        let progress = plan.inspect(&snapshot).unwrap();
        assert_eq!(progress.decision.ready.len(), 16);
        assert_eq!(progress.capacity_deferred.len(), 48);
    }

    #[test]
    fn collection_and_agent_evidence_join_requires_confirmed_completion_after_restart() {
        use State::*;
        let plan = Plan::new(
            &[
                step("collect_quotes", &[]),
                step("collect_fundamentals", &[]),
                step("persist_checkpoint", &["collect_quotes", "collect_fundamentals"]),
                step("run_agent", &[]),
                step("verify_agent", &["run_agent"]),
                step("publish_report", &["persist_checkpoint", "verify_agent"]),
            ],
            2,
        )
        .unwrap();
        let mut snapshot = states(&[
            ("collect_quotes", Unknown),
            ("collect_fundamentals", Succeeded),
            ("persist_checkpoint", Pending),
            ("run_agent", Succeeded),
            ("verify_agent", Pending),
            ("publish_report", Pending),
        ]);
        let progress = plan.inspect(&snapshot).unwrap();
        assert_eq!(progress.decision.ready, ["verify_agent"]);
        assert_eq!(progress.waiting_on_unknown, ["persist_checkpoint", "publish_report"]);
        // A process restart reconstructs the graph from the same durable observation.
        snapshot.insert("collect_quotes".into(), Succeeded);
        assert_eq!(plan.decide(&snapshot).unwrap().ready, ["persist_checkpoint", "verify_agent"]);
        snapshot.insert("persist_checkpoint".into(), Succeeded);
        snapshot.insert("verify_agent".into(), Failed);
        let progress = plan.inspect(&snapshot).unwrap();
        assert_eq!(progress.decision.blocked, ["publish_report"]);
        assert!(progress.quiescent);
    }

    #[test]
    fn failure_blocks_descendants_but_unknown_does_not_become_failure() {
        use State::*;
        let plan = Plan::new(&[step("a", &[]), step("b", &["a"]), step("c", &["b"]), step("independent", &[])], 2).unwrap();
        let mut snapshot = states(&[("a", Unknown), ("b", Pending), ("c", Pending), ("independent", Pending)]);
        assert_eq!(plan.decide(&snapshot).unwrap(), Decision { ready: vec!["independent"], blocked: vec![] });
        snapshot.insert("a".into(), Failed);
        assert_eq!(plan.decide(&snapshot).unwrap(), Decision { ready: vec!["independent"], blocked: vec!["b", "c"] });
        snapshot.insert("b".into(), Running);
        assert_eq!(plan.decide(&snapshot), Err(Error::InvalidState));
        snapshot.remove("b");
        assert_eq!(plan.decide(&snapshot), Err(Error::InvalidState));
    }
}
