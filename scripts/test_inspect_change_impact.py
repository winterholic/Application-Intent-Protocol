"""Operator-only impact advisory regression tests (no database or network needed).

The paired JSON fixtures are exact report values captured from local synthetic
PostgreSQL 17.12 plans, not manufactured outputs or deployment receipts.
"""
import copy
import importlib.util
import json
import subprocess
import sys
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
BASE = HERE / "fixtures" / "dx04-impact-pairs.json"
SPEC = importlib.util.spec_from_file_location("impact", HERE / "inspect-change-impact.py")
IMPACT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(IMPACT)
PAIRS = {entry["case"]: entry for entry in json.loads(BASE.read_text())}
EXPECTED = {
    "identical": ("identical", False, False),
    "additive": ("additive", True, False),
    "private-additive": ("additive", False, False),
    "breaking-exposure": ("breaking", True, False),
    "breaking-type": ("breaking", False, True),
    "breaking-drop": ("breaking", True, False),
    "policy-tighten": ("unknown", True, False),
    "unknown-required-add": ("unknown", True, True),
}

class ChangeImpactTests(unittest.TestCase):
    def pair(self, name):
        r = copy.deepcopy(PAIRS[name])
        return r["diff"], r["migration"]

    def test_all_eight_actual_reports_and_plan_boundaries(self):
        self.assertEqual(set(PAIRS), set(EXPECTED))
        for name, expected in EXPECTED.items():
            with self.subTest(case=name):
                diff, plan = self.pair(name)
                r = IMPACT.report(diff, plan)
                self.assertEqual(
                    (r["structuralImpact"], r["policyReviewIndicated"], r["migrationPlan"]["blocked"]),
                    expected,
                )
                self.assertEqual(r["migrationPlan"]["requiresReview"], plan["requiresReview"])
                self.assertEqual(r["sdkFingerprintChanged"], diff["contractChanged"])
                self.assertEqual(r["readOnlySdkFingerprintChanged"], diff["readOnlyContractChanged"])
                self.assertEqual(r["operatorReviewRequired"],r["structuralImpact"]!="identical")
                self.assertFalse(r["migrationApproved"])
                self.assertFalse(r["compatibilityGranted"])
                self.assertFalse(r["deploymentChecked"])
                self.assertFalse(r["inputAuthenticityVerified"])

    def test_diff_only_does_not_invent_additive_or_migration_plan(self):
        d, _ = self.pair("additive")
        r = IMPACT.report(d)
        self.assertEqual(r["structuralImpact"], "unknown")
        self.assertIsNone(r["migrationPlan"])
        self.assertTrue(r["policyReviewIndicated"])

    def test_diff_only_can_report_structural_removal(self):
        d, _ = self.pair("breaking-exposure")
        self.assertEqual(IMPACT.report(d)["structuralImpact"], "breaking")

    def test_real_plan_digest_pair_mismatch_refused(self):
        d, _ = self.pair("additive")
        _, p = self.pair("unknown-required-add")
        with self.assertRaises(ValueError):
            IMPACT.report(d, p)
        d,p=self.pair("additive")
        p["oldDigest"] = "a"*64
        with self.assertRaises(ValueError):
            IMPACT.report(d,p)

    def test_changed_fingerprint_flag_inconsistency_refused(self):
        d,p = self.pair("additive")
        d["contractChanged"] = False
        with self.assertRaises(ValueError):
            IMPACT.report(d,p)

    def test_extra_policy_or_exposure_changes_preclude_additive(self):
        d,p=self.pair("additive")
        d["resourceDetails"]["Member"]["rowPolicyChanged"]=True
        d["resourceDetails"]["Member"]["sections"]["changed"].append("rowRead")
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")
        d,p=self.pair("additive")
        d["readExposureDetails"]["Member"]["sections"]["changed"].append("budget")
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")

    def test_empty_table_required_column_safe_plan_is_still_unknown(self):
        # Source's empty-table path emits ADD COLUMN followed by SET NOT NULL.
        # This is a negative synthetic counterexample, not an additional native plan.
        d,p=self.pair("additive")
        p["steps"].append({"class":"Safe","reason":"synthetic required contraction","sql":"ALTER TABLE aip_dx04_probe.member ALTER COLUMN score SET NOT NULL","value":None})
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")

    def test_non_plain_add_step_not_given_additive_label(self):
        d,p=self.pair("additive")
        p["steps"][0]["sql"]="ALTER TABLE aip_dx04_probe.member ADD COLUMN score bigint NOT NULL"
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")
        d,p=self.pair("additive")
        p["steps"][0]["value"]="synthetic marker"
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")

    def test_same_digest_and_count_unrelated_table_or_column_is_unknown(self):
        for repl in ("ALTER TABLE aip_dx04_probe.other_member ADD COLUMN score bigint",
                     "ALTER TABLE aip_dx04_probe.member ADD COLUMN unrelated bigint"):
            d,p=self.pair("additive")
            # Keep old/new and plan digest, plan classification, reason, count unchanged.
            p["steps"][0]["sql"]=repl
            self.assertEqual(IMPACT.report(d,p)["structuralImpact"], "unknown")

    def test_disagreement_between_logical_reason_and_physical_target_is_unknown(self):
        d,p=self.pair("additive")
        p["steps"][0]["reason"]="Member.unrelated 추가"
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")
        d,p=self.pair("additive")
        p["changes"][1]["reason"]="Member.unrelated 추가"
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")
        d,p=self.pair("additive")
        p["changes"][0]["reason"]="Member unrelated policy"
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")

    def test_duplicate_step_replacing_second_target_same_digest_and_counts_is_unknown(self):
        # Synthetic two-field variant of an actual private-only report, not a native run.
        d,p=self.pair("private-additive")
        d["resourceDetails"]["Member"]["members"]["fields"]["added"].append("quota")
        p["changes"].append({"class":"Safe","reason":"Member.quota 추가"})
        p["steps"].append({"class":"Safe","reason":"Member.quota 추가","sql":"ALTER TABLE aip_dx04_probe.member ADD COLUMN quota bigint","value":None})
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"additive")
        p["steps"][1]=copy.deepcopy(p["steps"][0])
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")

    def test_same_count_mixed_schema_targets_unknown(self):
        d,p=self.pair("private-additive")
        d["resourceDetails"]["Member"]["members"]["fields"]["added"].append("quota")
        p["changes"].append({"class":"Safe","reason":"Member.quota 추가"})
        p["steps"].append({"class":"Safe","reason":"Member.quota 추가","sql":"ALTER TABLE unrelated_schema.member ADD COLUMN quota bigint","value":None})
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")

    def test_known_ascii_snake_mapping_and_ambiguous_name_refusal(self):
        # Exact sqlgen::snake supported subset, synthetic controls only.
        d,p=self.pair("private-additive")
        d["resources"]["changed"]=["NoteRecord"]
        d["resourceDetails"]["NoteRecord"]=d["resourceDetails"].pop("Member")
        d["resourceDetails"]["NoteRecord"]["members"]["fields"]["added"]=["reviewCount"]
        p["changes"][0]["reason"]="NoteRecord.reviewCount 추가"
        p["steps"][0].update({"reason":"NoteRecord.reviewCount 추가","sql":"ALTER TABLE aip_dx04_probe.note_record ADD COLUMN review_count bigint"})
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"additive")
        d["resourceDetails"]["NoteRecord"]["members"]["fields"]["added"]=["review_count"]
        p["changes"][0]["reason"]="NoteRecord.review_count 추가"
        p["steps"][0]["reason"]="NoteRecord.review_count 추가"
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")
        d["resourceDetails"]["NoteRecord"]["members"]["fields"]["added"]=["reviewId"]
        p["changes"][0]["reason"]="NoteRecord.reviewId 추가"
        p["steps"][0].update({"reason":"NoteRecord.reviewId 추가","sql":"ALTER TABLE aip_dx04_probe.note_record ADD COLUMN review_id bigint"})
        self.assertEqual(IMPACT.report(d,p)["structuralImpact"],"unknown")

    def test_mismatched_shape_and_unknown_report_version_refused(self):
        d,p=self.pair("additive")
        del d["resourceDetails"]["Member"]
        with self.assertRaises(ValueError):
            IMPACT.report(d,p)
        d,p=self.pair("additive")
        d["reportVersion"]="unknown"
        with self.assertRaises(ValueError):
            IMPACT.report(d,p)

    def test_report_flags_and_unknown_plan_class_fail_closed(self):
        d,p=self.pair("additive")
        p["changes"][0]["class"]="unknown"
        with self.assertRaises(ValueError):
            IMPACT.report(d,p)
        d,p=self.pair("unknown-required-add")
        p["blocked"]=False
        with self.assertRaises(ValueError):
            IMPACT.report(d,p)
        d,p=self.pair("breaking-type")
        p["requiresReview"]=False
        with self.assertRaises(ValueError):
            IMPACT.report(d,p)

    def test_existing_unsupported_migration_class_preserved_as_blocked_unknown(self):
        d,p=self.pair("unknown-required-add")
        p["changes"]=[{"class":"Unsupported","reason":"synthetic unsupported","resource":"Member"}]
        p["requiresReview"]=False
        r=IMPACT.report(d,p)
        self.assertEqual(r["structuralImpact"],"unknown")
        self.assertTrue(r["migrationPlan"]["blocked"])

    def test_output_does_not_echo_raw_sql_reason_or_value(self):
        d,p=self.pair("breaking-drop")
        p["steps"][0]["sql"]="SYNTHETIC-SECRET-SQL"
        p["steps"][0]["value"]="SYNTHETIC-SECRET-VALUE"
        p["steps"][0]["reason"]="SYNTHETIC-SECRET-REASON"
        self.assertNotIn("SYNTHETIC-SECRET",json.dumps(IMPACT.report(d,p)))

    def test_duplicate_json_keys_refused(self):
        with self.assertRaises(ValueError):
            json.loads('{"a":1,"a":2}', object_pairs_hook=IMPACT.reject_duplicate)

if __name__=="__main__":
    unittest.main()

