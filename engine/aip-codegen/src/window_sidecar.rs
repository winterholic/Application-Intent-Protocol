//! Opt-in Python window request annotations. The canonical binding and the
//! existing runtime validator remain unchanged; this module delegates to it.
use crate::{
    aggregate_sidecar::{import_valid, py_type},
    canonical::{self, Base},
    python::snake,
    window_shape,
};
use serde_json::Value;
use spike_v1_fixture::contract_metadata::IdWire;
use std::{collections::BTreeSet, fmt::Write};

pub const VERSION: &str = "aip-window-request-sidecar/1";

pub fn generate(facts: &Value, wire: IdWire, binding_import: &str) -> Result<String, &'static str> {
    if !import_valid(binding_import) {
        return Err("BAD_WINDOW_BINDING_IMPORT");
    }
    let fingerprint = crate::contract_fingerprint_with_all_extensions(facts, wire);
    let mut body = String::new();
    for (resource, rf) in facts["resources"].as_object().into_iter().flatten() {
        let Some(shape) = window_shape(rf) else {
            continue;
        };
        // Match the union of declared partition keys in the existing TS
        // descriptor. Selected-window intersections remain runtime validated.
        let keys: BTreeSet<_> = shape.windows.iter().flat_map(|w| w.partition.iter()).collect();
        let mut fields = Vec::new();
        for key in keys {
            let ty = canonical::parse(facts, rf["fields"][key.as_str()]["ty"].as_str().ok_or("UNSUPPORTED_WINDOW_REQUEST_TYPE")?);
            if matches!(ty.base, Base::Other(_) | Base::List { .. } | Base::Record { .. } | Base::Json | Base::Float | Base::Int64)
                || ty.python(facts).is_none()
            {
                return Err("UNSUPPORTED_WINDOW_REQUEST_TYPE");
            }
            fields.push(format!("{key:?}: {}", py_type(facts, &ty)));
        }
        let rankings = shape.windows.iter().filter(|w| w.ranking).map(|w| format!("{:?}: int", w.name)).collect::<Vec<_>>();
        let func = format!("window_{}", snake(resource));
        writeln!(
            body,
            "{resource}WindowPartition = TypedDict(\"{resource}WindowPartition\", {{{}}}, total=False)\n{resource}WindowRankBounds = TypedDict(\"{resource}WindowRankBounds\", {{{}}}, total=False)",
            fields.join(", "),
            rankings.join(", ")
        )
        .unwrap();
        writeln!(
            body,
            "\ndef {func}(client: Client, *, window: list[_binding.{resource}WindowName], select: Optional[list[_binding.{resource}WindowField]] = None, partition: Optional[{resource}WindowPartition] = None, rank_at_most: Optional[{resource}WindowRankBounds] = None, limit: Optional[int] = None) -> list[_binding.{resource}WindowRow]:\n    return _binding.{func}(client, window=window, select=select, partition=cast(Optional[dict[str, Any]], partition), rank_at_most=cast(Optional[dict[str, int]], rank_at_most), limit=limit)\n"
        )
        .unwrap();
    }
    let mut out = format!(
        "# Generated local Python window request sidecar; {VERSION}. Do not edit.\nfrom __future__ import annotations\nimport {binding_import} as _binding\n"
    );
    if !body.is_empty() {
        if body.contains("Literal[") {
            out.push_str("from typing import Literal\n");
        }
        out.push_str("from typing import Any, Optional, TypedDict, cast\nfrom aip_sdk import Client\n");
    }
    writeln!(
        out,
        "WINDOW_REQUEST_SIDECAR_VERSION = {VERSION:?}\nCONTRACT_FINGERPRINT = {fingerprint:?}\nif _binding.CONTRACT_FINGERPRINT != CONTRACT_FINGERPRINT:\n    raise ValueError(\"Window request sidecar and binding fingerprint differ\")\n"
    )
    .unwrap();
    out.push_str(&body);
    Ok(out)
}
