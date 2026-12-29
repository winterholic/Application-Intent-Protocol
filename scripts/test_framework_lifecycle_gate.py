"""Runner mechanics only: synthetic test-harness text does not count as native proof."""
import hashlib
import json
import os
from pathlib import Path
import runpy
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

HERE = Path(__file__).resolve().parent
GATE = runpy.run_path(str(HERE / "run-framework-lifecycle-gate.py"))
EXPECTED_TARGETS = (
    ("aip-transport", "ordinary_exhibit_publication", "approved_contribution_and_atomic_publication_survive_listener_restart"),
    ("aip-transport", "ordinary_studio_data_closure", "approved_bulk_profile_closure_removes_only_declared_drafts_and_replays_after_restart"),
    ("aip-transport", "ordinary_measurement_reassignment_http", "ordinary_latest_group_transfer_and_withdrawal_restore_replay_over_real_http"),
    ("aip-write", "ordinary_measurement_reassignment", "reassignment_and_restore_recompute_both_projections_atomically"),
    ("aip-auth", "ordinary_mapped_profile", "ordinary_mapped_profile_edit_and_issuer_renewal_survive_listener_restart"),
)


def positive(name):
    return f"running 1 test\ntest {name} ... ok\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n".encode()


class HarnessTest(unittest.TestCase):
    def test_fixed_native_selectors_no_input_flags(self):
        self.assertEqual(GATE["CASES"], EXPECTED_TARGETS)
        for case in EXPECTED_TARGETS:
            self.assertEqual(GATE["fixed_command"](case),
                             ["cargo", "test", "--locked", "--color", "never", "-p", case[0], "--test", case[1], "--", "--test-threads=1"])

    def test_exact_harness_positive_and_negative(self):
        expected = EXPECTED_TARGETS[0][2]
        good = positive(expected)
        self.assertTrue(GATE["strict_harness_result"](good, expected))
        for bad in (
            b"", good.replace(b"running 1 test", b"running 0 tests"),
            good.replace(b" ... ok", b" ... ignored"),
            good.replace(b"0 ignored", b"1 ignored"),
            good.replace(b"0 failed", b"1 failed"),
            good.replace(b"0 filtered out", b"1 filtered out"),
            good.replace(b"1 passed", b"0 passed"),
            good.replace(expected.encode(), b"other_test"),
            good + good, good.split(b"test result:")[0], b"\xff",
        ):
            self.assertFalse(GATE["strict_harness_result"](bad, expected), bad)

    def test_only_explicit_loopback_disposable_fixture(self):
        valid = {"AIP_TEST_DATABASE_URL":"host=127.0.0.1 port=5433 dbname=aip_test_ci user=runner",
                 "AIP_TEST_ADMIN_URL":"host=127.0.0.1 port=5433 dbname=postgres user=runner"}
        self.assertEqual(GATE["fixture_environment"](valid)["dbname"], "aip_test_ci")
        for bad in (
            {}, dict(valid, PGUSER="fixture"), dict(valid, AIP_TEST_NO_DB="1"),
            dict(valid, AIP_TEST_DATABASE_URL=valid["AIP_TEST_DATABASE_URL"].replace("5433","5432")),
            dict(valid, AIP_TEST_DATABASE_URL=valid["AIP_TEST_DATABASE_URL"].replace("127.0.0.1","example.invalid")),
            dict(valid, AIP_TEST_DATABASE_URL=valid["AIP_TEST_DATABASE_URL"].replace("aip_test_ci","ordinary")),
            dict(valid, AIP_TEST_ADMIN_URL=valid["AIP_TEST_ADMIN_URL"].replace("5433","5434")),
            dict(valid, AIP_TEST_DATABASE_URL=valid["AIP_TEST_DATABASE_URL"]+" password=not-used"),
        ):
            with self.assertRaises(ValueError):
                GATE["fixture_environment"](bad)


class RecorderTest(unittest.TestCase):
    def setUp(self):
        self.assertEqual(os.name, "posix")
        self.assertIsNotNone(shutil.which("git"))
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        self.repo = self.root / "repo"
        (self.repo / "scripts").mkdir(parents=True)
        for filename in ("run-framework-lifecycle-gate.py", "record-purification-receipt.py", "validate-purification-receipt.py"):
            shutil.copyfile(HERE / filename, self.repo / "scripts" / filename)
        self.git("init", "-q")
        self.git("add", ".")
        self.git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid", "-c", "commit.gpgsign=false", "commit", "-qm", "fixture")
        self.sha = self.git("rev-parse", "HEAD").strip()
        self.module = runpy.run_path(str(self.repo / "scripts" / "run-framework-lifecycle-gate.py"))
        self.record_fn = self.module["record"]
        self.globals = self.record_fn.__globals__
        self.real_capture = self.globals["RECORDER"]["run_command"]
        self.seen = []

    def git(self, *args):
        return subprocess.run(["git", "-C", str(self.repo), *args], check=True, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True).stdout

    def record(self, fake_status=None, mutate=False):
        # Invoke the existing actual bounded child capture with a tiny Python
        # fixture instead of Cargo. Verify the commands requested by the real
        # fixed runner; these outputs are runner-mechanics tests only.
        def capture(stage, repo, out):
            i = len(self.seen)
            case = EXPECTED_TARGETS[i]
            self.assertEqual(stage["argv"], self.globals["fixed_command"](case))
            self.seen.append(case[1])
            content = positive(case[2])
            code = 0
            if fake_status == "ignored" and i == 1:
                content = content.replace(b" ... ok", b" ... ignored").replace(b"0 ignored", b"1 ignored")
            if fake_status == "failed" and i == 1:
                code = 7
            actual = self.real_capture(
                {"argv":[sys.executable, "-c", "import sys; sys.stdout.buffer.write(" + repr(content) + "); sys.exit(" + str(code) + ")"],
                 "timeout_seconds": 10}, repo, out)
            if mutate and i == 0:
                (self.repo / "unexpected.txt").write_text("fixture dirtied", encoding="utf-8")
            return actual

        with patch.dict(self.globals,
                        {"fixture_preflight":lambda repo:{"postgres_server_version_num":170012,"encoding":"UTF8"},
                         "pinned_toolchain":lambda repo:"fixture only"}):
            with patch.dict(self.globals["RECORDER"], {"run_command":capture}):
                return self.record_fn(self.repo, self.sha, self.root / "out")

    def test_five_actual_local_child_outputs_and_hashes(self):
        receipt = self.record()
        self.assertTrue(receipt["passed"])
        self.assertEqual(self.seen, [case[1] for case in EXPECTED_TARGETS])
        self.assertEqual(json.loads((self.root / "out" / "receipt.json").read_text()),receipt)
        for row in receipt["tests"]:
            log = (self.root / "out" / f"{row['target']}.log").read_bytes()
            self.assertEqual(row["output_sha256"], hashlib.sha256(log).hexdigest())
            self.assertEqual(row["exit_code"],0)
            self.assertEqual(row["git_sha"],self.sha)
            self.assertEqual(row["git_sha_after"],self.sha)
            self.assertTrue(row["source_clean_after"])
            self.assertTrue(row["harness_exact"])

    def test_actual_nonzero_does_not_stop_other_independent_checks(self):
        receipt = self.record(fake_status="failed")
        self.assertFalse(receipt["passed"])
        self.assertEqual(receipt["tests"][1]["exit_code"],7)
        self.assertFalse(receipt["tests"][1]["passed"])
        self.assertEqual(len(self.seen),5)

    def test_actual_exit_zero_with_ignored_output_is_not_pass(self):
        receipt = self.record(fake_status="ignored")
        self.assertFalse(receipt["passed"])
        self.assertEqual(receipt["tests"][1]["exit_code"],0)
        self.assertFalse(receipt["tests"][1]["passed"])
        self.assertEqual(len(self.seen),5)

    def test_dirty_source_blocks_remaining_work_and_receipt(self):
        receipt = self.record(mutate=True)
        self.assertFalse(receipt["passed"])
        self.assertEqual(len(self.seen),1)
        self.assertFalse(receipt["source_clean_after"])
        self.assertEqual([row["status"] for row in receipt["tests"]],["source-changed"]*5)

    def test_wrong_sha_and_inside_output_refused(self):
        with self.assertRaises(ValueError):
            self.record_fn(self.repo, "0"*40, self.root / "out")
        with self.assertRaises(ValueError):
            self.record_fn(self.repo, self.sha, self.repo / "out")
        self.assertFalse((self.root / "out").exists())
        self.assertFalse((self.repo / "out").exists())


if __name__ == "__main__":
    unittest.main()
