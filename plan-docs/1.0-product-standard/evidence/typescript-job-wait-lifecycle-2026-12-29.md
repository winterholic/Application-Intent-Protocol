# Durable job wait lifecycle — current TypeScript SDK / SDK-02 / OPS-03 scoped

Exact stage base `55bb98c869de7e859b1480bd17d4475f4bdceb39` tree `7e806743d4172fd52989c4e7b07fdd726fa6b42d`; code candidate `342b3262e3b2fd02cac656d290a568521e89361f` tree `5258c996479f62765a95e22102623d27c941fbd4`.

The existing `jobs.wait` API returns the last observed durable-job receipt at the polling deadline, never sends a new poll after that budget, and accepts an AbortSignal. Three related defects in its read-only observation loop were reproduced in actual SDK fetch: cancellation while a status response was held did not stop the request; the next poll could silently use a replacement session's credential; and a large finite interval overflowed the platform timer to 1 ms, causing premature polling. The Python wait already binds the session generation and uses a monotonic clock; the TS event watcher already binds its scope signal and passes cancellation through the managed transport. This candidate uses the existing managed status path with optional internal signal, preserves the public status signature and receipt interpretation, ties the waiter to the original existing scope, preserves the abort/ScopeChanged reason, and uses a monotonic deadline with bounded timer chunks. This is read-only polling: no /jobs/cancel request, worker mutation, authorization policy, new feature, wire/grammar/fingerprint, or gate change.

## Exact closure and real execution

All 18 dependency/test source hashes verified from exact stage; test candidate/candidate source hashes recomputed:
- `crates/aip-transport/client/status-wait.test.ts`: base `80acb64d100856761b65279e201bb62ba377c2cd`, tested `69262b6347aa5eb8e30e82fd373557be23e016a6`
- `crates/aip-transport/client/jobs.test.ts`: base `936c56730c79a99bd8d073d1f64cdf38d21ca1c9`, tested `936c56730c79a99bd8d073d1f64cdf38d21ca1c9`
- `crates/aip-transport/client/typed.ts`: base `834524420284a0f04916675e5827b0eaa5448eb2`, tested `834524420284a0f04916675e5827b0eaa5448eb2`
- `crates/aip-sdk-gen/sdk/generic.ts`: base `b51c8cd954d39412cda083273a4bcde23f652d77`, tested `b51c8cd954d39412cda083273a4bcde23f652d77`
- `crates/aip-transport/client/jobs.ts`: base `4d84c97ab2c629b947c185d50403d5ee2bed24d5`, tested `18e075975b8d2966f04d37af6a6ffb52c4f215cd`
- `product/sdk/index.ts`: base `a4aeb082ff39e93d74640916e7bf6977d22dd791`, tested `a4aeb082ff39e93d74640916e7bf6977d22dd791`
- `crates/aip-transport/client/transport.ts`: base `b022e079b021336153827fe4aed6defea1ff89a7`, tested `b022e079b021336153827fe4aed6defea1ff89a7`
- `product/sdk/version.ts`: base `68e04a486b30b34c7dbd2abe925ee77a715e6eff`, tested `68e04a486b30b34c7dbd2abe925ee77a715e6eff`
- `crates/aip-transport/client/json-validation.ts`: base `6e93bb35f6530756fe202bbe5abd6b6e86804d93`, tested `6e93bb35f6530756fe202bbe5abd6b6e86804d93`
- `crates/aip-transport/client/rag.ts`: base `5661a9cfc333fd19ece91cabac08553665423093`, tested `5661a9cfc333fd19ece91cabac08553665423093`
- `crates/aip-transport/client/query-websocket.ts`: base `624a443203d4eee09606ccabb45af0ab6c1617a8`, tested `624a443203d4eee09606ccabb45af0ab6c1617a8`
- `product/sdk/compatibility.ts`: base `d4e6d92995e1720598dfd83dd81d17b61f69fc06`, tested `d4e6d92995e1720598dfd83dd81d17b61f69fc06`
- `crates/aip-sdk-gen/sdk/cache.ts`: base `235d9ee37ee57fae2835fe0c40cfa34e022f122c`, tested `235d9ee37ee57fae2835fe0c40cfa34e022f122c`
- `crates/aip-transport/client/infrastructure.ts`: base `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`, tested `cc06e8d6fe8978dd6f9cb2b54ee708fd3330e910`
- `crates/aip-transport/client/websocket.ts`: base `319f3cb9e23d996af2ac42a8e61509ab76824d81`, tested `319f3cb9e23d996af2ac42a8e61509ab76824d81`
- `crates/aip-transport/client/privacy.ts`: base `96c55caa1c7193fec9652345b504f9693f23b8d4`, tested `96c55caa1c7193fec9652345b504f9693f23b8d4`
- `crates/aip-transport/client/request-id.ts`: base `31fba15d2cd807ab966100088c7a400469b3c4a5`, tested `31fba15d2cd807ab966100088c7a400469b3c4a5`
- `crates/aip-transport/client/declarations.ts`: base `6c719337d8725a2f97ded66d02229da80fc0d171`, tested `6c719337d8725a2f97ded66d02229da80fc0d171`

Node v24.24.0, actual public product SDK and local ephemeral 127.0.0.1-only HTTP server with synthetic ordinary job-status fixture. No external service, real job worker, database or credentials. Actual baseline new test module: `node --test --test-reporter=spec crates/aip-transport/client/status-wait.test.ts` 6 passed / 3 failed, no skips, including Node timer overflow warning. Normal zero-budget last observation passed already. Candidate `node --test --test-reporter=spec crates/aip-transport/client/status-wait.test.ts crates/aip-transport/client/jobs.test.ts`: 71/71, zero failures/cancel/skip. Actual held-response abort closes the loopback response, exact original reason, no job mutation/additional status; same-principal credential renewal stops old waiter, no new-session poll; large finite delay abort returns original reason, no premature poll; normal terminal and zero-budget active observation preserved. Existing deadline/ordinary job tests retained.

Canonical CI-style focused strict check with lock-pinned TypeScript 7.0.2 / @types/node 26.6.3: `tsc --noEmit --strict --target esnext --module nodenext --moduleResolution nodenext --allowImportingTsExtensions --skipLibCheck --types node --typeRoots <pinned-cache>/@types product/sdk/index.ts crates/aip-transport/client/status-wait.test.ts` exit 0. Additional exploratory strict check including unchanged `jobs.test.ts` failed on 15 existing sibling diagnostics. Exact same baseline and candidate command diagnosed byte-identical output; this does not prove the complete repository strict suite is green. All actual runtime tests pass.

```text
✔ real job wait preserves normal completion and timeout zero last observation (64.434511ms)
✖ real job wait abort cancels its held status request without another poll or job mutation (1014.226362ms)
✖ real job wait cannot resume polling after same-principal session renewal (520.834867ms)
(node:12) TimeoutOverflowWarning: 2999999988 does not fit into a 32-bit signed integer.
✖ real job wait keeps a finite long interval instead of overflowing into immediate polls (63.145854ms)
ℹ tests 9
ℹ suites 0
ℹ pass 6
ℹ fail 3
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 2306.928427
✖ real job wait abort cancels its held status request without another poll or job mutation (1014.226362ms)
✖ real job wait cannot resume polling after same-principal session renewal (520.834867ms)
✖ real job wait keeps a finite long interval instead of overflowing into immediate polls (63.145854ms)
```

```text
CANDIDATE source 18e075975b8d2966f04d37af6a6ffb52c4f215cd
✔ real job wait preserves normal completion and timeout zero last observation (49.652662ms)
✔ real job wait abort cancels its held status request without another poll or job mutation (26.565387ms)
✔ real job wait cannot resume polling after same-principal session renewal (62.93206ms)
✔ real job wait keeps a finite long interval instead of overflowing into immediate polls (80.03536ms)
ℹ tests 71
ℹ suites 0
ℹ pass 71
ℹ fail 0
ℹ cancelled 0
ℹ skipped 0
ℹ todo 0
ℹ duration_ms 941.51426
```

```text
CANONICAL_FOCUSED_STRICT_EXIT 0

BROAD_BASELINE_EXIT 1 BROAD_CANDIDATE_EXIT 1
DIAGNOSTICS_EXACT_MATCH True
BROAD_BASELINE_DIAGNOSTICS:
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

These results support the real SDK transport boundary, not full live AIP runtime or managed-job provider/worker operation or RC. No checklist promotion, mandatory gate weakening or release claim.
