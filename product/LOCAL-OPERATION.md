# Local developer operation execution (experimental, local worker only)

A pure custom function can be developed and checked through AIP's real managed worker without starting a database, service, HTTP listener, identity provider, or SDK client. The same checked definition, embedded Node/Python runtime, typed input/output validation, frame protocol, call budget and teardown are used. **This command is not a service authorization emulator or deployment acceptance.** The deployed operation still requires normal authentication/policy/contract checks. The command does not change ABI, service configuration or fingerprints.

Only a compiler-checked worker-backed `operation read` whose `effect none`, no `access` grants and exact literal `allow true` are declared is eligible. Other policy expressions (even locally satisfiable conditions), jobs, streams, extensions using data and native keyed operations are rejected before a worker starts. Never change an application's actual authorization policy to use this command: for a conditional operation, continue using a real disposable service test or a separate isolated development fixture for its pure logic.

## A complete local example

`app.aip`:

```aip
actor principal
operation read measure {
  input { text: Text(1..16) }
  output { length: Int }
  allow true
  effect none
  deadline 2s
  implementation "measure.count"
}
```

`extensions/measure.mjs`:

```js
export function count(input, ctx) {
  return {length: [...input.text].length};
}
```

Or `extensions/measure.py`:

```python
def count(input, ctx):
    return {"length": len(input["text"])}
```

`input.json`:

```json
{"text":"가😀A"}
```

```sh
aip service local-operation app.aip measure --extensions extensions --input input.json
aip service local-operation app.aip measure --extensions extensions --language python --input input.json
```

The command uses automatic OS worker isolation (Linux Bubblewrap or macOS Seatbelt as supported by the existing worker). No unsandboxed fallback, custom interpreter, inherited secret environment, arbitrary host mounts, service config, authenticated actor or DB/provider host is offered. The local source directory is explicitly selected. If the supported sandbox/runtime is absent or unavailable, execution fails. The local feature is for trusted developer-owned code; it is not a multi-tenant untrusted-code hosting facility, does not introduce resource-limited worker pools, and does not promise identical platform support beyond the existing isolation contract.

Success returns `schema: "aip-local-operation/1"`, `scope: "local-worker-only"`, `authorization: "not-deployment"`, `database: false`, `provider: false`, and `result.output` matching the checked declaration. Result contains `workerStarted` and `cleanupConfirmed`; true cleanup is required before success. Failed invocation/validation is structured JSON on stderr with nonzero exit; the existing validated application refusal code/message is exposed only for a real typed `ctx.reject`; raw worker exception and stderr, input bytes and secrets are not echoed. Existing actual wire codes are reported on validation/invocation; `LOCAL_*` codes describe local admission/launch/cancellation/cleanup and are not public service wire errors. Ctrl-C requests cancellation, and the command observes cleanup before returning. The declared deadline includes launch, invoke and confirmed teardown; cleanup may consume its own bounded time after expiry but cannot produce a late success. Startup owns its child until the Worker exists or the exceptional partial-pipe path signals and observes cleanup; cancellation never drops the startup future between process creation and ownership. The existing successful launch performs synchronous OS path/command/spawn calls without a suspension; they cannot be preempted mid-syscall. Cancellation/deadline is checked before launch and immediately on the owned Worker, with bounded cleanup after expiry. A stuck host syscall is outside the asynchronous deadline guarantee, and no late success is accepted. The launch stage reports no completed worker (not a claim that no OS process was attempted), and cleanup is unconfirmed in that report if startup itself fails.

## Reproducible local test cases

A single bounded JSON file supplies cases, no external test runner or handwritten protocol. Each case starts its own brand-new isolated worker; module globals cannot bleed into later cases. Invalid input is validated without launching a worker. An expected deterministic function/input contract error only counts if it came from actual validation or a started worker whose cleanup was confirmed. Eligible codes: BAD_VALUE, OUTPUT_INVALID, EXTENSION_ERROR, EXTENSION_REJECTED, ACCESS_NOT_DECLARED and EXTENSION_ABI_UNSUPPORTED (all prefixed WIRE.). DEADLINE_EXCEEDED, WORKER_FAILED, NOT_EXPOSED and local lifecycle errors remain explicit failures, not expected passing cases: a timeout or worker failure could mean the sandbox never reached the function. Launch failure, cancellation and unconfirmed cleanup never count as an expected application failure.

`cases.json`:

```json
[
  {"input":{"text":"가😀A"},"expect":{"output":{"length":3}}},
  {"input":{"text":""},"expect":{"code":"WIRE.BAD_VALUE"}},
  {"input":{"text":"A"},"expect":{"output":{"length":1}}}
]
```

```sh
aip service local-operation app.aip measure --extensions extensions --cases cases.json
```

Use exactly one of `--input` and `--cases`. Files are bounded regular UTF-8 files (1 MiB), and duplicate object keys (including escaped equivalent keys and nested cases) are refused with the shared strict parser before launch. A case list contains 1–16 entries, aggregate declared deadline at most 120 seconds, each `expect` has exactly one `output` object or `code` (wire error). For `WIRE.EXTENSION_REJECTED` only, optional `appCode` also asserts the validated application code. Result includes per-case actual outcomes, passed/completed/notRun/total, and nonzero exit for any mismatch. An infrastructure/cancellation boundary stops further launches; ordinary assertion mismatches do not prevent subsequent independent cases. Use `--wire safe` only for definitions/tests using safe-number IDs; default decimal matches the existing product CLI convention.

## Evidence boundary

This is experimental developer-local tooling; it is not a new stable ABI, native DB job simulation, deployed integration, release approval, or portable clean-install proof. The actual supported-host sandbox test must execute both Node and Python without fallback. Candidate tests are specified separately in the 1.0 evidence ledger; don't mark EXT-01/02 or DX-02 DONE from unexecuted source.
