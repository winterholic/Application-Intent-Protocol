"""Fresh Python SDK consumer with the same ordinary checkpoint protocol."""
import json
import os
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[5] / "product/python"))
from aip_sdk import AipError, connect  # noqa: E402

base, token = os.environ["AIP_BASE"], os.environ["AIP_TOKEN"]
binding = json.loads(os.environ["AIP_BINDING"])
sdk = connect(base, token, binding["fingerprint"], timeout=5)
checkpoint = Path(os.environ["AIP_CHECKPOINT"])
stream = "calibration_updates"
action = os.environ["AIP_ACTION"]
try:
    if action == "head":
        print(json.dumps({"cursor": sdk.events.head(stream)}))
    elif action == "state":
        rows = sdk.read({"read": "Instrument", "select": ["id", "revision", "marker"],
                         "filter": [{"field": "id", "op": "eq", "value": 31}]})
        print(json.dumps({"rows": rows}))
    elif action == "page":
        after = checkpoint.read_text() if checkpoint.exists() else "0"
        page = sdk.events.read(stream, after=after, limit=int(os.environ["AIP_LIMIT"]))
        checkpoint.write_text(page["cursor"])
        print(json.dumps({"after": after, "cursor": page["cursor"], "events": page["events"]}))
    else:
        raise RuntimeError("unknown action")
except AipError as error:
    print(json.dumps({"error": error.code}))
