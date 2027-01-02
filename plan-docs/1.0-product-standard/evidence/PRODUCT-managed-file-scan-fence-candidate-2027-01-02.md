# FILE-01/03 — managed-file scan attempt fencing and complete verdict (source candidate)

Baseline `344f536c2403ff2d59e202ff77d79a00198e6864`. This is a private source checkpoint; formatting, compilation, targeted test execution and current product acceptance are NOT_RUN. No change to the canonical 103 product-standard acceptance states.

## Existing behavior and concrete defects

The existing optional quarantine worker claims PENDING files using a lease and increments the existing attempts column. PostgreSQL and MySQL both updated finish/defer solely by handle and PENDING state. A worker whose lease expired could still accept contaminated or reject clean data using an old verdict, clear a newer worker's lease, or report a successful defer after losing ownership. The permitted lease and scanner timeout settings are independent, so this is reachable without malformed configuration. The ClamAV parser also accepted a complete-looking but unterminated `stream: OK` or `... FOUND` at EOF, contrary to its fail-closed documented contract. A raw IPv4-mapped IPv6 address evaded the initial link-local/loopback tests: enabling private-network scanning incorrectly allowed mapped metadata or loopback while the independent policy refused its equivalent IPv4 address. Classify mapped IPv4 first, preserving the same existing policy for all other addresses and options.

Use the existing monotonically incremented attempts as internal lease identity, require an active DB-clock lease and PENDING state on every finish/defer, and lock the file then scan row before the statement that checks the current DB clock. A waiting update may not settle on a timestamp evaluated before locking. A deleted file cannot receive a verdict. Rejection empties bytes atomically with the matching verdict; only a committed matching defer or verdict reports a success metric. No new schema column/migration, public wire, runtime config knob, worker ABI or public Scanner trait change. The unpublished ScanStore trait's internal call contract now carries attempt and returns actual changed bool.

The scan work has a conservative local deadline no later than lease minus 1 second for settlement; provider timeout can still be shorter. Claim-time delay consumes the local budget and the DB clock remains authoritative at settlement. Timeout remains Unavailable: the existing max_pending/backoff/reject policy and thresholds/defaults are retained. An unterminated or overlong first ClamAV response cannot decide clean/infected; the existing complete NUL/newline first frame behavior is preserved.

Rollout boundary: old handle-only settlement binaries do not honor the new predicate even on the existing schema. Drain/stop old scanner workers before enabling the new concurrent workers; homogeneous upgraded workers are required. No mixed-version fence or zero-downtime rollout claim.

## Product value and boundaries

UX0/UX1: an application can use the same existing managed upload, quarantine, read and delete calls across service instances without app-written job dedupe, stale-verdict handling or fallback gateway. No new scanner configuration or ordinary app action is required. Existing unquarantined/previous files, owner policy, public file types and read errors remain the same. The actual ClamAV provider and worker Auto gate, MySQL actual live host, full RC and broader file provider parity remain separate.

## Focused regression source (NOT_RUN)

- `cargo test --locked -p aip-execution --lib file_scan::tests`: existing complete verdict/parser/socket worker tests plus mapped IPv4 denial and equivalent private/public positive controls, actual loopback EOF controls, stale worker clean/infected/defer metrics suppression, bounded hanging scanner and existing timeout/backoff.
- `cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --target-dir target --lib file_scan_store::tests`: actual disposable PostgreSQL file store, both distinct worker claims, expired current attempt, replay, stale clean/infected/defer, current defer, expiry during settlement row-lock wait proven by an independent NOWAIT file-lock barrier and observed DB expiry before releasing the scan lock, actual readable/rejected bytes, deleted-file refusal and orphan cleanup. No provider or worker required for this store race.
- `cargo test --locked -p aip-migrate --features mysql --lib mysql_file_scan::tests --no-run` for feature/test compilation; remove `--no-run` and append `-- --ignored` for real dedicated MySQL via AIP_TEST_MYSQL_URL. Equivalent native races use actual migration DDL and file API. Existing host cannot start MySQL; no executed claim.
- Retain existing managed-file lifecycle and real provider tests; native trusted synthetic `--test multipart_managed_fixture` may be grouped with PostgreSQL scan proof. ClamAV live container and supported Auto remain explicit independent environment gates. Check all internal ScanStore implementations and exact formatter during grouped verification.

No publication, production DB action, release claim or acceptance promotion.
