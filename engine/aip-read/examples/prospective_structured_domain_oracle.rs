//! Private JSON-line driver for an isolated prospective domain only.
//! No engine/service/DDL integration and no database connection. The native
//! harness independently exercises the generated check against PostgreSQL.
use serde_json::{json, Value};
use spike_v2_read::prospective_structured::{accepts, check_expression, worst_case_json_bytes};
use std::io::{self, BufRead};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    for line in io::stdin().lock().lines() {
        let case: Value = serde_json::from_str(&line?)?;
        let ty = case["ty"].as_str().ok_or("missing descriptor")?;
        let name = case["name"].as_str().ok_or("missing name")?;
        let raw = case["raw"].as_str().ok_or("missing raw JSON")?;
        // Only serde Value decoding and shape validation, not the transport's
        // strict duplicate-key/whole-request decoder.
        let value: Result<Value, _> = serde_json::from_str(raw);
        println!(
            "{}",
            json!({"name":name,"accepted":value.as_ref().is_ok_and(|v| accepts(ty,v)),
                   "check":check_expression(ty,"payload"),"maxWireBytes":worst_case_json_bytes(ty),"parseOk":value.is_ok()})
        );
    }
    Ok(())
}
