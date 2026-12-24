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

## 2026-12-24 local native follow-up

On the exact PR head `6cb086343037ca0c2a185c4a884a6df0692c0402`, the official Rust 1.98.1 compiler and Cargo built the full locked transport test successfully in 4m 51s, including the actual dependency graph. PostgreSQL 17.12 was independently installed in an isolated user directory from the signed Debian snapshot, initialized with synthetic local data, and verified by a SQL version query. The test executed but failed before any worker-backed HTTP assertion because every configured Node/Python server startup returned `ErrorKind::Other`; the no-worker control served the documented NOT_FOUND. A separate real Bubblewrap 0.12.0 capability probe failed with `NETLINK_ROUTE socket: Operation not permitted`. Native worker isolation has not been bypassed. This is a reproducible environment gate failure, not successful acceptance or proof of a runtime defect; native HTTP business-error assertions remain unverified. The modified test file is rustfmt-clean after formatting-only changes. Release and EXEC-08 acceptance remain blocked pending a capable isolated worker environment.

After applying only rustfmt changes, the complete locked native read-extension test binary rebuilt successfully (`cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test read_extensions --no-run`, 1m 57s) with both required test/admin database DSNs explicitly set to the isolated local cluster. This is compile evidence, not a passing HTTP test.
