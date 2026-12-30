# AUTH-01 / AUTH-02 / AUTH-03 / DEFAULT — native verification continuation (2026-12-30)

Product source base `d349325ecf7a8db168ae10bbc9b50f31fed20e60`; test-only candidate `0d5996ed0136c5bf081379dd6dab162b8b1ed0c6`. Candidate modifies only the independent public CLI regression, not product implementation or a public contract. This supplements the preceding static-only receipt; no checklist state or release acceptance changes.

## Executed evidence

- Clean clone of exact main verified. Rust 1.98.1 (not the pinned 1.101 toolchain), locked offline dependency cache, default features. PostgreSQL 17.12 disposable explicit loopback fixture, dedicated test database and admin DSNs. No production DB/provider.
- `cargo test --locked --offline -p aip-service -p aip-auth -p aip-migrate --lib`: **195 passed, 0 failed, 1 existing ignored** (trace-ID explicit schema upgrade requires a built CLI and run-owned fixture). aip-auth 37/37, aip-migrate 20 passed + 1 ignored, aip-service 138/138. Both real PG auth binding/transaction tests passed. New static admission/default, empty path, OAuth metadata and four baseline default-profile tests passed.
- Initial native execution compiled but strict test DB configuration guard refused missing DSNs; second attempt failed 2 auth tests with explicit ConnectionRefused because its previous separately started fixture no longer existed in the command isolation. Corrected by starting and stopping the isolated PG daemon in the same command as Cargo. The 195-pass result is the corrected rerun (no test removals/skips).
- Standalone adapter-independent session policy Rust test: 2/2 passed (included in aip-migrate count above, not an additional product regression count).
- Node 24.24.0 portable TypeScript/Python session metadata + deadlines: `node --experimental-strip-types --test product/tests/session-lifecycle.test.mjs`: 4/4; TS existing transport session lifecycle `node --experimental-strip-types --test spikes/spike-v6-transport/client/session.test.ts`: 18/18.
- Python 3.12 focused `python3 -m unittest discover -s product/tests -p python_sdk_test.py -k session -v`: 17/17; `python3 -m unittest discover -s product/tests -p python_sdk_contract_test.py`: 5/5. Full Python suite initially 159/162 with 3 generator harness errors because no CLI was in the conventional target path and Cargo was not on PATH during that command. Full rerun pending; not accepted.
- Candidate CLI regression tests five invalid auth shapes and positive absent DB/key control, checks same redacted diagnostic preflight/serve for each compiled adapter. Default CLI full preflight suite is compiling; result pending (NOT_RUN as of this checkpoint).

## Scope boundary

UX0 and UX2 evidence concerns existing opt-in auth defaults, partial settings and diagnostic boundaries; no new account/token/API-key provider, authorization/ABI, storage, wire, frontend API or credential support claim. MySQL-feature build/actual MySQL session storage, real external IdP, full RC/hosted verification, toolchain pin and release gates remain unverified in this turn. Continue with full CLI regression and MySQL-feature static admission rather than marking acceptance. 
