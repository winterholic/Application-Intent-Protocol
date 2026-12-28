# Workshop inventory: one small requirement, four stages

This example is a fictional inventory catalogue for a community workshop. It
does not depend on any existing application, external service, processor or
front-end. It uses the officially supported product path (`aip service`), not
the experimental PoC language.

The change sequence deliberately avoids bespoke routes, controllers, DTOs,
repositories, database write logic, or a separate job scheduler. The
application author still specifies the domain fields, who may observe and
change them, and what a review means. AIP does not infer those decisions.

| Stage | Intention | App-authored change |
| --- | --- | --- |
| [01: basic](01-basic.aip) | Register a tool; read its record and mark it reviewed. | Domain resource, typed fields, row policy, standard create/read and one transition; UX1 selection of the standard way. |
| [02: small page](02-small-page.aip) | A compact inventory screen needs at most five rows per page. | Change `rows 20` to `rows 5` only. Other declared semantics remain intact; UX2 partial change of this policy. |
| [03: composed](03-composed.aip) | Record the condition when a tool is reviewed. | Add an inspection resource and compose the existing transition with creation using the captured source values; UX3 composition. |
| [04: custom scoring](04-custom-score.aip) | A fictional workshop has a private, nonstandard photo-cataloguing point rubric. | Add the typed operation and the small [rubric implementation](catalogue.mjs), UX4 managed extension. Ordinary read/write/compose behavior stays declarative. |

These are successive complete snapshots, not four definitions to concatenate.
The package manifest selects stage 03 (no external worker dependency). Stage 04
is an optional extension example and requires the documented managed Node
worker environment. The rubric is a catalogue photo-rating exercise, not an
equipment safety or control algorithm.

## 1. Find the supported declaration

Run from the repository root with the installed, source-matched CLI on PATH.

```sh
aip service check product/examples/workshop-inventory/01-basic.aip
aip service catalog product/examples/workshop-inventory/01-basic.aip --public
aip service diff product/examples/workshop-inventory/02-small-page.aip --against product/examples/workshop-inventory/01-basic.aip --wire decimal
aip service catalog product/examples/workshop-inventory/03-composed.aip --public
aip service catalog product/examples/workshop-inventory/04-custom-score.aip --public
```

Inspect `declarations.resources.Tool.read.maxRows`, the compose transitions,
and `declarations.featuresInUse`. These are **declared** capabilities; the
[feature catalogue](../../FEATURE-CATALOG.md) and [support table](../../SUPPORT.md)
describe the engine and adapter limits. Neither catalogue proves that a
worker or database is available, or that a caller is authorized.

One policy change still changes the contract fingerprint. Generate updated
bindings before adopting stage 02; the diff reports impact but does not
authorize deployment or schema migration.

## 2. Repair a real mistake

Try changes in a temporary copy of stage 01. Change the select field `label`
to `lable`, or write `rows twenty` instead of an integer. Run
`aip service check` on that copy, inspect the diagnostic code, location and
fix hint, and correct the typo rather than declaring an accidental field or
changing the business requirement.

```sh
aip explain-code DEF.UNKNOWN_FIELD --json
aip explain-code DEF.PARSE_EXPECTED --json
aip explain-code DEF.MISSING_ITEM --json
```

For the third diagnostic, remove the review transition's `from` item. The
real requirement is still “review a previously unreviewed tool”; restore
`from reviewed = false`, rather than changing it to an unconditional
transition merely to make the checker accept it.

## 3. Compose existing operations, not new application glue

The following request uses decimal-string Id wire format. It asks the runtime
to perform the existing transition and create a new inspection with fields
copied from the source row. Replace the example id with the result of the
registered-tool creation during actual use.

```json
{
  "compose": "Tool",
  "targets": { "ids": ["1"] },
  "steps": [
    { "transition": "review" },
    {
      "create": "Inspection",
      "values": {
        "owner": { "item": "owner" },
        "label": { "item": "label" },
        "condition": { "item": "condition" }
      }
    }
  ]
}
```

Save this JSON as `review.json`, then inspect its offline write plan.

```sh
aip service explain-write product/examples/workshop-inventory/03-composed.aip --request review.json --wire decimal
aip service gen product/examples/workshop-inventory/03-composed.aip --lang ts --out binding.ts --wire decimal
aip service gen product/examples/workshop-inventory/03-composed.aip --lang python --out binding.py --wire decimal
```

The plan reports an upper bound of two affected rows and a transition plus
create. Actual execution still checks the actor, validates values and commits
the composition atomically. An ordinary successful keyed replay must not
create another inspection. This example also allows inspection creation on
its own; it does **not** model a global invariant that every review always has
exactly one inspection under every possible request path.

## 4. Make a custom algorithm an ordinary managed job

Stage 04 declares typed input and output for `catalogueScore`. It adds only the
workshop's custom rubric function; no HTTP, database, provider or filesystem
access is requested. Save the input `{"surfaces":3,"completeness":4}` as
`score.json` and inspect the operation.

```sh
aip service explain-operation product/examples/workshop-inventory/04-custom-score.aip --name catalogueScore --input score.json --wire decimal
```

This input has 57 points by the rubric. The CLI verifies the declaration and
input, not that the worker has run. With the official
[managed execution configuration](../../MANAGED-EXECUTION.md), copy
`catalogue.mjs` to the configured worker directory and use the ordinary SDK
jobs enqueue/status/result methods. Leave the standard isolation, cancellation,
deadline and typed-output checks unchanged.

## 5. Reproduce the example

The stage-03 manifest can be validated without a database; this verifies the
app input and contract digest, not product runtime behavior.

```sh
node product/tools/app-manifest.mjs product/examples/workshop-inventory
node product/tools/package.mjs --manifest product/examples/workshop-inventory --validate-only
node --test product/tests/independent-inventory-authoring.test.mjs
node --test product/tests/independent-inventory-journey.test.mjs
```

Both regression files use the built product CLI (`AIP_BIN` may supply its path).
Authoring tests require only the CLI and a Node version supported by the
repository; the journey requires `AIP_TEST_DATABASE_URL` pointing at an
isolated, non-default-port test database and the project's normal Node/Python
SDK/worker prerequisites. The journey creates and removes its own schemas;
do not point it at production. The final test requires actual managed worker
startup. See [getting started](../../GETTING-STARTED.md),
[SDK](../../SDK.md) and [developer workflow](../../DEVELOPER-WORKFLOW.md).

Passing the authoring test is not a measured independent AI implementation,
SDK performance comparison, or a release gate. The real-DB journey tests
ordinary selected behavior; full compatibility, adapter and release
requirements remain independently applicable.
