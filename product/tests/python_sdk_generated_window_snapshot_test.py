"""Actual local HTTP proof that generated window response validation uses the sent selection."""
import ast
import json
import sys
import types
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "product/python"))
from aip_sdk import AipError, connect  # noqa: E402


class Peer:
    def __init__(self, fingerprint, rows, mutate=None, route="/read"):
        self.fingerprint = fingerprint
        self.rows = rows
        self.mutate = mutate
        self.route = route
        self.calls = []
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                outer.calls.append((self.path, body, self.headers.get("Authorization")))
                if self.path == outer.route and outer.mutate is not None:
                    outer.mutate()
                if self.path == "/session":
                    response = {"ok": True, "principal": {"actorId": "1"}, "remainingMs": 60000}
                elif self.path == "/read":
                    response = {"ok": True, "contractFingerprint": outer.fingerprint, "rows": outer.rows}
                else:
                    self.send_error(404)
                    return
                payload = json.dumps(response).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = Thread(target=self.server.serve_forever, args=(0.01,), daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *args):
        self.server.shutdown()
        self.thread.join(5)
        self.server.server_close()

    def client(self):
        return connect(f"http://127.0.0.1:{self.server.server_port}", "fixture", self.fingerprint, timeout=5)


def load(source):
    ast.parse(source, feature_version=(3, 9))
    scope = {}
    exec(source, scope)
    return types.SimpleNamespace(**scope)


class WindowSnapshotTest(unittest.TestCase):
    bindings = []

    def options(self, binding, temporal):
        identity = 7 if binding.ID_WIRE == "safe-number-v13" else "7"
        fields = ["id", "observed", "checked"] if temporal else ["id", "market"]
        row = {"id": identity, "top": 1}
        if temporal:
            # Existing persisted PostgreSQL Time read domain, not operation Time.
            row.update(observed="10000-01-01T13:59:59+00:00", checked="0001-12-31T10:00:00+00:00 BC")
        else:
            row["market"] = "A"
        opts = {"window": ["top"], "select": fields, "partition": {"market": "A"}, "rank_at_most": {"top": 2}, "limit": 3}
        expected = {"read": "Trade", "window": ["top"], "select": list(fields), "partition": {"market": "A"}, "rankAtMost": {"top": 2}, "limit": 3}
        def mutate():
            opts["window"][:] = ["run"]
            opts["select"][:] = ["symbol"]
            opts["partition"].clear()
            opts["partition"]["symbol"] = "s1"
            opts["rank_at_most"].clear()
            opts["rank_at_most"]["run"] = 1
        return opts, expected, row, mutate

    def assert_wire(self, peer, expected):
        self.assertEqual([route for route, _, _ in peer.calls], ["/session", "/read"])
        self.assertEqual(peer.calls[-1][1], {"query": expected})
        self.assertTrue(all(token == "Bearer fixture" for _, _, token in peer.calls))

    def test_valid_original_selection_survives_caller_mutation(self):
        for binding, temporal in self.bindings:
            for route in ("/session", "/read"):
                with self.subTest(wire=binding.ID_WIRE, temporal=temporal, route=route):
                    opts, expected, row, mutate = self.options(binding, temporal)
                    with Peer(binding.CONTRACT_FINGERPRINT, [row], mutate, route) as peer:
                        result = binding.window_trade(peer.client(), **opts)
                        self.assertEqual(result, [row])
                        self.assert_wire(peer, expected)
                    self.assertEqual(opts["window"], ["run"])
                    self.assertEqual(opts["select"], ["symbol"])

    def test_mutated_selection_reply_cannot_replace_original_wire_contract(self):
        for binding, temporal in self.bindings:
            with self.subTest(wire=binding.ID_WIRE, temporal=temporal):
                opts, expected, _, mutate = self.options(binding, temporal)
                with Peer(binding.CONTRACT_FINGERPRINT, [{"symbol": "s1", "run": "99"}], mutate) as peer:
                    with self.assertRaises(AipError) as caught:
                        binding.window_trade(peer.client(), **opts)
                    self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
                    self.assert_wire(peer, expected)

    def test_invalid_native_window_selection_fails_before_auth_or_read(self):
        for binding, temporal in self.bindings:
            for options in ({"window": [["top"]]}, {"window": ["top"], "select": [["id"]]},
                            {"window": ["top", "top"]}, {"window": ["top"], "select": ["id", "id"]},
                            {"window": ["run"], "rank_at_most": {"run": 1}},
                            {"window": ["top"], "partition": {"symbol": "s1"}}):
                with self.subTest(wire=binding.ID_WIRE, temporal=temporal, options=options), Peer(binding.CONTRACT_FINGERPRINT, []) as peer:
                    with self.assertRaises(AipError) as caught:
                        binding.window_trade(peer.client(), **options)
                    self.assertEqual(caught.exception.code, "WIRE.BAD_VALUE")
                    self.assertEqual(peer.calls, [])


def run_native(payload):
    WindowSnapshotTest.bindings = [(load(item["source"]), item["temporal"]) for item in payload]
    suite = unittest.defaultTestLoader.loadTestsFromTestCase(WindowSnapshotTest)
    return unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful()


if __name__ == "__main__":
    sys.exit(not run_native(json.load(sys.stdin)))
