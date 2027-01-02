//! BIZ-01 (design D-C, effect half): `when` on every transition effect kind, with the transition's declared `input` visible.
//!
//! ```aip
//! transition settle {
//!   input { qty: Int(1..100) }
//!   from state = OPEN; to state = DONE; allow owner = actor
//!   create Receipt when input.qty >= 10 { order = this.id; qty = input.qty }
//!   update Stock   when input.qty <  10 where id = this.stock { low = low + 1 }
//!   delete Hold    when this.rush = false where order = this.id
//!   notify owner "settled" when input.qty >= 10
//! }
//! ```
//!
//! A guard is a Bool condition over the transition row's pre-transition state and the validated declared `input`. A false guard skips only
//! that effect; `allow`, budgets, limits and the rollback on a later failure are unchanged. The facts carry `"when"` on the effect object
//! only when the definition wrote one, so a definition without the feature keeps its facts, digest and generated outputs byte for byte.
//! Comparing a caller `input` value with a field that has a read policy stays refused (`reject_hidden_input_compare`), because the
//! outcome of an effect is observable and would let the caller bisect the hidden value. An undeclared `input.x` is an unknown-field error.
//!
//! This file is a child module of `sema` so that it can use the analyzer's private scope and hidden-read checks.

use super::*;

/// The `when` of any effect kind with the span that owns it (policy expansion budget).
pub(super) fn guard_of(effect: &Effect) -> Option<(&Expr, Span)> {
    match effect {
        Effect::Create { when, span, .. }
        | Effect::Update { when, span, .. }
        | Effect::Delete { when, span, .. }
        | Effect::Notify { when, span, .. } => when.as_ref().map(|condition| (condition, *span)),
    }
}

impl<'a> Ctx<'a> {
    /// Compile the optional `when` of one effect. `tsc` is the transition scope, so the declared `input` is readable.
    /// `what` names the effect in diagnostics, for example ``create `Receipt` ``.
    pub(super) fn effect_guard(&mut self, r: &Resource, what: &str, when: &Option<Expr>, tsc: &Scope, span: Span) -> Option<Value> {
        let condition = when.as_ref()?;
        let scope = Scope { conditional_effect_guard: true, ..tsc.clone() };
        let guard = self.run(self.bool_of(condition, &scope))?;
        self.reject_hidden_input_compare(&guard, &r.name, &format!("{what} 효과의 when"), span, false);
        Some(guard)
    }
}

#[cfg(test)]
mod tests {
    use crate::{load_str, Form};

    const SOURCE: &str = r#"resource Member { fields { id: Id } }
actor Member
resource Stock { fields { id: Id; low: Int(0..1000) } rows read when true }
resource Receipt { fields { id: Id; order: Order; qty: Int(1..100) } rows read when true }
resource Hold { fields { id: Id; order: Order } rows read when true }
resource Order {
  fields { id: Id; owner: Member; stock: Stock; rush: Bool; done: Bool; risk: Int }
  rows read when true
  field risk read when owner = actor
  transition settle {
    input { qty: Int(1..100) }
    from done = false
    allow owner = actor
    to done = true
    create Receipt when input.qty >= 10 { order = this.id; qty = input.qty }
    update Stock when input.qty < 10 where id = this.stock { low = low + 1 }
    delete Hold when this.rush = false where order = this.id
    notify owner "settled" when input.qty >= 10
  }
  expose apply settle { target id; bulk maxRows 1 }
}
"#;

    fn codes(source: &str) -> Vec<String> {
        load_str(source, Form::A).err().expect("definition must be refused").into_iter().map(|d| d.code.to_string()).collect()
    }

    #[test]
    fn declared_input_is_readable_in_the_when_of_every_effect_kind() {
        let out = load_str(SOURCE, Form::A).expect("input in effect guards is accepted");
        let effects = &out.execution["resources"]["Order"]["transitions"]["settle"]["effects"];
        assert_eq!(effects.as_array().unwrap().len(), 4);
        for (index, root) in [(0, "input.qty"), (1, "input.qty")] {
            let text = effects[index]["when"].to_string();
            assert!(text.contains(root), "{text}");
        }
        assert!(effects[2]["when"].to_string().contains("rush"), "delete guard reads the row");
        assert!(effects[3]["when"].to_string().contains("input.qty"));
        assert!(effects[3].get("notify").is_some());
    }

    #[test]
    fn a_definition_without_when_keeps_its_facts_unchanged() {
        let plain = SOURCE
            .replace(" when input.qty >= 10 {", " {")
            .replace(" when input.qty < 10 where", " where")
            .replace(" when this.rush = false where", " where")
            .replace(" when input.qty >= 10\n", "\n");
        let out = load_str(&plain, Form::A).expect("plain effects");
        for effect in out.execution["resources"]["Order"]["transitions"]["settle"]["effects"].as_array().unwrap() {
            assert!(effect.get("when").is_none(), "the key exists only when the definition wrote a guard: {effect}");
        }
    }

    #[test]
    fn undeclared_input_in_an_effect_guard_is_still_refused() {
        for kind in ["create", "update", "delete", "notify"] {
            let source = match kind {
                "create" => SOURCE.replace("create Receipt when input.qty >= 10", "create Receipt when input.missing >= 10"),
                "update" => SOURCE.replace("update Stock when input.qty < 10", "update Stock when input.missing < 10"),
                "delete" => SOURCE.replace("delete Hold when this.rush = false", "delete Hold when input.missing = 1"),
                _ => SOURCE.replace("notify owner \"settled\" when input.qty >= 10", "notify owner \"settled\" when input.missing >= 10"),
            };
            let errors = load_str(&source, Form::A).err().unwrap_or_else(|| panic!("{kind}: undeclared input accepted"));
            let error = errors.iter().find(|e| e.code == "DEF.UNKNOWN_FIELD").unwrap_or_else(|| panic!("{kind}: {errors:?}"));
            assert!(error.msg.contains("input에 `missing` 없음"), "{kind}: {}", error.msg);
            let help = error.help().expect("explains where the input must be declared");
            assert!(help.contains("can read only the inputs its transition declares"));
        }
        // A transition that declares no input at all cannot read one in a guard either.
        let none = SOURCE
            .replace("    input { qty: Int(1..100) }\n", "")
            .replace("create Receipt when input.qty >= 10 { order = this.id; qty = input.qty }", "");
        assert!(codes(&none).contains(&"DEF.UNKNOWN_FIELD".to_string()));
    }

    #[test]
    fn a_caller_input_cannot_be_compared_with_a_hidden_field_in_any_effect_guard() {
        for (from, to) in [
            ("create Receipt when input.qty >= 10", "create Receipt when this.risk >= input.qty"),
            ("update Stock when input.qty < 10", "update Stock when input.qty < this.risk"),
            ("delete Hold when this.rush = false", "delete Hold when this.risk = input.qty"),
            ("notify owner \"settled\" when input.qty >= 10", "notify owner \"settled\" when input.qty >= this.risk"),
        ] {
            let got = codes(&SOURCE.replace(from, to));
            assert!(got.contains(&"DEF.POLICY_FIELD_NOT_USABLE_IN_TRANSITION".to_string()), "{from}: {got:?}");
        }
        // A server constant against the hidden field is one bit and stays allowed, as does the input alone.
        let constant = SOURCE.replace("delete Hold when this.rush = false", "delete Hold when this.risk >= 3");
        assert!(load_str(&constant, Form::A).is_ok());
    }

    #[test]
    fn a_non_bool_guard_is_a_type_error() {
        let got = codes(&SOURCE.replace("create Receipt when input.qty >= 10", "create Receipt when input.qty"));
        assert!(got.contains(&"DEF.TYPE_MISMATCH".to_string()), "{got:?}");
    }

    #[test]
    fn the_five_authoring_forms_give_identical_execution_facts() {
        let expected = load_str(SOURCE, Form::A).unwrap();
        let host = r#"{"actor":"Member","resources":{
          "Member":{"fields":{"id":"Id"}},
          "Stock":{"fields":{"id":"Id","low":"Int(0..1000)"},"rows":"true"},
          "Receipt":{"fields":{"id":"Id","order":"Order","qty":"Int(1..100)"},"rows":"true"},
          "Hold":{"fields":{"id":"Id","order":"Order"},"rows":"true"},
          "Order":{"fields":{"id":"Id","owner":"Member","stock":"Stock","rush":"Bool","done":"Bool","risk":"Int"},"rows":"true",
            "fieldRead":{"risk":"owner = actor"},
            "transitions":{"settle":{"input":{"qty":"Int(1..100)"},"from":"done = false","allow":"owner = actor","to":"done = true",
              "effects":[
                {"create":"Receipt","when":"input.qty >= 10","values":{"order":"this.id","qty":"input.qty"}},
                {"update":"Stock","when":"input.qty < 10","where":{"id":"this.stock"},"values":{"low":"low + 1"}},
                {"delete":"Hold","when":"this.rush = false","where":{"order":"this.id"}},
                {"notify":"owner","topic":"settled","when":"input.qty >= 10"}]}},
            "exposeApply":{"settle":{"target":["id"],"bulkMaxRows":1}}}}}"#;
        for (form, source) in [
            (Form::ETs, format!("import {{ aip }} from \"@aip/define\";\nexport const app = aip`\n{SOURCE}`;")),
            (Form::EPy, format!("from aip.define import aip\ndefinition = aip(\"\"\"\n{SOURCE}\"\"\")")),
            (Form::HTs, format!("import {{ define }} from \"@aip/define\";\nexport const app = define({host});")),
            (Form::HPy, format!("from aip.define import define\ndefinition = define({host})")),
        ] {
            let got = load_str(&source, form).unwrap_or_else(|e| panic!("{form:?}: {e:?}"));
            assert_eq!(got.execution, expected.execution, "{form:?}");
        }
    }

    #[test]
    fn a_guard_on_an_absence_reading_condition_marks_the_transition_serializable() {
        let source = format!("predicate holdFree(o: Order) = not exists Hold where order = o\n{SOURCE}")
            .replace("create Receipt when input.qty >= 10", "create Receipt when holdFree(this) and input.qty >= 10");
        let out = load_str(&source, Form::A).expect("absence guard");
        assert_eq!(out.execution["resources"]["Order"]["transitions"]["settle"]["isolation"], "serializable");
        let ordinary = load_str(SOURCE, Form::A).unwrap();
        assert!(ordinary.execution["resources"]["Order"]["transitions"]["settle"].get("isolation").is_none());
    }

    #[test]
    fn the_unrelated_missing_input_diagnostic_keeps_its_plain_scope() {
        let source = SOURCE.replace("from done = false", "from done = false and this.risk >= input.missing");
        let errors = load_str(&source, Form::A).err().expect("unknown input remains rejected");
        let error = errors.iter().find(|error| error.code == "DEF.UNKNOWN_FIELD" && error.msg.contains("missing")).unwrap();
        assert!(!error.help().unwrap_or_default().contains("effect"));
    }
}
