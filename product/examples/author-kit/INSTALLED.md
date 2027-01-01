# Checkout-free local author tools

AIP's existing local product artifact is a compiler binary and an installable TypeScript SDK tarball. Its default nine-artifact layout is retained. Build the explicit authoring variant from a trusted source checkout with the already-built matching compiler and pinned SDK toolchain:

```sh
node product/tools/package.mjs --out ./aip-author-artifact --author-tools
```

Move that directory to a clean independent app workspace. Verify its file checksums from the artifact directory with `shasum -a 256 -c SHA256SUMS`. From the app workspace, install the bundled tarball using the exact file/name listed in the artifact README (offline, without lifecycle scripts):

```sh
npm install --offline --ignore-scripts /absolute/artifact/sdk/aip-sdk-1.0.0.tgz
node /absolute/artifact/tools/author-kit.mjs /absolute/artifact/examples/author-kit/app.aip --aip /absolute/artifact/bin/aip --out ./calibration-kit --wire decimal --helpers aggregate,write,compose --requests /absolute/artifact/examples/author-kit/cases-decimal.json --sdk-import @aip/sdk
```

The tarball filename above reflects the current provisional default version/name; prefer the exact generated README for another version or configured name. If the artifact uses an explicit configured package name, `--sdk-import` forwards that valid npm package specifier to the existing compiler instead of generating a binding for the wrong installed module. The default author-kit invocation remains unchanged when the option is omitted. Python bindings are also generated; this local artifact does not contain a Python wheel, which must be installed separately.

The opt-in artifact carries the exact existing author-kit implementation, its two local import dependencies and eleven synthetic definition/request files. No checkout, tool-file copying, duplicate planner or npm registry access is needed. The concrete calibration example still runs the existing 19 compiler operations internally (four base reports, two request catalogs, eight binding generators, five request explanations); the package removes the manual checkout/tool setup, not compiler calls. Once installed, use your own app definition and bounded request manifest in exactly the same command.

The example works without a database or service and reports neither authorization, execution, adapter readiness, deployment nor cost as checked. A successful kit is not a release certificate. The existing local package hash manifest covers every optional file, and the input inventory compares these bytes before and after packaging; it does not attest Git provenance or a reproducible build. The standard package/SDK distribution and registry/release policies are unchanged. The option is not accepted in application-manifest packaging mode.
