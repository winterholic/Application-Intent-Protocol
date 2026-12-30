# SDK query SSE semantic request correlation — 2026-12-25

Reviewed source base `c59334fe496fb73f45143a50029933bd43a557cb`. The SDK source/test and its documentation are unchanged at integration parent `7a588656a9173f078c97b9647ea14ff889be3b62`. This is distinct from the earlier HTTP successful-status and truncated framing fixes.

The documented request correlation and safe response-header fallback (SDK.md blob `b6dad7443f8d51c4dc0f442d6ee5ca39f40a267f`, lines 183 and 192) permit an 8–64 character safe request identifier. Python direct query SSE retains that header on semantic failures. The original TypeScript direct query SSE discarded it on five actual cases: terminal error event, duplicate digest, malformed JSON, invalid generated row value and missing initial snapshot. An actual loopback TCP peer, with both SDKs and the same query, fingerprint and seven response modes, reproduced those discrepancies. Normal snapshots and unsafe-header omission already agreed.

The narrow TypeScript fix captures validated response-header metadata after status/media admission, attaches it to stream-semantic failures and generated row contract errors, and preserves unrelated validator failures. It does not trust request IDs or retry hints in stream event data. No frame status, authentication, cache lifecycle, wire value, retry, WebSocket or managed event behavior is widened.

- Original transport `05ce2beb7047670a538942b0138d1ee49418912e`, candidate `53480d1a7259689c50003836a1691cc063ad1e5f`.
- Original regression test `6427fc1c9017a43e66fe71defa038d0766078a5f`, candidate `f695848bf388ddfccdb8b3896530517387bf80b6`.
- Actual TCP seven modes both SDKs exact, 14 subscriptions and no automatic retry. Same red reproduced independently, then green 7/7. Both safe correlation and unsafe-header/forged event metadata controls hold.
- 48/48 focused subset, full selected TypeScript 365/365 (32 paths, includes focused tests), Python 181/181, strict generated TypeScript 1/1. Independent focused request-ID and SSE refusal tests 23/23. These counts are not additive. No new dependency installation, current native build, live SDK service or managed worker run; retained compatible codegen with existing mypy/tsc used for generated binding gates.

Evidence: full candidate and raw archive `libfile_69e09dc86b04819185a6f98f1c6140dc` SHA-256 `f3dd0ed892020e3f88f0557a5dbe7ac9e89810dc5ffa7c0011cf4d5d31b18489`; independent red/green TCP and focused logs `libfile_3f5280def3a081918cefdb9f639f46c7` SHA-256 `bd1c599fdfefea3f0741f6fe87fd33f2494c906bcd2a0bc8a62dace574e43486` (includes initial incorrect focused path invocation, corrected with unchanged source).

OPS-06, G-02 and APP-10 remain IN_PROGRESS for the original managed/native gates. No WBS or release state change.
