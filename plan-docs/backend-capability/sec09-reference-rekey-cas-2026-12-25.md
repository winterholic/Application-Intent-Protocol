# SEC-09 reference-scope rekey CAS regression — 2026-12-25 KST

## Reproduced and corrected
On PostgreSQL 17.12 the formerly ignored exact row-lock regression failed before the fix (ref=99, frame_changed=true, raced=0). A reference change between the selection and update could allow a rekey CAS to modify a ciphertext cell outside its declared reference scope. Bind the reference target to the declaration-derived and schema-verified physical reference column. Apply the predicate to the scoped sweep and update CAS, retain full old-frame verification so a moved frame blocks retirement, and fail closed before lease acquisition when binding is absent/invalid. The bound reference checkpoint uses v3 identity; existing service target v2 identity remains unchanged. The operational rekey gate remains closed.

## Actual native verification (synthetic isolated DB, not production)
- PostgreSQL 17.12, official Rust/Cargo 1.98.1, locked dependencies.
- The formerly ignored regression ran and passed, including the added remaining-old-frame assertion. It is included in the 39 execution tests below, not counted twice.
- Six selected encryption execution binaries: 39 passed, 0 failed, 0 ignored (includes all 13 rekey tests).
- `cargo test -p aip-service --test encryption_runtime_test --locked -- --test-threads=1`: 25 passed, 0 failed, 0 ignored. Initial offline dependency cache miss was resolved via the normal locked Cargo dependency fetch; production service compiled, and the actual inventory selector and operational gate tests passed.
- Total: 64 distinct relevant tests. PostgreSQL stopped cleanly. Exact tested source blob identities:
  - `crates/aip-execution/src/rekey.rs`: `67bdc3acfc986bfbce79be18a7c671ca69c170cf`
  - `crates/aip-execution/tests/encryption_rekey.rs`: `a9b0be632e35d5a23019c529279342d48e3bb84d`
  - `crates/aip-service/src/encryption_runtime.rs`: `99c2a04318d0f754f0dc3369d4653715e01b2246`
  - `crates/aip-service/tests/encryption_runtime_test.rs`: `c40f8ba4e45b03520996fa010580957245fa622a`

This is targeted security evidence, not full workspace CI, release readiness, external provider or production DB validation, or a SEC-09/WBS DONE promotion. No public schema/wire change or operational gate opening.
