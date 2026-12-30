from copy import deepcopy
from hashlib import sha256
from pathlib import Path
import tempfile
import unittest

from transport_receipt import ProbePlan, is_local_http, verify_owned_sources


class LocalTransportReceiptTest(unittest.TestCase):
    def setUp(self):
        self.plan = ProbePlan("abcde" * 8, "http://127.0.0.1:42001",
                              "http://localhost:42002", "schema-required")
        self.receipt = {
            "revision": "abcde" * 8,
            "kind": "local-partial-observation",
            "transport": "polling",
            "origin": "http://localhost:42002",
            "established": True,
            "closed": True,
            "response": {"outcome": "rejected", "code": "schema-required"},
            "payload_sent": False,
            "writes_expected": False,
            "implementation_verified": False,
            "heavy_processing": "not-run",
            "complete": False,
        }

    def test_narrow_observation_matches_independent_plan(self):
        self.assertEqual(self.plan.validate_receipt(self.receipt), [])
        self.plan.authorize_address(self.plan.endpoint, self.plan.origin)

    def test_wrong_provenance_observation_and_scope_are_refused(self):
        variations = [
            ("revision", "f" * 40), ("kind", "full-service"),
            ("transport", "websocket"), ("origin", "http://localhost:42003"),
            ("established", False), ("closed", False),
            ("response", {"outcome": "accepted", "code": "unexpected"}),
            ("payload_sent", True), ("writes_expected", True),
            ("implementation_verified", True), ("heavy_processing", "complete"),
            ("complete", True),
        ]
        for key, value in variations:
            with self.subTest(field=key):
                changed = deepcopy(self.receipt)
                changed[key] = value
                self.assertTrue(self.plan.validate_receipt(changed))

    def test_unexpected_sensitive_field_never_echoed(self):
        changed = deepcopy(self.receipt)
        changed["unapproved"] = "private-fixture-value"
        errors = self.plan.validate_receipt(changed)
        self.assertTrue(errors)
        self.assertNotIn("private-fixture-value", repr(errors))
        changed = deepcopy(self.receipt)
        changed["response"]["unapproved"] = "private-fixture-value"
        errors = self.plan.validate_receipt(changed)
        self.assertTrue(errors)
        self.assertNotIn("private-fixture-value", repr(errors))

    def test_local_address_guard_rejects_nonlocal_and_other_origin(self):
        for endpoint, origin in [
            ("https://example.invalid", self.plan.origin),
            (self.plan.endpoint, "http://gateway.invalid:42002"),
            ("http://127.0.0.1:42009", self.plan.origin),
            (self.plan.endpoint, "http://localhost:42009"),
        ]:
            with self.subTest(addresses=(endpoint, origin)), self.assertRaises(ValueError):
                self.plan.authorize_address(endpoint, origin)
        with self.assertRaises(ValueError):
            ProbePlan("abcde" * 8, "https://example.invalid", self.plan.origin, "schema-required")

    def test_addresses_are_unambiguous_and_have_no_embedded_secrets(self):
        for address in ("http://127.0.0.1", "http://127.0.0.1:42001/path",
                        "http://127.0.0.1:42001?x=y",
                        "http://placeholder@127.0.0.1:42001",
                        "https://localhost:42001", "http://127.0.0.1:99999",
                        "http://example.invalid:42001"):
            self.assertFalse(is_local_http(address), address)
        self.assertTrue(is_local_http("http://127.0.0.1:42001"))
        self.assertTrue(is_local_http("http://[::1]:42001"))

    def test_strict_shapes_and_boolean_types(self):
        for receipt in (None, [], {}, {"revision": "abcde" * 8}):
            self.assertTrue(self.plan.validate_receipt(receipt))
        changed = deepcopy(self.receipt)
        changed["established"] = 1
        self.assertTrue(self.plan.validate_receipt(changed))

    def test_owned_source_hashes_are_independent_and_local(self):
        with tempfile.TemporaryDirectory() as folder:
            base = Path(folder)
            source = base / "fixture.py"
            source.write_bytes(b"# local fixture\r\n")
            expected = {"fixture.py": sha256(b"# local fixture\n").hexdigest()}
            self.assertTrue(verify_owned_sources(base, expected))
            source.write_bytes(b"# modified\n")
            self.assertFalse(verify_owned_sources(base, expected))
            source.write_bytes(b"# local fixture\n")
            (base / ".env").touch()
            self.assertFalse(verify_owned_sources(base, expected))
            (base / ".env").unlink()
            alias = base / "alias.py"
            alias.symlink_to(source)
            self.assertFalse(verify_owned_sources(base, {"alias.py": expected["fixture.py"]}))
            self.assertFalse(verify_owned_sources(base, {"../fixture.py": expected["fixture.py"]}))
            self.assertFalse(verify_owned_sources(base, {}))
