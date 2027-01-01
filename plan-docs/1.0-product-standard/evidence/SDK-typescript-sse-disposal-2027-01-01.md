# SDK — TypeScript stream disposal and completion are independent (2027-01-01)

Scope: SDK-02 existing operation and query SSE lifecycle, shared parser. Preserve all public/source-generated interfaces, server semantics, wire, retry behavior and acceptance gates.

## Observed baseline

Exact owner main `903cbd5ea6e492e8b5e5a672715fe2158768d9ed`, tree `9c0288837a09f46356b1829c2a1a5b86c08a55e5`. Its TypeScript SDK/runtime/package build inputs are unchanged from the prior isolated installed owner tar SHA256 `0af61c874b25f1ec43f7573822cf3c34164e6cacb11934d5942c48c3e840a496` (verified exact Git path comparison). A valid custom Fetch implementation may return a ReadableStream whose underlying cancellation starts immediately but its cleanup promise remains pending. With the installed SDK, low-level iterator return, malformed chunk, and malformed UTF-8 all stayed pending past a 200ms observation window, even though cancellation was requested exactly once and only one request was sent. Releasing the test-owned cleanup promise allowed completion. Invalid SSE media separately rejected with the expected protocol error but failed to cancel the unused response body. The permanent added suite records 3 existing PASS /4 new FAIL against that same installed SDK; no skip.

## Correction and compatibility

The shared `readSse` parser now requests disposal of unused invalid-media or pre-aborted bodies when it owns the unlocked response. Once a reader is acquired, an idempotent cancellation request is observed for rejection without prolonging completion; the reader lock is released promptly. The original parser protocol/abort result and response request-ID correlation are preserved. No extra transport request/retry, no API or declarations change. The SDK does not assert that custom underlying transport cleanup is complete when its caller returns; it requests closure and releases its own reader. Late cancellation rejection is observed without an unhandled rejection.

Exact implementation/test checkpoint `abdabfd286fa7f5b5af6e23e02905f6536a362e7`, tree `d15bf07e9c86abe602e0ad7a38bf84e7a41e5da1`. Only product infrastructure.ts and existing permanent receipt tests changed. Existing required portable selector remains unchanged. The existing Python stream lifecycle fixes and installed 24/24 suites on both supported interpreters are independent and unchanged; this correction did not rebuild or change Python.

## Actual verification

- Pinned TypeScript7.0.2 official strict SDK build + isolated offline npm install; candidate npm tar SHA256 `dd4e07e913654184968c0a78ccd34b00d4cce526cfd6a96b67ad6513278af6a5`, Node24.24.0. Initial local source archive omitted the existing protocol crate metadata input; exact Git input restored, ordinary build succeeded. This was not a product failure.
- Actual installed SDK artifact comparison: 34 matched module paths; only compiled `transport/infrastructure.js` differs. All declaration files and other compiled JavaScript exact, including generic request/cache and typed façade. No generated binding change.
- Existing + new permanent suite on corrected installed artifact **7/7 PASS**, zero skip/fail. Actual source suite also7/7. Tests cover direct parser return, malformed UTF-8, invalid media, pre-abort, low-level operation/query return/malformed/media, typed operation malformed/active abort both wire modes, original protocol/abort result, one cancellation/request, reader lock release and late rejected cleanup. Installed imports are redirected only to the actual compiled package.
- Retained existing installed operation and query refusal suites **22/22 PASS**, zero skip/fail, including real TCP loopback fetch chunk/terminal, terminal diagnostics, truncated response and active abort. Retained installed parser/read subscription scope **19/19 PASS**, zero skip/fail reported for selected cases, including real query disconnect, unchanged cache invalidation, ordinary cancellation, split UTF-8/CRLF, preflight/late custom transport. This is scoped selection, not a claim all infrastructure tests were run.
- No Rust build, provider interaction or public release. No full RC performed; RELEASE_BLOCKED and previous mandatory Python pyright four failures remain.

| Raw receipt | SHA256 |
|---|---|
| baseline.log | 18fcb943e0e24a6bdf14ab8c9f07a20921da9272f258bbce9c19b02fee50b571 |
| baseline-invalid-media.log | 0d8f99772005dfde5fcde8a424ea5295ef87df0088f25d1eacf4911d0c24cf0e |
| permanent-baseline.log | 6637199ceeb5e23193fd30c15f5163091476223b946c7bb1b5b6dc7770541dab |
| source-tests.log | 12e54e72b8e2d45b855431f824c330de4e5a7c5e6284ba05279fbda97b976e73 |
| installed-final.log | c515a21444033a8f520e809b228e09cfa2dc354fa1b3824d46d27151de1858f5 |
| retained-installed-stream.log | 43cffdb6891e0af3271071e59588697e22a3fb18970a76bf90d1a4c977f7c456 |
| retained-installed-parser.log | 27b30a5649f7d79136f594fa514d2e45564cca5f6fce531a9e719e9538f615d1 |
| initial-build-input-missing.log | 0dfa16eb2dc000df21cc7329396cc24c21aec259c10ed54ed27abc0db947f32a |
| build-sdk.log | ed8c3ee57691a8875617234463b8a65a2e09a1ab593e84b99fe4ae409373b956 |
| compiled-differential.log | 1a6ca3a09de979c90f39a83e01c1413bc9bff731a18e742b4074581159c71740 |
| npm-install.log | a5fd0d8eb89bc8e4fc9567a8403d8ce68d7983efba053cad5c6f1e63d591fb26 |

The privately retained archive includes actual raw receipts and npm package for replay; no new acceptance status is claimed.
