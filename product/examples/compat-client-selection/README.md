# Explicit compatibility manifest → existing SDK client selection

This is a local authoring tool for the existing operator-approved compatibility contract. It is not a new authentication/authorization model. It never creates a manifest or chooses an allowlist, changes a service configuration, contacts a deployment, or promotes a compatibility candidate. Only use the actual private manifest already reviewed by the operator.

```sh
aip service compat-client-selection --manifest operator-manifest.json --local caller.aip --server-definition serving-definition.aip --peer-fingerprint <explicit-serving-fingerprint> --server-facts-digest <actual-server-marker-digest> --wire decimal > client-selection.json
```

The two definition files are local copies of the caller and selected server definitions. The peer fingerprint is the explicitly selected serving contract. The marker digest must come from the actual trusted deployment record/preflight (not a guess). This is especially important for externally mapped storage: the server's definition digest and actual database deployment marker may differ. The tool always requires the digest argument and reports its source as operator-supplied-unverified; it does not look up or attest that value. Selecting the serving definition alone is not evidence of deployment.

Previously the app writer had to manually extract the correct opposite fingerprint and marker digest, copy each approved list, combine the writes and public write-extension lists for v2, and translate TS vs Python field names. The tool instead validates the private manifest's exact old/new pairs, forms, scope, wire, pins, list membership and duplicate peers with the same pure validation used by actual service startup. All pairs must anchor on the selected serving definition, even when that operator manifest serves multiple peers. It then chooses only the explicitly matched caller pair; it never unions other peers' allowlists. The exact supplied marker digest is copied (not checked), and the two client argument objects contain only the approved names and pins, not the manifest's definition sources.

Use the generated binding for the local definition and the existing SDK function indicated by `connector`. The generated JSON object `typescript` is the existing selection argument. For example:

```ts
import fs from "node:fs/promises";
import { connectCompatibility, connectCompatibilityReads } from "@aip/sdk";
import { contract } from "./binding.js";
// Selection is parsed from the explicit local artifact, not fetched/discovered.
const selection = JSON.parse(await fs.readFile("client-selection.json", "utf8"));
if (contract.fingerprint !== selection.localFingerprint) throw new Error("Wrong local binding");
const client = selection.connector === "connectCompatibilityReads"
  ? connectCompatibilityReads(baseUrl, accessToken, contract, selection.typescript)
  : connectCompatibility(baseUrl, accessToken, contract, selection.typescript);
```

Python's existing compatibility constructors accept the same report's `python` object as keyword arguments. Use the actual generated binding fingerprint and wire and the existing local catalog operation descriptors:

```python
import json
from aip_sdk import connect_compatibility, connect_compatibility_reads
with open("client-selection.json", encoding="utf-8") as f:
    selection = json.load(f)
with open("local-catalog.json", encoding="utf-8") as f:
    catalog = json.load(f)
assert catalog["contractFingerprint"] == selection["localFingerprint"]
constructor = (connect_compatibility_reads if selection["connector"] == "connectCompatibilityReads"
               else connect_compatibility)
client = constructor(base_url, access_token, catalog["contractFingerprint"],
                     selection["idWire"], catalog["operations"], **selection["python"])
```

For the normal generated bindings, the default scope is `all-extensions`; narrower previously supported manifests may explicitly choose `--scope apply` or `--scope extensions` with the corresponding local client contract. A mismatched manifest, definition, wire, scope, fingerprint or duplicate pair is refused. The SDK's existing live handshake and exact peer-marker/list checks still apply, and the server's current actual preflight, deployment fence, token, request validation and policy remain mandatory. No retries, fallback, privilege or approval are introduced.

Focused real compiler test: `node --test product/tests/compat-client-selection.test.mjs` with the built CLI (and existing installed SDK overrides if applicable). The test covers both wires, both manifest formats, server/caller directions, multi-peer isolation and actual existing client constructors' local rejection of an unapproved operation before dispatch. It is not native server coexistence or release evidence.
