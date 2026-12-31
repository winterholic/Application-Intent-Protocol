#!/usr/bin/env python3
"""Public S02 reviewer comparator; does not execute or implement an app."""
from __future__ import annotations

import argparse
from hashlib import sha256
import json
from pathlib import Path
import re

HERE = Path(__file__).resolve().parent
SPEC = json.loads((HERE / "requirements.json").read_text())
PHASES = tuple(SPEC["phases"])
MODES = tuple(SPEC["modes"])
ORDER_CODES = {"PLACED", "CONFIRMED", "DECLINED", "CANCELLED", "REPLAYED", "READ_ORDER"}


def need(condition, message):
    if not condition:
        raise ValueError(message)


def strict_json(data):
    def object_pairs(pairs):
        result = {}
        for key, value in pairs:
            need(key not in result, "duplicate JSON key")
            result[key] = value
        return result
    def bad_number(_):
        raise ValueError("non-finite JSON constant")
    return json.loads(data.decode("utf-8"), object_pairs_hook=object_pairs, parse_constant=bad_number)


def exact(value, fields):
    need(type(value) is dict and value.keys() == set(fields), "unexpected fields")


def identifier(value):
    need(type(value) is str and re.fullmatch(r"[A-Za-z0-9_-]+", value) is not None, "invalid identifier")


def number(value):
    need(type(value) is int and 0 <= value <= 2**53 - 1, "invalid nonnegative safe integer")


def validate_order(order):
    exact(order, SPEC["observation"]["order_fields"])
    identifier(order["order_id"])
    need(order["state"] in ("RESERVED", "CONFIRMED", "DECLINED"), "invalid order state")
    number(order["quoted_total_cents"])
    number(order["remaining_total_cents"])
    need(type(order["lines"]) is list and len(order["lines"]) == 2, "invalid order lines")
    keys = []
    for line in order["lines"]:
        exact(line, SPEC["observation"]["line_fields"])
        identifier(line["line_id"])
        identifier(line["sku"])
        for field in ("quantity", "unit_cents", "discount_cents", "line_total_cents"):
            number(line[field])
        need(line["quantity"] > 0 and line["unit_cents"] > 0, "invalid line amount")
        need(line["state"] in ("RESERVED", "CONFIRMED", "RELEASED", "CANCELLED"), "invalid line state")
        keys.append(line["line_id"])
    need(keys == sorted(set(keys)), "line order or identity invalid")


def validate_inventory(inventory):
    need(type(inventory) is list, "invalid inventory")
    keys = []
    for row in inventory:
        exact(row, SPEC["observation"]["inventory_fields"])
        identifier(row["sku"])
        for field in ("initial", "available", "reserved", "committed"):
            number(row[field])
        keys.append(row["sku"])
    need(keys == sorted(set(keys)), "inventory order or identity invalid")


def validate(pack):
    exact(pack, ("schema_version", "cases"))
    need(type(pack["schema_version"]) is int and pack["schema_version"] == 1 and type(pack["cases"]) is list, "invalid pack")
    cases = {}
    for case in pack["cases"]:
        exact(case, ("case_id", "phase", "mode", "observations"))
        identifier(case["case_id"])
        phase, mode = case["phase"], case["mode"]
        need(phase in PHASES and mode in MODES and type(case["observations"]) is list, "invalid case")
        key = phase, mode, case["case_id"]
        need(key not in cases, "duplicate case")
        seen = set()
        for row in case["observations"]:
            exact(row, SPEC["observation"]["fields"])
            identifier(row["request_id"])
            need(row["request_id"] not in seen, "duplicate request")
            seen.add(row["request_id"])
            code = row["code"]
            need(type(code) is str and code in SPEC["codes"], "invalid result code")
            if code in ORDER_CODES:
                validate_order(row["order"])
            else:
                need(row["order"] is None, "unexpected order")
            if code == "READ_INVENTORY":
                validate_inventory(row["inventory"])
            else:
                need(row["inventory"] is None, "unexpected inventory")
            status = row["http_status"]
            need(status is None if mode == "native" else type(status) is int and 100 <= status <= 599, "invalid HTTP status shape")
        cases[key] = case["observations"]
    return cases


def compare(expected_bytes, actual_bytes, expected_pin, phase, mode):
    need(phase in PHASES and mode in MODES, "invalid selected phase or mode")
    need(sha256(expected_bytes).hexdigest() == expected_pin, "expected trace pin mismatch")
    expected = validate(strict_json(expected_bytes))
    selected = {key: value for key, value in expected.items() if key[:2] == (phase, mode)}
    need(selected and all(selected.values()), "empty expected denominator")
    result = {"passed": False, "expected_cases": len(selected),
              "expected_observations": sum(map(len, selected.values())), "matched_cases": 0,
              "matched_observations": 0, "actual_cases": 0, "mismatches": []}
    try:
        actual = validate(strict_json(actual_bytes))
    except (ValueError, TypeError, KeyError, UnicodeError):
        result["mismatches"].append({"kind": "malformed_actual_pack"})
        return result
    result["actual_cases"] = len(actual)
    for key, want in selected.items():
        if key not in actual:
            result["mismatches"].append({"kind": "missing_case", "case_id": key[2]})
            continue
        have = actual[key]
        if len(want) != len(have):
            result["mismatches"].append({"kind": "observation_count", "case_id": key[2]})
        matched = 0
        for index, (x, y) in enumerate(zip(want, have)):
            if x == y:
                matched += 1
            else:
                result["mismatches"].append({"kind": "observation_mismatch", "case_id": key[2], "index": index,
                    "fields": [field for field in SPEC["observation"]["fields"] if x[field] != y[field]]})
        result["matched_observations"] += matched
        result["matched_cases"] += int(matched == len(want) == len(have))
    for key in sorted(actual.keys() - selected.keys()):
        result["mismatches"].append({"kind": "unexpected_case", "case_id": key[2]})
    result["passed"] = not result["mismatches"] and result["matched_cases"] == result["expected_cases"] and result["matched_observations"] == result["expected_observations"]
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--expected", type=Path, required=True)
    parser.add_argument("--expected-sha256", required=True)
    parser.add_argument("--actual", type=Path, required=True)
    parser.add_argument("--phase", choices=PHASES, required=True)
    parser.add_argument("--mode", choices=MODES, required=True)
    args = parser.parse_args()
    try:
        expected = args.expected.read_bytes()
        try:
            actual = args.actual.read_bytes()
        except OSError:
            # Missing/unreadable actual output cannot erase a valid expected denominator.
            actual = b""
        result = compare(expected, actual, args.expected_sha256, args.phase, args.mode)
    except (ValueError, TypeError, KeyError, UnicodeError, OSError):
        result = {"passed": False, "kind": "expected_or_input_pin_invalid"}
    print(json.dumps(result, indent=2))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
