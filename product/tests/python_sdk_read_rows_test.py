"""FINAL-10: a generated `read_<resource>` checks the rows it types, as the TypeScript client does (typed.ts validateReadRows).

The binding comes from the product CLI for the sdk-semantics definition; the client is a stub that answers with the rows under test.
Run: `AIP_BIN=<aip> python3 -m unittest product.tests.python_sdk_read_rows_test` (without AIP_BIN: target/debug/aip or `cargo run`).
"""
import importlib.util
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "product" / "python"))
from aip_sdk import AipError  # noqa: E402

DEFINITION = ROOT / "product/tests/fixtures/sdk-semantics/app.aip"
UUID = "0b9f4a52-1c57-4a2b-9a54-0a6f3c1d2e77"


def load_binding(directory: str, wire: str):
    aip = os.environ.get("AIP_BIN") or str(ROOT / "target/debug/aip")
    if aip and Path(aip).exists():
        command = [aip]
    else:
        command = ["cargo", "run", "-q", "-p", "aip-cli", "--bin", "aip", "--"]
    out = Path(directory) / f"binding_{wire}.py"
    result = subprocess.run([*command, "service", "gen", str(DEFINITION), "--lang", "python", "--wire", wire, "--out", str(out)],
                            cwd=ROOT, capture_output=True, text=True)
    assert result.returncode == 0, result.stderr
    spec = importlib.util.spec_from_file_location(out.stem, out)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Stub:
    def __init__(self, rows):
        self.rows = rows

    def read(self, query):
        return self.rows


class ReadRowValidationTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.directory = tempfile.TemporaryDirectory()
        cls.decimal = load_binding(cls.directory.name, "decimal")
        cls.safe = load_binding(cls.directory.name, "safe")

    @classmethod
    def tearDownClass(cls):
        cls.directory.cleanup()

    def read_account(self, rows, select=("id", "label", "balance", "cap")):
        query = {"read": "Account", "select": list(select)}
        return self.decimal.read_account(Stub(rows), query)

    def test_a_well_formed_result_passes_and_keeps_null_and_exact_decimals(self):
        rows = [{"id": UUID, "label": "a", "balance": "1234567890.30", "cap": None}]
        self.assertEqual(self.read_account(rows), rows)
        self.assertEqual(self.read_account([]), [])

    def test_a_missing_extra_or_mistyped_field_is_a_protocol_error(self):
        good = {"id": UUID, "label": "a", "balance": "1.00", "cap": None}
        bad = {
            "missing key": {k: v for k, v in good.items() if k != "cap"},
            "extra key": {**good, "memo": None},
            "number for a decimal": {**good, "balance": 1.0},
            "decimal beyond its scale": {**good, "balance": "1.001"},
            "null for a non-null field": {**good, "label": None},
            "id of another shape": {**good, "id": "7"},
            "text over its type": {**good, "label": 5},
        }
        for name, row in bad.items():
            with self.subTest(name), self.assertRaises(AipError) as caught:
                self.read_account([row])
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
            self.assertNotIn("1234567890", str(caught.exception))

    def test_more_rows_than_the_limit_is_refused(self):
        row = {"id": UUID}
        with self.assertRaises(AipError):
            self.decimal.read_account(Stub([row, row]), {"read": "Account", "select": ["id"], "limit": 1})
        with self.assertRaises(AipError):
            self.decimal.read_account(Stub([row] * 21), {"read": "Account", "select": ["id"]})

    def test_a_to_one_relation_is_null_or_a_record_of_the_selected_fields(self):
        query = {"read": "Note", "select": ["id", {"account": {"select": ["id", "label"]}}]}
        ok = [{"id": "1", "account": {"id": UUID, "label": "a"}}, {"id": "2", "account": None}]
        self.assertEqual(self.decimal.read_note(Stub(ok), query), ok)
        for row in ({"id": "1", "account": {"id": UUID}}, {"id": "1", "account": {"id": UUID, "label": "a", "memo": None}},
                    {"id": "1", "account": [{"id": UUID, "label": "a"}]}, {"id": "1"}):
            with self.subTest(row), self.assertRaises(AipError):
                self.decimal.read_note(Stub([row]), query)

    def test_the_safe_number_wire_takes_numbers_and_refuses_strings(self):
        query = {"read": "Product", "select": ["id", "stock", "price"]}
        self.assertEqual(self.safe.read_product(Stub([{"id": 7, "stock": 3, "price": "1.50"}]), query)[0]["id"], 7)
        with self.assertRaises(AipError):
            self.safe.read_product(Stub([{"id": "7", "stock": 3, "price": "1.50"}]), query)
        self.assertEqual(self.decimal.read_product(Stub([{"id": "7", "stock": 3, "price": "1.50"}]), query)[0]["id"], "7")
        with self.assertRaises(AipError):
            self.decimal.read_product(Stub([{"id": 7, "stock": 3, "price": "1.50"}]), query)


class ReadTimeResultValidationTest(unittest.TestCase):
    """The typed read consumer must accept the exact native UTC result, not reinterpret it as worker input."""

    descriptors = {
        "Clock": {"root": True, "maxRows": 5, "fields": {
            "at": {"type": "Time", "nullable": False},
            "checked": {"type": "Time", "nullable": True},
        }, "traverse": {}}
    }

    def read(self, values, field="at"):
        from aip_sdk import validate_read_rows
        rows = [{field: value} for value in values]
        query = {"read": "Clock", "select": [field]}
        return validate_read_rows(rows, query, self.descriptors, "decimal-string-v13")

    def test_native_utc_normalized_year_boundaries_are_valid_read_results(self):
        # PostgreSQL 17 to_json/json_build_object converts these four-digit inputs:
        # 9999-12-31T23:59:59-14:00, 0001-01-01T00:00:00+14:00.
        values = ["10000-01-01T13:59:59+00:00", "0001-12-31T10:00:00+00:00 BC",
                  "2026-12-28T01:15:02.345678+00:00"]
        self.assertEqual(self.read(values), [{"at": value} for value in values])
        self.assertEqual(self.read([None, values[0]], "checked"), [{"checked": None}, {"checked": values[0]}])

    def test_read_only_exception_does_not_change_worker_scalar_or_calendar_rules(self):
        from aip_sdk import validate_operation_output
        for value in ["10000-01-01T13:59:59+00:00", "0001-12-31T10:00:00+00:00 BC"]:
            with self.subTest(worker_output=value), self.assertRaises(AipError) as caught:
                validate_operation_output({"at": value}, {"at": {"type": "Time", "nullable": False}}, "decimal-string-v13")
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
        for value in [None, "0000-12-31T10:00:00+00:00", "10000-02-30T00:00:00+00:00",
                      "10000-01-01T00:00:00+00:00 BC", "0001-12-31T25:00:00+00:00 BC",
                      "0001-12-31T10:00:00+01:00 BC", "2026-02-29T00:00:00Z"]:
            with self.subTest(read=value), self.assertRaises(AipError) as caught:
                self.read([value])
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")


if __name__ == "__main__":
    unittest.main()
