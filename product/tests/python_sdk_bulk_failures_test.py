"""BIZ-02: `report="all"` on a bulk apply and the typed reading of its failure list, with an injected transport (no network).
The real service is proven by product/tests/manual/ordinary-bulk-failure-report-native.test.mjs and by the PostgreSQL test in
spikes/spike-v6-transport."""
import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))

from aip_sdk import AipError, BulkFailure, bulk_failures, connect, extension_rejection, rule_refusal  # noqa: E402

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

    def test_rule_extension_and_durable_reason_share_business_limits(self):
        samples = (
            ("A" * 48, "😀" * 200, True),
            ("APP_1", "ordinary refusal", True),
            ("A" * 49, "ordinary", False),
            ("APP\n", "ordinary", False),
            ("APP", "😀" * 201, False),
            ("APP", "\ud800", False),
            ("APP", "bad\u0085control", False),
            ("APP", "bad\u202eformat", False),
            ("APP", "   ", False),
        )
        job_id = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d"
        server = Server(None)
        client = connect("http://aip", "t1", FP, transport=server)
        for app_code, message, valid in samples:
            row = {"ok": False, "appCode": app_code, "msg": message}
            returned = rule_refusal(dict(row, code="WIRE.RULE_REFUSED"))
            extension = extension_rejection(dict(row, code="WIRE.EXTENSION_REJECTED"))
            reason = {"appCode": app_code, "message": message}
            server.reply = {"ok": True, "contractFingerprint": FP, "run": {"id": job_id, "operation": "summarize", "state": "FAILED",
                                                "attempt": 1, "error": "WIRE.EXTENSION_REJECTED", "rejection": reason}}
            if valid:
                self.assertEqual((returned.app_code, str(returned)), (app_code, message))
                self.assertEqual((extension.app_code, str(extension)), (app_code, message))
                self.assertEqual(client.jobs.status(job_id)["rejection"], reason)
            else:
                self.assertIsNone(returned)
                self.assertIsNone(extension)
                with self.assertRaises(AipError) as rejected:
                    client.jobs.status(job_id)
                self.assertEqual(rejected.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_bulk_helper_preserves_wire_identity_shape_and_historical_python_integer(self):
        uuid = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d"
        for targets in (["73", uuid], [73, 74]):
            entries = [{"target": target, "code": "WIRE.MISSING_TARGET"} for target in targets]
            server = Server({"ok": False, "code": "WIRE.MISSING_TARGET", "failures": entries})
            client = connect("http://aip", "t1", FP, transport=server)
            request = {"apply": "Gauge.certify", "target": {"ids": targets}, "report": "all"}
            result = client.apply(request, key="bulk-shape", retries=0)
            self.assertEqual(server.applies, [{"request": request, "key": "bulk-shape"}])
            self.assertEqual(bulk_failures(result), entries)
        for target in (2**63 - 1, -(2**63), "9223372036854775807", uuid, "historical-opaque"):
            entries = [{"target": target, "code": "WIRE.FUTURE_VALID_CODE"}]
            self.assertEqual(bulk_failures({"ok": False, "failures": entries}), entries)


if __name__ == "__main__":
    unittest.main()
