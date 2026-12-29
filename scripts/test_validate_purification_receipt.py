"""Offline purification receipt consistency tests; fixtures are entirely synthetic."""

import contextlib
import hashlib
import io
import json
import os
import re
import runpy
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path


SCRIPT = Path(__file__).with_name("validate-purification-receipt.py")
TOOL = runpy.run_path(str(SCRIPT))
ROOT = SCRIPT.parent.parent
SHA = "a" * 40
OTHER_SHA = "b" * 40
OUTPUT_SHA = "c" * 64
REQUIRED = TOOL["REQUIRED_STAGES"]


def receipt():
    return {
        "schema": TOOL["SCHEMA"],
        "candidate_sha": SHA,
        "stages": [
            {"id": name, "git_sha": SHA, "status": "completed", "exit_code": 0, "output_sha256": OUTPUT_SHA}
            for name in REQUIRED
        ],
    }


class PurificationReceiptTests(unittest.TestCase):
    def check(self, value, sha=SHA):
        return TOOL["validate_receipt"](value, sha)

    def assert_invalid(self, value, reason, sha=SHA):
        messages = self.check(value, sha)
        self.assertTrue(any(reason in error for error in messages), messages)

    def test_required_ids_match_exact_top_level_wrapper_jobs(self):
        workflow = ROOT / ".github/workflows/purification-candidate-proof.yml"
        lines = workflow.read_text().splitlines()
        start = lines.index("jobs:") + 1
        jobs = []
        for line in lines[start:]:
            if line and not line[0].isspace() and not line.startswith("#"):
                break
            match = re.fullmatch(r"  ([A-Za-z0-9_-]+):\s*", line)
            if match:
                jobs.append(match.group(1))
        self.assertEqual(tuple(jobs), REQUIRED)
        self.assertEqual(len(jobs), len(set(jobs)))

    def test_complete_synthetic_receipt_passes_shape_only(self):
        self.assertEqual(self.check(receipt()), [])
        value = receipt()
        value["stages"].reverse()
        self.assertEqual(self.check(value), [])

    def test_missing_and_unexpected_stage(self):
        value = receipt()
        value["stages"].pop()
        self.assert_invalid(value, "missing stage: independent-product")
        value["stages"].append({"id": "unknown", "git_sha": SHA, "status": "completed", "exit_code": 0, "output_sha256": OUTPUT_SHA})
        self.assert_invalid(value, "not a known wrapper job")

    def test_duplicate_stage_even_if_all_required_stages_present(self):
        value = receipt()
        value["stages"].append(dict(value["stages"][0]))
        self.assert_invalid(value, "duplicate stage: relational")

    def test_wrong_candidate_sha_and_mixed_stage_sha(self):
        value = receipt()
        value["candidate_sha"] = OTHER_SHA
        self.assert_invalid(value, "receipt candidate SHA differs")
        value = receipt()
        value["stages"][2]["git_sha"] = OTHER_SHA
        self.assert_invalid(value, "browser: stage SHA differs")
        self.assert_invalid(receipt(), "expected SHA must be a full", SHA[:8])

    def test_status_requires_completed(self):
        for status in ("skipped", "failed", "cancelled", "in_progress", "", None):
            with self.subTest(status=status):
                value = receipt()
                value["stages"][0]["status"] = status
                self.assert_invalid(value, "relational: stage is not completed")

    def test_exit_code_requires_true_integer_zero(self):
        for code in (1, -1, False, True, 0.0, "0", None):
            with self.subTest(code=code):
                value = receipt()
                value["stages"][1]["exit_code"] = code
                self.assert_invalid(value, "sequence: stage exit code is not integer zero")

    def test_output_digest_requires_full_lowercase_hash(self):
        for digest in ("", "c" * 63, "C" * 64, "g" * 64, None):
            with self.subTest(digest=digest):
                value = receipt()
                value["stages"][3]["output_sha256"] = digest
                self.assert_invalid(value, "managed: malformed output SHA-256")

    def test_wrong_schema_and_exact_record_keys(self):
        value = receipt()
        value["schema"] = "other"
        self.assert_invalid(value, "unsupported receipt schema")
        value = receipt()
        value["stages"][4].pop("status")
        self.assert_invalid(value, "incorrect keys")
        value = receipt()
        value["stages"][0]["unknown"] = 1
        self.assert_invalid(value, "incorrect keys")
        value = receipt()
        value["extra"] = 1
        self.assert_invalid(value, "receipt keys")

    def test_empty_or_wrong_stage_shape(self):
        value = receipt()
        value["stages"] = []
        self.assertEqual(len(self.check(value)), len(REQUIRED))
        value["stages"] = {}
        self.assert_invalid(value, "stages must be a list")
        self.assert_invalid([], "receipt keys")

    def run_cli(self, raw, sha=SHA, outputs=None):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "receipt.json"
            path.write_bytes(raw)
            stdout = io.StringIO()
            with contextlib.redirect_stdout(stdout):
                args = ["--sha", sha, "--receipt", str(path)]
                if outputs is not None:
                    args += ["--outputs", str(outputs)]
                status = TOOL["main"](args)
            self.assertEqual(path.read_bytes(), raw, "offline validator leaves receipt untouched")
        return status, json.loads(stdout.getvalue())

    def test_cli_success_and_nonzero_invalid_status(self):
        status, result = self.run_cli(json.dumps(receipt()).encode())
        self.assertEqual(status, 0)
        self.assertIs(result["consistent"], True)
        self.assertNotIn("outputs_verified", result, "shape-only result remains backward compatible")
        value = receipt()
        value["stages"][0]["status"] = "skipped"
        status, result = self.run_cli(json.dumps(value).encode())
        self.assertEqual(status, 1)
        self.assertIs(result["consistent"], False)

    def test_duplicate_json_keys_fail_in_root_and_nested_stage(self):
        raw = json.dumps(receipt())
        for text in (
            raw.replace('"schema":', '"schema": "ignored", "schema":', 1),
            raw.replace('"exit_code": 0', '"exit_code": 0, "exit_code": 0', 1),
        ):
            status, result = self.run_cli(text.encode())
            self.assertEqual(status, 1)
            self.assertIs(result["consistent"], False)

    def test_cli_rejects_oversized_malformed_and_nonfinite_json(self):
        for raw in (
            b" " * (TOOL["MAX_RECEIPT_BYTES"] + 1),
            b"{",
            b"\xff",
            b'{"stages": [NaN]}',
        ):
            with self.subTest(length=len(raw)):
                status, result = self.run_cli(raw)
                self.assertEqual(status, 1)
                self.assertIs(result["consistent"], False)


    def test_retained_output_bytes_match_every_stage_then_detect_changes(self):
        value = receipt()
        with tempfile.TemporaryDirectory() as directory:
            for index, stage in enumerate(value["stages"]):
                # Different output for each required job; include binary/large
                # data and CRLF to prove hashing is byte-exact, not text decoding.
                payload = (f"stage {index}\r\n".encode() + b"\xff") * 10000
                (Path(directory) / f'{stage["id"]}.log').write_bytes(payload)
                stage["output_sha256"] = hashlib.sha256(payload).hexdigest()
            raw = json.dumps(value).encode()
            status, result = self.run_cli(raw, outputs=directory)
            self.assertEqual(status, 0)
            self.assertIs(result["consistent"], True)
            self.assertIs(result["outputs_verified"], True)

            target = Path(directory) / "relational.log"
            original = target.read_bytes()
            target.write_bytes(original + b"\n")
            status, result = self.run_cli(raw, outputs=directory)
            self.assertEqual(status, 1)
            self.assertIs(result["outputs_verified"], False)
            self.assertIn("relational: retained output SHA-256 differs from receipt", result["errors"])
            target.write_bytes(original)

            # Swap two genuine retained artifacts. Existence alone is not enough.
            other = Path(directory) / "sequence.log"
            second = other.read_bytes()
            target.write_bytes(second)
            other.write_bytes(original)
            status, result = self.run_cli(raw, outputs=directory)
            self.assertEqual(status, 1)
            self.assertIn("relational: retained output SHA-256 differs from receipt", result["errors"])
            self.assertIn("sequence: retained output SHA-256 differs from receipt", result["errors"])
            target.write_bytes(original)
            other.write_bytes(second)

            target.unlink()
            other.unlink()
            other.mkdir()
            status, result = self.run_cli(raw, outputs=directory)
            self.assertEqual(status, 1)
            self.assertIs(result["outputs_verified"], False)
            self.assertIn("relational: retained output is missing or unreadable", result["errors"])
            self.assertIn("sequence: retained output is missing or unreadable", result["errors"])

    def test_output_verification_never_accepts_invalid_receipt_shape(self):
        value = receipt()
        value["stages"][0]["status"] = "skipped"
        with tempfile.TemporaryDirectory() as directory:
            status, result = self.run_cli(json.dumps(value).encode(), outputs=directory)
        self.assertEqual(status, 1)
        self.assertIs(result["outputs_verified"], False)
        self.assertIn("relational: stage is not completed", result["errors"])
        self.assertEqual(len(result["errors"]), 1)


    def _run_nonregular_output_case(self, make_nonregular):
        value = receipt()
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            outputs = root / "outputs"
            outputs.mkdir()
            payload = b"synthetic output"
            for stage in value["stages"]:
                stage["output_sha256"] = hashlib.sha256(payload).hexdigest()
                (outputs / f'{stage["id"]}.log').write_bytes(payload)
            receipt_path = root / "receipt.json"
            receipt_path.write_text(json.dumps(value))
            target = outputs / "relational.log"
            target.unlink()
            make_nonregular(root, target, payload)
            # Exercise actual CLI and timeout so a regression that opens a
            # named pipe without a writer cannot hang the test suite.
            result = subprocess.run(
                [sys.executable, "-B", str(SCRIPT), "--sha", SHA,
                 "--receipt", str(receipt_path), "--outputs", str(outputs)],
                capture_output=True, text=True, timeout=5,
            )
            self.assertEqual(result.returncode, 1, result.stderr)
            output = json.loads(result.stdout)
            self.assertIs(output["outputs_verified"], False)
            self.assertEqual(output["errors"], ["relational: retained output is missing or unreadable"])

    @unittest.skipUnless(hasattr(os, "symlink"), "symlinks unavailable")
    def test_retained_output_refuses_symbolic_link_even_when_digest_matches(self):
        def make_symlink(root, target, payload):
            outside = root / "outside.log"
            outside.write_bytes(payload)
            try:
                target.symlink_to(outside)
            except (NotImplementedError, OSError):
                self.skipTest("symlink creation unavailable on this platform")
        self._run_nonregular_output_case(make_symlink)

    @unittest.skipUnless(hasattr(os, "mkfifo"), "named pipes unavailable")
    def test_retained_output_refuses_named_pipe_without_waiting_for_writer(self):
        def make_fifo(_root, target, _payload):
            os.mkfifo(target)
        self._run_nonregular_output_case(make_fifo)


if __name__ == "__main__":
    unittest.main()
