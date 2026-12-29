"""Actual local subprocess and Git checkout proof for the local recorder."""
import hashlib
import json
from pathlib import Path
import runpy
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parent
SCRIPT = ROOT / "record-purification-receipt.py"
VALIDATOR = ROOT / "validate-purification-receipt.py"
TOOL = runpy.run_path(str(SCRIPT))
STAGES = TOOL["REQUIRED_STAGES"]


class LocalRecorderTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.repo = self.root / "checkout"
        self.repo.mkdir()
        self.git("init", "-q")
        self.git("config", "user.name", "Neutral Fixture")
        self.git("config", "user.email", "fixture@example.invalid")
        (self.repo / "input.txt").write_text("ordinary fixture\n", encoding="utf-8")
        self.git("add", "input.txt")
        self.git("commit", "-qm", "initial")
        self.sha = self.git("rev-parse", "HEAD").strip()
        self.plan = self.root / "plan.json"
        self.out = self.root / "evidence"

    def git(self, *args):
        return subprocess.run(["git", "-C", str(self.repo), *args], check=True,
                              capture_output=True, text=True, timeout=10).stdout

    def stages(self):
        return [{"id": stage_id, "argv": [sys.executable, "-c",
                 "import pathlib,sys; assert pathlib.Path('input.txt').read_text() == 'ordinary fixture\\n'; "
                 "sys.stdout.buffer.write(sys.argv[1].encode() + b'\\r\\n\\xff')", stage_id],
                 "timeout_seconds": 5} for stage_id in STAGES]

    def write_plan(self, stages):
        self.plan.write_text(json.dumps({"schema": "aip-local-stage-plan/1", "stages": stages}), encoding="utf-8")

    def launch(self, sha=None, output=None):
        return subprocess.run([sys.executable, "-B", str(SCRIPT), "--repo", str(self.repo),
                               "--sha", sha or self.sha, "--plan", str(self.plan), "--out", str(output or self.out)],
                              capture_output=True, text=True, timeout=30)

    def receipt(self):
        return json.loads((self.out / "receipt.json").read_text(encoding="utf-8"))

    def validate(self):
        return subprocess.run([sys.executable, "-B", str(VALIDATOR), "--sha", self.sha,
                               "--receipt", str(self.out / "receipt.json"), "--outputs", str(self.out)],
                              capture_output=True, text=True, timeout=10)

    def assert_actual_logs(self, receipt):
        self.assertEqual([s["id"] for s in receipt["stages"]], list(STAGES))
        for stage in receipt["stages"]:
            log = (self.out / (stage["id"] + ".log")).read_bytes()
            self.assertEqual(stage["output_sha256"], hashlib.sha256(log).hexdigest())

    def test_all_six_real_commands_and_independent_retained_output_validator(self):
        self.write_plan(self.stages())
        result = self.launch()
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("release acceptance is NOT established", result.stdout)
        receipt = self.receipt()
        self.assertEqual(receipt["candidate_sha"], self.sha)
        self.assert_actual_logs(receipt)
        for stage in receipt["stages"]:
            self.assertEqual((stage["status"], stage["exit_code"], stage["git_sha"]), ("completed", 0, self.sha))
            self.assertEqual((self.out / (stage["id"] + ".log")).read_bytes(), stage["id"].encode() + b"\r\n\xff")
        self.assertEqual((self.out / "plan.json").read_bytes(), self.plan.read_bytes())
        validated = self.validate()
        self.assertEqual(validated.returncode, 0, validated.stdout)
        self.assertTrue(json.loads(validated.stdout)["outputs_verified"])
        # Evidence directory is immutable from the recorder's point of view.
        original = (self.out / "receipt.json").read_bytes()
        self.assertEqual(self.launch().returncode, 2)
        self.assertEqual((self.out / "receipt.json").read_bytes(), original)
        (self.out / "relational.log").write_bytes(b"different")
        self.assertEqual(self.validate().returncode, 1)

    def test_actual_failure_skip_missing_timeout_and_launch_error_remain_visible(self):
        stages = self.stages()
        stages[0]["argv"] = [sys.executable, "-c", "import sys; print('failed'); sys.exit(3)"]
        stages[1]["argv"] = [sys.executable, "-c", "import sys; print('skipped'); sys.exit(77)"]
        del stages[2]
        stages[2]["argv"] = [sys.executable, "-u", "-c", "import time; print('started'); time.sleep(30)"]
        stages[2]["timeout_seconds"] = 1
        stages[3]["argv"] = [str(self.root / "does-not-exist")]
        self.write_plan(stages)
        result = self.launch()
        self.assertEqual(result.returncode, 1, result.stderr)
        receipt = self.receipt()
        self.assert_actual_logs(receipt)
        self.assertEqual([(s["status"], s["exit_code"]) for s in receipt["stages"]],
                         [("completed", 3), ("completed", 77), ("missing", None),
                          ("timeout", None), ("launch-error", None), ("completed", 0)])
        self.assertEqual((self.out / "relational.log").read_bytes(), b"failed\n")
        self.assertEqual((self.out / "sequence.log").read_bytes(), b"skipped\n")
        self.assertEqual((self.out / "browser.log").read_bytes(), b"")
        self.assertEqual((self.out / "managed.log").read_bytes(), b"started\n")
        self.assertEqual((self.out / "mysql-cache.log").read_bytes(), b"")
        self.assertEqual(self.validate().returncode, 1)

    def test_output_limit_records_a_failure_and_never_emits_more_than_cap(self):
        stages = self.stages()
        stages[0]["argv"] = [sys.executable, "-c", "import sys; sys.stdout.buffer.write(b'x' * (17 * 1024 * 1024))"]
        self.write_plan(stages)
        self.assertEqual(self.launch().returncode, 1)
        receipt = self.receipt()
        self.assert_actual_logs(receipt)
        self.assertEqual((receipt["stages"][0]["status"], receipt["stages"][0]["exit_code"]), ("output-limit", None))
        self.assertEqual((self.out / "relational.log").stat().st_size, TOOL["MAX_STAGE_OUTPUT_BYTES"])
        self.assertEqual(self.validate().returncode, 1)

    def test_changed_source_blocks_later_stages_even_if_first_command_returns_zero(self):
        stages = self.stages()
        stages[0]["argv"] = [sys.executable, "-c", "from pathlib import Path; Path('input.txt').write_text('changed')"]
        self.write_plan(stages)
        self.assertEqual(self.launch().returncode, 1)
        receipt = self.receipt()
        self.assert_actual_logs(receipt)
        self.assertEqual(receipt["stages"][0]["exit_code"], 0)
        self.assertTrue(all(stage["status"] == "source-changed" for stage in receipt["stages"]))
        self.assertTrue(all(stage["exit_code"] is None for stage in receipt["stages"][1:]))
        self.assertEqual(self.validate().returncode, 1)

    def test_wrong_or_dirty_pin_and_inside_checkout_output_fail_before_any_command(self):
        self.write_plan(self.stages())
        self.assertEqual(self.launch(sha="a" * 40).returncode, 2)
        self.assertFalse(self.out.exists())
        self.assertEqual(self.launch(output=self.repo / "evidence").returncode, 2)
        self.assertFalse((self.repo / "evidence").exists())
        (self.repo / "untracked.txt").write_text("new")
        self.assertEqual(self.launch().returncode, 2)
        self.assertFalse(self.out.exists())

    def test_duplicate_unknown_and_invalid_plan_entries_reject_before_execution(self):
        for bad in (self.stages() + [self.stages()[0]],
                    self.stages() + [{"id": "unknown", "argv": ["echo"], "timeout_seconds": 1}],
                    [{"id": STAGES[0], "argv": "echo", "timeout_seconds": 1}],
                    [{"id": STAGES[0], "argv": ["echo"], "timeout_seconds": True}]):
            with self.subTest(bad=bad):
                self.write_plan(bad)
                self.assertEqual(self.launch().returncode, 2)
                self.assertFalse(self.out.exists())
        self.plan.write_text('{"schema":"aip-local-stage-plan/1","stages":[],"stages":[]}')
        self.assertEqual(self.launch().returncode, 2)
        self.assertFalse(self.out.exists())

    def test_log_write_failure_stops_running_child(self):
        class UnwritableLog:
            def write(self, _data):
                raise OSError("fixture log write failure")

        stage = {"argv": [sys.executable, "-u", "-c", "import time; print('started'); time.sleep(30)"],
                 "timeout_seconds": 2}
        self.assertEqual(TOOL["run_command"](stage, self.repo, UnwritableLog()), ("io-error", None))

    def test_argv_is_literal_not_shell_parsed(self):
        stages = self.stages()
        argument = "literal ; $(echo not-shell) > no-file"
        stages[0]["argv"] = [sys.executable, "-c", "import sys; print(sys.argv[1])", argument]
        self.write_plan(stages)
        self.assertEqual(self.launch().returncode, 0)
        self.assertEqual((self.out / "relational.log").read_text(), argument + "\n")
        self.assertFalse((self.repo / "no-file").exists())


if __name__ == "__main__":
    unittest.main()
