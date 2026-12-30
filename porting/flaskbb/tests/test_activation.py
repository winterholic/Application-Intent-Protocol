"""Narrow tests for the production activation-mode helper."""

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from ui.activation import can_use_account


def setting(value_json="false", value_type="boolean", key="activate_account"):
    return {"key": key, "value_type": value_type, "value_json": value_json}


class CanUseAccountTests(unittest.TestCase):
    def test_raw_true_keeps_existing_active_behavior(self):
        self.assertTrue(can_use_account(True, []))
        self.assertTrue(can_use_account(True, None))

    def test_raw_false_is_active_only_for_exact_false_boolean_setting(self):
        self.assertTrue(can_use_account(False, [setting()]))
        self.assertFalse(can_use_account(False, [setting(" false ")]))
        self.assertFalse(can_use_account(False, [setting("\nfalse")]))
        self.assertFalse(can_use_account(False, [setting("true")]))
        self.assertFalse(can_use_account(False, [setting(value_type="string")]))
        self.assertFalse(can_use_account(False, [setting(key="registration_enabled")]))

    def test_missing_ambiguous_or_malformed_setting_fails_closed(self):
        for rows in (None, [], [setting(), setting()], [None], [setting("not-json")],
                     [setting('"false"')], [setting("False")], [setting("0")],
                     [{"key": "activate_account", "value_type": "boolean", "value_json": False}]):
            with self.subTest(rows=rows):
                self.assertFalse(can_use_account(False, rows))
        self.assertFalse(can_use_account(None, [setting()]))
        self.assertFalse(can_use_account(1, [setting()]))


if __name__ == "__main__":
    unittest.main()
