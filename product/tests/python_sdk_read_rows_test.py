"""FINAL-10: a generated `read_<resource>` checks the rows it types, as the TypeScript client does (typed.ts validateReadRows).

The binding comes from the product CLI for the sdk-semantics definition; the client is a stub that answers with the rows under test.
Run: `AIP_BIN=<aip> python3 -m unittest product.tests.python_sdk_read_rows_test` (without AIP_BIN: target/debug/aip or `cargo run`).
"""
import importlib.util
import copy
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Thread
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent.parent
sys.path.insert(0, str(ROOT / "product" / "python"))
from aip_sdk import AipError, connect, validate_read_rows  # noqa: E402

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

    def test_generated_read_validates_the_wire_snapshot_not_the_mutated_query(self):
        fingerprint = "a" * 64
        state = {}
        requests = []

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                requests.append((self.path, body))
                if self.path == state["mutate_at"]:
                    # A caller can retain and update its original mutable query
                    # while the SDK waits for auth or read I/O.
                    live = state["live"]
                    live.clear()
                    live.update(copy.deepcopy(state["changed"]))
                if self.path == "/session":
                    response = {"ok": True, "principal": {"actorId": "1"}, "remainingMs": 60000}
                elif self.path == "/capabilities":
                    response = {"ok": True, "contractFingerprint": fingerprint,
                                "idWire": state["wire"], "operations": {}}
                elif self.path == "/read":
                    response = {"ok": True, "rows": state["rows"], "contractFingerprint": fingerprint,
                                "deps": [], "maxAgeMs": 0}
                else:
                    self.send_error(404)
                    return
                payload = json.dumps(response).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

        with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as peer:
            thread = Thread(target=peer.serve_forever, daemon=True)
            thread.start()
            try:
                for binding, wire, id_value in ((self.decimal, "decimal-string-v13", "7"),
                                                (self.safe, "safe-number-v13", 7)):
                    scalar = {"read": "Note", "select": ["id"]}
                    body = {"read": "Note", "select": ["body"]}
                    nested = {"read": "Note", "select": [{"account": {"select": ["id"]}}]}
                    stale = {"read": "Note", "select": [{"account": {"select": ["memo"]}}]}
                    limit = {**scalar, "limit": 1}
                    cases = (
                        ("auth selection mutation", "/session", scalar, body, [{"id": id_value}], True),
                        ("read selection mutation", "/read", scalar, body, [{"body": "note"}], False),
                        ("hidden relation original", "/read", nested, stale, [{"account": None}], True),
                        ("zero rows original", "/session", nested, stale, [], True),
                        ("hidden relation stale sent", "/read", stale, nested, [{"account": None}], False),
                        ("limit mutation", "/read", limit, {**scalar, "limit": 2},
                         [{"id": id_value}, {"id": id_value}], False),
                    )
                    for name, mutate_at, original, changed, rows, expected in cases:
                        with self.subTest(wire=wire, case=name):
                            live = copy.deepcopy(original)
                            state.update(live=live, changed=changed, mutate_at=mutate_at, rows=rows, wire=wire)
                            start = len(requests)
                            client = connect(f"http://127.0.0.1:{peer.server_port}", "fixture", fingerprint, timeout=5)
                            if expected:
                                self.assertEqual(binding.read_note(client, live), rows)
                            else:
                                with self.assertRaises(AipError) as caught:
                                    binding.read_note(client, live)
                                self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
                            self.assertEqual(live, changed)
                            self.assertEqual([b for path, b in requests[start:] if path == "/read"],
                                             [{"query": original}])
            finally:
                peer.shutdown()
                thread.join(5)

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


class ReadSelectionCardinalityTest(unittest.TestCase):
    """Same selection proof for empty, hidden and populated read results.

    This source-local test exercises the actual function called by the
    generated read_<resource> wrapper. It does not require a built CLI.
    """

    @staticmethod
    def descriptor(depth=2):
        identity = {"type": "Id", "nullable": False}
        text = {"type": "Text", "nullable": False}
        scalar = {"id": identity, "name": text}
        return {
            "Station": {"root": True, "maxRows": 5, "traverseDepth": depth,
                        "fields": scalar, "traverse": {"site": {"target": "Site", "select": ["id", "name", "zone", "samples"]}},
                        "traverseMany": {"samples": {"target": "Sample", "select": ["id", "value", "station"], "maxLimit": 2}}},
            "Site": {"root": False, "maxRows": 5, "fields": {**scalar, "hidden": text},
                     "traverse": {"zone": {"target": "Zone", "select": ["id", "sector"]}},
                     "traverseMany": {"samples": {"target": "Sample", "select": ["id"], "maxLimit": 2}}},
            "Zone": {"root": False, "maxRows": 5, "fields": scalar,
                     "traverse": {"sector": {"target": "Sector", "select": ["id", "station"]}}},
            "Sector": {"root": False, "maxRows": 5, "fields": scalar,
                       "traverse": {"station": {"target": "Station", "select": ["id"]}}},
            "Sample": {"root": False, "maxRows": 5, "fields": {"id": identity, "value": {"type": "Int", "nullable": False}},
                       "traverse": {"station": {"target": "Station", "select": ["id"]}}},
        }

    @staticmethod
    def query(*selected):
        return {"read": "Station", "select": list(selected)}

    @staticmethod
    def rel(key, *selected, **extra):
        return {key: {"select": list(selected), **extra}}

    def cases(self, wire):
        id_value = 31 if wire == "safe-number-v13" else "31"
        site = self.rel("site", "id")
        samples = self.rel("samples", "id", limit=1)
        nested = self.rel("site", self.rel("zone", "id"))
        deep = self.rel("site", self.rel("zone", self.rel("sector", "id")))
        too_deep = self.rel("site", self.rel("zone", self.rel("sector", self.rel("station", "id"))))
        cases = [
            ("empty valid scalar", self.query("id"), [], 2, True),
            ("relation-only valid empty", self.query(site), [], 2, True),
            ("hidden valid to-one", self.query(site), [{"site": None}], 2, True),
            ("present valid to-one", self.query(site), [{"site": {"id": id_value}}], 2, True),
            ("empty allowed to-one projection", self.query(self.rel("site")), [{"site": {}}], 2, True),
            ("empty valid collection", self.query(samples), [{"samples": []}], 2, True),
            ("present valid collection", self.query(samples), [{"samples": [{"id": id_value}]}], 2, True),
            ("legal deeper selection with null", self.query(nested), [{"site": None}], 3, True),
            ("legal depth-four selection", self.query(deep), [], 4, True),
            ("populated scalar", self.query("id"), [{"id": id_value}], 2, True),
            ("unknown root", self.query("removedField"), [], 2, False),
            ("duplicate scalar root", self.query("id", "id"), [], 2, False),
            ("duplicate relation root", self.query(site, site), [], 2, False),
            ("unknown relationship", self.query(self.rel("removedRelation", "id")), [], 2, False),
            ("malformed relation options", self.query({"site": {"select": ["id"], "limit": 1}}), [], 2, False),
            ("hidden unknown child", self.query(self.rel("site", "removedField")), [{"site": None}], 2, False),
            ("hidden undeclared field", self.query(self.rel("site", "hidden")), [{"site": None}], 2, False),
            ("hidden duplicate child", self.query(self.rel("site", "id", "id")), [{"site": None}], 2, False),
            ("empty unknown collection field", self.query(self.rel("samples", "removedField")), [{"samples": []}], 2, False),
            ("empty duplicate collection", self.query(self.rel("samples", "id", "id")), [{"samples": []}], 2, False),
            ("empty collection selection", self.query(self.rel("samples")), [{"samples": []}], 2, False),
            ("collection limit too large", self.query(self.rel("samples", "id", limit=3)), [], 2, False),
            ("omitted root limit", self.query("id"), [{"id": id_value}], 2, True),
            ("explicit root limit", {**self.query("id"), "limit": 1}, [{"id": id_value}], 2, True),
            ("null root limit empty reply", {**self.query("id"), "limit": None}, [], 2, False),
            ("null root limit populated reply", {**self.query("id"), "limit": None}, [{"id": id_value}], 2, False),
            ("omitted collection limit", self.query(self.rel("samples", "id")), [{"samples": [{"id": id_value}]}], 2, True),
            ("null collection limit empty reply", self.query(self.rel("samples", "id", limit=None)), [], 2, False),
            ("null collection limit populated reply", self.query(self.rel("samples", "id", limit=None)), [{"samples": [{"id": id_value}]}], 2, False),
            ("collection nested relation", self.query(self.rel("samples", self.rel("station", "id"))), [{"samples": []}], 2, False),
            ("to-many nested under to-one", self.query(self.rel("site", self.rel("samples", "id"))), [{"site": None}], 3, False),
            ("default depth exceeded by null", self.query(nested), [{"site": None}], 2, False),
            ("depth-three exceeded by empty", self.query(deep), [], 3, False),
            ("depth-four exceeded by hidden", self.query(too_deep), [{"site": None}], 4, False),
            ("invalid binding depth", self.query("id"), [], 5, False),
            ("invalid binding depth bool", self.query("id"), [], True, False),
            ("still rejects wrong populated scalar", self.query("id"), [{"id": None}], 2, False),
        ]
        return cases

    def assert_projection(self, rows, query, depth, wire, expected):
        if expected:
            self.assertEqual(validate_read_rows(rows, query, self.descriptor(depth), wire), rows)
        else:
            with self.assertRaises(AipError) as caught:
                validate_read_rows(rows, query, self.descriptor(depth), wire)
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")

    def test_selection_is_validated_before_row_cardinality(self):
        for wire in ("decimal-string-v13", "safe-number-v13"):
            for name, query, rows, depth, expected in self.cases(wire):
                with self.subTest(wire=wire, case=name):
                    self.assert_projection(rows, query, depth, wire, expected)

    def test_actual_default_http_read_then_generated_validation_boundary(self):
        # Local controlled peer returns the selected rows even for stale
        # projections, so the generated validator is what decides the typed
        # result. No live AIP compiler, server or policy behavior is claimed.
        fingerprint = "a" * 64
        state = {"rows": [], "query": None, "wire": "safe-number-v13"}
        requests = []
        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_POST(self):
                body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
                if self.path == "/session":
                    response = {"ok": True, "principal": {"actorId": "1"}, "remainingMs": 60000}
                elif self.path == "/capabilities":
                    response = {"ok": True, "contractFingerprint": fingerprint, "idWire": state["wire"], "operations": {}}
                elif self.path == "/read":
                    requests.append(body)
                    response = {"ok": True, "rows": state["rows"], "contractFingerprint": fingerprint, "deps": [], "maxAgeMs": 0}
                else:
                    self.send_error(404)
                    return
                payload = json.dumps(response).encode("utf-8")
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)

        with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as peer:
            thread = Thread(target=peer.serve_forever, daemon=True)
            thread.start()
            try:
                for wire in ("decimal-string-v13", "safe-number-v13"):
                    state["wire"] = wire
                    client = connect(f"http://127.0.0.1:{peer.server_port}", "fixture", fingerprint, timeout=5)
                    for name, query, rows, depth, expected in self.cases(wire):
                        with self.subTest(wire=wire, case=name):
                            state["rows"] = rows
                            # This is the same actual SDK call/validator boundary
                            # emitted by the generator's read_<resource> methods.
                            received = client.read(copy.deepcopy(query))
                            self.assertEqual(requests[-1], {"query": query})
                            self.assert_projection(received, query, depth, wire, expected)
            finally:
                peer.shutdown()
                thread.join(5)
        self.assertEqual(len(requests), 2 * len(self.cases("safe-number-v13")))



class ReportStoredIntegerValidationTest(unittest.TestCase):
    """Private generated report consumer, executable without a product binary."""

    def test_exact_signed_group_values_not_computed_count(self):
        from aip_sdk import _validate_report_output, validate_operation_output
        descriptors = {"group0": {"type": "Int", "nullable": True, "storedInt": True},
                       "group1": {"type": "Int", "nullable": False, "storedInt": True, "range": [-10, 10]},
                       "count": {"type": "Int", "nullable": False},
                       "sum": {"type": "Decimal<38,2>", "nullable": False}}
        for wire in ("decimal-string-v13", "safe-number-v13"):
            for value in (-9223372036854775808, -9007199254740992, None, 0, 9007199254740992, 9223372036854775807):
                row = {"group0": value, "group1": 10, "count": 1, "sum": "1.00"}
                self.assertEqual(_validate_report_output(row, descriptors, wire, {}), row)
            row = {"group0": 0, "group1": -10, "count": 1, "sum": "1.00"}
            for key, bad in (("group0", -9223372036854775809), ("group0", 9223372036854775808),
                             ("group0", True), ("group0", "7"), ("group0", 7.0),
                             ("group1", -11), ("group1", 11), ("group1", None),
                             ("count", 9007199254740992), ("count", False), ("sum", 1)):
                with self.subTest(wire=wire, key=key, bad=bad), self.assertRaises(AipError) as caught:
                    _validate_report_output({**row, key: bad}, descriptors, wire, {})
                self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")
            with self.assertRaises(AipError) as caught:
                validate_operation_output({"value": 9007199254740992}, {"value": {"type": "Int", "nullable": False}}, wire)
            self.assertEqual(caught.exception.code, "CLIENT.PROTOCOL_ERROR")


if __name__ == "__main__":
    unittest.main()
