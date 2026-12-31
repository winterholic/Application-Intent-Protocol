#!/usr/bin/env python3
"""Pinned S07 public observation comparator, no application execution."""
from __future__ import annotations

import argparse
import json
from hashlib import sha256
from pathlib import Path
import re

SPEC = json.loads(Path(__file__).with_name("requirements.json").read_text())
SHAPE = SPEC["observation"]
PHASES, MODES = tuple(SPEC["phases"]), tuple(SPEC["modes"])
APP_CODES = {"CREATED", "REVIEWED", "REASSIGNED", "REPLAYED", "READ_APPLICATION", "RESUMED"}


def require(value, message):
    if not value:
        raise ValueError(message)


def decode(raw):
    def pairs(items):
        value = {}
        for key, item in items:
            require(key not in value, "duplicate JSON key")
            value[key] = item
        return value
    return json.loads(raw.decode("utf-8"), object_pairs_hook=pairs)


def exact(value, fields):
    require(type(value) is dict and value.keys() == set(fields), "invalid observation fields")


def ident(value):
    require(type(value) is str and re.fullmatch(r"[A-Za-z0-9_-]+", value) is not None, "invalid identifier")


def integer(value, low=0, high=2**53 - 1):
    require(type(value) is int and low <= value <= high, "invalid integer")


def steps(value):
    require(type(value) is list and len(value) == 2, "invalid review step count")
    keys = []
    for row in value:
        exact(row, SHAPE["step_fields"])
        ident(row["step_id"])
        ident(row["reviewer"])
        integer(row["due_tick"])
        require(type(row["completed"]) is bool and type(row["resumed"]) is bool, "invalid step flag")
        if row["completed"]:
            ident(row["review_id"])
        else:
            require(row["review_id"] is None, "pending step with review id")
        keys.append(row["step_id"])
    require(keys == sorted(set(keys)), "invalid review step order/identity")


def application(app):
    exact(app, SHAPE["application_fields"])
    ident(app["application_id"])
    require(app["state"] in ("PENDING", "CONFIRMED"), "invalid application state")
    integer(app["completed_reviews"], 0, 2)
    integer(app["event_count"], 1)
    steps(app["steps"])
    history = app["history"]
    require(type(history) is list and len(history) <= 2, "invalid review history")
    for row in history:
        exact(row, SHAPE["history_fields"])
        for key in ("review_id", "step_id", "reviewer"):
            ident(row[key])
        integer(row["order"], 1, 2)


def validate(pack):
    exact(pack, ("schema_version", "cases"))
    require(type(pack["schema_version"]) is int and pack["schema_version"] == 1 and type(pack["cases"]) is list, "invalid pack")
    result = {}
    for case in pack["cases"]:
        exact(case, ("case_id", "phase", "mode", "observations"))
        ident(case["case_id"])
        phase, mode = case["phase"], case["mode"]
        require(phase in PHASES and mode in MODES and type(case["observations"]) is list, "invalid case")
        key = phase, mode, case["case_id"]
        require(key not in result, "duplicate case")
        seen = set()
        for row in case["observations"]:
            exact(row, SHAPE["fields"])
            ident(row["request_id"])
            require(row["request_id"] not in seen, "duplicate request")
            seen.add(row["request_id"])
            code = row["code"]
            require(type(code) is str and code in SPEC["codes"], "invalid code")
            if code in APP_CODES:
                application(row["application"])
            else:
                require(row["application"] is None, "unexpected application")
            if code == "READ_REVIEWS":
                steps(row["reviews"])
            else:
                require(row["reviews"] is None, "unexpected review list")
            if code == "REVIEWED" or (code == "REPLAYED" and row["review_id"] is not None):
                ident(row["review_id"])
            else:
                require(row["review_id"] is None, "unexpected review receipt")
            if code == "RESUMED":
                ids = row["resumed_steps"]
                require(type(ids) is list, "invalid resumed ids")
                for step in ids:
                    ident(step)
                require(ids == sorted(set(ids)), "invalid resumed id order/identity")
            else:
                require(row["resumed_steps"] is None, "unexpected resumed ids")
            http = row["http_status"]
            require(http is None if mode == "native" else http is None or type(http) is int and 100 <= http <= 599, "invalid status shape")
        result[key] = case["observations"]
    return result


def compare(expected_bytes, actual_bytes, expected_pin, phase, mode):
    require(phase in PHASES and mode in MODES, "invalid phase or mode")
    require(sha256(expected_bytes).hexdigest() == expected_pin, "expected trace pin mismatch")
    expected = {key: rows for key, rows in validate(decode(expected_bytes)).items() if key[:2] == (phase, mode)}
    require(expected and all(expected.values()), "empty expected denominator")
    result = {"passed": False, "expected_cases": len(expected), "expected_observations": sum(map(len, expected.values())),
              "actual_cases": 0, "matched_cases": 0, "matched_observations": 0, "mismatches": []}
    try:
        actual = validate(decode(actual_bytes))
    except (ValueError, TypeError, KeyError, UnicodeError):
        result["mismatches"].append({"kind": "malformed_actual_pack"})
        return result
    result["actual_cases"] = len(actual)
    for key, target in expected.items():
        if key not in actual:
            result["mismatches"].append({"kind": "missing_case", "case_id": key[2]})
            continue
        observed = actual[key]
        if len(target) != len(observed):
            result["mismatches"].append({"kind": "observation_count", "case_id": key[2]})
        count = 0
        for i, (want, got) in enumerate(zip(target, observed)):
            if want == got:
                count += 1
            else:
                result["mismatches"].append({"kind": "observation_mismatch", "case_id": key[2], "index": i,
                    "fields": [field for field in SHAPE["fields"] if want[field] != got[field]]})
        result["matched_observations"] += count
        result["matched_cases"] += int(count == len(target) == len(observed))
    for key in sorted(actual.keys() - expected.keys()):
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
            actual = b""
        result = compare(expected, actual, args.expected_sha256, args.phase, args.mode)
    except (ValueError, TypeError, KeyError, UnicodeError, OSError):
        result = {"passed": False, "kind": "expected_or_input_pin_invalid"}
    print(json.dumps(result, indent=2))
    return 0 if result["passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
