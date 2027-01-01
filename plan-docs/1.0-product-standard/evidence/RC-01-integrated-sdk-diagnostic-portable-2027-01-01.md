# RC-01 — current integrated SDK/diagnostic portable verification (2027-01-01)

Exact clean current source `d8b68567e8e9e759418b823d1959547b13dd9eb5`, tree `4a8b0720c226ed97358b013a677f30538fbc5c35`. Includes the additional TS SSE disposal, query cache member-order identity, Python preheader error recovery, conditional effect diagnostic and both neutral service test-only fixture replacements. Actual immutable linked CLI SHA256 `293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d`, exact built source `83ac6a775871aacfbae690a59e2283c29356ae92` tree `ca15aa1f5276e8be8804a6371562682ca7a15195`. Independently checked actual Rust product diff from that built source: only three hunks in service cfg(test) module for the two neutral local plan fixtures; no Cargo, engine, manifest, lock or production-runtime source diff. No new compile.

Actual current commands:
- `bash tools/verify.sh --portable`: **826/826 PASS** (Node570, Python8+16+232), zero failures/skips. Official pinned TypeScript7.0.2, Node24.24.0/python3.12.16.
- `node --test product/tests/doc-aip-examples.test.mjs product/tests/doc-drift.test.mjs` with actual verified CLI required: **13/13 PASS**; actual docs examples, links, commands and support consistency.
- `python3 tools/feature_catalog_doc.py`: actual current feature document PASS.
- Exact selected pure tooling via repository discovery entrypoint `python3 -W error::ResourceWarning -m unittest discover -s tools -p test_<module>.py`: engine_ownership15/15, repository_inventory6/6, command_receipt2/2, verification_receipts24/24 = **47/47 PASS**. Initial direct dotted-module invocation (not documented discovery) produced two import errors (19 test entries,2 errors), retained as invocation failure; no source fix or checker suppression. These are actual static/pure tooling controls, not another locked graph profile or Rust build.

| Raw receipt | SHA256 |
|---|---|
| portable.log | 8cfc5fed0b2154da1416726cd16d84c44f7d52f57dc59c4370846b7b7b09e8af |
| docs.log | 1dcbe5485fcac746c7ce39ec202fea6acc08b76ae4309c5674a88a4cba7edd6d |
| features.log | 5275f2230d7035cc72e3ead3f2779db81f9046d50c1109dedf7637cf5dd1e80b |
| architecture-tooling.log (initial incorrect direct imports) | 5cf978b6e0248de9f2925903d8350203f399f81b76667b7a89b6ca99848dc814 |
| engine_ownership.log | 187a85103b0ddc51e7487f7d13c28eee202a1160193133ad2c61eb4d89a95abe |
| repository_inventory.log | 54da2470dda9d3cb2e43fb1da8c3a90120bc071bc0576bcfa707945db6eb5a2a |
| command_receipt.log | c4ebff7afd25c030bacd8f31e1135b368b63e65f3e8365939f947638abbd7df9 |
| verification_receipts.log | e9dded98217c4517a48f9b7a692bde3d62215226248c2b89757a16d99c7fa2e5 |

Private retained archive SHA256 `283cbb8c797f5f15e155194e5b621a0b9bb22908bd624159f0aee902b7ff6929`, contains raw actual results and exit statuses. No full installed SDK or native/Worker/full hosted RC rerun, no status upgrade. Previous exact local fast24/24 f53 and selected SDK install/native proofs remain separate. Mandatory Python strict pyright failure and other launch gates still open. RELEASE_BLOCKED unchanged.
