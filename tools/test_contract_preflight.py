"""Exercise preflight orchestration with fake tool commands, not SDK/Rust results."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class ContractPreflightTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        (self.root / "tools").mkdir()
        shutil.copyfile(Path(__file__).with_name("verify-contract-preflight.sh"),
                        self.root / "tools/verify-contract-preflight.sh")
        self.bin = self.root / "bin"
        self.bin.mkdir()
        self.log = self.root / "calls"
        self.env = {**os.environ, "PATH": str(self.bin) + os.pathsep + os.environ["PATH"],
                    "PREFLIGHT_LOG": str(self.log)}
        stub = '''#!/bin/bash
name=${0##*/}
printf '%s %s\\n' "$name" "$*" >> "$PREFLIGHT_LOG"
if [[ "$name" == git ]]; then
  if [[ "$1" == rev-parse ]]; then
    if [[ ${CHANGE_HEAD:-0} == 1 && -e "$PREFLIGHT_LOG.changed" ]]; then echo new; else echo old; fi
    touch "$PREFLIGHT_LOG.changed"
  elif [[ ${DIRTY:-0} == 1 ]]; then echo ' M dirty'; fi
elif [[ "$name" == "${FAIL_TOOL:-none}" ]]; then exit 7; fi
'''
        for name in ("git", "cargo", "node", "python3"):
            path = self.bin / name
            path.write_text(stub)
            path.chmod(0o755)

    def run_mode(self, *args, **env):
        result = subprocess.run(["bash", "tools/verify-contract-preflight.sh", *args],
                                cwd=self.root, env={**self.env, **env},
                                capture_output=True, text=True, timeout=10)
        calls = self.log.read_text() if self.log.exists() else ""
        return result, calls

    def test_sdk_mode_covers_injected_transport_regressions_only(self):
        result, calls = self.run_mode("sdk")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("cargo ", calls)
        self.assertIn("bundle-result-ids.test.ts", calls)
        self.assertIn("websocket.test.ts", calls)
        self.assertIn("json-validation.test.ts", calls)
        self.assertIn("rag.test.ts", calls)
        self.assertIn("--experimental-strip-types", calls)
        self.assertIn("2 passed, 0 failed", result.stdout)

    def test_compile_mode_covers_excluded_engines_and_features(self):
        result, calls = self.run_mode("compile")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertNotIn("node ", calls)
        self.assertNotIn("python3 ", calls)
        self.assertIn("spikes/spike-v6-transport/Cargo.toml", calls)
        self.assertIn("--features poc-runtime", calls)
        self.assertIn("--all-features", calls)
        checks = [line for line in calls.splitlines() if line.startswith("cargo check ")]
        self.assertEqual(len(checks), 13)
        self.assertEqual(sum("--all-targets" in line for line in checks), 12)
        self.assertIn("cargo check --manifest-path prototype/Cargo.toml --test cli --locked", calls)
        for engine in ("spike-v1-fixture", "spike-v2-read", "spike-v3-write", "spike-v4-worker",
                       "spike-v5-sdk", "spike-v6-transport", "spike-v11-dev-checks"):
            self.assertTrue(any(f"--manifest-path spikes/{engine}/Cargo.toml --all-targets --locked" in line
                                for line in checks), engine)
        self.assertIn("21 passed, 0 failed", result.stdout)

    def test_failure_does_not_hide_later_stages(self):
        result, calls = self.run_mode(FAIL_TOOL="cargo")
        self.assertEqual(result.returncode, 1)
        self.assertIn("node --experimental-strip-types --test", calls)
        self.assertIn("python3 -W", calls)
        self.assertIn("2 passed, 21 failed", result.stdout)

    def test_dirty_tree_cannot_report_fixed_sha(self):
        result, _ = self.run_mode("sdk", DIRTY="1")
        self.assertEqual(result.returncode, 1)
        self.assertIn("NOT fixed-SHA evidence", result.stderr)

    def test_head_change_cannot_report_fixed_sha(self):
        result, _ = self.run_mode("sdk", CHANGE_HEAD="1")
        self.assertEqual(result.returncode, 1)
        self.assertIn("start=old end=new", result.stderr)

    def test_invalid_mode_stops_before_tools(self):
        result, calls = self.run_mode("bad")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(calls, "")

    def test_explicit_empty_mode_stops_before_tools(self):
        result, calls = self.run_mode("")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(calls, "")

    def test_provenance_status_ignores_local_git_display_preferences(self):
        result, calls = self.run_mode("sdk")
        self.assertEqual(result.returncode, 0, result.stderr)
        statuses = [line for line in calls.splitlines() if line.startswith("git status ")]
        self.assertEqual(statuses, ["git status --porcelain=v1 --untracked-files=all --ignore-submodules=none"] * 2)

    def test_real_git_hidden_untracked_file_is_dirty(self):
        (self.bin / "git").unlink()
        def git(*args):
            return subprocess.check_output(["git", *args], cwd=self.root, text=True).strip()
        git("init", "-q")
        git("config", "status.showUntrackedFiles", "no")
        (self.root / ".gitignore").write_text("/bin/\n/calls*\n")
        git("add", ".gitignore", "tools/verify-contract-preflight.sh")
        git("-c", "user.name=Fixture", "-c", "user.email=fixture@example.invalid",
            "-c", "commit.gpgsign=false", "commit", "-qm", "fixture")
        clean, _ = self.run_mode("sdk")
        self.assertEqual(clean.returncode, 0, clean.stderr)
        (self.root / "untracked.txt").write_text("not committed")
        self.assertEqual(git("status", "--porcelain"), "")
        dirty, _ = self.run_mode("sdk")
        self.assertEqual(dirty.returncode, 1, dirty.stderr)
        self.assertIn("NOT fixed-SHA evidence", dirty.stderr)

    def test_extra_argument_stops_before_tools(self):
        result, calls = self.run_mode("sdk", "extra")
        self.assertEqual(result.returncode, 2)
        self.assertEqual(calls, "")


if __name__ == "__main__":
    unittest.main()
