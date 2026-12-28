import copy
import json
import tempfile
import unittest
from pathlib import Path

from measure import (account, canonical_digest, inventory, rate, read_json,
                     reduction, report, validate_plan, planned_identity)

ROOT = Path(__file__).resolve().parent


class AccountingTest(unittest.TestCase):
    def setUp(self):
        self.registry = read_json(ROOT / "domain_registry.json")
        self.plan = read_json(ROOT / "examples/preregistration.json")
        self.observed = read_json(ROOT / "examples/attempts.json")

    def run_report(self, plan=None, observed=None, registry=None, pin=None):
        plan = self.plan if plan is None else plan
        return report(plan, self.registry if registry is None else registry,
                      self.observed if observed is None else observed,
                      canonical_digest(plan) if pin is None else pin)

    def test_synthetic_control_preserves_failures_skips_missing_and_modes(self):
        result = self.run_report()
        self.assertEqual((result["expected_slots"], result["received_slots"]), (8, 3))
        self.assertEqual(result["gate_G6"], "UNVERIFIED")
        self.assertEqual(result["decision_state"], "PROPOSED")
        native = result["cells"]["S02/native/candidate_fixture/synthetic_model"]
        self.assertEqual(native["attempt_success"], {"numerator": 1, "denominator": 2, "value": 0.5})
        self.assertEqual(native["required_assertions"], {"numerator": 3, "denominator": 6, "value": 0.5})
        self.assertEqual(native["statuses"]["TIMEOUT"], 1)
        self.assertEqual(native["direct_loc"], {"measured": 1, "expected": 2, "missing": 1,
                                                "median": 14, "min": 14, "max": 14})
        self.assertEqual(native["metrics"]["input_tokens"]["missing"], 2)
        integration = result["cells"]["S02/integration/baseline_fixture/synthetic_model"]
        self.assertEqual(integration["statuses"]["SKIP"], 1)
        self.assertEqual(integration["statuses"]["NOT_RUN"], 1)
        self.assertEqual(integration["required_assertions"]["value"], 0)
        self.assertIsNone(integration["direct_loc"]["median"])

    def test_absent_run_does_not_disappear(self):
        observed = dict(self.observed, attempts=[])
        result = self.run_report(observed=observed)
        self.assertEqual(result["expected_slots"], 8)
        self.assertEqual(result["received_slots"], 0)
        self.assertTrue(all(c["statuses"]["NOT_RUN"] == 2 for c in result["cells"].values()))

    def test_fixed_denominator_rejects_empty_duplicate_or_unknown_cells(self):
        for cells in ([], [self.plan["selected_cells"][0]] * 2,
                      [{"domain": "S99", "mode": "native"}]):
            plan = dict(self.plan, selected_cells=cells)
            with self.subTest(cells=cells), self.assertRaises(ValueError):
                validate_plan(plan, self.registry)

    def test_plan_pin_prevents_post_hoc_denominator_change(self):
        pin = canonical_digest(self.plan)
        modified = dict(self.plan, repetitions=1)
        modified_observed = dict(self.observed, plan_sha256=canonical_digest(modified))
        with self.assertRaisesRegex(ValueError, "external plan pin mismatch"):
            self.run_report(plan=modified, observed=modified_observed, pin=pin)

    def test_registry_digest_and_assertion_denominator_enforced(self):
        modified = copy.deepcopy(self.registry)
        modified["domains"][0]["phases"]["initial"]["assertions"]["native"] = []
        plan = dict(self.plan, registry_sha256=canonical_digest(modified))
        with self.assertRaisesRegex(ValueError, "empty assertion"):
            validate_plan(plan, modified)

    def test_unknown_duplicate_attempts_are_rejected(self):
        for rows in (self.observed["attempts"] * 2,
                     [dict(self.observed["attempts"][0], slot="S99/native/unknown/1")]):
            with self.subTest(rows=len(rows)), self.assertRaises(ValueError):
                self.run_report(observed=dict(self.observed, attempts=rows))

    def test_missing_assertion_cannot_be_pass(self):
        observed = copy.deepcopy(self.observed)
        observed["attempts"][0]["assertions"].pop("S02.change2.native.01")
        with self.assertRaisesRegex(ValueError, "PASS with missing"):
            self.run_report(observed=observed)

    def test_missing_evidence_cannot_be_pass(self):
        observed = copy.deepcopy(self.observed)
        observed["attempts"][0]["assertions"]["S02.initial.native.01"].pop("evidence")
        with self.assertRaisesRegex(ValueError, "missing evidence"):
            self.run_report(observed=observed)

    def test_skipped_slot_cannot_assert_pass(self):
        observed = copy.deepcopy(self.observed)
        observed["attempts"][0]["status"] = "SKIP"
        observed["attempts"][0]["reason"] = "synthetic unexecuted"
        with self.assertRaisesRegex(ValueError, "unexecuted attempt"):
            self.run_report(observed=observed)

    def test_declared_metric_unavailable_requires_reason(self):
        observed = copy.deepcopy(self.observed)
        observed["attempts"][0]["metrics"]["input_tokens"]["na_reason"] = ""
        with self.assertRaisesRegex(ValueError, "N/A requires reason"):
            self.run_report(observed=observed)

    def test_approval_cannot_be_inferred_or_synthetic(self):
        for plan in (dict(self.plan, decision_state="APPROVED", approval_reference="fake"),
                     dict(self.plan, decision_state="PROPOSED", approval_reference="fake"),
                     dict(self.plan, purpose="main_experiment")):
            with self.subTest(plan=plan["decision_state"]), self.assertRaises(ValueError):
                validate_plan(plan, self.registry)

    def unit_test_main_plan(self):
        # In-memory validator input ONLY. These placeholders do not represent
        # an approved plan, provider, real model or executed experiment.
        plan = copy.deepcopy(self.plan)
        plan.update(purpose="main_experiment", decision_state="APPROVED",
                    approval_reference="UNIT_TEST_ONLY", hidden_holdout_commitment="a" * 64,
                    repetitions=3)
        plan["model_families"] = ["unit_family_1", "unit_family_2"]
        plan["model_specs"] = {
            family: {"model_id": family, "version": "unit-test-version",
                     "configuration_sha256": "b" * 64}
            for family in plan["model_families"]
        }
        for spec in plan["framework_specs"].values():
            spec.update(version="unit-test-version", lock_sha256="c" * 64)
        for spec in plan["provider_profiles"].values():
            spec.update(version="unit-test-version", configuration_sha256="d" * 64)
        plan["attempt_ids"] = self.attempt_ids(plan)
        return plan

    @staticmethod
    def attempt_ids(plan):
        slots = ["/".join((cell["domain"], cell["mode"], framework, family, str(trial)))
                 for cell in plan["selected_cells"] for framework in plan["frameworks"]
                 for family in plan["model_families"] for trial in range(1, plan["repetitions"] + 1)]
        return {slot: f"unit-attempt-{i}" for i, slot in enumerate(slots)}

    def test_main_experiment_requires_distinct_comparator_roles(self):
        plan = self.unit_test_main_plan()
        self.assertEqual(len(validate_plan(plan, self.registry)), 24)
        single = copy.deepcopy(plan)
        single["frameworks"] = ["candidate_fixture"]
        single["framework_specs"].pop("baseline_fixture")
        single["attempt_ids"] = self.attempt_ids(single)
        with self.assertRaisesRegex(ValueError, "at least two frameworks"):
            validate_plan(single, self.registry)
        wrong_roles = copy.deepcopy(plan)
        wrong_roles["framework_specs"]["baseline_fixture"]["role"] = "candidate"
        with self.assertRaisesRegex(ValueError, "exactly one candidate"):
            validate_plan(wrong_roles, self.registry)
        same_product = copy.deepcopy(plan)
        same_product["framework_specs"]["baseline_fixture"]["product"] = "candidate_fixture"
        with self.assertRaisesRegex(ValueError, "products must be distinct"):
            validate_plan(same_product, self.registry)

    def test_versions_and_attempt_ids_fixed_in_preregistration(self):
        for field, message in (("framework_specs", "framework lock digest"),
                               ("model_specs", "model configuration digest"),
                               ("provider_profiles", "provider configuration digest")):
            plan = self.unit_test_main_plan()
            next(iter(plan[field].values()))["lock_sha256" if field == "framework_specs"
                                           else "configuration_sha256"] = None
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, message):
                validate_plan(plan, self.registry)
        plan = self.unit_test_main_plan()
        plan["attempt_ids"].pop(next(iter(plan["attempt_ids"])))
        with self.assertRaisesRegex(ValueError, "exactly match slots"):
            validate_plan(plan, self.registry)
        plan = self.unit_test_main_plan()
        keys = list(plan["attempt_ids"])
        plan["attempt_ids"][keys[1]] = plan["attempt_ids"][keys[0]]
        with self.assertRaisesRegex(ValueError, "duplicate"):
            validate_plan(plan, self.registry)
        plan = self.unit_test_main_plan()
        plan["selected_cells"][0]["provider_profile"] = "unknown"
        with self.assertRaisesRegex(ValueError, "registered provider profile"):
            validate_plan(plan, self.registry)

    def test_count_metrics_integer_but_time_fraction_allowed(self):
        for metric in ("input_tokens", "repair_iterations", "change2_diff_lines",
                       "external_apps", "infrastructure_services", "documentation_failures"):
            observed = copy.deepcopy(self.observed)
            observed["attempts"][0]["metrics"][metric] = {"value": 1.25, "na_reason": None}
            with self.subTest(metric=metric), self.assertRaisesRegex(ValueError, "count must be an integer"):
                self.run_report(observed=observed)
        observed = copy.deepcopy(self.observed)
        observed["attempts"][0]["metrics"]["acceptance_seconds"] = {"value": 1.25, "na_reason": None}
        self.assertEqual(self.run_report(observed=observed)["slot_results"][0]["metrics"]["acceptance_seconds"], 1.25)

    def test_unregistered_attempt_identity_or_observed_version_rejected(self):
        observed = copy.deepcopy(self.observed)
        observed["attempts"][0]["attempt_id"] = "not preregistered"
        with self.assertRaisesRegex(ValueError, "attempt identity differs"):
            self.run_report(observed=observed)
        observed = copy.deepcopy(self.observed)
        row = observed["attempts"][0]
        row["observed_identity"] = copy.deepcopy(planned_identity(self.plan, row["slot"]))
        row["observed_identity"]["framework"]["version"] = "different"
        row["identity_na_reason"] = None
        with self.assertRaisesRegex(ValueError, "differs from preregistration"):
            self.run_report(observed=observed)

    def test_mismatched_failed_attempt_stays_in_denominator_with_raw_identity(self):
        observed = copy.deepcopy(self.observed)
        row = observed["attempts"][0]
        row.update(status="FAIL", reason="unit-test version mismatch", assertions={},
                   observed_identity=copy.deepcopy(planned_identity(self.plan, row["slot"])),
                   identity_na_reason=None)
        row["observed_identity"]["model"]["version"] = "different"
        result = self.run_report(observed=observed)
        actual = result["slot_results"][0]
        self.assertFalse(actual["identity_matches_plan"])
        self.assertEqual(actual["observed_identity"]["model"]["version"], "different")
        group = result["cells"]["S02/native/candidate_fixture/synthetic_model"]
        self.assertEqual(group["statuses"]["FAIL"], 1)
        self.assertEqual(group["attempt_success"]["denominator"], 2)

    def test_report_preserves_slot_identity_provenance_and_inventory_reason(self):
        observed = copy.deepcopy(self.observed)
        row = observed["attempts"][0]
        row.update(source_sha="unit-test-only-source", product_installation="unit-test-only-installation",
                   run_receipt="unit-test-only-run")
        result = self.run_report(observed=observed)["slot_results"]
        self.assertEqual(result[0]["attempt_id"], row["attempt_id"])
        self.assertEqual(result[0]["source_sha"], row["source_sha"])
        self.assertEqual(result[0]["product_installation"], row["product_installation"])
        self.assertEqual(result[0]["run_receipt"], row["run_receipt"])
        self.assertEqual(result[0]["inventory_sha256"], row["inventory"]["inventory_sha256"])
        self.assertEqual(result[1]["inventory_na_reason"], "synthetic unavailable")
        self.assertEqual(result[2]["inventory_na_reason"], "missing attempt")
        self.assertIsNone(result[0]["observed_identity"])
        self.assertTrue(result[0]["identity_na_reason"])
        self.assertEqual(result[0]["planned_identity"]["framework"]["role"], "candidate")

    def test_real_mode_passing_receipts_require_observed_identity(self):
        plan = self.unit_test_main_plan()
        slot = next(iter(plan["attempt_ids"]))
        row = copy.deepcopy(self.observed["attempts"][0])
        row.update(slot=slot, attempt_id=plan["attempt_ids"][slot], source_sha="e" * 40,
                   product_installation="UNIT_TEST_ONLY_install", run_receipt="UNIT_TEST_ONLY_run")
        observed = {"plan_sha256": canonical_digest(plan), "attempts": [row]}
        with self.assertRaisesRegex(ValueError, "require measured registered identities"):
            self.run_report(plan=plan, observed=observed)
        row["observed_identity"] = copy.deepcopy(planned_identity(plan, slot))
        row["identity_na_reason"] = None
        result = self.run_report(plan=plan, observed=observed)
        self.assertEqual(result["gate_G6"], "UNVERIFIED")
        self.assertEqual(result["slot_results"][0]["source_sha"], "e" * 40)

    def test_zero_denominator_and_missing_baseline_are_na(self):
        self.assertEqual(rate(0, 0), {"numerator": 0, "denominator": 0, "value": None})
        self.assertIsNone(reduction(0, 0))
        self.assertIsNone(reduction(None, 10))
        self.assertEqual(reduction(3, 10), .7)
        with self.assertRaises(ValueError):
            rate(1, 0)

    def test_actual_file_inventory_counts_all_direct_categories(self):
        classifications = read_json(ROOT / "examples/classifications.json")
        receipt = inventory(ROOT / "examples/accounting_source", classifications)
        totals = account(receipt)
        self.assertEqual(totals["direct_loc"], 14)
        for category in ("generated", "vendor", "lockfile", "test"):
            self.assertEqual(totals["categories"][category]["loc"], 2)
        self.assertEqual(receipt, self.observed["attempts"][0]["inventory"])

    def test_missing_or_unclassified_files_rejected(self):
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            (root / "app.txt").write_text("one\n\ntwo\n")
            for mapping in ({}, {"app.txt": "application", "missing": "generated"}):
                with self.assertRaisesRegex(ValueError, "inventory mismatch"):
                    inventory(root, mapping)

    def test_inventory_tampering_rejected_and_direct_binary_not_counted_as_zero(self):
        receipt = copy.deepcopy(self.observed["attempts"][0]["inventory"])
        receipt["entries"][0]["nonblank_loc"] += 1
        with self.assertRaisesRegex(ValueError, "digest mismatch"):
            account(receipt)
        with tempfile.TemporaryDirectory() as path:
            root = Path(path)
            (root / "blob").write_bytes(b"\xff")
            with self.assertRaisesRegex(ValueError, "unmeasurable direct file"):
                inventory(root, {"blob": "application"})
            totals = account(inventory(root, {"blob": "vendor"}))
            self.assertEqual(totals["categories"]["vendor"]["unmeasured_files"], 1)

    def test_invalid_json_is_not_silently_normalized(self):
        with tempfile.TemporaryDirectory() as path:
            p = Path(path) / "duplicate.json"
            for contents in ('{"a": 1, "a": 2}', '{"a": NaN}'):
                p.write_text(contents)
                with self.assertRaises(ValueError):
                    read_json(p)


if __name__ == "__main__":
    unittest.main()
