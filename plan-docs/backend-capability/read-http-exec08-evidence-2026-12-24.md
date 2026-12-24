# EXEC-08 read HTTP acceptance candidate, 2026-12-24

Base main f3cccae85fd6dd825355f4ebde785af1201189e3. The target test and fixture blobs and five relevant implementation blobs matched the inspected checkout. Existing read HTTP integration tests covered success/auth/typed input/output/deadline/infrastructure codes, but did not execute a declared read extension intentionally refusing, using malformed refusal metadata, throwing an uncaught private exception, or exiting abruptly with private stderr. Existing read-operation and write/SDK/durable fixtures are separate contracts.

The existing PostgreSQL HTTP test now adds one server per existing Node/Python and SafeNumber/DecimalString combination, using four cloned read declarations with the same input/output/access semantics. Business refusal calls the actual authorized aggregate first, then deliberately rejects. The other cases synthesize invalid business metadata, an arbitrary private exception, and abrupt worker exit with private stderr. The oracle requires the appropriate classification, retry metadata, nonempty and well-formed request correlation, an exact safe envelope field set, intentional business text only, and no private sentinel, source path or traceback. A valid subsequent read proves the worker-process failure does not poison the next request. Existing DB-unavailable and unauthorized ctx checks now also validate the failure envelope. No production runtime, public wire, ABI, policy or fingerprint semantics changed; this is test-only fixture coverage.

Actual local validation:
- Node syntax and Python AST checks passed.
- The exact current Node/Python worker bootstraps accepted four real IPC invocations each (8/8), including the simulated aggregate reply, raw valid/invalid rejection metadata, private exception frames, and abrupt exit with stderr sentinel. This proves the fixture reaches worker outcomes; it deliberately does not claim HTTP redaction or typed server failure projection.
- Existing real dual-runtime WorkerJsonParityTest passed (1/1, 5.026s).

Native gate (NOT RUN here; cargo/rustc/rustfmt and PostgreSQL unavailable):
```
cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test read_extensions \
  read_extensions_cross_http_auth_contract_wire_and_worker_boundaries -- --nocapture
```
Run on a capable checkout with the existing test PostgreSQL URL and supported worker launch environment. The existing macOS platform job already includes this test file; normal Verify also exercises transport tests. Do not mark EXEC-08 DONE based solely on IPC fixtures or unexecuted native source. Retain RELEASE_BLOCKED and exact WBS acceptance counts.
