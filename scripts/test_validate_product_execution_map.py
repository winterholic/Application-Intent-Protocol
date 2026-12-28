"""Synthetic and read-only exact-map tests for the supervisor's routing audit."""
import contextlib
import copy
import hashlib
import io
import json
from pathlib import Path
import runpy
import tempfile
import unittest

TOOL = runpy.run_path(str(Path(__file__).with_name("validate-product-execution-map.py")))
NOW = TOOL["utc_time"]("2026-12-28T04:20:00Z")


class WorkMapAuditTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.directory = Path(self.temp.name)
        (self.directory / "receipt.md").write_text("synthetic pointer, not verification")
        entries = {}
        rows = []
        for i in range(1, 104):
            item = f"ROW-{i:03}"
            priority = "P0" if i <= 73 else "P1" if i <= 100 else "P2"
            rows.append(f"| {item} | {priority} | synthetic task | test | result | BASELINE_REVIEW |")
            entries[item] = {
                "canonical_row": item, "priority": priority, "package": "A",
                "next": "synthetic follow-up", "checkpoint_sha": "a" * 40,
                "acceptance_dependencies": [], "evidence_refs": ["receipt.md"],
                "blocker": None, "lease": {"owner": None, "heartbeat_utc": None, "expires_utc": None},
            }
        self.checklist = "\n".join(rows) + "\n"
        self.queue = {
            "schema": TOOL["SCHEMA"], "canonical_checklist": "04-IMPLEMENTATION-CHECKLIST.md",
            "canonical_checklist_sha256": hashlib.sha256(self.checklist.encode()).hexdigest(),
            "canonical_main": "b" * 40, "latest_main_checkpoint": "b" * 40,
            "items": entries, "packages": {"A": list(entries)},
        }
        self.entry = self.queue["items"]["ROW-001"]

    def write(self):
        (self.directory / "04-IMPLEMENTATION-CHECKLIST.md").write_text(self.checklist)
        (self.directory / "execution-map.json").write_text(json.dumps(self.queue))

    def audit(self):
        self.write()
        return TOOL["audit"](self.directory, NOW)

    def assert_error(self, message):
        result = self.audit()
        self.assertFalse(result["consistent"], result)
        self.assertTrue(any(message in error for error in result["errors"]), result)

    def lease(self, end):
        self.entry["lease"] = {"owner": "reviewer", "heartbeat_utc": "2026-12-28T04:10:00Z", "expires_utc": end}

    def test_consistent_is_not_release_readiness(self):
        result = self.audit()
        self.assertTrue(result["consistent"])
        self.assertEqual(result["canonical_count"], 103)
        self.assertEqual(result["canonical_status_counts"], {"BASELINE_REVIEW": 103})
        self.assertFalse(result["release_readiness_assessed"])
        self.assertEqual(result["unleased_count"], 103)

    def test_expiry_reports_no_mutation_and_distinct_exit(self):
        self.lease("2026-12-28T04:20:00Z")
        self.write()
        original = (self.directory / "execution-map.json").read_bytes()
        with contextlib.redirect_stdout(io.StringIO()) as stdout:
            code = TOOL["main"](["--directory", str(self.directory), "--now", "2026-12-28T04:20:00Z"])
        self.assertEqual(code, 2)
        self.assertEqual(json.loads(stdout.getvalue())["expired_leases"], ["ROW-001"])
        self.assertEqual((self.directory / "execution-map.json").read_bytes(), original)

    def test_active_not_stale(self):
        self.lease("2026-12-28T04:21:00Z")
        result = self.audit()
        self.assertEqual(result["active_leases"], ["ROW-001"])
        self.assertFalse(result["expired_leases"])

    def test_blocker_excludes_unleased_hint_only(self):
        self.entry["blocker"] = "ENV: named prerequisite"
        result = self.audit()
        self.assertIn("ROW-001", result["recorded_blockers"])
        self.assertNotIn("ROW-001", result["unleased_without_recorded_blocker"])

    def test_digest_mismatch(self):
        self.checklist += "\n"
        self.assert_error("digest mismatch")

    def test_denominator_cannot_be_reduced(self):
        self.checklist = self.checklist.splitlines(keepends=True)[0]
        self.queue["canonical_checklist_sha256"] = hashlib.sha256(self.checklist.encode()).hexdigest()
        self.queue["items"] = {"ROW-001": self.entry}
        self.queue["packages"]["A"] = ["ROW-001"]
        self.assert_error("103-row priority denominator")

    def test_mismatched_priorities(self):
        self.entry["priority"] = "P2"
        self.assert_error("row or priority mismatch")

    def test_duplicate_membership(self):
        self.queue["packages"]["A"].append("ROW-001")
        self.assert_error("exactly once")

    def test_unknown_dependency(self):
        self.entry["acceptance_dependencies"] = ["ROW-999"]
        self.assert_error("invalid acceptance dependency")

    def test_duplicate_dependency(self):
        self.entry["acceptance_dependencies"] = ["ROW-002", "ROW-002"]
        self.assert_error("duplicate acceptance dependency")

    def test_dependency_cycle(self):
        self.entry["acceptance_dependencies"] = ["ROW-002"]
        self.queue["items"]["ROW-002"]["acceptance_dependencies"] = ["ROW-001"]
        self.assert_error("cycle in acceptance dependencies")

    def test_directory_reference_is_not_an_evidence_file(self):
        (self.directory / "evidence").mkdir()
        self.entry["evidence_refs"] = ["evidence"]
        self.assert_error("invalid evidence reference")

    def test_malformed_remote_pointer(self):
        self.entry["evidence_refs"] = ["https:///missing-host"]
        self.assert_error("invalid evidence reference")

    def test_unknown_item(self):
        self.queue["items"]["ROW-999"] = copy.deepcopy(self.entry)
        self.assert_error("canonical IDs differ")

    def test_missing_evidence(self):
        self.entry["evidence_refs"] = ["absent.md"]
        self.assert_error("invalid evidence reference")

    def test_external_pointer_not_fetched(self):
        self.entry["evidence_refs"] = ["https://example.invalid/source"]
        self.assertTrue(self.audit()["consistent"])

    def test_escape_reference_rejected(self):
        self.entry["evidence_refs"] = ["../outside.md"]
        self.assert_error("invalid evidence reference")

    def test_invalid_interval(self):
        self.lease("2026-12-28T04:09:00Z")
        self.assert_error("invalid lease interval")

    def test_mismatched_main_pin(self):
        self.queue["latest_main_checkpoint"] = "c" * 40
        self.assert_error("main checkpoint pins")

    def test_duplicate_json_keys_rejected(self):
        self.write()
        (self.directory / "execution-map.json").write_text('{"items": {}, "items": {}}')
        with contextlib.redirect_stdout(io.StringIO()) as stdout:
            code = TOOL["main"](["--directory", str(self.directory), "--now", "2026-12-28T04:20:00Z"])
        self.assertEqual(code, 1)
        self.assertFalse(json.loads(stdout.getvalue())["consistent"])


if __name__ == "__main__":
    unittest.main()
