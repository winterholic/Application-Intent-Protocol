# G02 fixed-source CORE and RUN verification, 2026-12-25

Seven bounded independent actual receipts; 122 CORE passes (including four separate PoC goldens, not product support), and 31 direct/cancellation RUN passes. Three required sandboxed managed job cases failed during setup and did not execute. One unrelated CORE migration RUN prerequisite ignored. No WBS promotion, no support/release expansion, no claim of a latest whole-main build. All seven archives independently checked for ZIP integrity and SHA. Each scope and environmental boundary follows.


## CORE-native-migration-842271c

Raw archive libfile_6d0268d9ba7c8191945ce759d3116e4c, 26,260 bytes, SHA-256 9a3ef0f6f8c50e10e0c48fe8cd53148887c9fc4bb32b9bf729aa30b20add37b2.

# G02 CORE actual Rust migration suite (14:57–14:59 KST)

Source exact clean fixed candidate 48acf59acc6b1b3f828f0b1098dab94d46aafe4d tree 928b2294d02bd7734fec10894738c8844f4f6c52; prior exact native candidate pin proof to 2ef3cf9; connector compare to ece2ec8 only syntax card/docs and to current 842271c only unlinked v5 SDK compatibility module/docs. Migration dependencies do not include v5 SDK. Not an actual latest-main checkout. Official Rust/Cargo 1.98.1 locked offline, two jobs, incremental disabled, warmed own target. Actual fresh PostgreSQL17.12 UTF8 loopback55485, explicit data_directory and database assertions, fsync/synchronous_commit on, clean own stop.

Actual cargo test -p aip-migrate --lib 16 passed, 0 failed, 1 ignored (trace-ID schema upgrade explicitly needs RUN-owned isolated database and built CLI, unrelated to CORE subset). Actual four focused native targets cardinality_and_scalar_migration5, identifier_quoting2, new_resource_references3, reference_cycles3: 13 passed, 0 failed, 0 ignored. 29 actual pass across both commands, exit0 each. Shared identity validator, malformed imported facts, namespace collision, historical shared PK upgrade/legacy duplicate block, historical keyword digest, cyclic FK retarget, rollback of failed backfill, capacity/scalar actual migration tested. No promotion or remote mutation. Existing previously passed uuid_migration and foreign_shared_uniqueness intentionally not repeated. Raw results, command runner, exact test executable checksums, candidate path pins and current compare included.


## CORE-native-write-842271c

Raw archive libfile_4a583c3c0e648191ae467d15092bd37a, 22,588 bytes, SHA-256 e40da20324499561610fda1a525357cab52d1c7d09a6123ac8641bef75579a81.

# G02 CORE actual Rust write/scalar suite (15:01–15:02 KST)

Exact clean fixed candidate 48acf59acc6b1b3f828f0b1098dab94d46aafe4d tree 928b2294d02bd7734fec10894738c8844f4f6c52. Prior exact native candidate pin proof to 2ef3cf9; current ece2ec8 syntax-card/docs and 842271c v5 SDK compatibility/docs unrelated to v3-write dependency closure. Actual PostgreSQL17.12 UTF8 independent fresh synthetic database loopback55485, data_directory/DB verified, fsync/synchronous_commit on, clean owned stop. Official Rust/Cargo 1.98.1, two jobs incremental=0 locked offline warmed own target. Standalone test build 31.94s exit0; four targets 21/21 actual passed: bounded_update_effects1, decimal_scalar1, expr_arith18, scalar_email_date1, zero ignored/failures.
Prior historically failed bounded_update_effects lock observation now passes on current equivalent source with actual database. Real arithmetic concurrent twenty one-unit takes => ten successes/never negative; two wallet orders exactly one succeeds; overflow/atomic rollback and bad input/precision; null division; bounded effect context and lock proof; exact typed Email/Date/Decimal. Existing direct HTTP expr_arith already passed and intentionally not repeated. No full release/WBS claim. Source clean, no remote change.


## CORE-native-read-842271c

Raw archive libfile_bc20ba574d108191b9c4134f79f4c44e, 20,785 bytes, SHA-256 8ed420fb43b7aa6858ec01ebd74ceffe06814c6c82e351793384a38f60261ed0.

# G02 CORE actual Rust read/scalar suite (15:02 KST)

Exact fixed clean candidate 48acf59acc6b1b3f828f0b1098dab94d46aafe4d tree 928b2294d02bd7734fec10894738c8844f4f6c52; prior source pin comparisons to main2ef3cf9/ece2ec8/842271c, only unrelated syntax-card and v5 compatibility notes/module since reference source; v2-read dependency closure excludes v5 SDK. Official Rust/Cargo1.98.1, locked offline, two jobs incremental0, warmed own target. Actual isolated fresh PG17.12 loopback55485 with UTF8/fsync/synchronous_commit and exact data_directory, clean own stop. Actual five focused targets 11/11 passed, no failures/ignored: ddl_namespace4 (live server keyword catalog), decimal_scalar2 (lossless string filters/nested JSON), reference_vs_id1, scalar_email_date3 (live typed filters and JSON), shared_primary_key_columns1. Actual command exit0, build22.03s. No WBS/release or remote change.


## CORE-pure-842271c

Raw archive libfile_b89221dcce708191af096d36f83e3c73, 22,700 bytes, SHA-256 5e77d9a61dcd62005e858835c881cc713d753db315fe7257c78b00e04adeaee3.

# G02 CORE actual v1/sema pure fixture test run (15:03 KST)

Exact fixed clean candidate 48acf59acc6b1b3f828f0b1098dab94d46aafe4d tree 928b2294d02bd7734fec10894738c8844f4f6c52; source pin comparisons current scope ece2ec8 syntax_card text only unchanged tested compiler behavior, 842271c unrelated v5 SDK compatibility module/docs. Official Rust/Cargo1.98.1, locked offline, two jobs incremental0, own warming target. Pure fixture tests do not perform actual DB assertions; common runner provisioned owned synthetic PG55485 and cleanly stopped it; not counted as native DB tests. v1 six test targets 37 actual passed, sema shared static fixture1 actual passed, zero failures/ignored. Scope ref identity/shared PK/UUID, scalar decimal/email/date, arithmetic compiler validations, static IR shape; generated SDK module stage deliberately excluded because latest code includes unrelated new SDK compatibility module. No WBS/release or remote change.


## CORE-cli-original-harnesses-842271c

Raw archive libfile_edda27e7df8481918d8a1e40719047fa, 21,416 bytes, SHA-256 9b15d913e4e5274d03a1134ec98f89d57e624da17220782458573763ed2fa6ab.

# G02 CORE actual original CLI integration test sources (15:04 KST)

Exact source fixed candidate 48acf59acc6b1b3f828f0b1098dab94d46aafe4d tree 928b2294d02bd7734fec10894738c8844f4f6c52; exact original CLI test source blobs and executable SHA recorded. This command does NOT run cargo test or rebuild product binary: actual original three Rust test files compiled directly with official rustc1.98.1 --test, using candidate existing exact Cargo-built rlibs. Existing actual candidate CLI integration backfill fingerprint pins serde_json/tempfile/tokio/aip_ir/aip_contract rlibs; fingerprint values and archive SHA checked/recorded. CARGO_BIN_EXE_aip is existing exact candidate binary SHA aa4ea91..., embedded 48acf59. Original retained b3badba9 CLI SHA checked before/after unchanged; candidate CLI itself unchanged; exact candidate source checkout clean. Current main842271c has new unrelated additive SDK module; this is fixed candidate CLI test, not current rebuilt app, and no claim of new SDK module/current auth coverage.
Actual original test harness results: service_boundaries5/5 (config, FIFO, output alias, invalid CA, oversized source); service14/14 (product check/gen/explain/admission/contract/diagnostics incl Python principal); contract_golden4/4 (PoC artifact only, not product support; exact goldens no regeneration, redaction/operator boundary and compact error-table semantics). Total23/23 passed, zero failed/ignored, all three compilations and test exit0. No database/provider needed. No new remote/WBS/release mutation.


## RUN-native-direct-faults-06f053

Raw archive libfile_e1c3a9803cc481919a1a6426b5d2a5bf, 29,106 bytes, SHA-256 26f312bd527f0978c3c34a55ce90266285a9b0712b34e0e670aaaf6f3bae9965.

# G02 RUN-09/12/13 actual fixed-source direct transport fault group

Exact clean fixed candidate 48acf59acc6b1b3f828f0b1098dab94d46aafe4d tree 928b2294d02bd7734fec10894738c8844f4f6c52. Eight target file blob hashes individually fetched at current main06f05361eec92d713529d243e07dd2c7a4224bad and match fixed candidate. Connector compare 842271c→06f053 includes new SEC05 successful direct read-result recheck and additive offline v5 SDK manifest/lock; commit/apply/status, request lifetimes, pre-worker handshake/faulted read operation logic unchanged; actual tests use old fixed candidate dependencies, not a current whole transport build. Failed read-path test controls do not reach successful read-result recheck; no latest SEC05/auth or compatibility-manifest claim. Actual official Rust/Cargo1.98.1, locked offline targeted standalone manifest, two jobs incremental=0, warmed own target. Fresh actual PG17.12 UTF8 host127.0.0.1 port55485 verified exact data_directory and database, fsync and synchronous_commit on; own PG stopped cleanly.
Actual six test targets 23/23 passed, zero fail/ignored: commit_unknown_wire13 (precommit disconnect safe retry, withheld/reset/terminated/unparseable COMMIT classification and same-key no duplicate, definite refusal not widened); db_commit_lifetime1 (30.42s held ACK→unknown recovery without duplicate effects); db_connect_lifetime1 (silent handshake releases sockets/request/extension slots); db_query_lifetime2 (17.34s held SQL pre/post clock deadlines, socket recovery, shutdown); production_faults3 (shared rate 4/16, lease replacement stale ACK refusal, partial request frees slot); request_lifetime3 (5-second shared header+body deadline, incomplete 65th admission refused and recovery, unknown route before DB).
Pre-worker fixture uses original explicit no_sandbox configuration and deliberately failing worker body; no actual worker isolation assertion or bypass to claim worker execution. Actual targeted compile1m53s, invocation exit0. No release/WBS or remote changes.


## RUN-native-durable-faults-06f053

Raw archive libfile_60e3f3847218819186f1768f164971b0, 26,361 bytes, SHA-256 9b81d4864cc37cd7d57f599dc28fa71f0b61ac4bd8d8b5bdf74505cd4bb16ce6.

# G02 RUN durable fault actual bounded outcome, 15:10 KST

Exact fixed clean candidate 48acf59acc6b1b3f828f0b1098dab94d46aafe4d tree 928b2294d02bd7734fec10894738c8844f4f6c52. Individual eight target blobs match current main06f053 (comparison included), but this is exact fixed candidate transport, not latest rebuilt source; later SEC05 result-boundary and offline SDK manifest changes distinct. Official Rust/Cargo1.98.1, locked offline, 2 jobs, incremental0, actual targeted compile3.08s. Actual fresh owned PG17.12 UTF8 loopback55485, data_directory, fsync and synchronous_commit proven, clean stop. Cargo --no-fail-fast two targets actual combined exit101 preserving all cases.

- durable_cancel_settlement: 8/8 actual PASS, original checked-in fixture explicitly Isolation::None for cancellation/settlement only. Confirm cancel after database lookup connection loss, withheld COMMIT, ACK loss, zero-row cancel metric, zero-row success metric, only exact current-attempt result confirmed, missing COMMIT retries settlement without rerunning job. This is actual original bounded fixture behavior, NOT sandboxed managed production worker proof; no isolation changes to make it pass.
- durable_job_commit_loss: 0/3 pass, 3 failed at original required default worker runtime probe before server ready or job execution; exact stderr: bwrap: loopback: Failed to create NETLINK_ROUTE socket: Operation not permitted. The three expected job fault scenarios were NOT_RUN beyond setup: ACK lost, COMMIT never reaches PostgreSQL, loss before COMMIT. Same concrete environmental blocker as prior known gate. No sandbox downgrade/bypass, no evidence inflation. These need a real worker-capable environment where default required isolation passes.

Combined direct prior 23/23 + durable original cancellation 8/8 = 31 actual bounded passes, 3 environmental setup failures, no WBS promotion/release. No product/remote writes. Heavy slot released once complete; no new Cargo.
