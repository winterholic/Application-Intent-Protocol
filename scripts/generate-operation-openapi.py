#!/usr/bin/env python3
"""Offline OpenAPI 3.1 projection of ONE declared synchronous AIP operation.

No public route, deployment, adapter availability or authorization is inferred.
The source is the built CLI's normalized catalog and wire error registry; the
small scalar bridge intentionally refuses unsupported descriptor shapes.
"""
import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys

SAFE = 9007199254740991
I64_MAX = "9223372036854775807"
I64_MIN_MAGNITUDE = "9223372036854775808"
FINGERPRINT = re.compile(r"[0-9a-f]{64}\Z")
CODE = re.compile(r"WIRE\.[A-Z][A-Z0-9_]*\Z")
WIRES = {"decimal": "decimal-string-v13", "safe": "safe-number-v13"}
RETRIES = {"never", "later", "check-first", "reauthenticate"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def cli(aip, args):
    env = {k: os.environ[k] for k in ("PATH", "HOME", "TMPDIR", "LANG", "SystemRoot") if k in os.environ}
    result = subprocess.run([str(aip), *args], env=env, stdout=subprocess.PIPE,
                            stderr=subprocess.PIPE, timeout=30, check=False)
    require(result.returncode == 0, "AIP CLI report failed")
    require(len(result.stdout) <= 8 * 1024 * 1024, "AIP CLI report too large")
    return json.loads(result.stdout)


def positive_decimal_alternatives(bound):
    # Canonical strictly positive decimal magnitudes through a 19-digit
    # inclusive bound. Keep the existing ID alternatives in the same order.
    lower = []
    for i, digit in enumerate(bound):
        minimum = 1 if i == 0 else 0
        maximum = int(digit) - 1
        if maximum >= minimum:
            part = str(minimum) if minimum == maximum else f"[{minimum}-{maximum}]"
            lower.append(bound[:i] + part + (f"[0-9]{{{18-i}}}" if i < 18 else ""))
    return "[1-9][0-9]{0,17}|" + "|".join(lower + [bound])


def decimal_id_pattern():
    # Canonical nonnegative i64 decimal string, including the exact 19-digit
    # upper bound. Separate character-set exclusion is applied by scalar.
    return "^(?:0|" + positive_decimal_alternatives(I64_MAX) + ")$"


def int64_pattern():
    # Int64 is an output-only operation scalar; never reinterpret it as
    # Id or JS Number. Negative zero and leading zeros are not canonical.
    return "^(?:0|" + positive_decimal_alternatives(I64_MAX) + "|-(?:" + positive_decimal_alternatives(I64_MIN_MAGNITUDE) + "))$"


def decimal_schema(kind):
    # Match the canonical normalized descriptor and the existing Decimal
    # string wire contract, never a binary JSON number. Integer zero uses
    # no precision digits, including when precision == scale.
    shape = re.fullmatch(r"Decimal<([1-9][0-9]?),(0|[1-9][0-9]?)>", kind)
    require(shape is not None, "unsupported decimal descriptor")
    precision, scale = map(int, shape.groups())
    require(1 <= precision <= 38 and 0 <= scale <= precision, "unsupported decimal descriptor")
    integer_digits = precision - scale
    integer = "0" if integer_digits == 0 else f"(?:0|[1-9][0-9]{{0,{integer_digits - 1}}})"
    fraction = rf"(?:\.[0-9]{{1,{scale}}})?" if scale else ""
    # A separate character-set exclusion closes end-anchor behavior that
    # matches before a final newline, as for the canonical decimal ID schema.
    return {"type": "string", "pattern": f"^-?{integer}{fraction}$",
            "not": {"pattern": r"[^0-9.\-]"}, "maxLength": 41}


def scalar(desc, wire, *, allow_output_list=False):
    require(type(desc) is dict and type(desc.get("nullable")) is bool and type(desc.get("type")) is str,
            "unsupported scalar descriptor")
    kind = desc["type"]
    allowed = {"type", "nullable"}
    if kind == "Enum":
        allowed.add("values")
    if kind in ("Text", "Int"):
        allowed.add("range")
    require(set(desc) <= allowed, "unsupported scalar metadata")
    if kind in ("Text", "Url"):
        # Url is the existing opaque string value domain, not URI-format validation.
        out = {"type": "string", "not": {"pattern": "\\u0000"}}
    elif kind == "Int":
        out = {"type": "integer", "minimum": -SAFE, "maximum": SAFE}
    elif kind == "Bool":
        out = {"type": "boolean"}
    elif kind.startswith("Decimal<"):
        out = decimal_schema(kind)
    elif allow_output_list and kind == "Int64":
        out = {"type": "string", "pattern": int64_pattern(), "not": {"pattern": r"[^0-9\-]"}}
    elif kind == "Uuid":
        # Both ID wire modes retain the exact lowercase 36-character UUID
        # representation; no RFC version or variant restriction is implied.
        out = {"type": "string", "pattern": "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$",
               "minLength": 36, "maxLength": 36}
    elif allow_output_list and kind.startswith("List<"):
        # Sync read operation inputs cannot declare lists. Outputs can, but
        # only Int and Bool have a lossless parsed-JSON schema here. Text
        # lists have a UTF-8 byte limit, not JSON Schema's code-point limit.
        shape = re.fullmatch(r"List<(Int|Bool),([1-9][0-9]?)>", kind)
        require(shape is not None and 1 <= int(shape[2]) <= 64, "unsupported operation scalar; no document emitted")
        element = ({"type": "integer", "minimum": -SAFE, "maximum": SAFE}
                   if shape[1] == "Int" else {"type": "boolean"})
        out = {"type": "array", "items": element, "maxItems": int(shape[2])}
    elif kind in ("Id", "Ref"):
        out = ({"type": "integer", "minimum": 0, "maximum": SAFE} if wire == WIRES["safe"]
               else {"type": "string", "pattern": decimal_id_pattern(), "not": {"pattern": "[^0-9]"}})
    elif kind == "Enum":
        values = desc.get("values")
        require(type(values) is list and values and all(type(v) is str for v in values)
                and len(set(values)) == len(values), "unsupported enum values")
        out = {"type": "string", "enum": values}
    else:
        raise ValueError("unsupported operation scalar; no document emitted")
    if "range" in desc:
        bounds = desc["range"]
        require(type(bounds) is list and len(bounds) == 2 and all(type(n) is int for n in bounds)
                and -SAFE <= bounds[0] <= bounds[1] <= SAFE, "unsupported scalar range")
        lo, hi = bounds
        if kind == "Text":
            require(lo >= 0, "unsupported text range")
            out.update(minLength=lo, maxLength=hi)
        elif kind == "Int":
            out.update(minimum=lo, maximum=hi)
    if desc["nullable"]:
        return {"anyOf": [out, {"type": "null"}]}
    return out


def record(desc, wire, *, allow_output_list=False):
    require(type(desc) is dict and all(type(name) is str and name for name in desc), "unsupported record descriptor")
    # Nullability is a value property, not omission: all declared top-level
    # operation input and output keys are mandatory even for nullable values.
    return {"type": "object", "properties": {name: scalar(field, wire, allow_output_list=allow_output_list) for name, field in sorted(desc.items())},
            "required": sorted(desc), "additionalProperties": False}


def errors(entries):
    require(type(entries) is list and entries, "missing wire error registry")
    rows = {}
    for entry in entries:
        require(type(entry) is dict and entry.get("area") == "wire" and entry.get("kind") == "wire"
                and type(entry.get("code")) is str and CODE.fullmatch(entry["code"])
                and entry.get("retry") in RETRIES and type(entry.get("class")) is str
                and entry["code"] not in rows, "invalid wire error registry")
        rows[entry["code"]] = {"class": entry["class"], "retry": entry["retry"]}
    require("WIRE.EXTENSION_REJECTED" in rows, "missing business rejection registry entry")
    # Registry-wide superset, NOT a list of errors reachable at this route.
    clauses = []
    for code, info in sorted(rows.items()):
        branch = {"properties": {"code": {"const": code}, "retry": {"const": info["retry"]}}}
        if code == "WIRE.EXTENSION_REJECTED":
            branch["required"] = ["appCode", "msg"]
            branch["properties"].update(appCode={"type": "string", "pattern": "^[A-Z][A-Z0-9_]{0,47}$",
                                                  "not": {"pattern": "[^A-Z0-9_]"}},
                                        msg={"type": "string", "minLength": 1, "maxLength": 200})
        else:
            branch["not"] = {"required": ["appCode"]}
        clauses.append(branch)
    envelope = {"type": "object", "required": ["ok", "code", "retry", "requestId"],
                "properties": {"ok": {"const": False}, "code": {"type": "string"},
                               "retry": {"type": "string"}, "requestId": {"type": "string", "minLength": 1},
                               "msg": {"type": "string"}}, "oneOf": clauses}
    return envelope, rows


def project(catalog, registry, name, wire):
    require(type(catalog) is dict and catalog.get("ok") is True
            and catalog.get("catalogVersion") == "aip-definition-catalog/1"
            and catalog.get("scope") == "local-definition"
            and catalog.get("availabilityScope") == "declared-only"
            and catalog.get("idWire") == WIRES[wire]
            and catalog.get("deploymentChecked") is False
            and catalog.get("adapterChecked") is False
            and catalog.get("dependenciesChecked") is False
            and type(catalog.get("contractFingerprint")) is str
            and FINGERPRINT.fullmatch(catalog["contractFingerprint"]), "unsupported local catalog")
    ops = catalog.get("operations")
    require(type(ops) is dict and name in ops, "operation is not declared")
    op = ops[name]
    require(type(op) is dict and set(op) == {"lifetime", "effect", "deadlineMs", "dependencies", "input", "output"}
            and op["lifetime"] == "sync" and op["effect"] == "none"
            and type(op["deadlineMs"]) is int and 1 <= op["deadlineMs"] <= 30000
            and op["dependencies"] == {"worker": [], "authorization": ["database", "principal", "deployment"]},
            "only the synchronous none-effect operation contract is projected")
    fp = catalog["contractFingerprint"]
    request = {"type": "object", "required": ["operation", "input"], "additionalProperties": False,
               "properties": {"operation": {"const": name}, "input": record(op["input"], WIRES[wire])}}
    success = {"type": "object", "required": ["ok", "output", "contractFingerprint"], "additionalProperties": False,
               "properties": {"ok": {"const": True}, "output": record(op["output"], WIRES[wire], allow_output_list=True),
                              "contractFingerprint": {"const": fp}}}
    failure, codes = errors(registry)
    return {
        "openapi": "3.1.0",
        "info": {"title": f"AIP declared operation: {name}", "version": "1",
                 "description": "Offline projection of one existing AIP protocol operation. No new route, deployed availability, authorization or adapter support is asserted."},
        "x-aip-projection": {"version": "aip-operation-openapi/1", "availabilityScope": "declared-only",
                             "contractFingerprint": fp, "idWire": WIRES[wire], "lifetime": op["lifetime"],
                             "effect": op["effect"], "deadlineMs": op["deadlineMs"],
                             "dependencies": op["dependencies"], "deploymentChecked": False,
                             "adapterChecked": False, "authorizationChecked": False,
                             "errorRegistryScope": "registry-superset-not-route-reachability",
                             "validationLimits": "Server validates integer wire lexemes (e.g. 1.0 is not an encoded integer), Unicode scalar encoding, and business error text restrictions beyond parsed JSON Schema. No policy, retries, budget or worker availability inferred."},
        "x-aip-wire-error-registry": codes,
        "components": {"securitySchemes": {"bearerAuth": {"type": "http", "scheme": "bearer"}},
                       "schemas": {"Request": request, "Success": success, "Failure": failure}},
        "paths": {"/operation": {"post": {
            "operationId": name, "security": [{"bearerAuth": []}],
            "parameters": [{"name": "x-aip-contract", "in": "header", "required": True,
                            "schema": {"type": "string", "const": fp}}],
            "requestBody": {"required": True, "content": {"application/json": {"schema": {"$ref": "#/components/schemas/Request"}}}},
            "responses": {
                "200": {"description": "AIP success or application failure envelope (inspect ok).",
                        "headers": {"x-request-id": {"schema": {"type": "string"},
                                                      "description": "On failure matches requestId in the JSON envelope."}},
                        "content": {"application/json": {"schema": {"oneOf": [{"$ref": "#/components/schemas/Success"},
                                                                                 {"$ref": "#/components/schemas/Failure"}]}}}},
                "default": {"description": "Other ingress/protocol responses are outside this bounded projection."}
            }
        }}}
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("definition", type=Path)
    parser.add_argument("--operation", required=True)
    parser.add_argument("--wire", choices=sorted(WIRES), required=True)
    parser.add_argument("--aip", type=Path, default=Path("target/debug/aip"))
    args = parser.parse_args()
    try:
        catalog = cli(args.aip.resolve(), ["service", "catalog", str(args.definition.resolve()), "--wire", args.wire])
        registry = cli(args.aip.resolve(), ["diagnostics", "--area", "wire", "--json"])
        doc = project(catalog, registry, args.operation, args.wire)
    except (OSError, ValueError, subprocess.SubprocessError, TypeError) as error:
        # Do not dump the catalog, definition, raw CLI errors, or half a document.
        print("OpenAPI projection refused:", error if isinstance(error, ValueError) and not isinstance(error, json.JSONDecodeError)
              else "invalid or unavailable CLI report", file=sys.stderr)
        return 1
    print(json.dumps(doc, ensure_ascii=False, sort_keys=True, indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
