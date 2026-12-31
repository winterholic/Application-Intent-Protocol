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
    let mut has_ranking = false;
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
        let ranking_names = shape.windows.iter().filter(|w| w.ranking).map(|w| format!("{:?}", w.name)).collect::<Vec<_>>();
        has_ranking |= !ranking_names.is_empty();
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
            "\ndef {func}(client: Client, *, window: list[_binding.{resource}WindowName], select: Optional[list[_binding.{resource}WindowField]] = None, partition: Optional[{resource}WindowPartition] = None, rank_at_most: Optional[{resource}WindowRankBounds] = None, limit: Optional[int] = None) -> list[_binding.{resource}WindowRow]:"
        )
        .unwrap();
        let delegate = format!(
            "_binding.{func}(client, window=window, select=select, partition=cast(Optional[dict[str, Any]], partition), rank_at_most=cast(Optional[dict[str, int]], rank_at_most), limit=limit)"
        );
        if ranking_names.is_empty() {
            writeln!(body, "    return {delegate}\n").unwrap();
        } else {
            // The ordinary binding snapshots and validates the request and
            // response shape. Keep a separate plain copy of the original
            // caller bounds before I/O, then check rankings only, not sums.
            writeln!(body, "    bounds = dict(cast(dict[str, int], rank_at_most)) if type(rank_at_most) is dict else {{}}\n    rows = {delegate}\n    for row in rows:\n        values = cast(dict[str, Any], row)\n        for name in [{}]:\n            if name in values:\n                rank = values[name]\n                if type(rank) is not int or rank < 1 or (name in bounds and rank > bounds[name]):\n                    raise AipError(\"CLIENT.PROTOCOL_ERROR\", \"Window ranking does not match the requested bound\")\n    return rows\n", ranking_names.join(", ")).unwrap();
        }
    }
    let mut out = format!(
        "# Generated local Python window request sidecar; {VERSION}. Do not edit.\nfrom __future__ import annotations\nimport {binding_import} as _binding\n"
    );
    if !body.is_empty() {
        if body.contains("Literal[") {
            out.push_str("from typing import Literal\n");
        }
        out.push_str("from typing import Any, Optional, TypedDict, cast\n");
        out.push_str(if has_ranking { "from aip_sdk import AipError, Client\n" } else { "from aip_sdk import Client\n" });
    }
    writeln!(
        out,
        "WINDOW_REQUEST_SIDECAR_VERSION = {VERSION:?}\nCONTRACT_FINGERPRINT = {fingerprint:?}\nif _binding.CONTRACT_FINGERPRINT != CONTRACT_FINGERPRINT:\n    raise ValueError(\"Window request sidecar and binding fingerprint differ\")\n"
    )
    .unwrap();
    out.push_str(&body);
    Ok(out)
}
