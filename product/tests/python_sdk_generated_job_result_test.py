"""Generated durable job results must bind their exact operation, not just a compatible shape.

The native generator integration test exercises the same case without a separately built CLI.
"""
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
from aip_sdk import AipError, connect  # noqa: E402

DEFINITION = ROOT / "product/tests/fixtures/generated-job-results/app.aip"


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


class GeneratedJobResultTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.decimal = load_binding(cls.directory.name, "decimal")
        cls.safe = load_binding(cls.directory.name, "safe")

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def test_result_identity_is_bound_before_the_receipt_is_discarded(self):
        state = {}
        calls = []

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                calls.append((self.path, body))
                if self.path == "/session":
                    response = {"ok": True, "principal": {"actorId": "1"}, "remainingMs": 60000}
                elif self.path == "/capabilities":
                    response = {"ok": True, "contractFingerprint": state["fp"], "idWire": state["wire"]}
                    if state["known"]:
                        response["operations"] = state["operations"]
                elif self.path == "/jobs/result":
                    response = {"ok": True, "contractFingerprint": state["fp"], "retry": "check-first",
                                **state["receipt"]}
                else:
                    self.send_error(404)
                    return
                payload = json.dumps(response).encode()
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.send_header("x-request-id", "trace-job-result-1")
                self.end_headers()
                self.wfile.write(payload)

        with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as peer:
            thread = Thread(target=peer.serve_forever, daemon=True)
            thread.start()
            try:
                for binding in (self.decimal, self.safe):
                    wire = binding.ID_WIRE
                    owner = 7 if wire == "safe-number-v13" else "7"
                    fields = binding.OPERATION_OUTPUTS
                    self.assertEqual(fields["prepare"], fields["publish"])
                    self.assertEqual(fields["clearDraft"], {})
                    self.assertEqual(fields["archiveDraft"], {})
                    operations = {name: {"input": {}, "output": fields[name], "lifetime": "durable"} for name in fields}
                    output = {"count": 2, "note": None, "owner": owner}
                    good = {"id": "7b7fdf9f-1c9e-47aa-8515-4bd2f854c721", "operation": "prepare", "output": output}
                    empty = {"id": "7b7fdf9f-1c9e-47aa-8515-4bd2f854c721", "operation": "clearDraft", "output": {}}
                    prepare = binding.job_result_prepare
                    clear = binding.job_result_clear_draft
                    cases = (
                        ("same operation nullable value", prepare, good, True),
                        ("another job same output shape", prepare, {**good, "operation": "publish"}, False),
                        ("different id", prepare, {**good, "id": "7b7fdf9f-1c9e-47aa-8515-4bd2f854c722"}, False),
                        ("missing operation", prepare, {k:v for k,v in good.items() if k != "operation"}, False),
                        ("missing id", prepare, {k:v for k,v in good.items() if k != "id"}, False),
                        ("missing identity", prepare, {"output": output}, False),
                        ("missing output", prepare, {k:v for k,v in good.items() if k != "output"}, False),
                        ("invalid scalar", prepare, {**good, "output": {**output, "count": "private-value"}}, False),
                        ("missing nullable key", prepare, {**good, "output": {"count": 2, "owner": owner}}, False),
                        ("empty output", clear, empty, True),
                        ("different job with empty output", clear, {**empty, "operation": "archiveDraft"}, False),
                        ("wrong id with empty output", clear, {**empty, "id": "7b7fdf9f-1c9e-47aa-8515-4bd2f854c722"}, False),
                    )
                    for known in (True, False):
                        state.update(fp=binding.CONTRACT_FINGERPRINT, wire=wire, known=known, operations=operations)
                        for name, invoke, receipt, expected in cases:
                            with self.subTest(wire=wire, known_catalog=known, case=name):
                                state["receipt"] = receipt
                                calls.clear()
                                client = connect(f"http://127.0.0.1:{peer.server_port}", "fixture",
                                                 binding.CONTRACT_FINGERPRINT, timeout=5)
                                if expected:
                                    self.assertEqual(invoke(client, "7b7fdf9f-1c9e-47aa-8515-4bd2f854c721"), receipt["output"])
                                else:
                                    with self.assertRaises(AipError) as caught:
                                        invoke(client, "7b7fdf9f-1c9e-47aa-8515-4bd2f854c721")
                                    self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
                                    self.assertEqual(caught.exception.request_id, "trace-job-result-1")
                                    self.assertEqual(caught.exception.retry, "check-first")
                                    self.assertNotIn("private-value", str(caught.exception))
                                self.assertEqual(calls, [("/session", {}), ("/capabilities", {}),
                                                         ("/jobs/result", {"id": "7b7fdf9f-1c9e-47aa-8515-4bd2f854c721"})])

                    # The dynamic API is intentionally not operation-bound;
                    # its historical descriptor-less receipts remain valid.
                    for known, receipt in (
                            (True, {**good, "operation": "publish"}),
                            (False, {**good, "operation": "publish"}),
                            (False, {"output": output}),
                            (False, {"id": "7b7fdf9f-1c9e-47aa-8515-4bd2f854c721", "output": output}),
                            (False, {"operation": "prepare", "output": output})):
                        with self.subTest(wire=wire, dynamic=True, known_catalog=known, receipt=receipt):
                            state.update(known=known, receipt=receipt)
                            calls.clear()
                            client = connect(f"http://127.0.0.1:{peer.server_port}", "fixture",
                                             binding.CONTRACT_FINGERPRINT, timeout=5)
                            self.assertEqual(client.jobs.result("7b7fdf9f-1c9e-47aa-8515-4bd2f854c721"), output)
                            self.assertEqual(calls, [("/session", {}), ("/capabilities", {}),
                                                     ("/jobs/result", {"id": "7b7fdf9f-1c9e-47aa-8515-4bd2f854c721"})])
            finally:
                peer.shutdown()
                thread.join(5)


if __name__ == "__main__":
    unittest.main()
