"""Prints the public surface of the Python SDK as JSON for the OPS-06 parity matrix test (`sdk-parity-matrix.test.mjs`)."""
import inspect
import json
import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))

import aip_sdk  # noqa: E402


def walk(obj, prefix, out):
    for name in sorted(dir(obj)):
        if name.startswith("_"):
            continue
        value = getattr(obj, name)
        out.append(prefix + name)
        # Helper objects (client.jobs, client.privacy, ...) are namespaces: descend into them, never into plain data.
        if not callable(value) and not isinstance(value, (str, int, float, bool, type(None), list, dict, tuple)):
            walk(value, prefix + name + ".", out)


client = aip_sdk.connect("http://surface.invalid", "token", "a" * 64)
members = []
walk(client, "client.", members)
options = [p for p in inspect.signature(aip_sdk.Client.__init__).parameters if p not in ("self", "base_url", "token", "contract_fingerprint")]
exports = sorted(set(aip_sdk.__all__) | {"__version__"})
json.dump({"exports": exports, "client": sorted(members), "options": sorted(options)}, sys.stdout)
