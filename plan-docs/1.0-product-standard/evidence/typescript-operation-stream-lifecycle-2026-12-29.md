# TypeScript operation stream cancellation and retained iterator lifecycle — SDK-02 / RUN supporting E1

Exact stage base `af640b76bc5d1cb30fd98e8aa6696fc172bf3d07` tree `2f6fd067e7353661e8aa955352a0df82fea4c889`; candidate `61a91abd0d9d598b1117b51ef4308b603352c713` tree `784466deb4a85a324a24eca54f91c899124bacda`. The `OperationStream` contract already documents a single-use async iterable, a result Promise that rejects when the caller stops early, and cancellation through cancel()/AbortSignal. No new wire, authoring, type grammar, fingerprint, transport route or product feature.

Two related defects: after first terminal completion the same retained iterator (including already-queued `next()` calls) dereferenced undefined as though it contained the terminal output; aborting the caller signal before iteration left the result Promise pending. Candidate records iteration completion, resolves only from the first true terminal result, keeps later next calls done, and routes caller cancellation through existing abort/result-settlement semantics and listener cleanup. Actual server error is preserved on the first failed next; it is not hidden by a successful result. Existing early-return and cancellation behavior remains.

## Exact scope and tools

All twelve runtime/test closure Git hashes recomputed in a disposable exact copy; the unchanged sibling synchronous operation test was also verified. Files:
- `crates/aip-transport/client/operation-stream.test.ts`: base `9608f0f12248b255b4b6132641204d210ffb054c`, tested `f8f5310143a57b6542d1fb909b32b3d42ce3597c`
- `crates/aip-transport/client/typed.ts`: base `a4c1836b67e2c50339bf58fd5888fda6253e99ad`, tested `834524420284a0f04916675e5827b0eaa5448eb2`
- `crates/aip-sdk-gen/sdk/generic.ts`: base `b51c8cd954d39412cda083273a4bcde23f652d77`, tested `b51c8cd954d39412cda083273a4bcde23f652d77`
- `crates/aip-transport/client/json-validation.ts`: base `6e93bb35f6530756fe202bbe5abd6b6e86804d93`, tested `6e93bb35f6530756fe202bbe5abd6b6e86804d93`
- `crates/aip-transport/client/rag.ts`: base `5661a9cfc333fd19ece91cabac08553665423093`, tested `5661a9cfc333fd19ece91cabac08553665423093`
- `crates/aip-transport/client/infrastructure.ts`: base `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`, tested `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`
- `crates/aip-transport/client/jobs.ts`: base `4d84c97ab2c629b947c185d50403d5ee2bed24d5`, tested `4d84c97ab2c629b947c185d50403d5ee2bed24d5`
- `crates/aip-transport/client/privacy.ts`: base `96c55caa1c7193fec9652345b504f9693f23b8d4`, tested `96c55caa1c7193fec9652345b504f9693f23b8d4`
- `crates/aip-transport/client/transport.ts`: base `24102f358458a07e79398a39f4d4499698a1a999`, tested `24102f358458a07e79398a39f4d4499698a1a999`
- `crates/aip-transport/client/query-websocket.ts`: base `624a443203d4eee09606ccabb45af0ab6c1617a8`, tested `624a443203d4eee09606ccabb45af0ab6c1617a8`
- `crates/aip-transport/client/request-id.ts`: base `31fba15d2cd807ab966100088c7a400469b3c4a5`, tested `31fba15d2cd807ab966100088c7a400469b3c4a5`
- `crates/aip-sdk-gen/sdk/cache.ts`: base `235d9ee37ee57fae2835fe0c40cfa34e022f122c`, tested `235d9ee37ee57fae2835fe0c40cfa34e022f122c`
- `crates/aip-transport/client/operations.test.ts`: `67609ead1f27aaf122e2d638a7ae917515b62d04`.

Node v24.24.0 actual native TypeScript stripping for runtime tests. Existing installed AIP compiler TypeScript 7.0.2 and @types/node 26.6.3 match package-lock blob `3910ade8c96af98f19cf6572ade8c85040ea4dd3`. Used CI-style strict flags from ops-gaps.yml (no install or shared directory mutation): `tsc --noEmit --strict --target esnext --module nodenext --moduleResolution nodenext --allowImportingTsExtensions --skipLibCheck --types node --typeRoots <pinned-cache>/@types crates/aip-transport/client/operation-stream.test.ts crates/aip-transport/client/operations.test.ts`, exit 0. This is strict check of the focused test/module closure, not full repository build.

## Actual baseline and candidate runs

Baseline SDK with new test file: `node --test --test-reporter=spec crates/aip-transport/client/operation-stream.test.ts`: 10 passed, 4 failed, no skips. Three TypeError completion failures and pending abort result reproduced. Candidate exact same command 14/14, no fail/cancel/skip. Combined unchanged sibling synchronous operations module with stream tests: 22/22 pass, zero fail/cancel/skip. Existing tests include wrong/truncated terminal frame, cancellation while reading, and early return. New tests cover queued and repeated next after completion, error preservation, pre-abort/later signal/explicit cancel before consumption and zero requests, and retained iterator return cleanup.

```text
✖ completed iterator remains done for subsequent and queued next calls (1.355159ms)
✖ terminal error is preserved and the retained iterator stays completed (1.292997ms)
✖ abort before consumption rejects result promptly without sending a request (5.704425ms)
✖ returning a retained iterator cancels result and leaves subsequent next calls done (2.162909ms)
ℹ tests 14
ℹ suites 0
ℹ pass 10
ℹ fail 4
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 527.219774
✖ failing tests:
✖ completed iterator remains done for subsequent and queued next calls (1.355159ms)
  TypeError [Error]: Cannot read properties of undefined (reading 'output')
✖ terminal error is preserved and the retained iterator stays completed (1.292997ms)
  TypeError [Error]: Cannot read properties of undefined (reading 'output')
✖ abort before consumption rejects result promptly without sending a request (5.704425ms)
    actual: 'pending',
✖ returning a retained iterator cancels result and leaves subsequent next calls done (2.162909ms)
  TypeError [Error]: Cannot read properties of undefined (reading 'output')
```

```text
67609ead1f27aaf122e2d638a7ae917515b62d04
✔ a stream yields validated chunks in order, then resolves the typed output (20.319346ms)
✔ frames split across reads and keepalive comments are handled (2.913582ms)
✔ a stream without a terminal frame is truncated, never a complete result (2.937953ms)
✔ a terminal error frame keeps the server's code and rejects the result (1.952374ms)
✔ refusals before the stream starts are ordinary JSON failures (3.545169ms)
✔ frames that break the contract are protocol errors (15.317098ms)
✔ input is validated before anything is sent and the operation kind is checked (0.725463ms)
✔ leaving the loop early cancels the connection (21.798238ms)
✔ an AbortSignal and cancel() stop a stream that is waiting for the next chunk (43.159619ms)
✔ a stream is single-use (1.597088ms)
✔ completed iterator remains done for subsequent and queued next calls (1.758544ms)
✔ terminal error is preserved and the retained iterator stays completed (1.81441ms)
✔ abort before consumption rejects result promptly without sending a request (1.987935ms)
✔ returning a retained iterator cancels result and leaves subsequent next calls done (1.386523ms)
✔ operation validates typed input and output with the generated contract (12.983006ms)
✔ operation accepts JSON objects, arrays and scalar values as typed input (7.797901ms)
✔ operation rejects values that cannot be represented as JSON before sending (1.091253ms)
✔ write extension accepts JSON input and rejects non-JSON values before sending (5.703718ms)
✔ operation rejects mismatched contracts and responses after a session replacement (12.510592ms)
✔ operation descriptor ranges reject invalid Unicode length and numeric output (1.326489ms)
✔ read operations and extensions preserve only validated business refusals (4.015074ms)
✔ generated read operation and extension output failures preserve only validated response-header correlation (6.515649ms)
ℹ tests 22
ℹ suites 0
ℹ pass 22
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 511.517584

```

No Rust, external provider, real database, production, full hosted RC, generated consumer install or product-value benchmark was executed. Synthetic injected transport and current SDK runtime only, E1, no checklist status promotion.
