# LANG/DEFAULT/AI five-surface ordinary authoring repair parity — source candidate only

Exact old-main base 843db3640a54298a68d21cc9e50033bb5fbe6bb3 tree 8c3187b81af4dd81465cb37006866511f5ba079a. Current documented transition contract explicitly requires from, allow and one action (to, patch, delete). The A/E parser aggregates missing items but the H mapper independently rejects the first one (`from` named; generic allow/body otherwise). The current mapper already knows exactly which object keys are accepted but its unknown-key diagnostic omits that list, unlike existing textual repair. This means an author repairing the same ordinary transition/compose declaration gets different and incomplete guidance depending on chosen surface.

Candidate common required-transition parts validator used by A/E and H, preserving exact old textual message and existing required semantics. H missing-item diagnostics gain the same grouped message and a surface-specific explicit policy-string correction. H unknown-key diagnostics retain existing DEF.UNKNOWN_KEY code and add only actual mapper accepted key list. No mandatory default synthesized, no new grammar or operation/transport/authorization/SDK/fingerprint behavior, no D1/D2 change.

New native tests model independently written equipment-loan note/revision partial modification and inspection receipt compose, and reading-appointment Date/message reschedule and confirmation receipt compose. They require canonical fact equality (including existing omitted versus explicit H false/empty optional declarations) across all five existing forms, exact grouped missing-item diagnostic and form-specific accepted key help, invalid edits rejected and same valid definition facts after repair. Native baseline and candidate NOT_RUN in this agent pending root warm build lease, because current disk and concurrent native migration. No positive fact equality or execution claim until actual native test. The native test is included by crate integration test discovery; exact commands cargo test --test ordinary_authoring_repair_parity in existing scope. Existing diagnostics and host write/read parity regressions should run as independent review. Actual runtime/DB/Worker/full RC NOT_RUN.

Exact scoped baseline source/fixture manifest:
- Cargo.lock: ce782762f2f5f746f71d5316043d6f6cc212b633
- Cargo.toml: 31fa95c8a4e6126712b4617706aac8f8f861e06b
- rust-toolchain.toml: 2e0340184f5bb97833df5b64bf6e1579eef17bfe
- rustfmt.toml: 3121924d651ded44b389c1f699ab9d1152ecbfb1
- spikes/spike-v1-fixture/Cargo.lock: 42812a98fdd0c05900d600659241899da72a1ed8
- spikes/spike-v1-fixture/Cargo.toml: 2c5aa2fee14ca086113f461faa26e68f26ed9ecd
- spikes/spike-v1-fixture/fixture/oss-business-domains.aip: 95437b58b8b2dec3b3fc2cc836cc91858262b0a2
- spikes/spike-v1-fixture/fixture/recruitment.aip: c28aae6122d1c019d645b70f9e2156fba447abc8
- spikes/spike-v1-fixture/fixture/recruitment.e.py: 6d6673ba535853f4db59ab367f7831f27fbe811b
- spikes/spike-v1-fixture/fixture/recruitment.e.ts: 21beb8b98fb703c9dbe8fc6607f305cece8ab763
- spikes/spike-v1-fixture/fixture/recruitment.h.py: 67325bee9e8fea00b1a2a2d22791924f59e859cd
- spikes/spike-v1-fixture/fixture/recruitment.h.ts: d1c0a1b5e012c187da92c3f61e2f36fd4ade337b
- spikes/spike-v1-fixture/src/ast.rs: 3e9c603b88b18ce136a571519f7ce56f30165d64
- spikes/spike-v1-fixture/src/codes.rs: d51b3310164d288a71b31b33e6de8f1a5d48c8d8
- spikes/spike-v1-fixture/src/diag.rs: b04332a6851e054404337c14c5e7116a76734104
- spikes/spike-v1-fixture/src/encryption.rs: 89539ca51c3120735b38f6d5b080827205f2f9fd
- spikes/spike-v1-fixture/src/enrich.rs: caed4e34d0b5db41d83c01adbbc30d4557e2caf4
- spikes/spike-v1-fixture/src/extract.rs: 2c71f462324c081f26d66d792026a842a8880b4d
- spikes/spike-v1-fixture/src/hlit.rs: c586c414b19a11d5b40ff98fb199096e1a5d6153
- spikes/spike-v1-fixture/src/hmap.rs: ad6f14be141529369b695fe80f20c24d482e5b1a
- spikes/spike-v1-fixture/src/host.rs: 85556fe50dadcb49342bd9632b20f813943f3f75
- spikes/spike-v1-fixture/src/isolation.rs: 90a9e56224296290ae4d7569f5fab819df801c2e
- spikes/spike-v1-fixture/src/jobs.rs: 83a2249595199390dbac85765157273eb22ad96d
- spikes/spike-v1-fixture/src/lexer.rs: 28aeb0cc2158f099c26ea907e8af228b3b20b8f4
- spikes/spike-v1-fixture/src/lib.rs: 07402c2afb1af41d2ac50853be3ff5aad454f108
- spikes/spike-v1-fixture/src/limits.rs: bcffc85f4efbe99c61376d296acfc3bd8122f5bf
- spikes/spike-v1-fixture/src/main.rs: aab7f0d5466f5bb1cfbf0d97a6b89a3d30445818
- spikes/spike-v1-fixture/src/parser.rs: 54aa277c168726e1d175dfcbe18cdc6f669340ee
- spikes/spike-v1-fixture/src/policy_advice.rs: f037fd67abf63bbc80b6b682cd7f22c979261db1
- spikes/spike-v1-fixture/src/sema.rs: c3453b832a052b227d89bc9eca78847440141fc5
- spikes/spike-v1-fixture/src/string_literal.rs: 68670a44f878c4f204a4c6dec717e677a9b05ba1
- spikes/spike-v1-fixture/src/syntax_card.rs: 997d3d6b2a9601b0e9825e47b4c82e42fd14dc22
- spikes/spike-v1-fixture/src/tenant_model.rs: 0cc3ca6f5264b9716d09422ea06a2aab32dece5d

## Actual native verification after source-only checkpoint

- Native toolchain Rust/Cargo 1.98.1, offline, one build job; pinned current release compiler remains NOT_RUN. Exact baseline closure 33 blobs independently SHA-1 Git verified plus one exact prototype/example/app.aip include (blob 8d2cb26e1d5b66b51a3fb2baacd15b702853f114). No DB/service/worker required.
- Baseline (original production source + new regression): 1/3 PASS, 2/3 FAIL exactly intended (H missing guard/action information; H unknown-key accepted-key list). Positive two-domain canonical fact parity PASS across all five forms. Initial old-layout compile failed because generic prototype include was omitted from the local closure. Restored exact original include, then actual baseline 1/3. Exact standalone Cargo.lock retained with --locked.
- Candidate before formatting 3/3 regression and 12/12 lib unit. Scoped rustfmt initially found only new lines/test style; format-only edits applied and rustfmt --edition 2021 --check final PASS. Final native rerun 3/3 plus 12/12 = 15/15 PASS. Final source/test hashes above are superseded by these exact formatted file identities:
  - spikes/spike-v1-fixture/src/parser.rs: cc68e53027189e1f1109ad9d7dfe1cb75d45d000
  - spikes/spike-v1-fixture/src/hmap.rs: 3653034b61506a954b362cf416fc91bb12ec330e
  - spikes/spike-v1-fixture/tests/ordinary_authoring_repair_parity.rs: 9a29c89342529f7fa83e0a55cb6a9555a180e0f4
- The new test is automatically included by the existing full engine test invocation in tools/verify.sh. Hosted Verify and full RC are NOT_RUN; no gate/checklist/public syntax change.
