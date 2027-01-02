//! BIZ-03: declared typed business refusals.
//!
//! `error NAME "message"` declares a refusal; `require condition else NAME` in a transition or an operation says when the
//! server returns it as `WIRE.RULE_REFUSED` with `appCode` and `msg`. The facts carry a top-level `errors` map and a
//! `requires` list on the transition or operation, and both keys exist only when the definition uses the feature, so a
//! definition without it keeps its facts, digest and generated outputs byte for byte.
//!
//! This file is a child module of `sema` so that it can use the analyzer's private scope and hidden-read checks.

use super::*;

/// Mirror of the worker's `ctx.reject` limits (`engine/aip-worker/src/write.rs`): an app code is a stable key a client switches on,
/// and the text is shown to the end user as written. A parity test in the worker crate pins that both sides agree.
pub const MAX_ERROR_NAME_BYTES: usize = 48;
pub const MAX_ERROR_MESSAGE_CHARS: usize = 200;
/// Every `require` is one extra boolean column in the locked statement, so the count is bounded.
pub const MAX_REQUIRES_PER_ITEM: usize = 8;
pub const MAX_ERRORS: usize = 64;

fn invisible_format(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{2028}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{FEFF}' | '\u{E0000}'..='\u{E007F}'
    )
}

pub fn valid_error_name(name: &str) -> bool {
    let mut chars = name.chars();
    name.len() <= MAX_ERROR_NAME_BYTES
        && chars.next().is_some_and(|first| first.is_ascii_uppercase())
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

pub fn valid_error_message(message: &str) -> bool {
    !message.trim().is_empty()
        && message.chars().count() <= MAX_ERROR_MESSAGE_CHARS
        && !message.chars().any(|c| c.is_control() || invisible_format(c))
}

impl<'a> Ctx<'a> {
    /// The top-level `errors` facts. Returns `None` when the definition declares none.
    pub(super) fn error_facts(&mut self) -> Option<Value> {
        let spec = self.spec;
        if spec.errors.is_empty() {
            return None;
        }
        let mut out = Map::new();
        if spec.errors.len() > MAX_ERRORS {
            self.d("DEF.UNSUPPORTED", format!("error 선언은 최대 {MAX_ERRORS}개"), spec.errors[MAX_ERRORS].span);
        }
        for e in &spec.errors {
            if !valid_error_name(&e.name) {
                self.d(
                    "DEF.BAD_VALUE",
                    format!("error 이름 `{}`은 대문자로 시작하는 대문자·숫자·밑줄 {MAX_ERROR_NAME_BYTES}바이트 이하여야 함", e.name),
                    e.span,
                );
            }
            if !valid_error_message(&e.message) {
                self.d(
                    "DEF.BAD_VALUE",
                    format!("error `{}`의 문장은 비어 있지 않고 {MAX_ERROR_MESSAGE_CHARS}자 이하이며 제어·비가시 문자가 없어야 함", e.name),
                    e.span,
                );
            }
            if out.insert(e.name.clone(), json!(e.message)).is_some() {
                self.d("DEF.DUPLICATE", format!("error `{}` 중복 선언", e.name), e.span);
            }
        }
        Some(Value::Object(out))
    }

    /// Checks the `require` items of one transition or operation and returns their facts in declaration order.
    /// `res` is the row resource of a transition (`""` for an operation); `what` names the item in diagnostics.
    pub(super) fn requires_facts(&mut self, requires: &[Require], res: &str, sc: &Scope, what: &str) -> Vec<Value> {
        let mut out = vec![];
        if requires.len() > MAX_REQUIRES_PER_ITEM {
            self.d("DEF.UNSUPPORTED", format!("{what}의 require는 최대 {MAX_REQUIRES_PER_ITEM}개"), requires[MAX_REQUIRES_PER_ITEM].span);
        }
        for q in requires {
            if !self.spec.errors.iter().any(|e| e.name == q.error) {
                self.d(
                    "DEF.UNKNOWN_SYMBOL",
                    format!("{what}의 require가 선언하지 않은 error `{}`를 가리킴. `error {} \"문장\"`을 선언한다", q.error, q.error),
                    q.error_span,
                );
            }
            let cond = self.bool_of(&q.cond, sc);
            let Some(cond) = self.run(cond) else { continue };
            // A typed refusal answers the caller with one bit about the row, exactly like `from`, so it may not read a field whose
            // value the caller is not allowed to see, directly or through a predicate or a reference.
            self.reject_hidden_reads(&cond, res, &format!("{what}의 require"), q.span);
            self.reject_hidden_input_compare(&cond, res, &format!("{what}의 require"), q.span, true);
            out.push(json!({ "cond": cond, "error": q.error }));
        }
        out
    }

    /// `require` is evaluated in the operation admission (`operation read` and `operation job`). The other operation shapes have a
    /// different admission path; refuse instead of silently ignoring the items.
    pub(super) fn operation_requires_supported(&mut self, operation: &Extension) {
        if operation.requires.is_empty() {
            return;
        }
        let shape = if operation.native_keyed.is_some() {
            Some("native keyed")
        } else if operation.kind == "stream" {
            Some("stream")
        } else if operation.workflow.is_some() {
            Some("workflow")
        } else {
            None
        };
        if let Some(shape) = shape {
            self.d(
                "DEF.UNSUPPORTED",
                format!("operation `{}`: require는 worker가 실행하는 operation read/job에만 쓸 수 있음({shape}에는 쓸 수 없음)", operation.name),
                operation.requires[0].span,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_and_message_limits_follow_the_extension_reject_contract() {
        assert!(valid_error_name("NOT_READY"));
        assert!(valid_error_name(&format!("A{}", "B".repeat(47))));
        assert!(!valid_error_name(&format!("A{}", "B".repeat(48))));
        for bad in ["", "not_ready", "1ST", "_X", "NOT-READY", "NOT READY", "NÖT"] {
            assert!(!valid_error_name(bad), "{bad}");
        }
        assert!(valid_error_message("Lot is not ready to ship"));
        assert!(valid_error_message(&"가".repeat(200)));
        assert!(!valid_error_message(&"가".repeat(201)));
        for bad in ["", "   ", "a\nb", "a\u{200b}b", "a\u{202e}b"] {
            assert!(!valid_error_message(bad), "{bad:?}");
        }
    }
}
