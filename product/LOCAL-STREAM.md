# Local developer stream capture (experimental, local worker only)

`aip service local-stream` is the pure streaming counterpart of [local operation execution](LOCAL-OPERATION.md). Develop a first-party checked `operation stream` with the same embedded worker, typed chunks, ordered emit acknowledgement, declared count/byte limit and terminal output as the actual runtime, without a database, service listener, identity provider, or external SDK. It is **not** a served HTTP stream, runtime authorization emulator, managed HTTP/model/provider proxy or application deployment proof.

Only a compiler-checked worker-backed `operation stream`, `effect none`, empty access and the exact literal `allow true` are accepted. Non-literal/false policies, effect managed, host grants (including HTTP/model), reads, jobs and native keyed operations are rejected before execution. Never rewrite a deployed policy for a local test: conditional/managed streams still need real disposable service/authorization/provider integration. Only the actual `ctx.stream.emit` local sink is supplied, never a StreamHost.

## Example

```aip
actor principal
operation stream letters {
  input { text: Text(1..10) }
  chunk { piece: Text }
  output { count: Int }
  allow true
  effect none
  deadline 3s
  maxChunks 10
  maxBytes 1000
  implementation "letters.emit"
}
```

`extensions/letters.mjs`:

```js
export async function emit(input, ctx) {
  let count = 0;
  for (const piece of input.text) {
    await ctx.stream.emit({piece});
    count++;
  }
  return {count};
}
```

`extensions/letters.py` (alternative):

```python
async def emit(input, ctx):
    count = 0
    for piece in input["text"]:
        await ctx.stream.emit({"piece": piece})
        count += 1
    return {"count": count}
```

`input.json`: `{"text":"가😀A"}`

```sh
aip service local-stream app.aip letters --extensions extensions --input input.json
aip service local-stream app.aip letters --extensions extensions --language python --input input.json
```

The report has `schema: "aip-local-stream/1"`, `scope:"local-worker-only"`, `capture:"after-confirmed-cleanup"`, database/provider false, and authorization not-deployment. `result.chunks` is the exact typed accepted chunk array in actual acknowledged sequence order (starting at 1); `chunkCount` and `chunkBytes` come from the bounded local sink and are reconciled against the actual stream engine counters on terminal success. `result.output` is the declared terminal value on success. On a real error, accepted typed prefix is preserved after confirmed cleanup, but no terminal output is fabricated. If cleanup cannot be confirmed, the prefix is withheld and `prefixDiscarded` reports whether one was withheld. This captures for testing after teardown; it does not deliver a real-time stream or claim network backpressure measurements. Only existing validated intentional application refusals can include appCode/message.

The same local read lifecycle is reused: Auto isolation only, no unsafe fallback or injected secret environment/process/provider/identity, real fresh worker and bounded teardown for success, error, deadline and Ctrl-C; no late success. See [local operation deadline caveat](LOCAL-OPERATION.md) for synchronous OS launch calls. Local capture refuses declarations over 2048 chunks or 4 MiB instead of silently reducing a production contract; it accepts the existing declaration deadline up to 600s. Batch capture additionally caps the aggregate declared sum to 4096 chunks/8 MiB and 120 seconds; normal 1 MiB/1024 chunk declarations can be tested in batches up to four cases even though the absolute case-count ceiling is 16.

## Exact ordered and prefix assertions

`cases.json`:

```json
[
  {"input":{"text":"가😀"},"expect":{"chunks":[{"piece":"가"},{"piece":"😀"}],"output":{"count":2}}},
  {"input":{"text":""},"expect":{"chunks":[],"code":"WIRE.BAD_VALUE"}}
]
```

```sh
aip service local-stream app.aip letters --extensions extensions --cases cases.json
```

Each case starts a new actual isolated worker unless the input or admission fails before launch. Every expectation requires an exact ordered chunks array (including empty), and precisely one of output object or deterministic actual terminal code. Allowed expected codes are the local read contract error set plus STREAM_LIMIT and STREAM_CHUNK_INVALID; optional appCode only for WIRE.EXTENSION_REJECTED. Neither expected timeout, worker failure, launch/cancel/cleanup failure, unknown operation nor malformed source can satisfy a passing case. Duplicate keys anywhere in bounded UTF-8 JSON are refused before launch via the shared parser. Failure/mismatch has nonzero exit, and a lifecycle/infrastructure barrier stops later launches, recording notRun. Actual chunk prefix can be checked even on a deterministic stream error, so the developer need not write a separate fake protocol or test server.

Actual supported-host native execution is required before acceptance; this source alone is not ABI 1.0 stability, deployed stream authorization, managed provider support, external HTTP proof, final release or broader RC completion.
