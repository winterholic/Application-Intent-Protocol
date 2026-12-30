# Native AIP PostgreSQL acceptance batch (exact 3734c5f)

Actual Rust/Cargo 1.98.1 and PG17.12 signed Debian snapshot, disposable synthetic loopback database at nondefault port 55433. Actual SQL confirms server and DB identity, stopped cleanly, source clean. Receipt has seven raw command/log/status groups.

- SEC-09: 36 execution encryption tests + 18 crypto tests PASS; 1 known ignored test in regular run. Direct sealed/opened runtime tests also passed among SEC-04 write group. Includes DEK winner, rollback, scoped key separation, KEK rewrap, authenticated cells, budget/promotion fences, persisted rekey restart, scope and journal.
- SEC-04: 27 direct write and 10 direct read tests PASS, including V3 approval/delegation, literal/patch reference policy locks, hidden created reference rollback, relation policy/filter/sort and reference cycles. No copied-reference transport roundtrip in this run.
- Migration gates: 14 PASS (encryption activation/DDL gate, history, previous online backfill/lock retry, new resource references).
- Large measurements: two 2,000,000 row native targets PASS. Constant backfill plan 89.5ms, apply 291.7ms, worst point read 237.1ms, 0 failed reads, 0 remaining nulls; conversion 2.881s, printed 2m nonnull values, measurement-only (no equality assertion). No concurrency write or restart/workflow compatibility claim.
- Explicitly executed known ignored `rekey_ref_change_after_select_is_rejected_by_cas_scope`: FAIL exit101, exact `ref=99 frame_changed=true raced=0`, stale selection rewrote cell and was not reported as raced. This is an actual blocker, not an unexpected infrastructure failure or a pass. The ignored occurrence in the regular suite is not counted as an executed pass.

**107 tests passed; one known counterexample explicitly failed.** No WBS promotion; no worker/broker/npm/production DB/release/remote changes.
