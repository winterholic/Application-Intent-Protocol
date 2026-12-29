"""Generated Python write-extension receipts retain their output contract until definitive settlement."""
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "product" / "python"))
from aip_sdk import AipError, WriteUnsettled, connect  # noqa: E402

DEFINITION = ROOT / "product/tests/fixtures/generated-typed-write-receipts/app.aip"
KEY = "typed-confirm-stable"


def load_binding(directory, wire):
    aip = os.environ.get("AIP_BIN") or str(ROOT / "target/debug/aip")
    command = [aip] if Path(aip).exists() else ["cargo", "run", "-q", "-p", "aip-cli", "--bin", "aip", "--"]
    out = Path(directory) / f"binding_{wire}.py"
    result = subprocess.run([*command, "service", "gen", str(DEFINITION), "--lang", "python",
                             "--wire", wire, "--out", str(out)], cwd=ROOT, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    spec = importlib.util.spec_from_file_location(out.stem, out)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Peer:
    def __init__(self, fp):
        self.fp = fp
        self.queue = []
        self.calls = []
        outer = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                outer.calls.append((self.path, body, self.headers.get("Authorization")))
                if self.path == "/session":
                    response = {"ok": True, "principal": {"actorId": "1"}, "remainingMs": 60000}
                    request_id = "trace-session"
                elif outer.queue:
                    route, response, request_id = outer.queue.pop(0)
                    if route != self.path:
                        self.send_error(400)
                        return
                else:
                    self.send_error(404)
                    return
                payload = json.dumps(response).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.send_header("x-request-id", request_id)
                self.end_headers()
                self.wfile.write(payload)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.thread = Thread(target=self.server.serve_forever, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *args):
        self.server.shutdown()
        self.thread.join(5)
        self.server.server_close()

    def client(self):
        return connect(f"http://127.0.0.1:{self.server.server_port}", "fixture", self.fp, timeout=5)

    def receipt(self, output, **extra):
        return {"ok": True, "contractFingerprint": self.fp, "output": output, "tags": [], **extra}

    def script(self, route, *responses):
        self.queue.extend((route, response, f"trace-receipt-{i+1}") for i,response in enumerate(responses))

    def requests(self, route):
        return [body for path,body,_ in self.calls if path == route]


class GeneratedTypedWriteReceiptTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.decimal = load_binding(cls.directory.name, "decimal")
        cls.safe = load_binding(cls.directory.name, "safe")

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def identities(self, binding):
        return (7, "7") if binding.ID_WIRE == "safe-number-v13" else ("7", 7)

    def test_generated_write_contract_survives_status_retry_and_session_renewal(self):
        for binding in (self.decimal, self.safe):
            with self.subTest(wire=binding.ID_WIRE), Peer(binding.CONTRACT_FINGERPRINT) as peer:
                identity, wrong_wire = self.identities(binding)
                output = {"id": identity, "count": 1, "note": None}
                values = {"id": identity}
                request = {"extension": "Parcel.confirmOne", "input": values}
                body = {"request": request, "key": KEY}
                client = peer.client()
                write = binding.write_parcel_confirm_one
                # A success with the wrong Id wire, scalar type or missing nullable key
                # is not a definitive write result despite carrying an object.
                peer.script("/apply",
                            peer.receipt({**output, "id": wrong_wire}, retry="check-first"),
                            peer.receipt({**output, "count": "3"}, retry="check-first"),
                            peer.receipt({"id": identity, "count": 1}, retry="check-first"))
                with self.assertRaises(WriteUnsettled) as unsettled:
                    write(client, values, key=KEY)
                self.assertEqual((unsettled.exception.key, unsettled.exception.request), (KEY, request))
                self.assertEqual((unsettled.exception.request_id, unsettled.exception.retry),
                                 ("trace-receipt-3", "check-first"))
                self.assertEqual(client.pending(), [KEY])
                self.assertEqual(peer.requests("/apply"), [body] * 3)
                self.assertEqual(peer.queue, [])

                # An observational status may report an invalid shape, legacy
                # missing fingerprint, or same-shaped wrong contract identity.
                bads = [
                    peer.receipt({**output, "extra": True}, retry="check-first"),
                    {k:v for k,v in peer.receipt(output, retry="check-first").items() if k != "contractFingerprint"},
                    peer.receipt(output, contractFingerprint="b" * 64, retry="check-first"),
                    peer.receipt(output, contractFingerprint="c" * 64, retry="check-first"),
                ]
                for bad in bads:
                    peer.script("/status", bad)
                    with self.assertRaises(AipError) as caught:
                        client.status(request, KEY)
                    self.assertEqual((caught.exception.code, caught.exception.request_id, caught.exception.retry),
                                     ("CLIENT.PROTOCOL_ERROR", "trace-receipt-1", "check-first"))
                    self.assertEqual(client.pending(), [KEY])
                peer.script("/status", peer.receipt(output, replayed=True))
                self.assertEqual(client.status(request, KEY)["output"], output)
                self.assertEqual(client.pending(), [KEY])
                self.assertEqual(peer.requests("/status"), [body] * 5)
                self.assertEqual(peer.requests("/apply"), [body] * 3)

                # A different request cannot take over an unsettled key.
                other_id = 8 if type(identity) is int else "8"
                self.assertEqual(client.write_extension("Parcel.confirmOne", {"id":other_id}, key=KEY),
                                 {"ok":False,"code":"WIRE.IDEMPOTENCY_MISMATCH"})
                self.assertEqual(peer.requests("/apply"), [body] * 3)
                # Raw retry and the same-principal renewal must retain the typed
                # expectation, not fall back to dynamic dictionary validation.
                peer.script("/apply", peer.receipt({**output, "count": "private"}))
                self.assertEqual(client.retry_pending(), [])
                self.assertEqual(client.pending(), [KEY])
                peer.script("/apply", peer.receipt({**output, "id": wrong_wire}))
                self.assertEqual(client.replace_session("renewed"), [])
                self.assertEqual(client.pending(), [KEY])
                peer.script("/apply", peer.receipt(output, replayed=True))
                recovered = client.retry_pending()
                self.assertEqual(len(recovered), 1)
                self.assertEqual((recovered[0]["key"], recovered[0]["output"], recovered[0]["recovered"], recovered[0]["replayed"]),
                                 (KEY, output, True, True))
                self.assertEqual(client.pending(), [])
                self.assertEqual(peer.requests("/apply"), [body] * 6)
                self.assertEqual([auth for path,_,auth in peer.calls if path == "/apply"][-2:],
                                 ["Bearer renewed", "Bearer renewed"])
                self.assertEqual(peer.queue, [])

    def test_generated_write_recovers_same_key_and_keeps_raw_compatibility(self):
        for binding in (self.decimal, self.safe):
            with self.subTest(wire=binding.ID_WIRE), Peer(binding.CONTRACT_FINGERPRINT) as peer:
                identity, wrong_wire = self.identities(binding)
                output = {"id": identity, "count": 1, "note": None}
                values = {"id": identity}
                body = {"request":{"extension":"Parcel.confirmOne","input":values},"key":KEY}
                write = binding.write_parcel_confirm_one
                client = peer.client()
                # Same-shaped wrong/missing fingerprint must not be accepted
                # as this generated binding's successful write.
                peer.script("/apply",
                            {k:v for k,v in peer.receipt(output).items() if k != "contractFingerprint"},
                            peer.receipt(output, contractFingerprint="b"*64),
                            peer.receipt(output, replayed=True))
                reply = write(client, values, key=KEY)
                self.assertEqual((reply["output"], reply.get("recovered"), reply["replayed"]), (output, True, True))
                self.assertEqual(peer.requests("/apply"), [body] * 3)
                self.assertEqual(client.pending(), [])

                # A standalone raw dynamic call retains the historical shape-only API.
                raw = {"ok": True, "output": {"untyped": 7}, "tags": []}
                peer.script("/apply", raw)
                dynamic = client.write_extension("Parcel.confirmOne", values, key="dynamic-key")
                self.assertEqual(dynamic, raw)
                self.assertEqual(client.pending(), [])

                # The controlled peer records no commit, so discarding this
                # deliberately unsettled fixture key is safe for this test.
                bad = peer.receipt({**output,"id":wrong_wire})
                peer.script("/apply", bad,bad,bad)
                with self.assertRaises(WriteUnsettled):
                    write(client,values,key="discard-fixture")
                self.assertTrue(client.discard_pending("discard-fixture"))
                self.assertEqual(client.pending(), [])
                peer.script("/apply",raw)
                self.assertEqual(client.write_extension("Parcel.confirmOne",values,key="discard-fixture"),raw)
                self.assertEqual(client.pending(), [])
                # Definite business refusal still settles normally, it is not a typed success.
                refusal = {"ok":False,"code":"WIRE.EXTENSION_REJECTED","appCode":"ALREADY_READY","msg":"already ready","retry":"never"}
                peer.script("/apply",refusal)
                rejected = write(client,values,key="business-refusal")
                self.assertEqual((rejected["code"],rejected["appCode"],rejected["msg"]),
                                 ("WIRE.EXTENSION_REJECTED","ALREADY_READY","already ready"))
                self.assertEqual(client.pending(), [])
                self.assertEqual(peer.queue, [])


if __name__ == "__main__":
    unittest.main()
