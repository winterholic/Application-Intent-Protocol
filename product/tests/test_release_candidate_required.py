"""The release candidate proves every required workflow on one SHA, and nothing in it can publish.

Two halves: scripts/release-candidate-required.py is run against recorded `needs` and job results, and the workflow files
are read as text (no YAML parser: the hosted runners do not promise one) to pin the structure that keeps the gate honest.
"""
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github/workflows"
SCRIPT = ROOT / "scripts/release-candidate-required.py"
SHA = "a" * 40
OTHER_SHA = "b" * 40
# Called workflows whose jobs may skip inside a release-candidate run because the job-level `if:` cannot hold there
# (worker-jobs-linux's crypto repair job only runs for a `crypto_repair_only` dispatch of that workflow).
ALLOW_SKIPPED = ["worker-jobs-linux / crypto-compile-repair"]
# This reusable workflow has no independent concurrency group; its caller owns the candidate lane.
NO_CONCURRENCY_LANE = {"independent-consumer-rc.yml"}
PUBLISH_PATTERNS = [r"npm\s+publish", r"twine\s+upload", r"gh\s+release\s+(create|upload)", r"pypi-publish",
                    r"action-gh-release", r"git\s+push", r"git\s+tag\b", r"cargo\s+publish", r"id-token:\s*write"]


def read(name):
    return (WORKFLOWS / name).read_text()


def job_ids(text):
    ids, in_jobs = [], False
    for line in text.splitlines():
        if re.match(r"^jobs:\s*$", line):
            in_jobs = True
        elif in_jobs and re.match(r"^\S", line) and not line.startswith("#"):
            break
        elif in_jobs and re.match(r"^  [A-Za-z0-9_-]+:\s*$", line):
            ids.append(line.strip()[:-1])
    return ids


def job_block(text, job):
    lines, out, inside = text.splitlines(), [], False
    for line in lines:
        if re.match(rf"^  {re.escape(job)}:\s*$", line):
            inside = True
            continue
        if inside and re.match(r"^  \S", line):
            break
        if inside:
            out.append(line)
    return "\n".join(out)


def top_block(text, key):
    out, inside = [], False
    for line in text.splitlines():
        if re.match(rf"^{re.escape(key)}:", line):
            inside = True
            out.append(line)
            continue
        if inside and re.match(r"^\S", line) and not line.startswith("#"):
            break
        if inside:
            out.append(line)
    return "\n".join(out)


def trigger_block(text, event):
    out, inside = [], False
    for line in top_block(text, "on").splitlines()[1:]:
        if re.match(rf"^  {event}:", line):
            inside = True
            out.append(line)
            continue
        if inside and re.match(r"^  \S", line):
            break
        if inside:
            out.append(line)
    return "\n".join(out)


def release_candidate_jobs():
    text = read("release-candidate.yml")
    return [job for job in job_ids(text) if job != "required"]


def called_workflows():
    text = read("release-candidate.yml")
    files = []
    for job in release_candidate_jobs():
        match = re.search(r"uses:\s*\./\.github/workflows/([\w.-]+\.yml)", job_block(text, job))
        files.append(match.group(1) if match else None)
    return files


class GateScriptTest(unittest.TestCase):
    def run_gate(self, results, jobs=None, expected=None, allow=ALLOW_SKIPPED):
        expected = expected or list(results)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            workflow = root / "rc.yml"
            workflow.write_text("jobs:\n" + "".join(f"  {name}:\n    uses: ./x.yml\n" for name in expected) +
                                "  required:\n    needs: []\n")
            (root / "needs.json").write_text(json.dumps({name: {"result": value} for name, value in results.items()}))
            command = [sys.executable, str(SCRIPT), "--sha", SHA, "--needs", str(root / "needs.json"),
                       "--workflow", str(workflow)]
            if jobs is not None:
                (root / "jobs.jsonl").write_text("".join(json.dumps(job) + "\n" for job in jobs))
                command += ["--jobs", str(root / "jobs.jsonl")]
            for prefix in allow:
                command += ["--allow-skipped", prefix]
            return subprocess.run(command, capture_output=True, text=True)

    @staticmethod
    def job(workflow, name="core", conclusion="success", sha=SHA):
        return {"name": f"{workflow} / {name}", "conclusion": conclusion, "head_sha": sha, "status": "completed"}

    def all_success(self):
        return {"verify": "success", "release-gate": "success"}

    def all_jobs(self):
        return [self.job("verify"), self.job("release-gate"), {**self.job("required"), "name": "required (all workflows green on this SHA)",
                                                              "conclusion": None}]

    def test_every_workflow_and_job_green_on_the_same_sha_passes(self):
        result = self.run_gate(self.all_success(), self.all_jobs())
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"ALL REQUIRED WORKFLOWS PASSED for {SHA}", result.stdout)

    def test_green_needs_without_exact_sha_job_evidence_are_not_proof(self):
        result = self.run_gate(self.all_success())
        self.assertEqual(result.returncode, 1)
        self.assertIn("job evidence is required", result.stderr)
        self.assertNotIn("ALL REQUIRED WORKFLOWS PASSED", result.stdout)

    def test_empty_job_evidence_is_not_proof(self):
        result = self.run_gate(self.all_success(), [])
        self.assertEqual(result.returncode, 1)
        self.assertIn("no job was observed", result.stderr)

    def test_duplicate_workflow_declarations_fail(self):
        result = self.run_gate(self.all_success(), self.all_jobs(),
                               expected=["verify", "verify", "release-gate"])
        self.assertEqual(result.returncode, 1)
        self.assertIn("duplicate required workflow", result.stderr)

    def test_missing_or_duplicate_aggregator_declarations_fail(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            workflow = root / "rc.yml"
            needs = root / "needs.json"
            jobs = root / "jobs.jsonl"
            needs.write_text(json.dumps({name: {"result": result} for name, result in self.all_success().items()}))
            jobs.write_text("".join(json.dumps(job) + "\n" for job in self.all_jobs()))
            command = [sys.executable, str(SCRIPT), "--sha", SHA, "--needs", str(needs),
                       "--workflow", str(workflow), "--jobs", str(jobs)]
            for suffix in ("", "  required:\n  required:\n"):
                with self.subTest(suffix=suffix):
                    workflow.write_text("jobs:\n  verify:\n  release-gate:\n" + suffix)
                    result = subprocess.run(command, capture_output=True, text=True)
                    self.assertEqual(result.returncode, 1)
                    self.assertIn("exactly one required aggregator", result.stderr)

    def test_malformed_evidence_is_reported_without_traceback(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            workflow = root / "rc.yml"
            workflow.write_text("jobs:\n  verify:\n  required:\n")
            needs = root / "needs.json"
            jobs = root / "jobs.jsonl"
            command = [sys.executable, str(SCRIPT), "--sha", SHA, "--needs", str(needs),
                       "--workflow", str(workflow), "--jobs", str(jobs)]
            for raw, job_records in (
                ('{"verify":', ""),
                ('{"verify":{"result":"failure"},"verify":{"result":"success"}}', ""),
                ('{"verify":{"result":"success"}}', '{"name":'),
                ('{"verify":{"result":"success"}}', '{"name":"verify / core","name":"verify / other"}'),
            ):
                with self.subTest(raw=raw, job_records=job_records):
                    needs.write_text(raw)
                    jobs.write_text(job_records)
                    result = subprocess.run(command, capture_output=True, text=True)
                    self.assertEqual(result.returncode, 1)
                    self.assertIn("NOT PROVEN", result.stderr)
                    self.assertNotIn("Traceback", result.stderr)

    def test_a_skipped_workflow_is_not_a_pass(self):
        result = self.run_gate({**self.all_success(), "verify": "skipped"})
        self.assertEqual(result.returncode, 1)
        self.assertIn("`verify` finished as `skipped`", result.stderr)

    def test_a_cancelled_workflow_is_not_a_pass(self):
        result = self.run_gate({**self.all_success(), "release-gate": "cancelled"})
        self.assertEqual(result.returncode, 1)
        self.assertIn("`release-gate` finished as `cancelled`", result.stderr)

    def test_a_failed_workflow_is_not_a_pass(self):
        result = self.run_gate({**self.all_success(), "verify": "failure"})
        self.assertEqual(result.returncode, 1)

    def test_a_declared_workflow_missing_from_needs_fails(self):
        result = self.run_gate(self.all_success(), expected=["verify", "release-gate", "independent-consumers"])
        self.assertEqual(result.returncode, 1)
        self.assertIn("`independent-consumers` is declared but not aggregated", result.stderr)

    def test_a_need_the_workflow_does_not_declare_fails(self):
        result = self.run_gate({**self.all_success(), "stray": "success"}, expected=["verify", "release-gate"])
        self.assertEqual(result.returncode, 1)
        self.assertIn("`stray`, which the workflow does not declare", result.stderr)

    def test_no_needs_at_all_fails(self):
        self.assertEqual(self.run_gate({}, expected=["verify"]).returncode, 1)

    def test_a_job_that_ran_for_another_sha_fails_even_when_its_workflow_is_green(self):
        jobs = self.all_jobs()
        jobs[1] = self.job("release-gate", sha=OTHER_SHA)
        result = self.run_gate(self.all_success(), jobs)
        self.assertEqual(result.returncode, 1)
        self.assertIn(f"ran for {OTHER_SHA}, not {SHA}", result.stderr)

    def test_a_job_skipped_inside_a_green_workflow_fails(self):
        jobs = self.all_jobs() + [self.job("verify", "browser", "skipped")]
        result = self.run_gate(self.all_success(), jobs)
        self.assertEqual(result.returncode, 1)
        self.assertIn("`verify / browser` concluded `skipped`", result.stderr)

    def test_a_job_cancelled_inside_a_green_workflow_fails(self):
        jobs = self.all_jobs() + [self.job("verify", "browser", "cancelled")]
        self.assertEqual(self.run_gate(self.all_success(), jobs).returncode, 1)

    def test_an_explicitly_allowed_skipped_job_is_tolerated_and_nothing_else(self):
        allowed = self.job("worker-jobs-linux", "crypto-compile-repair", "skipped")
        results = {**self.all_success(), "worker-jobs-linux": "success"}
        jobs = self.all_jobs() + [self.job("worker-jobs-linux", "worker-jobs"), allowed]
        self.assertEqual(self.run_gate(results, jobs).returncode, 0)
        jobs[-1] = self.job("worker-jobs-linux", "worker-jobs-2", "skipped")
        self.assertEqual(self.run_gate(results, jobs).returncode, 1)

    def test_required_job_name_prefix_does_not_hide_a_failed_job(self):
        jobs = self.all_jobs() + [{**self.job("verify", conclusion="failure"), "name": "required-unexpected"}]
        result = self.run_gate(self.all_success(), jobs)
        self.assertEqual(result.returncode, 1)
        self.assertIn("required-unexpected", result.stderr)

    def test_allowed_skip_is_exact_and_cannot_be_the_only_job(self):
        results = {**self.all_success(), "worker-jobs-linux": "success"}
        allowed = self.job("worker-jobs-linux", "crypto-compile-repair", "skipped")
        result = self.run_gate(results, self.all_jobs() + [allowed])
        self.assertEqual(result.returncode, 1)
        self.assertIn("no successful job was observed for workflow `worker-jobs-linux`", result.stderr)
        suffix = self.job("worker-jobs-linux", "crypto-compile-repair-extra", "skipped")
        result = self.run_gate(results, self.all_jobs() + [self.job("worker-jobs-linux"), suffix])
        self.assertEqual(result.returncode, 1)
        self.assertIn("crypto-compile-repair-extra", result.stderr)

    def test_incomplete_and_malformed_job_records_fail_closed(self):
        for record in [
            None,
            {},
            {"name": 123},
            {**self.job("verify"), "status": "in_progress"},
            {**self.job("verify"), "head_sha": 123},
        ]:
            with self.subTest(record=record):
                result = self.run_gate(self.all_success(), self.all_jobs() + [record])
                self.assertEqual(result.returncode, 1)
                self.assertIn("NOT PROVEN", result.stderr)
                self.assertNotIn("Traceback", result.stderr)

    def test_a_workflow_that_ran_no_jobs_fails(self):
        jobs = [job for job in self.all_jobs() if not job["name"].startswith("release-gate")]
        result = self.run_gate(self.all_success(), jobs)
        self.assertEqual(result.returncode, 1)
        self.assertIn("no job was observed for workflow `release-gate`", result.stderr)


class WorkflowStructureTest(unittest.TestCase):
    def test_required_aggregates_exactly_the_declared_workflow_jobs(self):
        text = read("release-candidate.yml")
        needs = re.findall(r"^\s+- ([\w-]+)\s*$", re.search(r"needs:\n((?:\s+- [\w-]+\n)+)", job_block(text, "required") + "\n").group(1), re.M)
        self.assertEqual(sorted(needs), sorted(release_candidate_jobs()))

    def test_required_uses_the_gate_script_with_the_run_sha_and_the_api_job_list(self):
        block = job_block(read("release-candidate.yml"), "required")
        self.assertIn("if: ${{ always() }}", block)
        self.assertIn("scripts/release-candidate-required.py", block)
        self.assertIn('--sha "$GITHUB_SHA"', block)
        self.assertIn("--jobs", block)
        self.assertIn("gh api --paginate --slurp", block)
        self.assertIn("scripts/collect-rc-job-evidence.py", block)
        self.assertIn('--run-id "$GITHUB_RUN_ID" --attempt "$GITHUB_RUN_ATTEMPT"', block)
        self.assertIn("actions: read", block)
        self.assertNotIn("continue-on-error", block)
        self.assertNotIn("|| true", block)

    def test_every_release_candidate_job_calls_a_workflow_that_exists_and_accepts_workflow_call(self):
        for job, file in zip(release_candidate_jobs(), called_workflows()):
            with self.subTest(job=job):
                self.assertIsNotNone(file, f"{job} must call a local reusable workflow")
                self.assertTrue((WORKFLOWS / file).exists(), file)
                self.assertIn("workflow_call:", trigger_block(read(file), "workflow_call"), file)


    MANIFEST_LEGACY_MODULE = "porting.flaskbb.tests.test_post_order_manifest"
    MANIFEST_LEGACY_RUN = "python3 -W error::ResourceWarning -m unittest " + MANIFEST_LEGACY_MODULE
    MANIFEST_NEUTRAL_FILES = (
        "product/tests/fixtures/ordinary-receipt-ledger/manifest.test.mjs",
        "product/tests/fixtures/ordinary-receipt-ledger/targeted-manifest.test.mjs",
        "product/tests/fixtures/calibration-reference/reference-designations.test.mjs",
        "product/tests/fixtures/ordinary-receipt-ledger/review-envelope.test.mjs",
    )
    MANIFEST_NEUTRAL_RUN = "node --test " + " ".join(MANIFEST_NEUTRAL_FILES)

    def assert_receipt_manifest_lane_separation(self, candidate, historical, verify):
        self.assertIn("uses: ./.github/workflows/flaskbb-post-order.yml",
                      job_block(candidate, "flaskbb-post-order"))
        self.assertRegex(job_block(candidate, "required"), r"(?m)^\s+- flaskbb-post-order$")
        block = job_block(historical, "native-order")
        legacy = re.search(r"(?ms)^      - name: Verify historical source-order manifest compatibility\n(.*?)(?=^      - |\Z)", block)
        self.assertIsNotNone(legacy)
        self.assertEqual(legacy.group(1).rstrip(), "        run: " + self.MANIFEST_LEGACY_RUN)
        self.assertEqual(block.count(self.MANIFEST_LEGACY_MODULE), 1)
        # The existing legacy pure command must run on the runner's modern
        # Python immediately after checkout, before the upstream 3.8 setup.
        self.assertLess(block.index("Verify historical source-order manifest compatibility"), block.index("actions/setup-python@"))
        self.assertNotIn(self.MANIFEST_LEGACY_MODULE, verify)
        lines = verify.splitlines()
        starts = [i for i, line in enumerate(lines) if line == "node --test \\"]
        self.assertEqual(len(starts), 1)
        command = []
        for line in lines[starts[0]:]:
            command.extend(line.strip().rstrip("\\").split())
            if not line.endswith("\\"):
                break
        self.assertEqual(command[:2], ["node", "--test"])
        self.assertFalse(any(arg.startswith("--test-name-pattern") for arg in command))
        for path in self.MANIFEST_NEUTRAL_FILES:
            self.assertEqual(command.count(path), 1, path)
        # Both product Verify and the historical lane retain the exact
        # independent neutral semantic control suite, without a name filter.
        self.assertIn("        run: " + self.MANIFEST_NEUTRAL_RUN + "\n", block + "\n")

    def test_independent_native_receipt_migration_remains_in_the_required_order_lane(self):
        candidate = read("release-candidate.yml")
        historical = read("flaskbb-post-order.yml")
        self.assert_receipt_manifest_lane_separation(candidate, historical, (ROOT / "tools/verify.sh").read_text())
        block = job_block(historical, "native-order")
        step = re.search(r"(?m)^      - name:[^\n]+\n        id: active-native-ordering\n(?:        [^\n]+\n?)*", block)
        self.assertIsNotNone(step)
        command = step.group()
        self.assertIn("run: node --test --test-concurrency=1", command)
        self.assertNotIn("continue-on-error:", command)
        # The independent native intake lane conserves the former generic
        # ordering assertions; the exact historical installer scenario stays.
        self.assertNotIn("porting/flaskbb/tests/post-order-native.test.mjs", command)
        self.assertIn("AIP_BIN: ${{ github.workspace }}/target/debug/aip", command)
        self.assertIn("AIP_FLASKBB_TEST_PYTHON: ${{ runner.temp }}/flaskbb-ui/bin/python", command)
        for legacy in ("post-order-installer-native.test.mjs", "post-order-topic-projection.test.mjs",
                       "post-order-pointer.test.mjs", "aip-read.test.mjs"):
            self.assertEqual(command.count(f"porting/flaskbb/tests/{legacy}"), 1, legacy)
        for test in ("ordinary-uuid-intake-native.test.mjs", "ordinary-artifact-projection-native.test.mjs",
                     "ordinary-receipt-ledger-native.test.mjs", "ordinary-receipt-import-native.test.mjs",
                     "ordinary-depot-reconciliation-native.test.mjs", "ordinary-uuid-depot-import-native.test.mjs",
                     "ordinary-calibration-reference-native.test.mjs"):
            self.assertEqual(command.count(f"product/tests/{test}"), 1, test)
        review = re.search(r"(?m)^      - name: Verify independent receipt history review fixture\n        run: ([^\n]+)$", block)
        self.assertIsNotNone(review)
        for test in ("manifest.test.mjs", "targeted-manifest.test.mjs", "review-envelope.test.mjs"):
            self.assertEqual(review.group(1).count(f"product/tests/fixtures/ordinary-receipt-ledger/{test}"), 1, test)
        self.assertEqual(review.group(1).count("product/tests/fixtures/calibration-reference/reference-designations.test.mjs"), 1)

    def test_receipt_manifest_lane_separation_refuses_gate_loss(self):
        candidate = read("release-candidate.yml")
        historical = read("flaskbb-post-order.yml")
        verify = (ROOT / "tools/verify.sh").read_text()
        self.assert_receipt_manifest_lane_separation(candidate, historical, verify)
        legacy = "        run: " + self.MANIFEST_LEGACY_RUN
        controls = (
            (candidate.replace("      - flaskbb-post-order\n", ""), historical, verify),
            (candidate.replace("uses: ./.github/workflows/flaskbb-post-order.yml", "uses: ./.github/workflows/flaskbb-parity.yml"), historical, verify),
            (candidate, historical.replace(legacy, legacy + " -k one"), verify),
            (candidate, historical.replace(legacy, "        if: false\n" + legacy), verify),
            (candidate, historical.replace(legacy, "        continue-on-error: true\n" + legacy), verify),
            (candidate, historical.replace(legacy, "        run: echo skipped"), verify),
            (candidate, historical, verify.replace(self.MANIFEST_NEUTRAL_FILES[-1], "product/tests/final17-t1-probes.test.mjs")),
            (candidate, historical, verify + "\n" + self.MANIFEST_LEGACY_RUN),
        )
        for index, control in enumerate(controls):
            with self.subTest(control=index), self.assertRaises(AssertionError):
                self.assert_receipt_manifest_lane_separation(*control)

    def test_tag_publication_requires_both_fixed_sha_workflows_before_publish_output(self):
        block = job_block(read("release.yml"), "verify")
        self.assertIn('--workflow aip-release-gate.yml --commit "$GITHUB_SHA"', block)
        self.assertIn('--workflow release-candidate.yml --commit "$GITHUB_SHA"', block)
        self.assertEqual(block.count("--event workflow_dispatch --status success"), 2)
        self.assertIn('python3 scripts/require-release-evidence.py --sha "$GITHUB_SHA"', block)
        self.assertIn("--config product/release.config.json", block)
        self.assertLess(block.index("scripts/require-release-evidence.py"), block.index("publish=true"))
        self.assertIn("publish=false", block)
        self.assertIn("set -euo pipefail", block)

    def test_no_called_workflow_can_publish_or_tag(self):
        for file in set(called_workflows()) | {"release-candidate.yml"}:
            text = "\n".join(line for line in read(file).splitlines() if not line.lstrip().startswith("#"))
            for pattern in PUBLISH_PATTERNS:
                with self.subTest(file=file, pattern=pattern):
                    self.assertIsNone(re.search(pattern, text), f"{file} contains a publishing step: {pattern}")
        self.assertNotIn("release.yml", called_workflows())

    def test_a_release_candidate_run_checks_out_the_candidate_sha_only(self):
        for file in set(called_workflows()):
            text = read(file)
            for ref in re.findall(r"^\s+ref:\s*(.+)$", text, re.M):
                with self.subTest(file=file):
                    if ref.strip() == "${{ env.TARGET_SHA }}":
                        # Only acceptable when TARGET_SHA is the caller's SHA unless a core_sha input overrides it, and the
                        # release candidate never passes that input.
                        self.assertIn("TARGET_SHA: ${{ inputs.core_sha || github.sha }}", text)
                        self.assertNotIn("core_sha", job_block(read("release-candidate.yml"), "independent-consumers"))
                    else:
                        self.assertEqual(ref.strip(), "${{ github.sha }}", f"{file} pins a checkout ref other than the candidate")

    def test_development_workflows_are_manual_and_required_workflows_are_callable(self):
        for file in sorted(set(called_workflows())):
            with self.subTest(file=file):
                text = read(file)
                self.assertTrue(trigger_block(text, "workflow_dispatch"))
                self.assertTrue(trigger_block(text, "workflow_call"))
        for path in sorted(WORKFLOWS.glob("*.yml")):
            with self.subTest(file=path.name):
                text = path.read_text()
                self.assertFalse(trigger_block(text, "pull_request"))
                if path.name not in {"release.yml", "release-candidate.yml"}:
                    self.assertFalse(trigger_block(text, "push"))
                    self.assertTrue(trigger_block(text, "workflow_dispatch"))
                else:
                    self.assertNotRegex(trigger_block(text, "push"), r"branches:.*\bmain\b")

    def test_reusable_and_dispatched_runs_keep_distinct_concurrency_lanes(self):
        # Preserve existing concurrency behavior; manual and reusable RC runs must never
        # be cancelled by the legacy rolling-main or PR lane.
        main = "github.event_name == 'push' && github.ref == 'refs/heads/main'"
        group = ("${{ " + main + " && 'push-main' || github.event_name == 'pull_request' "
                 "&& format('pr-{0}', github.ref) || format('run-{0}-{1}', github.run_id, github.run_attempt) }}")
        keep_running_pr = {"verify.yml", "flaskbb-parity.yml", "flaskbb-post-order.yml"}
        prefixes = set()
        for file in sorted(set(called_workflows()) - NO_CONCURRENCY_LANE):
            block = top_block(read(file), "concurrency")
            with self.subTest(file=file):
                match = re.search(r"(?m)^  group: ([a-z0-9-]+)-\$\{\{ github\.workflow \}\}-(.+)$", block)
                self.assertIsNotNone(match, block)
                self.assertNotIn(match.group(1), prefixes, "each workflow needs its own lane")
                prefixes.add(match.group(1))
                self.assertEqual(match.group(2), group)
                cancel = main if file in keep_running_pr else main + " || github.event_name == 'pull_request'"
                self.assertIn("  cancel-in-progress: ${{ " + cancel + " }}", block)

    def test_release_candidate_stays_sha_pinned_and_outside_the_rolling_main_lane(self):
        candidate = read("release-candidate.yml")
        # Manual only: neither a release/** branch push nor a tag push starts a candidate, so every candidate is a decision about one SHA.
        self.assertEqual(trigger_block(candidate, "push"), "")
        self.assertEqual(trigger_block(candidate, "schedule"), "")
        self.assertTrue(trigger_block(candidate, "workflow_dispatch"))
        self.assertNotIn("release/**", top_block(candidate, "on"))
        block = top_block(candidate, "concurrency")
        self.assertIn("group: release-candidate-${{ github.sha }}", block)
        self.assertIn("cancel-in-progress: false", block)
        self.assertNotIn("concurrency:", read("independent-consumer-rc.yml"))

    def test_every_continue_on_error_step_is_aggregated_into_a_failing_final_step(self):
        for path in sorted(WORKFLOWS.glob("*.yml")):
            text = path.read_text()
            steps = re.split(r"(?m)^      - ", text)
            masked = [step for step in steps if re.search(r"^\s+continue-on-error:\s*true", step, re.M)]
            for step in masked:
                step_id = re.search(r"^\s+id:\s*([\w-]+)", step, re.M)
                with self.subTest(file=path.name, step=step.splitlines()[0]):
                    self.assertIsNotNone(step_id, "a continue-on-error step needs an id so its outcome can be checked")
                    final = [s for s in steps if "if: ${{ always() }}" in s and f"steps.{step_id.group(1)}.outcome" in s]
                    self.assertTrue(final, f"{path.name}: outcome of {step_id.group(1)} is never re-checked, so its failure is masked")
                    self.assertIn("sys.exit(1 if failed else 0)", final[0])


class ReleaseCandidateCompositionTest(unittest.TestCase):
    """The set a candidate must prove is a decision (FINAL-18 decisions 2 and 4), so it is pinned by name."""
    REQUIRED = ["verify", "release-gate", "database-contracts", "worker-jobs-linux", "cgroup", "flaskbb-parity", "flaskbb-post-order",
                "deploy-checks", "dependencies", "app-packages", "brokers", "object-storage", "sdk-semantic-e2e", "semantic-conformance",
                "macos-platform-tests", "independent-consumers", "concurrency-contracts", "ops-gaps", "exec-resources", "user-oauth"]

    def test_the_required_set_is_exactly_the_decided_one(self):
        self.assertEqual(sorted(release_candidate_jobs()), sorted(self.REQUIRED))

    def test_exec_resources_and_user_oauth_are_called_by_their_own_workflow_files(self):
        text = read("release-candidate.yml")
        for name in ("exec-resources", "user-oauth"):
            with self.subTest(job=name):
                self.assertIn(f"uses: ./.github/workflows/{name}.yml", job_block(text, name))
                self.assertIn(f"- {name}\n", text.split("  required:")[1])

    def test_release_candidate_has_no_automatic_trigger(self):
        triggers = top_block(read("release-candidate.yml"), "on")
        for event in ("push", "pull_request", "pull_request_target", "schedule", "workflow_run", "release", "create"):
            with self.subTest(event=event):
                self.assertEqual(trigger_block(read("release-candidate.yml"), event), "")
        self.assertIn("workflow_dispatch:", triggers)
        self.assertNotIn("tags:", triggers)
        self.assertNotIn("branches:", triggers)


class RustToolchainPinTest(unittest.TestCase):
    """FINAL-18 decision 3: one exact Rust version, in rust-toolchain.toml, followed by every workflow and gate script."""
    SCRIPT = ROOT / "scripts/rust-toolchain.sh"

    def pinned(self):
        match = re.search(r'(?m)^channel\s*=\s*"([^"]+)"', (ROOT / "rust-toolchain.toml").read_text())
        self.assertIsNotNone(match, "rust-toolchain.toml has no channel")
        return match.group(1)

    def run_script(self, *args, path_first=None, root=None):
        env = {**os.environ}
        if path_first:
            env["PATH"] = f"{path_first}{os.pathsep}{env['PATH']}"
        script = (root / "scripts/rust-toolchain.sh") if root else self.SCRIPT
        return subprocess.run(["bash", str(script), *args], capture_output=True, text=True, env=env)

    def stub_rustc(self, banner):
        directory = Path(tempfile.mkdtemp())
        self.addCleanup(lambda: __import__("shutil").rmtree(directory, ignore_errors=True))
        stub = directory / "rustc"
        stub.write_text(f"#!/bin/sh\necho '{banner}'\n")
        stub.chmod(0o755)
        return directory

    def test_the_pin_is_an_exact_release_with_the_lint_components(self):
        self.assertRegex(self.pinned(), r"^\d+\.\d+\.\d+$")
        text = (ROOT / "rust-toolchain.toml").read_text()
        self.assertRegex(text, r'components\s*=\s*\[[^\]]*"clippy"')
        self.assertRegex(text, r'components\s*=\s*\[[^\]]*"rustfmt"')
        self.assertEqual(self.run_script("version").stdout.strip(), self.pinned())

    def test_no_workflow_follows_a_moving_toolchain(self):
        moving = [r"rustup\s+update", r"rustup\s+default\s+stable", r"toolchain\s+install\s+stable", r"dtolnay/rust-toolchain",
                  r"actions-rs/", r"rustup\s+component\s+add", r"RUST_VERSION", r"rust:latest", r"rust:1-"]
        for path in sorted(WORKFLOWS.glob("*.yml")):
            text = "\n".join(line for line in path.read_text().splitlines() if not line.lstrip().startswith("#"))
            for pattern in moving:
                with self.subTest(file=path.name, pattern=pattern):
                    self.assertIsNone(re.search(pattern, text), f"{path.name} selects a Rust toolchain outside rust-toolchain.toml")

    def test_every_job_that_builds_rust_installs_the_pinned_toolchain_after_checkout(self):
        build = re.compile(r"\bcargo\s+(?:test|build|clippy|fmt|run|install|audit|deny)\b|\bscripts/(?:run-concurrency-probes|release-gate|verify-head)\.sh")
        for path in sorted(WORKFLOWS.glob("*.yml")):
            text = path.read_text()
            if "release-candidate" in path.name:
                continue
            for job in job_ids(text):
                steps = re.split(r"(?m)^      - ", job_block(text, job))
                installs = [step for step in steps if "scripts/rust-toolchain.sh install" in step]
                uses_cargo = [step for step in steps if build.search(step)]
                with self.subTest(file=path.name, job=job):
                    if not uses_cargo:
                        continue
                    self.assertTrue(installs, f"{path.name}/{job} runs cargo but never installs the pinned toolchain")
                    first_install = next(i for i, step in enumerate(steps) if "scripts/rust-toolchain.sh install" in step)
                    first_checkout = next((i for i, step in enumerate(steps) if "actions/checkout" in step), None)
                    self.assertIsNotNone(first_checkout)
                    self.assertLess(first_checkout, first_install, "the script lives in the checkout")
                    first_cargo = next(i for i, step in enumerate(steps) if build.search(step) and "rust-toolchain.sh install" not in step.split("\n", 1)[0])
                    self.assertLessEqual(first_install, first_cargo, f"{path.name}/{job} builds before it installs the toolchain")

    def test_the_gate_scripts_record_and_enforce_the_pinned_version(self):
        self.assertIn("scripts/rust-toolchain.sh check", (ROOT / "tools/verify.sh").read_text())
        self.assertIn("scripts/rust-toolchain.sh check", (ROOT / "scripts/release-gate.sh").read_text())

    def test_check_passes_only_for_the_pinned_rustc(self):
        ok = self.run_script("check", path_first=self.stub_rustc(f"rustc {self.pinned()} (abcdef 2026-01-01)"))
        self.assertEqual(ok.returncode, 0, ok.stderr)
        self.assertIn(f"pinned {self.pinned()}", ok.stdout)
        for banner in ("rustc 1.98.1 (48a229cea 2026-09-01)", f"rustc {self.pinned()}0 (x 2026-01-01)", "rustc 0.0.0 (x 2026-01-01)"):
            with self.subTest(banner=banner):
                bad = self.run_script("check", path_first=self.stub_rustc(banner))
                self.assertNotEqual(bad.returncode, 0, bad.stdout)
                self.assertIn("not the version pinned", bad.stderr)

    def test_a_floating_channel_is_rejected(self):
        for channel in ("stable", "1.101", "nightly-2026-12-01", ""):
            with self.subTest(channel=channel), tempfile.TemporaryDirectory() as tmp:
                root = Path(tmp)
                (root / "scripts").mkdir()
                (root / "scripts/rust-toolchain.sh").write_text(self.SCRIPT.read_text())
                (root / "rust-toolchain.toml").write_text(f'[toolchain]\nchannel = "{channel}"\n')
                result = self.run_script("version", root=root)
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("exact release", result.stderr)


class ContractWiringTest(unittest.TestCase):
    """B-05, B-06, F-05: tests that exist but ran nowhere are tied to a workflow, and the split is checked for drift."""

    def probe_lists(self):
        out = subprocess.run(["bash", str(ROOT / "scripts/run-concurrency-probes.sh"), "--list"],
                             capture_output=True, text=True, check=True).stdout
        lists = {"stable": [], "exploratory": []}
        for line in out.splitlines():
            kind, name = line.split()
            lists[kind].append(name)
        return lists

    def test_every_ignored_concurrency_probe_is_classified_stable_or_exploratory_exactly_once(self):
        source = (ROOT / "spikes/spike-v6-transport/tests/concurrency_probe_http.rs").read_text()
        ignored = re.findall(r"#\[ignore[^\n]*\]\nasync fn (\w+)", source)
        lists = self.probe_lists()
        self.assertTrue(ignored, "no ignored probes detected; the source selector may have drifted")
        self.assertEqual(sorted(lists["stable"] + lists["exploratory"]), sorted(ignored))
        self.assertFalse(set(lists["stable"]) & set(lists["exploratory"]))
        # The task's stable set: f1, i1-i5, n1, e1-e5. a1-a5 stay exploratory.
        self.assertEqual(sorted(name.split("_")[0] for name in lists["stable"]),
                         sorted(["f1", "n1", *(f"i{n}" for n in range(1, 6)), *(f"e{n}" for n in range(1, 6))]))
        self.assertEqual(lists["exploratory"].count("e6_saturated_replay_latency_by_database_round_trip"), 1)

    def test_stable_probes_are_required_and_exploratory_probes_are_not(self):
        self.assertIn("concurrency-contracts", release_candidate_jobs())
        self.assertIn("run-concurrency-probes.sh stable", read("concurrency-contracts.yml"))
        exploration = read("concurrency-exploration.yml")
        self.assertNotIn("concurrency-exploration.yml", called_workflows())
        self.assertNotIn("workflow_call:", exploration)
        self.assertIn("schedule:", exploration)
        self.assertIn("workflow_dispatch:", exploration)

    def test_macos_only_test_files_run_in_the_macos_workflow(self):
        macos = read("macos-platform-tests.yml")
        test_files = list((ROOT / "spikes/spike-v6-transport/tests").glob("*.rs"))
        gated = {path.stem for path in test_files if path.read_text().lstrip().startswith("#![cfg(target_os = \"macos\")]")}
        gated |= {path.stem for path in test_files if re.search(r"#\[cfg\(target_os = \"macos\"\)\]", path.read_text())}
        self.assertTrue(gated, "no macOS-only test target or in-file macOS cfg test detected")
        verify_head = (ROOT / "scripts/verify-head.sh").read_text()
        for stem in sorted(gated):
            with self.subTest(test_file=stem):
                self.assertRegex(macos, rf"--test {stem}\b", f"{stem}.rs compiles only for macOS and no macOS job runs it")
                self.assertRegex(verify_head, rf"--test {stem}\b", f"verify-head's macOS path does not run {stem}.rs")

    def test_default_verify_runs_all_v6_regression_targets(self):
        workflow = read("verify.yml")
        core = workflow.split("  core:\n", 1)[1]
        self.assertIn("bash tools/verify.sh", core)
        verify = (ROOT / "tools/verify.sh").read_text()
        self.assertRegex(verify, r'for engine in [^\n]*spike-v6-transport')
        self.assertIn('cargo test --manifest-path "spikes/$engine/Cargo.toml" --locked --target-dir target --no-fail-fast', verify)


class FinalTestWiringTest(unittest.TestCase):
    """FINAL-18: the tests the 1.0 final work added run in tools/verify.sh or in a workflow the release candidate calls."""
    # Rust test files whose tests are `#[ignore]` run only where a workflow names them; the rest ride on the default cargo test of
    # tools/verify.sh (workspace crates and the engine crates in its loop).
    RUST_TESTS = {
        "crates/aip-cli/tests": ["adapter_differential", "deployed_facts", "migration_scenarios", "preflight", "mysql_graceful_shutdown"],
        "crates/aip-migrate/tests": ["large_backfill", "mid_ddl_interruption"],
        "spikes/spike-v4-worker/tests": ["abi_contract", "abi_protocol"],
        "spikes/spike-v5-sdk/tests": ["canonical_contract", "canonical_golden", "language_compat_golden", "legacy_fingerprint_golden"],
        "spikes/spike-v6-transport/tests": ["capabilities_canonical", "create_time_url_http", "db_budget", "extension_actor_http",
                                            "final_object_revoke", "graceful_shutdown", "read_extension_diagnostics_http",
                                            "wire_value_parity", "write_extension_call_limit_http"],
    }
    SCRIPT_TESTS = ["adopt-existing-db.test.mjs", "capabilities-canonical.test.mjs", "doc-drift.test.mjs", "final-authz-declarative.test.mjs",
                    "final-authz-lifecycle.test.mjs", "final-flow-approval-restart.test.mjs", "final-flow-external-effect.test.mjs",
                    "final-flow-file-permission.test.mjs", "final-flow-job-events.test.mjs", "final-flow-outbox-delivery.test.mjs",
                    "final17-t1-probes.test.mjs", "ops06-graceful-shutdown.test.mjs", "python-type-rejection.test.mjs",
                    "wire-error-retry-parity.test.mjs", "python_sdk_read_rows_test.py"]

    def required_text(self):
        files = set(called_workflows()) | {"release-candidate.yml"}
        return "\n".join(read(file) for file in sorted(files)), (ROOT / "tools/verify.sh").read_text()

    def test_every_final_rust_test_runs_in_the_default_verify_or_is_named_by_a_required_workflow(self):
        workflows, verify = self.required_text()
        self.assertIn("cargo test --workspace --locked", verify)
        for directory, stems in self.RUST_TESTS.items():
            for stem in stems:
                with self.subTest(test=f"{directory}/{stem}"):
                    path = ROOT / directory / f"{stem}.rs"
                    self.assertTrue(path.exists(), f"{path} is listed here but does not exist; update this list")
                    if "#[ignore" in path.read_text():
                        self.assertRegex(workflows, rf"--test {stem}\b", f"{stem} is #[ignore]d and no required workflow runs it")
                    elif directory.startswith("spikes/"):
                        engine = directory.split("/")[1]
                        self.assertRegex(verify, rf"for engine in [^\n]*\b{engine}\b", f"{engine} tests are not in verify.sh's engine loop")

    def test_every_final_script_test_is_named_by_verify_or_a_required_workflow(self):
        workflows, verify = self.required_text()
        for name in self.SCRIPT_TESTS:
            with self.subTest(test=name):
                self.assertTrue((ROOT / "product/tests" / name).exists(), f"{name} is listed here but does not exist; update this list")
                stem = name.rsplit(".test.mjs", 1)[0] if name.endswith(".test.mjs") else name.rsplit(".py", 1)[0]
                self.assertTrue(name in verify or name in workflows or stem in verify or stem in workflows,
                                f"{name} runs in neither tools/verify.sh nor a workflow the release candidate calls")

    def test_python_worker_tests_do_not_run_on_a_python_older_than_the_worker_minimum(self):
        # The Python worker runs `python3 -P` (3.11+). flaskbb-post-order sets up Python 3.8 for the upstream oracle, which puts it first on
        # PATH, so its worker tests must name the system interpreter (found by the first dispatch of the pinned-toolchain change).
        for file in sorted(set(called_workflows())):
            text = read(file)
            match = re.search(r"python-version:\s*'?(\d+)\.(\d+)", text)
            if not match or (int(match.group(1)), int(match.group(2))) >= (3, 11):
                continue
            for step in re.split(r"(?m)^      - ", text):
                if "spikes/spike-v4-worker" in step and re.search(r"cargo test[^\n]*--test write_read_in_transaction", step):
                    with self.subTest(file=file, step=step.splitlines()[0]):
                        self.assertIn("AIP_TEST_WORKER_PYTHON:", step)

    def test_a_piped_test_command_cannot_hide_its_failure(self):
        # `cargo test ... | grep ...` reports grep's status, which is 0 when it matches `test result: FAILED`. GitHub's default `bash -e`
        # has no pipefail, so a step that pipes a test command needs `pipefail` (or PIPESTATUS) in the same step.
        piped = re.compile(r"^\s*(?:[A-Z_]+=\S+\s+)*(?:cargo test|node --test|python3? (?:-\S+ )*-m unittest)\b[^\n|]*\|\s*(?:grep|tee|tail|head|cat|sed|awk)\b", re.M)
        for file in sorted(set(called_workflows())):
            for step in re.split(r"(?m)^      - ", read(file)):
                step = "\n".join(line for line in step.splitlines() if not line.lstrip().startswith("#"))
                match = piped.search(step)
                if match:
                    with self.subTest(file=file, step=step.splitlines()[0]):
                        self.assertTrue("pipefail" in step or "PIPESTATUS" in step, f"{file}: `{match.group(0).strip()[:90]}` can report success for a failed test")


class EntryPointTest(unittest.TestCase):
    """scripts/verify-head.sh records the SHA it ran on and never reports a pass for work it did not do (F-02)."""
    SCRIPT = ROOT / "scripts/verify-head.sh"

    def git(self, root, *args):
        return subprocess.run(["git", "-C", str(root), *args], capture_output=True, text=True, check=True).stdout.strip()

    def scratch_repo(self, directory, dirty=False):
        root = Path(directory) / "repo"
        (root / "scripts").mkdir(parents=True)
        for name in ("scripts/verify-head.sh", "scripts/release-candidate-required.py"):
            (root / name).write_text((ROOT / name).read_text())
        self.git(root, "init", "-q")
        self.git(root, "-c", "user.name=t", "-c", "user.email=t@t", "add", "-A")
        self.git(root, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "scratch")
        if dirty:
            (root / "uncommitted").write_text("x")
        return root

    def run_script(self, root, *args, env=None):
        full = {**os.environ, **(env or {})}
        full.pop("GITHUB_SHA", None) if not env or "GITHUB_SHA" not in env else None
        return subprocess.run(["bash", str(root / "scripts/verify-head.sh"), *args], capture_output=True, text=True, env=full)

    def test_dry_run_names_the_sha_plans_every_step_and_executes_nothing(self):
        with tempfile.TemporaryDirectory() as directory:
            root, out = self.scratch_repo(directory), Path(directory) / "out"
            result = self.run_script(root, "--dry-run", "--out", str(out))
            sha = self.git(root, "rev-parse", "HEAD")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f"sha={sha}", result.stdout)
            self.assertIn("VERDICT: NOT RUN", result.stdout)
            self.assertNotIn("PROVEN", result.stdout)
            self.assertEqual(sorted(path.name for path in (out / "logs").iterdir()), [], "a dry run must not run any step")
            record = json.loads((out / "result.json").read_text())
            self.assertEqual((record["sha"], record["dry_run"], record["proven"]), (sha, True, False))
            self.assertTrue(all(step["status"] == "NOT RUN" for step in record["steps"]))

    def test_a_passing_run_records_the_sha_and_is_proven_only_when_clean(self):
        with tempfile.TemporaryDirectory() as directory:
            root, out = self.scratch_repo(directory), Path(directory) / "out"
            result = self.run_script(root, "--stage", "fast", "--only", "scripts-syntax", "--out", str(out))
            sha = self.git(root, "rev-parse", "HEAD")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn(f"VERDICT: PROVEN for {sha}", result.stdout)
            record = json.loads((out / "result.json").read_text())
            self.assertEqual((record["sha"], record["dirty"], record["proven"]), (sha, False, True))
        with tempfile.TemporaryDirectory() as directory:
            root, out = self.scratch_repo(directory, dirty=True), Path(directory) / "out"
            result = self.run_script(root, "--stage", "fast", "--only", "scripts-syntax", "--out", str(out))
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("PASSED ON A DIRTY TREE", result.stdout)
            self.assertFalse(json.loads((out / "result.json").read_text())["proven"])


    def test_machine_receipt_names_scope_and_does_not_overclaim_regression(self):
        cases = (
            (("--dry-run",), {}, "all-stages", None, False, False),
            (("--dry-run", "--stage", "fast"), {}, "stage", None, False, False),
            (("--dry-run", "--stage", "heavy", "--with-release-gate"), {}, "stage", None, True, False),
            (("--dry-run", "--only", "release-gate", "--with-release-gate"), {}, "single-step", "release-gate", True, False),
            (("--dry-run", "--skip-provenance-unit"),
             {"GITHUB_ACTIONS": "true", "PROVENANCE_UNIT_RUNS_IN_INDEPENDENT_CONSUMERS": "true"},
             "all-stages", None, False, True),
            (("--only", "scripts-syntax"), {}, "single-step", "scripts-syntax", False, False),
        )
        for args, env, scope, requested_step, release_gate, delegated in cases:
            with self.subTest(args=args), tempfile.TemporaryDirectory() as directory:
                root, out = self.scratch_repo(directory), Path(directory) / "out"
                result = self.run_script(root, *args, "--out", str(out), env=env)
                self.assertEqual(result.returncode, 0, result.stderr)
                record = json.loads((out / "result.json").read_text())
                self.assertEqual(record["scope"], scope)
                self.assertEqual(record["requested_step"], requested_step)
                self.assertEqual(record["release_gate_requested"], release_gate)
                self.assertEqual(record["provenance_delegated"], delegated)
                self.assertFalse(record["full_local_regression_proven"])
                self.assertFalse(record["release_gate_step_proven"])
                self.assertEqual(record["proven"], "--dry-run" not in args)
                if delegated:
                    self.assertNotIn("provenance-unit", [step["name"] for step in record["steps"]])

    def test_repeated_only_executes_distinct_selected_steps_in_canonical_order(self):
        with tempfile.TemporaryDirectory() as directory:
            root, out = self.scratch_repo(directory), Path(directory) / "out"
            # A scratch repository can pass syntax but must fail workflow-structure.
            # Reverse request order must not change canonical execution order.
            result = self.run_script(root, "--only", "workflow-structure", "--only", "scripts-syntax", "--out", str(out))
            self.assertEqual(result.returncode, 1, result.stdout)
            record = json.loads((out / "result.json").read_text())
            self.assertEqual(record["scope"], "selected-steps")
            self.assertIsNone(record["requested_step"])
            self.assertEqual(record["requested_steps"], ["workflow-structure", "scripts-syntax"])
            self.assertEqual([(step["name"], step["status"]) for step in record["steps"]],
                             [("scripts-syntax", "PASS"), ("workflow-structure", "FAIL")])
            self.assertFalse(record["proven"])
            self.assertFalse(record["full_local_regression_proven"])
            self.assertFalse(record["release_gate_step_proven"])
            self.assertEqual(len(list((out / "logs").iterdir())), 2)

    def test_grouped_only_dry_run_and_invalid_selectors_never_claim_execution(self):
        with tempfile.TemporaryDirectory() as directory:
            root, out = self.scratch_repo(directory), Path(directory) / "out"
            result = self.run_script(root, "--dry-run", "--only", "versions", "--only", "scripts-syntax", "--out", str(out))
            self.assertEqual(result.returncode, 0, result.stderr)
            record = json.loads((out / "result.json").read_text())
            self.assertEqual(record["scope"], "selected-steps")
            self.assertEqual(record["requested_steps"], ["versions", "scripts-syntax"])
            self.assertEqual([(s["name"], s["status"]) for s in record["steps"]],
                             [("scripts-syntax", "NOT RUN"), ("versions", "NOT RUN")])
            self.assertFalse(record["proven"])
            self.assertFalse(record["full_local_regression_proven"])
            self.assertEqual(list((out / "logs").iterdir()), [])
        for invalid, message in (("scripts-syntax", "duplicate --only step"),
                                 ("not-a-step", "unknown --only step"),
                                 ("release-gate", "unknown --only step")):
            with self.subTest(invalid=invalid), tempfile.TemporaryDirectory() as directory:
                root, out = self.scratch_repo(directory), Path(directory) / "out"
                result = self.run_script(root, "--only", "scripts-syntax", "--only", invalid, "--out", str(out))
                self.assertEqual(result.returncode, 2, result.stdout)
                self.assertIn(message, result.stderr)
                self.assertFalse((out / "result.json").exists())
                self.assertFalse(any((out / "logs").glob("*.log")))

    def test_a_failing_step_fails_the_run_and_is_not_proven(self):
        with tempfile.TemporaryDirectory() as directory:
            root, out = self.scratch_repo(directory), Path(directory) / "out"
            # The scratch repo has no product/tests, so the workflow-structure step cannot pass.
            result = self.run_script(root, "--stage", "fast", "--only", "workflow-structure", "--out", str(out))
            self.assertEqual(result.returncode, 1, result.stdout)
            self.assertIn("FAIL  [fast] workflow-structure", result.stdout)
            self.assertIn("NOT PROVEN", result.stdout)
            self.assertFalse(json.loads((out / "result.json").read_text())["proven"])

    def test_heavy_refuses_a_dirty_tree_and_a_checkout_that_is_not_the_workflow_sha(self):
        with tempfile.TemporaryDirectory() as directory:
            root = self.scratch_repo(directory, dirty=True)
            result = self.run_script(root, "--stage", "heavy", "--out", str(Path(directory) / "out"))
            self.assertEqual(result.returncode, 2)
            self.assertIn("would not prove HEAD", result.stderr)
        with tempfile.TemporaryDirectory() as directory:
            root = self.scratch_repo(directory)
            result = self.run_script(root, "--dry-run", "--out", str(Path(directory) / "out"), env={"GITHUB_SHA": "c" * 40})
            self.assertEqual(result.returncode, 2)
            self.assertIn("is not the SHA this workflow runs for", result.stderr)

    def test_the_plan_only_names_files_that_exist_and_never_publishes(self):
        plan = subprocess.run(["bash", str(self.SCRIPT), "--list", "--with-release-gate"], capture_output=True, text=True, check=True).stdout
        self.assertIn("release-gate", plan)
        for path in set(re.findall(r"(?:scripts|tools|product|spikes|crates)/[\w./-]+\.(?:sh|mjs|py|toml)", plan)):
            self.assertTrue((ROOT / path).exists(), f"the plan names {path}, which does not exist")
        for pattern in PUBLISH_PATTERNS[:-1]:
            self.assertIsNone(re.search(pattern, self.SCRIPT.read_text()), pattern)

    def test_capability_audit_is_a_required_fast_step_and_rejects_dangling_ids(self):
        audit = Path("plan-docs/backend-capability")
        report = audit / "checklist-progress.mjs"
        ledger = audit / "framework-completeness-checklist-2026-12-06.md"
        with tempfile.TemporaryDirectory() as directory:
            root = self.scratch_repo(directory)
            (root / audit).mkdir(parents=True)
            for path in (report, ledger):
                (root / path).write_text((ROOT / path).read_text())
            self.git(root, "add", "-A")
            self.git(root, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "audit")
            plan = self.run_script(root, "--stage", "fast", "--list")
            self.assertEqual(plan.returncode, 0, plan.stderr)
            self.assertEqual(sum("capability-audit" in line for line in plan.stdout.splitlines()), 1)
            self.assertIn(str(report), plan.stdout)
            out = Path(directory) / "good"
            result = self.run_script(root, "--stage", "fast", "--only", "capability-audit", "--out", str(out))
            self.assertEqual(result.returncode, 0, result.stderr)
            record = json.loads((out / "result.json").read_text())
            self.assertTrue(record["proven"])
            self.assertEqual([(step["name"], step["status"]) for step in record["steps"]], [("capability-audit", "PASS")])
            original = (root / ledger).read_text()
            broken, count = re.subn(r"(?m)^([|] A01 [|].*?[|] )DATA-20/21,", r"\g<1>DATA-99,", original, count=1)
            self.assertEqual(count, 1, "fixture must actually corrupt one historical mapping")
            (root / ledger).write_text(broken)
            self.git(root, "add", "-A")
            self.git(root, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "dangling work ID")
            out = Path(directory) / "bad"
            result = self.run_script(root, "--stage", "fast", "--only", "capability-audit", "--out", str(out))
            self.assertEqual(result.returncode, 1, result.stdout)
            self.assertIn("Unknown mapped work ID: DATA-99", result.stderr)
            self.assertFalse(json.loads((out / "result.json").read_text())["proven"])

    def test_provenance_contract_runs_once_in_the_fast_path(self):
        plan = subprocess.run(["bash", str(self.SCRIPT), "--list"], capture_output=True, text=True, check=True).stdout
        test_path = "verification/1.0-consumers/test_provenance.py"
        self.assertIn(test_path, plan)
        skipped_env = {**os.environ, "GITHUB_ACTIONS": "true", "PROVENANCE_UNIT_RUNS_IN_INDEPENDENT_CONSUMERS": "true"}
        skipped_plan = subprocess.run(["bash", str(self.SCRIPT), "--list", "--skip-provenance-unit"],
                                      capture_output=True, text=True, env=skipped_env, check=True).stdout
        self.assertNotIn(test_path, skipped_plan)
        rejected_env = {**os.environ, "GITHUB_ACTIONS": "false", "PROVENANCE_UNIT_RUNS_IN_INDEPENDENT_CONSUMERS": "false"}
        rejected = subprocess.run(["bash", str(self.SCRIPT), "--list", "--skip-provenance-unit"],
                                  capture_output=True, text=True, env=rejected_env)
        self.assertEqual(rejected.returncode, 2)
        self.assertIn("reserved for the Release Candidate Verify call", rejected.stderr)
        verify = read("verify.yml")
        candidate = read("release-candidate.yml")
        consumer = read("independent-consumer-rc.yml")
        self.assertIn("--skip-provenance-unit", verify)
        self.assertIn("provenance_unit_runs_in_independent_consumers: true", candidate)
        self.assertEqual(consumer.count(test_path), 1, "the RC caller skips the fast copy; the required consumer job runs this suite once")

    def test_verify_sh_runs_the_tests_that_no_gate_ran_before(self):
        text = (ROOT / "tools/verify.sh").read_text()
        for needle in ("spikes/spike-v6-transport/client/uuid.test.ts", "spikes/spike-v6-transport/client/extension-rejection.test.ts",
                       "spikes/spike-v6-transport/client/bundle-result-ids.test.ts",
                       "product/tests/sdk-neutral-http-framing.test.ts", "product/tests/sdk-neutral-session-timeline.test.ts",
                       "product/tests/sdk-neutral-write-journal.test.ts",
                       "product/tests/sdk-type-rejection.test.mjs", "product.tests.python_sdk_contract_test",
                       "discover -s tools -p 'test_*.py'", "discover -s scripts -p 'test_*.py'", "product.tests.test_release_candidate_required",
                       "AIP_BIN=target/debug/aip node --test --test-name-pattern='^(a transition the caller may not make|a create the caller may not make)' product/tests/policy-residual-paths.test.mjs"):
            self.assertIn(needle, text)

        selected = text.split("portable_node_tests=(\n", 1)[1].split("\n)", 1)[0].split()
        preflight = (ROOT / "tools/verify-contract-preflight.sh").read_text().split()
        for path in (
            "product/tests/sdk-neutral-http-framing.test.ts",
            "product/tests/sdk-neutral-session-timeline.test.ts",
            "product/tests/sdk-neutral-write-journal.test.ts",
            "product/tests/sdk-neutral-jobs-direct.test.ts",
            "product/tests/sdk-neutral-job-uuid-framing.test.ts",
        ):
            self.assertEqual(selected.count(path), 1, path)
            self.assertEqual(preflight.count(path), 1, path)
        for path in (
            "spikes/spike-v6-transport/client/hardening.test.ts",
            "spikes/spike-v6-transport/client/session.test.ts",
            "spikes/spike-v6-transport/client/recovery.test.ts",
            "spikes/spike-v6-transport/client/unsettled-codes.test.ts",
            "spikes/spike-v6-transport/client/jobs.test.ts",
        ):
            self.assertNotIn(path, selected)
            self.assertNotIn(path, preflight)
            self.assertTrue((ROOT / path).is_file(), path)
        for path in ("product/tests/session-lifecycle.test.mjs", "product/tests/sdk-accounts.test.ts",
                     "product/tests/sdk-accounts-parity.test.mjs", "product/tests/sdk-accounts-types.test.mjs",
                     "product/tests/sdk-source/json-validation.test.ts", "product/tests/sdk-neutral-cache-policy.test.ts",
                     "product/tests/sdk-neutral-aggregate-receipts.test.ts", "product/tests/sdk-source/request-id.test.ts"):
            self.assertEqual(selected.count(path), 1, path)
        self.assertEqual(selected.count("product/tests/sdk-neutral-job-cache.test.ts"), 1)
        self.assertEqual(preflight.count("product/tests/sdk-neutral-job-cache.test.ts"), 1)
        for workflow, expected in (("user-oauth.yml", 1), ("worker-jobs-linux.yml", 2)):
            commands = read(workflow).split()
            self.assertEqual(commands.count("product/tests/sdk-neutral-jobs-direct.test.ts"), expected, workflow)
            self.assertEqual(commands.count("product/tests/sdk-neutral-job-uuid-framing.test.ts"), expected, workflow)
            self.assertNotIn("spikes/spike-v6-transport/client/jobs.test.ts", commands)
        self.assertIn("scripts/test-keycloak-user-oauth.sh", read("user-oauth.yml"))
        self.assertIn("--test event_resume -- --nocapture", read("worker-jobs-linux.yml"))
        self.assertNotIn("product/tests/sdk-neutral-protocol-timeline.ts", selected)
        self.assertNotIn("product/tests/sdk-neutral-protocol-timeline.ts", preflight)

        head = (ROOT / "scripts/verify-head.sh").read_text()
        for needle in ("product/tests/semantic-path-parity.test.mjs", "product/tests/semantic-definition-matrix.test.mjs",
                       "product/tests/sdk-contract-semantics.test.mjs", "product/tests/semantic-chain.test.mjs",
                       "product/tests/semantic-wire-measure.test.mjs"):
            self.assertIn(needle, head)

        sdk = (ROOT / ".github/workflows/sdk-semantic-e2e.yml").read_text()
        for needle in ("product/tests/semantic-path-parity.test.mjs", "product/tests/semantic-definition-matrix.test.mjs",
                       "product/tests/sdk-contract-semantics.test.mjs", "product/tests/semantic-chain.test.mjs",
                       "product/tests/semantic-wire-measure.test.mjs"):
            self.assertIn(needle, sdk)


if __name__ == "__main__":
    unittest.main()
