"""Real-CLI projection regression. Requires built AIP and jsonschema.

Without a built CLI the suite is skipped, so test discovery in the fast stage (no cargo build) stays green.
tools/verify.sh builds the product CLI first and sets AIP_REQUIRE_REAL_CLI=1, which turns a missing CLI into a failure
instead of a skip.
"""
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
