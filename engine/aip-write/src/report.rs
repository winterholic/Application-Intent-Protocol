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
//! The list rides through the layers that already carry a [`Reject`] as a JSON suffix after a control character the ordinary
//! messages never contain. Only the public `/apply` path (`Knobs::report_failures`) can produce it, and the transport splits it
//! off again before anything is sent.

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
        // Same top-level answer as without the option: the first refused row, else the missing count.
        let top = match self.found.first() {
            Some((_, first)) => first.clone(),
            None => Reject { code: "WIRE.MISSING_TARGET", msg: format!("대상 {}개를 찾을 수 없음", missing.len()) },
        };
        for id in missing {
            self.found.push((*id, Reject { code: "WIRE.MISSING_TARGET", msg: String::new() }));
        }
        self.found.sort_by_key(|(id, _)| *id);
        self.found.truncate(usize::try_from(bulk.max(1)).unwrap_or(1));
        let mut list = Vec::with_capacity(self.found.len());
        for (id, error) in &self.found {
            let mut entry = json!({"target": emit_entity_id(*id, wire)?, "code": error.code});
            if let Some((app_code, _)) = crate::refusal::untag(&error.msg).filter(|_| error.code == crate::refusal::CODE) {
                entry["appCode"] = json!(app_code);
            }
            list.push(entry);
        }
        Err(Reject { code: top.code, msg: format!("{}{MARK}{}", top.msg, Value::Array(list)) })
    }
}

/// The ordinary refusal and the failure list of a report refusal, or `None` for every other refusal. A suffix that does not parse
/// as a list is dropped, so a malformed one fails closed to the plain refusal.
pub fn split(error: &Reject) -> Option<(Reject, Option<Value>)> {
    let (message, list) = error.msg.split_once(MARK)?;
    let list = serde_json::from_str::<Value>(list).ok().filter(|list| list.is_array());
    Some((Reject { code: error.code, msg: message.to_string() }, list))
}

#[cfg(test)]
#[path = "report_tests.rs"]
mod tests;
