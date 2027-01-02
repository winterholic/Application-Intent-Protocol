//! BIZ-01 (workflow half): `when` on a workflow step.
//!
//! `step rush { after reserve; when input.express = true and reserve.ok = true; operation expedite; ... }` runs the step only
//! when the condition holds. The condition is a typed pure expression (`and`, `or`, `not`, comparison, `in`, null test) over the
//! workflow `input.*`, literals and the outputs of steps the step names in `after` (directly or through the steps they name).
//! A false condition bypasses the step: it is recorded in the existing `SKIPPED` state with the marker `when_false`, so the
//! database schema does not change.
//!
//! Rules this file compiles into the facts:
//! - A bypassed step counts as done without an output, so the steps that come after it still run (a branch is not a failure).
//!   Nothing may then read an output that may not exist: any binding, `each` source, result field or `when` that names the
//!   output of a step that carries a `when` is refused here, at definition time, so no null ever flows into a later step.
//! - The facts key `when` exists only on a step that declares one, so a definition without it keeps its facts byte for byte.
//! - The executor (`aip_execution::workflow_when`) reads the same shape and holds the workflow when it finds one it does not
//!   know, never guessing a branch.
//!
//! This file is a child module of `sema` so that it can reuse the workflow value resolver and its diagnostics.

use super::*;

/// Deepest condition the executor accepts, counted in JSON containers of the facts form (mirrored in `workflow_when`). Every
/// `and`/`or` level is two containers, and stored facts are read back with a JSON recursion ceiling of 128, so the whole
/// `when` stays well inside it.
pub const MAX_WHEN_DEPTH: usize = 64;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Int,
    Text,
    Bool,
}

fn family(tt: &TT) -> Option<Family> {
    match tt.ty {
        Ty::Int => Some(Family::Int),
        Ty::Text | Ty::Email | Ty::Url => Some(Family::Text),
        Ty::Bool => Some(Family::Bool),
        _ => None,
    }
}

fn value_depth(value: &Value) -> usize {
    match value {
        Value::Array(items) => 1 + items.iter().map(value_depth).max().unwrap_or(0),
        Value::Object(fields) => 1 + fields.values().map(value_depth).max().unwrap_or(0),
        _ => 0,
    }
}

enum Operand {
    Null,
    Value(Value, TT),
}

/// What a step's condition may see.
pub(super) struct WhenScope<'s> {
    pub input: &'s [(String, TT)],
    pub visible: &'s BTreeSet<String>,
    pub steps: &'s BTreeMap<String, WorkflowStepTypes>,
    pub owner: String,
}

impl Ctx<'_> {
    /// Compiles the `when` of one step into its facts form, or `None` when the step has none or the condition was refused.
    pub(super) fn step_when(
        &mut self,
        step: &WorkflowStep,
        input: &[(String, TT)],
        visible: &BTreeSet<String>,
        steps: &BTreeMap<String, WorkflowStepTypes>,
    ) -> Option<Value> {
        let expression = step.when.as_ref()?;
        let scope = WhenScope { input, visible, steps, owner: format!("{} when", step.name) };
        let compiled = self.when_condition(expression, &scope)?;
        if value_depth(&compiled) > MAX_WHEN_DEPTH {
            self.d(
                "DEF.UNSUPPORTED",
                format!("`{}`: step `when`의 중첩이 너무 깊음(facts 기준 {MAX_WHEN_DEPTH}단계 이하)", scope.owner),
                span_of(expression),
            );
            return None;
        }
        Some(compiled)
    }

    /// The refusal of reading a bypassable output. Returns true when the read was refused.
    pub(super) fn refuse_bypassable_read(&mut self, step: &str, field: &str, owner: &str, at: Span) -> bool {
        self.d(
            "DEF.UNSUPPORTED",
            format!(
                "`{owner}`: step `{step}`은 `when`이 있어 건너뛸 수 있으므로 출력 `{step}.{field}`를 읽을 수 없음(건너뛴 step에는 출력이 없다). \
                 `when`이 있는 step의 출력 대신 그 step을 건너뛰게 한 입력이나 앞선 출력을 조건으로 쓴다"
            ),
            at,
        );
        true
    }

    fn when_condition(&mut self, expression: &Expr, scope: &WhenScope) -> Option<Value> {
        match expression {
            Expr::Or(items) | Expr::And(items) => {
                let mut compiled = vec![];
                let mut ok = true;
                for item in items {
                    match self.when_condition(item, scope) {
                        Some(value) => compiled.push(value),
                        None => ok = false,
                    }
                }
                let key = if matches!(expression, Expr::Or(_)) { "any" } else { "all" };
                ok.then(|| Value::Object(Map::from_iter([(key.to_string(), Value::Array(compiled))])))
            }
            Expr::Not(inner) => self.when_condition(inner, scope).map(|value| json!({"negate": value})),
            Expr::Cmp(op, left, right) => {
                let (left, right) = (self.when_operand(left, scope), self.when_operand(right, scope));
                self.when_compare(op, left?, right?, scope, span_of(expression))
            }
            Expr::In(left, items) => {
                let left = self.when_operand(left, scope);
                let mut values = vec![];
                let mut ok = true;
                for item in items {
                    match self.when_operand(item, scope) {
                        Some(operand) => values.push(operand),
                        None => ok = false,
                    }
                }
                let (Some(Operand::Value(left, left_type)), true) = (left, ok) else {
                    if ok {
                        self.d("DEF.TYPE_MISMATCH", format!("`{}`: `in`의 왼쪽은 null 리터럴일 수 없음", scope.owner), span_of(expression));
                    }
                    return None;
                };
                let at = span_of(expression);
                let Some(want) = family(&left_type) else {
                    self.d("DEF.TYPE_MISMATCH", format!("`{}`: `in`은 Int·Text·Bool 값만 비교함({})", scope.owner, left_type.show()), at);
                    return None;
                };
                let mut facts = vec![];
                for operand in values {
                    match operand {
                        // `x in (null)` would never be true; a null test is written `x = null`.
                        Operand::Null => {
                            self.d("DEF.TYPE_MISMATCH", format!("`{}`: `in` 목록에 null을 쓸 수 없음(`= null`로 검사)", scope.owner), at);
                            return None;
                        }
                        Operand::Value(value, tt) => {
                            if family(&tt) != Some(want) {
                                self.d(
                                    "DEF.TYPE_MISMATCH",
                                    format!("`{}`: `in` 목록의 {}는 {}와 같은 종류가 아님", scope.owner, tt.show(), left_type.show()),
                                    at,
                                );
                                return None;
                            }
                            facts.push(value);
                        }
                    }
                }
                Some(json!({"oneOf": {"left": left, "items": facts}}))
            }
            Expr::Bool(..) | Expr::Path(..) => {
                let at = span_of(expression);
                match self.when_operand(expression, scope)? {
                    Operand::Value(value, tt) if tt.ty == Ty::Bool => Some(json!({"truth": value})),
                    _ => {
                        self.d("DEF.TYPE_MISMATCH", format!("`{}`: 값 하나만 쓴 조건은 Bool이어야 함", scope.owner), at);
                        None
                    }
                }
            }
            other => {
                self.d(
                    "DEF.UNSUPPORTED",
                    format!("`{}`: step `when`은 and·or·not·비교·in·null 검사만 쓸 수 있음(함수·산술·exists·latest·now는 안 됨)", scope.owner),
                    span_of(other),
                );
                None
            }
        }
    }

    fn when_operand(&mut self, expression: &Expr, scope: &WhenScope) -> Option<Operand> {
        let binding = match expression {
            Expr::Null(_) => return Some(Operand::Null),
            Expr::Int(value, at) => Binding::Int(*value, *at),
            Expr::Bool(value, at) => Binding::Bool(*value, *at),
            Expr::Str(value, at) => Binding::Text(value.clone(), *at),
            Expr::Path(path, at) => Binding::Path(path.clone(), *at),
            other => {
                self.d("DEF.UNSUPPORTED", format!("`{}`: step `when`의 값은 input.x, step.field 또는 리터럴이어야 함", scope.owner), span_of(other));
                return None;
            }
        };
        let (value, tt) = self.workflow_binding(&binding, scope.input, scope.visible, scope.steps, None, &scope.owner)?;
        Some(Operand::Value(value, tt))
    }

    fn when_compare(&mut self, op: &str, left: Operand, right: Operand, scope: &WhenScope, at: Span) -> Option<Value> {
        let null_test = |value: Value, negate: bool| {
            let test = json!({"nullTest": value});
            Some(if negate { json!({"negate": test}) } else { test })
        };
        let (left, right) = match (left, right) {
            (Operand::Null, Operand::Null) => {
                self.d("DEF.TYPE_MISMATCH", format!("`{}`: null끼리는 비교할 수 없음", scope.owner), at);
                return None;
            }
            (Operand::Null, Operand::Value(value, _)) | (Operand::Value(value, _), Operand::Null) => {
                return match op {
                    "=" | "!=" => null_test(value, op == "!="),
                    _ => {
                        self.d("DEF.TYPE_MISMATCH", format!("`{}`: null은 `=`·`!=`로만 검사함", scope.owner), at);
                        None
                    }
                };
            }
            (Operand::Value(left, left_type), Operand::Value(right, right_type)) => ((left, left_type), (right, right_type)),
        };
        let (Some(want), Some(got)) = (family(&left.1), family(&right.1)) else {
            self.d(
                "DEF.TYPE_MISMATCH",
                format!("`{}`: 비교는 Int·Text·Bool 값만 지원함({} {op} {})", scope.owner, left.1.show(), right.1.show()),
                at,
            );
            return None;
        };
        if want != got {
            self.d("DEF.TYPE_MISMATCH", format!("`{}`: {}와 {}는 비교할 수 없음", scope.owner, left.1.show(), right.1.show()), at);
            return None;
        }
        if !matches!(op, "=" | "!=") && want != Family::Int {
            self.d("DEF.TYPE_MISMATCH", format!("`{}`: `{op}`는 Int에만 쓸 수 있음(Text·Bool은 `=`, `!=`)", scope.owner), at);
            return None;
        }
        Some(json!({"compare": {"op": op, "left": left.0, "right": right.0}}))
    }
}
