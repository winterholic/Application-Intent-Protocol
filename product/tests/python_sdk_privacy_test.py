"""SEC-13 / SEC-14: the Python caller SDK privacy methods validate locally and verify the managed-reply contract (injected transport)."""
import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
sys.path.insert(0, os.path.dirname(__file__))

from aip_sdk import AipError, connect  # noqa: E402
from python_sdk_test import FP, FakeServer  # noqa: E402


def reply(**fields):
    return {"ok": True, "contractFingerprint": FP, **fields}


class PythonSdkPrivacyTest(unittest.TestCase):
    def client(self, path, response):
        server = FakeServer()
        server.script(path, response)
        return connect("http://aip", "t1", FP, transport=server), server

    def test_verification_consent_export_and_erase_send_the_documented_bodies(self):
        client, server = self.client("/verify/start", reply(accepted=True, expiresInSecs=600))
        self.assertEqual(client.privacy.verify_start("contact_email", "a@example.com"), {"expires_in_secs": 600})
        server.script("/verify/confirm", reply(verified=True, purpose="contact_email"))
        client.privacy.verify_confirm("contact_email", "a@example.com", "123456")
        server.script("/privacy/consent", reply(purpose="marketing", version="v1", given=True))
        server.script("/privacy/consent", reply(purpose="marketing", version="v1", given=False))
        client.privacy.consent_give("marketing", "v1")
        client.privacy.consent_withdraw("marketing", "v1")
        server.script("/privacy/erase", reply(complete=False, request={"id": 1, "actorId": 1, "state": "FAILED", "createdAt": "2026-12-31 00:00:00+00", "completedAt": None, "targets": [{"target": "synthetic", "state": "FAILED", "attempts": 1, "code": "WIRE.BAD_VALUE"}]}))
        result = client.privacy.erase()
        self.assertFalse(result["complete"])
        bodies = {path: body for path, _, body in server.calls if path.startswith(("/verify", "/privacy"))}
        self.assertEqual(bodies["/verify/confirm"], {"purpose": "contact_email", "target": "a@example.com", "code": "123456"})
        self.assertEqual(bodies["/privacy/erase"], {"confirm": "erase-my-data"})
        self.assertTrue(all("x-aip-on-behalf-of" not in headers for _, headers, _ in server.calls))

    def test_bad_inputs_are_refused_before_any_request(self):
        for call in (
            lambda c: c.privacy.verify_start("Bad Purpose", "a@example.com"),
            lambda c: c.privacy.verify_start("contact_email", ""),
            lambda c: c.privacy.verify_confirm("contact_email", "a@example.com", "x" * 17),
            lambda c: c.privacy.consent_give("marketing", "v\n1"),
            lambda c: c.privacy.get_export("x" * 37),
        ):
            server = FakeServer()
            client = connect("http://aip", "t1", FP, transport=server)
            with self.assertRaises(AipError) as caught:
                call(client)
            self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
            self.assertTrue(all(path == "/session" or path.startswith("/contract") for path, _, _ in server.calls))

    def test_a_server_refusal_surfaces_its_code_and_a_foreign_contract_is_rejected(self):
        client, _ = self.client("/verify/confirm", {"ok": False, "code": "WIRE.VERIFICATION_FAILED", "msg": "x", "retry": "never"})
        with self.assertRaises(AipError) as caught:
            client.privacy.verify_confirm("contact_email", "a@example.com", "123456")
        self.assertEqual(caught.exception.code, "WIRE.VERIFICATION_FAILED")
        client, _ = self.client("/privacy/consents", {"ok": True, "consents": [], "contractFingerprint": "b" * 64})
        with self.assertRaises(AipError) as caught:
            client.privacy.consents()
        self.assertEqual(caught.exception.code, "WIRE.CONTRACT_MISMATCH")


    def test_shared_native_privacy_receipt_corpus(self):
        with open(os.path.join(os.path.dirname(__file__), "fixtures", "privacy-receipt-parity.json"), encoding="utf-8") as stream:
            rows = json.load(stream)
        for row in rows:
            with self.subTest(row=row):
                c, _ = self.client(row["path"], reply(requestId="privacy-trace-1", **row["reply"]))
                actions = {
                    "/verify/start": lambda: c.privacy.verify_start("contact_email", "a@example.com"),
                    "/verify/status": c.privacy.verify_status,
                    "/privacy/consents": c.privacy.consents,
                    "/privacy/export": c.privacy.export_data,
                    "/privacy/export/get": lambda: c.privacy.get_export("00000000-0000-4000-8000-000000000000"),
                }
                if row["valid"]:
                    actions[row["path"]]()
                else:
                    with self.assertRaises(AipError) as caught:
                        actions[row["path"]]()
                    self.assertEqual((caught.exception.code, caught.exception.request_id), ("CLIENT.PROTOCOL_ERROR", "privacy-trace-1"))

    def test_native_utf8_request_length(self):
        for call in (
            lambda c: c.privacy.verify_start("contact_email", "한" * 85),
            lambda c: c.privacy.verify_confirm("contact_email", "a@example.com", "한" * 6),
            lambda c: c.privacy.consent_give("marketing", "한" * 11),
            lambda c: c.privacy.verify_start("contact_email\n", "a@example.com"),
        ):
            server = FakeServer()
            c = connect("http://aip", "t1", FP, transport=server)
            with self.assertRaises(AipError) as caught:
                call(c)
            self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
            self.assertFalse(any(path.startswith(("/privacy", "/verify")) for path, _, _ in server.calls))


    def test_mutation_receipt_matches_request_without_retry(self):
        with open(os.path.join(os.path.dirname(__file__), "fixtures", "privacy-mutation-receipt-parity.json"), encoding="utf-8") as stream:
            rows = json.load(stream)
        for row in rows:
            with self.subTest(row=row):
                c, server = self.client(row["path"], reply(requestId="privacy-trace-2", **row["reply"]))
                b = row["body"]
                if row["path"] == "/verify/confirm":
                    invoke = lambda: c.privacy.verify_confirm(b["purpose"], "a@example.com", "123456")
                    expected = {**b, "target": "a@example.com", "code": "123456"}
                else:
                    action = c.privacy.consent_give if b["action"] == "give" else c.privacy.consent_withdraw
                    invoke = lambda: action(b["purpose"], b["version"])
                    expected = b
                if row["valid"]:
                    invoke()
                else:
                    with self.assertRaises(AipError) as caught:
                        invoke()
                    self.assertEqual((caught.exception.code, caught.exception.request_id), ("CLIENT.PROTOCOL_ERROR", "privacy-trace-2"))
                self.assertEqual([(path, body) for path, _, body in server.calls if path == row["path"]], [(row["path"], expected)])


if __name__ == "__main__":
    unittest.main()
