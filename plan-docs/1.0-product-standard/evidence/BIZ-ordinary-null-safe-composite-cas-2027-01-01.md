# Ordinary null-safe multi-field optimistic compare-and-set

Scoped positive actual evidence, BIZ-04/DATA-06 remain open; not a new product
feature, adapter or release claim.

- Current linked main f53e1c2fc0fefe4f1333fd83abd73886788bec4b, tree
  8b3a478eaea14c1eb6f1cb4a4d9fc12222e9cc70, Rust/Cargo 1.101.0,
  CLI SHA256 dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597.
  Later main 78a3331 only clarifies upsert authoring documentation and adds
  its separate manual diagnostic.
- Actual local PG17.12 UTF8, Node24.24.0, Python3.12.16; source SDKs,
  regenerated binding per profile and wire. Command:
  `node --test --test-concurrency=1 product/tests/manual/ordinary-null-safe-cas-baseline.test.mjs`
  with the existing test-owned PostgreSQL configuration.
- Original managed fixture blob f36dfa9ff9c474fb74e16577f21f5f861eff85b8:
  0/2 at a mistaken same-value patch assertion. The existing contract says
  a caller patch executes even at equal values (repeat unchanged is not
  allowed with patch/expect). Original native log SHA
  2517750fd48570e81bd10b37c8970ffab19e9f9851d640f260dba74e0b7b48cc.
  Corrected managed-only blob c2fddcbf05ffa840092fabad6e664bb898960e93:
  2/2 PASS, native SHA 90e01af1ba8fc2b5fa79d2ddc6bfa60dd591571bd1642222d94d676a6bbab1f2.
- Final cross-profile test blob 7933c73adf1c3a23161401c141eb33754bbb88ef:
  4/4 real managed/adopted PostgreSQL decimal/safe wire PASS in 10.076s,
  zero fail/cancel/skip/todo and zero non-system/non-public namespace residue.
  Native SHA 422cd05f7b4632fbd5302dbb0376ffb2d439df06a95882852d909405c8e62470.
  Private retained archive SHA
  eb9ad2bb8685b68dd8144704d1eef65999d6bab615c4c21d8df6e042a71094ce;
  includes all three runs and actual SQL/server receipts.

Ordinary Reading expects nullable memo and exact Decimal(8,2) amount. On
two independently started service instances, both attempt to update the same
initial null/null comparison: one winner, one WIRE.CONFLICT. The losing key
can be corrected by a generated Python request with the actual new expected
values. A later two-operation atomic bundle fails on a stale comparison of
the second field of its second row; the earlier row and journal/audit do not
change. Corrected same-key bundle clears both nullable values. Same-value
patch is an applied transition, but same-key replay does not write again.
After restart, generated Python reads and replay match direct SQL.
Each profile/wire ends rows (1,null,null,0), (2,null,null,0),
(3,null,3.00,0), four exact journal keys, five audits. Adopted physical tables
use varchar(12) and numeric(8,2); actual adoption businessDDL=[], original
physical columns and constraints unchanged across updates and restart.

The exact test-owned namespaces were checked absent before creation; cleanup
is only those exact names. No new default/ABI/authorization or runtime change.
The probe is not a new mandatory selector or a whole-item completion.
