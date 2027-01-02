"""BIZ-02: `report="all"` on a bulk apply and the typed reading of its failure list, with an injected transport (no network).
The real service is proven by product/tests/manual/ordinary-bulk-failure-report-native.test.mjs and by the PostgreSQL test in
spikes/spike-v6-transport."""
import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))

from aip_sdk import BulkFailure, bulk_failures, connect  # noqa: E402

FP = "a" * 64
REFUSED = {
    "ok": False, "code": "WIRE.RULE_REFUSED", "appCode": "NOT_READY", "msg": "Gauge is not ready",
    "failures": [
        {"target": "73", "code": "WIRE.RULE_REFUSED", "appCode": "NOT_READY"},
        {"target": "74", "code": "WIRE.MISSING_TARGET"},
        {"target": "75", "code": "WIRE.INVALID_STATE"},
    ],
}


class Server:
    def __init__(self, reply):
        self.reply = reply
        self.applies = []

    def __call__(self, url, headers, body, timeout):
        path = url.split("http://aip", 1)[1]
        if path == "/session":
            return json.dumps({"ok": True, "principal": {"actorId": "42"}, "remainingMs": 1000}).encode()
        self.applies.append(json.loads(body))
        return json.dumps(self.reply).encode()


class BulkFailuresTest(unittest.TestCase):
    def test_the_option_travels_verbatim_and_the_list_reads_as_typed_entries(self):
        server = Server(REFUSED)
        client = connect("http://aip", "t1", FP, transport=server)
        request = {"apply": "Gauge.certify", "target": {"ids": ["73", "74", "75"]}, "report": "all"}
        result = client.apply(request, key="report-1", retries=0)
        self.assertEqual(server.applies, [{"request": request, "key": "report-1"}])
        self.assertIs(result["ok"], False)
        failed = bulk_failures(result)
        self.assertEqual(failed, REFUSED["failures"])
        self.assertEqual(result["code"], "WIRE.RULE_REFUSED", "the first-refusal facts are untouched by the option")
        self.assertEqual(result["appCode"], "NOT_READY")
        entry: BulkFailure = failed[0]
        self.assertEqual(entry["appCode"], "NOT_READY")

    def test_everything_that_is_not_a_well_formed_failure_list_reads_as_none(self):
        entry = {"target": "1", "code": "WIRE.INVALID_STATE"}

        def refusal(failures):
            return {"ok": False, "code": "WIRE.INVALID_STATE", "failures": failures}

        for result in (
            {"ok": True, "changed": [], "unchanged": [], "tags": [], "failures": [entry]},
            {"ok": False, "code": "WIRE.INVALID_STATE"},
            {"ok": False, "code": "WIRE.BULK_LIMIT", "msg": "too many"},
            None, "x", [], refusal([]), refusal({"0": entry}), refusal([entry, None]),
            refusal([{"target": True, "code": "WIRE.INVALID_STATE"}]),
            refusal([{"target": 1.5, "code": "WIRE.INVALID_STATE"}]),
            refusal([{"target": "1", "code": "invalid_state"}]),
            refusal([{"target": "1", "code": "WIRE.INVALID_STATE", "appCode": "NOT_READY"}]),
            refusal([{"target": "1", "code": "WIRE.RULE_REFUSED", "appCode": "not ready"}]),
            refusal([{"target": "1", "code": "WIRE.INVALID_STATE", "extra": 1}]),
            refusal([entry] * 10_001),
        ):
            self.assertIsNone(bulk_failures(result), result if not isinstance(result, dict) else str(result)[:80])
        self.assertEqual(len(bulk_failures(refusal([entry] * 10_000))), 10_000)
        self.assertEqual(bulk_failures(refusal([{"target": 7, "code": "WIRE.MISSING_TARGET"}])), [{"target": 7, "code": "WIRE.MISSING_TARGET"}])


if __name__ == "__main__":
    unittest.main()
