# Main-specific message receipt required nullable fields (2026-12-29)

Exact main base `41cbee7457bb5aa016296999998956d2a2950f5b` tree `7da1fe24a6bbe2b592e9a45c90a5b9724799ce71`. Exact tested main-only compatible candidate `7de1002ed95991c0d4562e68a2fdb9a448a50aba` tree `5066da04d49991ac7b56d59034563c491a897c3d`. No server, public wire, auth, new capability, gate, checklist or release changes.

Actual main source closure 27/27 SHA-1 verified prior to changes: 16 TS SDK source modules with original spikes paths, 7 Python SDK files, 3 shared loopback harness files, 1 prior infrastructure regression. Stage candidate source difference limited to main's original module docstring old-path reference; preserved, and all 3 shared test/fixture candidates identical to stage. Exact four candidate blobs verified locally 4/4. Native stage code and main separately executed, not inferred.

Actual exact main baseline with new scenario: `node --test --test-reporter=spec product/tests/sdk-parity-wire.test.mjs` 34 PASS/2 FAIL, confirming extra malformed ack and nack dispatches and incorrectly successful missing nullable message fields. Candidate actual 36/36 PASS (~846ms) plus `python3 product/tests/python_sdk_infrastructure_test.py -q` 15/15 PASS. Existing same-wire TS/Python local HTTP neutral equipment/calibration queue: explicitly null payload/last_error, empty claim, valid lease, bounded two-page dead-letter read; seven missing receipt fields raise CLIENT.PROTOCOL_ERROR with header correlation, two invalid caller lease payload omissions raise WIRE.BAD_VALUE with no extra dispatch. Explicit expected contracts guard both SDKs from synchronized false success. Real local transport, synthetic peer only. Native Rust/current DB or external broker, mypy, generated SDK package/RC NOT_RUN, no claim of those outcomes.

Changed exact paths and blobs:
- `product/python/aip_sdk/_infrastructure.py` `c02ade3228373482ee3c7682cd4a3b15bbe9345c`
- `product/tests/sdk-parity-wire.test.mjs` `1cc22202cefbfcdb934a5df070077f95bfafe4d3`
- `product/tests/sdk_parity_driver.py` `ff3a7aaf81b8ce1e176ea02d464c4a64182fb634`
- `product/tests/fixtures/sdk-parity-routes.json` `941f3a78718c97ca3c8643a45251bbc85e0b6985`

No test or release gate retirement.
