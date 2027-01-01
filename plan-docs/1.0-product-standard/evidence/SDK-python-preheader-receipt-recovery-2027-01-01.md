# SDK — built-in Python HTTP opening failure and same-key receipt recovery (2027-01-01)

Scope: SDK-02 ordinary caller transport and existing unsettled write contract. No server authority, request format, newly generated ABI, public method, transport injection contract or release change.

## Actual baseline

Exact owner main `5577e5148abdef5d5b57c51a673428c0719b220f`, tree `0cc05aa3704f9bc6c51ecc1c990cbf971b8530fc`. Current installed Python wheel SHA256 `127ca81ac3c2b78cf5e2c5e904bace449a0a6e3f726b5a359d8238547e4c9d1e` (same exact Python source since prior stream close merge). Actual default urllib transport on Python3.12.16 and Python3.9.25 receiving malformed status framing from a local synthetic ordinary HTTP server raised raw `http.client.BadStatusLine` on read and write, without SDK code. Both safe-number-v13 and decimal-string-v13 receipt values reproduced it. Apply retained the original pending key, but skipped its documented unsettled error/retry mechanism and surfaced raw transport exception. Later same-key recovery worked.

Installed TypeScript current tar SHA256 `5548fa6b1aab2e629c3e11529c86ed2211f2f9cc59933d8cd7298974c2e42c6e` real Node24.24 loopback showed the corresponding malformed-opening read raises its existing Fetch TypeError while apply throws CLIENT.WRITE_UNSETTLED with the exact key and then resolves same-key retry on both wires. This change does not alter TypeScript read error type.

## Correction

Classify non-OSError `http.client.HTTPException` from the built-in `_OPENER.open` phase as existing CLIENT.NETWORK_ERROR, without incorporating malformed response text or manufacturing an unavailable request-ID/retry. The actual response body processing is outside this catch. Preserve normal HTTPError handling and already documented OSError/RemoteDisconnected behavior; preserve injected transport exception behavior (no wrapper). Application writes use their existing same-key retry budget and WriteUnsettled mechanism. Status remains observational; no new automatic retry or key, no server write logic.

Exact source/test checkpoint `ed5fcbff89acd513510db609595a108fcaf73e46`, tree `294c5b9a6a131bb1feed59347e9570a8a7341776`. Product Python wheel built offline using the exact package prepare workflow; SHA256 `6b08cfca2090c1807b44ca418364ff2d61539573b596f255077a8b5485843fcd`. All12 archive member names unchanged; only `aip_sdk/__init__.py` and dist-info RECORD change. No generated binding or SDK public metadata difference.

## Verified actual results

- Existing permanent TransportBoundaryTest now includes invalid and overlong status framing before headers, both receipt wire ID forms, ordinary existing disconnect/OSError and HTTP refusal diagnostics, valid follow-up read, pending write error with exact request/key, status observation and retry_pending definitive same-key receipt, injected raw HTTPException preserved. Actual source focused3/3 PASS. Actual old installed focused suite3 tests with eight error subcases per interpreter (raw preheader HTTPException), injected transport control passes; corrected installed tests pass.
- Complete installed PythonSdkTest, RequestIdTest, TransportBoundaryTest, RetryMetadataTest and ExtensionAndTokenTest **165/165 PASS each** on actual Python3.12.16 and3.9.25, zero skip/fail. Actual pinned mypy2.4.0 strict six SDK files PASS. These are scoped installed caller/transport suites, not full RC.
- Actual existing generated ordinary write sidecar proof: current exact linked CLI f53e1c2fc0fefe4f1333fd83abd73886788bec4b (SHA256 dd7ddb2efa00e9055409bc977b0415c45d934ff61148ad19e878f23d125a4597, unchanged engine/crates/Cargo through owner base) generated normal and explicit opt-in bindings for independently designed neutral Publication with Time field. Existing declared Id typed helper used on real loopback. Actual prior installed wheels on each interpreter/wire exposed raw BadStatusLine after first apply, key still pending (4/4 observations). Candidate existing retry budget sent exactly three malformed-opening apply attempts, produced WriteUnsettled with original key, accepted status only observationally, then retry_pending fourth apply returned typed declared ID and settled key. Each of four interpreter/wire cases sent exactly4 apply and1 status with byte/data-equivalent request and key. Initial label-only fixture correctly generated no affected create helper; adjusted to existing affected Time declaration and reran without product changes. Actual generated helper evidence is synthetic response transport exercise, not native DB or new generator coverage.
- Prior mandatory generated Python strict gate 15 PASS/4 existing pyright private-use FAIL remains explicit; this implementation-only correction does not change signatures or generator, no full mandatory rerun claim. RC remains RELEASE_BLOCKED.

| Actual raw receipt | SHA256 |
|---|---|
| baseline-312/39.log | 517edb8b0b3a4469cbcff7950656a78e02fe96a7ddb1af10e689baf0b63206b4 |
| ts-baseline.log | 1ce9977815f3e637ff577fe9762d3e07abbef80b46da2318f653466ee63838d9 |
| permanent-baseline-312.log | 30d9fa97092a04c336deddc6bee98d87d367e803a7f53435446ec803df828c4d |
| permanent-baseline-39.log | 6d3b6a0b4e7a7a3f644b73325be6b25766fd8b5bac5bc4a99586c5df7fc7fec8 |
| source-focused.log | 5234f9a6d24f9f35439dc91ed99a0f542cd66be73d53eea5125f61c629bd64e9 |
| final-full-312.log | 3998919e2d185af6ea8159fb977d5b8ffe2c68cb7f3563917aa225bfde5b8266 |
| final-full-39.log | a25a87410ebb737b010ae894bca54d03c331892f269d89a1ade1e2f430895b7c |
| strict-source.log | ab35ee42183d4d6d3ba483825ab037d18a5a15622d03be01d82220b1564851ff |
| generated-baseline-312/39.log | 8420143bca8dc9ac2cdb84eca00cccfca2bdf400c72a109002fd7a967b85e684 |
| generated-312/39.log | 5c670bff6c7423bf378e77fa62d0c0f12623eb24fdb4e160552fbc2b086e88c2 |
| generated-initial-failure.log | 6bed83f0ad67c45fa5337ab0539fc2ca25f6b4256c42d59428c297113ce548e1 |
| wheel-member-diff.log | 9e8adb0744efc0ffd9a892aef174156b518937e0de4a32f7320e9d68a771508b |
| wheel-build.log | 8c0ccc4dc1e8d1a8785065a32255fd9e719d7c67309f88eb7befb58bfde54ca4 |

Raw receipts, current installed candidate wheel and exact generated neutral fixture retained privately. No hosted or release acceptance change.
