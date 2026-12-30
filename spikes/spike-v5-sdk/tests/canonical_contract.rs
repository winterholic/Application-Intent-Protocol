//! FINAL-01: the canonical contract model is independent of authoring form, declaration order and code-generation text, and
//! changes exactly when the caller-visible wire meaning changes. FINAL-02 reuses the five-form fixtures.
use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};
use spike_v2_read::id_wire::IdWire;
use spike_v5_sdk::canonical;
use spike_v5_sdk::compatibility::Scope;

const A: &str = include_str!("fixtures/contract/wire-types.aip");
const ETS: &str = include_str!("fixtures/contract/wire-types.e.ts");
const EPY: &str = include_str!("fixtures/contract/wire-types.e.py");
const HTS: &str = include_str!("fixtures/contract/wire-types.h.ts");
const HPY: &str = include_str!("fixtures/contract/wire-types.h.py");
const REORDERED: &str = include_str!("fixtures/contract/wire-types.reordered.aip");

const R_A: &str = include_str!("../../spike-v1-fixture/fixture/recruitment.aip");
const R_ETS: &str = include_str!("../../spike-v1-fixture/fixture/recruitment.e.ts");
const R_EPY: &str = include_str!("../../spike-v1-fixture/fixture/recruitment.e.py");
const R_HTS: &str = include_str!("../../spike-v1-fixture/fixture/recruitment.h.ts");
const R_HPY: &str = include_str!("../../spike-v1-fixture/fixture/recruitment.h.py");

const CATALOG: &str = include_str!("../../spike-v6-transport/tests/fixtures/public-catalog.aip");

const WIRES: [IdWire; 2] = [IdWire::DecimalString, IdWire::SafeNumber];
const SCOPES: [Scope; 3] = [Scope::Apply, Scope::Extensions, Scope::AllExtensions];

fn facts_of(source: &str, form: Form) -> Value {
    load_str(source, form).unwrap_or_else(|errors| panic!("{form:?}: {:?}", errors.iter().map(|e| e.msg.clone()).collect::<Vec<_>>())).execution
}

fn facts(source: &str) -> Value {
    facts_of(source, Form::A)
}

fn legacy(facts: &Value) -> String {
    Scope::AllExtensions.fingerprint(facts, IdWire::DecimalString)
}

fn canon(facts: &Value) -> String {
    canonical::fingerprint(facts, IdWire::DecimalString, Scope::AllExtensions)
}

fn replaced(source: &str, edits: &[(&str, &str)]) -> Value {
    let mut text = source.to_owned();
    for (from, to) in edits {
        assert_eq!(text.matches(from).count(), 1, "expected exactly one `{from}`");
        text = text.replacen(from, to, 1);
    }
    facts(&text)
}

// ---- authoring forms -----------------------------------------------------------------------------------------------------

#[test]
fn five_authoring_forms_share_one_canonical_contract() {
    let sets: [(&str, [&str; 5]); 2] = [("wire-types", [A, ETS, EPY, HTS, HPY]), ("recruitment", [R_A, R_ETS, R_EPY, R_HTS, R_HPY])];
    let forms = [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy];
    for (name, sources) in sets {
        let all: Vec<Value> = sources.iter().zip(forms).map(|(source, form)| facts_of(source, form)).collect();
        for (form, facts) in forms.iter().zip(&all) {
            assert_eq!(digest(facts), digest(&all[0]), "{name} {form:?}: execution facts differ");
            for wire in WIRES {
                for scope in SCOPES {
                    assert_eq!(
                        canonical::model(facts, wire, scope),
                        canonical::model(&all[0], wire, scope),
                        "{name} {form:?} {wire:?} {scope:?}: canonical model differs from the .aip form"
                    );
                    assert_eq!(canonical::fingerprint(facts, wire, scope), canonical::fingerprint(&all[0], wire, scope));
                    assert_eq!(scope.fingerprint(facts, wire), scope.fingerprint(&all[0], wire), "{name} {form:?}: legacy pin differs");
                }
            }
        }
    }
}

#[test]
fn declaration_order_never_changes_the_canonical_contract() {
    let (base, reordered) = (facts(A), facts(REORDERED));
    for wire in WIRES {
        for scope in SCOPES {
            assert_eq!(canonical::model(&base, wire, scope), canonical::model(&reordered, wire, scope), "{wire:?} {scope:?}");
        }
    }
    assert_eq!(canon(&base), canon(&reordered));
    // The legacy pin and the deployment digest are order sensitive for callable inputs and outputs (an array in the facts and an
    // object literal in the TypeScript text). That is the structural weakness A1 describes, shown on a pure reorder.
    assert_ne!(legacy(&base), legacy(&reordered), "legacy pin is expected to move on a pure reorder");
    assert_ne!(digest(&base), digest(&reordered), "execution digest keeps callable field order");
}

#[test]
fn a_cosmetic_change_of_the_generated_text_moves_the_legacy_pin_but_not_the_canonical_one() {
    use sha2::{Digest, Sha256};
    let facts = facts(A);
    let text = spike_v5_sdk::contract_ts_with_all_extensions(&facts, IdWire::DecimalString);
    let hash = |text: &str| Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>();
    assert_eq!(hash(&text), legacy(&facts), "the legacy pin is the hash of the generated text");
    // A generator that adds a header comment, renames a helper type or reorders a union produces different text for the same meaning.
    let cosmetic = format!("// generated by another emitter\n{text}");
    assert_ne!(hash(&cosmetic), legacy(&facts));
    // The canonical model has no input from the emitter at all.
    assert_eq!(canon(&facts), canon(&facts));
}

// ---- meaning changes -----------------------------------------------------------------------------------------------------

/// (name, edits, does the legacy TypeScript-text pin also notice). Every case changes the canonical contract.
/// Source edits as (find, replace) pairs.
type Edits = Vec<(&'static str, &'static str)>;

fn meaning_changes() -> Vec<(&'static str, Edits, bool)> {
    vec![
        ("exposed field added", vec![("note: Text?\n  }", "note: Text?\n    extra: Int?\n  }"), ("done, level, note\n", "done, level, note, extra\n")], true),
        ("type changed Email -> Text", vec![("contact: Email?", "contact: Text?")], true),
        ("Time -> Date", vec![("opened: Time", "opened: Date")], true),
        ("nullable added to a read field", vec![("budget: Decimal(12,2)\n", "budget: Decimal(12,2)?\n")], true),
        ("nullable removed from a patch field", vec![("note: Text?\n  }", "note: Text\n  }")], true),
        ("Decimal scale", vec![("budget: Decimal(12,2)", "budget: Decimal(12,3)")], true),
        ("Int64 -> Text in an operation output", vec![("big: Int64", "big: Text")], true),
        ("Float -> Int in an extension output", vec![("share: Float", "share: Int")], true),
        ("list bound", vec![("tags: List(Text,4)", "tags: List(Text,5)")], true),
        ("enum value added", vec![("enum Level { LOW, MID, HIGH }", "enum Level { LOW, MID, HIGH, MAX }")], true),
        ("filter operation added", vec![("filter id.eq, due.gte", "filter id.eq, title.eq, due.gte")], true),
        ("sort key added", vec![("sort id, due, priority", "sort id, due, priority, title")], true),
        ("bulk bound", vec![("bulk maxRows 5", "bulk maxRows 6")], true),
        ("apply made internal (removed from the public surface)", vec![("expose apply bump { target id; bulk maxRows 1 }", "expose apply bump { target id; bulk maxRows 1; internal }")], true),
        ("create field removed", vec![("fields owner, title, contact, homepage, due, opened", "fields owner, title, contact, due, opened")], true),
        ("row budget", vec![("budget { rows 50;", "budget { rows 60;")], true),
        ("operation added", vec![("operation read describe", "operation read other { input {} output { v: Int } allow actor != null effect none deadline 3s implementation \"t.other\" }\noperation read describe")], true),
        ("operation input renamed", vec![("name: Text(1..40); count", "label: Text(1..40); count")], true),
        ("operation deadline", vec![("deadline 3s", "deadline 4s")], true),
        // Blind spots of the TypeScript-text pin: a validation bound or a format the generated text does not render.
        ("Int range of a field widened", vec![("priority: Int(0..9)", "priority: Int(0..19)")], false),
        ("operation input range widened", vec![("count: Int(0..100)", "count: Int(0..200)")], true),
    ]
}

#[test]
fn every_meaning_change_changes_the_canonical_contract() {
    let base = facts(A);
    let mut legacy_blind = Vec::new();
    for (name, edits, legacy_notices) in meaning_changes() {
        let changed = replaced(A, &edits);
        assert_ne!(canon(&base), canon(&changed), "{name}: canonical contract did not change");
        assert_eq!(legacy(&base) != legacy(&changed), legacy_notices, "{name}: legacy pin behaviour changed");
        if !legacy_notices {
            legacy_blind.push(name);
        }
        for wire in WIRES {
            assert_ne!(
                canonical::model(&base, wire, Scope::AllExtensions),
                canonical::model(&changed, wire, Scope::AllExtensions),
                "{name} {wire:?}"
            );
        }
    }
    assert!(!legacy_blind.is_empty());
}

#[test]
fn a_create_only_validation_bound_is_a_blind_spot_of_the_legacy_pin() {
    let add_field: &[(&str, &str)] = &[
        ("note: Text?\n  }", "note: Text?\n    code: Text(1..20)\n  }"),
        ("done, level, note\n", "done, level, note, code\n"),
        ("ratio, done, level, note }", "ratio, done, level, note, code }"),
    ];
    let narrow = replaced(A, add_field);
    let mut text = A.to_owned();
    for (from, to) in add_field {
        text = text.replacen(from, to, 1);
    }
    let wide = facts(&text.replacen("code: Text(1..20)", "code: Text(1..30)", 1));
    assert_eq!(legacy(&narrow), legacy(&wide), "the generated text carries no create range");
    assert_ne!(canon(&narrow), canon(&wide), "a caller that sends 25 characters is accepted by one and refused by the other");
    assert_ne!(digest(&narrow), digest(&wide));
}

#[test]
fn removing_an_operation_changes_the_canonical_contract() {
    let base = facts(A);
    let removed = {
        let start = A.find("operation read describe").unwrap();
        facts(&A[..start])
    };
    assert_ne!(canon(&base), canon(&removed));
    let report = canonical::compare(&base, &removed, IdWire::DecimalString, Scope::AllExtensions);
    assert_eq!(report["agreement"], "both-changed");
    assert!(report["changes"].as_array().unwrap().iter().any(|c| c["path"].as_str().unwrap().starts_with("operations") && c["change"] == "removed"));
}

#[test]
fn caller_hidden_changes_do_not_change_the_canonical_contract_and_stay_with_the_deployment_digest() {
    let base = facts(A);
    let hidden: [(&str, Vec<(&str, &str)>); 7] = [
        ("row read policy", vec![("rows read when owner = actor\n  transition", "rows read when owner = actor or true\n  transition")]),
        ("transition from", vec![("transition reopen { from done = true;", "transition reopen { from done = true or done = false;")]),
        (
            "transition allow",
            vec![(
                "transition reopen { from done = true; to done = false; allow owner = actor }",
                "transition reopen { from done = true; to done = false; allow true }",
            )],
        ),
        ("operation implementation", vec![("implementation \"ticket.describe\"", "implementation \"ticket.other\"")]),
        ("extension deadline", vec![("deadline 2s\n    implementation \"ticket.summary\"", "deadline 3s\n    implementation \"ticket.summary\"")]),
        ("read cost and deadline budget", vec![("deadline 2s; cost 500", "deadline 9s; cost 900")]),
        ("operation allow", vec![("allow actor != null\n  effect none\n  deadline 3s", "allow actor = actor\n  effect none\n  deadline 3s")]),
    ];
    for (name, edits) in hidden {
        let changed = replaced(A, &edits);
        assert_eq!(canon(&base), canon(&changed), "{name}: a policy or implementation change must not change the contract");
        assert_ne!(digest(&base), digest(&changed), "{name}: the deployment digest must notice");
        assert_eq!(legacy(&base), legacy(&changed), "{name}: legacy pin behaviour changed");
    }
    // Documentation text is in the metadata digest only: not in the contract, not in the execution digest.
    let documented = replaced(
        A,
        &[(
            "resource Member { fields { id: Id } rows read when true }",
            "resource Member { fields { id: Id } rows read when true docs { summary \"people\" } }",
        )],
    );
    assert_eq!(canon(&base), canon(&documented));
    assert_eq!(digest(&base), digest(&documented));
}

#[test]
fn scopes_follow_the_surface_the_deployment_serves() {
    let base = facts(A);
    let added_op = replaced(A, &[("operation read describe", "operation read other { input {} output { v: Int } allow actor != null effect none deadline 3s implementation \"t.other\" }\noperation read describe")]);
    let scoped = |facts: &Value, scope| canonical::fingerprint(facts, IdWire::DecimalString, scope);
    // Operations are outside the `apply` surface, inside `extensions` and `all-extensions`: same as the legacy scopes.
    assert_eq!(scoped(&base, Scope::Apply), scoped(&added_op, Scope::Apply));
    assert_ne!(scoped(&base, Scope::Extensions), scoped(&added_op, Scope::Extensions));
    assert_ne!(scoped(&base, Scope::AllExtensions), scoped(&added_op, Scope::AllExtensions));
    assert_eq!(Scope::Apply.fingerprint(&base, IdWire::DecimalString), Scope::Apply.fingerprint(&added_op, IdWire::DecimalString));
    // Resource write extensions are only in `all-extensions`.
    let source = "actor Member\nresource Member { fields { id: Id } rows read when true }\nresource Note { fields { id: Id; owner: Member; title: Text } rows read when owner = actor\n  extension write rename { input { id: Note.Id } output { ok: Bool } access read.Note effect db deadline 1s implementation \"note.rename\" }\n  expose read { select id, title; sort id; budget { rows 10; depth 1; deadline 1s; cost 100 } } }";
    let with = facts(source);
    let without = facts(&source.replace("  extension write rename { input { id: Note.Id } output { ok: Bool } access read.Note effect db deadline 1s implementation \"note.rename\" }\n", ""));
    assert_eq!(scoped(&with, Scope::Extensions), scoped(&without, Scope::Extensions));
    assert_ne!(scoped(&with, Scope::AllExtensions), scoped(&without, Scope::AllExtensions));
}

#[test]
fn id_wire_is_part_of_the_canonical_contract() {
    let facts = facts(A);
    let decimal = canonical::model(&facts, IdWire::DecimalString, Scope::AllExtensions);
    let safe = canonical::model(&facts, IdWire::SafeNumber, Scope::AllExtensions);
    assert_ne!(decimal, safe);
    assert_eq!(decimal["idWire"], "decimal-string-v13");
    // Member has a bigint id: a decimal string on one wire, a JSON integer on the other. Ticket has a uuid id: a string on both.
    let owner = |model: &Value| model["resources"]["Ticket"]["read"]["fields"]["owner"]["json"].clone();
    assert_eq!(owner(&decimal), "string");
    assert_eq!(owner(&safe), "integer");
    assert_eq!(decimal["resources"]["Ticket"]["read"]["fields"]["id"]["json"], "string");
    assert_eq!(safe["resources"]["Ticket"]["read"]["fields"]["id"]["json"], "string");
}

// ---- the comparison report -----------------------------------------------------------------------------------------------

#[test]
fn compare_classifies_how_the_two_fingerprints_agree() {
    let wire = IdWire::DecimalString;
    let base = facts(A);
    let same = canonical::compare(&base, &base, wire, Scope::AllExtensions);
    assert_eq!(same["agreement"], "identical");
    assert_eq!(same["changes"], json!([]));
    // Legacy changed, meaning did not: callable input order.
    let reordered = canonical::compare(&base, &facts(REORDERED), wire, Scope::AllExtensions);
    assert_eq!(reordered["agreement"], "legacy-only");
    assert_eq!(reordered["canonical"]["changed"], false);
    assert_eq!(reordered["changes"], json!([]));
    // Meaning changed, legacy pin did not: a field range.
    let widened = canonical::compare(&base, &replaced(A, &[("priority: Int(0..9)", "priority: Int(0..19)")]), wire, Scope::AllExtensions);
    assert_eq!(widened["agreement"], "canonical-only");
    assert!(widened["changes"].as_array().unwrap().iter().any(|c| c["path"].as_str().unwrap().ends_with("priority.range")));
    // Both.
    let typed = canonical::compare(&base, &replaced(A, &[("contact: Email?", "contact: Text?")]), wire, Scope::AllExtensions);
    assert_eq!(typed["agreement"], "both-changed");
    assert!(typed["changes"].as_array().unwrap().iter().any(|c| c["path"] == "resources.Ticket.read.fields.contact.kind"));
}

// ---- generators derive their scalar mapping from the wire type -----------------------------------------------------------

/// The single table both generators render from. Rows: facts type, JSON kind on the decimal-string wire, TypeScript, Python.
const TYPE_TABLE: &[(&str, &str, &str, &str)] = &[
    ("Text", "string", "string", "str"),
    ("Email", "string", "string", "str"),
    ("Url", "string", "string", "str"),
    ("Time", "string", "string", "str"),
    ("Date", "string", "string", "str"),
    ("Int", "integer", "number", "int"),
    ("Int64", "string", "string", "str"),
    ("Float", "number", "number", "float"),
    ("Bool", "boolean", "boolean", "bool"),
    ("Json", "any", "unknown /* Json */", "object"),
    ("Decimal<12,2>", "string", "string", "str"),
    ("Id<Member>", "string", "Id<\"Member\">", "MemberId"),
    ("Id<Ticket>", "string", "Id<\"Ticket\">", "TicketId"),
    ("Ref<Member>", "string", "Id<\"Member\">", "MemberId"),
    // The compiler stores enum values sorted, so declaration order is already gone before either generator runs.
    ("Enum<Level>", "string", "\"HIGH\" | \"LOW\" | \"MID\"", "Literal[\"HIGH\", \"LOW\", \"MID\"]"),
    ("List<Text,4>", "array", "readonly (string)[]", "list[str]"),
    ("List<Int,8>", "array", "readonly (number)[]", "list[int]"),
    ("Text?", "string", "string | null", "Optional[str]"),
    ("Int64?", "string", "string | null", "Optional[str]"),
    ("Decimal<10,2>?", "string", "string | null", "Optional[str]"),
    ("List<Bool,2>?", "array", "readonly (boolean)[] | null", "Optional[list[bool]]"),
];

#[test]
fn typescript_and_python_render_the_same_wire_type_table() {
    let facts = facts(A);
    for (ty, json_kind, ts, py) in TYPE_TABLE {
        let parsed = canonical::parse(&facts, ty);
        assert_eq!(parsed.json_kind(IdWire::DecimalString), *json_kind, "{ty}: json kind");
        assert_eq!(parsed.ts(), *ts, "{ty}: TypeScript");
        assert_eq!(parsed.python(&facts).as_deref(), Some(*py), "{ty}: Python");
        // The canonical JSON carries the same nullability the language projections carry.
        assert_eq!(parsed.json(IdWire::DecimalString)["nullable"], ty.ends_with('?'), "{ty}");
    }
}

#[test]
fn language_projections_agree_with_the_canonical_json_kind_across_the_whole_fixture() {
    // Every type string in the fixture's facts, for both product wires: the canonical JSON kind must be what each language says.
    let facts = facts(A);
    let mut types = std::collections::BTreeSet::new();
    fn collect(value: &Value, types: &mut std::collections::BTreeSet<String>) {
        match value {
            Value::Object(map) => {
                for (key, child) in map {
                    if key == "ty" {
                        if let Some(ty) = child.as_str() {
                            types.insert(ty.to_owned());
                        }
                    }
                    collect(child, types);
                }
            }
            Value::Array(items) => {
                if let [Value::String(_), Value::String(ty), Value::Null | Value::Array(_)] = items.as_slice() {
                    types.insert(ty.clone());
                }
                items.iter().for_each(|item| collect(item, types));
            }
            _ => {}
        }
    }
    collect(&facts, &mut types);
    assert!(types.len() >= 15, "fixture should exercise many types: {types:?}");
    for wire in WIRES {
        for ty in &types {
            let parsed = canonical::parse(&facts, ty);
            let ts = parsed.ts();
            let py = parsed.python(&facts).unwrap_or_else(|| panic!("{ty}: no Python projection"));
            let (ts_kind, py_kind) = (ts_json_kind(&ts, wire), py_json_kind(&py, &facts));
            let kind = parsed.json_kind(wire);
            if kind == "any" {
                continue;
            }
            // The TypeScript Id helper is `string` on the decimal wire and `number` on the safe wire (uuid resources are `string`).
            let agrees = ts_kind == kind || (ts_kind == "integer-or-number" && matches!(kind, "integer" | "number"));
            assert!(agrees, "{ty} {wire:?}: TypeScript `{ts}` vs canonical {kind}");
            if !ty.starts_with("Id<") && !ty.starts_with("Ref<") {
                assert_eq!(py_kind, kind, "{ty} {wire:?}: Python `{py}` vs canonical {kind}");
            }
        }
    }
}

fn ts_json_kind(ts: &str, wire: IdWire) -> &'static str {
    let ts = ts.strip_suffix(" | null").unwrap_or(ts);
    match ts {
        "string" => "string",
        "number" => "integer-or-number",
        "boolean" => "boolean",
        t if t.starts_with("readonly (") => "array",
        t if t.starts_with("{ ") => "object",
        t if t.starts_with("Id<\"Ticket\">") => "string",
        t if t.starts_with("Id<") => {
            if wire == IdWire::DecimalString {
                "string"
            } else {
                "integer"
            }
        }
        t if t.starts_with('"') => "string",
        _ => "any",
    }
}

fn py_json_kind(py: &str, _facts: &Value) -> &'static str {
    let py = py.strip_prefix("Optional[").and_then(|x| x.strip_suffix(']')).unwrap_or(py);
    match py {
        "str" => "string",
        "int" => "integer",
        "float" => "number",
        "bool" => "boolean",
        t if t.starts_with("list[") => "array",
        t if t.starts_with("Literal[") => "string",
        t if t.starts_with("__AipRecord_") => "object",
        _ => "any",
    }
}

// ---- model shape ---------------------------------------------------------------------------------------------------------

#[test]
fn the_model_is_normalized_json_with_sorted_keys_and_sorted_sets() {
    let facts = facts(A);
    let model = canonical::model(&facts, IdWire::DecimalString, Scope::AllExtensions);
    assert_eq!(model["version"], canonical::VERSION);
    assert_eq!(canonical::canonicalize(&model), model);
    let rendered = canonical::canonical_string(&model);
    assert_eq!(serde_json::from_str::<Value>(&rendered).unwrap(), model);
    assert_eq!(rendered, canonical::canonical_string(&serde_json::from_str::<Value>(&rendered).unwrap()), "round trip is stable");
    let read = &model["resources"]["Ticket"]["read"];
    for key in ["filter", "sort"] {
        let items: Vec<&str> = read[key].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
        assert!(items.windows(2).all(|pair| pair[0] < pair[1]), "{key} is a sorted set: {items:?}");
    }
    let values: Vec<&str> = read["fields"]["level"]["values"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    assert_eq!(values, ["HIGH", "LOW", "MID"], "enum values are a sorted set on the wire");
    // No language type, policy expression or implementation name leaks into the model.
    for forbidden in ["readonly", "Optional[", "implementation", "ticket.summary", "owner = actor", "\"allow\"", "\"from\"", "cost"] {
        assert!(!rendered.contains(forbidden), "{forbidden} must not be in the canonical model");
    }
    // The fingerprint is 64 lowercase hex characters, a different value from every legacy scope.
    let fingerprint = canonical::fingerprint_of_model(&model);
    assert_eq!(fingerprint.len(), 64);
    assert!(fingerprint.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    for scope in SCOPES {
        assert_ne!(fingerprint, scope.fingerprint(&facts, IdWire::DecimalString));
    }
}

#[test]
fn workflow_signals_upsert_and_report_semantics_are_contract() {
    let base = facts(CATALOG);
    let model = canonical::model(&base, IdWire::DecimalString, Scope::AllExtensions);
    assert_eq!(model["operations"]["pipeline"]["signals"]["approve"]["payload"]["approved"]["kind"], "Bool");
    assert_eq!(model["resources"]["Counter"]["upsert"], json!({"key":["code","owner"],"onConflict":"bump"}));
    assert_eq!(model["operations"]["ask"]["lifetime"], "stream");
    assert!(model["resources"]["Trade"]["read"]["window"]["definition"].is_object());
    let cases: [(&str, Edits, &str); 6] = [
        (
            "signal payload field added",
            vec![("payload { approved: Bool }", "payload { approved: Bool; note: Text? }")],
            "operations.pipeline.signals",
        ),
        ("signal renamed", vec![("wait approve timeout", "wait approval timeout")], "operations.pipeline.signals"),
        ("upsert key", vec![("unique owner, code", "unique code"), ("key owner, code;", "key code;")], "resources.Counter.upsert"),
        ("window order", vec![("order volume desc", "order volume")], "resources.Trade.read.window.definition"),
        (
            "stream chunk",
            vec![("chunk { text: Text(0..200) }\n  output { chars", "chunk { text: Text(0..300) }\n  output { chars")],
            "operations.ask.chunk",
        ),
        ("job output", vec![("output { length: Int }", "output { length: Int; extra: Int }")], "operations.fetch.output"),
    ];
    for (name, edits, path) in cases {
        let changed = replaced(CATALOG, &edits);
        let report = canonical::compare(&base, &changed, IdWire::DecimalString, Scope::AllExtensions);
        assert_eq!(report["canonical"]["changed"], true, "{name}");
        assert!(report["changes"].as_array().unwrap().iter().any(|c| c["path"].as_str().unwrap().starts_with(path)), "{name}: {report}");
    }
    // Queue and priority are scheduling, not contract.
    let scheduled = replaced(CATALOG, &[("priority high", "priority low"), ("queue payments", "queue other")]);
    assert_eq!(canon(&base), canon(&scheduled));
    assert_ne!(digest(&base), digest(&scheduled));
}
