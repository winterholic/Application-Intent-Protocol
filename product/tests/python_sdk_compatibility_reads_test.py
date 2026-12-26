"""Explicit compatibility read-only handshake; synthetic transport, no live server."""
import json
import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), "..", "python"))
from aip_sdk import AipError, WriteUnsettled, connect, connect_compatibility_reads

OLD, NEW, DIGEST, WIRE = "a" * 64, "b" * 64, "c" * 64, "decimal-string-v13"
VERSION = "aip-operation-compatibility/1"
DESC = {"lifetime": "sync", "effect": "none", "deadlineMs": 2000,
        "dependencies": {"worker": [], "authorization": ["database", "principal", "deployment"]},
        "input": {"text": {"type": "Text", "nullable": False}},
        "output": {"length": {"type": "Int", "nullable": False}}}
LOCAL = {"existing": DESC, "unlisted": DESC, "job": {**DESC, "lifetime": "durable"}}


def match(selected=OLD, peer=NEW):
    return {"ok": True, "contractFingerprint": selected, "idWire": WIRE,
            "compatibility": {"version": VERSION, "serverFingerprint": peer, "serverFactsDigest": DIGEST}}


class Queue:
    def __init__(self, *replies):
        self.replies = list(replies)
        self.calls = []

    def __call__(self, url, headers, body, timeout):
        path = url.removeprefix("http://aip")
        self.calls.append((path, dict(headers), json.loads(body)))
        if path == "/session":
            return json.dumps({"ok": True, "principal": {"actorId": "1"}, "remainingMs": 1000}).encode()
        value = self.replies.pop(0)
        if isinstance(value, Exception):
            raise value
        return json.dumps(value).encode()


def client(transport, selected=OLD, peer=NEW, allowed=None):
    return connect_compatibility_reads("http://aip", "token", selected, WIRE, LOCAL,
                                       server_fingerprint=peer, server_facts_digest=DIGEST,
                                       allowed_operations=["existing"] if allowed is None else allowed, transport=transport)


class CompatibilityReadsTest(unittest.TestCase):
    def test_compatibility_client_inherits_bounded_timeout(self):
        from threading import TIMEOUT_MAX
        calls = []
        def transport(url, headers, body, timeout):
            calls.append(timeout)
            return json.dumps({**match(), "operations": {"existing": DESC}}).encode()
        def open_client(**options):
            return connect_compatibility_reads(
                "http://aip", "token", OLD, WIRE, LOCAL,
                server_fingerprint=NEW, server_facts_digest=DIGEST,
                allowed_operations=["existing"], transport=transport, **options)
        for bad in (None, False, 0, -1, float("nan"), float("inf"), 1e100, TIMEOUT_MAX + 1):
            with self.subTest(bad=bad):
                with self.assertRaises(AipError) as failure:
                    open_client(timeout=bad)
                self.assertEqual(failure.exception.code, "WIRE.BAD_VALUE")
                self.assertEqual(calls, [])
        for options, expected in (({}, 30.0), ({"timeout": 1}, 1), ({"timeout": 0.25}, 0.25)):
            with self.subTest(options=options):
                calls.clear()
                open_client(**options).discover()
                self.assertEqual(calls, [expected])

    def test_explicit_both_directions_no_write_api(self):
        for selected, peer in [(OLD, NEW), (NEW, OLD)]:
            m = match(selected, peer)
            queue = Queue({**m, "operations": {"existing": DESC}}, {**m, "output": {"length": 3}})
            c = client(queue, selected, peer)
            for absent in ["apply", "status", "pending", "retry_pending", "replace_session", "jobs", "files"]:
                self.assertFalse(hasattr(c, absent))
            self.assertEqual(c.operation("existing", {"text": "abc"}), {"length": 3})
            self.assertEqual([(path, body) for path, _, body in queue.calls],
                             [("/capabilities", {"compatibility": VERSION}), ("/operation", {"operation": "existing", "input": {"text": "abc"}})])
            for _, headers, _ in queue.calls:
                self.assertEqual(headers["x-aip-contract"], selected)
                self.assertEqual(headers["authorization"], "Bearer token")

    def test_old_or_wrong_catalog_never_dispatches(self):
        m = match()
        for bad in [
            {"ok": False, "code": "WIRE.BAD_REQUEST"}, {"ok": True, "contractFingerprint": OLD, "idWire": WIRE, "operations": {"existing": DESC}},
            {**m, "contractFingerprint": NEW, "operations": {"existing": DESC}}, {**m, "idWire": "safe-number-v13", "operations": {"existing": DESC}},
            {**m, "compatibility": {**m["compatibility"], "serverFingerprint": OLD}, "operations": {"existing": DESC}},
            {**m, "compatibility": {**m["compatibility"], "serverFactsDigest": OLD}, "operations": {"existing": DESC}},
            {**m, "compatibility": {**m["compatibility"], "version": "unknown"}, "operations": {"existing": DESC}},
            {**m, "operations": {"existing": {**DESC, "output": {"length": {"type": "Text", "nullable": False}}}}},
            {**m, "operations": {"existing": {**DESC, "lifetime": "durable"}}},
            {**m, "operations": {"existing": DESC, "unlisted": DESC}}, {**m, "operations": {}}, {**m, "operations": []},
        ]:
            queue = Queue(bad)
            with self.assertRaises(AipError):
                client(queue).operation("existing", {"text": "abc"})
            self.assertEqual([path for path, _, _ in queue.calls], ["/capabilities"])

    def test_local_refusals(self):
        queue = Queue()
        c = client(queue)
        for name in ["unlisted", "job", "unknown"]:
            with self.assertRaises(AipError) as exc:
                c.operation(name, {"text": "abc"})
            self.assertEqual(exc.exception.code, "WIRE.NOT_EXPOSED")
        for bad in [{"text": 7}, {}, {"text": "abc", "extra": True}]:
            with self.assertRaises(AipError) as exc:
                c.operation("existing", bad)
            self.assertEqual(exc.exception.code, "WIRE.BAD_VALUE")
        for args in [(OLD, NEW, ["job"]), (OLD, NEW, ["existing", "existing"]), (OLD, OLD, ["existing"]), (OLD, "forged", ["existing"])]:
            with self.assertRaises(AipError):
                client(queue, *args)
        self.assertEqual(queue.calls, [])

    def test_rediscovery_stale_and_operation_success_identity_output(self):
        m = match()
        catalog = {**m, "operations": {"existing": DESC}}
        stale = {**m, "compatibility": {**m["compatibility"], "serverFactsDigest": OLD}}
        queue = Queue(catalog, stale)
        c = client(queue)
        c.discover()
        with self.assertRaises(AipError) as exc:
            c.operation("existing", {"text": "a"})
        self.assertEqual(exc.exception.code, "WIRE.CONTRACT_MISMATCH")
        self.assertEqual([path for path, _, _ in queue.calls], ["/capabilities", "/capabilities"])
        for reply in [{**stale, "output": {"length": 1}}, {**m, "output": {"length": "bad"}},
                      {"ok": False, "code": "WIRE.UNAUTHENTICATED"}, {"ok": False, "code": "WIRE.DEPLOYMENT_CHANGED"}]:
            queue = Queue(catalog, reply)
            with self.assertRaises(AipError):
                client(queue).operation("existing", {"text": "a"})
            self.assertEqual([path for path, _, _ in queue.calls], ["/capabilities", "/operation"])

    def test_real_http_error_with_success_envelope_is_refused(self):
        import http.server
        import threading
        payload = json.dumps({**match(), "operations": {"existing": DESC}}).encode()
        class Handler(http.server.BaseHTTPRequestHandler):
            def do_POST(self):
                self.rfile.read(int(self.headers["content-length"]))
                self.send_response(403)
                self.send_header("content-type", "application/json")
                self.send_header("content-length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
            def log_message(self, *_args):
                pass
        server = http.server.HTTPServer(("127.0.0.1", 0), Handler)
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            c = connect_compatibility_reads(f"http://127.0.0.1:{server.server_port}", "token", OLD, WIRE, LOCAL,
                                            server_fingerprint=NEW, server_facts_digest=DIGEST, allowed_operations=["existing"])
            with self.assertRaises(AipError) as exc:
                c.discover()
            self.assertEqual(exc.exception.code, "CLIENT.PROTOCOL_ERROR")
        finally:
            server.shutdown()
            worker.join()
            server.server_close()

    def test_default_discovery_stays_strict_and_pending_key_body_stays_pinned(self):
        queue = Queue(OSError("lost write"), {"ok": True, "contractFingerprint": NEW, "operations": {}}, OSError("lost write"))
        original = connect("http://aip", "token", OLD, transport=queue)
        with self.assertRaises(WriteUnsettled):
            original.apply({"apply": "Item.change", "target": {"ids": ["1"]}}, key="original", retries=0)
        m = match()
        other = Queue({**m, "operations": {"existing": DESC}}, {**m, "output": {"length": 1}})
        client(other).operation("existing", {"text": "a"})
        self.assertEqual(original.pending(), ["original"])
        with self.assertRaises(AipError) as exc:
            original.discover()
        self.assertEqual(exc.exception.code, "WIRE.CONTRACT_MISMATCH")
        discovery = [call for call in queue.calls if call[0] == "/capabilities"][0]
        self.assertNotIn("x-aip-contract", discovery[1])
        original.retry_pending()
        self.assertEqual(original.pending(), ["original"])
        writes = [call for call in queue.calls if call[0] == "/apply"]
        self.assertEqual(writes[0], writes[-1])


if __name__ == "__main__":
    unittest.main()
