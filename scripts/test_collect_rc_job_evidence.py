"""The page collector must fail before emitting any incomplete RC evidence."""
import importlib.util
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("collect-rc-job-evidence.py")
spec = importlib.util.spec_from_file_location("rc_job_evidence", SCRIPT)
module = importlib.util.module_from_spec(spec)
spec.loader.exec_module(module)
SHA = "a" * 40
RUN = 52109405033
ATTEMPT = 3


def job(ident, name="verify / core", **overrides):
    return {"id": ident, "name": name, "run_id": RUN, "run_attempt": ATTEMPT,
            "head_sha": SHA, "status": "completed", "conclusion": "success", **overrides}


def pages():
    return [{"total_count": 3, "jobs": [job(1), job(2, "release-gate / core")]},
            {"total_count": 3, "jobs": [job(3, "required (all workflows green on this SHA)", status="in_progress", conclusion=None)]}]


class JobEvidenceTest(unittest.TestCase):
    def collect(self, evidence):
        return module.collect(evidence, sha=SHA, run_id=RUN, attempt=ATTEMPT)

    def cli(self, content):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "pages.json"
            path.write_text(content)
            return subprocess.run([sys.executable, str(SCRIPT), "--pages", str(path), "--sha", SHA,
                                   "--run-id", str(RUN), "--attempt", str(ATTEMPT)], capture_output=True, text=True)

    def test_complete_paginated_attempt(self):
        evidence = pages()
        self.assertEqual(self.collect(evidence), evidence[0]["jobs"] + evidence[1]["jobs"])
        result = self.cli(json.dumps(evidence))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual([json.loads(line) for line in result.stdout.splitlines()], self.collect(evidence))

    def test_partial_and_excess_inventory(self):
        for count in (2, 4):
            with self.subTest(count=count):
                evidence = pages()
                for page in evidence:
                    page["total_count"] = count
                with self.assertRaisesRegex(ValueError, "inventory"):
                    self.collect(evidence)
        with self.assertRaisesRegex(ValueError, "inventory"):
            self.collect(pages()[:1])

    def test_duplicate_job_id_across_pages(self):
        evidence = pages()
        evidence[1]["jobs"][0]["id"] = 1
        with self.assertRaisesRegex(ValueError, "duplicate job ID"):
            self.collect(evidence)

    def test_equal_display_names_do_not_imply_duplicate_id(self):
        evidence = pages()
        evidence[0]["jobs"][1]["name"] = evidence[0]["jobs"][0]["name"]
        self.assertEqual(len(self.collect(evidence)), 3)

    def test_mixed_run_attempt_or_commit_rejected_including_aggregator(self):
        for field, wrong in [("run_id", RUN + 1), ("run_attempt", ATTEMPT - 1), ("head_sha", "b" * 40)]:
            for page_index in (0, 1):
                with self.subTest(field=field, page=page_index):
                    evidence = pages()
                    evidence[page_index]["jobs"][0][field] = wrong
                    with self.assertRaisesRegex(ValueError, "another"):
                        self.collect(evidence)

    def test_invalid_types_and_missing_fields(self):
        for field, bad in [("id", True), ("id", "1"), ("run_id", None), ("run_attempt", True), ("name", " "), ("name", None)]:
            with self.subTest(field=field, value=bad):
                evidence = pages()
                evidence[0]["jobs"][0][field] = bad
                with self.assertRaises(ValueError):
                    self.collect(evidence)
        for field in ("id", "run_id", "run_attempt", "head_sha", "name"):
            with self.subTest(missing=field):
                evidence = pages()
                del evidence[0]["jobs"][0][field]
                with self.assertRaises(ValueError):
                    self.collect(evidence)

    def test_page_shape_and_total_count(self):
        for evidence in (None, {}, [], [None], [{"total_count": True, "jobs": []}], [{"total_count": 3, "jobs": []}]):
            with self.subTest(evidence=evidence), self.assertRaises(ValueError):
                self.collect(evidence)
        evidence = pages()
        evidence[1]["total_count"] = 4
        with self.assertRaisesRegex(ValueError, "inconsistent"):
            self.collect(evidence)

    def test_aggregator_must_appear_exactly_once(self):
        for names in [("verify / core", "release-gate / core"), ("required", "required (all workflows green on this SHA)")]:
            evidence = pages()
            evidence[0]["jobs"][0]["name"], evidence[1]["jobs"][0]["name"] = names
            with self.subTest(names=names), self.assertRaisesRegex(ValueError, "aggregator"):
                self.collect(evidence)

    def test_bad_json_or_bad_late_page_emits_no_partial_output(self):
        evidence = pages()
        evidence[1]["jobs"][0]["head_sha"] = "b" * 40
        for raw in ("[", '[{"total_count":3,"total_count":2,"jobs":[]}]', json.dumps(evidence), json.dumps(pages()[:1])):
            with self.subTest(raw=raw):
                result = self.cli(raw)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, "")
                self.assertIn("NOT PROVEN", result.stderr)
                self.assertNotIn("Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
