# RT-05 quarantine and asynchronous scan, implementation evidence

Commits 8f3b1d97 (feature), 5c4e8da9 (provision creates the quarantine table only when `file_scan` is configured).
Decision: [RT-05 quarantine decision](../decisions/RT-05-file-quarantine-scan-2026-12-26-claude.md). Operator docs:
`product/INFRASTRUCTURE.md` ("격리와 비동기 검사 (`file_scan`)").

Layers changed: `aip-execution` (`file_scan.rs`, `files.rs`), `aip-migrate` (`mysql_file_scan.rs`, MySQL file rows), `aip-service`
(`file_scan_config.rs`, MySQL jobs and service), the PG HTTP server (`durable`, `server`, `metrics`, `wire_codes`, `file_scan_store`),
`spec/wire-errors.md` (new `WIRE.FILE_SCAN_PENDING`).

Local verification (macOS, PostgreSQL 55647, MySQL 8.4, ClamAV 1.x container):

- `cargo test -p aip-execution --lib`: 129 passed.
- `AIP_TEST_CLAMD=127.0.0.1:33100 cargo test --locked --test file_scan --test file_policy --test file_mount --test wire_codes --test metrics -- --include-ignored` (spike): all ok.
- `AIP_TEST_CLAMD=127.0.0.1:33100 cargo test -p aip-cli --features mysql --test mysql_file_scan -- --ignored --test-threads=1`: 1 passed.

Linux CI: `worker-jobs-linux.yml` run 52011876177 on 8f3b1d97, the two RT-05 scan steps succeeded (see the gaps file).
Scripts: `scripts/test-clamav-file-scan.sh` reproduces the ClamAV fixture locally.

Not covered: signature update cadence, scanning very large files (the managed-file limit bounds input), AV products other than clamd.
