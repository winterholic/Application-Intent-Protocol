import copy
import hashlib
import json
import unittest
from pathlib import Path

from acceptance import compare

ROOT = Path(__file__).resolve().parent


class TestPublicComparator(unittest.TestCase):
    def setUp(self):
        self.expected = (ROOT / "public_example_output.json").read_bytes()
        self.pin = hashlib.sha256(self.expected).hexdigest()
        self.cases = json.loads(self.expected)["cases"]

    def actual(self, mode="native"):
        return {"schema_version": 1, "cases": [copy.deepcopy(c) for c in self.cases if c["mode"] == mode]}

    def run_compare(self, actual, mode="native", phase="initial"):
        return compare(self.expected, json.dumps(actual).encode(), self.pin, phase, mode)

    def test_exact_public_examples_both_modes(self):
        for mode in ("native", "integration"):
            result = self.run_compare(self.actual(mode), mode)
            self.assertTrue(result["passed"])
            self.assertEqual(result["matched_observations"], 5)
            self.assertEqual(result["expected_observations"], 5)

    def test_wrong_boundary_result_rejected_without_expected_value(self):
        actual = self.actual()
        row = actual["cases"][0]["observations"][2]
        row.update(code="AVAILABLE", available=True)
        result = self.run_compare(actual)
        self.assertFalse(result["passed"])
        self.assertEqual(result["matched_observations"], 4)
        self.assertNotIn("OCCUPIED", json.dumps(result))

    def test_actual_http_status_must_be_captured_not_inferred(self):
        actual = self.actual("integration")
        actual["cases"][0]["observations"][0]["http_status"] = 200
        result = self.run_compare(actual, "integration")
        self.assertFalse(result["passed"])
        self.assertEqual(result["mismatches"][0]["fields"], ["http_status"])

    def test_missing_and_extra_observations_not_ignored(self):
        for remove in (True, False):
            actual = self.actual()
            trace = actual["cases"][0]["observations"]
            if remove:
                trace.pop()
            else:
                trace.append(dict(trace[-1], request_id="extra"))
            result = self.run_compare(actual)
            self.assertFalse(result["passed"])
            self.assertEqual(result["expected_observations"], 5)

    def test_wrong_mode_case_or_extra_case_fails(self):
        actual = self.actual("integration")
        self.assertFalse(self.run_compare(actual)["passed"])
        actual = self.actual()
        actual["cases"].append(dict(actual["cases"][0], case_id="extra-case"))
        self.assertFalse(self.run_compare(actual)["passed"])

    def test_empty_or_duplicate_case_rejected(self):
        for actual in ({"schema_version": 1, "cases": []},
                       {"schema_version": 1, "cases": self.actual()["cases"] * 2}):
            result = self.run_compare(actual)
            self.assertFalse(result["passed"])
            self.assertEqual(result["expected_cases"], 1)

    def test_duplicate_request_and_malformed_observation_rejected(self):
        actual = self.actual()
        actual["cases"][0]["observations"][1]["request_id"] = "p01"
        self.assertFalse(self.run_compare(actual)["passed"])
        actual = self.actual()
        actual["cases"][0]["observations"][1]["available"] = 1
        self.assertFalse(self.run_compare(actual)["passed"])

    def test_wrong_pin_empty_expected_selected_and_wrong_expected_http_rejected(self):
        with self.assertRaisesRegex(ValueError, "pin mismatch"):
            compare(self.expected, b"{}", "0" * 64, "initial", "native")
        with self.assertRaisesRegex(ValueError, "no expected cases"):
            self.run_compare(self.actual(), phase="change2")
        expected = self.actual("integration")
        expected["cases"][0]["observations"][0]["http_status"] = 200
        data = json.dumps(expected).encode()
        with self.assertRaisesRegex(ValueError, "expected HTTP"):
            compare(data, data, hashlib.sha256(data).hexdigest(), "initial", "integration")

    def test_type_exact_and_unknown_fields(self):
        actual = self.actual()
        actual["schema_version"] = True
        self.assertFalse(self.run_compare(actual)["passed"])
        actual = self.actual()
        actual["cases"][0]["observations"][0]["booking"]["unexpected"] = "extra"
        self.assertFalse(self.run_compare(actual)["passed"])


if __name__ == "__main__":
    unittest.main()
