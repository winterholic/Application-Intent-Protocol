//! DEFAULT-01: a resource field may declare a server-owned `default` (a literal, `now` or `actor`). Every authoring form reads it
//! identically (the H forms reuse the field type string), the facts carry a `default` key only where one is declared, a
//! transition `create` effect that omits a defaulted field gets it spelled out at compile time, and every misuse is refused with
//! the same code in every form.
use serde_json::{Value, json};
use spike_v1_fixture::{Form, digest, load_str};

const FORMS: [Form; 5] = [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy];

/// `Good` is the definition with defaults; `Spelled` is the same definition with no `default` where the effect spells the values out.
/// The others plant one mistake each.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Good,
    NowOnText,
    ActorOnText,
    ActorOnOtherRef,
    ActorNullable,
    LiteralMismatch,
    UnknownVariant,
    DefaultNull,
    OnId,
    Encrypted,
    WithDatabaseDefault,
    OutOfRange,
    DecimalScale,
}

fn field(mode: Mode, name: &'static str, good: &'static str) -> String {
    let bad = match (mode, name) {
        (Mode::NowOnText, "tag") => Some("Text default now"),
        (Mode::ActorOnText, "tag") => Some("Text default actor"),
        (Mode::ActorOnOtherRef, "editor") => Some("Topic default actor"),
        (Mode::ActorNullable, "editor") => Some("Member? default actor"),
        (Mode::LiteralMismatch, "views") => Some("Int default \"many\""),
        (Mode::UnknownVariant, "status") => Some("Phase default ARCHIVED"),
        (Mode::DefaultNull, "note") => Some("Text? default null"),
        (Mode::Encrypted, "tag") => Some("Text encrypted(scope: service) default \"x\""),
        (Mode::WithDatabaseDefault, "tag") => Some("Text default database default \"x\""),
        (Mode::OutOfRange, "views") => Some("Int(0..100) default 101"),
        (Mode::DecimalScale, "price") => Some("Decimal(5,2) default \"1.234\""),
        _ => None,
    };
    format!("{name}: {}", bad.unwrap_or(good))
}

fn text(mode: Mode) -> String {
    let id = if mode == Mode::OnId { "id: Id default 5" } else { "id: Id" };
    let author = field(mode, "author", "Member default actor");
    let editor = field(mode, "editor", "Member? ");
    let status = field(mode, "status", "Phase default DRAFT");
    let created = field(mode, "createdAt", "Time default now");
    let views = field(mode, "views", "Int(0..100) default 0");
    let tag = field(mode, "tag", "Text default \"plain\"");
    let price = field(mode, "price", "Decimal(5,2) default \"1.50\"");
    let note = field(mode, "note", "Text?");
    format!(
        r#"actor Member
enum Phase {{ DRAFT, LIVE }}
resource Member {{ fields {{ id: Id; name: Text }} rows read when true }}
resource Topic {{ fields {{ id: Id; name: Text }} rows read when true }}
resource Post {{
  fields {{ {id}; {author}; {editor}; {status}; {created}; {views}; {tag}; {price}; {note}; pinned: Bool default false; title: Text(1..80) }}
  rows read when true
  transition publish {{ from status = DRAFT; to status = LIVE; allow true; create Receipt {{ post = this.id; flag = true }} }}
  expose apply publish {{ target id; bulk maxRows 1 }}
  expose create {{ allow status = DRAFT and author = actor; fields title, note }}
}}
resource Receipt {{ fields {{ id: Id; post: Post; by: Member default actor; at: Time default now; kind: Text default "published"; flag: Bool }} rows read when true }}
"#
    )
}

fn host(mode: Mode) -> Value {
    let ty = |name: &'static str, good: &'static str| field(mode, name, good).split_once(": ").unwrap().1.trim().to_string();
    let id = if mode == Mode::OnId { "Id default 5" } else { "Id" };
    json!({
        "actor": "Member",
        "enums": {"Phase": ["DRAFT", "LIVE"]},
        "resources": {
            "Member": {"fields": {"id": "Id", "name": "Text"}, "rows": "true"},
            "Topic": {"fields": {"id": "Id", "name": "Text"}, "rows": "true"},
            "Post": {
                "fields": {
                    "id": id, "author": ty("author", "Member default actor"), "editor": ty("editor", "Member?"), "status": ty("status", "Phase default DRAFT"),
                    "createdAt": ty("createdAt", "Time default now"), "views": ty("views", "Int(0..100) default 0"), "tag": ty("tag", "Text default \"plain\""),
                    "price": ty("price", "Decimal(5,2) default \"1.50\""), "note": ty("note", "Text?"), "pinned": "Bool default false", "title": "Text(1..80)"
                },
                "rows": "true",
                "transitions": {"publish": {"from": "status = DRAFT", "to": "status = LIVE", "allow": "true", "effects": [{"create": "Receipt", "values": {"post": "this.id", "flag": "true"}}]}},
                "exposeApply": {"publish": {"target": ["id"], "bulkMaxRows": 1}},
                "exposeCreate": {"allow": "status = DRAFT and author = actor", "fields": ["title", "note"]}
            },
            "Receipt": {"fields": {"id": "Id", "post": "Post", "by": "Member default actor", "at": "Time default now", "kind": "Text default \"published\"", "flag": "Bool"}, "rows": "true"}
        }
    })
}

fn source(form: Form, mode: Mode) -> String {
    match form {
        Form::A => text(mode),
        Form::ETs => format!("import {{ aip }} from '@aip/define';\nexport default aip`{}`;", text(mode)),
        Form::EPy => format!("from aip.define import aip\nSPEC = aip(\"\"\"{}\"\"\")", text(mode).replace('\\', "\\\\")),
        Form::HTs => format!("import {{ define }} from '@aip/define';\nexport const spec = define({});", host(mode)),
        Form::HPy => format!("from aip.define import define\nSPEC = define({})", host(mode)),
    }
}

fn facts(form: Form, mode: Mode) -> Value {
    load_str(&source(form, mode), form)
        .unwrap_or_else(|d| panic!("{form:?} {mode:?}: {:?}", d.iter().map(|d| format!("{} {}", d.code, d.msg)).collect::<Vec<_>>()))
        .execution
}

fn refused(form: Form, mode: Mode) -> Vec<&'static str> {
    load_str(&source(form, mode), form).err().unwrap_or_else(|| panic!("{form:?} {mode:?}: accepted")).iter().map(|d| d.code).collect()
}

#[test]
fn all_five_forms_read_the_same_defaults() {
    let expected = facts(Form::A, Mode::Good);
    for form in FORMS {
        let got = facts(form, Mode::Good);
        assert_eq!(got, expected, "{form:?}");
        assert_eq!(digest(&got), digest(&expected), "{form:?}: digest");
    }
    let fields = &expected["resources"]["Post"]["fields"];
    assert_eq!(fields["author"]["default"], json!({"actor": true}));
    assert_eq!(fields["status"]["default"], json!({"lit": "DRAFT"}));
    assert_eq!(fields["createdAt"]["default"], json!({"now": true}));
    assert_eq!(fields["views"]["default"], json!({"lit": 0}));
    assert_eq!(fields["tag"]["default"], json!({"lit": "plain"}));
    assert_eq!(fields["price"]["default"], json!({"lit": "1.50"}));
    assert_eq!(fields["pinned"]["default"], json!({"lit": false}));
    assert!(fields["note"].get("default").is_none(), "a field without a default has no key");
    assert!(fields["id"].get("default").is_none());
    assert!(fields["status"].get("databaseDefault").is_none(), "a server default is not a database default");
}

#[test]
fn a_defaulted_required_field_need_not_be_in_the_create_fields() {
    // author, status, createdAt, views, tag, price and pinned are required columns, none is listed in `fields`.
    let facts = facts(Form::A, Mode::Good);
    assert_eq!(facts["resources"]["Post"]["exposeCreate"]["fields"], json!(["note", "title"]));
}

#[test]
fn an_effect_create_gets_the_omitted_defaults_spelled_out() {
    for form in FORMS {
        let facts = facts(form, Mode::Good);
        let effect = &facts["resources"]["Post"]["transitions"]["publish"]["effects"][0];
        let values = effect["values"].as_object().unwrap();
        assert_eq!(values["by"], json!({"path": {"root": "actor", "segs": []}, "ty": "Ref<Member>"}), "{form:?}");
        assert_eq!(values["at"], json!({"now": true}), "{form:?}");
        assert_eq!(values["kind"], json!({"lit": "published"}), "{form:?}");
        assert_eq!(values["post"]["path"]["root"], "this", "{form:?}: the hand-written value stays");
    }
}

#[test]
fn a_hand_written_effect_value_wins_over_the_default() {
    let source = text(Mode::Good).replace("flag = true }", "flag = true; kind = \"manual\" }");
    let facts = load_str(&source, Form::A).unwrap().execution;
    assert_eq!(facts["resources"]["Post"]["transitions"]["publish"]["effects"][0]["values"]["kind"], json!({"lit": "manual"}));
}

#[test]
fn a_definition_without_default_keeps_facts_without_the_key() {
    let source = "actor Member\nresource Member { fields { id: Id; name: Text; at: Time default database } rows read when true expose create { allow true; fields name } }\n";
    let facts = load_str(source, Form::A).unwrap().execution;
    assert!(!facts.to_string().contains("\"default\""), "no default key anywhere when none is declared");
    assert_eq!(facts["resources"]["Member"]["fields"]["at"]["databaseDefault"], true, "database defaults are unchanged");
}

#[test]
fn a_defaulted_field_may_still_be_listed_so_the_caller_can_choose_it() {
    let facts = load_str(&text(Mode::Good).replace("fields title, note }", "fields title, note, status }"), Form::A).unwrap().execution;
    assert_eq!(facts["resources"]["Post"]["exposeCreate"]["fields"], json!(["note", "status", "title"]));
}

#[test]
fn a_required_field_without_a_default_must_still_be_listed() {
    let source = text(Mode::Good).replace("pinned: Bool default false", "pinned: Bool");
    let errors = load_str(&source, Form::A).err().expect("refused");
    assert!(errors.iter().any(|d| d.code == "DEF.MISSING_ITEM" && d.msg.contains("pinned")), "{errors:?}");
}

#[test]
fn every_misuse_is_refused_in_every_form() {
    let cases: [(Mode, &str); 11] = [
        (Mode::NowOnText, "DEF.BAD_DEFAULT"),
        (Mode::ActorOnText, "DEF.BAD_DEFAULT"),
        (Mode::ActorOnOtherRef, "DEF.BAD_DEFAULT"),
        (Mode::ActorNullable, "DEF.BAD_DEFAULT"),
        (Mode::LiteralMismatch, "DEF.BAD_DEFAULT"),
        (Mode::UnknownVariant, "DEF.BAD_DEFAULT"),
        (Mode::DefaultNull, "DEF.BAD_DEFAULT"),
        (Mode::OnId, "DEF.DEFAULT_NOT_ALLOWED"),
        (Mode::WithDatabaseDefault, "DEF.DEFAULT_NOT_ALLOWED"),
        (Mode::OutOfRange, "DEF.BAD_RANGE"),
        (Mode::DecimalScale, "DEF.BAD_DEFAULT"),
    ];
    for (mode, code) in cases {
        for form in FORMS {
            let got = refused(form, mode);
            assert!(got.contains(&code), "{form:?} {mode:?}: wanted {code}, got {got:?}");
        }
    }
}

#[test]
fn an_encrypted_field_cannot_carry_a_default() {
    // The encrypted modifier is refused in the compiler's own encryption pass before defaults are considered, either way the text is refused.
    for form in [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy] {
        let got = refused(form, Mode::Encrypted);
        assert!(got.contains(&"DEF.DEFAULT_NOT_ALLOWED"), "{form:?}: {got:?}");
    }
}

#[test]
fn a_default_on_an_input_or_parameter_is_refused() {
    let source = "actor Member\nresource Member { fields { id: Id; name: Text } rows read when true }\npredicate p(x: Int default 1) = x = 1\n";
    let errors = load_str(source, Form::A).err().expect("refused");
    assert!(errors.iter().any(|d| d.code == "DEF.DEFAULT_NOT_ALLOWED"), "{errors:?}");
}

#[test]
fn the_rest_create_schema_does_not_require_a_listed_defaulted_field() {
    use spike_v2_read::id_wire::IdWire;
    let source = "actor Member\nresource Member { fields { id: Id; name: Text } rows read when true }\n\
                  resource Note { fields { id: Id; owner: Member default actor; label: Text; pinned: Bool default false } rows read when true \
                  expose create { allow true; fields label, pinned } }\n";
    let facts = load_str(source, Form::A).unwrap_or_else(|d| panic!("{d:?}")).execution;
    let routes: Vec<spike_v6_transport::rest_transport::RestRoute> =
        serde_json::from_value(json!([{"kind": "create", "path": "/rest/notes", "resource": "Note"}])).unwrap();
    let openapi = spike_v6_transport::rest_openapi::generate(&routes, &facts, IdWire::DecimalString, false).unwrap();
    let body = &openapi["paths"]["/rest/notes"]["post"]["requestBody"]["content"]["application/json"]["schema"];
    assert_eq!(body["required"], json!(["label"]), "a defaulted field is optional in the REST create body: {body}");
    assert!(body["properties"].get("pinned").is_some(), "{body}");
    assert!(body["properties"].get("owner").is_none(), "an unlisted defaulted field is not offered: {body}");
}
