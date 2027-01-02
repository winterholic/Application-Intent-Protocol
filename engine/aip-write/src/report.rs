//! BIZ-02: the opt-in failure report of a refused bulk `apply`.
//!
//! A synchronous bulk apply stays all or nothing, and without the option the judgment stops at the first refused target exactly as
//! before. A caller that sends `"report": "all"` asks the server to finish the judgment of every named target and list all of the
//! refused ones in the one refusal, so a 30-target request does not need one retry per bad target. Nothing is written either way.
//!
//! What is listed is only what a request for that one target alone would already have answered:
//! - a target the caller cannot see and a target that does not exist are the same `WIRE.MISSING_TARGET` entry (no existence oracle),
//! - a visible target the caller may not touch is `WIRE.FORBIDDEN` (the code, never the declared requirement),
//! - only a target that passed `allow` and `from` can carry `WIRE.RULE_REFUSED` with its declared `appCode` (BIZ-03), and
//!   `WIRE.INVALID_STATE` is the answer for one that passed `allow` but not `from`.
//!
//! The list is bounded by the declared `bulk maxRows`, because the target list itself is. The top-level `code` and `msg` are exactly
//! the answer the request would have had without the option; `failures` is an additional field. Whole-request refusals that have no
//! single culprit (bad request, bound exceeded, duplicate id, same-scope, delegation, effects, commit checks) carry no list.
//!
//! Order: the refused rows first, in the order the database judged them (`ORDER BY id`, so the first entry is the row the top-level
//! answer is about), then the targets nobody answered for (hidden or absent), in ascending id order.
//!
//! The list rides through the layers that already carry a [`Reject`] as a suffix `MARK nonce MARK json`. Only the public `/apply` path
//! with the option on (`Knobs::report_failures` and `report: "all"`) builds it. The nonce is random per process and never leaves it, so
//! a string a caller managed to get echoed into an ordinary message cannot pass for it; the transport takes the suffix off again, checks
//! its shape, and otherwise leaves the message exactly as it was.

use serde_json::{json, Map, Value};
use spike_v2_read::id_wire::{emit_entity_id, EntityId, IdWire};
use spike_v2_read::plan::Reject;

/// The request key.
pub const KEY: &str = "report";
/// Keys of a direct `apply` request that may carry the option.
pub const APPLY_KEYS: [&str; 6] = ["apply", "target", "values", "expect", "input", KEY];
/// Keys of a direct `apply` request for a path that does not offer the option.
pub const PLAIN_APPLY_KEYS: [&str; 5] = ["apply", "target", "values", "expect", "input"];

const MARK: char = '\u{1e}';

/// The declared `bulk maxRows` ceiling (`MAX_BULK_ROWS` of the definition checker): no valid list is longer.
const MAX_ENTRIES: usize = 10_000;

/// The codes a listed target can carry: exactly what the judgment of one target can answer.
const LISTED_CODES: [&str; 4] = ["WIRE.FORBIDDEN", "WIRE.INVALID_STATE", "WIRE.RULE_REFUSED", "WIRE.MISSING_TARGET"];

fn nonce() -> &'static str {
    use std::hash::{BuildHasher, Hasher};
    static NONCE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    NONCE.get_or_init(|| {
        // `RandomState` is keyed from the operating system, so the value cannot be guessed from outside the process.
        let word = |salt: u8| {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u8(salt);
            hasher.finish()
        };
        format!("{:016x}{:016x}", word(1), word(2))
    })
}

/// `Some(wire)` when the request asked for the full list; the wire is what the listed target ids are written in.
pub fn requested(request: &Map<String, Value>, wire: IdWire) -> Result<Option<IdWire>, Reject> {
    match request.get(KEY) {
        None => Ok(None),
        Some(Value::String(mode)) if mode == "all" => Ok(Some(wire)),
        Some(_) => Err(Reject { code: "WIRE.BAD_VALUE", msg: "report는 \"all\"만 받음".into() }),
    }
}

/// The refusals one judgment collected. Disabled (no option) it does nothing but hand the error back at once.
pub struct Failures {
    wire: Option<IdWire>,
    found: Vec<(EntityId, Reject)>,
}

impl Failures {
    pub fn new(wire: Option<IdWire>) -> Self {
        Self { wire, found: vec![] }
    }

    /// Without the option the refusal is returned as before and judgment stops; with it the refusal is kept and judgment goes on.
    pub fn refuse(&mut self, id: EntityId, error: Reject) -> Result<(), Reject> {
        if self.wire.is_none() {
            return Err(error);
        }
        self.found.push((id, error));
        Ok(())
    }

    /// Ends the judgment of the rows. `missing` are the named targets no visible row answered for. Returns the refusal when anything
    /// was collected; without the option (or with nothing refused) it returns `Ok` and changes nothing.
    pub fn finish(mut self, missing: &[EntityId], bulk: i64) -> Result<(), Reject> {
        let Some(wire) = self.wire else { return Ok(()) };
        if self.found.is_empty() && missing.is_empty() {
            return Ok(());
        }
        // Same top-level answer as without the option: the first refused row, else the missing count. The refused rows stay in the
        // order they were judged, so that row is also the first entry of the list.
        let top = match self.found.first() {
            Some((_, first)) => first.clone(),
            None => Reject { code: "WIRE.MISSING_TARGET", msg: format!("대상 {}개를 찾을 수 없음", missing.len()) },
        };
        let mut missing = missing.to_vec();
        missing.sort();
        for id in missing {
            self.found.push((id, Reject { code: "WIRE.MISSING_TARGET", msg: String::new() }));
        }
        self.found.truncate(usize::try_from(bulk.max(1)).unwrap_or(1).min(MAX_ENTRIES));
        let mut list = Vec::with_capacity(self.found.len());
        for (id, error) in &self.found {
            let mut entry = json!({"target": emit_entity_id(*id, wire)?, "code": error.code});
            if let Some((app_code, _)) = crate::refusal::untag(&error.msg).filter(|_| error.code == crate::refusal::CODE) {
                entry["appCode"] = json!(app_code);
            }
            list.push(entry);
        }
        Err(Reject { code: top.code, msg: format!("{}{MARK}{}{MARK}{}", top.msg, nonce(), Value::Array(list)) })
    }
}

/// The ordinary refusal and the failure list of a report refusal, or `None` for every other refusal (the message is then left as it
/// is). A suffix counts only when it carries this process's nonce and its list is well formed: a JSON array of at most
/// [`MAX_ENTRIES`] objects `{target, code[, appCode]}` whose `code` is one of [`LISTED_CODES`] and whose `appCode` (declared refusals
/// only) has the shape of a declared error name.
pub fn split(error: &Reject) -> Option<(Reject, Value)> {
    let (head, list) = error.msg.rsplit_once(MARK)?;
    let (message, carried) = head.rsplit_once(MARK)?;
    if carried != nonce() {
        return None;
    }
    let list: Value = serde_json::from_str(list).ok()?;
    well_formed(&list).then(|| (Reject { code: error.code, msg: message.to_string() }, list))
}

fn well_formed(list: &Value) -> bool {
    let Some(entries) = list.as_array().filter(|entries| !entries.is_empty() && entries.len() <= MAX_ENTRIES) else { return false };
    entries.iter().all(|entry| {
        let Some(entry) = entry.as_object().filter(|entry| entry.keys().all(|key| matches!(key.as_str(), "target" | "code" | "appCode"))) else {
            return false;
        };
        let target = entry.get("target").is_some_and(|target| target.is_string() || target.is_i64() || target.is_u64());
        let code = entry.get("code").and_then(Value::as_str).filter(|code| LISTED_CODES.contains(code));
        let app_code = match entry.get("appCode") {
            None => true,
            Some(name) => {
                code == Some("WIRE.RULE_REFUSED")
                    && name.as_str().is_some_and(|name| {
                        name.len() <= 48
                            && name.starts_with(|c: char| c.is_ascii_uppercase())
                            && name.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                    })
            }
        };
        target && code.is_some() && app_code
    })
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
