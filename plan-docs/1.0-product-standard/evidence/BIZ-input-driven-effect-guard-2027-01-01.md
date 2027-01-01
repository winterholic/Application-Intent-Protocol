# Ordinary input-driven conditional effect capability baseline

Actual scoped baseline for BIZ-01, not whole-feature acceptance. Existing
runtime support is unchanged; input in `when` is unavailable.

- Exact linked f53e1c2fc0fefe4f1333fd83abd73886788bec4b tree
  8b3a478eaea14c1eb6f1cb4a4d9fc12222e9cc70, SHA256
  dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597;
  exact current SDK checkout 7a3011fc9e466db6f0774168d86f9f5b0c3bd714
  tree ca6106efb67f8b5af4f29a150277f23fc2dee65b, Rust runtime unchanged.
- Actual test source blob f7a5727c57dbbc2c8f75ee3599106dcdd488b60d;
  `node --test --test-concurrency=1 product/tests/manual/ordinary-input-driven-effect-guard-baseline.test.mjs`,
  real PG17.12 UTF8, Node24.24.0/Python3.12.16. 2/2 PASS observation
  (decimal/safe), 0 fail/cancel/skip/todo, 3.198s, zero schema residue and
  PG stopped.
- Three variants of the same ordinary declared numeric input in a conditional
  update guard: bare input comparison, ordinary visible field comparison and
  conjunction with an ordinary row flag. Actual compiler rejects all six
  checks as DEF.INVALID_DEFINITION, inner DEF.UNKNOWN_FIELD at line12
  columns22/38/43, scope resource Batch > transition issue > update Sample.
  Message `input에 amount 없음`; generic repair advice says declare the
  field although it is already declared in the transition.
- Real supported control definition from/allow and conditional effect
  arithmetic uses the declared input; guard only uses an ordinary row flag.
  Invalid amount/rule/state reject with WIRE.BAD_VALUE/FORBIDDEN/INVALID_STATE
  and no SQL or journal changes. TS then issues amount3 on the true flag
  resource, generated Python issues amount2 on false flag. Final quotas
  5/6/1 and scores 5/2/2, exactly keys py-issue and ts-issue; same-key replay
  does not change SQL.
- Native log SHA
  77cb88c96c0b9978c293e30906f846c9008e0f2574571c37e9782e02a79b1004;
  private retained archive SHA
  1136d6b9ceb8bf6bb39a23e31c8a2a5be4db693d1cd60f32d9511be7832bb9bf.

The limitation is an established compiler scope decision, as the historical
expr_arith test explicitly documents. See [pending decision](../../decisions/BIZ-input-driven-effect-guard-2027-01-01.md).
The observed existing diagnostic can be improved without accepting the
unsupported definition or changing its machine code; no feature expansion,
authority change, MySQL or hosted runtime claim.
