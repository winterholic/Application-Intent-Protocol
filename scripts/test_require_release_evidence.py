import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("require-release-evidence.py")
spec = importlib.util.spec_from_file_location("release_evidence", SCRIPT)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
SHA = "a" * 40


def run(ident, name, **changes):
    return {"databaseId": ident, "workflowName": name, "headSha": SHA, "event": "workflow_dispatch",
            "status": "completed", "conclusion": "success", **changes}


def evidence():
    return [run(1, "Release candidate")], [run(2, "AIP 1.0 release gate")]


class ReleaseEvidenceTest(unittest.TestCase):
    def check(self, rc=None, gate=None, config=None, env=None, sha=SHA):
        good_rc, good_gate = evidence()
        return module.check(sha, good_rc if rc is None else rc, good_gate if gate is None else gate,
                            {"namesApprovedByOwner": True} if config is None else config, {} if env is None else env)

    def test_both_exact_successful_manual_workflows_required(self):
        self.assertEqual(self.check(), {"sha": SHA, "rc_run_ids": [1], "technical_gate_run_ids": [2]})
        rc, _ = evidence()
        self.assertEqual(self.check(rc=rc + [run(3, "Release candidate")])["rc_run_ids"], [1, 3])
        for kwargs in ({"rc": []}, {"gate": []}):
            with self.subTest(kwargs=kwargs), self.assertRaises(ValueError):
                self.check(**kwargs)

    def test_wrong_scope_or_non_success_is_not_evidence(self):
        for field, wrong in (("headSha", "b" * 40), ("status", "in_progress"), ("conclusion", "failure"),
                             ("conclusion", "skipped"), ("event", "push"), ("workflowName", "Other")):
            for key, name in (("rc", "Release candidate"), ("gate", "AIP 1.0 release gate")):
                with self.subTest(field=field, key=key), self.assertRaises(ValueError):
                    self.check(**{key: [run(5, name, **{field: wrong})]})

    def test_invalid_ids_and_incomplete_records(self):
        for ident in (0, -1, True, "1", None):
            with self.subTest(ident=ident), self.assertRaises(ValueError):
                self.check(rc=[run(ident, "Release candidate")])
        rc, _ = evidence()
        for invalid in (rc + rc, [None], [{}], {"runs": rc}):
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                self.check(rc=invalid)
        with self.assertRaises(ValueError):
            self.check(gate=[run(1, "AIP 1.0 release gate")])

    def test_owner_names_flag_is_exact_and_overrides_are_not_approval(self):
        for config in ({}, {"namesApprovedByOwner": False}, {"namesApprovedByOwner": "true"}, {"namesApprovedByOwner": 1}):
            with self.subTest(config=config), self.assertRaises(ValueError):
                self.check(config=config)
        for key in ("AIP_NPM_PACKAGE", "AIP_PYPI_PACKAGE"):
            with self.subTest(key=key), self.assertRaises(ValueError):
                self.check(env={key: "other"})
        self.assertEqual(self.check(env={"AIP_NPM_PACKAGE": "", "AIP_PYPI_PACKAGE": ""})["sha"], SHA)

    def test_invalid_sha(self):
        for sha in ("a", "A" * 40, "a" * 40 + "\n"):
            with self.subTest(sha=sha), self.assertRaises(ValueError):
                self.check(sha=sha)

    def test_cli_fails_closed_for_bad_or_duplicate_json(self):
        rc, gate = evidence()
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            config = root / "config.json"
            rc_path = root / "rc.json"
            gate_path = root / "gate.json"
            rc_path.write_text(json.dumps(rc))
            gate_path.write_text(json.dumps(gate))
            cmd = [sys.executable, str(SCRIPT), "--sha", SHA, "--rc-runs", str(rc_path), "--gate-runs", str(gate_path), "--config", str(config)]
            env = {k: v for k, v in os.environ.items() if k not in ("AIP_NPM_PACKAGE", "AIP_PYPI_PACKAGE")}
            config.write_text('{"namesApprovedByOwner":true}')
            good = subprocess.run(cmd, env=env, capture_output=True, text=True)
            self.assertEqual(good.returncode, 0, good.stderr)
            self.assertEqual(json.loads(good.stdout)["sha"], SHA)
            for bad in ('{', '{"namesApprovedByOwner":false,"namesApprovedByOwner":true}', '{}'):
                config.write_text(bad)
                result = subprocess.run(cmd, env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, "")
                self.assertIn("NOT PROVEN", result.stderr)


if __name__ == "__main__":
    unittest.main()
