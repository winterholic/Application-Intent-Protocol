# Inspect a compatible definition pair before choosing an allow-list

For adjacent app versions, existing `aip service compat-plan` requires explicit operator-selected calls and writes the compatibility manifest. It is easy for an author to confuse an internally present action with a publicly declared route or guess which unchanged members are candidates. The new local inspection shows the public candidate intersection from the same existing eligibility gate without generating any manifest.

This neutral example reuses the calibration definition and adds one synchronous read operation to the next version. Save these in a fresh directory:

```sh
dir=$(mktemp -d)
cp product/examples/calibration-authoring/app.aip "$dir/old.aip"
cat >> "$dir/old.aip" <<'AIP'

operation read inspect {
  input {}
  output { length: Int }
  allow actor != null
  effect none
  deadline 2s
  implementation "preview.inspect"
}
AIP
cp "$dir/old.aip" "$dir/new.aip"
cat >> "$dir/new.aip" <<'AIP'

operation read added {
  input {}
  output { length: Int }
  allow false
  effect none
  deadline 2s
  implementation "preview.added"
}
AIP
aip service compat-inspect --old "$dir/old.aip" --new "$dir/new.aip" --wire decimal
```

The read-only report identifies the candidate pair fingerprints, shared public synchronous read `inspect`, declared root read `Calibration`, standalone aggregate `Measurement.completedCount`, existing public compose/apply/create and write extension names, shared durable job `prepareInspectionDigest`, and added read `added`. It excludes the internal/unused resource action names of `Technician` and `Station` and the separate read-extension name (not a compatibility read-operation selection family). The source implementation strings and policy expressions are not in the report. Run again with `--wire safe` for the other existing Id wire. Narrower legacy scopes are selected explicitly using `--scope`.

This is a local **candidate** list, not an approved allow-list: the new operation in this example deliberately has `allow false`; listing it as added proves no permission. If a shared operation, storage, policy or existing execution fact changes, the same old eligibility gate returns a fixed ineligible reason and empty candidates. Invalid definitions are reported without copying the definition text; run the existing compiler check separately for detailed diagnostics.

Only after evaluating the actual deployment and explicit operator decision should an independently selected existing allow-list be given to the unchanged `compat-plan` command. This inspection cannot write one, start a server, configure a deployed compatibility manifest, authorize a request, or change any public fingerprint. Existing server checks and rollout process remain required.

Actual focused regression compares both Id wires, an embedded Python definition alongside standalone DSL, old/new identity with the existing canonical catalog, private/public name boundaries, eligibility refusals, scope behavior, and unchanged explicit compatibility plan output. It uses the built local CLI, never an external service.
