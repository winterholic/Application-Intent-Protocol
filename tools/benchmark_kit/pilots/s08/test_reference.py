"""Public, exploratory reviewer oracle controls; not hidden benchmark cases."""
from copy import deepcopy
from hashlib import sha256
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from zoneinfo import TZPATH

from reference import MODES, PHASES, reference, strict_object, zone_from_pin

HERE = Path(__file__).resolve().parent
START = "2026-01-15T06:00:00Z"


def op(request_id, kind, **fields):
    return {"request_id": request_id, "kind": kind, **fields}


def ingest(request, key, station, weight, event=START):
    return op(request, "ingest", id=key, station=station, event_time=event, weight_grams=weight)


def read(request, day=None):
    return op(request, "read", day=day)


def adjust(request, key, target, delta):
    return op(request, "adjust", id=key, record_id=target, delta_grams=delta)


def advance(request, seconds):
    return op(request, "advance_clock", seconds=seconds)


def config(request, interval):
    return op(request, "configure", interval_seconds=interval)


def case(key, phase, operations, start=START):
    return {"case_id": key, "phase": phase, "clock_start": start, "operations": operations}


def pack(*cases):
    return {"schema_version": 1, "cases": list(cases)}


def group(station, count, grams):
    return {"station": station, "count": count, "weight_grams": grams}


class ReferenceTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.zone_path = Path(os.environ["S08_TZIF"]) if "S08_TZIF" in os.environ else next(
            Path(root) / "America/New_York" for root in TZPATH if (Path(root) / "America/New_York").is_file())
        cls.zone_pin = os.environ.get("S08_TZ_SHA256", sha256(cls.zone_path.read_bytes()).hexdigest())
        cls.zone = zone_from_pin(cls.zone_path, cls.zone_pin)

    def trace(self, phase, ops):
        result = reference(pack(case("independent", phase, ops)), self.zone)
        native, integration = (row["observations"] for row in result["cases"])
        self.assertEqual([r["request_id"] for r in native], [o["request_id"] for o in ops])
        self.assertEqual([{**r, "http_status": None} for r in integration], native)
        return native, integration

    def trace_groups(self, phase, ops):
        return {r["request_id"]: r["groups"] for r in self.trace(phase, ops)[0] if r["code"] == "READ"}

    def test_public_example_matches_independently_generated_trace(self):
        provided = json.loads((HERE / "public_example_input.json").read_text())
        expected = json.loads((HERE / "public_example_output.json").read_text())
        actual = reference(provided, self.zone)
        self.assertEqual(actual, expected)
        self.assertEqual(len(actual["cases"]), 6)
        self.assertEqual(sum(len(row["observations"]) for row in actual["cases"]), 54)

    def test_initial_snapshot_isolated_stable_ascii_order_and_no_automatic_refresh(self):
        ops = [ingest("a", "one", "z", 4), ingest("b", "two", "A", 9), read("before"),
               op("refresh", "refresh"), read("sorted"), ingest("dup", "two", "z", 999),
               ingest("c", "three", "A", 7), advance("later", 7200), read("stale"),
               op("refresh2", "refresh"), read("final")]
        native, integration = self.trace("initial", ops)
        rows = {r["request_id"]: r for r in native}
        self.assertEqual(rows["before"]["groups"], [])
        self.assertEqual(rows["sorted"]["groups"], [group("A", 1, 9), group("z", 1, 4)])
        self.assertEqual(rows["stale"]["groups"], rows["sorted"]["groups"])
        self.assertEqual(rows["final"]["groups"], [group("A", 2, 16), group("z", 1, 4)])
        self.assertEqual(rows["dup"]["code"], "DUPLICATE_ID")
        self.assertEqual(integration[5]["http_status"], 409)
        # Repeating a case under another identifier cannot inherit its records.
        separate = reference(pack(case("first", "initial", ops), case("second", "initial", [read("empty")])), self.zone, ("native",))
        self.assertEqual(separate["cases"][1]["observations"][0]["groups"], [])

    def test_day_filter_uses_real_business_zone_spring_and_fall_not_clock(self):
        events = [("spring-prev", "2026-03-08T04:59:59Z", 1), ("spring-midnight", "2026-03-08T05:00:00Z", 2),
                  ("spring-after", "2026-03-08T07:00:00Z", 4), ("fall-prev", "2026-11-01T03:59:59Z", 8),
                  ("fall-midnight", "2026-11-01T04:00:00Z", 16), ("fall-first", "2026-11-01T05:30:00Z", 32),
                  ("fall-second", "2026-11-01T06:30:00Z", 64)]
        ops = [ingest(key, key, "s", weight, point) for key, point, weight in events] + [op("refresh", "refresh"),
            read("mar7", "2026-03-07"), read("mar8", "2026-03-08"), read("oct31", "2026-10-31"),
            read("nov1", "2026-11-01"), read("absent", "2026-01-15"), read("all")]
        ny = self.trace_groups("change1", ops)
        self.assertEqual(ny, {"mar7": [group("s", 1, 1)], "mar8": [group("s", 2, 6)],
                             "oct31": [group("s", 1, 8)], "nov1": [group("s", 3, 112)],
                             "absent": [], "all": [group("s", 7, 127)]})
        utc = self.trace_groups("initial", ops)
        self.assertEqual(utc["mar8"], [group("s", 3, 7)])
        self.assertEqual(utc["nov1"], [group("s", 4, 120)])
        self.assertEqual(utc["all"], ny["all"])

    def test_change2_cutoff_is_from_last_refresh_not_configuration_or_write(self):
        ops = [ingest("a", "one", "s", 10), op("explicit", "refresh"), advance("clock5", 5),
               adjust("add", "x", "one", 3), config("interval", 10), advance("clock9", 4), read("before"),
               advance("clock10", 1), read("at"), adjust("second", "y", "one", 2), read("same"),
               advance("clock15", 5), config("shorter", 5), read("changed-cutoff"),
               adjust("third", "z", "one", 4), config("longer", 20), advance("clock34", 19), read("still-stale"),
               advance("clock35", 1), read("new-cutoff")]
        self.assertEqual(self.trace_groups("change2", ops), {
            "before": [group("s", 1, 10)], "at": [group("s", 1, 13)], "same": [group("s", 1, 13)],
            "changed-cutoff": [group("s", 1, 15)], "still-stale": [group("s", 1, 15)], "new-cutoff": [group("s", 1, 19)]})

    def test_adjustment_zero_weight_refusals_no_refresh_or_extra_count(self):
        ops = [ingest("a", "one", "s", 3), ingest("b", "two", "s", 4), op("refresh", "refresh"),
               adjust("zero", "one", "one", -3), adjust("negative", "retry", "one", -1),
               adjust("missing", "unknown", "missing", 1), adjust("duplicate", "one", "two", 1), read("stale"),
               adjust("retry", "retry", "one", 1), op("refresh2", "refresh"), read("after")]
        native, integration = self.trace("change2", ops)
        rows = {r["request_id"]: r for r in native}
        self.assertEqual(rows["stale"]["groups"], [group("s", 2, 7)])
        self.assertEqual(rows["after"]["groups"], [group("s", 2, 5)])
        self.assertEqual([(r["code"], r["http_status"]) for r in integration], [
            ("INGESTED", 201), ("INGESTED", 201), ("REFRESHED", 200), ("ADJUSTED", 201),
            ("NEGATIVE_WEIGHT", 422), ("NOT_FOUND", 404), ("DUPLICATE_ID", 409), ("READ", 200),
            ("ADJUSTED", 201), ("REFRESHED", 200), ("READ", 200)])
        # Committed zero weight still counts as a record.
        self.assertEqual(self.trace_groups("change2", [ingest("a", "one", "s", 3), adjust("b", "x", "one", -3),
            op("refresh", "refresh"), read("zero")])["zero"], [group("s", 1, 0)])

    def test_initial_change1_unsupported_operations_do_not_mutate(self):
        for phase in PHASES[:2]:
            native, integration = self.trace(phase, [ingest("a", "one", "s", 2), adjust("b", "x", "one", 3),
                config("c", 1), op("refresh", "refresh"), advance("clock", 99), read("last")])
            self.assertEqual([r["code"] for r in native], ["INGESTED", "UNSUPPORTED_OPERATION", "UNSUPPORTED_OPERATION", "REFRESHED", "CLOCK_ADVANCED", "READ"])
            self.assertEqual([r["http_status"] for r in integration], [201, 405, 405, 200, None, 200])
            self.assertEqual(native[-1]["groups"], [group("s", 1, 2)])

    def test_change2_fresh_empty_snapshot_clock_start_and_default_interval(self):
        ops = [ingest("a", "one", "s", 5), read("initial"), advance("before", 59), read("under"), advance("at", 1), read("ready")]
        self.assertEqual(self.trace_groups("change2", ops), {"initial": [], "under": [], "ready": [group("s", 1, 5)]})

    def test_bad_pin_or_public_input_rejected_not_scored(self):
        with self.assertRaisesRegex(ValueError, "timezone file SHA256 mismatch"):
            zone_from_pin(self.zone_path, "0" * 64)
        with self.assertRaisesRegex(ValueError, "duplicate public input key"):
            json.loads('{"a":1,"a":2}', object_pairs_hook=strict_object)
        for ops in ([ingest("a", "one", "s", True)], [config("a", 0)], [adjust("a", "one", "two", 0)],
                    [read("a", "2026-02-30")], [advance("a", -1)], [read("a"), read("a")]):
            with self.subTest(ops=ops), self.assertRaises(ValueError):
                reference(pack(case("invalid", "change2", ops)), self.zone)

    def test_existing_comparator_accepts_independent_trace_and_rejects_mutants(self):
        scenarios = pack(*[case("reference-" + phase, phase, [ingest("a", "one", "s", 10), op("refresh", "refresh"),
            adjust("b", "x", "one", -4), advance("tick", 60), read("final")]) for phase in PHASES])
        expected = reference(scenarios, self.zone)
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            wanted = root / "expected.json"
            wanted.write_text(json.dumps(expected), encoding="utf-8")
            pin = sha256(wanted.read_bytes()).hexdigest()
            def compare(phase, mode, actual):
                path = root / "actual.json"
                path.write_text(json.dumps(actual), encoding="utf-8")
                run = subprocess.run(["node", str(HERE / "acceptance.mjs"), "--expected", str(wanted), "--expected-sha256", pin,
                                      "--actual", str(path), "--phase", phase, "--mode", mode], capture_output=True, text=True, check=False)
                return run.returncode, json.loads(run.stdout)
            for phase in PHASES:
                for mode in MODES:
                    selected = {"schema_version": 1, "cases": [row for row in expected["cases"] if row["phase"] == phase and row["mode"] == mode]}
                    rc, result = compare(phase, mode, selected)
                    self.assertEqual((rc, result["passed"], result["expected_observations"], result["matched_observations"]), (0, True, 5, 5))
            selected = {"schema_version": 1, "cases": [row for row in expected["cases"] if row["phase"] == "change2" and row["mode"] == "integration"]}
            mutants = []
            for field, wrong in (("weight_grams", 10), ("count", 2), ("station", "wrong")):
                mutant = deepcopy(selected); mutant["cases"][0]["observations"][-1]["groups"][0][field] = wrong; mutants.append(mutant)
            mutant = deepcopy(selected); mutant["cases"][0]["observations"][2]["http_status"] = 200; mutants.append(mutant)
            mutant = deepcopy(selected); mutant["cases"][0]["observations"].pop(); mutants.append(mutant)
            mutant = deepcopy(selected); mutant["cases"].clear(); mutants.append(mutant)
            for mutant in mutants:
                rc, result = compare("change2", "integration", mutant)
                self.assertEqual((rc, result["passed"], result["expected_observations"]), (1, False, 5))


if __name__ == "__main__":
    unittest.main()
