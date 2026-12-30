"""Sibling Node test's synthetic loopback probe; no production service access."""
import json
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "python"))
from aip_sdk import AipError, WriteUnsettled, connect


def main():
    config = json.load(sys.stdin)
    base = sys.argv[1]
    if not base.startswith("http://127.0.0.1:"):
        raise ValueError("loopback fixture required")
    client = connect(base, config["token"], config["fp"])
    observed = []
    for key in config["cases"]:
        try:
            client.read({"read": key, "select": ["id"]})
        except AipError as error:
            observed.append(dict(code=error.code, requestId=error.request_id, retry=error.retry))
        else:
            raise AssertionError("Failure fixture unexpectedly returned")
    writes = []
    for key in config["writes"]:
        try:
            result = client.apply({"apply": "Fixture.change"}, key=key, retries=0)
        except WriteUnsettled as error:
            writes.append(dict(code=error.code, state="unsettled", requestId=error.request_id,
                               retry=error.retry, key=error.key))
        else:
            assert result["ok"] is False
            writes.append(dict(code=result["code"], state="rejected", requestId=result["requestId"],
                               retry=result["retry"], key=None))
    print(json.dumps(dict(reads=observed, writes=writes)))


if __name__ == "__main__":
    main()
