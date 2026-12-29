# Main-path TypeScript stream lifecycle backport — SDK-02 scoped E1

Exact base main `dcc9d2fc12878eeeea9a5133b12f25deb73a0831` tree `943b56b71479a27258374a7980bf9f2c50177cf4`; exact candidate `dfaf99eb14bf0bfd10121ad85485fc45d9ce08d2` tree `721ef0c9f1093b054c935ff154e21ea4a01ad094`. Separate purification stage candidate `61a91abd0d9d598b1117b51ef4308b603352c713`, recorded evidence commit `77df02264b59f411607fb0babc1a9ed8a544d24b`.

All thirteen dependency/test files in the old-main source closure were compared to the integrated stage. They are byte-identical after only the old `../../spike-v5-sdk/sdk/` imports are mapped to the promoted `../../aip-sdk-gen/sdk/` location. This backport retains the old import paths. Only the old-path typed stream implementation and existing test change; no public type/grammar/transport/provider, fingerprint, mandatory gate or checklist edits.

Actual Node v24.24.0 in fresh isolated copy: all thirteen baseline Git blob hashes verified; both candidate blobs verified. Baseline with new test 10/14, four reproduced lifecycle failures. Exact candidate combined operation stream and ordinary synchronous operation suites 22/22, no fail/cancel/skip (0.412 sec). Actual pinned TypeScript 7.0.2 / @types/node 26.6.3 strict focused compiler check exit 0; exact package-lock same blob as integrated stage `3910ade8c96af98f19cf6572ade8c85040ea4dd3`.

Commands:
- `node --test --test-reporter=spec spikes/spike-v6-transport/client/operation-stream.test.ts`
- `node --test --test-reporter=spec spikes/spike-v6-transport/client/operation-stream.test.ts spikes/spike-v6-transport/client/operations.test.ts`
- `tsc --noEmit --strict --target esnext --module nodenext --moduleResolution nodenext --allowImportingTsExtensions --skipLibCheck --types node --typeRoots <pinned-cache>/@types spikes/spike-v6-transport/client/operation-stream.test.ts spikes/spike-v6-transport/client/operations.test.ts`

Runtime tests are ordinary SDK behavior with injected in-memory transport, not real service/worker/provider tests. No full RC, generated consumer install or release claim. Existing lifecycle documentation and original server error/cancellation behavior retained; no app-authored requirement change.

```text
v24.24.0
BASE spikes/spike-v6-transport/client/rag.ts 5661a9cfc333fd19ece91cabac08553665423093
BASE spikes/spike-v6-transport/client/request-id.ts 10cfc2686552feb7593eade3a9ff54822d8e2ff6
BASE spikes/spike-v6-transport/client/query-websocket.ts 624a443203d4eee09606ccabb45af0ab6c1617a8
BASE spikes/spike-v6-transport/client/operations.test.ts 4d04a8baf52f4d840727ae97cc4dce4245641324
BASE spikes/spike-v6-transport/client/typed.ts fd6c0a5b78b72de22999210d0db3544bc81bd64b
BASE spikes/spike-v6-transport/client/transport.ts 74d7246803ac8f16bcb96cbe65cc07f7147912ba
BASE spikes/spike-v5-sdk/sdk/cache.ts 235d9ee37ee57fae2835fe0c40cfa34e022f122c
BASE spikes/spike-v6-transport/client/privacy.ts 96c55caa1c7193fec9652345b504f9693f23b8d4
BASE spikes/spike-v6-transport/client/infrastructure.ts cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910
BASE spikes/spike-v6-transport/client/json-validation.ts 6e93bb35f6530756fe202bbe5abd6b6e86804d93
BASE spikes/spike-v6-transport/client/jobs.ts 835006fa4902605b88c934944babd63581d00a83
BASE spikes/spike-v5-sdk/sdk/generic.ts b51c8cd954d39412cda083273a4bcde23f652d77
BASE spikes/spike-v6-transport/client/operation-stream.test.ts 52c78c4d475f2f890a0a008ac85f7ec7807a8ac5
CANDIDATE spikes/spike-v6-transport/client/operation-stream.test.ts b73b11bd0f10578e1fba83b500d73f965aa14cd8
BASELINE_EXIT 1
✖ completed iterator remains done for subsequent and queued next calls (15.926932ms)
✖ terminal error is preserved and the retained iterator stays completed (12.208686ms)
✖ abort before consumption rejects result promptly without sending a request (17.742469ms)
✖ returning a retained iterator cancels result and leaves subsequent next calls done (3.333945ms)
ℹ tests 14
ℹ suites 0
ℹ pass 10
ℹ fail 4
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 568.972172
✖ failing tests:
✖ completed iterator remains done for subsequent and queued next calls (15.926932ms)
✖ terminal error is preserved and the retained iterator stays completed (12.208686ms)
✖ abort before consumption rejects result promptly without sending a request (17.742469ms)
✖ returning a retained iterator cancels result and leaves subsequent next calls done (3.333945ms)
CANDIDATE spikes/spike-v6-transport/client/typed.ts 5d3d17ff2e944de3f7cf6ec223f8d6c083414c19
CANDIDATE_EXIT 0
✔ a stream yields validated chunks in order, then resolves the typed output (17.3672ms)
✔ frames split across reads and keepalive comments are handled (3.838609ms)
✔ a stream without a terminal frame is truncated, never a complete result (2.957373ms)
✔ a terminal error frame keeps the server's code and rejects the result (1.896035ms)
✔ refusals before the stream starts are ordinary JSON failures (2.90141ms)
✔ frames that break the contract are protocol errors (13.667517ms)
✔ input is validated before anything is sent and the operation kind is checked (0.946488ms)
✔ leaving the loop early cancels the connection (23.782736ms)
✔ an AbortSignal and cancel() stop a stream that is waiting for the next chunk (42.64955ms)
✔ a stream is single-use (1.073216ms)
✔ completed iterator remains done for subsequent and queued next calls (0.85951ms)
✔ terminal error is preserved and the retained iterator stays completed (0.929565ms)
✔ abort before consumption rejects result promptly without sending a request (0.976374ms)
✔ returning a retained iterator cancels result and leaves subsequent next calls done (0.739127ms)
✔ operation validates typed input and output with the generated contract (17.340808ms)
✔ operation accepts JSON objects, arrays and scalar values as typed input (6.67487ms)
✔ operation rejects values that cannot be represented as JSON before sending (1.213182ms)
✔ write extension accepts JSON input and rejects non-JSON values before sending (7.24805ms)
✔ operation rejects mismatched contracts and responses after a session replacement (8.93468ms)
✔ operation descriptor ranges reject invalid Unicode length and numeric output (1.461738ms)
✔ read operations and extensions preserve only validated business refusals (3.965115ms)
✔ generated read operation and extension output failures preserve only validated response-header correlation (6.404366ms)
ℹ tests 22
ℹ suites 0
ℹ pass 22
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 411.741841

STRICT_TSC_EXIT 0


```
