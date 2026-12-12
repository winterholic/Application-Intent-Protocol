//! Conservative write footprint of normalized execution facts for external
//! schema adoption. Analyze all declared transitions (including internal and
//! compose-only ones), not just the public direct write routes.
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
pub(crate) struct WriteFootprint {
    creates: BTreeSet<String>,
    fields: BTreeMap<String, BTreeSet<String>>,
}

impl WriteFootprint {
    pub(crate) fn from_facts(facts: &Value) -> Self {
        let mut out = Self::default();
        for (resource, body) in facts["resources"].as_object().into_iter().flatten() {
            if body["exposeCreate"].is_object() {
                out.creates.insert(resource.clone());
                out.fields
                    .entry(resource.clone())
                    .or_default()
                    .extend(body["exposeCreate"]["fields"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned));
            }
            for transition in body["transitions"].as_object().into_iter().flatten().map(|(_, value)| value) {
                let fields = out.fields.entry(resource.clone()).or_default();
                fields.extend(transition["to"].as_object().into_iter().flatten().map(|(field, _)| field.clone()));
                fields.extend(transition["patch"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned));
                for effect in transition["effects"].as_array().into_iter().flatten() {
                    let create = effect["create"].as_str();
                    if let Some(target) = create {
                        out.creates.insert(target.to_owned());
                    }
                    if let Some(target) = create.or_else(|| effect["update"].as_str()) {
                        out.fields
                            .entry(target.to_owned())
                            .or_default()
                            .extend(effect["values"].as_object().into_iter().flatten().map(|(field, _)| field.clone()));
                    }
                }
            }
        }
        out
    }

    pub(crate) fn creates(&self, resource: &str) -> bool {
        self.creates.contains(resource)
    }

    pub(crate) fn assigns(&self, resource: &str, field: &str) -> bool {
        self.fields.get(resource).is_some_and(|fields| fields.contains(field))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn includes_cross_resource_effects_and_internal_transitions_without_claiming_delete_writes() {
        let facts = json!({"resources":{
            "Order":{"exposeCreate":{"fields":["title"]},"transitions":{
                "finish":{"to":{"state":{"lit":"done"}},"patch":["note"],"effects":[
                    {"create":"Receipt","values":{"owner":{"path":{"root":"this","segs":["owner"]}}}},
                    {"update":"Summary","match":{},"values":{"total":{"increment":1}}},
                    {"delete":"Draft","match":{"id":{"lit":1}}}
                ]}
            },"exposeApply":{"finish":{"internal":true}}},
            "Receipt":{"fields":{"id":{"databaseDefault":true},"owner":{},"computed":{"databaseDefault":true}}},
            "Summary":{},"Draft":{}
        }});
        let writes = WriteFootprint::from_facts(&facts);
        for field in ["title", "state", "note"] {
            assert!(writes.assigns("Order", field));
        }
        assert!(writes.creates("Order"));
        assert!(writes.creates("Receipt"));
        assert!(writes.assigns("Receipt", "owner"));
        assert!(!writes.assigns("Receipt", "id"));
        assert!(!writes.assigns("Receipt", "computed"));
        assert!(writes.assigns("Summary", "total"));
        assert!(!writes.creates("Summary"));
        assert!(!writes.creates("Draft"));
        assert!(!writes.assigns("Draft", "id"));
    }
}
