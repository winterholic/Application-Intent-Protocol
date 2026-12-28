# HTTP/RT residual closure evidence (round 2, 2026-12-27, Claude)

> Repository purification note: historical application-specific references were retired. Retained assertions describe historical design or evidence at the old revision, not current independent acceptance.

Closes the "unmet" column of [httprt-gaps-2026-12-27-claude.md](httprt-gaps-2026-12-27-claude.md) for RT-05, RT-06, HTTP-06 and
HTTP-12. Status values: met, met with stated residual, unmet. Test names are exact. CI means `workflow_dispatch` runs on
GitHub-hosted Linux; run ids and the SHA they ran are listed per item.

## RT-05 quarantine and asynchronous scan

Design: [RT-05 decision](../decisions/RT-05-file-quarantine-scan-2026-12-26-claude.md). Implementation evidence:
[rt-05 impl](rt-05-file-quarantine-scan-impl-2026-12-26-claude.md). Commits 8f3b1d97, 5c4e8da9.

| Criterion | Status | Evidence |
| --- | --- | --- |
| Uploaded file is unreadable until scanned (quarantine) | met | PG `spikes/spike-v6-transport/tests/file_scan.rs`; MySQL `crates/aip-cli/tests/mysql_file_scan.rs::mysql_file_scan_*`; `WIRE.FILE_SCAN_PENDING` |
| Scanner adapter, real engine | met with substitute | clamd `INSTREAM` against real ClamAV (`clamav/clamav` service in CI), EICAR test file. No commercial scanner |
| Infected file rejected, bytes dropped, readable no more | met | `WIRE.FILE_REJECTED`; the same tests assert the EICAR text never appears in a read |
| Scanner outage fails closed and recovers | met | same tests: scanner down keeps PENDING with backoff; scanner up accepts; `max_pending_seconds` timeout |
| PostgreSQL and MySQL | met | both tests above; MySQL needs `adopt-external --apply` again for `aip_managed_file_scans` |
| Node and Python job writes go through the same states | met | `mysql_file_scan.rs` uses both workers; spike test the PG side |
| Metrics | met | `aip_file_scan_total{outcome}` asserted in `file_scan.rs` |
| Real production AV fleet, signature freshness operations | unmet | operator concern, not testable here |

CI: `worker-jobs-linux.yml` run 52011876177 on 8f3b1d97. Steps "RT-05 quarantine and asynchronous scan with a real ClamAV ..." and
(job `mysql-managed-workers`) "Verify MySQL file quarantine with a real ClamAV ..." both conclusion success. The job's overall
conclusion was failure because of an unrelated step, "Verify historical application evidence (retired; not current proof) port", two failing tests in
[historical source retired] (another worker's SEC-09 area).

## RT-06 image and document conversion

Design: [RT-06 decision](../decisions/RT-06-convert-module-2026-12-26-claude.md) (section "Extension"). Implementation evidence:
[rt-06 impl](rt-06-convert-module-impl-2026-12-26-claude.md). Commit b8f255c8.

| Criterion | Status | Evidence |
| --- | --- | --- |
| JPEG input | met | 12 fixtures (4:4:4, 4:2:0, 4:2:2, 4:4:0, 4:1:1, gray, progressive, restart interval) decode bit-exact against libjpeg-turbo `djpeg`: `convert.test.mjs` "every JPEG, GIF and WebP fixture decodes to the pixels libjpeg, libwebp and the fixture writer define", `test_convert.py::FormatsTest::test_every_image_fixture_decodes_to_the_reference_pixels` |
| WebP input | met for lossless; lossy and animated unmet | 7 lossless fixtures (alpha, palettes, near-lossless) bit-exact against libwebp `dwebp`; `webp-lossy.webp` refused with `UNSUPPORTED_WEBP` in both languages |
| GIF input | met (first frame) | 5 fixtures (basic, interlaced, transparent with local palette and offset, animated, 4096-code table) against an independent LZW encoder, cross-checked with macOS `sips` |
| Safe decode: size, time, memory bounds | met | hostile table test (oversized dimensions, bad SOF, truncated, missing tables, bad GIF blocks, VP8L garbage) refused with stable codes in both languages, no output written; mutation test (1350 mutated files) never throws a non-business error, decoded or refused with the same verdict in Node and Python; deflate and LZ77 lengths bounded |
| Thumbnail output under 1 MiB for large `maxSide` | met | `convert.test.mjs` "a smooth 1024-pixel image fits the output limit once compressed, a limit that cannot be met is refused, and both modules agree" (real deflate, adaptive filters); 115 KB noise JPEG gives `OUTPUT_TOO_LARGE` in both languages |
| Node and Python equivalent | met | decoded-pixel parity for resized JPEG, GIF and WebP; PDF text and page counts equal; compressed bytes are not compared (zlib builds differ) |
| PDF page count and text | met for text PDFs | 8 PDF fixtures: Flate content, escapes and octal, TJ spacing, ToUnicode (Korean, surrogate pair), object streams, xref stream, nested page tree with inherited resources, damaged xref |
| PDF hostile input | met | Flate bomb (60 MiB inside 60 KB) `PDF_TOO_LARGE`, encrypted `UNSUPPORTED_PDF`, truncated `CORRUPT_PDF`, page-tree loop and lying `/Count` counted once, object and page limits |
| Live service, both worker languages | met | `spikes/spike-v6-transport/tests/job_convert_module.rs::reusable_convert_module_converts_real_files_in_both_languages_and_contains_hostile_inputs` (jpeg/gif/webp/pdf jobs, lossy WebP and PDF bomb refused, Node and Python digests equal) |
| Lossy WebP (VP8), animated WebP, animated GIF frames, CMYK/arithmetic JPEG, composite PDF fonts without ToUnicode, OCR | unmet | stable refusal codes, documented in `product/modules/README.md` |

Local commands (macOS, Node v26, Python 3.14): `node --test product/modules/tests/convert.test.mjs` (16 tests, 0 failed),
`python3 -m unittest product/modules/tests/test_convert.py` (9 tests, OK),
`cargo test --manifest-path spikes/spike-v6-transport/Cargo.toml --locked --test job_convert_module` (1 passed),
`python3 product/modules/tests/fixtures/convert/check_references.py` (20 fixtures, 0 different).

## HTTP-06 OIDC ID token, operator tools, rotation, MySQL jobs, DNS refresh

Design: [HTTP-06 OIDC decision](../decisions/HTTP-06-oidc-rekey-ops-2026-12-26-claude.md). Commit 8380afa0 (fixes 182c6597, 9bb27afe).

| Criterion | Status | Evidence |
| --- | --- | --- |
| OIDC ID token validated (signature RS256/ES256 from pinned JWKS, iss, aud, exp, nonce) | met | `crates/aip-execution/src/user_oauth.rs` unit tests; real Keycloak run in the `user-oauth.yml` workflow |
| Nonce bound to the authorization state | met | nonce = `b64url(sha256("aip-user-oauth-nonce\0" + state))`, replayed or forged ID tokens refused |
| Operator CLI `aip service oauth list / unlink / rekey` | met | `crates/aip-cli/tests/mysql_user_oauth_jobs.rs::mysql_user_oauth_oidc_jobs_with_the_users_token_and_the_operator_tools`; rekey fails non-zero when a row is unreadable or raced |
| Key rotation re-encrypts stored tokens (`previous_keys`) | met | same test (old key unreadable after rekey, new works) |
| MySQL job with the user's token end to end | met | same test (job calls a provider with the linked user's token) |
| DNS re-resolve of the token endpoint | met | HTTP-11 `Pinned` refresh used by the token client, tests in `aip-execution` |
| Real Google/Microsoft OIDC | unmet | real accounts forbidden; Keycloak is the substitute |

CI: `user-oauth.yml` run 52011873569 on 8f3b1d97, success. `worker-jobs-linux.yml` run 52011876177, job `mysql-managed-workers`
step "Verify MySQL user OAuth (HTTP-06 OIDC ID token and nonce, per-user job tokens, oauth list/rekey/unlink)", success. An older
`user-oauth` run (52009232376) failed on an `aip-migrate` compile error without the `mysql` feature at a superseded SHA; fixed.

## HTTP-12 webhook rotation and operations

Design: [HTTP-12 decision](../decisions/HTTP-12-webhook-rotation-ops-2026-12-26-claude.md) (evidence addendum). Commit 94c3e469.

| Criterion | Status | Evidence |
| --- | --- | --- |
| MySQL inbound rotation, replay, counters, retirement | met | `crates/aip-cli/tests/mysql_webhooks.rs::mysql_inbound_rotation_replay_counters_and_retirement` |
| MySQL outbound dual signature and delivery counters | met | `mysql_outbound_dual_signature_and_delivery_counters` |
| Redelivery counted apart from first delivery | met | `aip_webhook_inbound_total{outcome="redelivered"}` driven by `Run.replayed`; asserted in the MySQL tests and the PG `metrics`/`webhook_rotation` tests |
| Documentation | met | `product/MANAGED-EXECUTION.md` metrics paragraph |

CI: `worker-jobs-linux.yml` run 52011876177, job `mysql-managed-workers` step "Verify MySQL webhooks (HTTP-12 rotation across three
schemes, redelivered versus accepted counters, outbound dual signatures)", success; job `worker-jobs` step "HTTP-12 webhook secret
rotation, interoperability, counters and subscription deactivation races", success.

## Final verification run

`worker-jobs-linux.yml` run 52014630003 on main ee72ad44 (contains RT-06 commit b8f255c8), conclusion failure for reasons outside
these items. Steps that belong to these items, all success:

- job `worker-jobs`: "RT-05 managed file content policy ...", "RT-05 quarantine and asynchronous scan with a real ClamAV ...",
  "RT-06 convert module (JPEG, GIF, WebP and PDF against libjpeg, libwebp and constructed references, Node/Python pixel parity,
  live conversion with hostile inputs)" (includes `check_references.py` against the Ubuntu libjpeg and libwebp),
  "HTTP-12 webhook secret rotation, interoperability, counters and subscription deactivation races".
- job `mysql-managed-workers` (conclusion success): "Verify MySQL webhooks (HTTP-12 ...)", "Verify MySQL file quarantine with a real
  ClamAV (RT-05 ...)", "Verify MySQL user OAuth (HTTP-06 ...)".

Failing steps in that run, not touched by these items: "SEC-02 tenant fence, SEC-05 reauthorization, SEC-12 policies ..."
(`crates/aip-execution/tests/rate_limit.rs:235`, `a_second_burst_inside_one_window_is_refused_whatever_the_clock_boundary`) and
"Verify historical application evidence (retired; not current proof) port" (`test_encryption_contract.py`, `ENCRYPTION_CONFIG_REQUIRED` instead of `BAD_FACTS`). They belong to the SEC
workers' commits. Also noted: `crates/aip-cli/tests/mysql_adoption_flow.rs:427` fails locally after the SEC-12 `rate_limit`
removal (not mine).
