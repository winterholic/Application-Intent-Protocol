//! BIZ-01 (design D-C, effect half): the `when` guard of any transition effect kind, on the write side.
//!
//! The compiler writes `"when": <condition>` on an effect object (create, update, delete or notify) only when the definition declared
//! one. Before the transition changes anything, the guard is evaluated once per judged target row, in the same locked statement family
//! as the policy, against the row's pre-transition state plus the validated declared `input` (already bound as parameters, never
//! concatenated). The result is the list of rows for which the effect runs; a false guard skips only that effect for that row.
//! `allow`, `from`, budgets and the rollback on a later failure are decided before or after this step and are not touched by it.
//! An effect without `when` takes no statement here, so its SQL is byte-identical to before.

use super::*;

/// Rows whose guard is true, plus a JSON snapshot of every judged row before the transition (used by an update's guarded values).
pub(super) struct Resolved {
    pub eligible: Vec<EntityId>,
    /// Each element is `to_jsonb(t)::text` of one judged row, in id order. Empty unless the caller asked (`want_rows`).
    pub pre_rows: Vec<String>,
}

/// Evaluate `condition` for each row of `change`. `require_mutated_targets` keeps the existing guarantee that every judged row is
/// still present, locked and visible to the guard statement. `want_rows` asks for the row snapshots; only an update effect with a guard
/// reads them, so create, delete and notify guards skip serializing every judged row.
#[allow(clippy::too_many_arguments)]
pub(super) async fn resolve(
    tx: &Transaction<'_>,
    facts: &Value,
    res: &str,
    tr: &str,
    change: &[EntityId],
    condition: &Value,
    caller: &Caller,
    knobs: &Knobs,
    input: Option<&ApplyInput>,
    want_rows: bool,
) -> Result<Resolved, Reject> {
    if change.is_empty() {
        return Ok(Resolved { eligible: Vec::new(), pre_rows: Vec::new() });
    }
    let mut cx = Ctx::new(facts, caller.actor_id, &caller.now);
    // Keep the same row-read locking contract as transition policy evaluation. A pre-state guard can
    // read actor/reference/exists rows; SERIALIZABLE is separately selected for guards that need absence.
    cx.lock_reads = !knobs.skip_policy_lock;
    let env = Env { this: Some(("t".into(), res.to_string())), input: input_handles(&mut cx, input), ..Default::default() };
    let condition = cx.cond(condition, &env).map_err(internal)?;
    let ids = cx.params.bind(Some(id_array(change)), id_array_cast(facts, res));
    let snapshot = if want_rows { "to_jsonb(t)::text" } else { "NULL::text" };
    let sql = format!(
        "SELECT t.id, ({condition}) IS TRUE AS enabled, {snapshot} FROM {} t WHERE t.id = ANY({ids}) ORDER BY t.id{}",
        table(res),
        row_lock(facts, res, &[tr])
    );
    let rows = typed_query(tx, &sql, &cx.params.values).await.map_err(|error| write_err("전이 효과 조건", error))?;
    let selected = rows.iter().map(|row| row.get::<_, EntityId>(0)).collect::<Vec<_>>();
    require_mutated_targets(change, &selected)?;
    Ok(Resolved {
        eligible: rows.iter().filter(|row| row.get::<_, bool>(1)).map(|row| row.get(0)).collect(),
        pre_rows: if want_rows { rows.iter().map(|row| row.get::<_, String>(2)).collect() } else { Vec::new() },
    })
}
