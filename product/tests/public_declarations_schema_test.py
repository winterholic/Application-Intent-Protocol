"""DX-02: the machine-readable schemas for the public declaration catalog and the feature registry validate real CLI output.

Needs a built `aip` (AIP_BIN or target/debug/aip) and the `jsonschema` package (installed in the Linux verification venv).
The negative cases prove the schema rejects the leaks and shape errors it exists to catch.
"""
import copy
import json
import os
import re
import subprocess
import sys
import unittest

import jsonschema

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
AIP = os.environ.get("AIP_BIN", os.path.join(ROOT, "target", "debug", "aip"))
DECLARATIONS = json.load(open(os.path.join(ROOT, "spec", "public-declarations.schema.json"), encoding="utf-8"))
FEATURES = json.load(open(os.path.join(ROOT, "spec", "feature-catalog.schema.json"), encoding="utf-8"))
DEFINITIONS = [
    "spikes/spike-v6-transport/tests/fixtures/public-catalog.aip",
    "spikes/spike-v6-transport/tests/fixtures/workflow.aip",
    "spikes/spike-v6-transport/tests/fixtures/streams.aip",
    "spikes/spike-v6-transport/tests/fixtures/job-convert.aip",
    "product/examples/folder-notes/app.aip",
    "product/examples/event-checkin/app.aip",
    "product/tests/fixtures/neutral-metrology-declarations/app.aip",
    "plan-docs/expressiveness-1.0/fixtures/s17_compose_copy.aip",
]


def catalog(path, wire):
    env = {k: os.environ[k] for k in ("PATH", "HOME", "TMPDIR", "LANG") if k in os.environ}
    out = subprocess.run([AIP, "service", "catalog", os.path.join(ROOT, path), "--wire", wire, "--public"],
                         capture_output=True, check=True, timeout=60, env=env, cwd=ROOT).stdout
    return json.loads(out)


class PublicDeclarationSchemaCorpusTest(unittest.TestCase):
    def test_sdk_corpus_expected_results_match_the_reference_schema(self):
        path = os.path.join(ROOT, "product", "tests", "fixtures", "public-declarations-schema-corpus.json")
        with open(path, encoding="utf-8") as source:
            corpus = json.load(source)
        validator = jsonschema.Draft202012Validator(DECLARATIONS)
        self.assertGreaterEqual(len(corpus["cases"]), 40)
        for case in corpus["cases"]:
            with self.subTest(case=case["name"]):
                value = copy.deepcopy(corpus["base"])
                for edit in case["edits"]:
                    target = value
                    for key in edit["path"][:-1]:
                        target = target[key]
                    key = edit["path"][-1]
                    if edit.get("remove"):
                        del target[key]
                    else:
                        target[key] = edit["value"]
                self.assertEqual(validator.is_valid(value), case["expected"])


# Compare representation, not business names or repeated declarations. The
# frozen atoms are the exact technical variants conserved by the neutral
# fixture on both wires. Extend neutral declarations instead of weakening
# this requirement; the public schema gate needs no historical application.
REQUIRED_DECLARATION_SHAPES = "product/tests/fixtures/public-declaration-required-shapes.json"
NEUTRAL_DECLARATION_FIXTURE = "product/tests/fixtures/neutral-metrology-declarations/app.aip"


def declaration_shape(declarations):
    atoms = set()

    def type_name(name):
        # Resource and enum names are application-specific, not wire shapes.
        return re.sub(r"<[^>]+>", "<declared>", name)

    def scalar_atoms(context, value):
        if isinstance(value, dict):
            if isinstance(value.get("type"), str) and isinstance(value.get("nullable"), bool):
                atoms.add((context, "scalar", type_name(value["type"]), value["nullable"],
                           "range" in value, value.get("range") is not None,
                           "values" in value, value.get("optional", False)))
            if isinstance(value.get("kind"), str) and "json" in value and isinstance(value.get("nullable"), bool):
                atoms.add((context, "wire", type_name(value["kind"]), value["json"], value["nullable"],
                           value.get("identity", "none"), "range" in value, value.get("range") is not None))
            if isinstance(value.get("ty"), str):
                atoms.add((context, "assignment", type_name(value["ty"]), "range" in value, value.get("range") is not None))
            for child in value.values():
                scalar_atoms(context, child)
        elif isinstance(value, list):
            for child in value:
                scalar_atoms(context, child)

    for feature in declarations["featuresInUse"]:
        atoms.add(("feature", feature))
    for resource in declarations["resources"].values():
        for family, descriptor in resource.items():
            atoms.add(("family", family))
            if family == "read":
                atoms.add(("read", "root", descriptor["root"]))
                atoms.add(("read", "budget-members", tuple(sorted(descriptor["budget"]))))
                atoms.add(("read", "traversal", bool(descriptor["traverse"])))
                if descriptor["traverse"]:
                    for edge in descriptor["traverse"].values():
                        atoms.add(("read", "traverse-shape", tuple(sorted(edge))))
                for item in descriptor["filter"]:
                    atoms.add(("read", "filter-operator", item.rsplit(".", 1)[-1]))
                atoms.add(("read", "sort", bool(descriptor["sort"])))
                scalar_atoms("read", descriptor["fields"])
            elif family == "create":
                atoms.add(("create", "id-output", type_name(descriptor["idOutput"]) if isinstance(descriptor["idOutput"], str) else type(descriptor["idOutput"]).__name__))
                atoms.add(("create", "optional-allowed", bool(descriptor["optional"])))
                scalar_atoms("create", descriptor["fields"])
            elif family in ("apply", "aggregates", "readExtensions", "writeExtensions"):
                for item in descriptor.values():
                    atoms.add((family, "members", tuple(sorted(item))))
                    if family in ("readExtensions", "writeExtensions"):
                        for side in ("input", "output"):
                            atoms.add((family, side, bool(item[side])))
                            scalar_atoms(family + "." + side, item[side])
                    else:
                        scalar_atoms(family, item)
    for operation in declarations["operations"].values():
        atoms.add(("operation", "lifetime-effect", operation["lifetime"], operation["effect"]))
        atoms.add(("operation", "members", tuple(sorted(operation))))
        atoms.add(("operation", "dependency-members", tuple(sorted(operation["dependencies"]))))
        atoms.add(("operation", "access-kind-set", tuple(sorted(operation.get("accessKinds", [])))))
        for side in ("input", "output"):
            atoms.add(("operation", side, bool(operation[side])))
            scalar_atoms("operation." + side, operation[side])
    return atoms


class PublicDeclarationsSchemaTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        jsonschema.Draft202012Validator.check_schema(DECLARATIONS)
        jsonschema.Draft202012Validator.check_schema(FEATURES)
        cls.catalogs = {(path, wire): catalog(path, wire) for path in DEFINITIONS for wire in ("decimal", "safe")}

    def test_every_fixture_validates_on_both_wires(self):
        for (path, wire), result in self.catalogs.items():
            with self.subTest(path=path, wire=wire):
                jsonschema.validate(result["declarations"], DECLARATIONS)
                jsonschema.validate(result["featureCatalog"]["features"], FEATURES)
                self.assertEqual(result["declarations"]["idWire"], "decimal-string-v13" if wire == "decimal" else "safe-number-v13")
                self.assertRegex(result["contractFingerprint"], r"^[0-9a-f]{64}$")

    def test_neutral_metrology_covers_required_public_declaration_shapes(self):
        with open(os.path.join(ROOT, REQUIRED_DECLARATION_SHAPES), encoding="utf-8") as source:
            required = json.load(source)
        self.assertEqual(set(required), {"decimal", "safe"})

        def atom_tuple(value):
            return tuple(atom_tuple(child) for child in value) if isinstance(value, list) else value

        for wire in ("decimal", "safe"):
            with self.subTest(wire=wire):
                required_atoms = {atom_tuple(atom) for atom in required[wire]}
                self.assertEqual(len(required_atoms), 101)
                self.assertEqual(len(required_atoms), len(required[wire]))
                neutral = self.catalogs[(NEUTRAL_DECLARATION_FIXTURE, wire)]["declarations"]
                missing = required_atoms - declaration_shape(neutral)
                self.assertEqual(sorted(missing, key=repr), [])
                # Static projections must hide implementation/provider names
                # and the internal CAS transition, not merely validate syntax.
                serialized = json.dumps(neutral)
                for private in ("private_lab.", "neutral_measurement_feed", "neutral_observations",
                                "neutral-lab:", "sourceAccess", "nativePlan", "executionDigest"):
                    self.assertNotIn(private, serialized)
                self.assertNotIn("reconcile", neutral["resources"]["CalibrationLedger"].get("apply", {}))
                self.assertEqual(neutral["authorization"], "checked-on-call")

    def test_registry_ids_cover_every_feature_a_fixture_reports(self):
        known = {item["id"] for item in next(iter(self.catalogs.values()))["featureCatalog"]["features"]}
        for result in self.catalogs.values():
            self.assertLessEqual(set(result["declarations"]["featuresInUse"]), known)

    def test_the_schema_rejects_leaks_and_malformed_shapes(self):
        base = self.catalogs[("spikes/spike-v6-transport/tests/fixtures/public-catalog.aip", "decimal")]["declarations"]
        validator = jsonschema.Draft202012Validator(DECLARATIONS)
        self.assertEqual(list(validator.iter_errors(base)), [])

        def broken(mutator):
            value = copy.deepcopy(base)
            mutator(value)
            return value

        cases = {
            "unknown top-level member (execution digest)": lambda v: v.update(executionDigest="0" * 64),
            "other version": lambda v: v.update(version="aip-public-declarations/2"),
            "implementation leaked into an operation": lambda v: v["operations"]["fetch"].update(implementation="x"),
            "nativePlan leaked": lambda v: v["operations"]["fetch"]["dependencies"].update(nativePlan={}),
            "stream without chunk": lambda v: v["operations"]["ask"].pop("chunk"),
            "chunk on a durable job": lambda v: v["operations"]["fetch"].update(chunk={}),
            "priority on a stream": lambda v: v["operations"]["ask"].update(priority="high"),
            "bad priority": lambda v: v["operations"]["fetch"].update(priority="urgent"),
            "report definition leaked": lambda v: v["resources"]["Trade"]["read"]["window"].update(definition={}),
            "unknown resource member": lambda v: v["resources"]["Counter"].update(policy="owner = actor"),
            "write extension access leaked": lambda v: v["resources"]["Counter"].update(writeExtensions={"x": {"input": {}, "output": {}, "access": ["T.hidden"]}}),
            "wait step without signal": lambda v: v["operations"]["pipeline"]["workflow"]["steps"][2].pop("signal"),
            "operation step without operation": lambda v: v["operations"]["pipeline"]["workflow"]["steps"][0].pop("operation"),
            "bad id wire": lambda v: v.update(idWire="hex"),
            "scalar without nullable": lambda v: v["operations"]["fetch"]["input"]["url"].pop("nullable"),
        }
        for name, mutator in cases.items():
            with self.subTest(case=name):
                self.assertNotEqual(list(validator.iter_errors(broken(mutator))), [], name)

    def test_the_feature_schema_rejects_bad_entries(self):
        features = self.catalogs[("product/examples/folder-notes/app.aip", "decimal")]["featureCatalog"]["features"]
        validator = jsonschema.Draft202012Validator(FEATURES)
        self.assertEqual(list(validator.iter_errors(features)), [])
        for mutate in (
            lambda f: f[0].update(source="magic"),
            lambda f: f[0].update(adapters=[]),
            lambda f: f[0].update(adapters=["sqlite"]),
            lambda f: f[0].update(docs="https://example.com"),
            lambda f: f[0].update(extra=1),
            lambda f: f[0].update(id="Bad Id"),
        ):
            value = copy.deepcopy(features)
            mutate(value)
            self.assertNotEqual(list(validator.iter_errors(value)), [])

    def test_documented_docs_paths_exist(self):
        for item in next(iter(self.catalogs.values()))["featureCatalog"]["features"]:
            path = item["docs"].split("#")[0]
            self.assertTrue(os.path.exists(os.path.join(ROOT, path)), f"{item['id']}: {path}")
            self.assertTrue(re.fullmatch(r"[a-z][a-z0-9.-]*[a-z0-9]", item["id"]))


class LocalComposeRequestSchemaTest(unittest.TestCase):
    """Existing Draft202012 validator against actual local opt-in CLI output."""
    def test_uuid_default_assignment_catalog_and_negative_shapes(self):
        with open(os.path.join(ROOT, "spec", "compose-requests.schema.json"), encoding="utf-8") as source:
            schema = json.load(source)
        jsonschema.Draft202012Validator.check_schema(schema)
        validator = jsonschema.Draft202012Validator(schema)
        fixture = os.path.join(ROOT, "product", "tests", "fixtures", "compose-catalog-defaults", "app.aip")
        env = {k: os.environ[k] for k in ("PATH", "HOME", "TMPDIR", "LANG") if k in os.environ}
        for wire in ("decimal", "safe"):
            with self.subTest(wire=wire):
                raw = subprocess.run([AIP, "service", "catalog", fixture, "--wire", wire, "--compose-requests"],
                                     capture_output=True, check=True, timeout=60, env=env, cwd=ROOT).stdout
                report = json.loads(raw)
                self.assertEqual(list(validator.iter_errors(report)), [])
                root = report["composeRequests"]["Manifest"]
                self.assertEqual(root["targetId"], {"kind": "Id", "json": "string", "nullable": False,
                                                    "resource": "Manifest", "identity": "uuid"})
                fields = root["creates"]["Shipment"]["fields"]
                self.assertEqual((fields["level"]["required"], fields["level"]["databaseDefault"]), (False, True))
                self.assertEqual((fields["memo"]["required"], fields["memo"]["databaseDefault"]), (False, True))
                def assign(value, field):
                    return value["composeRequests"]["Manifest"]["creates"]["Shipment"]["fields"][field]
                def target(value):
                    return value["composeRequests"]["Manifest"]["targetId"]
                cases = {
                    "execution claim": lambda value: value.update(executed=True),
                    "deployment claim": lambda value: value.update(deploymentChecked=True),
                    "extra catalog field": lambda value: value.update(extra=None),
                    "missing constant flag": lambda value: assign(value, "level").pop("constantAllowed"),
                    "database default must permit omission": lambda value: assign(value, "level").update(required=True),
                    "nullable remains optional": lambda value: assign(value, "memo").update(required=True),
                    "invalid source wire type": lambda value: assign(value, "manifest")["itemSources"][""].pop("nullable"),
                    "UUID target not numeric": lambda value: target(value).update(json="integer"),
                    "missing target resource": lambda value: target(value).pop("resource"),
                    "invalid standalone target": lambda value: value["composeRequests"]["Manifest"]["targetForms"].update(standalone=["created"]),
                }
                for name, mutate in cases.items():
                    with self.subTest(case=name):
                        value = copy.deepcopy(report)
                        mutate(value)
                        self.assertFalse(validator.is_valid(value), name)


if __name__ == "__main__":
    unittest.main()
