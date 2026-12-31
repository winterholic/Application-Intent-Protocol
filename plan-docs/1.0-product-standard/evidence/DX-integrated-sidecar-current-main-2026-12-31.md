# Exact integrated current runtime verification (2026-12-31)

The independently reviewed typed standalone aggregate sidecar and writer/manifest/cleanup packages were composed on source `cfdc1d58ee6192d429ffe0d72160a2db1ca7ec3e`, tree `00efb0f9ddd318e3ee78f5b9d2ecfee1286dc862`. That exact clean checkout was fetched and checked before building. Subsequent main `9b994bda1a83fc8c464f4cd1b24d7b4b4bedf6ea` tree `57df876748e2a0739d5dbd4c99aa0546b17fb7b7` differs in three paths only: SDK semantic E2E workflow selection, new independent Boolean relation-keyset fixture, and its evidence. No product runtime/SDK source change between those revisions.

Actual pinned Rust/Cargo 1.101.0, offline locked `cargo build --locked --offline -p aip-cli --bin aip -j 2`, dev debug=0/incremental=0 completed 47.84s after environment reconnect (confirmed no concurrent prior compiler). Linked immutable CLI SHA256 `e0783bb40309461171ffdfd2e1d588c22246473227a7aaccf1decdb58e490bd2`. Build stdout/stderr log SHA256 `2047510d9125d72a8868391fdc7ff3c2575b83dd783f067382acd18636f5fcaf`. Actual completion receipt retained. One shared compiler turn; separate release/debug package verification can reuse this exact linked artifact.

Actual `AIP_BIN=<immutable cfdc-linked CLI> node --test product/tests/author-workflow.test.mjs`: 12/12, no skip, 23.585s. Existing catalog, stdin, five-form parcel, ordinary author workflow plus strict generated sidecar TS7.0.2 and mypy2.4.0 consumers in both wires and mismatch/CLI flag cases. Actual author log SHA256 `ae018ecbabda932dedf11fa44a208833efc2200d047ebc194df748ea5f4f4d1c`.

Actual fresh isolated PG17.12 native `node --test --test-concurrency=1 product/tests/ordinary-generated-decimal-aggregate-native.test.mjs`: 4/4, no skip, 6.072s. Earlier ordinary generated Decimal helper assertions preserved in both wires; actual native generated TypeScript/Python sidecar, raw HTTP and independent SQL oracle equal in both wires. Test-owned database stopped. Actual native output records (in run order):

```json
{"wire":"decimal","expected":["8.00","4.25","1.75","4.25","0.00"],"python":{"results":["8.00","4.25","1.75","4.25","0.00"],"errors":["WIRE.NOT_EXPOSED","WIRE.FILTER_NOT_ALLOWED","WIRE.BAD_REQUEST"]}}
{"wire":"safe","expected":["8.00","4.25","1.75","4.25","0.00"],"python":{"results":["8.00","4.25","1.75","4.25","0.00"],"errors":["WIRE.NOT_EXPOSED","WIRE.FILTER_NOT_ALLOWED","WIRE.BAD_REQUEST"]}}
{"wire":"decimal","sidecar":{"integers":[2,1,4,2],"decimals":["7.50","3.75"]},"sqlOracle":true,"rawParity":true}
{"wire":"safe","sidecar":{"integers":[2,1,4,2],"decimals":["7.50","3.75"]},"sqlOracle":true,"rawParity":true}
```

Native log SHA256 `46ba67873eb42e38e746d3de602bf9b6f8281fa3b90419bd0fc5f688040d3f91`.

Actual normalized comparison with previous verified runtime SHA256 `1d60e14f6d2cc33dc177676b859c35269fafb0294e85366eef19593c45d6386c`: 36/36 exact outputs (default/canonical/aggregate-request catalogs, normal TS full/read-only and Python bindings across mixed, no-aggregate and calibration definitions in both wires), complete CLI stdout/stderr/exit status and generated file bytes equal. Separate comparison with verified standalone sidecar candidate linked SHA256 `c429cef1f8287cd2067b755c3aa4cf0a15a433015709e9ee0e3a433e502a2b4c`: opt-in sidecar TS/Python generated outputs exact 12/12 across the same three definitions and both wires. No golden expected output edits. No public contract/fingerprint/remote route change is inferred beyond this bounded scope.

This receipt is evidence only, not a release, full fresh-installed distribution or full RC. Full current RC remains blocked by the established product/G1–G9 gates; no new support decision.
