# LANG/DEFAULT/AI five-surface ordinary authoring repair parity — source candidate only

Exact formal base 46986ec79cedf1deb7723762b284476b7841d6cd tree c08b7d7ef2ed99b170da13a68679229a31fae132. Current documented transition contract explicitly requires from, allow and one action (to, patch, delete). The A/E parser aggregates missing items but the H mapper independently rejects the first one (`from` named; generic allow/body otherwise). The current mapper already knows exactly which object keys are accepted but its unknown-key diagnostic omits that list, unlike existing textual repair. This means an author repairing the same ordinary transition/compose declaration gets different and incomplete guidance depending on chosen surface.

Candidate common required-transition parts validator used by A/E and H, preserving exact old textual message and existing required semantics. H missing-item diagnostics gain the same grouped message and a surface-specific explicit policy-string correction. H unknown-key diagnostics retain existing DEF.UNKNOWN_KEY code and add only actual mapper accepted key list. No mandatory default synthesized, no new grammar or operation/transport/authorization/SDK/fingerprint behavior, no D1/D2 change.

New native tests model independently written equipment-loan note/revision partial modification and inspection receipt compose, and reading-appointment Date/message reschedule and confirmation receipt compose. They require canonical fact equality (including existing omitted versus explicit H false/empty optional declarations) across all five existing forms, exact grouped missing-item diagnostic and form-specific accepted key help, invalid edits rejected and same valid definition facts after repair. Native baseline and candidate NOT_RUN in this agent pending root warm build lease, because current disk and concurrent native migration. No positive fact equality or execution claim until actual native test. The native test is included by crate integration test discovery; exact commands cargo test --test ordinary_authoring_repair_parity in existing scope. Existing diagnostics and host write/read parity regressions should run as independent review. Actual runtime/DB/Worker/full RC NOT_RUN.

Exact scoped baseline source/fixture manifest:
- Cargo.lock: ac28c256aa125dd0f531b4332c92e155dfe33503
- Cargo.toml: 923607ac96843e5b8db86c11d8060e2113a0393b
- crates/aip-definition/Cargo.toml: 8717ca307c98e5c922e6456b3d9cf038344eb407
- crates/aip-definition/fixture/authoring-operations.aip: 8d2cb26e1d5b66b51a3fb2baacd15b702853f114
- crates/aip-definition/fixture/oss-business-domains.aip: 95437b58b8b2dec3b3fc2cc836cc91858262b0a2
- crates/aip-definition/fixture/recruitment.aip: c28aae6122d1c019d645b70f9e2156fba447abc8
- crates/aip-definition/fixture/recruitment.e.py: 6d6673ba535853f4db59ab367f7831f27fbe811b
- crates/aip-definition/fixture/recruitment.e.ts: 21beb8b98fb703c9dbe8fc6607f305cece8ab763
- crates/aip-definition/fixture/recruitment.h.py: 67325bee9e8fea00b1a2a2d22791924f59e859cd
- crates/aip-definition/fixture/recruitment.h.ts: d1c0a1b5e012c187da92c3f61e2f36fd4ade337b
- crates/aip-definition/src/ast.rs: ffceeab48e3d42b7de2d5503b7100302ba729d9e
- crates/aip-definition/src/codes.rs: 01b7a4b71a474cea1452f00bc5c9b5ef77573de8
- crates/aip-definition/src/diag.rs: b04332a6851e054404337c14c5e7116a76734104
- crates/aip-definition/src/encryption.rs: 89539ca51c3120735b38f6d5b080827205f2f9fd
- crates/aip-definition/src/enrich.rs: fc7992018a80960e0aec20c3c30a132d790eb648
- crates/aip-definition/src/extract.rs: 2c71f462324c081f26d66d792026a842a8880b4d
- crates/aip-definition/src/hlit.rs: c586c414b19a11d5b40ff98fb199096e1a5d6153
- crates/aip-definition/src/hmap.rs: fa3ec690af7f9ff8cd8a36cdb97229cda0534d1c
- crates/aip-definition/src/host.rs: 85556fe50dadcb49342bd9632b20f813943f3f75
- crates/aip-definition/src/isolation.rs: 90a9e56224296290ae4d7569f5fab819df801c2e
- crates/aip-definition/src/jobs.rs: 83a2249595199390dbac85765157273eb22ad96d
- crates/aip-definition/src/lexer.rs: 28aeb0cc2158f099c26ea907e8af228b3b20b8f4
- crates/aip-definition/src/lib.rs: b75527a081a9e80c8c417b78db838d7d71c702c6
- crates/aip-definition/src/limits.rs: bcffc85f4efbe99c61376d296acfc3bd8122f5bf
- crates/aip-definition/src/main.rs: 417257fbfee19c03354d662cc9d12d2257fe406a
- crates/aip-definition/src/parser.rs: a206a4d727b661ce4fe85940ded1c34165ada1b5
- crates/aip-definition/src/policy_advice.rs: f037fd67abf63bbc80b6b682cd7f22c979261db1
- crates/aip-definition/src/read_shape.rs: 1faa6a933592d8f1a8ee46a95b60964d768e70a9
- crates/aip-definition/src/sema.rs: bb105fec8f13ec3b4c54b6008ff68ec1d75854b3
- crates/aip-definition/src/string_literal.rs: 68670a44f878c4f204a4c6dec717e677a9b05ba1
- crates/aip-definition/src/syntax_card.rs: ddd1f61719e560253e62afe1465a99a3deb7bf01
- crates/aip-definition/src/tenant_model.rs: 0cc3ca6f5264b9716d09422ea06a2aab32dece5d
- crates/aip-definition/src/value_domain.rs: 0e3c0c42ae3e95728d6fd5280555c3b529bbd465
- rust-toolchain.toml: 2e0340184f5bb97833df5b64bf6e1579eef17bfe
- rustfmt.toml: 3121924d651ded44b389c1f699ab9d1152ecbfb1

## Actual native verification after source-only checkpoint

- Native toolchain Rust/Cargo 1.98.1, offline, one build job; pinned current release compiler remains NOT_RUN. Exact baseline closure 35 blobs independently SHA-1 Git verified. No DB/service/worker required.
- Baseline (original production source + new regression): 1/3 PASS, 2/3 FAIL exactly intended (H missing guard/action information; H unknown-key accepted-key list). Positive two-domain canonical fact parity PASS across all five forms. Formal reduced workspace lock: 22 entries, all package identities, source and checksums in exact original root Cargo.lock.
- Candidate before formatting 3/3 regression and 12/12 lib unit. Scoped rustfmt initially found only new lines/test style; format-only edits applied and rustfmt --edition 2021 --check final PASS. Final native rerun 3/3 plus 12/12 = 15/15 PASS. Final source/test hashes above are superseded by these exact formatted file identities:
  - crates/aip-definition/src/parser.rs: a4cabd42e1b700be7d92133137636984a681e682
  - crates/aip-definition/src/hmap.rs: bc1628f11385c9f691d77affe66d8f4e0e797b5f
  - crates/aip-definition/tests/ordinary_authoring_repair_parity.rs: 7b6245ea6ddd499672f2b1dbd4926313f3ffc38a
- The new test is automatically included by the existing full engine test invocation in tools/verify.sh. Hosted Verify and full RC are NOT_RUN; no gate/checklist/public syntax change.
