# Main-path durable job wait polling lifecycle backport — SDK-02 / OPS-03 scoped

Exact main base `618d705ba93b74ca06121a9eff7da592a819a501` tree `b9654cb8d53d0afa1c06a6bccd0fe0df0623800c`; code candidate `d7509f0b3f6971e9e1d2df1201700ec022a8ce43` tree `4eca8435719daabbdecc97a89cb04249e9900901`. Separate integrated-stage candidate `342b3262e3b2fd02cac656d290a568521e89361f` and evidence commit `60248da218d33b0eb14bdd7f8dc1f29238d87920`.

All 18 old-main SDK/test modules exactly matched the integrated stage after normalizing solely the promoted crate/legacy Spike import locations, including the public SDK entrypoint. Main backport preserves all original import paths. Only old-path jobs.ts and status-wait.test.ts change. Existing public status() signature, job receipt interpretation, finite interval/deadline semantics and read-only observation are retained; caller cancellation closes status read, original session scope is preserved across polling, and oversized platform timer delays are broken into bounded chunks. No server mutation, authorization-policy change, new wire/fingerprint, checklist/mandatory gate or release.

Actual Node v24.24.0; fresh isolated stage-derived and exact-hash-verified old-main source directory. All eighteen baseline Git blobs and both candidate blobs verified. Actual baseline with the new tests: 6/9 pass, three reproduced polling defects. Actual candidate complete ordinary status-wait + jobs suites 71/71, zero failures/cancel/skip. Four local 127.0.0.1 loopback SDK tests exercise normal/zero-budget, held-request abort and real close, same-principal session renewal no replacement poll, finite long interval no premature poll. Synthetic local job receipts, no real AIP service or external worker/provider.

Actual canonical strict TypeScript 7.0.2 / @types/node26.6.3 check exit0. Exploratory broad strict additionally including unchanged jobs.test.ts exit1 on both exact baseline and candidate; diagnostics byte-identical (15 existing errors). No new broad diagnostic or claim of broad compile pass.

Commands:
- `node --test --test-reporter=spec spikes/spike-v6-transport/client/status-wait.test.ts`
- `node --test --test-reporter=spec spikes/spike-v6-transport/client/status-wait.test.ts spikes/spike-v6-transport/client/jobs.test.ts`
- `tsc --noEmit --strict --target esnext --module nodenext --moduleResolution nodenext --allowImportingTsExtensions --skipLibCheck --types node --typeRoots <pinned-cache>/@types product/sdk/index.ts spikes/spike-v6-transport/client/status-wait.test.ts`

```text
v24.24.0
BASE spikes/spike-v6-transport/client/status-wait.test.ts 80acb64d100856761b65279e201bb62ba377c2cd
BASE spikes/spike-v6-transport/client/typed.ts 5d3d17ff2e944de3f7cf6ec223f8d6c083414c19
BASE spikes/spike-v6-transport/client/jobs.ts 835006fa4902605b88c934944babd63581d00a83
BASE spikes/spike-v6-transport/client/declarations.ts 6c719337d8725a2f97ded66d02229da80fc0d171
BASE spikes/spike-v5-sdk/sdk/generic.ts b51c8cd954d39412cda083273a4bcde23f652d77
BASE spikes/spike-v6-transport/client/privacy.ts 96c55caa1c7193fec9652345b504f9693f23b8d4
BASE spikes/spike-v6-transport/client/transport.ts 63f05a08c14d31b21b90191f21832bd4f31b9ce8
BASE spikes/spike-v6-transport/client/jobs.test.ts 6ab4198a866e5959232f09ce336295e0f47b4455
BASE spikes/spike-v6-transport/client/infrastructure.ts cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910
BASE product/sdk/compatibility.ts d05dcb54ac7f24ab0ee7bc2d93791ccd976c8b43
BASE spikes/spike-v6-transport/client/websocket.ts 319f3cb9e23d996af2ac42a8e61509ab76824d81
BASE spikes/spike-v6-transport/client/json-validation.ts 6e93bb35f6530756fe202bbe5abd6b6e86804d93
BASE spikes/spike-v5-sdk/sdk/cache.ts 235d9ee37ee57fae2835fe0c40cfa34e022f122c
BASE product/sdk/version.ts 68e04a486b30b34c7dbd2abe925ee77a715e6eff
BASE spikes/spike-v6-transport/client/query-websocket.ts 624a443203d4eee09606ccabb45af0ab6c1617a8
BASE product/sdk/index.ts d838296d08392801ed7351cf26430db4d477bfdf
BASE spikes/spike-v6-transport/client/rag.ts 5661a9cfc333fd19ece91cabac08553665423093
BASE spikes/spike-v6-transport/client/request-id.ts 10cfc2686552feb7593eade3a9ff54822d8e2ff6
CANDIDATE spikes/spike-v6-transport/client/status-wait.test.ts 69262b6347aa5eb8e30e82fd373557be23e016a6
BASELINE_EXIT 1
✖ real job wait abort cancels its held status request without another poll or job mutation (1022.539431ms)
✖ real job wait cannot resume polling after same-principal session renewal (526.670797ms)
(node:14) TimeoutOverflowWarning: 2999999968 does not fit into a 32-bit signed integer.
✖ real job wait keeps a finite long interval instead of overflowing into immediate polls (80.556664ms)
ℹ tests 9
ℹ suites 0
ℹ pass 6
ℹ fail 3
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 2452.431969
✖ failing tests:
✖ real job wait abort cancels its held status request without another poll or job mutation (1022.539431ms)
✖ real job wait cannot resume polling after same-principal session renewal (526.670797ms)
✖ real job wait keeps a finite long interval instead of overflowing into immediate polls (80.556664ms)
CANDIDATE spikes/spike-v6-transport/client/jobs.ts 3885bb025a8daf979c4be8289c16373061c256e1
CANDIDATE_EXIT 0
▶ real product managed-file uploads use bounded intrinsic bytes, not shadowed properties
  ✔ actual oversized input cannot evade the preflight with a shadow byteLength (0.680082ms)
  ✔ caller-controlled subarray and byteLength accessors cannot substitute or hide the actual bytes (17.893109ms)
  ✔ detached input fails closed rather than uploading an empty file (0.497778ms)
  ✔ out-of-bounds resizable-buffer view fails closed rather than uploading an empty file (0.242518ms)
  ✔ valid empty, offset, Buffer and exact native sized uploads keep the wire contract (115.613466ms)
✔ real job wait preserves normal completion and timeout zero last observation (38.717276ms)
✔ real job wait abort cancels its held status request without another poll or job mutation (17.503228ms)
✔ real job wait cannot resume polling after same-principal session renewal (60.701434ms)
✔ real job wait keeps a finite long interval instead of overflowing into immediate polls (60.990755ms)
ℹ tests 71
ℹ suites 0
ℹ pass 71
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 1063.394994

CANONICAL_STRICT_EXIT 0

BROAD_BASELINE_EXIT 1 BROAD_CANDIDATE_EXIT 1
DIAGNOSTICS_EXACT_MATCH True
spikes/spike-v6-transport/client/jobs.test.ts(186,24): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
spikes/spike-v6-transport/client/jobs.test.ts(251,19): error TS18048: 'client.jobs' is possibly 'undefined'.
spikes/spike-v6-transport/client/jobs.test.ts(251,39): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
spikes/spike-v6-transport/client/jobs.test.ts(569,17): error TS18048: 'client.events' is possibly 'undefined'.
spikes/spike-v6-transport/client/jobs.test.ts(574,20): error TS18048: 'client.events' is possibly 'undefined'.
spikes/spike-v6-transport/client/jobs.test.ts(754,17): error TS18048: 'client.events' is possibly 'undefined'.
spikes/spike-v6-transport/client/jobs.test.ts(773,16): error TS18048: 'client.events' is possibly 'undefined'.
spikes/spike-v6-transport/client/jobs.test.ts(801,41): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
spikes/spike-v6-transport/client/jobs.test.ts(805,38): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
spikes/spike-v6-transport/client/jobs.test.ts(814,46): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
spikes/spike-v6-transport/client/jobs.test.ts(817,44): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
spikes/spike-v6-transport/client/jobs.test.ts(1026,28): error TS18048: 'client.files' is possibly 'undefined'.
spikes/spike-v6-transport/client/jobs.test.ts(1034,29): error TS18048: 'client.files' is possibly 'undefined'.
spikes/spike-v6-transport/client/jobs.test.ts(1042,28): error TS18048: 'client.files' is possibly 'undefined'.
spikes/spike-v6-transport/client/jobs.test.ts(1050,28): error TS18048: 'client.files' is possibly 'undefined'.
spikes/spike-v6-transport/client/jobs.test.ts(1060,31): error TS18048: 'client.files' is possibly 'undefined'.


```

No full hosted RC, managed worker/database/provider or formal release/consumer validation. No main/stage ref or checklist changes.
