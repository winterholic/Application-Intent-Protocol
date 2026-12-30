//! Aggregate release spelling is independent of the five authoring containers.
use spike_v1_fixture::{digest, load_str, Form};
use serde_json::{json, Value};

fn text(release: &str, ty: &str) -> String {
    format!(
        r#"
actor principal
access parcelTotal = totalOfVisible(Batch)
resource Batch {{
  fields {{ id: Uuid }}
  rows read when true
  aggregate total: {ty} {{ source Parcel; sourceAccess parcelTotal; groupKey batch; callerFilter none; rowOutput none; release {release} }}
  expose read {{ select id, total; sort id; budget {{ rows 10; depth 1; deadline 1s; cost 100 }} }}
}}
resource Parcel {{ fields {{ id: Uuid; batch: Batch; quantity: Int; unitCost: Decimal(12,2) }} rows read when true }}
"#
    )
}

fn source(release: &str, ty: &str, form: Form) -> String {
    let spec = text(release, ty);
    let host = json!({
        "actor": "principal",
        "access": {"parcelTotal": {"totalOfVisible": "Batch"}},
        "resources": {
            "Batch": {
                "fields": {"id": "Uuid"}, "rows": "true",
                "aggregates": {"total": {
                    "type": ty, "source": "Parcel", "sourceAccess": "parcelTotal",
                    "groupKey": "batch", "callerFilter": "none", "rowOutput": "none", "release": release
                }},
                "read": {"select": ["id", "total"], "sort": ["id"], "budget": {"rows": 10, "depth": 1, "deadline": "1s", "cost": 100}}
            },
            "Parcel": {"fields": {"id": "Uuid", "batch": "Batch", "quantity": "Int", "unitCost": "Decimal(12,2)"}, "rows": "true"}
        }
    });
    match form {
        Form::A => spec,
        Form::ETs => format!("import {{ aip }} from '@aip/define'; export default aip`{spec}`;"),
        Form::EPy => format!("from aip.define import aip\nSPEC = aip(\"\"\"{spec}\"\"\")"),
        Form::HTs => format!("import {{ define }} from '@aip/define'; export const spec = define({host});"),
        Form::HPy => format!("from aip.define import define\nSPEC = define({host})"),
    }
}

const FORMS: [Form; 5] = [Form::A, Form::ETs, Form::EPy, Form::HTs, Form::HPy];

fn facts(release: &str, ty: &str, form: Form) -> Value {
    load_str(&source(release, ty, form), form).unwrap_or_else(|errors| panic!("{form:?} {release:?}: {errors:?}")).execution
}

#[test]
fn existing_compact_ordinary_aggregates_agree_in_all_forms() {
    for (release, ty) in [
        ("sum(quantity)", "Int"),
        ("min(quantity)", "Int?"),
        ("max(quantity)", "Int?"),
        ("avg(quantity)", "Decimal(16,2)?"),
        ("countDistinct(quantity)", "Int"),
        ("sumProduct(quantity,unitCost)", "Decimal(16,2)"),
        ("count", "Int"),
    ] {
        let expected = facts(release, ty, Form::A);
        for form in FORMS {
            let actual = facts(release, ty, form);
            assert_eq!(actual, expected, "{form:?} {release}");
            assert_eq!(digest(&actual), digest(&expected));
        }
    }
}

#[test]
fn whitespace_between_ordinary_aggregate_tokens_is_container_independent() {
    for (compact, spaced, ty) in [
        ("sum(quantity)", "sum ( quantity )", "Int"),
        ("min(quantity)", "min (quantity )", "Int?"),
        ("max(quantity)", "max( quantity )", "Int?"),
        ("avg(quantity)", "avg ( quantity)", "Decimal(16,2)?"),
        ("countDistinct(quantity)", "countDistinct  (quantity )", "Int"),
        ("sumProduct(quantity,unitCost)", "sumProduct ( quantity , unitCost )", "Decimal(16,2)"),
    ] {
        let expected = facts(compact, ty, Form::A);
        for form in FORMS {
            let actual = facts(spaced, ty, form);
            assert_eq!(actual, expected, "{form:?} {spaced}");
            assert_eq!(digest(&actual), digest(&expected));
        }
    }
}

#[test]
fn malformed_or_unknown_release_remains_rejected_in_all_forms() {
    for release in ["unknown ( quantity )", "sum(quantity,unitCost)", "sum(quantity) extra", "sum(quan tity)", "sum()", "sumProduct(quantity)"] {
        for form in FORMS {
            assert!(load_str(&source(release, "Int", form), form).is_err(), "{form:?} {release}");
        }
    }
}
