# Exact native MySQL direct store proof scope — source-only handoff

Current formal 8c786f882925873bbb1034e5469c94ebbdb64e8f, tree 86d820db5b9b2ef5b3ff06f8730f4888cc2dc9ab; main 89fc59cbd89a5901cacb1e4f0bdb2d99ee3b2f2e, tree 3ef9b11ae0e7b0a31aa21e0606a8f9478dc120d2. Direct tests are byte-identical on both revisions:
- mysql_jobs: 6241c8ea55af8625e6622129ac5e630e407cda11, 16 declared live tests (all explicitly ignored by default).
- mysql_workflows: 16cc40af37b7806845e3e30896df3f8b2b81ba10, 3 declared live tests (all explicitly ignored by default).

Existing CI selectors preserved:
- .github/workflows/database-contracts.yml MySQL and MariaDB durable job store runs: `cargo test -p aip-migrate --features mysql --test mysql_jobs --locked -- --ignored --nocapture --test-threads=1`. MySQL-only local candidate.
- .github/workflows/worker-jobs-linux.yml managed workflow store phase: `cargo test -p aip-migrate --features mysql --test mysql_workflows --test mysql_jobs --locked -- --ignored --test-threads=1`. Native store phase only; existing real worker E2E phase separately required.
- .github/workflows/framework-mysql-ordinary-cache.yml ordinary event watermark is an aip-cli test with live Python worker harness. It cannot be counted from direct event-store tests.

Run-owned fixture only. The original Harness invokes aip_test_support::validate_mysql_admin_url, requires an explicit mysql:// or mariadb:// scheme, loopback host, nondefault high port, explicit user/database; it drops/recreates its fixed fixture databases aip_t_jobs_meta/aip_t_jobs_src and aip_t_wf_meta/aip_t_wf_src. Do not run on any shared database. Use a fresh dedicated MySQL official 8.4 instance, separate fixture administrator, an empty fixture admin database (e.g. aip_test_admin), private URL from the actual local fixture, and explicit AIP_TEST_MYSQL_URL. AIP_TEST_JOBS_URL overrides if present; set to the same fixture URL or unset. Never record credentials in output. The product driver enforces its existing normal capability profile and config; do not skip or rewrite it. Check actual server VERSION(), sql_mode, character_set_server, collation_server and default_storage_engine; require MySQL 8.4, UTF8MB4, ordinary InnoDB strict profile. TCP-only loopback normal fixture configuration is acceptable but is not TLS verification. Because the original dev dependency uses strict-db, keep valid separately dedicated loopback PostgreSQL AIP_TEST_DATABASE_URL and AIP_TEST_ADMIN_URL with matching endpoint and no PG* override; do not use AIP_TEST_NO_DB to evade the guard.

Recommended first direct run:
```
cargo test -p aip-migrate --features mysql --locked --test mysql_jobs -- --ignored --nocapture --test-threads=1
```
Expected 16 executed, 0 skipped/failed, actual result only. Then if resources permit:
```
cargo test -p aip-migrate --features mysql --locked --test mysql_workflows -- --ignored --nocapture --test-threads=1
```
Expected 3 executed, 0 skipped/failed. Actual scoped product-lock reconstruction if default full workspace cannot be materialized must be labeled, including any lock subset and actual toolchain.

No Worker/listener/SDK/auth/provider/TLS/MariaDB/full RC/release claim. No product source or test modifications, ignored-live selectors exactly the existing official fixture opt-in. Child actual NOT_RUN; root actual MySQL bootstrap independently verified but these product tests still need execution.
