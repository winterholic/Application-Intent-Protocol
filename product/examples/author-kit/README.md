# Calibration author kit — one command from definition to request plans

This is an offline authoring example, not a service or deployment. It reuses the existing [calibration definition](../calibration-authoring/app.aip), including its ordinary read, count aggregate, bounded archive-and-create compose, durable job and read extension. The example inputs are synthetic; the application/database/worker are not executed.

For this concrete five-case, three-helper example the manual sequence is 19 CLI invocations: check + author/public/canonical catalogs (4), aggregate/write request catalogs (2), full TS/Python bindings and three pairs of helper bindings (8), and five request explanations (5). The one author-kit invocation below calls the same 19 existing compiler commands internally, producing reusable exact outputs in one fresh workspace. It reduces manual command coordination, not the number of compiler calls. No elapsed-time, token or independent AI-effort improvement is claimed before actual measurement:

```sh
node product/tools/author-kit.mjs product/examples/calibration-authoring/app.aip \
  --out ./calibration-kit --wire decimal --helpers aggregate,write,compose \
  --requests product/examples/author-kit/cases-decimal.json
```

Use `--aip /absolute/path/to/aip` (or the existing `AIP_BIN` environment variable) if the intended CLI is not on PATH. This is the caller-selected executable; the kit checks report identity consistency but does not attest the compiler build or installed release provenance. For safe-number IDs, choose `--wire safe` and `cases-safe.json` in a different new output directory.

The output contains index.json with exact definition SHA, execution digest, wire, existing full/read-only fingerprints, artifact byte hashes and per-request PASS/FAIL; reports/check.json, reports/catalog.json, reports/public.json, reports/canonical.json and selected request catalogs; ts/binding.ts and python/binding.py plus selected sidecars; and five request-planner reports under requests/. All report and binding bytes come directly from the existing CLI. Optional helper `window` generates a Python-only sidecar because TypeScript already describes window requests. `compose` currently generates the helper but no separate compose catalog is implied.

For example, after installing the matching SDK and establishing an app client by the normal documented process, the generated sidecar can be used without copying aggregate input types into the app:

```ts
import type { Id } from "./calibration-kit/ts/binding.ts";
import { aggregateInteger } from "./calibration-kit/ts/aggregate_requests.ts";
// client is the ordinary connected client for the generated contract.
const stationId: Id<"Station"> = "1"; // decimal wire example
const result = await aggregateInteger(client, {
  aggregate: "Measurement.completedCount",
  input: { stationId },
});
```

```python
# Add calibration-kit/python to your ordinary module search path.
from binding import StationId
from aggregate_requests import aggregate_integer
# client is the ordinary connected client for the generated contract.
result = aggregate_integer(client, {
    "aggregate": "Measurement.completedCount",
    "input": {"stationId": StationId("1")},
})
```

These snippets illustrate generated types and existing SDK calls. The kit does not create a token, start a service, run the snippets, invent sample IDs for the user's database, or certify live permission, database constraints, execution cost or deployment readiness. See [SDK](../../SDK.md) for the actual connected app setup.

Request inputs are independent JSON files. A versioned cases manifest references them relative to its own directory. A read case requires explicit `now` (synthetic clock); a write case runs the current structural write preflight; operation and extension cases specify the existing declared `member` and input file. Each file is passed as exact bytes via the existing stdin command, preserving number lexemes. Values and files are not copied into the kit; planner reports and input hashes are retained. The request reports are not execution receipts.

If an explicitly selected helper or individual case fails, index.json reports the code/stage, retains independent successful reports, marks the kit incomplete and exits nonzero. It never overwrites a previous kit. For detailed diagnostics rerun the corresponding existing `aip service check/catalog/gen/explain-*` command locally. This avoids treating partially generated or mixed-definition artifacts as complete. See [developer workflow](../../DEVELOPER-WORKFLOW.md) for the complete command reference.

For existing ABI1 Worker implementations, the compiler also has a separate, explicitly selected private local [Worker authoring command](../../WORKER-AUTHORING.md). Generate the member-specific types only into an owned directory outside the checkout/application package; they never become part of this kit or the caller SDK and do not grant authority or prove runtime support.
