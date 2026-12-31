"""Public reviewer controls, never private held-out benchmarks or a provider."""
from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import acceptance
from reference import MODES, PHASES, read_json, reference

HERE = Path(__file__).resolve().parent
CATALOGUE = [{"sku": "a", "stock": 10, "unit_cents": 99}, {"sku": "z", "stock": 8, "unit_cents": 101}]


def op(rid, kind, **fields):
    return {"request_id": rid, "kind": kind, **fields}


def line(key, sku, amount):
    return {"line_id": key, "sku": sku, "quantity": amount}


def place(rid, key, first, second):
    return op(rid, "place", order_id=key, lines=[first, second])


def status(rid, key, outcome):
    return op(rid, "provider_result", order_id=key, result=outcome)


def cancel(rid, key, line_id):
    return op(rid, "cancel_line", order_id=key, line_id=line_id)


def read(rid, key):
    return op(rid, "read_order", order_id=key)


def inventory(rid):
    return op(rid, "read_inventory")


def case(key, phase, operations, catalogue=CATALOGUE):
    return {"case_id": key, "phase": phase, "catalogue": catalogue, "operations": operations}


def pack(*cases):
    return {"schema_version": 1, "cases": list(cases)}


def encode(value):
    return json.dumps(value).encode()


def balance(sku, initial, available, reserved, committed):
    return {"sku": sku, "initial": initial, "available": available, "reserved": reserved, "committed": committed}


class ReferenceTests(unittest.TestCase):
    def trace(self, phase, operations):
        result = reference(pack(case("independent", phase, operations)))
        native, integration = (row["observations"] for row in result["cases"])
        self.assertEqual([r["request_id"] for r in native], [op["request_id"] for op in operations])
        self.assertEqual([{**r, "http_status": None} for r in integration], native)
        with_status = {row["request_id"]: row for row in integration}
        return with_status

    def test_registered_ids_unchanged_and_public_example_actual_command(self):
        registry = read_json(HERE.parents[1] / "domain_registry.json")
        spec = read_json(HERE / "requirements.json")
        domain = next(row for row in registry["domains"] if row["id"] == "S02")
        assertions = [row["id"] for phase in domain["phases"].values() for mode in phase["assertions"].values() for row in mode]
        self.assertEqual(assertions, spec["registered_assertions"])
        all_assertions = [row["id"] for d in registry["domains"] for phase in d["phases"].values() for mode in phase["assertions"].values() for row in mode]
        self.assertEqual((len(all_assertions), len(set(all_assertions))), (60, 60))
        run = subprocess.run([sys.executable, str(HERE / "reference.py"), "--input", str(HERE / "public_example_input.json")], capture_output=True, check=True)
        self.assertEqual(run.stdout, (HERE / "public_example_output.json").read_bytes())
        result = json.loads(run.stdout)
        self.assertEqual((len(result["cases"]), sum(len(c["observations"]) for c in result["cases"])), (6, 46))
        rows = {c["phase"]: c["observations"] for c in result["cases"] if c["mode"] == "native"}
        # Independent hand-calculated prices, not just comparing the generated file to itself.
        self.assertEqual(rows["initial"][0]["order"]["quoted_total_cents"], 2*99 + 101)
        self.assertEqual(rows["change1"][0]["order"]["quoted_total_cents"], 4*99 + 5*101 - 51)
        self.assertEqual(rows["change2"][1]["order"]["remaining_total_cents"], 2*101)

    def test_atomic_combined_same_sku_demand_and_corrected_retry(self):
        rows = self.trace("initial", [place("first", "order", line("x", "a", 6), line("y", "a", 5)),
            inventory("empty"), read("absent", "order"), place("unknown", "order", line("x", "a", 3), line("y", "absent", 1)),
            inventory("after-unknown"), place("retry", "order", line("x", "a", 6), line("y", "a", 4)),
            inventory("after"), place("conflict", "order", line("x", "a", 1), line("y", "a", 1)), inventory("stable")])
        untouched = [balance("a", 10, 10, 0, 0), balance("z", 8, 8, 0, 0)]
        self.assertEqual(rows["first"]["code"], "INSUFFICIENT_STOCK")
        self.assertEqual(rows["absent"]["code"], "NOT_FOUND")
        self.assertEqual(rows["empty"]["inventory"], untouched)
        self.assertEqual(rows["after-unknown"]["inventory"], untouched)
        self.assertEqual(rows["unknown"]["http_status"], 404)
        self.assertEqual(rows["retry"]["order"]["quoted_total_cents"], 990)
        self.assertEqual(rows["after"]["inventory"], [balance("a", 10, 0, 10, 0), untouched[1]])
        self.assertEqual(rows["conflict"]["code"], "STATE_CONFLICT")
        self.assertEqual(rows["stable"]["inventory"], rows["after"]["inventory"])

    def test_provider_confirmation_and_decline_conserve_stock_and_replay(self):
        a, b = line("x", "a", 3), line("y", "z", 2)
        rows = self.trace("initial", [place("a", "one", a, b), place("same", "one", a, b), inventory("reserved"),
            status("confirmed", "one", "confirmed"), status("repeat", "one", "confirmed"),
            status("opposite", "one", "declined"), inventory("committed"), place("b", "two", a, b),
            status("decline", "two", "declined"), status("decline-repeat", "two", "declined"), inventory("after"), read("one", "one")])
        self.assertEqual(rows["same"]["code"], "REPLAYED")
        self.assertEqual(rows["reserved"]["inventory"], [balance("a", 10, 7, 3, 0), balance("z", 8, 6, 2, 0)])
        committed = [balance("a", 10, 7, 0, 3), balance("z", 8, 6, 0, 2)]
        self.assertEqual(rows["committed"]["inventory"], committed)
        self.assertEqual(rows["after"]["inventory"], committed)
        self.assertEqual(rows["repeat"]["code"], "REPLAYED")
        self.assertEqual(rows["opposite"]["code"], "STATE_CONFLICT")
        self.assertEqual(rows["decline-repeat"]["code"], "REPLAYED")
        self.assertEqual(rows["decline"]["order"]["remaining_total_cents"], 0)
        self.assertEqual(rows["decline"]["order"]["quoted_total_cents"], 499)
        self.assertEqual(rows["one"]["order"]["remaining_total_cents"], 499)
        # Earlier returned observations are not mutated by later state changes.
        self.assertEqual(rows["a"]["order"]["state"], "RESERVED")
        self.assertEqual(rows["confirmed"]["order"]["state"], "CONFIRMED")

    def test_tier_exact_threshold_and_integer_half_up_per_line(self):
        first = line("z-line", "a", 4)
        second = line("a-line", "z", 5)
        initial = self.trace("initial", [place("a", "tier", first, second)])["a"]["order"]
        tier = self.trace("change1", [place("a", "tier", first, second)])["a"]["order"]
        self.assertEqual(initial["quoted_total_cents"], 901)
        self.assertEqual(tier["quoted_total_cents"], 850)
        self.assertEqual([(r["line_id"], r["discount_cents"], r["line_total_cents"]) for r in tier["lines"]],
                         [("a-line", 51, 454), ("z-line", 0, 396)])
        same = self.trace("change1", [place("a", "split", line("x", "a", 3), line("y", "a", 3))])["a"]["order"]
        self.assertEqual(same["quoted_total_cents"], 594)  # Do not combine line quantities for tier.
        half = self.trace("change1", [place("a", "other", line("x", "a", 5), line("y", "z", 1))])["a"]["order"]
        self.assertEqual(half["quoted_total_cents"], 546)  # 495 - 50 + 101.

    def test_cancel_only_one_preterminal_line_then_confirm_remaining(self):
        rows = self.trace("change2", [place("a", "order", line("x", "a", 5), line("y", "z", 2)),
            cancel("missing", "order", "unknown"), cancel("cancel", "order", "x"), cancel("again", "order", "x"),
            cancel("second", "order", "y"), inventory("partial"), status("done", "order", "confirmed"),
            cancel("completed", "order", "y"), cancel("old", "order", "x"), inventory("final")])
        self.assertEqual(rows["missing"]["code"], "NOT_FOUND")
        self.assertEqual(rows["cancel"]["order"]["quoted_total_cents"], 647)
        self.assertEqual(rows["cancel"]["order"]["remaining_total_cents"], 202)
        self.assertEqual(rows["again"]["code"], "REPLAYED")
        self.assertEqual(rows["second"]["code"], "STATE_CONFLICT")
        self.assertEqual(rows["partial"]["inventory"], [balance("a", 10, 10, 0, 0), balance("z", 8, 6, 2, 0)])
        self.assertEqual([(r["line_id"], r["state"]) for r in rows["done"]["order"]["lines"]], [("x", "CANCELLED"), ("y", "CONFIRMED")])
        self.assertEqual(rows["completed"]["code"], "STATE_CONFLICT")
        self.assertEqual(rows["old"]["code"], "REPLAYED")
        self.assertEqual(rows["final"]["inventory"], [balance("a", 10, 10, 0, 0), balance("z", 8, 6, 0, 2)])

    def test_cancel_then_decline_releases_only_remaining_and_no_prior_phase_cancel(self):
        ops = [place("a", "order", line("x", "a", 2), line("y", "z", 3)), cancel("cancel", "order", "x"),
               status("decline", "order", "declined"), inventory("end")]
        for phase in PHASES[:2]:
            rows = self.trace(phase, ops)
            self.assertEqual(rows["cancel"]["code"], "UNSUPPORTED_OPERATION")
            self.assertEqual(rows["cancel"]["http_status"], 405)
        rows = self.trace("change2", ops)
        self.assertEqual(rows["decline"]["order"]["remaining_total_cents"], 0)
        self.assertEqual([(r["line_id"], r["state"]) for r in rows["decline"]["order"]["lines"]], [("x", "CANCELLED"), ("y", "RELEASED")])
        self.assertEqual(rows["end"]["inventory"], [balance("a", 10, 10, 0, 0), balance("z", 8, 8, 0, 0)])

    def test_case_isolation_and_input_guard(self):
        isolated = reference(pack(case("one", "initial", [place("a", "order", line("x", "a", 3), line("y", "z", 2))]),
                                  case("two", "initial", [read("none", "order"), inventory("clean")])), ("native",))
        self.assertEqual(isolated["cases"][1]["observations"][0]["code"], "NOT_FOUND")
        self.assertEqual(isolated["cases"][1]["observations"][1]["inventory"], [balance("a", 10, 10, 0, 0), balance("z", 8, 8, 0, 0)])
        for ops in ([place("a", "order", line("x", "a", True), line("y", "z", 1))],
                    [place("a", "order", line("x", "a", 1), line("x", "z", 1))],
                    [status("a", "order", "external")], [inventory("a"), inventory("a")]):
            with self.subTest(ops=ops), self.assertRaises(ValueError):
                reference(pack(case("invalid", "initial", ops)))

    def test_comparator_exact_actual_cli_and_independent_mutants_keep_denominator(self):
        # Public independent fixture separate from the published example.
        expected = reference(pack(*[case("independent-" + phase, phase, [place("a", "order", line("x", "a", 5), line("y", "z", 2)),
            cancel("cancel", "order", "x"), inventory("between"), status("done", "order", "confirmed"), read("read", "order"), inventory("final")]) for phase in PHASES]))
        expected_bytes = encode(expected)
        pin = sha256(expected_bytes).hexdigest()
        def selected(phase, mode):
            return {"schema_version": 1, "cases": [row for row in expected["cases"] if row["phase"] == phase and row["mode"] == mode]}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            want, got = root / "expected.json", root / "actual.json"
            want.write_bytes(expected_bytes)
            for phase in PHASES:
                for mode in MODES:
                    got.write_bytes(encode(selected(phase, mode)))
                    run = subprocess.run([sys.executable, str(HERE / "acceptance.py"), "--expected", str(want), "--expected-sha256", pin,
                                          "--actual", str(got), "--phase", phase, "--mode", mode], capture_output=True, check=True)
                    result = json.loads(run.stdout)
                    self.assertEqual((result["passed"], result["expected_observations"], result["matched_observations"]), (True, 6, 6))
            absent = root / "missing.json"
            run = subprocess.run([sys.executable, str(HERE / "acceptance.py"), "--expected", str(want), "--expected-sha256", pin,
                                  "--actual", str(absent), "--phase", "change2", "--mode", "integration"], capture_output=True, check=False)
            missing = json.loads(run.stdout)
            self.assertEqual((run.returncode, missing["passed"], missing["expected_observations"]), (1, False, 6))
        base = selected("change2", "integration")
        mutations = [
            lambda x: x["cases"][0]["observations"][1]["order"].__setitem__("remaining_total_cents", 647),
            lambda x: x["cases"][0]["observations"][2]["inventory"][0].__setitem__("available", 5),
            lambda x: x["cases"][0]["observations"][3]["order"]["lines"][0].__setitem__("state", "CONFIRMED"),
            lambda x: x["cases"][0]["observations"][0].__setitem__("http_status", 200),
            lambda x: x["cases"][0]["observations"][-1]["inventory"][0].__setitem__("committed", True),
            lambda x: x["cases"][0]["observations"].pop(), lambda x: x["cases"].clear(),
            lambda x: x["cases"].append(deepcopy(x["cases"][0])),
        ]
        for mutation in mutations:
            changed = deepcopy(base)
            mutation(changed)
            result = acceptance.compare(expected_bytes, encode(changed), pin, "change2", "integration")
            self.assertEqual((result["passed"], result["expected_observations"]), (False, 6))
        malformed = acceptance.compare(expected_bytes, b'{"schema_version":1,"schema_version":1,"cases":[]}', pin, "change2", "integration")
        self.assertEqual((malformed["passed"], malformed["expected_observations"]), (False, 6))
        with self.assertRaisesRegex(ValueError, "expected trace pin mismatch"):
            acceptance.compare(expected_bytes, encode(base), "0"*64, "change2", "integration")


if __name__ == "__main__":
    unittest.main()
