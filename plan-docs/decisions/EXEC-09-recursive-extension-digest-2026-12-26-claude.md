# EXEC-09: recursive extension bundle digest (2026-12-26, claude)

Status: implemented on both relational adapters. Founder approved the recommended design of memo `exec-managed-extension-boundaries-2026-12-26-claude.md` finding 1 on 2026-12-26.

## Problem
The managed-execution implementation digest (stored with every durable job at acceptance and compared at every claim, effect and settlement step) hashed only top-level `*.mjs`/`*.py` files of the extension directory. A change to a nested helper (`lib/math.mjs`, `pylib/mathx.py`) was not reported as `WIRE.IMPLEMENTATION_CHANGED`, so a retry could run different bytes than the attempt accepted. PRINCIPLES gate: realises 7 (official extensions keep control) and 4 (verifiable), narrows nothing for callers, adds no author-written syntax.

## Chosen design
`spike_v6_transport::relational_jobs::extension_file_digests(dir)` is the single implementation used by PostgreSQL (`durable::bundle`) and MySQL (`MysqlJobs::bundle`). It walks the canonical directory recursively and hashes `.mjs`, `.js`, `.cjs`, `.json`, `.py` files named by their relative `/` path. Skipped: `node_modules`, `__pycache__`, dot-directories, other extensions, directory symlinks. A file symlink whose target leaves the directory is `WIRE.IMPLEMENTATION_CHANGED`. Bounds: 32 MiB total, 4096 files, 16 levels, else `WIRE.COST_EXCEEDED`. Salts: PostgreSQL `aip-managed-execution/1` to `/2` (`MANAGED_EXECUTION_SALT`), MySQL `aip-mysql-managed-execution/1` to `/2`.

## Alternatives
- Keep and document (rejected: silent code drift on retry).
- Lock manifest (rejected: a second source of truth that authors must keep in step; deferred until package integrity, EXEC-12, needs it).
- Hash `node_modules`/site-packages (rejected: unbounded size; remains the deployer's immutable-install duty).
- Add the extension directory to Python `sys.path` (rejected: changes the worker ABI digest and surface). Python siblings keep the documented `importlib.util.spec_from_file_location` pattern (`product/MANAGED-EXECUTION.md`).

## Compatibility
The digest value of every deployment changes once. Jobs accepted (QUEUED, retry-wait, RUNNING) before the upgrade fail once with `WIRE.IMPLEMENTATION_CHANGED` even when no file changed, because their stored digest used the old formula. No effect journal row is touched. `aip service jobs retry` re-queues the same run with its stored digest and therefore fails again; the operator submits a new job under a new idempotency key (the same key reports `WIRE.IDEMPOTENCY_MISMATCH` against the stored digest). Contract, facts and deployment digests are unchanged. Documented in `product/MANAGED-EXECUTION.md`.

## Security
Closes a code-substitution window between acceptance and retry for nested modules. A symlink cannot smuggle outside bytes into the digest or the worker view without being detected. The walk never follows directory symlinks, so a link cannot make the walk escape or loop.

## Evidence
Unit tests (`extension_bundle_tests`), integration `spikes/spike-v6-transport/tests/job_nested_module_pin.rs` (Node and Python, real PostgreSQL, real workers): a nested helper edited between acceptance and claim ends the run `FAILED` / `WIRE.IMPLEMENTATION_CHANGED` with no output and no path in the public status; restoring the bytes lets a new run succeed. Mutation check: disabling the recursion makes the test fail (`left: "SUCCEEDED" right: "FAILED"`). MySQL: shares the function; compile checked, no MySQL job run for this item (see impl evidence file).
