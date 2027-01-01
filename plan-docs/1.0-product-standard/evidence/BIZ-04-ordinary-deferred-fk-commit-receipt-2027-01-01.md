# BIZ-04 / DATA-06 ordinary immediate and deferred FK definitive receipt

Independent actual local evidence for the existing WIRE.REFERENCE_CONFLICT
promise, including a physical PostgreSQL foreign key deferred until COMMIT.
No new product behavior, authority, schema compatibility, grammar or status
promotion; full BIZ-04/DATA-06/RC and other adapter acceptance remain open.

- Actual linked diagnostic candidate 83ac6a775871aacfbae690a59e2283c29356ae92
  tree ca15aa1f5276e8be8804a6371562682ca7a15195, Rust/Cargo1.101.0,
  SHA256 293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d.
  Production engine source exact current main b1cd4a8c98fd66af22ac8dbedd0f87f20ffa2397
  tree b3858313a0264316ed41016dfa8391a51efbfad4 (intervening Rust service
  test-only fixture change, current SDK source used).
- Initial independent manual probe blob
  8de7974a38e39ce4a48a15d405382c61b4b9510a, actual4/4 PASS,
  17.586s, zero residue; native SHA
  29270d991806146596d4136144ab23c778f7ba47f87203f744ce3619828d019e.
- Final required standard test
  `product/tests/ordinary-deferred-fk-transaction-native.test.mjs`
  blob 0f3c69fdf21e7f1085785e5034675dcc59311039. Exact current local
  Node24.24.0, Python3.12.16, PG17.12 UTF8; actual regenerated source
  SDK bindings, managed/adopted × safe/decimal. Command
  `node --test --test-concurrency=1 product/tests/ordinary-deferred-fk-transaction-native.test.mjs`
  actual4/4 PASS, 0 failures/skips/cancel/todo, 21.989s, zero
  non-system/non-public schema residue; PG stopped.
  Final native log SHA
  2b254a05b0042ace77377f51fcefad490f0d4f8a242b692fae215203a6de9fe5.

## Actual business behavior

An ordinary bundle first increments a meter, then retires a folder that has
one remaining linked item. The managed physical FK is not deferrable; adopted
physical FK is DEFERRABLE INITIALLY DEFERRED (verified exact catalog). Both
real SDKs receive WIRE.REFERENCE_CONFLICT, retry never, no pending request.
For the managed profile the message is the delete-stage refusal; for the
adopted profile it is the commit-stage refusal. The final test explicitly
asserts the physical source/deploy/infra schema names and constraint name
do not appear in either SDK receipt. Actual PG server log contains precisely
four rejected COMMIT statements across two adopted wires and two SDK
refusals per wire (log SHA
bc87e234d359716ece18ef78468ca96e3e37a479d4543869bb9ed4b715e76b2f).
No meter, folder, item, journal or audit change survives either error.

The same disputed key can be reused for a corrected bundle. With the
adopted deferred FK the parent-first, child-second retirement commits;
the managed immediate FK rejects that sequence and succeeds child-first.
Final SQL retains folder2/item21, meter1, exactly one journal key and three
audit rows, both wire modes/profiles. Generated Python replay after restart
matches the TS receipt and actual remaining rows. Adopted businessDDL=[]
and physical columns/constraints are unchanged through adoption and writes.

The new mandatory SDK semantic E2E selector is additive; all existing
required gates unchanged. The initial and final native raw evidence is
retained in private archive SHA256
81175f7f1da825225468724cd7f110385ba90c04c2c9ac31b67d13c50518c169.
Initial separate archive SHA256
5700782b3e0d95dfc3c8cfa70f989543c57b3129801e0b435a41678b16487bee.
