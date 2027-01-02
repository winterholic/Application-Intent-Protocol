//! BIZ-03: the `require ... else NAME` items of an `operation read|job`, evaluated once at admission.
//!
//! They run only after the operation's `allow` plan said yes, so an unauthorized caller keeps seeing `WIRE.ACCESS_DENIED` and
//! never learns a declared error name. They are not repeated at later re-authorization points (after the worker ran, while a job
//! runs): those only ask whether the caller may still proceed, not whether a business precondition held at the start.
use serde_json::Value;
use spike_v2_read::{
    id_wire::IdWire,
    plan::{Caller, Reject},
};
use std::cell::RefCell;
use tokio_postgres::{types::ToSql, GenericClient};

tokio::task_local! {
    /// The declared refusal of the request being served. The job admission path returns `&'static str` codes, which cannot carry
    /// `appCode` and `msg`, so the refusal waits here until the request handler shapes the response.
    static REFUSAL: RefCell<Option<Reject>>;
}

pub(crate) const CODE: &str = spike_v3_write::refusal::CODE;

/// Runs `future` with a slot for a declared refusal and returns that refusal next to the result.
pub(crate) async fn scoped<F: std::future::Future>(future: F) -> (F::Output, Option<Reject>) {
    REFUSAL
        .scope(RefCell::new(None), async {
            let output = future.await;
            (output, REFUSAL.with(|slot| slot.borrow_mut().take()))
        })
        .await
}

/// Keeps a refusal for [`scoped`] and returns its wire code; any other failure keeps its own code. Outside a `scoped` request (a
/// trigger admits its job without a caller) the code alone travels.
pub(crate) fn stash(error: Reject) -> &'static str {
    if error.code != CODE {
        return error.code;
    }
    let _ = REFUSAL.try_with(|slot| *slot.borrow_mut() = Some(error));
    CODE
}

/// The response body of a declared refusal.
pub(crate) fn failure(error: &Reject) -> Value {
    spike_v3_write::refusal::wire_failure(error).unwrap_or_else(|| serde_json::json!({"ok": false, "code": error.code}))
}

/// `Ok` when the operation declares no requirement or all hold; `RULE_REFUSED` (tagged) for the first false one in declaration order.
pub(crate) async fn check(db: &impl GenericClient, facts: &Value, name: &str, input: &Value, caller: &Caller, wire: IdWire) -> Result<(), Reject> {
    let Some(requirements) = spike_v2_read::plan::plan_operation_requirements(facts, name, input, caller, wire)? else {
        return Ok(());
    };
    let plan = &requirements.plan;
    let params: Vec<&(dyn ToSql + Sync)> = plan.params.iter().map(|value| value as _).collect();
    let unavailable = || Reject { code: "WIRE.DB_UNAVAILABLE", msg: "operation 업무 조건 평가 실패".into() };
    let row = crate::budget::timeout(crate::server::DB_PREFLIGHT_TIMEOUT, db.query_one(&plan.sql, &params)).await.map_err(|_| unavailable())?.map_err(|_| unavailable())?;
    let mut flags = Vec::with_capacity(requirements.errors.len());
    for i in 0..requirements.errors.len() {
        flags.push(row.try_get::<_, Option<bool>>(i).map_err(|_| unavailable())?);
    }
    match requirements.first_failed(|i| flags[i]) {
        Some(error) => Err(spike_v3_write::refusal::declared(facts, error)),
        None => Ok(()),
    }
}
