"""Actual independent local command receipt and historical adapter parity."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent.parent
GENERIC = ROOT / "tools" / "record_command.py"
OLD = ROOT / "porting" / "flaskbb" / "tests" / "record_command.py"
LEGACY = "flaskbb-post-order-evidence"
NEUTRAL = "calibration-receipts"
SHA = "synthetic-revision"


class CommandReceiptTests(unittest.TestCase):
    def invoke(self, folder, tool, namespace, label, command, marker=None):
        args = [sys.executable, "-B", str(tool)]
        if tool == GENERIC:
            args += ["--namespace", namespace]
        args += ["--name", label]
        if marker is not None:
            args += ["--expect-failure-marker", marker]
        args += ["--", *command]
        result = subprocess.run(args, cwd=ROOT, env={**os.environ,
            "RUNNER_TEMP": str(folder), "GITHUB_SHA": SHA},
            text=True, capture_output=True, check=False)
        path = folder / namespace / SHA
        files = {p.name: p.read_bytes() for p in path.iterdir()}
        data = json.loads(files[label + ".json"])
        self.assertEqual(data["source_sha"], SHA)
        self.assertEqual(data["command"], command)
        self.assertEqual(data["cwd"], str(ROOT))
        self.assertEqual(data["stdout"].encode(), files[data["stdout_file"]])
        self.assertEqual(data["stderr"].encode(), files[data["stderr_file"]])
        self.assertEqual(result.stdout, data["stdout"])
        self.assertEqual(result.stderr, data["stderr"])
        return result.returncode, files, data

    def test_independent_command_and_historical_entrypoint_exact_parity(self):
        cmd = lambda code: [sys.executable, "-B", "-c", code]
        cases = [
            ("success", cmd("print('calibration 17')"), None, 0, "passed"),
            ("failure", cmd("import sys; print('sensor unavailable'); sys.exit(23)"), None, 23, "failed"),
            ("marker", cmd("raise AssertionError('REVIEW EXPECTED')"), "REVIEW EXPECTED", 0, "expected_failure_detected"),
            ("miss", cmd("raise AssertionError('different assertion')"), "REVIEW EXPECTED", 1, "failed"),
            ("pass-marker", cmd("print('REVIEW EXPECTED')"), "REVIEW EXPECTED", 0, "passed"),
            ("import", cmd("import missing_calibration_module_for_test"), None, 1, "failed"),
            ("module", [sys.executable, "-B", "-m", "missing_calibration_suite_for_test"], None, 1, "failed"),
            ("startup", [str(ROOT / "tools" / "missing-calibration-test-binary")], "No such file", 127, "failed"),
            ("unicode", cmd("import sys; print('정상'); print('측정',file=sys.stderr)"), None, 0, "passed"),
        ]
        for label, command, marker, exit_code, verdict in cases:
            with self.subTest(label=label), tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b, tempfile.TemporaryDirectory() as c:
                old = self.invoke(Path(a), OLD, LEGACY, label, command, marker)
                current = self.invoke(Path(b), GENERIC, LEGACY, label, command, marker)
                neutral = self.invoke(Path(c), GENERIC, NEUTRAL, label, command, marker)
                self.assertEqual(old, current)
                self.assertEqual(old, neutral)
                self.assertEqual(current[0], exit_code)
                self.assertEqual(current[2]["verdict"], verdict)
                self.assertEqual(current[2]["expected_failure_detected"], verdict == "expected_failure_detected")

    def test_namespace_is_explicit(self):
        with tempfile.TemporaryDirectory() as folder:
            env = {**os.environ, "RUNNER_TEMP": folder, "GITHUB_SHA": SHA}
            command = [sys.executable, "-B", "-c", "print('not run')"]
            for namespace_args in ([], ["--namespace", ""], ["--namespace", "nested/name"]):
                with self.subTest(namespace_args=namespace_args):
                    result = subprocess.run([sys.executable, "-B", str(GENERIC),
                        *namespace_args, "--name", "validation", "--", *command],
                        env=env, cwd=ROOT, text=True, capture_output=True)
                    self.assertEqual(result.returncode, 2)
                    self.assertEqual(result.stdout, "")
                    self.assertFalse(list(Path(folder).iterdir()))


if __name__ == "__main__":
    unittest.main()
