//! BIZ-01 (workflow half): the pure evaluator of a workflow step `when`.
//!
//! The compiler (`engine/aip-definition/src/branch_step.rs`) writes the condition into the step facts as a small tree; this
//! module reads that exact shape back and decides one step. It has no clock, no I/O and no state, so a restart asks the same
//! question of the same stored values and gets the same answer.
//!
//! - Shape: `{"all":[..]}`, `{"any":[..]}`, `{"negate":c}`, `{"truth":V}` (a Bool), `{"nullTest":V}` (a null test),
//!   `{"compare":{"op":..,"left":V,"right":V}}` and `{"oneOf":{"left":V,"items":[V..]}}` where `V` is a workflow value source
//!   (`{"literal":x}` or `{"path":["input","f"]}` or `{"path":["step","f"]}`).
//! - A shape this reader does not know makes [`Cond::from_facts`] return `None`; the caller then holds the workflow. It never
//!   guesses a branch.
//! - Logic is three-valued for a null value (SQL style): a comparison with a null value is unknown, `not unknown` is unknown,
//!   and an unknown condition at the top counts as false, so the step is bypassed rather than started on a guess. A value
//!   that is absent or of the wrong type is a refusal (`WIRE.BAD_VALUE`), the same outcome as an unresolved `with` binding.
//! - Every operand is evaluated (no short-circuit), so the outcome does not depend on operand order.
use crate::workflow::Source;
use serde_json::Value;

/// Mirrors `branch_step::MAX_WHEN_DEPTH` (JSON containers of the facts form) and the compiler's expression node ceiling.
pub const MAX_DEPTH: usize = 64;
pub const MAX_NODES: usize = 4_096;
/// Error marker recorded on a bypassed step in the existing `SKIPPED` state.
pub const BYPASS_MARKER: &str = "when_false";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Ge,
    Le,
    Gt,
    Lt,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cond {
    And(Vec<Cond>),
    Or(Vec<Cond>),
    Not(Box<Cond>),
    Value(Source),
    Null(Source),
    Cmp { op: Op, left: Source, right: Source },
    In { left: Source, items: Vec<Source> },
}

/// How a step's condition came out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Run,
    Bypass,
    /// A referenced value is missing or of the wrong type: the step fails with this code instead of guessing.
    Refuse(&'static str),
}

fn source(fact: &Value) -> Option<Source> {
    let object = fact.as_object().filter(|object| object.len() == 1)?;
    let (key, body) = object.iter().next()?;
    match (key.as_str(), body) {
        ("literal", literal) if !literal.is_array() && !literal.is_object() => Some(Source::Literal(literal.clone())),
        ("path", path) => {
            let path: Vec<&str> = path.as_array()?.iter().map(Value::as_str).collect::<Option<_>>()?;
            match path.as_slice() {
                ["input", field] => Some(Source::Input((*field).into())),
                // A bare name is an `each` variable; a condition is evaluated before any item exists.
                [_] => None,
                [step, field] => Some(Source::Step { step: (*step).into(), field: (*field).into() }),
                _ => None,
            }
        }
        _ => None,
    }
}

fn op(name: &str) -> Option<Op> {
    Some(match name {
        "=" => Op::Eq,
        "!=" => Op::Ne,
        ">=" => Op::Ge,
        "<=" => Op::Le,
        ">" => Op::Gt,
        "<" => Op::Lt,
        _ => return None,
    })
}

impl Cond {
    /// Reads one stored condition. Unknown keys, extra keys, a wrong arity, excess depth or size all refuse.
    pub fn from_facts(fact: &Value) -> Option<Cond> {
        let mut nodes = 0;
        read(fact, 1, &mut nodes)
    }

    /// Every step output this condition reads, for the spec-level ancestor check.
    pub fn step_reads(&self) -> Vec<&str> {
        let mut found = vec![];
        self.walk(&mut |source| {
            if let Source::Step { step, .. } = source {
                found.push(step.as_str());
            }
        });
        found
    }

    fn walk<'a>(&'a self, visit: &mut impl FnMut(&'a Source)) {
        match self {
            Cond::And(items) | Cond::Or(items) => items.iter().for_each(|item| item.walk(visit)),
            Cond::Not(inner) => inner.walk(visit),
            Cond::Value(source) | Cond::Null(source) => visit(source),
            Cond::Cmp { left, right, .. } => {
                visit(left);
                visit(right);
            }
            Cond::In { left, items } => {
                visit(left);
                items.iter().for_each(&mut *visit);
            }
        }
    }

    /// Decides the step. `resolve` reads one value source from the workflow input or a finished ancestor.
    pub fn verdict(&self, resolve: &dyn Fn(&Source) -> Result<Value, &'static str>) -> Verdict {
        match self.eval(resolve) {
            Ok(Some(true)) => Verdict::Run,
            Ok(Some(false) | None) => Verdict::Bypass,
            Err(code) => Verdict::Refuse(code),
        }
    }

    fn eval(&self, resolve: &dyn Fn(&Source) -> Result<Value, &'static str>) -> Result<Option<bool>, &'static str> {
        Ok(match self {
            Cond::And(items) => {
                let mut result = Some(true);
                for item in items {
                    match item.eval(resolve)? {
                        Some(false) => result = Some(false),
                        None if result == Some(true) => result = None,
                        _ => {}
                    }
                }
                result
            }
            Cond::Or(items) => {
                let mut result = Some(false);
                for item in items {
                    match item.eval(resolve)? {
                        Some(true) => result = Some(true),
                        None if result == Some(false) => result = None,
                        _ => {}
                    }
                }
                result
            }
            Cond::Not(inner) => inner.eval(resolve)?.map(|value| !value),
            Cond::Value(source) => match scalar(&resolve(source)?)? {
                Scalar::Null => None,
                Scalar::Bool(value) => Some(value),
                _ => return Err("WIRE.BAD_VALUE"),
            },
            Cond::Null(source) => Some(matches!(scalar(&resolve(source)?)?, Scalar::Null)),
            Cond::Cmp { op, left, right } => {
                let (left, right) = (resolve(left)?, resolve(right)?);
                compare(*op, &scalar(&left)?, &scalar(&right)?)?
            }
            Cond::In { left, items } => {
                let left_value = resolve(left)?;
                let left = scalar(&left_value)?;
                let mut unknown = false;
                let mut hit = false;
                for item in items {
                    let item_value = resolve(item)?;
                    match compare(Op::Eq, &left, &scalar(&item_value)?)? {
                        Some(true) => hit = true,
                        Some(false) => {}
                        None => unknown = true,
                    }
                }
                if hit {
                    Some(true)
                } else if unknown {
                    None
                } else {
                    Some(false)
                }
            }
        })
    }
}

fn read(fact: &Value, depth: usize, nodes: &mut usize) -> Option<Cond> {
    *nodes += 1;
    if depth > MAX_DEPTH || *nodes > MAX_NODES {
        return None;
    }
    let object = fact.as_object().filter(|object| object.len() == 1)?;
    let (key, body) = object.iter().next()?;
    Some(match key.as_str() {
        "all" | "any" => {
            let items = body.as_array().filter(|items| items.len() >= 2)?;
            let items = items.iter().map(|item| read(item, depth + 2, nodes)).collect::<Option<Vec<_>>>()?;
            if key == "all" { Cond::And(items) } else { Cond::Or(items) }
        }
        "negate" => Cond::Not(Box::new(read(body, depth + 1, nodes)?)),
        "truth" => Cond::Value(source(body)?),
        "nullTest" => Cond::Null(source(body)?),
        "compare" => {
            let body = body.as_object().filter(|body| body.len() == 3)?;
            Cond::Cmp { op: op(body.get("op")?.as_str()?)?, left: source(body.get("left")?)?, right: source(body.get("right")?)? }
        }
        "oneOf" => {
            let body = body.as_object().filter(|body| body.len() == 2)?;
            let items = body.get("items")?.as_array().filter(|items| !items.is_empty())?;
            *nodes += items.len();
            Cond::In { left: source(body.get("left")?)?, items: items.iter().map(source).collect::<Option<Vec<_>>>()? }
        }
        _ => return None,
    })
}

enum Scalar<'a> {
    Null,
    Bool(bool),
    Int(i64),
    Text(&'a str),
}

fn scalar(value: &Value) -> Result<Scalar<'_>, &'static str> {
    match value {
        Value::Null => Ok(Scalar::Null),
        Value::Bool(value) => Ok(Scalar::Bool(*value)),
        Value::Number(number) => number.as_i64().map(Scalar::Int).ok_or("WIRE.BAD_VALUE"),
        Value::String(text) => Ok(Scalar::Text(text)),
        _ => Err("WIRE.BAD_VALUE"),
    }
}

fn compare(op: Op, left: &Scalar, right: &Scalar) -> Result<Option<bool>, &'static str> {
    use std::cmp::Ordering;
    let ordering = match (left, right) {
        (Scalar::Null, _) | (_, Scalar::Null) => return Ok(None),
        (Scalar::Int(left), Scalar::Int(right)) => left.cmp(right),
        (Scalar::Text(left), Scalar::Text(right)) if matches!(op, Op::Eq | Op::Ne) => left.cmp(right),
        (Scalar::Bool(left), Scalar::Bool(right)) if matches!(op, Op::Eq | Op::Ne) => left.cmp(right),
        _ => return Err("WIRE.BAD_VALUE"),
    };
    Ok(Some(match op {
        Op::Eq => ordering == Ordering::Equal,
        Op::Ne => ordering != Ordering::Equal,
        Op::Ge => ordering != Ordering::Less,
        Op::Le => ordering != Ordering::Greater,
        Op::Gt => ordering == Ordering::Greater,
        Op::Lt => ordering == Ordering::Less,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn inputs(input: Value) -> impl Fn(&Source) -> Result<Value, &'static str> {
        move |source| match source {
            Source::Literal(value) => Ok(value.clone()),
            Source::Input(field) => input.get(field).cloned().ok_or("WIRE.BAD_VALUE"),
            Source::Step { step, field } => input.get(format!("{step}.{field}")).cloned().ok_or("WIRE.BAD_VALUE"),
            Source::Var(_) | Source::Failures(_) => Err("WIRE.BAD_VALUE"),
        }
    }

    fn cmp(op: &str, left: Value, right: Value) -> Value {
        json!({"compare": {"op": op, "left": left, "right": right}})
    }
    fn path(root: &str, field: &str) -> Value {
        json!({"path": [root, field]})
    }
    fn lit(value: Value) -> Value {
        json!({"literal": value})
    }
    fn verdict(fact: Value, values: Value) -> Verdict {
        Cond::from_facts(&fact).expect("known shape").verdict(&inputs(values))
    }

    #[test]
    fn comparison_and_boolean_structure_decide_run_or_bypass() {
        let fact = json!({"all": [
            cmp("=", path("input", "express"), lit(json!(true))),
            cmp(">=", path("reserve", "qty"), lit(json!(10)))
        ]});
        assert_eq!(verdict(fact.clone(), json!({"express": true, "reserve.qty": 10})), Verdict::Run);
        assert_eq!(verdict(fact.clone(), json!({"express": true, "reserve.qty": 9})), Verdict::Bypass);
        assert_eq!(verdict(fact, json!({"express": false, "reserve.qty": 99})), Verdict::Bypass);
        let or = json!({"any": [cmp("=", path("input", "kind"), lit(json!("a"))), {"negate": cmp("<", path("input", "n"), lit(json!(5)))}]});
        assert_eq!(verdict(or.clone(), json!({"kind": "b", "n": 5})), Verdict::Run);
        assert_eq!(verdict(or, json!({"kind": "b", "n": 4})), Verdict::Bypass);
    }

    #[test]
    fn in_list_and_bare_bool_and_null_test() {
        let in_list = json!({"oneOf": {"left": path("input", "tier"), "items": [lit(json!("gold")), lit(json!("silver"))]}});
        assert_eq!(verdict(in_list.clone(), json!({"tier": "silver"})), Verdict::Run);
        assert_eq!(verdict(in_list, json!({"tier": "bronze"})), Verdict::Bypass);
        let flag = json!({"truth": path("input", "flag")});
        assert_eq!(verdict(flag.clone(), json!({"flag": true})), Verdict::Run);
        assert_eq!(verdict(flag, json!({"flag": false})), Verdict::Bypass);
        let null_test = json!({"nullTest": path("input", "note")});
        assert_eq!(verdict(null_test.clone(), json!({"note": null})), Verdict::Run);
        assert_eq!(verdict(null_test, json!({"note": "x"})), Verdict::Bypass);
        let not_null = json!({"negate": {"nullTest": path("input", "note")}});
        assert_eq!(verdict(not_null, json!({"note": "x"})), Verdict::Run);
    }

    #[test]
    fn a_null_value_is_unknown_so_both_a_test_and_its_negation_bypass() {
        let gt = cmp(">", path("input", "n"), lit(json!(5)));
        let not_gt = json!({"negate": gt.clone()});
        assert_eq!(verdict(gt, json!({"n": null})), Verdict::Bypass);
        assert_eq!(verdict(not_gt, json!({"n": null})), Verdict::Bypass, "unknown is never turned into a start");
        // unknown and true is unknown, unknown or true is true (three-valued).
        let and = json!({"all": [cmp(">", path("input", "n"), lit(json!(5))), lit_true()]});
        assert_eq!(verdict(and, json!({"n": null})), Verdict::Bypass);
        let or = json!({"any": [cmp(">", path("input", "n"), lit(json!(5))), json!({"truth": lit(json!(true))})]});
        assert_eq!(verdict(or, json!({"n": null})), Verdict::Run);
    }

    fn lit_true() -> Value {
        json!({"truth": lit(json!(true))})
    }

    #[test]
    fn a_missing_or_mistyped_value_is_a_refusal_not_a_guess() {
        let fact = cmp(">", path("input", "n"), lit(json!(5)));
        assert_eq!(verdict(fact.clone(), json!({})), Verdict::Refuse("WIRE.BAD_VALUE"));
        assert_eq!(verdict(fact.clone(), json!({"n": "seven"})), Verdict::Refuse("WIRE.BAD_VALUE"));
        assert_eq!(verdict(fact, json!({"n": 1.5})), Verdict::Refuse("WIRE.BAD_VALUE"));
        // Evaluation does not short-circuit, so a bad later operand is reported even when an earlier one decides.
        let and = json!({"all": [cmp("=", lit(json!(1)), lit(json!(2))), cmp("=", path("input", "x"), lit(json!(1)))]});
        assert_eq!(verdict(and, json!({})), Verdict::Refuse("WIRE.BAD_VALUE"));
    }

    #[test]
    fn an_unknown_shape_is_not_a_condition() {
        for fact in [
            json!({"xor": []}),
            json!({"all": [lit_true()]}),
            json!({"negate": lit_true(), "extra": 1}),
            json!({"compare": {"op": "~", "left": lit(json!(1)), "right": lit(json!(1))}}),
            json!({"compare": {"op": "=", "left": lit(json!(1))}}),
            json!({"compare": {"op": "=", "left": lit(json!([1])), "right": lit(json!(1))}}),
            json!({"truth": {"path": ["each"]}}),
            json!({"truth": {"path": ["a", "b", "c"]}}),
            json!({"oneOf": {"left": lit(json!(1)), "items": []}}),
            json!({"truth": {"literal": true, "extra": 1}}),
            json!("true"),
            json!(null),
        ] {
            assert!(Cond::from_facts(&fact).is_none(), "{fact} must be refused");
        }
        let mut deep = lit_true();
        for _ in 0..MAX_DEPTH {
            deep = json!({"negate": deep});
        }
        assert!(Cond::from_facts(&deep).is_none(), "depth ceiling");
    }
}
