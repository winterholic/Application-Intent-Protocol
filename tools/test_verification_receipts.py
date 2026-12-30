import copy
from hashlib import sha256
import json
from pathlib import Path
import tempfile
import unittest

from verification_receipts import (GeneratedParameter, compare_observations,
                                    presence_only, sensitive_fields, validate_artifacts)


def ground_truth():
    expected = {
        "source_revision": "abcde" * 8,
        "runtime": {"storage": "17"},
        "packages": ["FixtureAdapter==1.0"],
        "expected_count": 1,
        "scope": "local-api-observation",
        "anomalies": [],
        "cases": [{"label": "catalogue", "method": "GET", "path": "/specimens",
                   "status": 200, "response_keys": ["count"], "code": None,
                   "checks": {"count": 2}}],
        "states": {"catalogue_rows": 2},
    }
    observed = {
        "source_revision": expected["source_revision"], "completed": True,
        "implementation_verified": False,
        "observations": copy.deepcopy(expected["cases"]),
        "state_checks": [{"label": "catalogue_rows", "observed": 2}],
        "anomalies": [], "runtime": copy.deepcopy(expected["runtime"]),
        "packages": expected["packages"][:], "expected_count": 1,
        "missing_routes": [], "scope": expected["scope"],
    }
    return expected, observed


class IndependentOracleTests(unittest.TestCase):
    def setUp(self):
        self.plan, self.observed = ground_truth()

    def expect_failure(self, mutation, substring):
        observed = copy.deepcopy(self.observed)
        mutation(observed)
        errors = compare_observations(observed, self.plan)
        self.assertTrue(any(substring in e for e in errors), errors)

    def test_exact_observation_passes(self):
        self.assertEqual(compare_observations(self.observed, self.plan), [])

    def test_credential_projection_is_presence_only(self):
        self.assertEqual(presence_only({"fixture_credential": "synthetic-value"}, "fixture_credential"), {"present": True})
        self.assertEqual(presence_only({}, "fixture_credential"), {"present": False})
        self.assertNotIn("synthetic-value", repr(presence_only({"fixture_credential": "synthetic-value"}, "fixture_credential")))

    def test_only_configured_generated_query_parameter_normalizes(self):
        rule = GeneratedParameter("/specimens", "sample_id", "$generated")
        token = "11111111-2222-3333-4444-555555555555"
        self.assertEqual(rule.normalize("/specimens?sample_id=" + token + "&other=keep"),
                         "/specimens?sample_id=$generated&other=keep")
        unexpected = "/measurements?sample_id=" + token
        self.assertEqual(rule.normalize(unexpected), unexpected)
        unrelated = "/specimens?other_id=" + token
        self.assertEqual(rule.normalize(unrelated), unrelated)
        plan, observation = ground_truth()
        plan["cases"][0]["path"] = "/specimens?sample_id=$generated"
        observation["observations"][0]["path"] = "/specimens?sample_id=" + token
        self.assertEqual(compare_observations(observation, plan, generated=(rule,)), [])

    def test_missing_duplicate_or_unplanned_case_refusal(self):
        self.expect_failure(lambda r: r["observations"].clear(), "missing case")
        self.expect_failure(lambda r: r["observations"].append(r["observations"][0]), "duplicate case")
        self.expect_failure(lambda r: r["observations"].append({"label": "unexpected"}), "unplanned case")

    def test_wrong_status_shape_semantics_and_storage_refusal(self):
        self.expect_failure(lambda r: r["observations"][0].update(status=409), "catalogue.status")
        self.expect_failure(lambda r: r["observations"][0].update(response_keys=[]), "catalogue.response_keys")
        self.expect_failure(lambda r: r["observations"][0]["checks"].update(count=0), "catalogue.checks")
        self.expect_failure(lambda r: r["state_checks"][0].update(observed=0), "state catalogue_rows")

    def test_observed_expected_value_cannot_override_independent_plan(self):
        self.expect_failure(lambda r: r["observations"][0].update(status=409, expected=409), "catalogue.status")

    def test_partial_wrong_source_environment_scope_and_denominator_refused(self):
        self.expect_failure(lambda r: r.update(completed=False), "completed")
        self.expect_failure(lambda r: r.update(source_revision="a" * 40), "source_revision")
        self.expect_failure(lambda r: r["runtime"].update(storage="18"), "runtime")
        self.expect_failure(lambda r: r.update(packages=[]), "packages")
        self.expect_failure(lambda r: r.update(scope="full-runtime", implementation_verified=True), "scope")
        self.expect_failure(lambda r: r.update(missing_routes=["missing"]), "missing_routes")
        self.expect_failure(lambda r: r.update(expected_count=2), "expected_count")

    def test_missing_duplicate_or_unplanned_storage_refused(self):
        self.expect_failure(lambda r: r["state_checks"].clear(), "missing state")
        self.expect_failure(lambda r: r["state_checks"].append(r["state_checks"][0]), "duplicate state")
        self.expect_failure(lambda r: r["state_checks"].append({"label": "unexpected", "observed": 2}), "unplanned state")

    def test_sensitive_fields_do_not_echo_values(self):
        self.observed["observations"][0]["checks"]["access_token"] = "synthetic-private-value"
        errors = compare_observations(self.observed, self.plan)
        self.assertTrue(any("sensitive field" in e for e in errors))
        self.assertNotIn("synthetic-private-value", repr(errors))

    def test_malformed_observation_fails(self):
        for obj in ({}, {"observations": "wrong"}, [], None):
            self.assertTrue(compare_observations(obj, self.plan))

    def test_boolean_integer_shape_distinction_and_anomaly_refusal(self):
        self.plan["cases"][0]["checks"] = {"count": 1}
        self.observed["observations"][0]["checks"] = {"count": True}
        self.assertTrue(compare_observations(self.observed, self.plan))
        self.observed["anomalies"] = ["unexpected"]
        self.assertTrue(any("anomalies" in e for e in compare_observations(self.observed, self.plan)))

    def test_recursive_field_paths_case_variants_and_no_echo(self):
        value = {"list": [{"Access_Token": "synthetic-private-value",
                           "ordinary": {"Set-Cookie": "synthetic-private-value"}}],
                 "password_hash": {"refresh_token": "synthetic-private-value"},
                 "normal": "keep"}
        expected = ["sensitive field result.list[0].Access_Token",
                    "sensitive field result.list[0].ordinary.Set-Cookie",
                    "sensitive field result.password_hash"]
        self.assertEqual(sensitive_fields(value), expected)
        self.assertEqual(sensitive_fields(value, "receipt"),
                         [x.replace("result", "receipt", 1) for x in expected])
        self.assertNotIn("synthetic-private-value", repr(expected))


class IndependentArtifactTests(unittest.TestCase):
    def setUp(self):
        self.plan, self.observed = ground_truth()
        self.scope = {"api": "executed", "browser": "not-run",
                      "heavy": "not-run", "full": "not-run"}
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        for name, value in (("observations.json", self.observed),
                            ("expected.json", self.plan),
                            ("source.json", {"revision": self.plan["source_revision"]}),
                            ("environment.json", {"stores": "local-only"})):
            (self.root / name).write_text(json.dumps(value))
        (self.root / "dependencies.lock").write_text("FixtureAdapter==1.0\n")
        self.environment_digest = self.digest("environment.json")
        self.manifest = {
            "kind": "local-verification", "source_revision": self.plan["source_revision"],
            "work_exit": 0, "cleanup_exit": 0, "scope": self.scope.copy(),
            "commands": [{"argv": ["python3", "local_fixture.py"], "exit": 0}],
            "files": {p.name: {"path": p.name, "sha256": self.digest(p.name)}
                      for p in self.root.iterdir()},
        }

    def digest(self, name):
        return sha256((self.root / name).read_bytes()).hexdigest()

    def errors(self, manifest=None):
        return validate_artifacts(self.manifest if manifest is None else manifest, self.root,
                                  self.plan, scope=self.scope,
                                  environment_digest=self.environment_digest)

    def rewrite(self, name, value, *, raw=False):
        (self.root / name).write_text(value if raw else json.dumps(value))
        self.manifest["files"][name]["sha256"] = self.digest(name)

    def test_complete_exact_local_evidence_passes(self):
        self.assertEqual(self.errors(), [])

    def test_work_cleanup_and_missing_exit_fail(self):
        for name in ("work_exit", "cleanup_exit"):
            for val in (1, None, False):
                altered = copy.deepcopy(self.manifest)
                altered[name] = val
                self.assertTrue(any(name in e for e in self.errors(altered)))
        altered = copy.deepcopy(self.manifest)
        altered["commands"][0]["exit"] = 8
        self.assertTrue(any("command exit" in e for e in self.errors(altered)))

    def test_missing_tampered_or_outside_artifact_fails(self):
        (self.root / "observations.json").write_text("{}")
        self.assertTrue(any("hash mismatch: observations.json" in e for e in self.errors()))
        (self.root / "observations.json").unlink()
        self.assertTrue(any("observations.json" in e for e in self.errors()))
        altered = copy.deepcopy(self.manifest)
        altered["files"]["observations.json"]["path"] = "../outside.json"
        self.assertTrue(any("outside" in e for e in self.errors(altered)))

    def test_partial_result_refused_despite_updated_manifest_hash(self):
        self.observed["completed"] = False
        self.rewrite("observations.json", self.observed)
        self.assertTrue(any("completed" in e for e in self.errors()))

    def test_scope_or_source_cannot_be_promoted(self):
        altered = copy.deepcopy(self.manifest)
        altered["scope"]["browser"] = "executed"
        self.assertTrue(any("scope" in e for e in self.errors(altered)))
        altered = copy.deepcopy(self.manifest)
        altered["source_revision"] = "a" * 40
        self.assertTrue(any("source_revision" in e for e in self.errors(altered)))

    def test_missing_provenance_or_commands_fail(self):
        for name in ("expected.json", "source.json", "dependencies.lock", "environment.json"):
            altered = copy.deepcopy(self.manifest)
            del altered["files"][name]
            self.assertTrue(any(name in e for e in self.errors(altered)))
        altered = copy.deepcopy(self.manifest)
        altered["commands"] = []
        self.assertTrue(any("commands" in e for e in self.errors(altered)))

    def test_valid_json_wrong_shape_refused(self):
        self.rewrite("observations.json", None)
        self.assertTrue(self.errors())

    def test_changed_lock_refused_even_when_manifest_digest_matches(self):
        self.rewrite("dependencies.lock", "FixtureAdapter==9.0\n", raw=True)
        self.assertTrue(any("lock packages" in e for e in self.errors()))

    def test_sensitive_command_argument_never_echoed(self):
        altered = copy.deepcopy(self.manifest)
        altered["commands"][0]["argv"] += ["Authorization=synthetic-private-value"]
        errors = self.errors(altered)
        self.assertTrue(any("sensitive command" in e for e in errors))
        self.assertNotIn("synthetic-private-value", repr(errors))

    def test_changed_independent_plan_and_environment_refused(self):
        modified = copy.deepcopy(self.plan)
        modified["states"]["catalogue_rows"] = 0
        self.rewrite("expected.json", modified)
        self.assertTrue(any("independent expected plan" in e for e in self.errors()))
        self.rewrite("environment.json", {"stores": "not-local"})
        self.assertTrue(any("environment digest" in e for e in self.errors()))

    def test_duplicate_json_members_are_not_silently_accepted(self):
        self.rewrite("source.json", '{"revision":"wrong","revision":"' + self.plan["source_revision"] + '"}', raw=True)
        self.assertTrue(any("malformed" in e for e in self.errors()))

    def test_symlink_artifact_and_changed_source_receipt_refused(self):
        artifact = self.root / "source.json"
        artifact.unlink()
        (self.root / "other.json").write_text(json.dumps({"revision": self.plan["source_revision"]}))
        artifact.symlink_to(self.root / "other.json")
        self.assertTrue(any("source.json" in e for e in self.errors()))
        artifact.unlink()
        self.rewrite("source.json", {"revision": "a" * 40})
        self.assertTrue(any("source provenance" in e for e in self.errors()))
