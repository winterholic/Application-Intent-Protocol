# ARCH-01 / CLEAN-03 — explicit formal-source ownership diagnostic (2027-01-01)

Baseline exact source `8b5d90145d1a716bb53f981ee715d2db762f4a76`, tree `96020a567daffa32f0333608d77becca1c6ff27b`. Exact tested two-path checkpoint `f4b553ce67d74d543e877a3168dbf3e1b88d8369`, tree `4ffa7fc420c333809a29be629835a0d6b5b4057c`, tool blob `531a310b386afd33564fd6df8746db817ed25007`, test blob `fc1f04a53e488d672cdf7abbdd2659e6795dd3a2`.

## Distinct verification modes

The existing mandatory full ownership gate must continue to compare all seven historical compatibility manifests/entrypoints/build hooks with canonical formal owners, check protocol identity, 10 host service/CLI feature profiles, two formal static library rows and two historical static rows. It continues to run unchanged without flags from existing `tools/verify.sh` and `scripts/verify-head.sh`; no CI selector or required mode was removed or replaced.

The separate explicit diagnostic command for a source archive from which the known historical wrapper group is absent:

`python3 tools/check-engine-ownership.py --formal-source-only`

It validates the seven canonical formal manifest identities and owned library/build-hook paths, protocol manifest identity, and the same ten actual locked product graph profiles plus two formal static rows. It refuses any historical compatibility wrapper present (including a broken symlink or symlinked root), rather than treating a partial/full historical source checkout as a formal-only one. Invalid formal source inputs fail before any Cargo graph run. The mode explicitly states historical static rows **2 NOT_RUN** and full ownership gate not evaluated. Existing shared library entrypoint/build-hook/protocol checks were extracted without changing the existing full comparison. No product source/runtime, public contract, authority, package provenance or release requirement changes.

## Actual independent verification

- Test-first two new control methods on original tool: existing15 controls passed, two new missing-mode controls error (17 entries, exit1). Corrected exact candidate pure discovery `python3 -W error::ResourceWarning -m unittest discover -s tools -p test_engine_ownership.py` **17/17 PASS**. Existing15 unchanged. New controls use real canonical manifest/source bytes in disposable temporary tree and check absent/partial/broken historical wrappers, absent or incorrect formal identity/source/build hook, missing protocol, mandatory default source refusal; structural subprocess controls confirm explicit12 vs default14 selectors and no graph start on invalid formal sources.
- Actual exact disposable formal-only current source (baseline8b5d base plus exact two tested tool blobs): independently verified **3337/3337** retained tracked Git blob SHA1s, zero mismatch; omitted only top-level porting584, prototype50, spikes738 (1372 tracked blobs). All three roots absent before overlay and remained absent. 46MB scratch archive. Retains other existing legacy docs/tests in present roots; no claim full purification. Actual source inspection returns zero formal errors and seven mandatory historical errors under full source check.
- Actual pinned Cargo1.101.0, normal `cargo tree --locked` with offline cache (`CARGO_NET_OFFLINE=true`), exact tested scripts. On disposable formal archive, explicit diagnostic **12/12 applicable rows PASS**, exit0; exactly two historical static rows marked NOT_RUN. Default full command on same archive **exit1**, seven missing mandatory historical manifests and two historical Cargo graph failures; all12 product rows independently passed. Therefore omitted compatibility source cannot make the required default gate green.
- On exact complete current checkout with only the same two tool/test candidate changes, default no-flag full ownership **14/14 PASS**, exit0, including both historical static dependency rows. Explicit formal-source-only mode on this full checkout **exit1**, all seven historical sources rejected and all formal graph rows NOT_RUN. Actual positive row counts12/14, negative full omitted7+2 and negative explicit full0 rows. Scratch target directory did not exist before/after; no compilation or link.

| Raw receipt | SHA256 |
|---|---|
| baseline.log (two expected missing-mode errors) | ea925888dde01665a4d7c75384479f436603be4ceb7409a90f2d2d9af34b0717 |
| candidate.log | 18c00c47d3cf473ebc1eb372c88be75ecc43b0d3872d22dfea8530d484a1a616 |
| actual-source-only.log | 7acf27c3120f261e592c6b494146325c17379700a437116d6e3908f95509a58a |
| formal-graph.log | 7f752b16c36606061be17151c2402f176147869a080b66b4054b75bf97cd632a |
| formal-default.log | 2d60598c34b5a31b7552c139e5ec49ec951c06cf47bc772a3b979ffc8f112199 |
| full-default.log | bc99170bfa1e5f736c322aa4124f1e35ccd4c61bbfca4a0c99b2039bf52cb503 |
| full-formal-mode.log | 7db9dfdda8a8f4daff8fca9ea78824d6fcfdfba816dee4eadb255ecb1a185ae3 |

Private retained raw archive SHA256 `313b3ee4d62d060f81fe14525f3122473428fb15ba707cd5f9414d8045113775` contains all actual logs/exits. No fresh formal-only compile or full test closure; remaining genuine historical fixtures, full required default gate, independent release provenance and hosted RC remain. RELEASE_BLOCKED and canonical acceptance states unchanged.
