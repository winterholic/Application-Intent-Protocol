# Real-loopback TypeScript operation stream terminal diagnostics — SDK-02 / OPS-03 scoped evidence

Exact stage base `e29b3da2f7f606d99cc4e32fcfa3c9ba1bb659e3` tree `20cbb84244e48195b47640d5e7338cf4585b7da9`; candidate `9f502760349672bbc8c890efd3760dd634848395` tree `3e6db702282aaddc14b7ac669174ba0da006046b`.

The existing TypeScript error path spread the response diagnostic context into a new object. Request ID metadata is stored in a WeakMap, so spreading loses it. The actual Rust transport's `stream_transport.rs` (blob `02d658a440010e1896800edb3ee06b8c7daf0b96`) emits code/msg and optional ordinary business failure fields, not request ID in the SSE terminal frame. The existing Python client retains the HTTP response request identity. This candidate projects the already supported terminal fields and associates the projected object with the validated response header, preserving ordinary error code/retry and validated business code/message. No new wire/grammar, fingerprint, provider, public feature, or gate change.

## Exact closure and execution

Node v24.24.0, actual HTTP `fetch` to newly created ephemeral 127.0.0.1-only test server with synthetic neutral requests/frames; no external services, real credentials, database or AIP service. Loopback tests include the exact session+operation path/body/header assertions, typed Unicode chunk/result, terminal ordinary and business refusal with HTTP request ID and retry code, a short incomplete response body rejected even after framed terminal data, and active cancellation preserving the original reason and closing the actual server transport.

All 13 source/test modules were reconstructed from exact stage and their Git hashes recomputed. Candidate source/test hashes verified:
- `crates/aip-transport/client/typed.ts`: base `834524420284a0f04916675e5827b0eaa5448eb2`, tested `834524420284a0f04916675e5827b0eaa5448eb2`
- `crates/aip-transport/client/operations.test.ts`: base `67609ead1f27aaf122e2d638a7ae917515b62d04`, tested `67609ead1f27aaf122e2d638a7ae917515b62d04`
- `crates/aip-transport/client/privacy.ts`: base `96c55caa1c7193fec9652345b504f9693f23b8d4`, tested `96c55caa1c7193fec9652345b504f9693f23b8d4`
- `crates/aip-transport/client/query-websocket.ts`: base `624a443203d4eee09606ccabb45af0ab6c1617a8`, tested `624a443203d4eee09606ccabb45af0ab6c1617a8`
- `crates/aip-sdk-gen/sdk/cache.ts`: base `235d9ee37ee57fae2835fe0c40cfa34e022f122c`, tested `235d9ee37ee57fae2835fe0c40cfa34e022f122c`
- `crates/aip-transport/client/infrastructure.ts`: base `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`, tested `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`
- `crates/aip-transport/client/json-validation.ts`: base `6e93bb35f6530756fe202bbe5abd6b6e86804d93`, tested `6e93bb35f6530756fe202bbe5abd6b6e86804d93`
- `crates/aip-sdk-gen/sdk/generic.ts`: base `b51c8cd954d39412cda083273a4bcde23f652d77`, tested `b51c8cd954d39412cda083273a4bcde23f652d77`
- `crates/aip-transport/client/operation-stream.test.ts`: base `f8f5310143a57b6542d1fb909b32b3d42ce3597c`, tested `f0c17526df0ddddde03ec57bc776f24e2f84d687`
- `crates/aip-transport/client/rag.ts`: base `5661a9cfc333fd19ece91cabac08553665423093`, tested `5661a9cfc333fd19ece91cabac08553665423093`
- `crates/aip-transport/client/jobs.ts`: base `4d84c97ab2c629b947c185d50403d5ee2bed24d5`, tested `4d84c97ab2c629b947c185d50403d5ee2bed24d5`
- `crates/aip-transport/client/transport.ts`: base `24102f358458a07e79398a39f4d4499698a1a999`, tested `b022e079b021336153827fe4aed6defea1ff89a7`
- `crates/aip-transport/client/request-id.ts`: base `31fba15d2cd807ab966100088c7a400469b3c4a5`, tested `31fba15d2cd807ab966100088c7a400469b3c4a5`

Baseline with new test file: `node --test --test-reporter=spec crates/aip-transport/client/operation-stream.test.ts` 17/18, one reproduced failure: valid terminal failure lacked response header requestId. Three other actual loopback test methods already passed. Candidate combined `node --test --test-reporter=spec crates/aip-transport/client/operation-stream.test.ts crates/aip-transport/client/operations.test.ts`: 26/26, zero fail/cancel/skip. Pinned existing TypeScript 7.0.2 and @types/node 26.6.3 (lock blob `3910ade8c96af98f19cf6572ade8c85040ea4dd3`), focused strict CI-style compile exit 0: `tsc --noEmit --strict --target esnext --module nodenext --moduleResolution nodenext --allowImportingTsExtensions --skipLibCheck --types node --typeRoots <pinned-cache>/@types crates/aip-transport/client/operation-stream.test.ts crates/aip-transport/client/operations.test.ts`.

```text
✔ real loopback stream delivers typed chunks and terminal result through fetch (94.562516ms)
✖ real loopback terminal failures retain HTTP correlation and supported diagnostics (62.50182ms)
✔ real loopback truncated response cannot publish a terminal result (19.577612ms)
✔ real loopback active abort closes stream transport and keeps original reason (30.458479ms)
ℹ tests 18
ℹ suites 0
ℹ pass 17
ℹ fail 1
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 726.353574
✖ real loopback terminal failures retain HTTP correlation and supported diagnostics (62.50182ms)
  + undefined
  - 'ordinary-stream-001'
    actual: undefined,
    expected: 'ordinary-stream-001',
```

```text
CANDIDATE source b022e079b021336153827fe4aed6defea1ff89a7
✔ a stream yields validated chunks in order, then resolves the typed output (19.257011ms)
✔ frames split across reads and keepalive comments are handled (2.724469ms)
✔ a stream without a terminal frame is truncated, never a complete result (3.247008ms)
✔ a terminal error frame keeps the server's code and rejects the result (1.922462ms)
✔ refusals before the stream starts are ordinary JSON failures (3.452819ms)
✔ frames that break the contract are protocol errors (12.500533ms)
✔ input is validated before anything is sent and the operation kind is checked (0.72116ms)
✔ leaving the loop early cancels the connection (21.460292ms)
✔ an AbortSignal and cancel() stop a stream that is waiting for the next chunk (43.027953ms)
✔ a stream is single-use (1.480807ms)
✔ completed iterator remains done for subsequent and queued next calls (1.177406ms)
✔ terminal error is preserved and the retained iterator stays completed (1.212518ms)
✔ abort before consumption rejects result promptly without sending a request (1.351102ms)
✔ returning a retained iterator cancels result and leaves subsequent next calls done (1.206277ms)
✔ real loopback stream delivers typed chunks and terminal result through fetch (41.305889ms)
✔ real loopback terminal failures retain HTTP correlation and supported diagnostics (26.920189ms)
✔ real loopback truncated response cannot publish a terminal result (11.408033ms)
✔ real loopback active abort closes stream transport and keeps original reason (10.911325ms)
✔ operation validates typed input and output with the generated contract (12.968994ms)
✔ operation accepts JSON objects, arrays and scalar values as typed input (6.952081ms)
✔ operation rejects values that cannot be represented as JSON before sending (1.250652ms)
✔ write extension accepts JSON input and rejects non-JSON values before sending (6.913521ms)
✔ operation rejects mismatched contracts and responses after a session replacement (8.095312ms)
✔ operation descriptor ranges reject invalid Unicode length and numeric output (1.150594ms)
✔ read operations and extensions preserve only validated business refusals (3.85831ms)
✔ generated read operation and extension output failures preserve only validated response-header correlation (4.66661ms)
ℹ tests 26
ℹ suites 0
ℹ pass 26
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 636.804521

```

Scope: actual public SDK/client transport over real HTTP with controlled local fixture, stronger than injected transport alone but not actual AIP runtime/managed worker/provider, full hosted RC, package install, or release validation. No checklist promotion or legacy gate replacement.
