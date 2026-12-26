"""SEC-07: the Python caller SDK names the delegation subject only on the routes that honor it (injected transport, no network)."""
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
sys.path.insert(0, os.path.dirname(__file__))

from aip_sdk import AipError, connect  # noqa: E402
from python_sdk_test import FP, FakeServer  # noqa: E402

REQUEST = {"apply": "Event.mark", "target": {"ids": ["11"]}}


class PythonSdkOnBehalfOfTest(unittest.TestCase):
    def test_the_subject_header_goes_only_to_the_routes_that_honor_it(self):
        server = FakeServer()
        server.script("/apply", {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"]})
        server.script("/read", {"ok": True, "rows": [], "deps": [], "maxAgeMs": 0, "contractFingerprint": FP})
        client = connect("http://aip", "t1", FP, transport=server, on_behalf_of="42-abc")
        client.apply(REQUEST, key="k-1")
        client.read({"read": "Event", "select": ["id"]})
        seen = {path: headers.get("x-aip-on-behalf-of") for path, headers, _ in server.calls}
        self.assertEqual(seen["/apply"], "42-abc")
        self.assertEqual(seen["/read"], "42-abc")
        self.assertIsNone(seen["/session"], "the session route does not take a delegation")

    def test_no_header_without_the_option(self):
        server = FakeServer()
        server.script("/apply", {"ok": True, "changed": ["11"], "unchanged": [], "tags": ["Event"]})
        connect("http://aip", "t1", FP, transport=server).apply(REQUEST, key="k-2")
        self.assertTrue(all("x-aip-on-behalf-of" not in headers for _, headers, _ in server.calls))

    def test_a_malformed_subject_is_refused_before_any_request(self):
        for bad in ("", "a b", "x;DROP", "../1", "é", "1" * 65, 7, b"1"):
            with self.subTest(subject=bad):
                server = FakeServer()
                with self.assertRaises(AipError) as caught:
                    connect("http://aip", "t1", FP, transport=server, on_behalf_of=bad)
                self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
                self.assertEqual(server.calls, [])


if __name__ == "__main__":
    unittest.main()
