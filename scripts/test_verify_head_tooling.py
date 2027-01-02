"""Verify that the fast tooling plan cannot use a missing or stale CLI.

The mocked commands test orchestration only. The real CLI projection assertions
remain in test_generate_operation_openapi.py and are never replaced by mocks.
"""
import os
from pathlib import Path
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]


class FastToolingPlanTest(unittest.TestCase):
    def run_plan(self, target=None, cargo_exit=0, analysis_override=False, analysis_exit=0):
        plan = subprocess.run(
            ["bash", str(ROOT / "scripts/verify-head.sh"), "--list"],
            cwd=ROOT, capture_output=True, text=True, check=True,
        )
        commands = [line.split(None, 2)[2] for line in plan.stdout.splitlines()
                    if line.split(None, 2)[:2] == ["fast", "tooling-tests"]]
        self.assertEqual(len(commands), 1)
        with tempfile.TemporaryDirectory() as directory:
            tmp = Path(directory)
            log = tmp / "calls"
            for command in ("cargo", "python3", "analysis python"):
                fake = tmp / command
                fake.write_text(
                    '#!/bin/bash\n'
                    'printf "%s" "${0##*/}" >>"$CALL_LOG"\n'
                    'printf "|%s" "$@" >>"$CALL_LOG"\n'
                    'printf "\\n" >>"$CALL_LOG"\n'
                    'if [[ "${0##*/}" == cargo ]]; then exit "$CARGO_STATUS"; fi\n'
                    'if [[ "${1:-}" == scripts/python_typecheck_tools.py && "${2:-}" == analysis ]]; then exit "$ANALYSIS_STATUS"; fi\n'
                )
                fake.chmod(0o700)
            env = dict(os.environ, PATH=f"{tmp}:{os.environ['PATH']}",
                       CALL_LOG=str(log), CARGO_STATUS=str(cargo_exit), ANALYSIS_STATUS=str(analysis_exit))
            env.pop("AIP_TOOLING_PYTHON", None)
            if analysis_override:
                env["AIP_TOOLING_PYTHON"] = str(tmp / "analysis python")
            env.pop("CARGO_TARGET_DIR", None)
            if target is not None:
                env["CARGO_TARGET_DIR"] = target
            result = subprocess.run(
                ["bash", "-c", f"set -euo pipefail; {commands[0]}"],
                cwd=ROOT, env=env, capture_output=True, text=True,
            )
            calls = log.read_text().splitlines()
        return result.returncode, calls

    def test_builds_current_cli_before_script_discovery(self):
        for target in (None, "/tmp/aip custom target"):
            with self.subTest(target=target):
                code, calls = self.run_plan(target)
                self.assertEqual(code, 0)
                self.assertEqual(calls, [
                    "python3|scripts/python_typecheck_tools.py|analysis",
                    "python3|-W|error::ResourceWarning|-m|unittest|discover|-s|tools|-p|test_*.py",
                    f"cargo|build|--locked|-p|aip-cli|--bin|aip|--target-dir|{target or 'target'}",
                    "python3|-W|error::ResourceWarning|-m|unittest|discover|-s|scripts|-p|test_*.py",
                ])

    def test_failed_cli_build_cannot_run_or_pass_script_discovery(self):
        code, calls = self.run_plan(cargo_exit=7)
        self.assertEqual(code, 7)
        self.assertEqual(len(calls), 3)
        self.assertTrue(calls[-1].startswith("cargo|build|--locked|"))

    def test_explicit_analysis_interpreter_owns_both_discovery_calls(self):
        code, calls = self.run_plan(analysis_override=True)
        self.assertEqual(code, 0)
        self.assertEqual(calls, [
            "analysis python|scripts/python_typecheck_tools.py|analysis",
            "analysis python|-W|error::ResourceWarning|-m|unittest|discover|-s|tools|-p|test_*.py",
            "cargo|build|--locked|-p|aip-cli|--bin|aip|--target-dir|target",
            "analysis python|-W|error::ResourceWarning|-m|unittest|discover|-s|scripts|-p|test_*.py",
        ])

    def test_selected_analysis_failure_does_not_fall_back_or_build(self):
        code, calls = self.run_plan(analysis_override=True, analysis_exit=17)
        self.assertEqual(code, 17)
        self.assertEqual(calls, ["analysis python|scripts/python_typecheck_tools.py|analysis"])


if __name__ == "__main__":
    unittest.main()
