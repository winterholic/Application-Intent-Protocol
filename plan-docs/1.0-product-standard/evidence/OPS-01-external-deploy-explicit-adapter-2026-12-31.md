# OPS-01 — external deployment explicit database adapter validation (2026-12-31)

Exact base f57451621819971feaa4906f613236a05a32a817, tree a56f0bc82734cf50df665176423df96b487ba7f4. Product runtime source remains identical to actual linked f6aeb568cf3f6b60a9537416946e57b3c63b1e53; immutable Linux CLI SHA256 7f79ba7c12996d01554a60ba958d8bd2cf774f79766c4256413a75574c900541.

## Reproduced gap

The packaged standalone app-deploy preflight runs definition-only service check after local operator config checks. Explicit database_adapter malformed string/type was accepted until the engine later resolved the operator config. Existing engine Adapter::parse_setting accepts only postgres/mysql/mariadb case-insensitively with Rust Unicode whitespace trim; Option<String> permits omission/null. This is literal syntax, not supported-runtime authority.

Actual direct static CLI service preflight (no --live; inert test-owned loopback DSN) **16/16** controls: omitted/null/postgres/uppercase + U+0085 trim accepted; empty/space/postgresql/sqlite/U+FEFF BOM/number/bool/array/object each BAD_CONFIG. Valid mysql/mariadb spellings reached existing DB_ADAPTER_MISMATCH against the deliberately PostgreSQL DSN; no MySQL/MariaDB support claimed. Actual log SHA256 90c499cf933f73ee156079c06bce26c892c7f2433ccfea0931c8b0842f34b05e.

Actual unchanged app-deploy wrapper with 17 additive regression cases: 7 PASS / 10 FAIL, exact malformed setting acceptance and CLI fake-engine invocation when invalid. Log SHA256 2917d49b842bb8c453d6f57683c5b5f3ee8b2805a3fa014f3e0ed33062f81976.

## Narrow implementation and actual regression

Standalone app-deploy pre-command validation now checks optional explicit database_adapter using the existing three spellings, Unicode White_Space equivalent to Rust trim (including U+0085, excluding BOM U+FEFF), ASCII case fold. Omitted/null accepted as previously, health/ready remain endpoint-only. Existing engine is sole owner of environment/DSN precedence, feature availability, support/MariaDB restrictions and actual live admission; no credential handling, auth, database authority, external mapping, DDL, SDK or wire behavior changed. Existing wrapper service-check/output path unchanged, no additional invocation or live connection.

Actual complete affected suite: node --test --test-concurrency=1 product/tests/app-deploy.test.mjs **104/104 PASS, zero fail/skip**, 5.048s. Includes all prior 87 plus 17 tests covering five command actions, valid optional/spellings, retained endpoint-only health and actual standalone wrapper CLI refusal before execution of the test-owned engine marker; valid positive invokes the marker. Log SHA256 99ca62a32b98db2432e1cf7957ee7783c601e85cbcabca57e71cafdcf73786b9. Fake engine marker evidence is wrapper execution only; actual canonical CLI checks above establish engine parity. No hosted or full RC claim; OPS-01 remains open.
