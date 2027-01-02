//! Reuse declarations that exist only while the definition is compiled (DEFAULT-02, founder decision Q4, 2027-01-02).
//!
//! Three things live here, and none of them adds a fact, a wire shape or a runtime behaviour:
//!
//! * `budget Name { rows N; depth N; deadline 2s; cost N }` is a named read budget. An `expose read` writes
//!   `budget Name` (optionally `budget Name { rows 50 }`) instead of the four numbers. The override may only make a
//!   limit smaller: a larger `rows`, `depth`, `deadline`, `cost`, `offset` or `windowRows` is `DEF.BUDGET_WIDENS_PRESET`.
//!   Switches (`cursor`, `nullableCursor`, `booleanFilter`) and an `offset` or `windowRows` the preset does not have are
//!   additive, because they only opt a capability in.
//! * `expose apply a, b, c { target id; bulk maxRows 1 }` is the same as three `expose apply` blocks with the same body.
//! * `DEF.ADVISORY_REPEATED_POLICY` reports one compound policy expression written out three times or more.
//!
//! `expand` runs first in `sema::analyze` and returns a `Spec` in which every preset reference has become the inline
//! budget it stands for and every name list has become single entries. Everything after it, so every fact, digest and
//! generated file, sees only the expanded form; a definition that uses none of the syntax is analysed unchanged.
//!
//! Preset names are their own namespace: they are never a fact, so they cannot collide with a resource, a predicate or an
//! operation of the same spelling.

use crate::ast::*;
use crate::diag::Diag;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

pub const BUDGET_WIDENS_PRESET: &str = "DEF.BUDGET_WIDENS_PRESET";
pub const REPEATED_POLICY: &str = "DEF.ADVISORY_REPEATED_POLICY";

/// The same compound expression this many times (or more) is reported.
const REPEATED_POLICY_MIN: usize = 3;
/// How many of the places the advisory names.
const REPEATED_POLICY_LISTED: usize = 6;

pub fn expand(spec: &Spec) -> Result<Cow<'_, Spec>, Vec<Diag>> {
    let uses_reference = spec.resources.iter().any(|r| r.expose_read.as_ref().is_some_and(|e| e.budget_ref.is_some()));
    let uses_list = spec.resources.iter().any(|r| !r.expose_apply_groups.is_empty());
    if spec.budgets.is_empty() && !uses_reference && !uses_list {
        return Ok(Cow::Borrowed(spec));
    }
    let presets = presets_of(spec)?;
    let mut diags = vec![];
    let mut out = spec.clone();
    out.budgets.clear();
    for resource in &mut out.resources {
        if let Some(read) = resource.expose_read.as_mut() {
            if let Some(reference) = read.budget_ref.take() {
                match presets.get(reference.name.as_str()) {
                    Some(preset) => read.budget = Some(apply(preset, &reference, &mut diags)),
                    None => diags.push(Diag::new(
                        "DEF.UNKNOWN_SYMBOL",
                        format!("budget preset `{}` is not declared. Declare it with a top-level `budget` declaration", reference.name),
                        reference.span,
                    )),
                }
            }
        }
        for group in std::mem::take(&mut resource.expose_apply_groups) {
            for (name, span) in &group.transitions {
                let mut single = group.template.clone();
                single.transition = name.clone();
                single.span = *span;
                resource.expose_apply.push(single);
            }
        }
    }
    if diags.is_empty() {
        Ok(Cow::Owned(out))
    } else {
        Err(diags)
    }
}

/// The declared presets by name, or the errors of the declarations. A preset is checked where it is declared, so an
/// unused preset with a wrong value is found too, and a wrong value is reported once instead of at every read.
fn presets_of(spec: &Spec) -> Result<BTreeMap<&str, &Budget>, Vec<Diag>> {
    let mut diags = vec![];
    let mut map: BTreeMap<&str, &Budget> = BTreeMap::new();
    for preset in &spec.budgets {
        if map.insert(&preset.name, &preset.budget).is_some() {
            diags.push(Diag::new("DEF.DUPLICATE", format!("budget preset `{}` is declared twice", preset.name), preset.span));
            continue;
        }
        let b = &preset.budget;
        if b.rows.is_none() || b.depth.is_none() || b.deadline_ms.is_none() || b.cost.is_none() {
            diags.push(Diag::new(
                "DEF.MISSING_ITEM",
                format!("budget preset `{}` needs rows, depth, deadline and cost: a read has no unlimited default", preset.name),
                preset.span,
            ));
        }
        for (key, value) in
            [("rows", b.rows), ("depth", b.depth), ("cost", b.cost), ("deadline", b.deadline_ms.map(|x| x as i64)), ("offset", b.offset)]
        {
            if value.is_some_and(|x| x < 1) {
                diags.push(Diag::new("DEF.BAD_BUDGET", format!("budget preset `{}`: {key} is at least 1", preset.name), preset.span));
            }
        }
        if b.nullable_cursor && !b.cursor {
            diags.push(Diag::new("DEF.BAD_BUDGET", format!("budget preset `{}`: nullableCursor requires cursor", preset.name), preset.span));
        }
    }
    if diags.is_empty() {
        Ok(map)
    } else {
        Err(diags)
    }
}

/// The preset with the keys of the reference written over it. A limit can only get smaller.
fn apply(preset: &Budget, reference: &BudgetRef, diags: &mut Vec<Diag>) -> Budget {
    let over = &reference.overrides;
    let name = reference.name.as_str();
    let span = reference.span;
    let mut narrow = |key: &str, from: Option<i64>, to: Option<i64>| -> Option<i64> {
        match (from, to) {
            (from, None) => from,
            // A limit the preset does not have (`offset`, `windowRows`) is an opt-in, and adding one is not widening.
            (None, to) => to,
            (Some(from), Some(to)) if to > from => {
                diags.push(Diag::new(
                    BUDGET_WIDENS_PRESET,
                    format!("`budget {name} {{ {key} {to} }}` is larger than the preset's `{key} {from}`; an override may only narrow a preset"),
                    span,
                ));
                Some(from)
            }
            (Some(_), Some(to)) => Some(to),
        }
    };
    Budget {
        rows: narrow("rows", preset.rows, over.rows),
        depth: narrow("depth", preset.depth, over.depth),
        deadline_ms: narrow("deadline", preset.deadline_ms.map(|x| x as i64), over.deadline_ms.map(|x| x as i64)).map(|x| x as u64),
        cost: narrow("cost", preset.cost, over.cost),
        offset: narrow("offset", preset.offset, over.offset),
        cursor: preset.cursor || over.cursor,
        nullable_cursor: preset.nullable_cursor || over.nullable_cursor,
        boolean_filter: preset.boolean_filter || over.boolean_filter,
        window_rows: narrow("windowRows", preset.window_rows, over.window_rows),
        span,
    }
}

/// `DEF.ADVISORY_REPEATED_POLICY`: a compound (`and`/`or`) `rows read`, transition `from`/`allow` or `expose create allow`
/// that is written out identically three times or more, in one resource or across resources. The expressions are read
/// from the facts, so the order of `and`/`or` terms and of the two sides of `=` does not matter. A call of a named predicate
/// is already the fix and is not counted, a policy with `exists` is not judged, and a one-term policy is too small to be worth
/// a name. Returns `(anchor, message)` per repeated expression, the anchor being `resource:<first resource>`.
///
/// It is a development advice, reported by the development checks like the other advice that is no exposure notice; the
/// compiler's own advisory list, and with it every existing checked fixture, stays as it was.
pub fn repeated_policy_advice(facts: &Value) -> Vec<(String, String)> {
    let mut sites: Vec<(String, String, String)> = vec![];
    let mut add = |value: &Value, resource: &str, place: String| {
        if let Some(key) = compound_key(value) {
            sites.push((key, format!("resource:{resource}"), place));
        }
    };
    for (name, rf) in facts["resources"].as_object().into_iter().flatten() {
        add(&rf["rowRead"], name, format!("`{name}` rows read"));
        for (transition, tf) in rf["transitions"].as_object().into_iter().flatten() {
            add(&tf["from"], name, format!("`{name}.{transition}` from"));
            add(&tf["allow"], name, format!("`{name}.{transition}` allow"));
        }
        add(&rf["exposeCreate"]["allow"], name, format!("`{name}` expose create allow"));
    }
    let mut order: Vec<&String> = vec![];
    let mut seen = BTreeSet::new();
    for (key, _, _) in &sites {
        if seen.insert(key) {
            order.push(key);
        }
    }
    let mut out = vec![];
    for key in order {
        let group: Vec<&(String, String, String)> = sites.iter().filter(|s| &s.0 == key).collect();
        if group.len() < REPEATED_POLICY_MIN {
            continue;
        }
        let mut places: Vec<&str> = group.iter().take(REPEATED_POLICY_LISTED).map(|s| s.2.as_str()).collect();
        if group.len() > REPEATED_POLICY_LISTED {
            places.push("...");
        }
        out.push((
            group[0].1.clone(),
            format!(
                "the same policy expression is written {} times ({}). Give it a name once with `predicate name(params) = condition` and call it, so a change is made in one place",
                group.len(),
                places.join(", ")
            ),
        ));
    }
    out
}

/// A canonical text of a policy expression when it is worth naming, else `None`.
fn compound_key(v: &Value) -> Option<String> {
    let top = v.as_object()?;
    if !(top.contains_key("and") || top.contains_key("or")) || mentions_exists(v) {
        return None;
    }
    Some(canonical(v).to_string())
}

fn mentions_exists(v: &Value) -> bool {
    match v {
        Value::Object(m) => m.contains_key("exists") || m.values().any(mentions_exists),
        Value::Array(a) => a.iter().any(mentions_exists),
        _ => false,
    }
}

/// `a and b` equals `b and a`, and `x = y` equals `y = x`.
fn canonical(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut out: serde_json::Map<String, Value> = m.iter().map(|(k, x)| (k.clone(), canonical(x))).collect();
            for key in ["and", "or"] {
                if let Some(Value::Array(items)) = out.get_mut(key) {
                    items.sort_by_key(Value::to_string);
                }
            }
            if matches!(out.get("cmp").and_then(Value::as_str), Some("=" | "!=")) && out["l"].to_string() > out["r"].to_string() {
                let (l, r) = (out["l"].clone(), out["r"].clone());
                out.insert("l".into(), r);
                out.insert("r".into(), l);
            }
            Value::Object(out)
        }
        Value::Array(a) => Value::Array(a.iter().map(canonical).collect()),
        other => other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::repeated_policy_advice;
    use crate::{digest, load_str, Form};

    const PRESET: &str = "budget Standard { rows 100; depth 1; deadline 2s; cost 1000 }\n";
    const INLINE: &str = "budget { rows 100; depth 1; deadline 2s; cost 1000 }";

    /// Two unrelated domains, each with a read and three transitions. `{BUDGET}` and `{APPLY}` are the parts under test.
    fn source(declarations: &str, read_budget: &str, apply: &str) -> String {
        format!(
            r#"actor Member
{declarations}resource Member {{ fields {{ id: Id }} rows read when true }}
resource Post {{
  fields {{ id: Id; author: Member; published: Bool; archived: Bool; hidden: Bool }}
  rows read when true
  transition publish {{ from published = false; to published = true; allow author = actor }}
  transition archive {{ from archived = false; to archived = true; allow author = actor }}
  transition restore {{ from archived = true; to archived = false; allow author = actor }}
  {apply}
  expose read {{ select id, published; sort id; {read_budget} }}
}}
resource Lot {{
  fields {{ id: Id; level: Int; shipped: Bool }}
  rows read when true
  expose read {{ select id, level; sort id; budget {{ rows 100; depth 1; deadline 2s; cost 1000 }} }}
}}
"#
        )
    }

    const APPLY_EACH: &str = "expose apply publish { target id; bulk maxRows 1 }\n  expose apply archive { target id; bulk maxRows 1 }\n  expose apply restore { target id; bulk maxRows 1 }";
    const APPLY_LIST: &str = "expose apply publish, archive, restore { target id; bulk maxRows 1 }";

    fn facts(src: &str) -> serde_json::Value {
        load_str(src, Form::A).unwrap_or_else(|d| panic!("{:?}", d.iter().map(|d| format!("{} {}", d.code, d.msg)).collect::<Vec<_>>())).execution
    }

    fn codes(src: &str) -> Vec<&'static str> {
        load_str(src, Form::A).err().expect("the definition must be rejected").iter().map(|d| d.code).collect()
    }

    #[test]
    fn a_preset_reference_is_the_inline_budget() {
        let inline = source("", INLINE, APPLY_EACH);
        let named = source(PRESET, "budget Standard", APPLY_EACH);
        let (a, b) = (facts(&inline), facts(&named));
        assert_eq!(a, b);
        assert_eq!(serde_json::to_string(&a).unwrap(), serde_json::to_string(&b).unwrap());
        assert_eq!(digest(&a), digest(&b));
        assert_eq!(b["resources"]["Post"]["exposeRead"]["budget"]["rows"], 100);
    }

    #[test]
    fn an_override_narrows_and_keeps_the_rest_of_the_preset() {
        let inline = source("", "budget { rows 50; depth 1; deadline 2s; cost 400 }", APPLY_EACH);
        let named = source(PRESET, "budget Standard { rows 50; cost 400 }", APPLY_EACH);
        assert_eq!(facts(&inline), facts(&named));
        // An equal value is not a widening.
        let same = source(PRESET, "budget Standard { rows 100; depth 1; deadline 2s; cost 1000 }", APPLY_EACH);
        assert_eq!(facts(&same), facts(&source(PRESET, "budget Standard", APPLY_EACH)));
    }

    #[test]
    fn switches_and_new_opt_in_limits_are_additive() {
        let inline = source("", "budget { rows 100; depth 1; deadline 2s; cost 1000; offset 200; cursor }", APPLY_EACH);
        let named = source(PRESET, "budget Standard { offset 200; cursor }", APPLY_EACH);
        assert_eq!(facts(&inline), facts(&named));
        // A preset that already has the switch and an offset keeps them, and the offset can narrow.
        let rich = "budget Rich { rows 100; depth 1; deadline 2s; cost 1000; offset 500; cursor }\n";
        let inline = source("", "budget { rows 100; depth 1; deadline 2s; cost 1000; offset 300; cursor }", APPLY_EACH);
        assert_eq!(facts(&inline), facts(&source(rich, "budget Rich { offset 300 }", APPLY_EACH)));
    }

    #[test]
    fn every_limit_refuses_to_widen() {
        let rich = "budget Rich { rows 100; depth 2; deadline 2s; cost 1000; offset 50; windowRows 10 }\n";
        for (key, over) in [("rows", "rows 101"), ("depth", "depth 3"), ("deadline", "deadline 3s"), ("cost", "cost 1001"), ("offset", "offset 51")] {
            let src = source(rich, &format!("budget Rich {{ {over} }}"), APPLY_EACH);
            assert_eq!(codes(&src), ["DEF.BUDGET_WIDENS_PRESET"], "{key}");
        }
        // windowRows is checked by the same rule; the error comes from the preset comparison, before any window checks.
        let src = source(rich, "budget Rich { windowRows 11 }", APPLY_EACH);
        assert_eq!(codes(&src), ["DEF.BUDGET_WIDENS_PRESET"]);
    }

    #[test]
    fn the_widening_message_names_the_key_the_values_and_the_preset() {
        let src = source(PRESET, "budget Standard { rows 500 }", APPLY_EACH);
        let errors = load_str(&src, Form::A).err().expect("rejected");
        assert_eq!(errors.len(), 1);
        assert!(errors[0].msg.contains("rows 500") && errors[0].msg.contains("rows 100") && errors[0].msg.contains("Standard"), "{}", errors[0].msg);
    }

    #[test]
    fn an_unknown_preset_is_an_unknown_symbol() {
        let src = source(PRESET, "budget Standrd", APPLY_EACH);
        assert_eq!(codes(&src), ["DEF.UNKNOWN_SYMBOL"]);
        // The declared spelling close to the typo is offered.
        let help = load_str(&src, Form::A).err().expect("rejected")[0].json()["help"].as_str().unwrap_or_default().to_string();
        assert!(help.contains("did you mean `Standard`?"), "{help}");
        assert_eq!(codes(&source("", "budget Standard", APPLY_EACH)), ["DEF.UNKNOWN_SYMBOL"]);
    }

    #[test]
    fn a_preset_declared_twice_is_a_duplicate() {
        let src = source(&format!("{PRESET}budget Standard {{ rows 10; depth 1; deadline 1s; cost 10 }}\n"), "budget Standard", APPLY_EACH);
        assert_eq!(codes(&src), ["DEF.DUPLICATE"]);
    }

    #[test]
    fn a_preset_is_checked_where_it_is_declared() {
        assert_eq!(codes(&source("budget Half { rows 10; depth 1 }\n", INLINE, APPLY_EACH)), ["DEF.MISSING_ITEM"]);
        assert_eq!(codes(&source("budget Zero { rows 0; depth 1; deadline 1s; cost 1 }\n", INLINE, APPLY_EACH)), ["DEF.BAD_BUDGET"]);
        assert_eq!(codes(&source("budget Bad { rows 1; depth 1; deadline 1s; cost 1; nullableCursor }\n", INLINE, APPLY_EACH)), ["DEF.BAD_BUDGET"]);
    }

    #[test]
    fn a_read_cannot_write_both_an_inline_budget_and_a_preset() {
        let src = source(PRESET, "budget Standard; budget { rows 1; depth 1; deadline 1s; cost 1 }", APPLY_EACH);
        assert_eq!(codes(&src), ["DEF.DUPLICATE"]);
    }

    #[test]
    fn preset_names_are_their_own_namespace() {
        // A resource called `Standard` keeps working next to a preset of that name.
        let src = format!("{}resource Standard {{ fields {{ id: Id }} rows read when true }}\n", source(PRESET, "budget Standard", APPLY_EACH));
        assert!(load_str(&src, Form::A).is_ok());
    }

    #[test]
    fn an_unused_preset_changes_nothing() {
        assert_eq!(facts(&source(PRESET, INLINE, APPLY_EACH)), facts(&source("", INLINE, APPLY_EACH)));
    }

    #[test]
    fn a_name_list_is_the_repeated_single_entries() {
        let (each, list) = (facts(&source("", INLINE, APPLY_EACH)), facts(&source("", INLINE, APPLY_LIST)));
        assert_eq!(each, list);
        assert_eq!(digest(&each), digest(&list));
        assert_eq!(list["resources"]["Post"]["exposeApply"]["restore"]["bulkMaxRows"], 1);
    }

    #[test]
    fn a_name_list_carries_every_key_of_the_block() {
        let each = "expose apply publish { target id; bulk maxRows 5; sameScope author; internal }\n  expose apply archive { target id; bulk maxRows 5; sameScope author; internal }";
        let list = "expose apply publish, archive { target id; bulk maxRows 5; sameScope author; internal }";
        assert_eq!(facts(&source("", INLINE, each)), facts(&source("", INLINE, list)));
    }

    #[test]
    fn a_name_list_with_an_unknown_transition_is_refused() {
        let src = source("", INLINE, "expose apply publish, publsh { target id; bulk maxRows 1 }");
        assert_eq!(codes(&src), ["DEF.UNKNOWN_SYMBOL"]);
    }

    #[test]
    fn a_name_list_with_a_repeated_name_is_refused() {
        let src = source("", INLINE, "expose apply publish, archive, publish { target id; bulk maxRows 1 }");
        assert_eq!(codes(&src), ["DEF.DUPLICATE"]);
        // A list and a single entry for the same transition are the same mistake.
        let src =
            source("", INLINE, "expose apply publish, archive { target id; bulk maxRows 1 }\n  expose apply archive { target id; bulk maxRows 1 }");
        assert_eq!(codes(&src), ["DEF.DUPLICATE"]);
    }

    #[test]
    fn a_name_list_keeps_the_block_requirements() {
        assert_eq!(codes(&source("", INLINE, "expose apply publish, archive { target id }")), ["DEF.MISSING_ITEM", "DEF.MISSING_ITEM"]);
    }

    fn repeated(count: usize) -> String {
        let names = ["close", "ban", "mute", "hold"];
        let transitions: String = names[..count]
            .iter()
            .map(|n| format!("  transition {n} {{ from active = true and banned = false; to active = false; allow true }}\n"))
            .collect();
        format!("actor Member\nresource Member {{\n  fields {{ id: Id; active: Bool; banned: Bool }}\n  rows read when true\n{transitions}}}\n")
    }

    fn advisories(src: &str) -> Vec<(String, String)> {
        repeated_policy_advice(&facts(src))
    }

    #[test]
    fn three_identical_compound_policies_are_advised_and_two_are_not() {
        assert!(advisories(&repeated(2)).is_empty());
        let found = advisories(&repeated(3));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, "resource:Member");
        assert!(found[0].1.contains("3 times"), "{}", found[0].1);
        assert!(advisories(&repeated(4))[0].1.contains("4 times"));
    }

    #[test]
    fn term_order_and_equality_sides_do_not_hide_a_repeat() {
        let src = repeated(3).replacen("from active = true and banned = false", "from banned = false and true = active", 1);
        let src = src.replacen("from active = true and banned = false", "from false = banned and active = true", 1);
        assert_eq!(advisories(&src).len(), 1, "{:?}", advisories(&src));
    }

    #[test]
    fn a_predicate_call_is_the_fix_and_is_not_counted() {
        let src = repeated(3)
            .replace("active = true and banned = false", "live(active, banned)")
            .replace("actor Member\n", "actor Member\npredicate live(active: Bool, banned: Bool) = active = true and banned = false\n");
        assert!(advisories(&src).is_empty(), "{:?}", advisories(&src));
    }

    #[test]
    fn single_terms_and_exists_are_not_judged() {
        let single = repeated(3).replace("active = true and banned = false", "active = true");
        assert!(advisories(&single).is_empty());
        let exists = repeated(3).replace("active = true and banned = false", "active = true and not exists Member where banned = true");
        assert!(advisories(&exists).is_empty(), "{:?}", advisories(&exists));
    }

    #[test]
    fn the_compiler_itself_stays_silent() {
        // The advice belongs to the development checks, so an existing checked definition keeps its advisory list.
        let checked = load_str(&repeated(4), Form::A).expect("a repeated policy is accepted");
        assert!(checked.advisories.is_empty(), "{:?}", checked.advisories);
    }

    #[test]
    fn a_repeat_across_resources_and_kinds_is_counted_together() {
        let src = r#"actor Member
resource Member { fields { id: Id; org: Member; open: Bool } rows read when open = true and org = actor.org
  transition close { from open = true and org = actor.org; to open = false; allow true }
  expose create { allow open = true and org = actor.org; fields org, open }
}
resource Note { fields { id: Id; org: Member; open: Bool } rows read when true }
"#;
        let found = advisories(src);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].1.contains("3 times") && found[0].1.contains("rows read") && found[0].1.contains("expose create"), "{}", found[0].1);
    }
}
