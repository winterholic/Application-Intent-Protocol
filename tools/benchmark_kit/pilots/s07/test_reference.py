"""Public independent state/projection controls, no actual Worker or hidden tests."""
from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import acceptance
from reference import Journal, MODES, PHASES, read_json, reference

HERE = Path(__file__).resolve().parent
STEPS = [{"step_id": "z", "reviewer": "birch", "due_tick": 9}, {"step_id": "a", "reviewer": "amber", "due_tick": 4}]


def op(rid, kind, **fields):
    return {"request_id": rid, "kind": kind, **fields}


def create(rid, key="grant", steps=STEPS):
    return op(rid, "create", application_id=key, steps=steps)


def review(rid, step, review_id, label, key="grant"):
    return op(rid, "review", application_id=key, step_id=step, review_id=review_id, reviewer=label)


def reassign(rid, step, label, key="grant"):
    return op(rid, "reassign", application_id=key, step_id=step, reviewer=label)


def read(rid, key="grant"):
    return op(rid, "read_application", application_id=key)


def reviews(rid, key="grant"):
    return op(rid, "read_reviews", application_id=key)


def resume(rid, key="grant"):
    return op(rid, "resume_due", application_id=key)


def advance(rid, ticks):
    return op(rid, "advance_clock", ticks=ticks)


def restart(rid):
    return op(rid, "restart")


def case(key, phase, ops, clock=0):
    return {"case_id": key, "phase": phase, "clock_start": clock, "operations": ops}


def pack(*cases):
    return {"schema_version": 1, "cases": list(cases)}


def encode(value):
    return json.dumps(value).encode()


class ReferenceTests(unittest.TestCase):
    def trace(self, phase, ops):
        result = reference(pack(case("independent", phase, ops)))
        native, integration = (row["observations"] for row in result["cases"])
        self.assertEqual([r["request_id"] for r in native], [r["request_id"] for r in ops])
        self.assertEqual([{**r, "http_status": None} for r in integration], native)
        return {r["request_id"]: r for r in integration}

    def test_registered_ids_and_public_example_actual_generation(self):
        registry = read_json(HERE.parents[1] / "domain_registry.json")
        ids = [r["id"] for d in registry["domains"] for p in d["phases"].values() for mode in p["assertions"].values() for r in mode]
        self.assertEqual((len(ids), len(set(ids))), (60, 60))
        self.assertEqual([i for i in ids if i.startswith("S07.")], read_json(HERE / "requirements.json")["registered_assertions"])
        run = subprocess.run([sys.executable, str(HERE / "reference.py"), "--input", str(HERE / "public_example_input.json")], capture_output=True, check=True)
        self.assertEqual(run.stdout, (HERE / "public_example_output.json").read_bytes())
        result = json.loads(run.stdout)
        self.assertEqual((len(result["cases"]), sum(len(c["observations"]) for c in result["cases"])), (6, 52))
        rows = {r["phase"]: r["observations"] for r in result["cases"] if r["mode"] == "native"}
        self.assertEqual(rows["initial"][-1]["application"]["completed_reviews"], 2)
        self.assertEqual([h["step_id"] for h in rows["initial"][-1]["application"]["history"]], ["second", "first"])
        self.assertEqual(rows["change1"][3]["reviews"][1]["reviewer"], "cedar")
        self.assertEqual(rows["change2"][6]["resumed_steps"], ["second"])
        self.assertEqual(rows["change2"][8]["resumed_steps"], [])
        self.assertEqual(rows["change2"][-1]["application"]["event_count"], 4)

    def test_quorum_distinct_steps_actual_order_and_idempotence(self):
        rows = self.trace("initial", [create("a"), review("first", "z", "two", "birch"),
            review("repeat", "z", "two", "birch"), review("conflict", "a", "two", "amber"),
            review("second-id", "z", "different", "birch"), read("pending"),
            review("second", "a", "one", "amber"), read("done"), create("replay-create"),
            create("different-create", steps=list(reversed(STEPS)))])
        self.assertEqual(rows["first"]["review_id"], "two")
        self.assertEqual(rows["repeat"]["code"], "REPLAYED")
        self.assertEqual(rows["repeat"]["application"]["event_count"], 2)
        self.assertEqual(rows["conflict"]["code"], "STATE_CONFLICT")
        self.assertEqual(rows["second-id"]["code"], "STATE_CONFLICT")
        self.assertEqual(rows["pending"]["application"]["state"], "PENDING")
        self.assertEqual(rows["pending"]["application"]["completed_reviews"], 1)
        done = rows["done"]["application"]
        self.assertEqual((done["state"], done["completed_reviews"], done["event_count"]), ("CONFIRMED", 2, 3))
        self.assertEqual(done["history"], [{"review_id": "two", "step_id": "z", "reviewer": "birch", "order": 1},
                                          {"review_id": "one", "step_id": "a", "reviewer": "amber", "order": 2}])
        self.assertEqual(rows["replay-create"]["application"], done)
        self.assertEqual(rows["different-create"]["code"], "STATE_CONFLICT")
        self.assertEqual(rows["a"]["application"]["completed_reviews"], 0)  # earlier receipt immutable

    def test_reassign_pending_only_and_completed_history_preserved(self):
        rows = self.trace("change1", [create("a"), review("first", "a", "one", "amber"),
            reassign("completed", "a", "cedar"), reassign("unknown", "none", "cedar"), reassign("change", "z", "cedar"),
            reassign("same", "z", "cedar"), reviews("list"), review("old-label", "z", "retry", "birch"), read("stable"),
            review("corrected", "z", "retry", "cedar"), read("done")])
        self.assertEqual(rows["completed"]["code"], "STATE_CONFLICT")
        self.assertEqual(rows["unknown"]["code"], "NOT_FOUND")
        self.assertEqual(rows["change"]["application"]["event_count"], 3)
        self.assertEqual(rows["same"]["code"], "REPLAYED")
        self.assertEqual(rows["same"]["application"]["event_count"], 3)
        self.assertEqual(rows["old-label"]["code"], "ASSIGNMENT_MISMATCH")
        self.assertEqual(rows["stable"]["application"]["event_count"], 3)
        self.assertEqual(rows["list"]["reviews"], rows["change"]["application"]["steps"])
        self.assertEqual(rows["done"]["application"]["history"], [{"review_id": "one", "step_id": "a", "reviewer": "amber", "order": 1},
            {"review_id": "retry", "step_id": "z", "reviewer": "cedar", "order": 2}])
        self.assertEqual(rows["done"]["application"]["event_count"], 4)

    def test_exact_due_cutoff_completed_step_not_resumed_and_restart_once(self):
        rows = self.trace("change2", [create("a"), review("first", "a", "one", "amber"), advance("eight", 8), resume("early"),
            restart("restart1"), advance("nine", 1), resume("at"), restart("restart2"), resume("repeat"), read("pending"),
            review("second", "z", "two", "birch"), restart("restart3"), resume("after"), read("done")])
        self.assertEqual(rows["early"]["resumed_steps"], [])
        self.assertEqual(rows["at"]["resumed_steps"], ["z"])
        self.assertEqual(rows["repeat"]["resumed_steps"], [])
        self.assertEqual(rows["pending"]["application"]["state"], "PENDING")
        self.assertEqual(rows["pending"]["application"]["event_count"], 3)
        self.assertEqual(rows["pending"]["application"]["steps"][0]["resumed"], False)
        self.assertEqual(rows["pending"]["application"]["steps"][1]["resumed"], True)
        self.assertEqual(rows["after"]["resumed_steps"], [])
        self.assertEqual(rows["done"]["application"]["event_count"], 4)
        self.assertEqual(rows["done"]["application"]["completed_reviews"], 2)
        self.assertIsNone(rows["at"]["http_status"])
        self.assertIsNone(rows["restart2"]["http_status"])

    def test_serialized_journal_rebuild_preserves_events_assignment_and_receipts(self):
        journal = Journal("change2", 9)
        for command in [create("a"), review("first", "a", "one", "amber"), reassign("change", "z", "cedar"), resume("resume")]:
            journal.command(command)
        before = journal.apps["grant"].view()
        original_objects = journal.apps
        before_events = json.dumps(journal.events, separators=(",", ":"))
        journal.restart()
        self.assertIsNot(journal.apps, original_objects)
        self.assertEqual(journal.apps["grant"].view(), before)
        self.assertEqual(json.dumps(journal.events, separators=(",", ":")), before_events)
        self.assertEqual(journal.command(resume("again"))["resumed_steps"], [])
        self.assertEqual(journal.command(review("replay", "a", "one", "amber"))["code"], "REPLAYED")
        self.assertEqual(journal.command(create("replay-create"))["code"], "REPLAYED")
        self.assertEqual(journal.command(review("wrong", "z", "two", "birch"))["code"], "ASSIGNMENT_MISMATCH")
        self.assertEqual(len(journal.events), 4)
        final = journal.command(review("complete", "z", "two", "cedar"))["application"]
        journal.restart()
        self.assertEqual(journal.apps["grant"].view(), final)
        self.assertEqual(len(journal.events), 5)

    def test_two_due_steps_sorted_isolated_and_business_labels_not_auth(self):
        rows = self.trace("change2", [create("a"), advance("due", 10), resume("both"), restart("r"), resume("repeat"),
            reassign("same-label", "z", "amber"), review("first", "a", "one", "amber"), review("second", "z", "two", "amber"), read("done")])
        self.assertEqual(rows["both"]["resumed_steps"], ["a", "z"])
        self.assertEqual(rows["repeat"]["resumed_steps"], [])
        self.assertEqual(rows["done"]["application"]["completed_reviews"], 2)
        self.assertEqual(rows["done"]["application"]["event_count"], 6)
        other = reference(pack(case("first-case", "initial", [create("a"), review("first", "a", "one", "amber")]),
                               case("second-case", "initial", [read("missing"), create("new"), read("pending")])), ("native",))
        self.assertEqual(other["cases"][1]["observations"][0]["code"], "NOT_FOUND")
        self.assertEqual(other["cases"][1]["observations"][-1]["application"]["completed_reviews"], 0)

    def test_prior_phase_harness_rules_and_input_boundary(self):
        for phase in PHASES[:2]:
            rows = self.trace(phase, [create("a"), restart("r"), resume("resume"), read("stable")])
            self.assertEqual(rows["r"]["code"], "UNSUPPORTED_OPERATION")
            self.assertEqual(rows["resume"]["code"], "UNSUPPORTED_OPERATION")
            self.assertIsNone(rows["resume"]["http_status"])
            self.assertEqual(rows["stable"]["application"]["event_count"], 1)
        rows = self.trace("initial", [create("a"), reassign("unsupported", "z", "cedar"), read("stable")])
        self.assertEqual(rows["unsupported"]["http_status"], 405)
        self.assertEqual(rows["stable"]["application"]["event_count"], 1)
        for ops in ([create("a", steps=[STEPS[0], STEPS[0]])], [advance("a", True)], [advance("a", -1)], [read("a"), read("a")]):
            with self.subTest(ops=ops), self.assertRaises(ValueError):
                reference(pack(case("invalid", "change2", ops)))

    def test_pinned_comparator_actual_cli_and_wrong_trace_denominator(self):
        expected = reference(pack(*[case("independent-" + phase, phase,
            [create("a"), review("first", "a", "one", "amber"), reassign("change", "z", "cedar"),
             advance("due", 9), resume("resume"), restart("r"), read("after"), review("second", "z", "two", "cedar"), read("done")]) for phase in PHASES]))
        raw = encode(expected)
        pin = sha256(raw).hexdigest()
        def selected(phase, mode):
            return {"schema_version": 1, "cases": [row for row in expected["cases"] if row["phase"] == phase and row["mode"] == mode]}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            want, actual = root / "expected.json", root / "actual.json"
            want.write_bytes(raw)
            for phase in PHASES:
                for mode in MODES:
                    actual.write_bytes(encode(selected(phase, mode)))
                    run = subprocess.run([sys.executable, str(HERE / "acceptance.py"), "--expected", str(want), "--expected-sha256", pin,
                                          "--actual", str(actual), "--phase", phase, "--mode", mode], capture_output=True, check=True)
                    result = json.loads(run.stdout)
                    self.assertEqual((result["passed"], result["expected_observations"], result["matched_observations"]), (True, 9, 9))
            actual.unlink()
            run = subprocess.run([sys.executable, str(HERE / "acceptance.py"), "--expected", str(want), "--expected-sha256", pin,
                                  "--actual", str(actual), "--phase", "change2", "--mode", "integration"], capture_output=True, check=False)
            result = json.loads(run.stdout)
            self.assertEqual((run.returncode, result["passed"], result["expected_observations"]), (1, False, 9))
        base = selected("change2", "integration")
        mutations = [
            lambda x: x["cases"][0]["observations"][-1]["application"].__setitem__("completed_reviews", 1),
            lambda x: x["cases"][0]["observations"][-1]["application"]["history"].reverse(),
            lambda x: x["cases"][0]["observations"][6]["application"]["steps"][1].__setitem__("reviewer", "wrong"),
            lambda x: x["cases"][0]["observations"][4].__setitem__("resumed_steps", ["a", "z"]),
            lambda x: x["cases"][0]["observations"][6]["application"].__setitem__("event_count", 5),
            lambda x: x["cases"][0]["observations"][0].__setitem__("http_status", 200),
            lambda x: x["cases"][0]["observations"][1].__setitem__("review_id", "wrong"),
            lambda x: x["cases"][0]["observations"].pop(), lambda x: x["cases"].clear(),
            lambda x: x["cases"].append(deepcopy(x["cases"][0])),
        ]
        for mutation in mutations:
            actual = deepcopy(base)
            mutation(actual)
            result = acceptance.compare(raw, encode(actual), pin, "change2", "integration")
            self.assertEqual((result["passed"], result["expected_observations"]), (False, 9))
        duplicate = acceptance.compare(raw, b'{"schema_version":1,"schema_version":1,"cases":[]}', pin, "change2", "integration")
        self.assertEqual((duplicate["passed"], duplicate["expected_observations"]), (False, 9))
        with self.assertRaisesRegex(ValueError, "pin mismatch"):
            acceptance.compare(raw, encode(base), "0"*64, "change2", "integration")


if __name__ == "__main__":
    unittest.main()
