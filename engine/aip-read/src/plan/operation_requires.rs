//! BIZ-03: the `require ... else NAME` items of an `operation read|job`, as one separate SQL plan.
//!
//! They are evaluated only after the operation's `allow` plan said yes, at admission (a synchronous invoke, a job enqueue). A caller
//! who fails `allow` never reaches this plan, so a typed refusal cannot leak to an unauthorized caller. The plan is separate from
//! `plan_operation_authorization_*`: that one returns exactly one boolean column that every dialect reads positionally.
use super::{bind_scalar_input, input_descriptors, internal, rej, Caller, Plan, Reject};
use crate::sqlgen::{Ctx, Dialect, Env};
use serde_json::{json, Value};

/// The plan and the declared error name of each requirement column, in declaration order; `None` when nothing is declared.
pub struct Requirements {
    pub plan: Plan,
    pub errors: Vec<String>,
}

pub fn plan_operation_requirements(
    facts: &Value,
    name: &str,
    input: &Value,
    caller: &Caller,
    wire: crate::id_wire::IdWire,
) -> Result<Option<Requirements>, Reject> {
    plan_operation_requirements_in(Dialect::Postgres, facts, name, input, caller, wire)
}

pub fn plan_operation_requirements_in(
    dialect: Dialect,
    facts: &Value,
    name: &str,
    input: &Value,
    caller: &Caller,
    wire: crate::id_wire::IdWire,
) -> Result<Option<Requirements>, Reject> {
    plan_operation_requirements_for(dialect, facts, &facts["operations"][name], input, caller, wire)
}

pub fn plan_operation_requirements_for(
    dialect: Dialect,
    facts: &Value,
    operation: &Value,
    input: &Value,
    caller: &Caller,
    wire: crate::id_wire::IdWire,
) -> Result<Option<Requirements>, Reject> {
    let Some(requires) = operation["requires"].as_array().filter(|r| !r.is_empty()) else {
        return Ok(None);
    };
    let declared = operation["input"].as_array().ok_or(Reject { code: "WIRE.NOT_EXPOSED", msg: "operation 계약 없음".into() })?;
    let descriptors = input_descriptors(declared)?;
    let given = input.as_object().ok_or(Reject { code: "WIRE.BAD_VALUE", msg: "operation 입력은 객체".into() })?;
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now).with_dialect(dialect);
    let mut env = Env::default();
    for key in given.keys() {
        if !declared.iter().any(|field| field[0] == *key) {
            return rej("WIRE.BAD_VALUE", "operation에 선언되지 않은 입력");
        }
    }
    for (name, ty, field) in descriptors {
        let value = given.get(name).ok_or(Reject { code: "WIRE.BAD_VALUE", msg: "operation 입력 누락".into() })?;
        if ty.starts_with("List<") || ty.starts_with("Record<") {
            continue;
        }
        crate::scalar::validate_range(field, value, "WIRE.BAD_VALUE")?;
        let handle = bind_scalar_input(&mut cx, facts, name, ty, value, wire)?;
        env.input.insert(name.to_string(), handle);
    }
    let mut columns = Vec::with_capacity(requires.len());
    let mut errors = Vec::with_capacity(requires.len());
    for require in requires {
        let cond = cx.cond(&require["cond"], &env).map_err(internal)?;
        // NULL refuses: a requirement that cannot be shown true is not met (same as `from`).
        columns.push(format!("COALESCE(({cond}),false)"));
        errors.push(require["error"].as_str().ok_or_else(|| internal("require without error".into()))?.to_string());
    }
    let bindings = if dialect.is_mysql() {
        String::new()
    } else {
        (1..=cx.params.values.len()).map(|n| format!("${n}::text AS p{n}")).collect::<Vec<_>>().join(",")
    };
    let source = if bindings.is_empty() { String::new() } else { format!(" FROM (SELECT {bindings}) _aip_input") };
    let sql = format!("SELECT {}{source}", columns.join(", "));
    let (sql, params) = cx.params.finish_checked(sql)?;
    let plan = Plan {
        deps: super::deps_of_in(dialect, facts, &sql),
        sql,
        params,
        deadline_ms: 2000,
        output_type: json!({}),
        cost: 1,
        null_is_denied: false,
    };
    Ok(Some(Requirements { plan, errors }))
}

impl Requirements {
    /// The declared error name of the first requirement that is not true; `flags(i)` is the value of column `i`.
    pub fn first_failed(&self, flags: impl Fn(usize) -> Option<bool>) -> Option<&str> {
        self.errors.iter().enumerate().find(|(i, _)| flags(*i) != Some(true)).map(|(_, error)| error.as_str())
    }
}
