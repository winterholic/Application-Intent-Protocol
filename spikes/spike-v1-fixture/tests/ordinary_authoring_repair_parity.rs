//! LANG/DEFAULT/AI: two ordinary partial-change/compose domains across all
//! five current authoring surfaces. No runtime/DB/worker execution claim.
use serde_json::json;
use spike_v1_fixture::{load_str, Form};

#[path = "common/ordinary_authoring_domains.rs"]
mod ordinary_authoring_domains;
use ordinary_authoring_domains::{canonical, domains, surfaces};

fn is_host(form: Form) -> bool {
    matches!(form, Form::HTs | Form::HPy)
}

#[test]
fn ordinary_partial_changes_and_compose_facts_match_with_explicit_h_defaults() {
    for domain in domains() {
        let original = canonical(&domain, domain.text, &domain.host);
        let mut explicit = domain.host.clone();
        let r = &mut explicit["resources"][domain.resource];
        r["exposeApply"][domain.edit]["internal"] = json!(false);
        r["exposeApply"][domain.terminal]["internal"] = json!(false);
        r["transitions"][domain.terminal]["input"] = json!({});
        r["transitions"][domain.terminal]["expect"] = json!([]);
        r["transitions"][domain.terminal]["patch"] = json!([]);
        r["transitions"][domain.terminal]["delete"] = json!(false);
        assert_eq!(canonical(&domain, domain.text, &explicit), original, "{}", domain.resource);
        let facts = &original["resources"][domain.resource];
        assert!(facts["transitions"][domain.edit].is_object());
        assert!(facts["exposeCompose"].is_object());
    }
}

#[test]
fn missing_guards_and_action_are_repaired_in_one_diagnostic_across_five_surfaces() {
    for domain in domains() {
        let original = canonical(&domain, domain.text, &domain.host);
        for (missing, replacement, remove) in
            [("all", "", vec!["from", "allow", "patch", "expect", "to"]), ("allow", "allow owner = actor; ", vec!["allow"])]
        {
            let edited = if missing == "all" {
                domain.text.replacen(domain.edit_body, replacement, 1)
            } else {
                let body = domain.edit_body.replacen(replacement, "", 1);
                domain.text.replacen(domain.edit_body, &body, 1)
            };
            assert_ne!(edited, domain.text);
            let mut host = domain.host.clone();
            let transition = host["resources"][domain.resource]["transitions"][domain.edit].as_object_mut().unwrap();
            for key in remove {
                transition.remove(key);
            }
            let mut expected = None;
            for (form, src) in surfaces(&edited, &host) {
                let errors = load_str(&src, form).err().expect("required transition items are never defaulted");
                assert_eq!(errors.len(), 1, "{} {form:?}: {errors:?}", domain.resource);
                let d = &errors[0];
                assert_eq!(d.code, "DEF.MISSING_ITEM");
                assert!(d.msg.contains(&format!("`{}`", domain.edit)), "{}", d.msg);
                assert!(d.msg.contains("`allow`(필수)"), "{}", d.msg);
                if missing == "all" {
                    assert!(d.msg.contains("`from`(필수") && d.msg.contains("`to`, `patch`, `delete` 중 하나"), "{}", d.msg);
                } else {
                    assert!(!d.msg.contains("`from`(필수") && !d.msg.contains("`to`, `patch`, `delete` 중 하나"), "{}", d.msg);
                }
                if is_host(form) {
                    assert!(d.help().unwrap_or("").contains("from: \"true\""), "{d:?}");
                }
                if let Some(message) = &expected {
                    assert_eq!(&d.msg, message, "{form:?}");
                } else {
                    expected = Some(d.msg.clone());
                }
            }
            assert_eq!(canonical(&domain, domain.text, &domain.host), original);
        }
    }
}

#[test]
fn partial_change_and_compose_typos_name_the_actual_accepted_surface_keys() {
    for domain in domains() {
        let original = canonical(&domain, domain.text, &domain.host);
        for (good, bad, compose) in [("patch", "pacth", false), ("transitions", "transitons", true)] {
            let edited = domain.text.replacen(&format!("{good} "), &format!("{bad} "), 1);
            let mut host = domain.host.clone();
            let r = &mut host["resources"][domain.resource];
            let block = if compose { &mut r["exposeCompose"] } else { &mut r["transitions"][domain.edit] };
            let object = block.as_object_mut().unwrap();
            let value = object.remove(good).expect("actual declared key");
            object.insert(bad.to_string(), value);
            for (form, src) in surfaces(&edited, &host) {
                let errors = load_str(&src, form).err().expect("typos do not add new syntax");
                assert_eq!(errors.len(), 1, "{form:?}: {errors:?}");
                let d = &errors[0];
                assert_eq!(d.code, if is_host(form) { "DEF.UNKNOWN_KEY" } else { "DEF.PARSE_UNKNOWN_KEY" });
                let block = if compose && is_host(form) {
                    "exposeCompose"
                } else if compose {
                    "expose compose"
                } else {
                    "transition"
                };
                let help = d.help().unwrap_or("");
                assert!(help.contains(&format!("`{block}` accepts:")) && help.contains(good), "{form:?}: {help}");
            }
            assert_eq!(canonical(&domain, domain.text, &domain.host), original);
        }
    }
}
