"""SEC-13 / SEC-14: the Python caller SDK privacy methods validate locally and verify the managed-reply contract (injected transport)."""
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
        server.script("/privacy/consent", reply(given=True))
        server.script("/privacy/consent", reply(given=False))
        client.privacy.consent_give("marketing", "v1")
        client.privacy.consent_withdraw("marketing", "v1")
        server.script("/privacy/erase", reply(complete=False, request={"id": 1, "state": "FAILED", "targets": []}))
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


if __name__ == "__main__":
    unittest.main()
