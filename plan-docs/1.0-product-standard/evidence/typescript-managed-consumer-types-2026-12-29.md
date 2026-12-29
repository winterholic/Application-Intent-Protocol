# Managed SDK consumer typing and strict diagnostic debt — SDK-02 / DX scoped

Exact stage base `b37c51b00b212f8260f336513ed4538c4d84fdc4` tree `404a2cc416d50fb0706a7ea60aa9db540896be4a`; code candidate `d34f987b62a83bd49abccb5e3e4edd838f7afd41` tree `09c1377bf431d8c97d0be66b05cac7820356c2ad`.

Baseline broad strict TypeScript reported 16 diagnostics in jobs.test.ts. One exposed an actual public API mismatch: `RetrievedFile = DeepReadonly<...Uint8Array...>` recursively transformed typed-array iterator and method functions into unusable object types. The managed execution documentation (blob `e69d1af9d65aff4ad216b9e9da930db47e025784`) explicitly specifies that download returns a `Uint8Array`; runtime decoder returns a fresh buffer and freezeDataTree explicitly skips array-buffer views. Candidate narrows the correction locally to immutable scalar metadata with a caller-owned native Uint8Array and freezes the outer receipt, preserving actual runtime semantics. No global DeepReadonly loosening or new wire, public capability, fingerprint, auth, gate or release.

Remaining 15 baseline diagnostics were test fixture inference and missing optional-capability narrowing. Positive fixtures now model an actual typed OperationBinding and typed JobsBinding without casting to any, and assert that available jobs/events/files exist before consuming them. Existing documented `SDK.md` (blob `8c56e1513ed32175f09795dcc1d7d24533a3bf9f`) explicitly narrows those optional surfaces before use; production optionality is unchanged. The compile-only consumer fixture verifies typed enqueue/result, operation name and input rejection, readonly output and metadata, optional surface guard, and native iterable file buffer. Existing unrelated negative malformed-input test casts are not new or altered to bypass these diagnostics.

## Exact stage closure and evidence

All twenty current source/test files were copied from exact verified source and their Git hashes recomputed. Candidate two edited files verified:
- `crates/aip-transport/client/privacy.ts`: base `96c55caa1c7193fec9652345b504f9693f23b8d4`, tested `96c55caa1c7193fec9652345b504f9693f23b8d4`
- `crates/aip-transport/client/declarations.ts`: base `6c719337d8725a2f97ded66d02229da80fc0d171`, tested `6c719337d8725a2f97ded66d02229da80fc0d171`
- `crates/aip-transport/client/infrastructure.ts`: base `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`, tested `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`
- `product/sdk/compatibility.ts`: base `d4e6d92995e1720598dfd83dd81d17b61f69fc06`, tested `d4e6d92995e1720598dfd83dd81d17b61f69fc06`
- `crates/aip-transport/client/query-websocket.ts`: base `624a443203d4eee09606ccabb45af0ab6c1617a8`, tested `624a443203d4eee09606ccabb45af0ab6c1617a8`
- `crates/aip-transport/client/operations.test.ts`: base `67609ead1f27aaf122e2d638a7ae917515b62d04`, tested `67609ead1f27aaf122e2d638a7ae917515b62d04`
- `crates/aip-transport/client/status-wait.test.ts`: base `69262b6347aa5eb8e30e82fd373557be23e016a6`, tested `69262b6347aa5eb8e30e82fd373557be23e016a6`
- `crates/aip-transport/client/operation-stream.test.ts`: base `f0c17526df0ddddde03ec57bc776f24e2f84d687`, tested `f0c17526df0ddddde03ec57bc776f24e2f84d687`
- `crates/aip-transport/client/jobs.test.ts`: base `936c56730c79a99bd8d073d1f64cdf38d21ca1c9`, tested `87aaaa5699c6d7db31f21de7628e3b6a29c264b1`
- `crates/aip-transport/client/json-validation.ts`: base `6e93bb35f6530756fe202bbe5abd6b6e86804d93`, tested `6e93bb35f6530756fe202bbe5abd6b6e86804d93`
- `crates/aip-sdk-gen/sdk/cache.ts`: base `235d9ee37ee57fae2835fe0c40cfa34e022f122c`, tested `235d9ee37ee57fae2835fe0c40cfa34e022f122c`
- `product/sdk/index.ts`: base `a4aeb082ff39e93d74640916e7bf6977d22dd791`, tested `a4aeb082ff39e93d74640916e7bf6977d22dd791`
- `product/sdk/version.ts`: base `68e04a486b30b34c7dbd2abe925ee77a715e6eff`, tested `68e04a486b30b34c7dbd2abe925ee77a715e6eff`
- `crates/aip-transport/client/rag.ts`: base `5661a9cfc333fd19ece91cabac08553665423093`, tested `5661a9cfc333fd19ece91cabac08553665423093`
- `crates/aip-transport/client/request-id.ts`: base `31fba15d2cd807ab966100088c7a400469b3c4a5`, tested `31fba15d2cd807ab966100088c7a400469b3c4a5`
- `crates/aip-transport/client/transport.ts`: base `b022e079b021336153827fe4aed6defea1ff89a7`, tested `b022e079b021336153827fe4aed6defea1ff89a7`
- `crates/aip-transport/client/jobs.ts`: base `18e075975b8d2966f04d37af6a6ffb52c4f215cd`, tested `2f5c1909b64e13a771987121c217484fdf08ec09`
- `crates/aip-transport/client/websocket.ts`: base `319f3cb9e23d996af2ac42a8e61509ab76824d81`, tested `319f3cb9e23d996af2ac42a8e61509ab76824d81`
- `crates/aip-sdk-gen/sdk/generic.ts`: base `b51c8cd954d39412cda083273a4bcde23f652d77`, tested `b51c8cd954d39412cda083273a4bcde23f652d77`
- `crates/aip-transport/client/typed.ts`: base `834524420284a0f04916675e5827b0eaa5448eb2`, tested `834524420284a0f04916675e5827b0eaa5448eb2`

Pinned actual TypeScript 7.0.2 / @types/node26.6.3 using documented CI strict flags, Node v24.24.0. Strict command:
`tsc --noEmit --strict --target esnext --module nodenext --moduleResolution nodenext --allowImportingTsExtensions --skipLibCheck --types node --typeRoots <pinned-cache>/@types product/sdk/index.ts crates/aip-transport/client/jobs.test.ts crates/aip-transport/client/status-wait.test.ts crates/aip-transport/client/operation-stream.test.ts crates/aip-transport/client/operations.test.ts`.

- Actual baseline exact source: 16 diagnostic errors, exit 1.
- Actual final typed fixture/consumer tests against exact old jobs.ts: six errors, only native file byte assignability/iteration (TS2488, TS2322); no previous fixture name/optional errors. This isolates the actual public bytes mismatch rather than concealing the diagnostics.
- Actual final candidate full related strict closure: zero diagnostics, exit 0. Negative @ts-expect-error assertions are enforced by tsc.
- Actual Node four test modules: 98/98 passed, no fail/cancel/skip. Existing runtime file test checks metadata freeze, independent owned bytes; new actual HTTP loopback download subtest checks native iteration/slice/set, mutation local to that caller, second get creates independent unmodified buffer, metadata remains frozen and authenticated SDK path/body/headers unchanged. Existing real file upload, job polling and operation stream tests retained.

```text
Version 7.0.2
crates/aip-transport/client/jobs.test.ts(186,24): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
crates/aip-transport/client/jobs.test.ts(251,19): error TS18048: 'client.jobs' is possibly 'undefined'.
crates/aip-transport/client/jobs.test.ts(251,39): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
crates/aip-transport/client/jobs.test.ts(569,17): error TS18048: 'client.events' is possibly 'undefined'.
crates/aip-transport/client/jobs.test.ts(574,20): error TS18048: 'client.events' is possibly 'undefined'.
crates/aip-transport/client/jobs.test.ts(754,17): error TS18048: 'client.events' is possibly 'undefined'.
crates/aip-transport/client/jobs.test.ts(773,16): error TS18048: 'client.events' is possibly 'undefined'.
crates/aip-transport/client/jobs.test.ts(801,41): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
crates/aip-transport/client/jobs.test.ts(805,38): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
crates/aip-transport/client/jobs.test.ts(814,46): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
crates/aip-transport/client/jobs.test.ts(817,44): error TS2345: Argument of type '"summarize"' is not assignable to parameter of type 'never'.
crates/aip-transport/client/jobs.test.ts(1026,28): error TS18048: 'client.files' is possibly 'undefined'.
crates/aip-transport/client/jobs.test.ts(1034,29): error TS18048: 'client.files' is possibly 'undefined'.
crates/aip-transport/client/jobs.test.ts(1042,28): error TS18048: 'client.files' is possibly 'undefined'.
crates/aip-transport/client/jobs.test.ts(1050,28): error TS18048: 'client.files' is possibly 'undefined'.
crates/aip-transport/client/jobs.test.ts(1060,31): error TS18048: 'client.files' is possibly 'undefined'.
```

```text
FIXTURES_ONLY_STRICT_EXIT 1
crates/aip-transport/client/jobs.test.ts(203,24): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
crates/aip-transport/client/jobs.test.ts(1096,13): error TS2322: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' is not assignable to type 'Uint8Array<ArrayBufferLike>'.
crates/aip-transport/client/jobs.test.ts(1102,28): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
crates/aip-transport/client/jobs.test.ts(1104,28): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
crates/aip-transport/client/jobs.test.ts(1272,9): error TS2322: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' is not assignable to type 'Uint8Array<ArrayBufferLike>'.
crates/aip-transport/client/jobs.test.ts(1275,20): error TS2488: Type '{ readonly [x: number]: number; readonly BYTES_PER_ELEMENT: number; readonly buffer: { readonly byteLength: number; readonly slice: {}; readonly [Symbol.toStringTag]: "ArrayBuffer"; ... 5 more ...; readonly transferToFixedLength: {}; } | { ...; }; ... 40 more ...; readonly setFromHex: {}; }' must have a '[Symbol.iterator]()' method that returns an iterator.
```

```text
CANDIDATE crates/aip-transport/client/jobs.test.ts 87aaaa5699c6d7db31f21de7628e3b6a29c264b1
STRICT_EXIT_0
✔ file operations encode and decode base64 JSON within the request size limit (1.872691ms)
  ✔ real downloads return independent native bytes and frozen metadata (4.628185ms)
ℹ tests 98
ℹ suites 0
ℹ pass 98
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 1021.729324
```

Actual related SDK strict/runtime scope only, with controlled local HTTP fixture and no external service/runtime provider/database, full RC, or formal package/release validation. No checklist promotion.

Count reconciliation: actual compiler output contains 16 diagnostic lines (programmatically counted), one API bytes type error plus 15 fixture errors. Earlier human summary of 15 was a count typo, not a change to source or results. The raw compiler output above is retained.
