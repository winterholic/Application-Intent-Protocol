"""Real-CLI projection regression. Requires built AIP and jsonschema.

Without a built CLI the suite is skipped, so test discovery in the fast stage (no cargo build) stays green.
tools/verify.sh builds the product CLI first and sets AIP_REQUIRE_REAL_CLI=1, which turns a missing CLI into a failure
instead of a skip.
"""
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from jsonschema import Draft202012Validator

ROOT = Path(__file__).resolve().parents[1]
AP = ROOT / "scripts/generate-operation-openapi.py"
BIN = (ROOT / os.environ.get("CARGO_TARGET_DIR", "target") / "debug/aip").resolve()
FIX = ROOT / "spikes/spike-v6-transport/tests/fixtures/operations.aip"
ENV = {k: os.environ[k] for k in ("PATH", "HOME", "TMPDIR", "LANG", "SystemRoot") if k in os.environ}
ENV["PYTHONDONTWRITEBYTECODE"] = "1"
REQUIRE_REAL_CLI = os.environ.get("AIP_REQUIRE_REAL_CLI") == "1"


def run(argv):
    return subprocess.run(argv, env=ENV, cwd=ROOT, capture_output=True, text=True, timeout=30)


def cli(*args):
    result = run([str(BIN), *map(str, args)])
    if result.returncode:
        raise AssertionError(f"CLI invocation failed: {args[0]} {args[1]}")
    return json.loads(result.stdout)


def generate(wire, name, definition=FIX):
    return run([sys.executable, str(AP), str(definition), "--operation", name, "--wire", wire, "--aip", str(BIN)])


def doc(wire, name):
    result = generate(wire, name)
    if result.returncode:
        raise AssertionError(result.stderr)
    value = json.loads(result.stdout)
    for schema in value["components"]["schemas"].values():
        Draft202012Validator.check_schema(schema)
    return value



class OfflineDecimalProjectionTest(unittest.TestCase):
    """No CLI required: exercise schema against the current installed-source SDK value contract."""
    @classmethod
    def setUpClass(cls):
        spec = importlib.util.spec_from_file_location("operation_openapi", AP)
        cls.projection = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.projection)
        sys.path.insert(0, str(ROOT / "product/python"))
        try:
            import aip_sdk
            cls.sdk = aip_sdk
        finally:
            sys.path.pop(0)

    def check_value(self, schema, fields, wire, sample, expected):
        self.assertEqual(schema.is_valid(sample), expected)
        try:
            self.sdk.validate_operation_output({"amount": sample}, fields, wire)
        except self.sdk.AipError as error:
            self.assertEqual(error.code, "CLIENT.PROTOCOL_ERROR")
            actual = False
        else:
            actual = True
        self.assertEqual(actual, expected)

    def test_all_stable_decimal_precision_scale_boundaries(self):
        comparisons = 0
        for precision in range(1, 39):
            for scale in range(precision + 1):
                digits = precision - scale
                integer = "9" * digits if digits else "0"
                maximum = integer + ("." + "9" * scale if scale else "")
                cases = {
                    "0": True, "-0": True, integer: True, "-" + integer: True,
                    maximum: True, "-" + maximum: True,
                    "9" * (digits + 1): False, "0." + "1" * (scale + 1): False,
                    "+0": False, "00": False, "-00": False, "0.": False, ".1": False,
                    "0e1": False, "0\\n": False, " 0": False, "０": False, "--0": False,
                }
                for wire in ("decimal-string-v13", "safe-number-v13"):
                    for nullable in (False, True):
                        descriptor = {"type": f"Decimal<{precision},{scale}>", "nullable": nullable}
                        schema = self.projection.scalar(descriptor, wire)
                        Draft202012Validator.check_schema(schema)
                        validator = Draft202012Validator(schema)
                        fields = {"amount": descriptor}
                        for value, expected in list(cases.items()) + [(None, nullable), (0, False), (0.0, False), (True, False)]:
                            with self.subTest(precision=precision, scale=scale, wire=wire,
                                              nullable=nullable, value=value):
                                self.check_value(validator, fields, wire, value, expected)
                                comparisons += 1
        self.assertGreater(comparisons, 60000)
        print(f"offline schema/current SDK Decimal boundary comparisons: {comparisons}")

    def test_operation_document_preserves_exact_decimal_strings_and_required_nullable_keys(self):
        fields = {"amount": {"type": "Decimal<20,2>", "nullable": False},
                  "adjustment": {"type": "Decimal<3,3>", "nullable": True}}
        registry = [{"area": "wire", "kind": "wire", "code": "WIRE.EXTENSION_REJECTED",
                     "retry": "never", "class": "application"}]
        for name, label in self.projection.WIRES.items():
            catalog = {"ok": True, "catalogVersion": "aip-definition-catalog/1",
                       "scope": "local-definition", "availabilityScope": "declared-only",
                       "idWire": label, "deploymentChecked": False, "adapterChecked": False,
                       "dependenciesChecked": False, "contractFingerprint": "c" * 64,
                       "operations": {"estimate": {"lifetime": "sync", "effect": "none",
                                                    "deadlineMs": 2000,
                                                    "dependencies": {"worker": [], "authorization": ["database", "principal", "deployment"]},
                                                    "input": fields, "output": fields}}}
            spec = self.projection.project(catalog, registry, "estimate", name)
            self.assertEqual(set(spec["paths"]), {"/operation"})
            self.assertEqual(spec["x-aip-projection"]["availabilityScope"], "declared-only")
            for schema in spec["components"]["schemas"].values():
                Draft202012Validator.check_schema(schema)
            request = Draft202012Validator(spec["components"]["schemas"]["Request"])
            success = Draft202012Validator(spec["components"]["schemas"]["Success"])
            large = {"amount": "9007199254740993.30", "adjustment": None}
            for sample, expected in [
                (large, True), ({**large, "adjustment": "-0.001"}, True),
                ({**large, "amount": "9007199254740993.300"}, False),
                ({**large, "adjustment": "1.000"}, False),
                ({**large, "amount": 9007199254740993}, False),
                ({"amount": large["amount"]}, False), ({**large, "extra": "0"}, False),
            ]:
                with self.subTest(wire=name, sample=sample):
                    self.assertEqual(request.is_valid({"operation": "estimate", "input": sample}), expected)
                    self.assertEqual(success.is_valid({"ok": True, "output": sample, "contractFingerprint": "c" * 64}), expected)

    def test_noncanonical_decimal_descriptors_and_other_unsupported_shapes_still_refuse(self):
        for type_name in ("Decimal<0,0>", "Decimal<39,0>", "Decimal<2,3>", "Decimal<01,0>",
                          "Decimal<2,01>", "Decimal<2,-1>", "Decimal<2, 1>", "Decimal<2,1>\\n",
                          "Date", "Time", "Json", "Float", "Int64", "List<Int,8>", "Record"):
            with self.subTest(type_name=type_name):
                with self.assertRaises(ValueError):
                    self.projection.scalar({"type": type_name, "nullable": False}, "decimal-string-v13")
        for extra in ({"range": [0, 1]}, {"optional": True}, {"nullable": "false"}):
            with self.assertRaises(ValueError):
                self.projection.scalar({"type": "Decimal<2,1>", "nullable": False, **extra}, "decimal-string-v13")

    def test_uuid_exact_lowercase_wire_domain_and_output_lists(self):
        uuid = "01234567-89ab-cdef-0123-456789abcdef"
        invalid_uuid = [uuid.upper(), uuid + "\n", uuid.replace("-", ""), uuid[:-1],
                        "{" + uuid + "}", uuid.replace("a", "Ａ"), None, 1, True]
        chars = "0123456789abcdef"
        cases = [(uuid, True), ("00000000-0000-0000-0000-000000000000", True),
                 ("ffffffff-ffff-ffff-ffff-ffffffffffff", True)]
        for index, char in enumerate(uuid):
            if char == "-":
                cases.extend((uuid[:index] + bad + uuid[index + 1:], False) for bad in ("0", "_", "–"))
            else:
                cases.extend((uuid[:index] + digit + uuid[index + 1:], True) for digit in chars)
                cases.extend((uuid[:index] + bad + uuid[index + 1:], False) for bad in ("A", "g", "-", "０"))
        cases.extend((bad, False) for bad in invalid_uuid)
        checks = 0
        for wire in self.projection.WIRES.values():
            for nullable in (False, True):
                field = {"type": "Uuid", "nullable": nullable}
                validator = Draft202012Validator(self.projection.scalar(field, wire))
                for value, expected in cases:
                    self.check_value(validator, {"amount": field}, wire, value, nullable if value is None else expected)
                    checks += 1
                for kind, values in (("Int", [-9007199254740991, 0, 9007199254740991]),
                                     ("Bool", [False, True])):
                    for cap in range(1, 65):
                        field = {"type": f"List<{kind},{cap}>", "nullable": nullable}
                        schema = self.projection.scalar(field, wire, allow_output_list=True)
                        Draft202012Validator.check_schema(schema)
                        validator = Draft202012Validator(schema)
                        valid = [values[i % len(values)] for i in range(cap)]
                        invalid = [[None], [""], {}, 0,
                                   [True], [9007199254740992], [-9007199254740992]] if kind == "Int" else [[None], [""], {}, 0, [1], [0]]
                        for value, expected in [([], True), (valid, True), (valid + [values[0]], False),
                                                (None, nullable)] + [(bad, False) for bad in invalid]:
                            self.check_value(validator, {"amount": field}, wire, value, expected)
                            checks += 1
        print(f"offline schema/current SDK UUID and bounded list comparisons: {checks}")

    def test_sync_list_outputs_only_and_unsupported_scalar_shapes_fail_closed(self):
        registry = [{"area": "wire", "kind": "wire", "code": "WIRE.EXTENSION_REJECTED",
                     "retry": "never", "class": "application"}]
        uuid = "00000000-0000-0000-0000-000000000000"
        for name, wire in self.projection.WIRES.items():
            input_fields = {"device": {"type": "Uuid", "nullable": False}}
            output_fields = {"device": {"type": "Uuid", "nullable": True},
                             "checks": {"type": "List<Bool,2>", "nullable": False},
                             "samples": {"type": "List<Int,3>", "nullable": True}}
            op = {"lifetime": "sync", "effect": "none", "deadlineMs": 2000,
                  "dependencies": {"worker": [], "authorization": ["database", "principal", "deployment"]},
                  "input": input_fields, "output": output_fields}
            catalog = {"ok": True, "catalogVersion": "aip-definition-catalog/1",
                       "scope": "local-definition", "availabilityScope": "declared-only",
                       "idWire": wire, "deploymentChecked": False, "adapterChecked": False,
                       "dependenciesChecked": False, "contractFingerprint": "a" * 64,
                       "operations": {"inspect": op}}
            spec = self.projection.project(catalog, registry, "inspect", name)
            request = Draft202012Validator(spec["components"]["schemas"]["Request"])
            success = Draft202012Validator(spec["components"]["schemas"]["Success"])
            self.assertTrue(request.is_valid({"operation": "inspect", "input": {"device": uuid}}))
            self.assertFalse(request.is_valid({"operation": "inspect", "input": {"device": 1}}))
            good = {"device": None, "checks": [True, False], "samples": None}
            for sample, expected in [(good, True), ({**good, "device": uuid, "samples": [1, 2, 3]}, True),
                                     ({**good, "checks": [True] * 3}, False),
                                     ({**good, "samples": [True]}, False),
                                     ({"device": uuid, "checks": []}, False), ({**good, "extra": 0}, False)]:
                self.assertEqual(success.is_valid({"ok": True, "output": sample, "contractFingerprint": "a" * 64}), expected)
            for kind in ("List<Int,1>", "List<Bool,64>"):
                op["input"] = {"samples": {"type": kind, "nullable": False}}
                with self.assertRaises(ValueError):
                    self.projection.project(catalog, registry, "inspect", name)
            op["input"] = input_fields
            for kind in ("List<Text,1>", "List<Uuid,1>", "List<Int,0>", "List<Int,65>",
                         "List<Bool,01>", "List<Bool, 1>", "Record", "Float"):
                op["output"] = {"value": {"type": kind, "nullable": False}}
                with self.assertRaises(ValueError):
                    self.projection.project(catalog, registry, "inspect", name)
            for descriptor in ({"type": "Uuid", "nullable": False, "range": [0, 1]},
                               {"type": "List<Int,1>", "nullable": False, "optional": True}):
                with self.assertRaises(ValueError):
                    self.projection.scalar(descriptor, wire, allow_output_list=True)

    def test_int64_output_and_opaque_url_exact_domains(self):
        import random
        rng = random.Random(20270101)
        samples = ["0", "-0", "00", "01", "-01", "+1", "1.0", "1e2", "1\n", " 1",
                   "１", 1, 1.0, True, None, "", "--1", "9223372036854775807",
                   "-9223372036854775808", "9223372036854775808", "-9223372036854775809"]
        numbers = [0, 1, -1, 2**53 - 1, 2**53, 2**53 + 1, -(2**53 + 1), 2**63 - 1, -(2**63)]
        for digits in range(1, 20):
            numbers.extend([10**digits - 1, 10**digits, -10**digits, -(10**digits - 1)])
        numbers.extend(rng.randrange(-(2**64), 2**64) for _ in range(512))
        samples.extend(str(n) for n in numbers)
        for wire in self.projection.WIRES.values():
            for nullable in (True, False):
                field = {"type": "Int64", "nullable": nullable}
                schema = Draft202012Validator(self.projection.scalar(field, wire, allow_output_list=True))
                for sample in samples:
                    expected = sample is None and nullable
                    if type(sample) is str:
                        try:
                            number = int(sample)
                        except ValueError:
                            pass
                        else:
                            expected = str(number) == sample and -(2**63) <= number < 2**63
                    # Independent integer oracle plus the SDK value validator.
                    self.check_value(schema, {"amount": field}, wire, sample, expected)
                with self.assertRaises(ValueError):
                    self.projection.scalar(field, wire)
                url = {"type": "Url", "nullable": nullable}
                schema = Draft202012Validator(self.projection.scalar(url, wire))
                for sample, expected in [("", True), ("ordinary text 😀", True), ("https://example.test/a?b=1", True),
                                         ("line\nbreak", True), ("x\0y", False), (1, False), (None, nullable)]:
                    self.check_value(schema, {"amount": url}, wire, sample, expected)

@unittest.skipUnless(REQUIRE_REAL_CLI or BIN.is_file(), f"the AIP CLI is not built at {BIN}")
class ProjectionTest(unittest.TestCase):
    def test_actual_cli_contract_fingerprints_and_request_schemas(self):
        comparisons = 0
        with tempfile.TemporaryDirectory(prefix="aip-openapi-") as directory:
            d = Path(directory)
            inp = d / "input.json"
            for wire in ("decimal", "safe"):
                with self.subTest(wire=wire):
                    catalog = cli("service", "catalog", FIX, "--wire", wire)
                    value = doc(wire, "length")
                    projection = value["x-aip-projection"]
                    fp = catalog["contractFingerprint"]
                    self.assertEqual(projection["contractFingerprint"], fp)
                    self.assertEqual(projection["idWire"], catalog["idWire"])
                    self.assertFalse(projection["deploymentChecked"])
                    self.assertFalse(projection["authorizationChecked"])
                    self.assertFalse(projection["adapterChecked"])
                    self.assertEqual(set(value["paths"]), {"/operation"})
                    route = value["paths"]["/operation"]["post"]
                    self.assertEqual(route["security"], [{"bearerAuth": []}])
                    self.assertEqual(route["parameters"], [{"name": "x-aip-contract", "in": "header", "required": True,
                                                           "schema": {"type": "string", "const": fp}}])
                    for lang, ext in (("ts", "ts"), ("python", "py")):
                        out = d / f"{wire}.{ext}"
                        receipt = cli("service", "gen", FIX, "--lang", lang, "--wire", wire, "--out", out)
                        self.assertEqual(receipt["fingerprint"], fp)
                        self.assertIn(fp, out.read_text())
                    own = "1" if wire == "decimal" else 1
                    max_id = "9223372036854775807" if wire == "decimal" else 9007199254740991
                    zero = "0" if wire == "decimal" else 0
                    wrong = 1 if wire == "decimal" else "1"
                    excess = "9223372036854775808" if wire == "decimal" else 9007199254740992
                    good = {"owner": own, "text": "한글😀", "optional": None}
                    cases = [
                        (good, True), ({**good, "owner": max_id}, True), ({**good, "owner": zero}, True),
                        ({**good, "optional": 9007199254740991}, True),
                        ({**good, "optional": -9007199254740991}, True),
                        ({**good, "owner": wrong}, False), ({**good, "owner": excess}, False),
                        ({**good, "owner": "-1" if wire == "decimal" else -1}, False),
                        ({**good, "owner": True}, False), ({**good, "optional": 9007199254740992}, False),
                        ({**good, "optional": True}, False), ({**good, "optional": "1"}, False),
                        ({**good, "text": "\u0000"}, False), ({**good, "text": None}, False),
                        ({**good, "extra": 1}, False), ({"owner": own, "text": "a"}, False),
                    ]
                    if wire == "decimal":
                        cases.extend(({**good, "owner": bad}, False) for bad in ("00", "01", "1\n", "9" * 19, "1" * 20))
                    ranged = doc(wire, "ranged")
                    range_cases = [({"text": text, "count": count}, ok) for text, count, ok in
                                   (("😀", 1, True), ("a😀b", 3, True), ("", 1, False),
                                    ("a😀bc", 1, False), ("a", 0, False), ("a", 4, False))]
                    for name, spec, values in (("length", value, cases), ("ranged", ranged, range_cases)):
                        schema = Draft202012Validator(spec["components"]["schemas"]["Request"])
                        self.assertFalse(schema.is_valid({"operation": "other", "input": {}}))
                        for sample, expected in values:
                            with self.subTest(name=name, sample=sample):
                                self.assertEqual(schema.is_valid({"operation": name, "input": sample}), expected)
                                inp.write_text(json.dumps(sample, ensure_ascii=False))
                                result = run([str(BIN), "service", "explain-operation", str(FIX),
                                              "--name", name, "--input", str(inp), "--wire", wire])
                                self.assertEqual(result.returncode == 0, expected)
                                report = json.loads(result.stdout if expected else result.stderr)
                                if expected:
                                    self.assertTrue(report["inputValidated"])
                                    self.assertFalse(report["executed"])
                                    self.assertFalse(report["authorizationChecked"])
                                else:
                                    self.assertIn(report["code"], ("WIRE.BAD_VALUE", "WIRE.ID_OUT_OF_RANGE"))
                                comparisons += 1
                    # Documented limitation: JSON Schema integer treats a
                    # mathematically integral decoded float as integer. Native
                    # AIP rejects the original wire lexeme; it remains decisive.
                    sample = {**good, "optional": 1.0}
                    self.assertTrue(Draft202012Validator(value["components"]["schemas"]["Request"]).is_valid(
                        {"operation": "length", "input": sample}))
                    inp.write_text(json.dumps(sample))
                    rejected = run([str(BIN), "service", "explain-operation", str(FIX), "--name", "length",
                                    "--input", str(inp), "--wire", wire])
                    self.assertNotEqual(rejected.returncode, 0)
                    self.assertIn("integer wire lexemes", projection["validationLimits"])
                    success = Draft202012Validator(value["components"]["schemas"]["Success"])
                    self.assertTrue(success.is_valid({"ok": True, "output": {"length": 3}, "contractFingerprint": fp}))
                    self.assertFalse(success.is_valid({"ok": True, "output": {"length": "3"}, "contractFingerprint": fp}))
        print(f"actual CLI input comparisons: {comparisons}; 4 generated SDK fingerprint comparisons; 2 documented lexical controls")

    def test_actual_cli_decimal_projection_stays_exact(self):
        # Existing native scalar semantics, no new operation type or route.
        with tempfile.TemporaryDirectory(prefix="aip-openapi-decimal-") as directory:
            definition = Path(directory) / "estimate.aip"
            definition.write_text('''actor principal
operation read estimate {
 input { amount: Decimal(5,2); adjustment: Decimal(3,3)? }
 output { total: Decimal(38,2) }
 allow actor != null
 effect none
 deadline 2s
 implementation "compute.estimate"
}
''')
            inp = Path(directory) / "input.json"
            for wire in ("decimal", "safe"):
                catalog = cli("service", "catalog", definition, "--wire", wire)
                op = catalog["operations"]["estimate"]
                self.assertEqual(op["input"]["amount"]["type"], "Decimal<5,2>")
                self.assertEqual(op["input"]["adjustment"]["type"], "Decimal<3,3>")
                result = generate(wire, "estimate", definition)
                self.assertEqual(result.returncode, 0, result.stderr)
                value = json.loads(result.stdout)
                self.assertEqual(value["x-aip-projection"]["contractFingerprint"], catalog["contractFingerprint"])
                schema = Draft202012Validator(value["components"]["schemas"]["Request"])
                for sample, expected in [
                    ({"amount": "999.99", "adjustment": None}, True),
                    ({"amount": "-0", "adjustment": "0.999"}, True),
                    ({"amount": "1000", "adjustment": None}, False),
                    ({"amount": "0.001", "adjustment": None}, False),
                    ({"amount": "1", "adjustment": "1.000"}, False),
                    ({"amount": 1, "adjustment": None}, False),
                    ({"amount": "1"}, False),
                ]:
                    self.assertEqual(schema.is_valid({"operation": "estimate", "input": sample}), expected)
                    inp.write_text(json.dumps(sample))
                    report = run([str(BIN), "service", "explain-operation", str(definition), "--name", "estimate",
                                  "--input", str(inp), "--wire", wire])
                    self.assertEqual(report.returncode == 0, expected)

    def test_actual_cli_uuid_and_sync_list_output_descriptors(self):
        with tempfile.TemporaryDirectory(prefix="aip-openapi-uuid-") as directory:
            definition = Path(directory) / "inspect.aip"
            definition.write_text('''actor principal
resource Device { fields { id: Uuid } rows read when false }
operation read inspect {
 input { device: Device.Id }
 output { device: Device.Id?; samples: List(Int,3); checks: List(Bool,2)? }
 allow actor != null
 effect none
 deadline 2s
 implementation "compute.inspect"
}
''')
            inp = Path(directory) / "input.json"
            for wire in ("decimal", "safe"):
                catalog = cli("service", "catalog", definition, "--wire", wire)
                op = catalog["operations"]["inspect"]
                self.assertEqual(op["input"]["device"], {"type": "Uuid", "nullable": False})
                self.assertEqual(op["output"]["samples"], {"type": "List<Int,3>", "nullable": False})
                self.assertEqual(op["output"]["checks"], {"type": "List<Bool,2>", "nullable": True})
                result = generate(wire, "inspect", definition)
                self.assertEqual(result.returncode, 0, result.stderr)
                value = json.loads(result.stdout)
                self.assertEqual(value["x-aip-projection"]["contractFingerprint"], catalog["contractFingerprint"])
                request = Draft202012Validator(value["components"]["schemas"]["Request"])
                success = Draft202012Validator(value["components"]["schemas"]["Success"])
                for device, expected in [("00000000-0000-0000-0000-000000000000", True),
                                         ("ffffffff-ffff-ffff-ffff-ffffffffffff", True),
                                         ("FFFFFFFF-FFFF-FFFF-FFFF-FFFFFFFFFFFF", False), (1, False)]:
                    sample = {"device": device}
                    self.assertEqual(request.is_valid({"operation": "inspect", "input": sample}), expected)
                    inp.write_text(json.dumps(sample))
                    report = run([str(BIN), "service", "explain-operation", str(definition),
                                  "--name", "inspect", "--input", str(inp), "--wire", wire])
                    self.assertEqual(report.returncode == 0, expected)
                self.assertTrue(success.is_valid({"ok": True, "output": {"device": None, "checks": None, "samples": [1, 2, 3]},
                                                  "contractFingerprint": catalog["contractFingerprint"]}))

    def test_actual_cli_url_input_and_int64_output_projection(self):
        with tempfile.TemporaryDirectory(prefix="aip-openapi-int64-") as directory:
            definition = Path(directory) / "describe.aip"
            definition.write_text("""actor principal
operation read describe {
 input { link: Url; optional: Url? }
 output { exact: Int64; optional: Int64?; link: Url }
 allow actor != null
 effect none
 deadline 2s
 implementation "compute.describe"
}
""")
            input_path = Path(directory) / "input.json"
            for wire in ("decimal", "safe"):
                catalog = cli("service", "catalog", definition, "--wire", wire)
                operation = catalog["operations"]["describe"]
                self.assertEqual(operation["input"]["link"], {"type": "Url", "nullable": False})
                self.assertEqual(operation["output"]["exact"], {"type": "Int64", "nullable": False})
                result = generate(wire, "describe", definition)
                self.assertEqual(result.returncode, 0, result.stderr)
                value = json.loads(result.stdout)
                fp = catalog["contractFingerprint"]
                self.assertEqual(value["x-aip-projection"]["contractFingerprint"], fp)
                request = Draft202012Validator(value["components"]["schemas"]["Request"])
                success = Draft202012Validator(value["components"]["schemas"]["Success"])
                for sample, expected in [({"link": "", "optional": None}, True),
                                         ({"link": "ordinary text 😀", "optional": "https://example.test"}, True),
                                         ({"link": "x\0y", "optional": None}, False),
                                         ({"link": 1, "optional": None}, False)]:
                    self.assertEqual(request.is_valid({"operation": "describe", "input": sample}), expected)
                    input_path.write_text(json.dumps(sample))
                    outcome = run([str(BIN), "service", "explain-operation", str(definition),
                                   "--name", "describe", "--input", str(input_path), "--wire", wire])
                    self.assertEqual(outcome.returncode == 0, expected)
                for exact, expected in [("-9223372036854775808", True), ("9223372036854775807", True),
                                        ("9223372036854775808", False), ("-9223372036854775809", False),
                                        ("-0", False), (1, False)]:
                    self.assertEqual(success.is_valid({"ok": True, "output": {"exact": exact, "optional": None,
                                                                             "link": "ordinary text"}, "contractFingerprint": fp}), expected)

    def test_registry_projections_and_fail_closed_unsupported(self):
        value = doc("decimal", "ranged")
        codes = cli("diagnostics", "--area", "wire", "--json")
        projected = value["x-aip-wire-error-registry"]
        self.assertEqual(projected, {e["code"]: {"retry": e["retry"], "class": e["class"]} for e in codes})
        schema = Draft202012Validator(value["components"]["schemas"]["Failure"])
        for e in codes:
            code = e["code"]
            body = {"ok": False, "code": code, "retry": e["retry"], "requestId": "req_synthetic"}
            if code == "WIRE.EXTENSION_REJECTED":
                body.update(appCode="VALID", msg="한글😀")
                self.assertFalse(schema.is_valid({**body, "appCode": "INVALID APP"}))
                self.assertFalse(schema.is_valid({k: v for k, v in body.items() if k != "appCode"}))
            else:
                self.assertFalse(schema.is_valid({**body, "appCode": "FORGED"}))
            self.assertTrue(schema.is_valid(body), code)
            self.assertFalse(schema.is_valid({**body, "retry": "invalid"}), code)
            self.assertFalse(schema.is_valid({**body, "retry": "later" if e["retry"] != "later" else "never"}), code)
        self.assertEqual(value["x-aip-projection"]["errorRegistryScope"], "registry-superset-not-route-reachability")
        self.assertFalse(schema.is_valid({"ok": False, "code": "WIRE.INVENTED", "retry": "never", "requestId": "req_synthetic"}))
        missing = generate("decimal", "notDeclared")
        self.assertEqual(missing.returncode, 1)
        self.assertEqual(missing.stdout, "")
        with tempfile.TemporaryDirectory(prefix="aip-openapi-unsupported-") as directory:
            definition = Path(directory) / "unsupported.aip"
            definition.write_text('''actor principal
enum Choice { YES, NO }
operation read future {
 input { when: Time }
 output { ok: Bool }
 allow actor != null
 effect none
 deadline 2s
 implementation "compute.future"
}
operation read selectChoice {
 input { flag: Bool; choice: Choice? }
 output { ok: Bool; choice: Choice }
 allow actor != null
 effect none
 deadline 2s
 implementation "compute.choice"
}
operation job later {
 input {}
 output { ok: Bool }
 allow actor != null
 effect none
 deadline 10s
 implementation "compute.later"
}
''')
            result = cli("service", "catalog", definition, "--wire", "decimal")
            self.assertEqual(result["operations"]["future"]["input"]["when"]["type"], "Time")
            excluded = generate("decimal", "future", definition)
            self.assertEqual(excluded.returncode, 1)
            self.assertEqual(excluded.stdout, "")
            self.assertIn("unsupported operation scalar", excluded.stderr)
            choice = generate("decimal", "selectChoice", definition)
            self.assertEqual(choice.returncode, 0, choice.stderr)
            obj = json.loads(choice.stdout)
            validator = Draft202012Validator(obj["components"]["schemas"]["Request"])
            inp = Path(directory) / "input.json"
            for sample, expected in (
                ({"flag": True, "choice": "YES"}, True), ({"flag": False, "choice": None}, True),
                ({"flag": 1, "choice": "NO"}, False), ({"flag": True, "choice": "OTHER"}, False),
                ({"flag": True}, False),
            ):
                self.assertEqual(validator.is_valid({"operation": "selectChoice", "input": sample}), expected)
                inp.write_text(json.dumps(sample))
                report = run([str(BIN), "service", "explain-operation", str(definition),
                              "--name", "selectChoice", "--wire", "decimal", "--input", str(inp)])
                self.assertEqual(report.returncode == 0, expected)
            self.assertEqual(result["operations"]["later"]["lifetime"], "durable")
            durable = generate("decimal", "later", definition)
            self.assertEqual(durable.returncode, 1)
            self.assertEqual(durable.stdout, "")
            self.assertIn("synchronous", durable.stderr)
            print("actual CLI Bool/Enum nullable input comparisons: 5; durable operation refused")
        print(f"registry schema validated {len(codes)} canonical code/retry pairs including negative mismatches, not route reachability")


if __name__ == "__main__":
    unittest.main()
