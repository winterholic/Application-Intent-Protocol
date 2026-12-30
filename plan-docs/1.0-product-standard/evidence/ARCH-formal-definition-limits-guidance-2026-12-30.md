# ARCH / CLEAN — formal definition limits and diagnostic guidance (2026-12-30)

Status: actual scoped implementation and native verification. This does not change language or SDK semantics, accepted numeric budgets, authorization, runtime operation constraints or the release gate. The normal product diagnostic messages previously pointed authors to a historical fixture-local proposal and recruitment-specific form examples. The production definition compiler now owns one formal budget table and generates the specification from the actual limits it enforces; normal diagnostics point at the formal product specs.

- Moved the exact same three policy semantic budget constants from sema into the existing definition limits owner. Original six parser/literal thresholds and all three policy threshold numbers are unchanged. Source comparison verified sema body byte-identical apart from those exact declarations/import. No change to diagnostics code or enforcement.
- Canonical generator renders `spec/definition-limits.md` from the nine actual constants, with distinct parser/AST/host/policy meanings; existing product README indexes the formal generated spec. Historical fixture proposal and original files/tests remain.
- Authored four independent equivalent host form examples of a small collection catalog inside the canonical syntax card. They demonstrate official E/H TypeScript/Python shapes and actually compile to identical execution facts plus metadata. The two prior neutral worked examples and every other byte of the syntax card remain unchanged; only a new host-form section is inserted. No new .aip input, generated SDK output or fingerprint corpus change. The normal include inputs remain precisely the two existing formal examples.
- Changed the intended four diagnostic registry fix references to actual existing formal product docs, and the language-mismatch guidance reference to the formal syntax card. Canonical diagnostic documentation regenerated, not hand edited. Its only differences are the four fix-text lines. The historical archived fixtures and original mandatory tests/CI selectors are retained; new generated-spec/host-form parity tests run in the existing diagnostics suite.

Eleven source/document/test paths, exact blob identities, composed on current main 57d511479e7f7c8f2a8f29c4705423e23330c134:
- `README.md` `7a8f2ba66ec10daa455c0263927a11c0e924d1bd`
- `engine/aip-definition/src/limits.rs` `b9292114708d7f1c80da64670ce39365a089ece8`
- `engine/aip-definition/src/sema.rs` `5d21a8d0e5db0fe58cd929142aafa6adf747055c`
- `engine/aip-definition/src/lib.rs` `53f8d5d9d8fdfffc9385d517a1aa5de56d109713`
- `engine/aip-definition/src/codes.rs` `9bd8720955f2234d5c90c3f441c494ed04090588`
- `engine/aip-definition/src/enrich.rs` `6a6bbef80cbbf158c0a17238070f62c2631d7c2e`
- `engine/aip-definition/src/syntax_card.rs` `c316c408e5976dbc2ce7d235f35d6f4fb660ab97`
- `spec/definition-limits.md` `6544f54c82d23d2bd73e3d023dcf7500dcf4b057`
- `spec/definition-diagnostics.md` `3ea0a2aa00f482d58a235c097e05aa09958b8f65`
- `spec/definition-syntax.md` `dacef3fd49bebdefea304f7ab6091855e55f79ff`
- `spikes/spike-v1-fixture/tests/diagnostics.rs` `eaab5345c2c1c4b228807a59186167ed0947cd5f`

## Actual local verification

- Actual native formal definition library direct rustc against the existing verified Cargo dependency fingerprint. Compiler script SHA-256 `9e2beeb10963992c89de038488c67d603a97c916744aadbacf8ba23e0c45dc05`; compiler log `c8a9510d19ec582b465fba7653e0e50b3fd083e91ca4d9d13feea2e37add0c4e`; resulting library `04789d3a5893dc813c92e0e181cc3ec7572c47097ef4d8a8439fc36478f6a39b`. Not a full Cargo-linked CLI.
- Actual canonical candidate generators wrote all three spec files; SHA-256 limits `7aab1f7c9aa90af4d9bf0c3f11005203961d221a709cd6a158eb6c3e83c64cf2`, diagnostics `615cd6b2693f892540c3efa4ad1fa8c2a91b4095460d846e47d3fbe5514fcea0`, syntax `143aae55d75dd17b443f4854dcd0d732f6d23b42b8f0e6ed3792cee87bef27f5`.
- Complete existing plus new actual native unblessed diagnostics suite 34/34 PASS, log `8a8f668a6e66e36ad177d69cf5c3e612bed1634d9a39bbbdf2c0ca8ec0913e78`. Covers accepted old worked examples, new independent host examples (same facts+metadata), actual generated docs, published code registry, source bounds/host-form guidance, and all original diagnostic assertions. Existing complete production_limits suite 17/17 PASS, including process-isolated small-stack and expression/policy budget boundaries; log `6b019b316d48ddfd10aeb724c2621e8bba443bf98a3cf3971b60971a1a50687f`.
- Actual independently linked native baseline/candidate differential: eight declaration outputs (two formal neutral examples, historical fixture/demo and four new host examples) exact execution facts+metadata. All 107 registry entries unchanged except exactly the four specified stale fix texts; five actual emitted diagnostics (wrong binding, H shape, source bytes, token count, wrong-language hint) differ only in help, with coordinates/messages/codes/other wire fields exact. Log `86c7fe8235730ca48c4e2218ae9bbba9e2fae0a24f24b3db9242ad8adea1a3db`, harness `2822f2e36de682132335752f445d4750fc8cea29d932b78c949a9368ba146270`, actual baseline/candidate JSON `eeb4cc162c862875f5903bc9eed94fc670186511875a77c23d9ce63720a308a3` and `bcc9f37fb6249436a8f148195f5806fe12740a7421679aa5dda93cfd864c8f2f`. All four formal doc snippets accepted.
- Actual configured project Rustfmt --check on six changed implementation/test files PASS. No new compile-time include source or package inventory requirement. Formal existing links point at present repository docs. Prior source package mandatory canonical examples and historical test selectors unchanged.
- Current SDK corpus pins preserved exactly; no new definition files discovered by its input scanner. Full current SDK golden verification, linked product, alternate-feature and complete RC are independent/not claimed by this package. No release/deployment authorized.
