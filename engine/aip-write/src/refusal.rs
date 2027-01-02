//! BIZ-03 on the write side: the `require cond else NAME` items of a transition.
//!
//! Every requirement becomes one more boolean column of the locked judgment statement, so it sees exactly the row that `from` sees,
//! under the same lock and clock. The Rust side reads them only after the row passed `allow` and `from`, in declaration order, and
//! the first false one is the refusal: `WIRE.RULE_REFUSED` with the declared `appCode` and `msg`. A caller who fails `allow`
//! never reaches here, so the typed error cannot be used to probe a row the caller may not touch. A transition without `require`
//! produces no extra column and no extra branch: its statement text is byte-identical to before.

use serde_json::{json, Value};
use spike_v1_fixture::sema::refusal::{valid_error_message, valid_error_name};
use spike_v2_read::plan::Reject;
use spike_v2_read::sqlgen::{Ctx, Env};

pub const CODE: &str = "WIRE.RULE_REFUSED";
/// Position of the first `require` column: after `id, allow, from, done, scope`.
pub const FIRST_COLUMN: usize = 5;

/// The business text of a refusal rides in `Reject::msg` as `[APPCODE] text`, the same tag an extension rejection uses, so every layer
/// that already carries a `Reject` carries it without a new field.
pub fn tagged(app_code: &str, message: &str) -> String {
    format!("[{app_code}] {message}")
}

/// Splits a message made by [`tagged`]. Both parts must pass the declaration limits, so nothing but a declared refusal comes out.
pub fn untag(msg: &str) -> Option<(&str, &str)> {
    let rest = msg.strip_prefix('[')?;
    let (code, text) = rest.split_once("] ")?;
    (valid_error_name(code) && valid_error_message(text)).then_some((code, text))
}

/// The response body of a refused call, or `None` when `error` is not a declared refusal. A malformed message (it cannot come from a
/// compiled definition) fails closed to the plain state error.
pub fn wire_failure(error: &Reject) -> Option<Value> {
    if error.code != CODE {
        return None;
    }
    Some(match untag(&error.msg) {
        Some((app_code, message)) => json!({"ok": false, "code": CODE, "appCode": app_code, "msg": message}),
        None => json!({"ok": false, "code": "WIRE.INVALID_STATE", "msg": "업무 조건을 만족하지 않음"}),
    })
}

/// `, (COALESCE((cond), false)) ...` for every requirement of the transition, or an empty string.
pub fn columns(cx: &mut Ctx, transition: &Value, env: &Env) -> Result<String, Reject> {
    let mut out = String::new();
    for requirement in transition["requires"].as_array().into_iter().flatten() {
        let cond = cx.cond(&requirement["cond"], env).map_err(|e| Reject { code: "WIRE.INTERNAL", msg: e })?;
        out.push_str(&format!(", COALESCE(({cond}), false)"));
    }
    Ok(out)
}

/// The refusal of the first false requirement among the columns a judged row carries, or `None` when all hold (or there are none).
pub fn first_refusal(facts: &Value, transition: &Value, flag: impl Fn(usize) -> Option<bool>) -> Option<Reject> {
    for (i, requirement) in transition["requires"].as_array().into_iter().flatten().enumerate() {
        if flag(i) == Some(true) {
            continue;
        }
        return Some(declared(facts, requirement["error"].as_str().unwrap_or("")));
    }
    None
}

/// The refusal of a declared error. An unknown or malformed declaration (impossible after compilation) stays a state error.
pub fn declared(facts: &Value, name: &str) -> Reject {
    match facts["errors"][name].as_str() {
        Some(message) if valid_error_name(name) && valid_error_message(message) => Reject { code: CODE, msg: tagged(name, message) },
        _ => Reject { code: "WIRE.INVALID_STATE", msg: "업무 조건을 만족하지 않음".into() },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Value {
        json!({"errors":{"NRD":"Lot is not ready to ship"}})
    }

    #[test]
    fn first_false_requirement_wins_in_declaration_order() {
        let transition = json!({"requires":[{"error":"NRD"},{"error":"OTH"}]});
        assert!(first_refusal(&facts(), &transition, |_| Some(true)).is_none());
        let refused = first_refusal(&facts(), &transition, |i| Some(i != 0)).expect("first refused");
        assert_eq!(wire_failure(&refused), Some(json!({"ok":false,"code":"WIRE.RULE_REFUSED","appCode":"NRD","msg":"Lot is not ready to ship"})));
        // NULL is not true: a requirement on an unknown value refuses, like `from`.
        assert!(first_refusal(&facts(), &transition, |_| None).is_some());
        assert!(first_refusal(&facts(), &json!({}), |_| Some(false)).is_none());
    }

    #[test]
    fn an_undeclared_or_malformed_error_fails_closed_to_invalid_state() {
        assert_eq!(declared(&facts(), "MIS").code, "WIRE.INVALID_STATE");
        assert_eq!(declared(&json!({"errors":{"bad":"x"}}), "bad").code, "WIRE.INVALID_STATE");
        assert_eq!(declared(&json!({"errors":{"A":"line\nbreak"}}), "A").code, "WIRE.INVALID_STATE");
        let forged = Reject { code: CODE, msg: "[lowercase] text".into() };
        assert_eq!(wire_failure(&forged).unwrap()["code"], "WIRE.INVALID_STATE");
        assert!(wire_failure(&Reject { code: "WIRE.FORBIDDEN", msg: tagged("A", "b") }).is_none());
    }
}
