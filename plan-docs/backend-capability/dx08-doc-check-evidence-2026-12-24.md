# DX-08 documentation example-check hardening (2026-12-24)

Baseline main `027da49bbb7a34e68d7685a61c9664d869aea949`. No public DSL/contract, compiler, CI trigger, release, deployment or acceptance-state change.

The existing `product/tests/doc-aip-examples.test.mjs` entry remains the actual product CLI check gate. The check now explicitly rejects unknown/empty declarations and unfinished AIP fences instead of silently losing them; handles CRLF, indentation, long markdown fences and non-AIP blocks; recognizes the existing extension/transition fragments as intentionally not executable. CLI invocation uses explicit repo root, only minimal environment, bounded execution and output, stops on an environment/process failure and cleans its own temporary files. Malformed failure output stays a failure without dumping unexpected payloads.

Executed against exact baseline documentation + staged test:
```sh
node --test --test-name-pattern='doc parser|documentation corpus' product/tests/doc-aip-examples.test.mjs
```
4/4 parser/corpus tests PASS (Node v24.24.0). Found 11 complete examples and 2 explicit fragments in current documentation, no malformed examples; 11 complete meets the unchanged minimum-10 floor. These are extraction and diagnostics tests, **not** proof of AIP syntax validity or execution.

Next capable environment:
```sh
cargo build -p aip-cli
node --test product/tests/doc-aip-examples.test.mjs
```
Actual compiled CLI example checks remain NOT RUN here; Rust toolchain/binary not available in this worker environment. Fresh-checkout end-to-end execution, SDK example parity and agent performance remain open. DX-08 stays IN_PROGRESS.
