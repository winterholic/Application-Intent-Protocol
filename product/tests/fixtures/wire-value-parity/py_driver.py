"""FINAL-02: same case file as ts-driver.mjs, judged by the check the generated Python client runs on operation inputs and outputs."""
import json
import sys

sys.path.insert(0, sys.argv[2])
from aip_sdk import _operation_scalar  # noqa: E402

with open(sys.argv[1], encoding="utf-8") as handle:
    cases = json.load(handle)
verdicts = []
for case in cases:
    try:
        value = json.loads(case["json"])
    except ValueError:
        verdicts.append(False)
        continue
    verdicts.append(bool(_operation_scalar(value, case["descriptor"], case["wire"])))
sys.stdout.write(json.dumps(verdicts))
