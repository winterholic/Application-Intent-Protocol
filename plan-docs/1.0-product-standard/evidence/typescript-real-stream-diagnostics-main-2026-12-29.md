# Main-path real HTTP operation stream diagnostics backport — SDK-02 / OPS-03 scoped

Exact base main `feb95f2f93d40769ac576711d5033452bcabcdd8` tree `df8ed4eeeccc70a50ad0f331bffa490ed011f970`; candidate `53135a4d826f56236a8261317bd92d2ca6aafd3c` tree `1c1700e6694b26f7693cc22fa456acd4bd3551fa`. Separate integrated-stage candidate `9f502760349672bbc8c890efd3760dd634848395` and receipt `415e336cf6b2350bb27bb07b3c360d4e4494e700`.

All thirteen old-main SDK dependency/test files were compared with the integrated stage; exact normalized contents matched after only old `../../spike-v5-sdk/sdk/` imports are mapped to the promoted crate path. Backport retains original main imports. Only old-path transport.ts and existing operation-stream.test.ts changed. No public wire grammar/fingerprint, provider, checklist/mandatory gate, release or stage/main ref change.

Node v24.24.0 actual client fetch against ephemeral local 127.0.0.1 fixture, all thirteen baseline Git blob hashes and exact candidate two-file hashes verified. Baseline with added actual loopback test reproduced one missing header request-ID failure (17/18). The first capture wrapper stopped after running baseline due to a temporary Python output-filter typo; baseline was rerun on the same pinned source and candidate separately verified. Candidate actual combined existing stream + ordinary operation suite 26/26, zero fail/cancel/skip. Actual pinned TypeScript 7.0.2 / @types/node 26.6.3 focused strict compile exit 0.

Commands:
- `node --test --test-reporter=spec spikes/spike-v6-transport/client/operation-stream.test.ts`
- `node --test --test-reporter=spec spikes/spike-v6-transport/client/operation-stream.test.ts spikes/spike-v6-transport/client/operations.test.ts`
- `tsc --noEmit --strict --target esnext --module nodenext --moduleResolution nodenext --allowImportingTsExtensions --skipLibCheck --types node --typeRoots <pinned-cache>/@types spikes/spike-v6-transport/client/operation-stream.test.ts spikes/spike-v6-transport/client/operations.test.ts`

No live AIP worker/server/provider/DB or full hosted RC and no release approval. Real HTTP fixture demonstrates actual SDK transport semantics, not product RC completion.

```text
BASE spikes/spike-v6-transport/client/typed.ts 5d3d17ff2e944de3f7cf6ec223f8d6c083414c19
BASE spikes/spike-v6-transport/client/operations.test.ts 4d04a8baf52f4d840727ae97cc4dce4245641324
BASE spikes/spike-v6-transport/client/rag.ts 5661a9cfc333fd19ece91cabac08553665423093
BASE spikes/spike-v6-transport/client/privacy.ts 96c55caa1c7193fec9652345b504f9693f23b8d4
BASE spikes/spike-v6-transport/client/transport.ts 74d7246803ac8f16bcb96cbe65cc07f7147912ba
BASE spikes/spike-v6-transport/client/request-id.ts 10cfc2686552feb7593eade3a9ff54822d8e2ff6
BASE spikes/spike-v6-transport/client/query-websocket.ts 624a443203d4eee09606ccabb45af0ab6c1617a8
BASE spikes/spike-v5-sdk/sdk/cache.ts 235d9ee37ee57fae2835fe0c40cfa34e022f122c
BASE spikes/spike-v6-transport/client/operation-stream.test.ts b73b11bd0f10578e1fba83b500d73f965aa14cd8
BASE spikes/spike-v6-transport/client/infrastructure.ts cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910
BASE spikes/spike-v6-transport/client/jobs.ts 835006fa4902605b88c934944babd63581d00a83
BASE spikes/spike-v5-sdk/sdk/generic.ts b51c8cd954d39412cda083273a4bcde23f652d77
BASE spikes/spike-v6-transport/client/json-validation.ts 6e93bb35f6530756fe202bbe5abd6b6e86804d93
CANDIDATE spikes/spike-v6-transport/client/operation-stream.test.ts e292ef5b035e358197a1a11a79dddc7616a835e9
BASELINE_EXIT 1
✖ real loopback terminal failures retain HTTP correlation and supported diagnostics (16.447446ms)
ℹ tests 18
ℹ suites 0
ℹ pass 17
ℹ fail 1
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 481.208165
✖ failing tests:
✖ real loopback terminal failures retain HTTP correlation and supported diagnostics (16.447446ms)
  - 'ordinary-stream-001'
    expected: 'ordinary-stream-001',
CANDIDATE source 63f05a08c14d31b21b90191f21832bd4f31b9ce8
CANDIDATE_EXIT 0
✔ a stream yields validated chunks in order, then resolves the typed output (14.844093ms)
✔ frames split across reads and keepalive comments are handled (2.985301ms)
✔ a stream without a terminal frame is truncated, never a complete result (2.986515ms)
✔ a terminal error frame keeps the server's code and rejects the result (1.860044ms)
✔ refusals before the stream starts are ordinary JSON failures (4.185359ms)
✔ frames that break the contract are protocol errors (13.099262ms)
✔ input is validated before anything is sent and the operation kind is checked (0.546487ms)
✔ leaving the loop early cancels the connection (21.444275ms)
✔ an AbortSignal and cancel() stop a stream that is waiting for the next chunk (42.962247ms)
✔ a stream is single-use (1.620873ms)
✔ completed iterator remains done for subsequent and queued next calls (1.366035ms)
✔ terminal error is preserved and the retained iterator stays completed (1.495573ms)
✔ abort before consumption rejects result promptly without sending a request (1.150454ms)
✔ returning a retained iterator cancels result and leaves subsequent next calls done (1.116324ms)
✔ real loopback stream delivers typed chunks and terminal result through fetch (35.884943ms)
✔ real loopback terminal failures retain HTTP correlation and supported diagnostics (23.831662ms)
✔ real loopback truncated response cannot publish a terminal result (7.863316ms)
✔ real loopback active abort closes stream transport and keeps original reason (7.513296ms)
✔ operation validates typed input and output with the generated contract (12.662702ms)
✔ operation accepts JSON objects, arrays and scalar values as typed input (8.15738ms)
✔ operation rejects values that cannot be represented as JSON before sending (1.135752ms)
✔ write extension accepts JSON input and rejects non-JSON values before sending (6.18555ms)
✔ operation rejects mismatched contracts and responses after a session replacement (9.221405ms)
✔ operation descriptor ranges reject invalid Unicode length and numeric output (1.051487ms)
✔ read operations and extensions preserve only validated business refusals (3.153219ms)
✔ generated read operation and extension output failures preserve only validated response-header correlation (4.724887ms)
ℹ tests 26
ℹ suites 0
ℹ pass 26
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 448.331265

STRICT_TSC_EXIT 0


```
