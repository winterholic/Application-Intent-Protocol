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

## Diagnostic-only correction and actual retained contract

Exact candidate 83ac6a775871aacfbae690a59e2283c29356ae92 tree
ca15aa1f5276e8be8804a6371562682ca7a15195, based on current
193cd862a1949ff5e244a0ebc32dedc81f4a0f87 tree
9badb1733c3219320e2badc698f592f0d64bee2d. Only compiler production source
`engine/aip-definition/src/sema.rs` blob
a1ab217487894115c35c0bca3b4be74feec813e4. The private diagnostic context
adds human help for conditional effect guard input rejection; no input is
added to its scope and no accepted execution facts or machine fields change.
Formal source tests assert the same code, span, scope, no accepted syntax and
ordinary unknown input behavior.

- Pinned Rust/Cargo1.101.0, actual locked/offline CLI incremental build PASS
  1m16s, immutable SHA256
  293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d.
  Build log SHA e2212ffbd4bc6cf9f11daab5e0510b5c95b6c6f75a163828134d1d4d51521e64.
  Attempted formal unit command `cargo test --locked --offline -j 2 -p spike-v1-fixture --lib conditional_effect_input_diagnostic_tests`
  could not execute because locked num-bigint-dig0.8.6 was not cached
  (exit101, unit log SHA 854a0ccf667c6310e5ab973b6ab01d3730301dd07f69e64c2e4ae9a59e1640eb).
  The later approved normal locked Cargo retrieval fetched the missing
  official dependencies, then actual pure `AIP_TEST_NO_DB=1`
  `cargo test --locked -j 1 -p spike-v1-fixture --lib conditional_effect_input_diagnostic_tests`
  ran both formal tests: 2/2 PASS, 0 fail/ignore, 16 unrelated tests filtered,
  24.83s compile/test, no duplicate CLI link. Retry log SHA
  675e8445d110f4cde105940b724511f6e3179f663dcfcc9e4ffa1e69dc0f4be0.
  This is targeted unit coverage, not a full workspace suite.
- Real candidate PG17.12 UTF8, both wires 2/2 PASS, no skips/failures/residue,
  same source fixture and unchanged existing SQL outcomes, 4.707s.
  Native log SHA 65b19bea62bc8d41bf491da5f484cee9f6baee43ad03104c5138684f1002fa9b.
  Paired six old/current actual diagnostics: every field and exit equal
  except `help`; help explains transition input is not available in
  conditional update `when` even if declared, and declaring again does not
  make it available. Existing generic code repair remains appended.
  Accepted ordinary control, unrelated missing input, and absent declaration
  actual old/new check exit/stdout/stderr byte-identical.
- All 182 historical definition source hashes exactly match the existing
  pinned corpus. Actual linked old/new both wire modes, normal generated TS
  and Python, five catalog modes (default/public/canonical/aggregate/write):
  2548/2548 exact paired outputs, zero differences. Matched all 364 execution
  digest entries, 1092 canonical and 1092 legacy fingerprint entries, 364
  legacy TS module hashes for the two current CLI-supported wire choices;
  zero old/current historical pin mismatches. No rebless, no pin edits.
  Actual corpus log SHA a8d6b5264f9d7c6baccab2a3c39d646c1f017945cbee4124aebbe4074734a30f,
  comparator SHA 6cc29b6e52d61aa10f1230b37a6c47d80167da7367f03d8f232235ff8884912a.

Private retained complete paired/build/native/comparator and successful
targeted formal unit receipt SHA256
6171968a34059c26be21b3d63ace8157888b93b483baf3726c5fdecfaa6b98bf.
Earlier pre-unit archive SHA
9ffc9a914c160fd9ea5dc630f2673b30cccf0c0ac642f1da2355dc90947eaf39
retained separately.
This is a diagnostic correction, not BIZ-01 capability completion; no
new semantics or authority widened. Standalone legacy-only wire/other
adapter native/hosted RC remains outside this proof.
