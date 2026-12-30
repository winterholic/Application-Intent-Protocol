import copy
import json
import unittest
from pathlib import Path

from apply_manifest import normalize, section_plan, parameter_plan, reconcile, execute, unsettled_record

ONE = {"sections": [{"code": "air", "caption": "Air control", "instructions": "Ventilate"}],
       "parameters": [{"code": "fan_target", "section": "air", "caption": "Fan target", "kind": "NUMBER", "value": 30,
                       "constraints": {"min": 0, "max": 100}}]}
SECTION = {"id": "71", "code": "air", "caption": "Air control", "instructions": "Ventilate"}
PARAMETER = {"id": "91", "code": "fan_target", "section": "71", "caption": "Fan target", "kind": "NUMBER",
             "value_json": "30", "constraints_json": '{"max":100,"min":0}'}


class IndependentManifestPlan(unittest.TestCase):
    def setUp(self):
        self.sections, self.parameters = normalize(ONE)

    def test_refused_section_creation_stops_before_parameter_lookup(self):
        events = []
        class Refusal:
            def read(_, query):
                events.append(("read", query["read"]))
                return []
            def bundle(_, operations):
                events.append(("create", operations[0]["create"]))
                return {"ok": False, "code": "WIRE.FORBIDDEN"}
        with self.assertRaisesRegex(RuntimeError, "WIRE.FORBIDDEN"):
            reconcile(Refusal(), ONE)
        self.assertEqual(events, [("read", "ControlSection"), ("create", "ControlSection")])

    def test_lookups_are_exact_bounded_and_unchanged_manifest_does_not_write(self):
        queries = []
        class Stable:
            def read(_, query):
                queries.append(query)
                return [SECTION] if query["read"] == "ControlSection" else [PARAMETER]
            def bundle(_, operations):
                self.fail("unchanged manifest emitted mutation")
        self.assertEqual(reconcile(Stable(), ONE, True), {"sections_written": 0, "parameters_written": 0})
        self.assertEqual(len(queries), 3)
        for query in queries:
            self.assertEqual(query["limit"], 1)
            self.assertEqual(query["filter"], [{"field": "code", "op": "eq", "value": "air" if query["read"] == "ControlSection" else "fan_target"}])

    def test_missing_section_is_created(self):
        self.assertEqual(section_plan(self.sections, {}), [{"create": "ControlSection", "values": self.sections["air"]}])

    def test_preserve_existing_manual_overrides(self):
        self.assertEqual(section_plan(self.sections, {"air": {**SECTION, "caption": "manual"}}), [])
        self.assertEqual(parameter_plan(self.parameters, {"air": SECTION}, {"fan_target": {**PARAMETER, "value_json": "99"}}), [])

    def test_reconcile_changes_only_different_fields_and_never_key(self):
        self.assertEqual(section_plan(self.sections, {"air": {**SECTION, "caption": "manual"}}, True),
                         [{"apply": "ControlSection.revise", "target": {"ids": ["71"]}, "values": {"caption": "Air control"}}])
        self.assertEqual(parameter_plan(self.parameters, {"air": SECTION}, {"fan_target": {**PARAMETER, "value_json": "99"}}, True),
                         [{"apply": "ControlParameter.revise", "target": {"ids": ["91"]}, "values": {"value_json": "30"}}])

    def test_missing_parameter_resolves_section_id(self):
        self.assertEqual(parameter_plan(self.parameters, {"air": SECTION}, {}),
                         [{"create": "ControlParameter", "values": {k: v for k, v in PARAMETER.items() if k != "id"}}])

    def test_forced_unchanged_rows_noop(self):
        self.assertEqual(section_plan(self.sections, {"air": SECTION}, True), [])
        self.assertEqual(parameter_plan(self.parameters, {"air": SECTION}, {"fan_target": PARAMETER}, True), [])

    def test_reconcile_moves_parameter_but_never_unrelated_entry(self):
        rows = {"fan_target": {**PARAMETER, "section": "82"}, "custom": {**PARAMETER, "id": "999", "code": "custom"}}
        self.assertEqual(parameter_plan(self.parameters, {"air": SECTION}, rows, True),
                         [{"apply": "ControlParameter.revise", "target": {"ids": ["91"]}, "values": {"section": "71"}}])

    def test_unresolved_section_fails_before_any_parameter_writes(self):
        with self.assertRaisesRegex(ValueError, "air"):
            parameter_plan(self.parameters, {}, {}, True)
        events = []
        class Incomplete:
            def read(_, query):
                events.append(query["read"])
                return []
            def bundle(_, operations):
                events.append(operations[0]["create"])
                return {"ok": True}
        with self.assertRaisesRegex(ValueError, "incomplete"):
            reconcile(Incomplete(), ONE)
        self.assertEqual(events, ["ControlSection", "ControlSection", "ControlSection"])

    def test_input_data_and_current_rows_unchanged(self):
        fixture = copy.deepcopy(ONE)
        rows = {"fan_target": copy.deepcopy(PARAMETER)}
        before = copy.deepcopy(rows)
        sections, parameters = normalize(fixture)
        parameter_plan(parameters, {"air": SECTION}, rows, True)
        self.assertEqual(fixture, ONE)
        self.assertEqual(rows, before)

    def test_complete_manifest_representation_and_optional_metadata(self):
        manifest = json.loads(Path(__file__).with_name("manifest.json").read_text())
        sections, parameters = normalize(manifest)
        resolved = {k: {"id": str(i+1)} for i, k in enumerate(sections)}
        ops = parameter_plan(parameters, resolved, {})
        self.assertEqual(len(ops), len(manifest["parameters"]))
        values = {op["values"]["code"]: op["values"] for op in ops}
        self.assertEqual(values["cycle_limit"]["value_json"], "12")
        self.assertEqual(json.loads(values["cycle_limit"]["constraints_json"]), {"min": 1, "max": 60})
        self.assertIsNone(values["flow_mode"]["constraints_json"])
        self.assertEqual(values["overheat_alarm"]["value_json"], "true")
        self.assertEqual(values["report_label"]["value_json"], '"inspection"')

    def test_uncertain_operation_stops_and_preserves_exact_sdk_recovery_fields(self):
        class Unsettled(Exception):
            code = "WIRE.INTERNAL"
            key = "immutable-fixture-key"
            request = {"atomic": [{"create": "ControlSection", "values": SECTION}]}
            request_id = "request-correlation"
            retry = "later"
        failure = Unsettled()
        calls = []
        class Client:
            def bundle(_, operations):
                calls.append(operations)
                raise failure
        operations = [{"create": "A"}, {"create": "B"}]
        with self.assertRaises(Unsettled) as caught:
            execute(Client(), operations)
        self.assertIs(caught.exception, failure)
        self.assertEqual(calls, [[operations[0]]])
        self.assertEqual(unsettled_record(failure), {"ok": False, "code": failure.code, "key": failure.key,
                                                   "request": failure.request, "requestId": failure.request_id, "retry": failure.retry})

    def test_invalid_manifest_duplicates_and_mismatched_kind_refused(self):
        for modifier in [
            lambda m: m["sections"].append(copy.deepcopy(m["sections"][0])),
            lambda m: m["parameters"].append(copy.deepcopy(m["parameters"][0])),
            lambda m: m["parameters"][0].update(section="absent"),
            lambda m: m["parameters"][0].update(value=True),
        ]:
            broken = copy.deepcopy(ONE)
            modifier(broken)
            with self.assertRaises(ValueError):
                normalize(broken)


if __name__ == "__main__":
    unittest.main()
