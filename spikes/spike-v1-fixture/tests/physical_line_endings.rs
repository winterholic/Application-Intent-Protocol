use spike_v1_fixture::{digest, load_str, Form};

const A: &str = r#"actor principal
// This comment must never hide the inventory declaration.
resource InventoryItem {
    fields { id: Id; label: Text(1..80) }
    rows read when true
    expose read {
        select id, label
        budget { rows 10; depth 1; deadline 1s; cost 100 }
    }
    docs { summary "first\rsecond" }
}
"#;

fn sources() -> Vec<(Form, String)> {
    // A is embedded as a literal host string, so its single backslash must be
    // escaped once for the host reader. Actual line separators are unchanged.
    let embedded = A.replace('\\', "\\\\");
    vec![
        (Form::A, A.into()),
        (
            Form::ETs,
            format!(
                "import {{ aip }} from \"@aip/define\";\nexport default aip\x60{embedded}\x60;\n"
            ),
        ),
        (
            Form::EPy,
            format!("from aip.define import aip\nSPEC = aip(\"\"\"{embedded}\"\"\")\n"),
        ),
        (
            Form::HTs,
            r#"import { define } from "@aip/define";
export default define({
    actor: "principal",
    // This comment must never hide the inventory declaration.
    resources: {
        InventoryItem: {
            fields: { id: "Id", label: "Text(1..80)" },
            rows: "true",
            read: {
                select: ["id", "label"],
                budget: { rows: 10, depth: 1, deadline: "1s", cost: 100 }
            },
            docs: { summary: "first\rsecond" }
        }
    }
});
"#
            .into(),
        ),
        (
            Form::HPy,
            r#"from aip.define import define
SPEC = define({
    "actor": "principal",
    # This comment must never hide the inventory declaration.
    "resources": {
        "InventoryItem": {
            "fields": {"id": "Id", "label": "Text(1..80)"},
            "rows": "true",
            "read": {
                "select": ["id", "label"],
                "budget": {"rows": 10, "depth": 1, "deadline": "1s", "cost": 100}
            },
            "docs": {"summary": "first\rsecond"}
        }
    }
})
"#
            .into(),
        ),
    ]
}

#[test]
fn physical_line_endings_preserve_the_same_read_contract_in_all_five_forms() {
    let canonical = load_str(A, Form::A).expect("canonical A definition");
    assert_eq!(
        canonical.execution["resources"]["InventoryItem"]["exposeRead"]["select"]["label"],
        "field"
    );
    assert_eq!(
        canonical.metadata["resource:InventoryItem"]["summary"],
        "first\rsecond"
    );
    for (form, source) in sources() {
        for ending in ["\n", "\r\n", "\r"] {
            let variant = source.replace('\n', ending);
            let actual = load_str(&variant, form)
                .unwrap_or_else(|errors| panic!("{form:?} line ending {ending:?}: {errors:?}"));
            assert_eq!(
                actual.execution, canonical.execution,
                "{form:?} line ending {ending:?}"
            );
            assert_eq!(digest(&actual.execution), digest(&canonical.execution));
            // A CR written as a literal escape, rather than as a physical
            // separator, keeps its original data value in all five forms.
            assert_eq!(actual.metadata, canonical.metadata);
        }
    }
}

#[test]
fn a_comment_cannot_swallow_an_unknown_declaration_on_cr_lines() {
    for ending in ["\n", "\r\n", "\r"] {
        let source =
            format!("actor principal{ending}// ordinary comment{ending}unknownThing{ending}");
        let errors = load_str(&source, Form::A)
            .err()
            .expect("unknown declaration must be rejected");
        assert_eq!(errors[0].code, "DEF.PARSE_UNKNOWN_DECL");
        assert_eq!((errors[0].span.line, errors[0].span.col), (3, 1));
    }
}

#[test]
fn physical_newlines_inside_an_aip_quoted_string_still_fail() {
    for ending in ["\n", "\r\n", "\r"] {
        let source = format!(
            "actor principal{ending}resource Item {{ fields {{ id: Id }} docs {{ summary \"a{ending}b\" }} }}"
        );
        let errors = load_str(&source, Form::A)
            .err()
            .expect("physical line break in a quoted string");
        assert_eq!(errors[0].code, "DEF.LEX_BAD_STRING");
        assert_eq!(errors[0].span.line, 2);
    }
}

#[test]
fn raw_source_ceiling_is_not_bypassed_by_removing_crlf_carriage_returns() {
    let raw = format!("actor principal\n{}", "\r\n".repeat(512 * 1024));
    let errors = load_str(&raw, Form::A)
        .err()
        .expect("raw source is over the byte ceiling");
    assert_eq!(errors[0].code, "DEF.SOURCE_TOO_LARGE");
}
