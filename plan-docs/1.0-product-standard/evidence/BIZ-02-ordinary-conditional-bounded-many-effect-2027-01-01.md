# BIZ-02 / BIZ-04: ordinary conditional bounded-many effect

Independent neutral first-party bounded iteration over linked rows, with
transaction failure and recovery. This proves an existing supported ordinary
workflow; general partial success, arbitrary branching/looping, Worker, MySQL
and full BIZ-02/BIZ-04/DATA-06 remain unproven. No new product/authority/API or
generator change.

- Exact linked f53e1c2fc0fefe4f1333fd83abd73886788bec4b tree
  8b3a478eaea14c1eb6f1cb4a4d9fc12222e9cc70, pinned Rust/Cargo1.101.0,
  CLI SHA256 dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597.
- Final exact checkout 7a3011fc9e466db6f0774168d86f9f5b0c3bd714 tree
  ca6106efb67f8b5af4f29a150277f23fc2dee65b. Intervening runtime-independent
  upsert doc/test and Python async-stream queue changes; Rust product source
  same as f53. Actual final current SDK sources used.
- Initial manual source blob 4d0b0dfb6f37772a996d2e505813f25099f82665,
  actual 4/4 PASS, zero residue, log SHA
  552921769d636d72df59e3c5a8eb5a66b1110c5e4daecf78e7cb65d76d7faa9d.
  Retained raw proof archive SHA
  244f6f9c84ec252d5365e9d9a8154b39d3640533e836306b09f3538d1db4217d.
- Final standard test path `product/tests/ordinary-bounded-many-effect-native.test.mjs`,
  blob f1da945b5d39a7b5e6ad901915ea36e5f6e99a06 (only test import paths
  adjusted from initial probe); consolidated independent manual nullable CAS
  blob 7933c73adf1c3a23161401c141eb33754bbb88ef.
- Actual final local command `node --test --test-concurrency=1 product/tests/ordinary-bounded-many-effect-native.test.mjs product/tests/manual/ordinary-null-safe-cas-baseline.test.mjs`
  using test-owned PG17.12 UTF8, Node24.24.0, Python3.12.16.
  8/8 PASS (4 bound-many + 4 independent CAS), 0 fail/cancel/skip/todo,
  16.194s, zero non-system/non-public schema residue; server stopped.
  Final native SHA 4f114c5c0ecc6e8fd459d643853d6657c94a646d5871c08fe659c4f1d1d4c686.
  Retained final exact receipt archive SHA a4f642269222c5211bcb3a9e61a4244958cc1466a18793f551d9ebd3150300a8.

## Ordinary workflow

An inspection batch closes a parent and updates qualifying linked measurement
rows using declared `update many ... maxRows 4 when this.review ...`.
No extension, app-side branching or second backend is used.

- Exactly four children over two parents accept together; five give
  WIRE.EFFECT_TARGET_MISSING, no partial parent/child/journal/audit writes.
- Late meter-state failure after valid bounded effect gives WIRE.INVALID_STATE
  and rolls back every effect. Corrected same-key bundle succeeds. A child
  value outside the declared Int bound gives WIRE.BAD_VALUE, no writes.
- Parent closes and changes severity/review; eligible children use prior
  severity and prior approval condition. False condition skips five linked
  children and eligible empty parent succeeds.
- Two independently started services race for one remaining parent, one
  definitive successful effect and one actual WIRE.INVALID_STATE loser;
  no duplicate child score increment. Generated Python replay after restart
  retains actual TS bundle receipts and every SQL row.
- Each final profile/wire has 7 parents, 14 child rows, meter zero; exact
  four committed keys and seven audits; unrelated/skipped/overflow rows
  preserved. Adopted physical columns and constraints unchanged and actual
  adoption businessDDL=[].

The mandatory SDK semantic E2E selector is additive; existing source-specific
and all earlier neutral selectors remain. The separate CAS diagnostic is
retained as manual to avoid duplicating a mandatory gate and records its prior
fixture misconception rather than calling it a runtime failure. Neither
probe changes checklist status or claims actual hosted/other-adapter passage.
