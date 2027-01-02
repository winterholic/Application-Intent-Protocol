//! FLOW-02 (definition half): a workflow step may declare `compensate <operation> with { ... }`. The facts key exists only on a
//! step that declares one, the contract is the same in all five authoring forms, it reproduces the hand-written golden facts
//! the executor's reader was built against, and every illegal declaration is refused at definition time.
use serde_json::{json, Value};
use spike_v1_fixture::{digest, load_str, Form};

const GOLDEN: &str = include_str!("../../spike-v6-transport/tests/fixtures/workflow-saga.facts.json");

/// `(name, input, output)` of the job operations of the saga. Every operation has the same header.
const JOBS: [(&str, &str, &str); 7] = [
    ("reserveStock", "orderId: Int", "holdId: Int"),
    ("releaseStock", "orderId: Int", "released: Bool"),
    ("chargeCard", "orderId: Int", "chargeId: Int"),
    ("refundCard", "chargeId: Int; orderId: Int", "refunded: Bool"),
    ("shipOrder", "orderId: Int", "trackingId: Int"),
    ("recallShipment", "orderId: Int", "recalled: Bool"),
    ("notifyUser", "orderId: Int", "sent: Bool"),
];

fn children() -> String {
    let mut text = String::from("actor principal\n");
    for (name, input, output) in JOBS {
        text += &format!(
            "operation job {name} {{\n  input {{ {input} }}\n  output {{ {output} }}\n  allow actor != null\n  effect none\n  deadline 30s\n  implementation \"wf.strict\"\n}}\n"
        );
    }
    text
}

const STEPS: &str = "    step reserve {
      operation reserveStock
      with { orderId: input.orderId }
      compensate releaseStock with { orderId: input.orderId }
    }
    step charge {
      after reserve
      operation chargeCard
      with { orderId: input.orderId }
      compensate refundCard with { chargeId: charge.chargeId; orderId: input.orderId }
    }
    step ship {
      after charge
      operation shipOrder
      with { orderId: input.orderId }
      compensate recallShipment with { orderId: input.orderId }
    }
    step notify { after ship; operation notifyUser; with { orderId: input.orderId } }
";

fn flow(steps: &str) -> String {
    format!(
        "operation job placeOrder {{
  input {{ orderId: Int }}
  output {{ chargeId: Int }}
  allow actor != null
  effect none
  workflow {{
    expire 1 hours
    failure failFast
{steps}    result {{ chargeId: charge.chargeId }}
  }}
}}
"
    )
}

fn source() -> String {
    format!("{}{}", children(), flow(STEPS))
}

/// The same definition as a host literal. Written out as text: step order is meaningful, and a `serde_json` map would sort keys.
fn host() -> String {
    let mut operations: Vec<String> = JOBS
        .iter()
        .map(|(name, input, output)| {
            let shape = |fields: &str| {
                let parts: Vec<String> = fields
                    .split(';')
                    .map(|field| {
                        let (key, ty) = field.trim().split_once(": ").unwrap();
                        format!("\"{key}\":\"{ty}\"")
                    })
                    .collect();
                format!("{{{}}}", parts.join(","))
            };
            format!(
                "\"{name}\":{{\"kind\":\"job\",\"input\":{},\"output\":{},\"allow\":\"actor != null\",\"effect\":\"none\",\"deadline\":\"30s\",\"implementation\":\"wf.strict\"}}",
                shape(input),
                shape(output)
            )
        })
        .collect();
    operations.push(
        r#""placeOrder":{"kind":"job","input":{"orderId":"Int"},"output":{"chargeId":"Int"},"allow":"actor != null","effect":"none","workflow":{
            "expire":"1 hours","failure":"failFast","steps":{
              "reserve":{"operation":"reserveStock","with":{"orderId":"input.orderId"},
                         "compensate":{"operation":"releaseStock","with":{"orderId":"input.orderId"}}},
              "charge":{"after":["reserve"],"operation":"chargeCard","with":{"orderId":"input.orderId"},
                        "compensate":{"operation":"refundCard","with":{"chargeId":"charge.chargeId","orderId":"input.orderId"}}},
              "ship":{"after":["charge"],"operation":"shipOrder","with":{"orderId":"input.orderId"},
                      "compensate":{"operation":"recallShipment","with":{"orderId":"input.orderId"}}},
              "notify":{"after":["ship"],"operation":"notifyUser","with":{"orderId":"input.orderId"}}
            },
            "result":{"chargeId":"charge.chargeId"}}}"#
            .to_owned(),
    );
    format!("{{\"actor\":\"principal\",\"resources\":{{}},\"operations\":{{{}}}}}", operations.join(","))
}

fn wrapped(form: Form, source: &str, host: &str) -> String {
    match form {
        Form::A => source.to_owned(),
        Form::ETs => format!("import {{ aip }} from '@aip/define'; export default aip`{source}`;"),
        Form::EPy => format!("from aip.define import aip\nSPEC = aip(\"\"\"{source}\"\"\")"),
        Form::HTs => format!("import {{ define }} from '@aip/define'; export const spec = define({host});"),
        Form::HPy => format!("from aip.define import define\nSPEC = define({host})"),
    }
}

const FORMS: [Form; 5] = [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy];

fn compile(text: &str) -> Value {
    load_str(text, Form::A).unwrap_or_else(|e| panic!("{e:?}\n{text}")).execution
}

#[test]
fn a_step_compensation_has_one_contract_in_all_five_forms_and_reproduces_the_golden_facts() {
    let (source, host) = (source(), host());
    let golden: Value = serde_json::from_str(GOLDEN).unwrap();
    let mut canonical: Option<Value> = None;
    for form in FORMS {
        let loaded = load_str(&wrapped(form, &source, &host), form).unwrap_or_else(|e| panic!("{form:?}: {e:?}"));
        let facts = loaded.execution;
        let workflow = &facts["operations"]["placeOrder"]["workflow"];
        assert_eq!(workflow, &golden["workflow"], "{form:?}: the compiler emits exactly the shape the executor reader was built against");
        let steps = workflow["steps"].as_array().unwrap();
        assert!(steps[3].get("compensate").is_none(), "{form:?}: notify declared none, so it carries no key");
        assert_eq!(steps[1]["compensate"]["with"]["chargeId"], json!({"path": ["charge", "chargeId"]}), "{form:?}: a step reads its own output");
        match &canonical {
            Some(expected) => {
                assert_eq!(&facts, expected, "{form:?}");
                assert_eq!(digest(&facts), digest(expected), "{form:?}: digest");
            }
            None => canonical = Some(facts),
        }
    }
}

#[test]
fn a_definition_without_compensate_keeps_its_facts_and_digest() {
    let mut plain = source();
    plain = plain.lines().filter(|line| !line.trim_start().starts_with("compensate")).collect::<Vec<_>>().join("\n") + "\n";
    assert_ne!(plain, source());
    let facts = compile(&plain);
    for step in facts["operations"]["placeOrder"]["workflow"]["steps"].as_array().unwrap() {
        assert!(step.get("compensate").is_none(), "no declaration, no fact: {step}");
    }
    // Adding the declarations is the only difference between the two compiled definitions.
    let mut with = compile(&source());
    assert_ne!(digest(&with), digest(&facts));
    for step in with["operations"]["placeOrder"]["workflow"]["steps"].as_array_mut().unwrap() {
        step.as_object_mut().unwrap().remove("compensate");
    }
    assert_eq!(with, facts);
    assert_eq!(digest(&with), digest(&facts));
    // The executor crate's plain fixture (written before the feature existed) is the same definition.
    let base = include_str!("../../spike-v6-transport/tests/fixtures/workflow-saga-base.aip");
    assert_eq!(compile(base), facts, "the plain fixture and the stripped definition are one definition");
}

#[test]
fn a_compensation_without_inputs_may_omit_with_and_the_facts_carry_an_empty_with() {
    let text = format!(
        "{}operation job ping {{ input {{ orderId: Int }}; output {{ ok: Bool }}; allow actor != null; effect none; deadline 30s; implementation \"wf.strict\" }}
operation job undoPing {{ output {{ ok: Bool }}; allow actor != null; effect none; deadline 30s; implementation \"wf.strict\" }}
{}",
        children(),
        flow(
            "    step reserve { operation reserveStock; with { orderId: input.orderId }; compensate undoPing }
    step charge { after reserve; operation chargeCard; with { orderId: input.orderId }; compensate undoPing with {} }\n"
        )
    );
    let facts = compile(&text);
    let steps = &facts["operations"]["placeOrder"]["workflow"]["steps"];
    assert_eq!(steps[0]["compensate"], json!({"operation": "undoPing", "with": {}}));
    assert_eq!(steps[1]["compensate"], json!({"operation": "undoPing", "with": {}}));
}

#[test]
fn a_compensation_may_read_input_literals_ancestors_transitively_and_its_own_step_even_when_the_step_has_a_when() {
    let steps = "    step reserve { operation reserveStock; with { orderId: input.orderId } }
    step charge {
      after reserve
      when input.orderId > 0
      operation chargeCard
      with { orderId: input.orderId }
      compensate refundCard with { chargeId: charge.chargeId; orderId: 7 }
    }
    step ship {
      after reserve
      operation shipOrder
      with { orderId: input.orderId }
      compensate refundCard with { chargeId: reserve.holdId; orderId: input.orderId }
    }
    step notify { after ship; operation notifyUser; with { orderId: input.orderId }; compensate refundCard with { chargeId: reserve.holdId; orderId: input.orderId } }\n";
    let text = format!("{}{}", children(), flow(steps).replace("result { chargeId: charge.chargeId }", "result { chargeId: reserve.holdId }"));
    let facts = compile(&text);
    let steps = &facts["operations"]["placeOrder"]["workflow"]["steps"];
    // The own output of a step that may be bypassed is readable: the undo only ever runs for a step that ran.
    assert_eq!(steps[1]["compensate"]["with"]["chargeId"], json!({"path": ["charge", "chargeId"]}));
    assert_eq!(steps[1]["compensate"]["with"]["orderId"], json!({"literal": 7}));
    // `notify` follows `ship` which follows `reserve`: the transitive ancestor is readable.
    assert_eq!(steps[3]["compensate"]["with"]["chargeId"], json!({"path": ["reserve", "holdId"]}));
}

fn diagnostics(text: &str) -> String {
    match load_str(text, Form::A) {
        Ok(_) => panic!("accepted:\n{text}"),
        Err(diags) => diags
            .iter()
            .map(|d| format!("{} {}{}", d.code, d.msg, d.help().map(|h| format!(" [{h}]")).unwrap_or_default()))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

const REFUND: &str = "compensate refundCard with { chargeId: charge.chargeId; orderId: input.orderId }";

#[test]
fn every_illegal_compensation_is_refused_with_a_reason_in_the_text_forms() {
    type Edit = Box<dyn Fn(&str) -> String>;
    let cases: Vec<(&str, Edit, &str, &str)> = vec![
        // C1
        (
            "a wait step has nothing to undo",
            Box::new(|s| {
                s.replace("    step notify {", "    step gate { after charge; wait ok timeout 1 hours; payload { approved: Bool }; allow actor != null; compensate releaseStock with { orderId: input.orderId } }\n    step notify {")
            }),
            "DEF.UNSUPPORTED",
            "wait step",
        ),
        // C2
        (
            "an each step has no per-item undo",
            Box::new(|s| {
                s.replace("input { orderId: Int }\n  output { chargeId: Int }", "input { orderId: Int; ids: List(Int,4) }\n  output { chargeId: Int }")
                    .replace(
                        "    step notify {",
                        "    step fan { after charge; each input.ids as item max 2; operation chargeCard; with { orderId: item }; compensate releaseStock with { orderId: 1 } }\n    step notify {",
                    )
            }),
            "DEF.UNSUPPORTED",
            "each step",
        ),
        // C3
        (
            "the compensating operation does not exist",
            Box::new(|s| s.replace("compensate recallShipment", "compensate nothing")),
            "DEF.UNKNOWN_SYMBOL",
            "nothing",
        ),
        // C4
        (
            "the compensating operation is itself a workflow",
            Box::new(|s| {
                format!("{}operation job other {{ input {{ orderId: Int }}; output {{ sent: Bool }}; allow actor != null; effect none; workflow {{ step a {{ operation notifyUser; with {{ orderId: input.orderId }} }}; result {{ sent: a.sent }} }} }}\n", s)
                    .replace("compensate recallShipment", "compensate other")
            }),
            "DEF.UNSUPPORTED",
            "workflow가 아닌",
        ),
        (
            "the compensating operation is the workflow's own operation",
            Box::new(|s| {
                s.replace("compensate recallShipment with { orderId: input.orderId }", "compensate placeOrder with { orderId: input.orderId }")
            }),
            "DEF.UNSUPPORTED",
            "placeOrder",
        ),
        (
            "the compensating operation is not a job",
            Box::new(|s| {
                format!("{}operation read peek {{ input {{ orderId: Int }}; output {{ sent: Bool }}; allow actor != null; implementation \"wf.strict\" }}\n", s)
                    .replace("compensate recallShipment", "compensate peek")
            }),
            "DEF.UNSUPPORTED",
            "peek",
        ),
        // C5
        (
            "a with field is not an input of the compensating operation",
            Box::new(|s| {
                s.replace(
                    "compensate recallShipment with { orderId: input.orderId }",
                    "compensate recallShipment with { orderId: input.orderId; extra: 1 }",
                )
            }),
            "DEF.UNKNOWN_SYMBOL",
            "extra",
        ),
        // C6
        (
            "an input of the compensating operation is not bound",
            Box::new(|s| s.replace(REFUND, "compensate refundCard with { chargeId: charge.chargeId }")),
            "DEF.MISSING_ITEM",
            "orderId",
        ),
        (
            "with is omitted although the compensating operation has inputs",
            Box::new(|s| s.replace(REFUND, "compensate refundCard")),
            "DEF.MISSING_ITEM",
            "chargeId",
        ),
        // C7
        ("a binding of the wrong type", Box::new(|s| s.replace("chargeId: charge.chargeId;", "chargeId: true;")), "DEF.TYPE_MISMATCH", "Bool"),
        (
            "a text literal into an Int input",
            Box::new(|s| s.replace("orderId: input.orderId }\n    }\n    step ship", "orderId: \"x\" }\n    }\n    step ship")),
            "DEF.TYPE_MISMATCH",
            "Text",
        ),
        // C8
        (
            "a later step is not visible to an earlier compensation",
            Box::new(|s| {
                s.replace("compensate releaseStock with { orderId: input.orderId }", "compensate releaseStock with { orderId: ship.trackingId }")
            }),
            "DEF.UNKNOWN_SYMBOL",
            "ship",
        ),
        (
            "a parallel branch is not visible",
            Box::new(|s| {
                s.replace("    step notify {", "    step audit { operation notifyUser; with { orderId: input.orderId } }\n    step notify {")
                    .replace("compensate recallShipment with { orderId: input.orderId }", "compensate recallShipment with { orderId: audit.sent }")
            }),
            "DEF.UNKNOWN_SYMBOL",
            "audit",
        ),
        (
            "an input that is not declared",
            Box::new(|s| s.replace("chargeId: charge.chargeId;", "chargeId: input.nope;")),
            "DEF.UNKNOWN_SYMBOL",
            "nope",
        ),
        (
            "an own output field the step does not have",
            Box::new(|s| s.replace("chargeId: charge.chargeId;", "chargeId: charge.missing;")),
            "DEF.UNKNOWN_SYMBOL",
            "missing",
        ),
        (
            "the each variable is not a value of a compensation",
            Box::new(|s| s.replace("chargeId: charge.chargeId;", "chargeId: item;")),
            "DEF.UNKNOWN_SYMBOL",
            "item",
        ),
        // C9
        (
            "an ancestor that carries a when may have been bypassed",
            Box::new(|s| {
                s.replace(
                    "      after reserve\n      operation chargeCard",
                    "      after reserve\n      when input.orderId > 0\n      operation chargeCard",
                )
                .replace("compensate recallShipment with { orderId: input.orderId }", "compensate recallShipment with { orderId: charge.chargeId }")
            }),
            "DEF.UNSUPPORTED",
            "charge.chargeId",
        ),
        // C9, indirect (review L6): the bypassable step is two levels up (ship -> charge -> reserve), not a direct parent.
        (
            "an ancestor two levels up that carries a when may have been bypassed",
            Box::new(|s| {
                s.replace(
                    "    step reserve {\n      operation reserveStock",
                    "    step reserve {\n      when input.orderId > 0\n      operation reserveStock",
                )
                .replace("compensate recallShipment with { orderId: input.orderId }", "compensate recallShipment with { orderId: reserve.holdId }")
            }),
            "DEF.UNSUPPORTED",
            "reserve.holdId",
        ),
        // C10
        (
            "compensate twice on one step",
            Box::new(|s| s.replace(REFUND, &format!("{REFUND}\n      compensate releaseStock with {{ orderId: 1 }}"))),
            "DEF.DUPLICATE",
            "compensate",
        ),
        // parse errors
        ("compensate without an operation", Box::new(|s| s.replace(REFUND, "compensate")), "DEF.PARSE", ""),
    ];
    for (label, edit, code, needle) in cases {
        let text = edit(&source());
        assert_ne!(text, source(), "{label}: the seed must change the source");
        // The embedded forms are the same text in a wrapper, so the same refusal holds in A, E.ts and E.py.
        for form in [Form::A, Form::ETs, Form::EPy] {
            let reason = match load_str(&wrapped(form, &text, ""), form) {
                Ok(_) => panic!("{form:?} {label}: accepted"),
                Err(diags) => diags.iter().map(|d| format!("{} {}", d.code, d.msg)).collect::<Vec<_>>().join("\n"),
            };
            assert!(reason.contains(code) && reason.contains(needle), "{form:?} {label}: expected {code} `{needle}` in\n{reason}");
        }
    }
}

#[test]
fn the_same_refusals_hold_in_the_host_literal_forms() {
    let wait_step = r#""gate":{"after":["charge"],"wait":{"signal":"ok","timeout":"1 hours"},"payload":{"approved":"Bool"},"allow":"actor != null","compensate":{"operation":"recallShipment","with":{"orderId":"input.orderId"}}},"#;
    let cases: Vec<(&str, String, String, &str)> = vec![
        (
            "undeclared input",
            r#""chargeId":"charge.chargeId","orderId""#.into(),
            r#""chargeId":"input.nope","orderId""#.into(),
            "DEF.UNKNOWN_SYMBOL",
        ),
        (
            "a later step",
            r#""compensate":{"operation":"releaseStock","with":{"orderId":"input.orderId"}}"#.into(),
            r#""compensate":{"operation":"releaseStock","with":{"orderId":"ship.trackingId"}}"#.into(),
            "DEF.UNKNOWN_SYMBOL",
        ),
        ("unknown operation", r#""operation":"recallShipment","with""#.into(), r#""operation":"nothing","with""#.into(), "DEF.UNKNOWN_SYMBOL"),
        ("the workflow's own operation", r#""operation":"recallShipment","with""#.into(), r#""operation":"placeOrder","with""#.into(), "DEF.UNSUPPORTED"),
        (
            "missing input",
            r#""chargeId":"charge.chargeId","orderId":"input.orderId"}"#.into(),
            r#""chargeId":"charge.chargeId"}"#.into(),
            "DEF.MISSING_ITEM",
        ),
        ("type mismatch", r#""chargeId":"charge.chargeId""#.into(), r#""chargeId":"true""#.into(), "DEF.TYPE_MISMATCH"),
        (
            "an ancestor that carries a when",
            r#""charge":{"after":["reserve"],"#.into(),
            r#""charge":{"after":["reserve"],"when":"input.orderId > 0","#.into(),
            "DEF.UNSUPPORTED",
        ),
        ("a wait step", r#""notify":{"#.into(), format!("{wait_step}\"notify\":{{"), "DEF.UNSUPPORTED"),
        (
            "an each step",
            r#""notify":{"#.into(),
            r#""fan":{"after":["charge"],"each":{"over":"input.ids","as":"item","max":2},"operation":"chargeCard","with":{"orderId":"item"},"compensate":{"operation":"recallShipment","with":{"orderId":"input.orderId"}}},"notify":{"#.into(),
            "DEF.UNSUPPORTED",
        ),
        ("a key the compensation does not know", r#""compensate":{"operation":"releaseStock","#.into(), r#""compensate":{"bogus":1,"operation":"releaseStock","#.into(), "DEF.UNKNOWN_KEY"),
        ("a missing operation", r#""compensate":{"operation":"releaseStock","with":{"orderId":"input.orderId"}}"#.into(), r#""compensate":{"with":{"orderId":"input.orderId"}}"#.into(), "DEF.MISSING_ITEM"),
        // A misspelt key is an unknown step key, never a silently uncompensated step.
        ("a misspelt compensate", r#""compensate":"#.into(), r#""compensat":"#.into(), "DEF.UNKNOWN_KEY"),
    ];
    for form in [Form::HTs, Form::HPy] {
        for (label, from, to, code) in &cases {
            let host = host();
            assert!(host.contains(from.as_str()), "{label}: seed not found");
            let mut seeded = host.replace(from.as_str(), to);
            if *label == "an each step" {
                seeded = seeded.replace(
                    r#""input":{"orderId":"Int"},"output":{"chargeId":"Int"}"#,
                    r#""input":{"orderId":"Int","ids":"List(Int,4)"},"output":{"chargeId":"Int"}"#,
                );
            }
            assert_ne!(seeded, host, "{label}: the seed must change the source");
            let errors = load_str(&wrapped(form, "", &seeded), form).err().unwrap_or_else(|| panic!("{form:?} {label}: accepted"));
            assert!(errors.iter().any(|d| d.code == *code), "{form:?} {label}: expected {code} in {errors:?}");
        }
    }
}

const FAN_CHILDREN: &str = "operation job undoList {
  input { names: List(Text,4) }
  output { ok: Bool }
  allow actor != null
  effect none
  deadline 30s
  implementation \"wf.strict\"
}
operation job undoIds {
  input { ids: List(Int,4) }
  output { ok: Bool }
  allow actor != null
  effect none
  deadline 30s
  implementation \"wf.strict\"
}
";

fn fan_flow(compensation: &str) -> String {
    format!(
        "{}{FAN_CHILDREN}operation job scan {{
  input {{ orderId: Int; ids: List(Int,4) }}
  output {{ qty: Int }}
  allow actor != null
  effect none
  workflow {{
    failure collect
    step fan {{ each input.ids as id max 2; operation chargeCard; with {{ orderId: id }} }}
    step fin {{ after fan; operation reserveStock; with {{ orderId: input.orderId }}; {compensation} }}
    result {{ qty: fin.holdId }}
  }}
}}
",
        children()
    )
}

#[test]
fn a_compensation_may_read_a_fan_out_list_but_step_failures_is_not_a_compensation_input() {
    let facts = compile(&fan_flow("compensate undoIds with { ids: fan.chargeId }"));
    let steps = &facts["operations"]["scan"]["workflow"]["steps"];
    assert_eq!(steps[1]["compensate"]["with"]["ids"], json!({"path": ["fan", "chargeId"]}));
    assert!(steps[0].get("compensate").is_none());
    // The same list source is legal in a step `with`, but an undo is never given a partial failure list.
    let reason = diagnostics(&fan_flow("compensate undoList with { names: fan.failures }"));
    assert!(reason.contains("DEF.UNSUPPORTED") && reason.contains("failures"), "{reason}");
}

#[test]
fn a_with_written_after_compensate_belongs_to_the_compensation_and_is_refused_with_a_hint() {
    let text = format!(
        "{}operation job undoPing {{ output {{ ok: Bool }}; allow actor != null; effect none; deadline 30s; implementation \"wf.strict\" }}
{}",
        children(),
        "operation job placeOrder {
  input { orderId: Int }
  output { chargeId: Int }
  allow actor != null
  effect none
  workflow {
    step reserve {
      operation reserveStock
      compensate undoPing
      with { orderId: input.orderId }
    }
    result { chargeId: reserve.holdId }
  }
}
"
    );
    // Newline is whitespace, so the `with` is the compensation's: `orderId` is no input of `undoPing`, and the step itself lacks
    // its own `with`. Loud, never a silently mis-assigned input.
    let reason = diagnostics(&text);
    assert!(reason.contains("DEF.UNKNOWN_SYMBOL") && reason.contains("orderId") && reason.contains("마지막 키"), "{reason}");
    assert!(reason.contains("DEF.MISSING_ITEM"), "the step's own input is reported missing too: {reason}");
    // Writing the step's `with` first (or ending the compensation with `;`) is the fix the hint names.
    let fixed = text.replace(
        "      compensate undoPing\n      with { orderId: input.orderId }\n",
        "      with { orderId: input.orderId }\n      compensate undoPing\n",
    );
    assert_ne!(fixed, text);
    compile(&fixed);
    let semicolon = text.replace("      compensate undoPing\n      with", "      compensate undoPing;\n      with");
    assert_ne!(semicolon, text);
    compile(&semicolon);
}
