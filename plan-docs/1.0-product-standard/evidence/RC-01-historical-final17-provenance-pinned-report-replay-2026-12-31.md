# RC-01 historical FINAL-17 evidence provenance and exact G07 replay (2026-12-31)

Scope: historical ledger/report reproduction, not a release or current-runtime assertion. Exact current baseline `f71a40b16a9189c12969ce7baa95c5901974c24f` tree `8c9cb63766f5199684f90e4c76c003577ce31893` (evidence-only delta from 55b86879). No canonical 103 item or old 126 state is changed. Prior [current acceptance reconciliation](RC-01-exact-current-103-acceptance-reconciliation-55b86879-2026-12-31.md) and [actual current fast/portable/doc](RC-01-exact-combined-current-fast-portable-doc-55b86879-2026-12-31.md) remain distinct.

## Actual exact historical report recovery

- Current checkout old report suite baseline: 15/18 pass, 3 fail, zero skip. Coverage test attempted to replace unchecked G-02 although that historical row is now checked; this was an actual no-op before its `notEqual` assertion. Two other suites refused the old checklist pin mismatch. The current report is not repinned.
- `current-capability-scope.json` pins 40 source blobs; `g07-scenario-links.json` pins 22 disjoint blobs. All 62 Git objects actually present; 48 equal current paths and 14 differ. Reconstructed exactly in isolated disposable root from `git cat-file blob <sha>` with independent Git blob SHA1 computation. Twelve additional current exact script/test/manifest blobs brought the unique verified inputs to 74. No historical source or current pins were modified.
- Executed unchanged five tests `node --test --test-reporter=tap plan-docs/backend-capability/{check-crosswalk,status-report,coverage-evidence-report,current-capability-scope-report,g07-capability-measurement}.test.mjs` in the exact pinned snapshot: **46/46 pass, 0 skip, exit0**.
- Narrow test-only correction now selects actual checked and unchecked task headings, flips only checkbox marker and asserts the changed text is different before expecting existing mismatch rejection. Current corrected focused coverage suite 6/6 pass. Corrected current combined suite 16/18 pass, same two exact source-pin refusals, zero skipped, exit1. Corrected historical combined suite **46/46 pass, 0 skip, exit0**; no historical pin changed and original 46/46 retained separately.
- Private raw logs and input pin manifest archive `libfile_fa45070e40448191950096b9737e6f8d` SHA256 `9d9bcd6afa010a68f7bd3e65a25fce7e2dcc83caeb65ef7f805fdc536e6fa05e`. Manifest `e667bd65707ef43887aed4c48e71e56cf9207600e5c585b45ca4090072c71ab2`; original historical TAP `9950b4818020b8a204fc38a0069ae6bfe4c7902c1e24fdca409d73db5f12a090`; corrected current TAP `da9a7b915bc553fc1ceb8caf117ceba20ec658281e2c4a2566857a7f51de81d4`; corrected historical TAP `08b36ea4f954ab785702632383308c13f7e1cbdb04a391ffb5a7d2ae0bf104bb`.

## 126 exact historical rows and declared evidence provenance

Read the old actual status-report output and historical FINAL-17 table: 126/126 IDs unique and matched, titles/status 126/126 equal. Historical ledger: DONE119, design resolution1, in-progress5, blocked environment1; this is categorically not the new 103 acceptance count. Historical class counts 1=42,2=41,3=7,4=6,5=6,6=18,7=6,8=0;37 warning-flagged rows and30 explicit L marker rows. Retain original qualifications and direct manual evidence paths in each linked row; the table below is an index of the template’s actual declared references, not a new claim about their validity.

All193 distinct template placeholder occurrences from `matrix_data_1~3.py` resolve to an actual rendered exact name/result and a run label permitted by `runs.json`:191 reported indexed-count references and2 reported workflow-stage references. This verifier does not fetch raw hosted logs; original raw CI log index absent from tracked matrix tools, so reported counts are not independently replayed, no inference of current execution. Original generator's stage fallback is weaker than specific per-test output (historical method also says so); preserve it as historical claim only. Explicit nonplaceholder narrative and L references remain in linked source row. Source row navigation uses exact file line numbers (not a new pin or rewritten upstream file).

Run labels below resolve to the exact historical recorded run ID, **8-char head prefix only** and conclusion. Prefix is not a new verified full SHA. Failed run does not become a pass because an individual reported test passed. No hosted dispatch, Worker, fixture runtime, RC or release executed in this package.

| Label | Run ID | Historical head prefix | Recorded conclusion |
|---|---:|---|---|
| V | 52053734922 | `a1251b5a` | success |
| V2 | 52064687139 | `ed902e76` | failure |
| W | 52029883788 | `df1a56f9` | success |
| D0 | 52029886354 | `df1a56f9` | success |
| D2 | 52064714784 | `1f6af235` | success |
| F0 | 52025077742 | `d64e794c` | success |
| F2 | 52064693642 | `ed902e76` | success |
| S | 52048594516 | `d16c4b9a` | success |
| S2 | 52064691538 | `ed902e76` | failure |
| O | 52053737048 | `a1251b5a` | failure |
| M | 52053738974 | `a1251b5a` | success |
| X | 52064081676 | `da87735c` | success |
| X0 | 52003253352 | `d1cca428` | success |
| U | 52064079307 | `da87735c` | success |
| U0 | 52011873569 | `8f3b1d97` | success |
| B | 52064084206 | `da87735c` | failure |
| B0 | 52003263974 | `d1cca428` | success |
| K | 52064086723 | `da87735c` | success |
| K0 | 51933007992 | `48b42117` | success |
| N | 52064089214 | `da87735c` | success |
| N0 | 51937365107 | `8b5d3db6` | success |
| AP | 52064443338 | `4f929d82` | success |
| DC | 52064441152 | `4f929d82` | success |
| SC | 52064448134 | `4f929d82` | success |
| CC | 52064445569 | `4f929d82` | success |
| W2 | 52064689499 | `ed902e76` | success |

| Old ID | Historical status | Class | Original row | Declared run reference(s), reported result | Local marker |
|---|---|---|---|---|---|
| G-01 | DONE | 1 | [157](../../final-1.0/matrix/feature-matrix.md#L157) | No indexed placeholder; use exact original row narrative | L noted |
| G-02 | DONE | 1 | [158](../../final-1.0/matrix/feature-matrix.md#L158) | No indexed placeholder; use exact original row narrative | — |
| G-03 | DONE | 1 | [159](../../final-1.0/matrix/feature-matrix.md#L159) | No indexed placeholder; use exact original row narrative | — |
| G-04 | DONE | 6 ⚠ | [160](../../final-1.0/matrix/feature-matrix.md#L160) | No indexed placeholder; use exact original row narrative | — |
| G-05 | DONE | 1 | [161](../../final-1.0/matrix/feature-matrix.md#L161) | No indexed placeholder; use exact original row narrative | — |
| G-06 | DONE | 6 ⚠ | [162](../../final-1.0/matrix/feature-matrix.md#L162) | No indexed placeholder; use exact original row narrative | — |
| G-07 | DONE | 6 ⚠ | [163](../../final-1.0/matrix/feature-matrix.md#L163) | No indexed placeholder; use exact original row narrative | — |
| DATA-01 | DONE | 1 | [164](../../final-1.0/matrix/feature-matrix.md#L164) | `aggregate_extended` 2 ok [V]; `aggregate_extended` 2 ok [F2] | L noted |
| DATA-02 | DONE | 1 | [165](../../final-1.0/matrix/feature-matrix.md#L165) | `aggregate_extended` 2 ok [V]; `aggregate_extended` 2 ok [F2] | L noted |
| DATA-03 | DONE | 1 | [166](../../final-1.0/matrix/feature-matrix.md#L166) | `aggregate_sum_product` 2 ok [V]; `aggregate_sum_product` 2 ok [F2] | L noted |
| DATA-04 | DONE | 1 | [167](../../final-1.0/matrix/feature-matrix.md#L167) | `grouped_report` 3 ok [V]; `grouped_report_read` 1 ok [V] | L noted |
| DATA-05 | DONE | 1 ⚠ | [168](../../final-1.0/matrix/feature-matrix.md#L168) | `grouped_report` 3 ok [F2] | L noted |
| DATA-06 | DONE | 1 | [169](../../final-1.0/matrix/feature-matrix.md#L169) | `grouped_report` 3 ok [V] | L noted |
| DATA-07 | DONE | 1 | [170](../../final-1.0/matrix/feature-matrix.md#L170) | `semantic-definition-matrix` 단계 성공 [S]; `aggregate_extended` 2 ok [V] | — |
| DATA-08 | DONE | 1 | [171](../../final-1.0/matrix/feature-matrix.md#L171) | No indexed placeholder; use exact original row narrative | — |
| DATA-09 | DONE | 1 | [172](../../final-1.0/matrix/feature-matrix.md#L172) | No indexed placeholder; use exact original row narrative | — |
| DATA-10 | DONE | 1 | [173](../../final-1.0/matrix/feature-matrix.md#L173) | `nested_traverse` 3 ok [V] | — |
| DATA-11 | DONE | 1 | [174](../../final-1.0/matrix/feature-matrix.md#L174) | `nullable_cursor` 2 ok [V]; `nullable_cursor` 2 ok [F2] | L noted |
| DATA-12 | DONE | 1 | [175](../../final-1.0/matrix/feature-matrix.md#L175) | `filter_tree` 3 ok [V]; `filter_tree` 3 ok [F2] | L noted |
| DATA-13 | DONE | 1 | [176](../../final-1.0/matrix/feature-matrix.md#L176) | `full_text` 2 ok [V] | L noted |
| DATA-14 | DONE | 1 | [177](../../final-1.0/matrix/feature-matrix.md#L177) | No indexed placeholder; use exact original row narrative | L noted |
| DATA-15 | DONE | 7 ⚠ | [178](../../final-1.0/matrix/feature-matrix.md#L178) | No indexed placeholder; use exact original row narrative | — |
| DATA-16 | DONE | 1 | [179](../../final-1.0/matrix/feature-matrix.md#L179) | `expr_arith_http` 1 ok [V]; `expr_arith` 45 ok [V]; `expr_compose_bundle_http` 1 ok [V] | — |
| DATA-17 | DONE | 2 ⚠ | [180](../../final-1.0/matrix/feature-matrix.md#L180) | `lib` 17 ok [F2] | — |
| DATA-18 | DONE | 2 ⚠ | [181](../../final-1.0/matrix/feature-matrix.md#L181) | `lib` 17 ok [F2] | — |
| DATA-19 | DONE | 2 ⚠ | [182](../../final-1.0/matrix/feature-matrix.md#L182) | `lib` 17 ok [F2] | — |
| DATA-20 | DONE | 1 | [183](../../final-1.0/matrix/feature-matrix.md#L183) | `bundle_http` 1 ok [V]; `expr_bundle_lock_order_http` 1 ok [V] | — |
| DATA-21 | DONE | 1 | [184](../../final-1.0/matrix/feature-matrix.md#L184) | No indexed placeholder; use exact original row narrative | L noted |
| DATA-22 | RESOLVED_BY_DESIGN | 7 | [185](../../final-1.0/matrix/feature-matrix.md#L185) | `no_server_cache` 1 ok [V] | L noted |
| DATA-23 | DONE | 1 | [186](../../final-1.0/matrix/feature-matrix.md#L186) | `value_boundary` 2 ok [V]; `scalar_email_date` 5 ok [V] | — |
| DATA-24 | DONE | 6 ⚠ | [187](../../final-1.0/matrix/feature-matrix.md#L187) | `diagnostics` 29 ok [V] | — |
| SEC-01 | DONE | 1 | [188](../../final-1.0/matrix/feature-matrix.md#L188) | `service_flow` 12 ok [V] | L noted |
| SEC-02 | DONE | 2 | [189](../../final-1.0/matrix/feature-matrix.md#L189) | `tenancy_http` 22 ok [W2]; `tenancy_surfaces_http` 17 ok [W2]; `mysql_tenancy_http` 7 ok [D2] | L noted |
| SEC-03 | DONE | 1 | [190](../../final-1.0/matrix/feature-matrix.md#L190) | No indexed placeholder; use exact original row narrative | — |
| SEC-04 | DONE | 1 | [191](../../final-1.0/matrix/feature-matrix.md#L191) | `create_ref_visibility` 1 ok [V]; `foreign_key_refusal` 1 ok [V] | L noted |
| SEC-05 | DONE | 1 | [192](../../final-1.0/matrix/feature-matrix.md#L192) | `principal_lease` 2 ok [W2] | L noted |
| SEC-06 | DONE | 5 ⚠ | [193](../../final-1.0/matrix/feature-matrix.md#L193) | No indexed placeholder; use exact original row narrative | — |
| SEC-07 | DONE | 2 | [194](../../final-1.0/matrix/feature-matrix.md#L194) | `delegation_http` 1 ok [W2]; `delegation_cli` 1 ok [W2] | L noted |
| SEC-08 | DONE | 1 | [195](../../final-1.0/matrix/feature-matrix.md#L195) | `lib` 769 ok/1 FAILED/3 ignored [V]; `lib` 124 ok [W2] | — |
| SEC-09 | DONE | 2 | [196](../../final-1.0/matrix/feature-matrix.md#L196) | `encryption_e2e` 1 ok [W2]; `encryption_runtime_test` 25 ok [W2]; `encryption_rekey` 13 ok [W2]; `encryption_mysql_refusal` 1 ok [D2] | — |
| SEC-10 | DONE | 3 | [197](../../final-1.0/matrix/feature-matrix.md#L197) | `secrets_vault` 3 ok [W2] | — |
| SEC-11 | DONE | 1 | [198](../../final-1.0/matrix/feature-matrix.md#L198) | `audit_scope` 1 ok [W2]; `audit_trace` 2 ok [W2]; `audit_cli` 1 ok [W2]; `audit_create` 1 ok [V] | — |
| SEC-12 | DONE | 1 | [199](../../final-1.0/matrix/feature-matrix.md#L199) | `rate_limit` 10 ok [W2]; `rate_policy_config` 1 ok [W2]; `egress_limit` 5 ok [W2] | L noted |
| SEC-13 | DONE | 2 | [200](../../final-1.0/matrix/feature-matrix.md#L200) | `privacy_http` 12 ok/1 ignored [W2] | L noted |
| SEC-14 | DONE | 2 | [201](../../final-1.0/matrix/feature-matrix.md#L201) | `privacy_http` 12 ok/1 ignored [W2]; `consent_gate` 1 ok [W2]; `privacy_http` 1 ok [B] | L noted |
| EXEC-01 | DONE | 2 | [202](../../final-1.0/matrix/feature-matrix.md#L202) | `extension_abi` 1 ok [X]; `extension_abi` 1 ok [W2]; `extension_unix` 1 ok [M] | — |
| EXEC-02 | DONE | 2 | [203](../../final-1.0/matrix/feature-matrix.md#L203) | `lib` 17 ok [F2]; `job_convert_module` 1 ok [X] | — |
| EXEC-03 | DONE | 2 | [204](../../final-1.0/matrix/feature-matrix.md#L204) | `exec03_extension_access` 1 ok [X]; `exec03_extension_access` 1 ok [W2]; `mysql_exec_contracts` 1 ok [W2] | — |
| EXEC-04 | DONE | 1 | [205](../../final-1.0/matrix/feature-matrix.md#L205) | `expr_refs_http` 1 ok [V]; `expr_compose_bundle_http` 1 ok [V]; `mysql_exec_contracts` 1 ok [W2] | — |
| EXEC-05 | DONE | 4 ⚠ | [206](../../final-1.0/matrix/feature-matrix.md#L206) | No indexed placeholder; use exact original row narrative | — |
| EXEC-06 | DONE | 2 | [207](../../final-1.0/matrix/feature-matrix.md#L207) | `durable_nested_recovery` 7 ok [W2] | — |
| EXEC-07 | DONE | 7 ⚠ | [208](../../final-1.0/matrix/feature-matrix.md#L208) | `write_isolation` 2 ok [V] | — |
| EXEC-08 | DONE | 2 | [209](../../final-1.0/matrix/feature-matrix.md#L209) | `exec08_error_classes` 1 ok [X]; `exec08_error_classes` 1 ok [W2]; `ctx_deadline` 2 ok [W2] | — |
| EXEC-09 | DONE | 2 | [210](../../final-1.0/matrix/feature-matrix.md#L210) | `shared_extension_module_two_apps` 1 ok [W2]; `job_nested_module_pin` 1 ok [W2]; `job_convert_module` 1 ok [X] | — |
| EXEC-10 | DONE | 7 ⚠ | [211](../../final-1.0/matrix/feature-matrix.md#L211) | No indexed placeholder; use exact original row narrative | — |
| EXEC-11 | DONE | 2 | [212](../../final-1.0/matrix/feature-matrix.md#L212) | `job_resource_faults` 1 ok [X]; `job_package_isolation` 1 ok [X]; `ctx_deadline` 2 ok [W2]; `extension_lifetime` 1 ok [M] | — |
| EXEC-12 | DONE | 2 | [213](../../final-1.0/matrix/feature-matrix.md#L213) | `job_special_algorithm_isolation` 1 ok [W2]; `job_convert_module` 1 ok [W2] | — |
| JOB-01 | DONE | 2 | [214](../../final-1.0/matrix/feature-matrix.md#L214) | `durable_nested_recovery` 7 ok [W2]; `durable_multi_instance` 2 ok [W2]; `durable_commit_classification` 4 ok [V]; `mysql_managed_jobs` 12 ok [W2] | — |
| JOB-02 | DONE | 2 | [215](../../final-1.0/matrix/feature-matrix.md#L215) | `workflow_jobs` 6 ok [W2]; `workflow` 4 ok [W2]; `mysql_workflows` 3 ok [W2] | L noted |
| JOB-03 | DONE | 2 | [216](../../final-1.0/matrix/feature-matrix.md#L216) | `workflow_jobs` 6 ok [W2]; `job_claim_order` 2 ok [W2]; `job_fairness` 7 ok [W2] | — |
| JOB-04 | DONE | 2 | [217](../../final-1.0/matrix/feature-matrix.md#L217) | `workflow_signals` 3 ok [W2]; `mysql_workflow_e2e` 1 ok [W2] | L noted |
| JOB-05 | DONE | 4 ⚠ | [218](../../final-1.0/matrix/feature-matrix.md#L218) | `final-flow-approval-restart` 단계 성공 [W2] | — |
| JOB-06 | DONE | 4 ⚠ | [219](../../final-1.0/matrix/feature-matrix.md#L219) | No indexed placeholder; use exact original row narrative | — |
| JOB-07 | DONE | 2 | [220](../../final-1.0/matrix/feature-matrix.md#L220) | `job_effect_faults` 1 ok [W2]; `jobs_cli` 1 ok [V]; `job_breaker` 2 ok [W2] | L noted |
| JOB-08 | DONE | 2 | [221](../../final-1.0/matrix/feature-matrix.md#L221) | `job_retry` 1 ok [W2]; `jobs` 30 ok [W2]; `outbox` 2 ok [W2]; `jobs_cli` 1 ok [V]; `job_breaker` 2 ok [W2] | — |
| JOB-09 | DONE | 2 | [222](../../final-1.0/matrix/feature-matrix.md#L222) | `triggers` 3 ok [W2]; `lib` 769 ok/1 FAILED/3 ignored [V] | — |
| JOB-10 | DONE | 2 | [223](../../final-1.0/matrix/feature-matrix.md#L223) | `outbox` 2 ok [W2]; `event_resume` 1 ok [W2]; `stream` 9 ok [W2] | — |
| JOB-11 | DONE | 3 | [224](../../final-1.0/matrix/feature-matrix.md#L224) | `brokers` 7 ok [K]; `brokers_live` 2 ok [K]; `brokers_tls_live` 4 ok [K] | — |
| JOB-12 | DONE | 2 | [225](../../final-1.0/matrix/feature-matrix.md#L225) | `job_queues` 4 ok [W2]; `job_fairness` 7 ok [W2]; `job_claim_order` 2 ok [W2]; `durable_multi_instance` 2 ok [W2] | L noted |
| HTTP-01 | DONE | 5 ⚠ | [226](../../final-1.0/matrix/feature-matrix.md#L226) | No indexed placeholder; use exact original row narrative | — |
| HTTP-02 | DONE | 5 ⚠ | [227](../../final-1.0/matrix/feature-matrix.md#L227) | No indexed placeholder; use exact original row narrative | — |
| HTTP-03 | DONE | 5 ⚠ | [228](../../final-1.0/matrix/feature-matrix.md#L228) | No indexed placeholder; use exact original row narrative | — |
| HTTP-04 | DONE | 2 | [229](../../final-1.0/matrix/feature-matrix.md#L229) | `integrations_stream` 9 ok [W2]; `egress_limit` 5 ok [W2] | — |
| HTTP-05 | DONE | 2 | [230](../../final-1.0/matrix/feature-matrix.md#L230) | `operation_stream` 21 ok [W2]; `stream_operation` 4 ok [W2]; `stream` 9 ok [W2]; `stream_codegen` 3 ok [W2] | — |
| HTTP-06 | DONE | 2 | [231](../../final-1.0/matrix/feature-matrix.md#L231) | `user_oauth` 2 ok [U]; `oauth_cli` 1 ok [U]; `mysql_user_oauth_jobs` 1 ok [W2] | — |
| HTTP-07 | DONE | 5 ⚠ | [232](../../final-1.0/matrix/feature-matrix.md#L232) | No indexed placeholder; use exact original row narrative | — |
| HTTP-08 | DONE | 7 ⚠ | [233](../../final-1.0/matrix/feature-matrix.md#L233) | No indexed placeholder; use exact original row narrative | — |
| HTTP-09 | DONE | 6 ⚠ | [234](../../final-1.0/matrix/feature-matrix.md#L234) | `provider_modules` 5 ok [W2] | L noted |
| HTTP-10 | DONE | 2 ⚠ | [235](../../final-1.0/matrix/feature-matrix.md#L235) | `provider_modules` 5 ok [W2]; `job_provider` 1 ok [W2] | — |
| HTTP-11 | DONE | 2 | [236](../../final-1.0/matrix/feature-matrix.md#L236) | `integrations` 24 ok [W2]; `integrations_dns_refresh` 6 ok [W2]; `egress_limit` 5 ok [W2]; `job_breaker` 2 ok [W2] | — |
| HTTP-12 | DONE | 2 | [237](../../final-1.0/matrix/feature-matrix.md#L237) | `webhook_lifecycle` 1 ok [W2]; `webhook_rotation` 1 ok [W2]; `webhook_subscriptions` 1 ok [W2]; `outbound_webhook` 1 ok [W2]; `mysql_webhooks` 2 ok [W2] | — |
| RT-01 | DONE | 1 | [238](../../final-1.0/matrix/feature-matrix.md#L238) | `realtime` 3 ok [V]; `data_subscription` 4 ok [V]; `browser_websocket` 4 ok [V]; `socketio_transport` 5 ok/1 ignored [V] | — |
| RT-02 | DONE | 2 | [239](../../final-1.0/matrix/feature-matrix.md#L239) | `event_resume` 1 ok [W2] | L noted |
| RT-03 | DONE | 4 ⚠ | [240](../../final-1.0/matrix/feature-matrix.md#L240) | `data_subscription` 4 ok [V] | — |
| RT-04 | DONE | 4 ⚠ | [241](../../final-1.0/matrix/feature-matrix.md#L241) | `realtime` 3 ok [V] | — |
| RT-05 | DONE | 2 | [242](../../final-1.0/matrix/feature-matrix.md#L242) | `file_policy` 1 ok [W2]; `file_scan` 1 ok [W2]; `mysql_file_scan` 1 ok [W2] | — |
| RT-06 | DONE | 2 | [243](../../final-1.0/matrix/feature-matrix.md#L243) | `job_convert_module` 1 ok [X]; `job_convert_module` 1 ok [W2]; `job_resource_faults` 1 ok [X] | — |
| RT-07 | DONE | 5 ⚠ | [244](../../final-1.0/matrix/feature-matrix.md#L244) | No indexed placeholder; use exact original row narrative | — |
| RT-08 | BLOCKED_ENV | 3 | [245](../../final-1.0/matrix/feature-matrix.md#L245) | `object_ledger_scan_minio` 8 ok [B]; `provider_probe_minio` 1 ok [B] | — |
| RT-09 | DONE | 3 | [246](../../final-1.0/matrix/feature-matrix.md#L246) | `object_ledger` 53 ok [B]; `object_ledger_s3` 1 ok [B]; `object_ledger_scan_minio` 8 ok [B] | — |
| RT-10 | DONE | 2 | [247](../../final-1.0/matrix/feature-matrix.md#L247) | `rag_engine` 23 ok [V]; `rag_pg_store` 3 ok [V]; `rag_providers` 11 ok [V]; `rag_transport` 3 ok [V] | — |
| RT-11 | DONE | 6 ⚠ | [248](../../final-1.0/matrix/feature-matrix.md#L248) | `operation_stream` 21 ok [W2] | — |
| RT-12 | DONE | 3 | [249](../../final-1.0/matrix/feature-matrix.md#L249) | `redis_acl_user` 1 ok [N]; `redis_tls` 1 ok [N]; `mongo_replica_set_retry` 1 ok [N] | — |
| RT-13 | DONE | 3 | [250](../../final-1.0/matrix/feature-matrix.md#L250) | `mysql_write_http` 24 ok [D2]; `mysql_jobs` 16 ok [D2]; `mysql_auth_sessions` 6 ok [D2]; `mysql_managed_jobs` 12 ok [W2] | — |
| RT-14 | DONE | 7 ⚠ | [251](../../final-1.0/matrix/feature-matrix.md#L251) | No indexed placeholder; use exact original row narrative | — |
| OPS-01 | DONE | 2 | [252](../../final-1.0/matrix/feature-matrix.md#L252) | `rollout_http` 2 ok [O]; `rollout_cli` 1 ok [O]; `mysql_rollout_gates` 1 ok [O] | L noted |
| OPS-02 | DONE | 1 | [253](../../final-1.0/matrix/feature-matrix.md#L253) | `conformance` 3 ok [V] | — |
| OPS-03 | DONE | 2 | [254](../../final-1.0/matrix/feature-matrix.md#L254) | `online_backfill` 4 ok [V]; `backfill_chunks` 6 ok [V] | L noted |
| OPS-04 | DONE | 2 | [255](../../final-1.0/matrix/feature-matrix.md#L255) | `encrypted_backup_restore` 1 ok [W2]; `execution_upgrade` 1 ok [V] | — |
| OPS-05 | DONE | 2 | [256](../../final-1.0/matrix/feature-matrix.md#L256) | `adopt` 1 ok [V]; `adopt_cells` 3 ok [V]; `adoption_flow` 1 ok [V]; `mysql_adoption_flow` 2 ok [D2] | — |
| OPS-06 | DONE | 1 | [257](../../final-1.0/matrix/feature-matrix.md#L257) | No indexed placeholder; use exact original row narrative | — |
| OPS-07 | DONE | 2 | [258](../../final-1.0/matrix/feature-matrix.md#L258) | `otlp` 11 ok [W2]; `trace_propagation` 1 ok [V]; `metrics` 12 ok [W2]; `audit_trace` 2 ok [W2] | — |
| OPS-08 | DONE | 6 ⚠ | [259](../../final-1.0/matrix/feature-matrix.md#L259) | No indexed placeholder; use exact original row narrative | — |
| OPS-09 | IN_PROGRESS | 6 | [260](../../final-1.0/matrix/feature-matrix.md#L260) | No indexed placeholder; use exact original row narrative | — |
| OPS-10 | IN_PROGRESS | 6 | [261](../../final-1.0/matrix/feature-matrix.md#L261) | `service_flow` 1 ok [M] | — |
| OPS-11 | DONE | 1 | [262](../../final-1.0/matrix/feature-matrix.md#L262) | `rate_policy_config` 1 ok [W2]; `secrets_vault` 3 ok [W2]; `mysql_capability_gate` 4 ok [D2] | — |
| OPS-12 | IN_PROGRESS | 6 | [263](../../final-1.0/matrix/feature-matrix.md#L263) | No indexed placeholder; use exact original row narrative | — |
| DX-01 | DONE | 1 | [264](../../final-1.0/matrix/feature-matrix.md#L264) | `capabilities_declarations` 1 ok [V]; `capabilities_protocol` 1 ok [V]; `public_catalog` 5 ok [V] | — |
| DX-02 | DONE | 1 | [265](../../final-1.0/matrix/feature-matrix.md#L265) | No indexed placeholder; use exact original row narrative | — |
| DX-03 | DONE | 1 | [266](../../final-1.0/matrix/feature-matrix.md#L266) | No indexed placeholder; use exact original row narrative | — |
| DX-04 | DONE | 1 | [267](../../final-1.0/matrix/feature-matrix.md#L267) | No indexed placeholder; use exact original row narrative | — |
| DX-05 | DONE | 1 | [268](../../final-1.0/matrix/feature-matrix.md#L268) | No indexed placeholder; use exact original row narrative | — |
| DX-06 | DONE | 6 ⚠ | [269](../../final-1.0/matrix/feature-matrix.md#L269) | No indexed placeholder; use exact original row narrative | — |
| DX-07 | DONE | 6 ⚠ | [270](../../final-1.0/matrix/feature-matrix.md#L270) | No indexed placeholder; use exact original row narrative | — |
| DX-08 | IN_PROGRESS | 6 | [271](../../final-1.0/matrix/feature-matrix.md#L271) | No indexed placeholder; use exact original row narrative | — |
| APP-01 | DONE | 1 ⚠ | [272](../../final-1.0/matrix/feature-matrix.md#L272) | No indexed placeholder; use exact original row narrative | L noted |
| APP-02 | DONE | 3 | [273](../../final-1.0/matrix/feature-matrix.md#L273) | No indexed placeholder; use exact original row narrative | — |
| APP-03 | DONE | 1 ⚠ | [274](../../final-1.0/matrix/feature-matrix.md#L274) | No indexed placeholder; use exact original row narrative | — |
| APP-04 | DONE | 1 | [275](../../final-1.0/matrix/feature-matrix.md#L275) | No indexed placeholder; use exact original row narrative | — |
| APP-05 | DONE | 6 ⚠ | [276](../../final-1.0/matrix/feature-matrix.md#L276) | No indexed placeholder; use exact original row narrative | — |
| APP-06 | DONE | 6 ⚠ | [277](../../final-1.0/matrix/feature-matrix.md#L277) | No indexed placeholder; use exact original row narrative | — |
| APP-07 | DONE | 4 ⚠ | [278](../../final-1.0/matrix/feature-matrix.md#L278) | `data_subscription` 4 ok [V] | — |
| APP-08 | DONE | 2 | [279](../../final-1.0/matrix/feature-matrix.md#L279) | `job_convert_module` 1 ok [X]; `job_convert_module` 1 ok [W2]; `file_scan` 1 ok [W2] | — |
| APP-09 | DONE | 6 ⚠ | [280](../../final-1.0/matrix/feature-matrix.md#L280) | No indexed placeholder; use exact original row narrative | — |
| APP-10 | IN_PROGRESS | 6 | [281](../../final-1.0/matrix/feature-matrix.md#L281) | No indexed placeholder; use exact original row narrative | — |
| APP-11 | DONE | 6 ⚠ | [282](../../final-1.0/matrix/feature-matrix.md#L282) | No indexed placeholder; use exact original row narrative | — |

Remaining RC-01: full historical raw per-assertion CI logs and full source run SHA verification are not independently retained/executed by this package; manual narratives and stage-only claims stay as recorded; new required actual current host/provider/Worker/release/soak remain separately blocked. Historical G07 report reconstruction and test improvement do not advance current product support, BENCH acceptance, or RELEASE_BLOCKED disposition.
