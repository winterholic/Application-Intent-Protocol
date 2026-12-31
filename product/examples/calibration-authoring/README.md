# Calibration archive — offline authoring example

A technician closes a calibration and creates a measurement record in one existing compose operation. A standalone station count, read/write extensions and a managed inspection digest demonstrate the authoring descriptors in one neutral definition. The extension/job implementation names are declarations only: this example has no worker implementation, deployment or database configuration. Use the [runnable cookbook](../../COOKBOOK.md) for actual service setup and live steps.

With a built product CLI, from the repository root:

```sh
app=product/examples/calibration-authoring/app.aip
aip service check "$app"
aip service catalog "$app" --wire decimal
aip service catalog "$app" --aggregate-requests --wire decimal
printf '%s\n' '{"read":"Calibration","select":["id"],"limit":1}' | aip service explain-read "$app" --request-stdin --wire decimal --now 2026-12-31T00:00:00Z
printf '%s\n' '{"apply":"Calibration.archive","target":{"ids":["1"]}}' | aip service explain-write "$app" --request-stdin --wire decimal
printf '%s\n' '{"stationId":"1"}' | aip service explain-extension "$app" --name Calibration.stationSummary --input-stdin --wire decimal
printf '%s\n' '{}' | aip service explain-operation "$app" --name prepareInspectionDigest --input-stdin --wire decimal
out=$(mktemp -d)
aip service gen "$app" --wire decimal --lang ts --out "$out/binding.ts"
aip service gen "$app" --wire decimal --lang python --out "$out/binding.py"
printf 'Generated bindings: %s\n' "$out"
```

The temporary output directory is printed so you can inspect both generated bindings. A valid local explanation is not authorization, runtime execution, provider support or a deployment check. All stdin options are explicit, read one bounded JSON document to EOF and are alternatives to the existing file flags. See [developer workflow](../../DEVELOPER-WORKFLOW.md).
