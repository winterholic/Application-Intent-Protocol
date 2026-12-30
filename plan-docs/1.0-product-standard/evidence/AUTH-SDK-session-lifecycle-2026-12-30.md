# AUTH-01 / AUTH-02 / AUTH-03 / SEC-02 / SDK-02 — SDK session observation and lifetime fencing

Base `4a8364ba7fcf567f535f39eee999d4d8445b4f02`; implementation candidate `1858c11dc0d301746ffd5d3345be8b4558038685`. Incremental SDK work; not server authentication acceptance.

## Implementation

- Public TS `checkSession()` and Python `check_session()` make a fresh server session observation and return verified actor ID and integer remaining lifetime. Existing `session()` remains the remembered identity lookup. Both SDKs enforce canonical actor identity and a positive safe integer lifetime; anonymous replies require null identity and lifetime.
- TypeScript uses a monotonic session deadline to cap read-cache storage and hits. Starting a fresh check clears cached reads; failure leaves caching disabled. Same-actor successful observation or renewal restores the observed deadline. No token parsing or client-side authorization decision replaces server authorization.
- Observed actor remapping advances the generation, rejects subsequent dispatch until the original actor is verified again, clears TS cache, cancels old TS subscriptions and fences stale reads. Unsettled write keys remain available for explicit recovery. TS exports the session information type and scope errors.
- Python write retries remain on the original dispatch generation, credential and contract. A valid receipt from same-actor renewal can settle the original key; observed principal remapping prevents settlement. Recovery passes stop across generation changes; no replay with a new key. Python managed request receipts also fence observed principal changes.
- Added integration regressions in existing SDK suites, a portable cross-language metadata/cache suite, source inventory and product documentation. No new provider, server-side session store, refresh endpoint or account lifecycle workflow.

## Executed evidence

- Exact copied TS session module, cache module and portable test file matched Git blob hashes 11b3e74f7de4a7705fd340103770d7cb0331e15d, 14ec97dabef2e810cfd992c70ac5027fd250ad5d, 51b3570ed1bc3869128a4bff9a38d9de15dd5ad5. The Python helper was extracted into a minimal module (1105 characters, FNV-1a fe85e565 matches candidate helper). Node 22.16.0 portable test: 4/4 test groups passed, including 32 shared session-envelope inputs evaluated by both SDK validators and three cache groups. TypeScript strict typecheck of the two modules passed.
- Exact extracted TS session-flow functions (2090 characters, FNV-1a 5d6b26ae) executed in an isolated harness with the real cache/session modules and a mock post function: coalesced check, failed-check cache disable, identity remap/stream abort, restored identity and stale completion checks passed.
- Exact extracted Python write-dispatch method (3572 characters, FNV-1a d2e6d44b) executed in a reduced harness with mocked post and receipt validators: five scenarios passed (normal, same-generation retry, renewal with lost receipt, same-actor renewal with successful receipt, remap with apparent success). Pending-key and credential assertions passed.
- The FNV values establish text-copy consistency only, not cryptographic provenance. GitHub DNS and Rust toolchain are unavailable locally. Full SDK import closure, native SDK suites, real service /session and database tests, live provider/revocation behavior, installed packages, hosted CI and independent acceptance review are not verified here.

No checklist DONE promotion, new release or provider contract claim. Release remains blocked.