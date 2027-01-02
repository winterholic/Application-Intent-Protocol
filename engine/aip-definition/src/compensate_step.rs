//! FLOW-02: `compensate <operation> with { ... }` on a workflow step.
//!
//! ```text
//! step charge {
//!   after reserve
//!   operation chargeCard
//!   with { orderId: input.orderId }
//!   compensate refundCard with { chargeId: charge.chargeId; orderId: input.orderId }
//! }
//! ```
//!
//! When the workflow ends without success after `charge` succeeded, the server runs `refundCard` for it (reverse declaration
//! order, one at a time, as an ordinary job; see `aip_execution::workflow_compensate`). This file decides what may be written
//! and compiles it into the step's facts key `compensate`.
//!
//! Rules (all reuse existing diagnostics, no new code):
//! - only an `operation` step may declare one: a `wait` step has no effect to undo and an `each` step has no per-item undo yet
//!   (`DEF.UNSUPPORTED`);
//! - the compensating operation is a `job` that is neither a workflow nor the workflow's own operation, so a compensation can
//!   never declare a compensation (`DEF.UNSUPPORTED`, `DEF.UNKNOWN_SYMBOL` when it does not exist);
//! - `with` fills exactly the inputs of the compensating operation (`DEF.UNKNOWN_SYMBOL`, `DEF.MISSING_ITEM`,
//!   `DEF.TYPE_MISMATCH`); it may be omitted only when that operation has no inputs;
//! - a value is a literal, `input.<field>`, an output of a step this step follows (directly or transitively), or an output of
//!   this very step. The step's own output is readable even when the step carries a `when`, because an undo is only ever
//!   read for a step that ran. The output of an ancestor that carries a `when` is refused (`DEF.UNSUPPORTED`, it may not exist),
//!   and so is `step.failures` of a collecting fan-out (an undo input is never a partial failure list);
//! - the facts key exists only on a step that declares one, with `with` always present (`{}` when empty), so a definition
//!   without `compensate` keeps its facts, and hence its digest, byte for byte.
//!
//! This file is a child module of `sema` so that it can reuse the workflow value resolver.

use super::*;

/// Why a misplaced `with` is the usual reason for an unknown compensation input.
const WITH_HELP: &str = "`compensate <operation>` 바로 뒤의 `with`는 보상의 입력이다. 단계 자신의 `with`는 `compensate`보다 앞에 쓴다. \
                         `compensate`는 step의 마지막 키로 쓰고, 입력이 없는 보상 뒤에 단계의 `with`를 이어 써야 하면 `;`로 끝낸다";

impl Ctx<'_> {
    /// Compiles the `compensate` of one step into its facts form, or `None` when the step has none or it was refused.
    ///
    /// `outputs` and `fan` are the step's own, already resolved; `visible` is what the step follows. The step is made visible to
    /// its own compensation only for the duration of this call.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn step_compensate(
        &mut self,
        workflow: &Extension,
        step: &WorkflowStep,
        input: &[(String, TT)],
        visible: &BTreeSet<String>,
        steps: &mut BTreeMap<String, WorkflowStepTypes>,
        outputs: &[(String, TT)],
        fan: Option<u8>,
        collect: bool,
    ) -> Option<Value> {
        let compensate = step.compensate.as_ref()?;
        let owner = format!("{} compensate", step.name);
        if step.operation.is_none() {
            self.d(
                "DEF.UNSUPPORTED",
                format!("`{owner}`: wait step에는 되돌릴 효과가 없어 compensate를 쓸 수 없음(operation step에만 쓴다)"),
                compensate.span,
            );
            return None;
        }
        if step.each.is_some() {
            self.d(
                "DEF.UNSUPPORTED",
                format!("`{owner}`: each step은 항목별 보상을 아직 지원하지 않아 compensate를 쓸 수 없음(항목의 효과는 되돌리지 않는다)"),
                compensate.span,
            );
            return None;
        }
        let (name, name_span) = &compensate.operation;
        let target = self.spec.operations.iter().find(|candidate| &candidate.name == name);
        let mut ok = true;
        match target {
            Some(target) if target.kind == "job" && target.workflow.is_none() && target.name != workflow.name => {}
            Some(_) => {
                self.d("DEF.UNSUPPORTED", format!("`{owner}`: 보상 operation `{name}`는 workflow가 아닌 다른 job이어야 함"), *name_span);
                ok = false;
            }
            None => {
                self.d("DEF.UNKNOWN_SYMBOL", format!("`{owner}`: 보상 operation `{name}` 없음"), *name_span);
                ok = false;
            }
        }
        let wanted = self.operation_types(name, false).unwrap_or_default();
        // The step is readable by its own compensation, as a step that succeeded and is not bypassed.
        steps.insert(step.name.clone(), WorkflowStepTypes { outputs: outputs.to_vec(), fan, conditional: false, collect });
        let mut readable = visible.clone();
        readable.insert(step.name.clone());
        let mut bound = Map::new();
        for (field, binding) in &compensate.with {
            let Some((_, want)) = wanted.iter().find(|(declared, _)| declared == field) else {
                if target.is_some() {
                    self.diags.push(
                        Diag::new("DEF.UNKNOWN_SYMBOL", format!("`{owner}`: 보상 operation `{name}`에 입력 `{field}`가 없음"), binding.span())
                            .with_help(WITH_HELP),
                    );
                }
                ok = false;
                continue;
            };
            let want = want.clone();
            match self.workflow_binding(binding, input, &readable, steps, None, &owner) {
                Some((fact, _)) if fact.get("failures").is_some() => {
                    self.d(
                        "DEF.UNSUPPORTED",
                        format!("`{owner}`: `step.failures`는 보상의 입력으로 쓸 수 없음(실패한 항목 목록이 아니라 성공한 step의 값으로 되돌린다)"),
                        binding.span(),
                    );
                    ok = false;
                }
                Some((fact, got)) => {
                    if !workflow_compatible(&got, &want) {
                        self.d(
                            "DEF.TYPE_MISMATCH",
                            format!("`{owner}`의 `{field}`: {}를 {}에 넣을 수 없음", got.show(), want.show()),
                            binding.span(),
                        );
                        ok = false;
                    }
                    bound.insert(field.clone(), fact);
                }
                None => ok = false,
            }
        }
        steps.remove(&step.name);
        if target.is_some() {
            for (field, _) in &wanted {
                if !compensate.with.iter().any(|(declared, _)| declared == field) {
                    self.d("DEF.MISSING_ITEM", format!("`{owner}`: 보상 operation `{name}`의 입력 `{field}`를 with에서 채워야 함"), compensate.span);
                    ok = false;
                }
            }
        }
        ok.then(|| json!({"operation": name, "with": Value::Object(bound)}))
    }
}
