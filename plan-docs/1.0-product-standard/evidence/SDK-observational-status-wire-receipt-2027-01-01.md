# SDK — existing wire refusal syntax for observational write status (2027-01-01)

Scope: SDK-02 ordinary receipt interoperability. Existing mutation validation, pending settlement, request identity, retries, server authority and public/generated interfaces remain unchanged.

## Actual mismatch and correction

Exact owner main `ab7f497ee27620d92d18317727dbb2930186795d`, tree `8b0ea32ab234af839f5cea0ce49dc854379a5cf4`. Prior installed TypeScript tar SHA256 `5548fa6b1aab2e629c3e11529c86ed2211f2f9cc59933d8cd7298974c2e42c6e` and Python wheel SHA256 `6b08cfca2090c1807b44ca418364ff2d61539573b596f255077a8b5485843fcd`. Actual both installed SDKs, both ID wires and Python3.12.16/3.9.25: existing apply rejects malformed failure code and remains WriteUnsettled, but observational status returned `not-wire` and `WIRE.bad` as ordinary failure responses. Existing unknown but well-formed future code and WIRE.NOT_FOUND returned correctly. Pending key did not settle.

Both SDKs now use the same pre-existing WIRE code syntax as ordinary apply (TypeScript private predicate extracted/reused; Python existing regex reused) when status gets a failure envelope. A malformed code is CLIENT.PROTOCOL_ERROR with existing response correlation. Valid future syntax, existing business/platform refusals, success receipt validation, response metadata compatibility, observational status and same-key recovery remain. No status-driven settlement or retries, no broad failure metadata validation.

Exact source/test checkpoint `5de80929a9f16974b0f129c95a6e4e32af36f0ee`, tree `55be833ed5ff06723fe4f8fe4856c8f400d7ecb1`. Existing required Python and TypeScript status test selectors are unchanged; the latter retains existing generic status-wait fixture location. Actual TypeScript7.0.2 strict compiled and installed npm tar SHA256 `b1b4403d43db0dfdd6de2e049068f5fdc85f41507531b0f46ed1fc42e90cdbc3`: all34 SDK module paths equal except compiled transport.js; all declarations and other JS equal. Actual Python wheel SHA256 `fc8b33d14b5fc245719e28135385b3ffb4f0a38870db170ce86337ced9c31c9f`: all12 member paths equal; only aip_sdk/__init__.py and dist-info RECORD changed.

## Actual verification

- Permanent new real TCP loopback Python and TypeScript tests cover malformed non-WIRE, lowercase, empty, invalid syntax, newline and non-string code values; future well-formed code, NOT_FOUND and successful status; original safe header correlation, pending key not settled by status, exact same request/key retry and no extra requests. Both wire modes; TS raw and typed facades. Actual source focused1/1 each.
- Prior installed TS targeted new test fails (0/1), actual Python previous wheel targeted case fails (10 failure subcases each interpreter: non-string controls already refused). Corrected installed TS complete existing status-wait suite **11/11 PASS**, including actual loopback typed extension and jobs wait retained. Corrected installed Python complete existing PythonSdkTest, RequestIdTest, TransportBoundaryTest, RetryMetadataTest and ExtensionAndTokenTest **166/166 PASS each** on actual Python3.12.16 and3.9.25. Zero skip/fail. Actual pinned mypy2.4.0 strict six files PASS.
- Current actual linked CLI `83ac6a775871aacfbae690a59e2283c29356ae92`, tree `ca15aa1f5276e8be8804a6371562682ca7a15195`, SHA256 `293265b2974b976e7c7068ebaa92d2cf6fbaaeb3f0e802f7f622ee2f46debf8d` (current reviewed diagnostic-only runtime source). Actual normal + opt-in ordinary Time-create sidecars generated for neutral Publication both wire modes, fingerprints decimal `ca10ebdaffe81b74fd329a4fd881978f4775c6013546e375c93f3b41a7f2806f`, safe `eadb655b9996bba1a0f9404852298d846ec7670f732fb0872f67bcd3a7e0495f`. Actual old/new installed generated helpers over real synthetic TCP: TS2/2 each, Python4/4 each; old observed malformed status returned, new refused it with CLIENT.PROTOCOL_ERROR and safe header. Future/NOT_FOUND/success all retained and pending only settles via retry_pending/retryPending. Exact TS2 apply+4 status, Python4 apply+4 status (existing default retry budget), same body/key throughout; no new behavior claimed for native DB server.
- Previous mandatory Python strict generated typing 15 PASS/4 known pyright FAIL remains explicit, no full RC or new acceptance claim. No generator/engine change or Cargo compile; RELEASE_BLOCKED.

| Actual raw receipt | SHA256 |
|---|---|
| baseline-312/39.log | acb9c01ca37325e11d6e5320ab8f058ba5ed5948b36b2722fdebcaff9a956059 |
| baseline-ts.log | 2b47a8976733a3fb8164c626aaea8f7301d3e6e1b71e7a8fe69a6e5dde056a7a |
| source-python-focused.log | e6aa16263ef156cc035c4c87ca0d1d2415acdd6ca1fbab910a93edf93bec0e0e |
| source-ts-focused.log | 18ba899fd146dce78ead4f98b03eb45e757bff561e4384a8414793ba4d473ca8 |
| permanent-baseline-312.log | 58340ce7571f5684f629ac405d99b15c5651dafb67a0704fd9a2c3175a42610b |
| permanent-baseline-39.log | dac09d26a813e239297fbaedbca7201fe40824bc3b4da8ba65eb767216f0b4ff |
| permanent-baseline-ts.log | d6ab7396889de32b0a7b043aeb6510753267d5e116a47a91b1000375b01a08ae |
| final-full-312.log | 8881ea44d2a0d240caafa6af9a8cf6aeea937ab82976f602ccb3806d6499cfd3 |
| final-full-39.log | 844f852bd5c1a8b5e42da7a2afe87706b50c0154cef4a72183dc98a40f4ab286 |
| final-full-ts.log | d017a6b5dc7f89ce29ce9425f2a2242aeebac131091764228fd5b4e323b14aca |
| compiled-differential.log | 53b689a2cea284c07f8f0f1066673ef9c7d4860e7dd54a3b560c952176b62fcd |
| wheel-member-diff.log | 9e8adb0744efc0ffd9a892aef174156b518937e0de4a32f7320e9d68a771508b |
| strict-source.log | ab35ee42183d4d6d3ba483825ab037d18a5a15622d03be01d82220b1564851ff |
| generated-old-312/39.log | 36c4c68e857635b30369e64ff19f2996b8d5be0478eede65333bfb6616021c2d |
| generated-new-312/39.log | 907ce996ea06d03ff9ec38459522f9dcf9051f9a1b3201d993fb80e888bd6f14 |
| generated-old-ts.log | d62fe94067f78eee4e87b7b4f51488e7b3aa249b87257d1e121472c12920bb55 |
| generated-new-ts.log | 4e768bf556212c152f7a37ea854d0569715a9f2d1e3d0daae65e01a951b01194 |

Actual artifact packages and generated fixtures/receipts retained privately for review/replay.
