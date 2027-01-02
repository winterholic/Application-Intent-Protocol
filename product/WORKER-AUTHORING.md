# Local Worker authoring types (opt-in, developer-only)

ABI1 Worker implementations remain JavaScript or Python as documented in the managed Worker contract. This explicit local command emits **declaration-only** authoring types for one checked Worker member. It does not create a Worker, grant permission, change SDK bindings, enable, configure, or run a provider. It is intentionally separate from normal caller binding generation, public declarations, application packages and server execution.

```sh
private=$(mktemp -d)
aip service worker-author app.aip --member Order.placeAtomic --wire decimal --lang ts --out "$private/order.d.ts"
aip service worker-author app.aip --member process --wire decimal --lang python --out "$private/job.pyi"
```

Use an actual declared `Resource.extension` or Worker-backed operation name. Specify the wire used by your application's Worker context. The destination must be a fresh declaration-only file in a private directory outside the source definition directory and any detected source checkout. Keep these local artifacts outside application build/package staging directories even when the source is not under Git. Do not commit, publish, expose over HTTP, or include them in a client SDK or application package. On Unix, the parent must have no group/other access and the newly generated file mode is 0600. The output is no-clobber; choose a fresh name to regenerate. The source and output are never evaluated. The header contains an exact local execution-facts digest, not credentials, policies, config, or implementation names; the granted resource/member names themselves may be private. Regenerate whenever the checked definition or identity wire changes. Protect the directory and its parents from unauthorized replacement.

Each module provides `Input`, `Output`, `Ctx` and `Handler`. Use a type-only import in TypeScript and compile your implementation to the normal JavaScript Worker module; the Worker does not execute TypeScript. A JavaScript editor can use JSDoc instead:

```js
/** @type {import("./order").Handler} */
export async function placeAtomic(input, ctx) {
  // Implement the already-declared Worker member.
}
```

The example is an authoring signature, not a finished handler. Python's stub is not a runtime module:

```python
from __future__ import annotations
from typing import TYPE_CHECKING
if TYPE_CHECKING:
    from job import Input, Output, Ctx

async def process(inp: Input, ctx: Ctx) -> Output:
    # Implement the already-declared Worker member.
    ...
```

A job signature describes its exact currently granted ordinary data and named managed capability methods, including required replay keys. Write extensions describe only their DB grants, with optional key where the existing ABI allows one. For apply with later arguments, pass the ABI positional placeholders (`undefined`/ `None`) for earlier omitted parameters. Read extensions with explicit `read.Resource` grants get those exposed roots; if no reads are specified, the existing read-extension ABI permits exposed roots under normal caller policies. Sync operations expose no data/managed capability context. Named standalone aggregates and eligible nested Worker calls use the checked declaration types. For read projection, fields are optional because they depend on selection and policy; check before use.

First-version authoring scope deliberately excludes streams, native operations, workflow graphs, related/nested/grouped/window/cursor reads, Mongo/Redis, webhooks, experimental capabilities, configured provider payload schemas, and typed refusals not represented here. This is a useful typed subset, not an exhaustive replacement for the ABI reference. General JSON capability results remain opaque until narrowed by application code. Scalar bounds, replay semantics, allowed values at runtime, host isolation, policy, deployment configuration and adapter support remain checked by the existing product. The generated types neither broaden nor enforce authority.

## Verification

Build the checked CLI once. Run `AIP_BIN=/path/to/aip AIP_TSC=/path/to/tsc AIP_MYPY=/path/to/mypy AIP_PYRIGHT=/path/to/pyright AIP_REQUIRE_PYRIGHT=1 node --test product/tests/local-worker-author-contract.test.mjs` with the project's pinned tools. AIP_MYPY may be omitted when the pinned mypy 2.4.0 is on PATH or the existing pinned uv fallback is available; the shared resolver also validates pyright 1.1.414 when selected. This tests both ID wires, strict type consumers, per-line negative cases, output constraints, existing caller bytes unaffected by invoking the private command, and two unchanged application bodies with less duplicate hand-authored type glue. Worker execution/isolation is a separate existing native gate and is not established by type checking.
