# ARCH — Formal product package source inventory and historical compatibility provenance (2026-12-30)

## Problem and scoped correction
The locked product binary dependency graph is owned by formal crates/engines. The prior product package nevertheless unconditionally required seven historical Spike compatibility wrapper directories in its source manifest. That unnecessarily prevented product packaging from an independent formal checkout. Historical compatibility evidence must remain mandatory for full Verify, not become an accidental dependency of the formal distributable.

Both product and app package entrypoints now share the explicit seven-wrapper inventory discriminator in the formal artifact input registry:

- **All seven present:** retain the complete prior historical source snapshot/checksum coverage. Their manifests and existing source trees are checked; old compatibility add/remove mutation regressions remain unchanged.
- **All seven absent:** permit formal-only packaging; the source checksum manifest records the formal inputs without historical wrapper entries. The package CLI, checksum format, runtime artifact filenames and independently built SDK bytes are unchanged.
- **Any partial group or missing wrapper manifest:** fail with SOURCE_MISSING before the product SDK/app engine build. Removal or other input mutation during package assembly fails and cleans owned incomplete output. A broken symlink cannot be mistaken for an absent group.
- Other optional historical assets and application snapshot breadth are not removed. No compatibility wrapper, fixture, old receipt or Verify selector was deleted. Full Verify's existing mandatory ownership check and both seven-wrapper lint/test loops remain. The ownership check now diagnoses missing historical/formal manifests explicitly; it cannot pass a formal-only checkout. See product INSTALL/APP-MANIFEST/VALIDATION for the provenance-mode distinction.

The checksum manifest itself distinguishes these modes by seven complete wrapper manifest paths (compatibility-source inventory) or no such paths (formal-only). It is a source inventory, not signed provenance or proof of full verification.

## Actual evidence
Prior exact R01 parent packager executed in an independent audit root without any spikes or prototype directory: exit 1 SOURCE_MISSING `spikes/spike-v1-fixture`; no output owned. With corrected package source, same root and actual independent TypeScript compiler, package succeeded with 9 files; both SHA256SUMS and SOURCE_SHA256SUMS successfully verified, no historical paths, SDK tarball exact SHA256 `6cdd4e12c03fc29e0ea12fb5f581edced5b65a0cdbd35139283906e9cc233b59`. The binary in this packager boundary fixture is a tiny executable; this is actual packaging and SDK generation, not a newly linked engine or live service deployment.

| Check | Actual outcome |
|---|---|
| Locked offline Linux Cargo metadata with only formal crates/engine and no historical root paths | PASS, 20 default local normal manifests and 21 with mysql+poc-runtime, zero historical dependencies; unchanged root manifests/locks |
| Existing actual locked ownership guard in complete checkout, all service/CLI/static graph variants | PASS 14/14 rows (default/MySQL/external-brokers/combined/poc/all features and both formal/historical static library graphs) |
| Same actual mandatory ownership gate with all seven historical paths absent | Exit1 (expected failure), exactly seven mandatory historical manifest errors; formal-only packaging does not confer full Verify |
| Ownership negative controls | PASS 9/9; each historical manifest singly absent and group entirely absent rejected by actual source check |
| Actual focused product/app package boundary tests | PASS 29/29 incl existing historical mutation checks |
| Full product/app package test suite serial | PASS 211/211 (all prior 186 plus 25 new); actual product SDK pack, source checksum verification, complete-vs-formal shipped artifact byte equality except SOURCE_SHA256SUMS and its enclosing checksum, all seven partial cases for both packagers, mutation during assembly; application engine/worker execution uses existing test controlled subprocess |
| Post-R01 exact current source fixture targeted formal-only equality | PASS 1/1, after materializing exact integrated four source blobs; actual current independent root package again 9 files, both checksums, same SDK tarball SHA |

The 10 package/gate/docs source files are exact private source checkpoint 393e08676e86e68bf43e6babe039a2c8257ba4e5; full suite verified that source before the disjoint R01 engine source refresh. The later focused/current standalone reruns materialized exact R01 integrated hashes: mysql_write.rs 6a832f5c7d5790f7656232d991c4ae477bd05fe4; definition sema.rs ee1e94f595c6917eefc3dc73679772b6570e99c7 and syntax_card.rs 77f2c55514d81c70da349758ae6e14e430185636; write lib.rs 1c3ff5f472bf3ff1b65b7d5cc365702684e8aadd. Intervening static extractor/receipt source changes are disjoint.

Raw evidence digests (SHA256): independent no-spikes default metadata 368d6f7b8607de823c68a1dfb4dd6da5ec90b1ed28af022153bdb720d4e4e0ed; alternate 3e6742f6fe80e7487c1907d73a7d191001148caed849444f55233606f4829d5f. Ownership 14 rows bc99170bfa1e5f736c322aa4124f1e35ccd4c61bbfca4a0c99b2039bf52cb503; absent ownership 0bd18d6714ebba33862b15af3e3c4ee7fd6bd0a253f7d88c2e76566e5db854e9; baseline real packager refusal 91bfe9129f081abbf3e94c44dfdd4246b7879a5be44588bb935655714edffd57; focused package f8cc5e77b3cea6d0b25f1dd00a35a9fb09675dc257ec18e9eee310b9e4bc7d82; full package f30302a12e3a941b95b64fd87ac8a7ae46e0a1191d29872c711f07c787725372; current focused parity 8a99bf332c8d1a06516957ce1473624d92c5c0963e16f62f88ade0b447dcfa4a; current real standalone package 1eba0c92015c0718c893eee36b706c331493ea96698e6298c8206d78ec904ead.

## Remaining
No new full linked formal product build, native application package Worker run, full Verify, actual hosted/alternate-platform RC, or release approval is claimed here. The graph proof is real locked metadata/trees; the package proof uses actual formal SDK output and boundary fixtures, not a replacement for live product verification. Existing full historical tests and mandatory release gates remain separately required. No public wire/schema/fingerprint changes, publishing or production deployment.
