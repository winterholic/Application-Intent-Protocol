"""Offline purification receipt consistency tests; fixtures are entirely synthetic."""

import contextlib
import io
import json
import re
import runpy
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

    def run_cli(self, raw, sha=SHA):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "receipt.json"
            path.write_bytes(raw)
            stdout = io.StringIO()
            with contextlib.redirect_stdout(stdout):
                status = TOOL["main"](["--sha", sha, "--receipt", str(path)])
            self.assertEqual(path.read_bytes(), raw, "offline validator leaves receipt untouched")
        return status, json.loads(stdout.getvalue())

    def test_cli_success_and_nonzero_invalid_status(self):
        status, result = self.run_cli(json.dumps(receipt()).encode())
        self.assertEqual(status, 0)
        self.assertIs(result["consistent"], True)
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


if __name__ == "__main__":
    unittest.main()
