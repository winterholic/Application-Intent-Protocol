# Main-path managed SDK consumer types — SDK-02 / DX scoped

Exact main base `c8f5254cb3c56b2c236854e885be6292d39cb0f3` tree `f5d4349c039a1bdd53ababc00b9f8c9f17061089`; candidate `059e2751cf054ce184d38ab1eb5300ce22845d94` tree `509803a0e2eaffd024e28c96463ce8082af0696f`. Separate integrated stage code `d34f987b62a83bd49abccb5e3e4edd838f7afd41` and final receipt `bc857d97e63f2b3e93ab9bc6a6cf33b0fd1e98cf`.

All twenty exact old-main closure/test files were reconstructed, original Git hashes recomputed, and compared with stage; only old Spike versus promoted-crate import paths differ. Main backport retains original import paths. Existing managed capability remains optional and requires caller checks, generated operation names/input/result types retained; typed fixtures replace positive untyped fixture assumptions. Downloaded byte type corrected to existing documented native caller-owned Uint8Array with immutable outer metadata, matching runtime. No global DeepReadonly loosening, new wire, auth, fingerprint, scope/mandatory gate or release.

Actual pinned TypeScript 7.0.2 / @types/node26.6.3 and Node v24.24.0, exact old-main baseline broad strict reproduced 16 diagnostics, fixture-only old-production control produced six solely file-byte type diagnostics (new consumer tests increase annotations of same API mismatch), final candidate zero diagnostics, exit0. The earlier PR70 human count of 15 was a count typo: both its two-module raw output and this broader original baseline contain 16 actual `error TS` lines (one byte API symptom + fifteen fixture diagnostics). Past receipts retained. The first old-main comparison script stopped after actual baseline because of that incorrect expected count; a second run verified exact source and asserted the true count before completing candidate checks.

Actual complete existing jobs/status-wait/stream/operations runtime suites 98/98, no failures/cancel/skip; real local loopback download confirms native byte operations, frozen metadata, fresh caller-owned buffer, unchanged HTTP body and SDK/session headers. No real external service, AIP worker/DB, full RC, generated package install or formal release.

Commands:
- `node --test --test-reporter=spec spikes/spike-v6-transport/client/jobs.test.ts spikes/spike-v6-transport/client/status-wait.test.ts spikes/spike-v6-transport/client/operation-stream.test.ts spikes/spike-v6-transport/client/operations.test.ts`
- `tsc --noEmit --strict --target esnext --module nodenext --moduleResolution nodenext --allowImportingTsExtensions --skipLibCheck --types node --typeRoots <pinned-cache>/@types product/sdk/index.ts spikes/spike-v6-transport/client/jobs.test.ts spikes/spike-v6-transport/client/status-wait.test.ts spikes/spike-v6-transport/client/operation-stream.test.ts spikes/spike-v6-transport/client/operations.test.ts`

```text
BASE spikes/spike-v6-transport/client/declarations.ts 6c719337d8725a2f97ded66d02229da80fc0d171
BASE spikes/spike-v6-transport/client/operations.test.ts 4d04a8baf52f4d840727ae97cc4dce4245641324
BASE spikes/spike-v5-sdk/sdk/cache.ts 235d9ee37ee57fae2835fe0c40cfa34e022f122c
BASE product/sdk/index.ts d838296d08392801ed7351cf26430db4d477bfdf
BASE spikes/spike-v6-transport/client/status-wait.test.ts 69262b6347aa5eb8e30e82fd373557be23e016a6
BASE spikes/spike-v6-transport/client/query-websocket.ts 624a443203d4eee09606ccabb45af0ab6c1617a8
BASE spikes/spike-v6-transport/client/jobs.ts 3885bb025a8daf979c4be8289c16373061c256e1
BASE spikes/spike-v6-transport/client/typed.ts 5d3d17ff2e944de3f7cf6ec223f8d6c083414c19
BASE product/sdk/version.ts 68e04a486b30b34c7dbd2abe925ee77a715e6eff
BASE spikes/spike-v6-transport/client/rag.ts 5661a9cfc333fd19ece91cabac08553665423093
BASE spikes/spike-v6-transport/client/operation-stream.test.ts e292ef5b035e358197a1a11a79dddc7616a835e9
BASE spikes/spike-v6-transport/client/websocket.ts 319f3cb9e23d996af2ac42a8e61509ab76824d81
BASE product/sdk/compatibility.ts d05dcb54ac7f24ab0ee7bc2d93791ccd976c8b43
BASE spikes/spike-v6-transport/client/json-validation.ts 6e93bb35f6530756fe202bbe5abd6b6e86804d93
BASE spikes/spike-v6-transport/client/request-id.ts 10cfc2686552feb7593eade3a9ff54822d8e2ff6
BASE spikes/spike-v5-sdk/sdk/generic.ts b51c8cd954d39412cda083273a4bcde23f652d77
BASE spikes/spike-v6-transport/client/jobs.test.ts 6ab4198a866e5959232f09ce336295e0f47b4455
BASE spikes/spike-v6-transport/client/infrastructure.ts cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910
BASE spikes/spike-v6-transport/client/privacy.ts 96c55caa1c7193fec9652345b504f9693f23b8d4
BASE spikes/spike-v6-transport/client/transport.ts 63f05a08c14d31b21b90191f21832bd4f31b9ce8
BASELINE_STRICT_EXIT 1 DIAGNOSTIC_COUNT 16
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

CANDIDATE test 7a23415fd29de3b473dcc88d62b21d1cb38aabe6
FIXTURES_ONLY_STRICT_EXIT 1 DIAGNOSTIC_COUNT 6
spikes/spike-v6-transport/client/jobs.test.ts(203,24): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
spikes/spike-v6-transport/client/jobs.test.ts(1096,13): error TS2322: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' is not assignable to type 'Uint8Array<ArrayBufferLike>'.
spikes/spike-v6-transport/client/jobs.test.ts(1102,28): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
spikes/spike-v6-transport/client/jobs.test.ts(1104,28): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
spikes/spike-v6-transport/client/jobs.test.ts(1272,9): error TS2322: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' is not assignable to type 'Uint8Array<ArrayBufferLike>'.
spikes/spike-v6-transport/client/jobs.test.ts(1275,20): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
CANDIDATE source 4f7e83964563dbbd688ed75bc0235153679e6a18
FINAL_BROAD_STRICT_EXIT 0

RUNTIME_EXIT 0
✔ file operations encode and decode base64 JSON within the request size limit (1.312448ms)
▶ real product managed-file uploads use bounded intrinsic bytes, not shadowed properties
  ✔ actual oversized input cannot evade the preflight with a shadow byteLength (0.452322ms)
  ✔ caller-controlled subarray and byteLength accessors cannot substitute or hide the actual bytes (6.377581ms)
  ✔ detached input fails closed rather than uploading an empty file (0.378008ms)
  ✔ out-of-bounds resizable-buffer view fails closed rather than uploading an empty file (0.231232ms)
  ✔ valid empty, offset, Buffer and exact native sized uploads keep the wire contract (74.099451ms)
  ✔ real downloads return independent native bytes and frozen metadata (6.771444ms)
✔ real product managed-file uploads use bounded intrinsic bytes, not shadowed properties (91.103164ms)
ℹ tests 98
ℹ suites 0
ℹ pass 98
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 864.935066


```
