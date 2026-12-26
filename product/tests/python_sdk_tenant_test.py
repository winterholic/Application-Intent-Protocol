"""SEC-02: the Python caller SDK names the active tenant only on the data routes (injected transport, no network)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
sys.path.insert(0, os.path.dirname(__file__))

from aip_sdk import AipError, connect  # noqa: E402
from python_sdk_test import FP, FakeServer  # noqa: E402

REQUEST = {"apply": "Event.mark", "target": {"ids": ["11"]}}


class PythonSdkTenantTest(unittest.TestCase):
    def test_the_tenant_header_goes_only_to_the_data_routes(self):
        server = FakeServer()
        server.script("/apply", {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"]})
        server.script("/read", {"ok": True, "rows": [], "deps": [], "maxAgeMs": 0, "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server, tenant=7)
        client.apply(REQUEST, key="k-1")
        client.read({"read": "Event", "select": ["id"]})
        seen = {path: headers.get("x-aip-tenant") for path, headers, _ in server.calls}
        self.assertEqual(seen["/apply"], "7")
        self.assertEqual(seen["/read"], "7")
        self.assertIsNone(seen.get("/session"), "the session route does not carry a tenant")

    def test_no_header_without_the_option(self):
        server = FakeServer()
        server.script("/apply", {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"]})
        connect("http://aip", "t1", FP, transport=server).apply(REQUEST, key="k-2")
        self.assertTrue(all("x-aip-tenant" not in headers for _, headers, _ in server.calls))

    def test_a_malformed_tenant_is_refused_before_any_request(self):
        for bad in ("", "0", "01", "-1", "1;DROP", "x", "1" * 20, 0, -3, True, 1.5, b"1", "0B8F0C1E-2D3A-4B5C-8D9E-0123456789AB"):
            with self.subTest(tenant=bad):
                server = FakeServer()
                with self.assertRaises(AipError) as caught:
                    connect("http://aip", "t1", FP, transport=server, tenant=bad)
                self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
                self.assertEqual(server.calls, [])

    def test_a_uuid_tenant_is_accepted(self):
        server = FakeServer()
        server.script("/read", {"ok": True, "rows": [], "deps": [], "maxAgeMs": 0, "contractFingerprint": FP})
        connect("http://aip", "t1", FP, transport=server, tenant="0b8f0c1e-2d3a-4b5c-8d9e-0123456789ab").read({"read": "Event", "select": ["id"]})
        self.assertEqual(dict((p, h.get("x-aip-tenant")) for p, h, _ in server.calls)["/read"], "0b8f0c1e-2d3a-4b5c-8d9e-0123456789ab")


if __name__ == "__main__":
    unittest.main()
