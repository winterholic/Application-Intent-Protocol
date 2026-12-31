//! Local-only authoring projection for standalone aggregate request shapes.
//! It is not used in the deployed public declarations or contract fingerprints.
use crate::canonical;
use serde_json::{json, Map, Value};
use spike_v1_fixture::contract_metadata::IdWire;

pub const VERSION: &str = "aip-aggregate-requests/1";

/// The standalone planner accepts only direct source-field filters from
/// exposeRead; not its root-only aggregate, relation, fullText or sameChild
/// forms. Return None if even the filter member is not available. A present
/// empty vector means a filter array is allowed but has no valid conditions.
/// This same ordered extraction drives the existing Python Decimal helper.
pub(crate) fn direct_filter_entries<'a>(facts: &'a Value, declaration: &Value) -> Option<Vec<(&'a str, &'a str, &'a str)>> {
    if declaration["callerFilter"] != "read" {
        return None;
    }
    let source = &facts["resources"][declaration["source"].as_str()?];
    let read = &source["exposeRead"];
    if !read.is_object() {
        return None;
    }
    Some(
        read["filter"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|entry| {
                let (field, op) = entry.rsplit_once('.')?;
                if field.contains('.') || op == "fullText" {
                    return None;
                }
                let ty = source["fields"][field]["ty"].as_str()?;
                Some((field, op, ty.trim_end_matches('?')))
            })
            .collect(),
    )
}

/// A new, explicitly selected local authoring surface. Every named input is
/// required even if nullable; an empty input object may be omitted. Output
/// and filter operands use the same canonical wire-type renderer as SDK
/// metadata. No policy expressions, source/guard names, private aggregates,
/// worker names or runtime authorization decisions enter this projection.
pub fn descriptors(facts: &Value, wire: IdWire) -> Value {
    let mut requests = Map::new();
    for (resource, body) in facts["resources"].as_object().into_iter().flatten() {
        for name in body["exposeAggregates"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let declaration = &body["aggregates"][name];
            let Some(ty) = declaration["ty"].as_str() else { continue };
            let input = canonical::side(facts, &declaration["input"], wire);
            let direct_entries = direct_filter_entries(facts, declaration);
            let member_allowed = direct_entries.is_some();
            let direct: Map<String, Value> = direct_entries
                .into_iter()
                .flatten()
                .map(|(field, op, ty)| {
                    let scalar = canonical::parse(facts, ty).non_null().json(wire);
                    let value = match op {
                        "in" => json!({"kind":"List","json":"array","nullable":false,"element":scalar}),
                        "isNull" => canonical::parse(facts, "Bool").json(wire),
                        _ => scalar,
                    };
                    (format!("{field}.{op}"), json!({"field":field,"op":op,"value":value}))
                })
                .collect();
            let or_groups_allowed = !direct.is_empty();
            requests.insert(
                format!("{resource}.{name}"),
                json!({
                    "inputRequired":input.as_object().is_some_and(|fields| !fields.is_empty()),
                    "input":input,
                    "output":canonical::parse(facts, ty).json(wire),
                    "filter":{
                        "mode":declaration["callerFilter"],
                        "memberAllowed":member_allowed,
                        "orGroupsAllowed":or_groups_allowed,
                        "direct":direct
                    }
                }),
            );
        }
    }
    Value::Object(requests)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_extraction_preserves_generator_order_and_distinguishes_absent_and_empty() {
        let facts = json!({"resources":{
            "Sample":{"fields":{"label":{"ty":"Text"},"note":{"ty":"Text?"},"id":{"ty":"Id<Sample>"}},
                "exposeRead":{"filter":["note.isNull","label.fullText","relation.name.eq","id.in","measure.gte","label.prefix"]}},
            "Empty":{"fields":{"label":{"ty":"Text"}},"exposeRead":{"filter":[]}},
            "Raw":{"fields":{"label":{"ty":"Text"}}}
        }});
        let declaration = json!({"callerFilter":"read","source":"Sample"});
        assert_eq!(
            direct_filter_entries(&facts, &declaration),
            Some(vec![("note", "isNull", "Text"), ("id", "in", "Id<Sample>"), ("label", "prefix", "Text")])
        );
        assert_eq!(direct_filter_entries(&facts, &json!({"callerFilter":"read","source":"Empty"})), Some(vec![]));
        assert_eq!(direct_filter_entries(&facts, &json!({"callerFilter":"read","source":"Raw"})), None);
        assert_eq!(direct_filter_entries(&facts, &json!({"callerFilter":"none","source":"Sample"})), None);
    }
}
