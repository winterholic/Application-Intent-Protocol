# G-02 current static feature lint gates and documented sample checks

Exact source 0beaa6cc04ffb3708262b838d9d5e4e1b325fad1 Git tree d45f800dd58e4cafb4d70cf6bb29ecec6f89af17, independently verified unchanged before/after. Offline Rust1.98.1/Clippy0.1.98, locked, explicit synthetic PostgreSQL test DSNs and isolated own cluster, no managed worker or real MySQL/provider. Actual feature lint from original manual verification:
- cargo clippy -p aip-cli --features poc-runtime --all-targets --locked --offline -- -D warnings exit0, 1m00s.
- cargo clippy -p aip-migrate -p aip-service -p aip-cli --features mysql,aip-cli/mysql --all-targets --locked --offline -- -D warnings exit0, 2m10s.
- cargo clippy -p aip-crypto --all-targets --all-features --locked --offline -- -D warnings exit0, 1.57s.
Earlier exact full fmt, workspace lib/bin and auth/migrate/service all-target Clippy green, exact CLI build and actual direct core PG separate documented receipts. Feature lint compiles tests, does not execute MySQL or worker tests. Own PG stopped and data removed, actual guard healthy. Feature lint archive 3,261 bytes SHA256 dcb733ec804adf470708056686235f9697dbd7ef965c4f76997bb30a46fb6c28.

Added optional [declaration check](reference-fixtures/README.md) for six synthetic reference samples. Actual retained native cd1 and re-materialized exact 0beaa6c built test-only binary SHA256 e4ee5d32cb52c26f2e5a609379cc8fd1094c0f47dfe1470fc865a97f66b0e261 both passed six, zero workers and identical execution digests/normalized outputs. Deliberately invalid scratch declaration exits1; missing CLI path exits2. No service, DB or worker launched for this compile-only check and no original WBS promotion. G02 targeted positive managed worker regression remains open and RELEASE_BLOCKED retained.
