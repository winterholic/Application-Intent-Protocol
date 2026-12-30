"""DX-01 / DX-02: Client.declarations() sends exactly the opt-in projection and refuses any reply that is not that contract."""
import copy
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
sys.path.insert(0, os.path.dirname(__file__))

from aip_sdk import AipError, DECLARATIONS_VERSION, connect, validate_declarations  # noqa: E402
from python_sdk_test import FP, FakeServer  # noqa: E402


def good(**extra):
    reply = {
        "ok": True, "contractFingerprint": FP, "idWire": "decimal-string-v13",
        "declarations": {
            "version": DECLARATIONS_VERSION, "scope": "declared-public", "authorization": "checked-on-call",
            "idWire": "decimal-string-v13", "resources": {"Folder": {"read": {"root": True, "fields": {}, "traverse": {}, "maxRows": 10, "filter": [], "sort": [], "budget": {}}}},
            "operations": {"ask": {"lifetime": "stream", "effect": "none", "deadlineMs": 1000, "dependencies": {"worker": [], "authorization": []}, "input": {}, "output": {},
                                   "chunk": {}, "maxChunks": 4, "maxBytes": 1000}},
            "featuresInUse": {"expose.read": ["Folder"]}, "featureCatalog": "aip-feature-catalog/1",
        },
    }
    reply.update(extra)
    return reply


class PythonSdkDeclarationsTest(unittest.TestCase):
    def test_sends_exactly_the_projection_and_returns_a_validated_copy(self):
        server = FakeServer()
        for _ in range(2):
            server.script("/capabilities", good(runtime={"version": "aip-runtime-features/1", "configured": {"operation.stream": False}}))
        client = connect("http://aip", "t1", FP, transport=server)
        result = client.declarations()
        bodies = [body for path, _, body in server.calls if path == "/capabilities"]
        self.assertEqual(bodies, [{"projection": DECLARATIONS_VERSION}])
        self.assertEqual(result["declarations"]["operations"]["ask"]["lifetime"], "stream")
        self.assertIs(result["runtime"]["configured"]["operation.stream"], False)
        result["declarations"]["resources"]["Folder"]["read"]["root"] = False
        self.assertIs(client.declarations()["declarations"]["resources"]["Folder"]["read"]["root"], True, "callers get a copy")

    def test_pinned_fingerprint_missing_projection_and_malformed_shapes_are_refused(self):
        server = FakeServer()
        server.script("/capabilities", good(contractFingerprint="d" * 64))
        with self.assertRaises(AipError) as caught:
            connect("http://aip", "t1", FP, transport=server).declarations()
        self.assertEqual(caught.exception.code, "WIRE.CONTRACT_MISMATCH")
        server = FakeServer()
        server.script("/capabilities", {"ok": True, "contractFingerprint": FP, "idWire": "decimal-string-v13", "operations": {}})
        with self.assertRaises(AipError) as caught:
            connect("http://aip", "t1", FP, transport=server).declarations()
        self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
        server = FakeServer()
        server.script("/capabilities", {"ok": False, "code": "WIRE.BAD_REQUEST", "msg": "x", "retry": "never"})
        with self.assertRaises(AipError) as caught:
            connect("http://aip", "t1", FP, transport=server).declarations()
        self.assertEqual(caught.exception.code, "WIRE.BAD_REQUEST")

        def mutate(path, value):
            reply = copy.deepcopy(good())
            target = reply
            for key in path[:-1]:
                target = target[key]
            target[path[-1]] = value
            return reply

        for broken in (
            mutate(("declarations", "version"), "aip-public-declarations/2"),
            mutate(("declarations", "scope"), "everything"),
            mutate(("declarations", "idWire"), "safe-number-v13"),
            mutate(("declarations", "resources"), []),
            mutate(("declarations", "operations"), {"a": {"lifetime": "forever", "input": {}, "output": {}}}),
            mutate(("declarations", "operations"), {"a": {"lifetime": "stream", "input": {}, "output": {}}}),
            mutate(("declarations", "featuresInUse"), {"x": "Folder"}),
            mutate(("runtime",), {"version": "other", "configured": {}}),
            mutate(("runtime",), {"version": "aip-runtime-features/1", "configured": {"a": 1}}),
            mutate(("contractFingerprint",), "nope"),
        ):
            with self.assertRaises(AipError) as caught:
                validate_declarations(broken)
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR", broken)

    def test_declarations_refuses_response_from_previous_session_generation(self):
        server = FakeServer()
        server.script("/capabilities", good(), good())
        client = None
        renewed = False

        def transport(url, headers, body, timeout):
            nonlocal renewed
            if url.endswith("/capabilities") and not renewed:
                renewed = True
                client.replace_session("t2")
            return server(url, headers, body, timeout)

        client = connect("http://aip", "t1", FP, transport=transport)
        client.session()
        with self.assertRaises(AipError) as caught:
            client.declarations()
        self.assertEqual(caught.exception.code, "CLIENT.SCOPE_CHANGED")
        self.assertEqual(client.declarations()["contractFingerprint"], FP)
        self.assertEqual([headers["authorization"] for path, headers, _ in server.calls if path == "/capabilities"],
                         ["Bearer t1", "Bearer t2"])


if __name__ == "__main__":
    unittest.main()
