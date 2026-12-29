# Extension value domain architecture — linked verification (2026-12-29)

Candidate `9f690a5ea2290dd86d63ffe3df1661de8c46d450`; original stage `653a8ff14ace04215f313608da8c82b390a2a8da`. Normalized List/Record descriptor and extension value acceptance ownership is consolidated in the definition crate's pure `value_domain` module. Existing semantic and read scalar export paths remain available. A single primitive domain controls List and Record values; Worker shares a single extension dispatch while retaining independently existing nullability, ID-wire, range and diagnostic policy. SQL scalar conversion stays in read. Write's direct definition dependency is test-only, so moved to dev-dependencies; read remains a transitive dependency path. No public grammar, runtime capability, provider behavior, error contract or gate changes.

Actual isolated definition execution: Rust 1.98.1, exact candidate source, cached pinned dependencies, 94/94 passed (existing 88, five independent new boundary tests, one temporary exact old-source differential test). Differential checked 2520 values and 48 descriptor parse comparisons; zero mismatch. Temporary oracle used original sema/read source blocks with only namespace adaptation. Raw log SHA-256 `e2387d5cd17de859954183d71eae338c419f1f2090053f6b61efd3c55ca453cc`; raw archive Library `libfile_06d28afdb97c81918d5acec8e1777e1c`, zip SHA-256 `038397157b85b4a117a46bcef22338ef1c84e6866cea8dac663cf5f6aa21ae47`.

Exact linked default-feature source closure is listed in the adjacent 143-file path/blob manifest. Existing root lock is preserved as source evidence. For a minimal workspace (ten members by existing wildcard), dependency resolution may prune unrelated entries; verify selected versions against the original lock. Linked read/worker tests and direct write graph check were subsequently executed as described below. Test-only DB compile environment must obey existing explicit loopback/isolated high port guards; targeted pure test filtering must never run database tests. No DB, HTTP, worker-launch, provider, SDK or RC claims. No ARCH completion or integration approval yet; the existing main layout has not been built/tested by this receipt.

## Actual linked default-feature execution
- Exact 143-file source closure, root lock subset resolution: 504 original packages → 412 selected, no new version/source/checksum. Rust 1.98.1, offline Cargo; default features only. Only pure unit-test filters ran. No PostgreSQL server was started: an unused explicit loopback endpoint supplied compile-only test guard values, and no DB/provider requests were made.

| Command | Outcome | Raw SHA-256 |
| --- | --- | --- |
| `cargo test --offline -p aip-read --lib scalar_domain_tests` | PASS 2/2 | 5774f6429439a3b766215dc95fe2f6007cc3be60a451a09430bf22b6538fceb7 |
| `cargo test --offline -p aip-worker --lib value_tests` | PASS 8/8 | f18db98d3b43f22c779d52f186244214445d912aac631fef3ea3ff3ae932bd3f |
| `cargo check --offline -p aip-write --lib` | PASS | c02dbd1c7a18d24e38c2e390c33ec283718e945c2ad56f70937dd953f3db3dbf |
| `cargo tree -p aip-write --edges normal --depth 1` (candidate) | direct definition edge absent | 791d1c0cf47266442d57bcaa73e0e469afead4e40ef61aa4d41231b5b6a12fa9 |
| Baseline Cargo metadata | direct definition kind normal | 8ebd213a2d5221e5ee0dd53f2bd11eab86e57f10973309cbab0626f6eb79d0b5 |
| Candidate Cargo metadata | direct definition kind dev | 2d48e76bb098e681fe0d76db6aea41c6ebcb7be25fe80246637c4a7016592a31 |

Worker acceptance test uses all three existing ID-wire modes, input and output diagnostics, and value-preservation control. Existing read scalar domain tests pass. The direct production dependency edge is removed; definition remains reachable transitively via read. This is a genuine scope reduction, not a claim of complete dependency elimination. No provider, network/DB, full workspace, pinned release toolchain, RC, public contract or checklist promotion is claimed. Historical main namespace layout remains independently NOT_RUN.

Complete linked raw archive: Library `libfile_c32b1339fd348191aeed91dddd371cbf`, zip SHA-256 `43f5b66f93c793d2611b1c5fe0610291af3193084a85153e58de60e8f3a04a1f`.
