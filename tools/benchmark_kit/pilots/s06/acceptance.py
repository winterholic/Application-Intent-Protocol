"""Offline reviewer-only exact trace comparator; no application or model execution."""
import argparse
import hashlib
import json
import re
import base64
import binascii
from pathlib import Path

REQUIREMENTS = json.loads(Path(__file__).with_name("requirements.json").read_text(encoding="utf-8"))
PHASES = set(REQUIREMENTS["phases"])
MODES = set(REQUIREMENTS["modes"])
CODES = REQUIREMENTS["codes"]
FIELDS = set(REQUIREMENTS["observation"]["fields"])
RECORD_FIELDS = set(REQUIREMENTS["observation"]["record_fields"])
STATES = set(REQUIREMENTS["observation"]["statuses"])
RECORD_CODES = {"CREATED", "FOUND", "STATUS_CHANGED"}


def require(condition, message):
    if not condition:
        raise ValueError(message)


def strict_json(data):
    def pairs(items):
        result = {}
        for key, value in items:
            require(key not in result, "duplicate JSON object key")
            result[key] = value
        return result
    def constant(_):
        raise ValueError("invalid JSON numeric constant")
    return json.loads(data, object_pairs_hook=pairs, parse_constant=constant)


def canonical(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)


def ident(value):
    return isinstance(value, str) and bool(value) and value.isascii() and all(c.isprintable() and not c.isspace() for c in value)


def validate_observation(observation, mode, expected):
    require(isinstance(observation, dict) and set(observation) == FIELDS,
            "observation fields mismatch")
    require(ident(observation["request_id"]), "invalid request id")
    code = observation["code"]
    require(isinstance(code, str) and code in CODES, "unknown outcome code")
    record = observation["record"]
    matches = observation["matches"]
    http = observation["http_status"]
    if mode == "native":
        require(http is None, "native HTTP status must be null")
    else:
        require(type(http) is int and 100 <= http <= 599, "actual HTTP status required")
        if expected:
            require(http == CODES[code], "expected HTTP status inconsistent with public contract")
    if code in RECORD_CODES:
        require(isinstance(record, dict) and set(record) == RECORD_FIELDS, "record fields mismatch")
        require(ident(record["id"]) and isinstance(record["title"], str) and bool(record["title"]), "invalid record metadata")
        tags = record["tags"]
        require(isinstance(tags, list) and all(isinstance(t, str) and re.fullmatch(r"[a-z0-9_-]+", t) for t in tags), "invalid tags")
        require(tags == sorted(set(tags)), "tags not unique and sorted")
        require(record["provider"] in ("shelf-a", "shelf-b") and record["status"] in STATES, "invalid record state")
        require(isinstance(record["content_b64"], str), "invalid content encoding")
        try:
            content = base64.b64decode(record["content_b64"], validate=True)
        except (ValueError, binascii.Error):
            raise ValueError("invalid content encoding")
        require(1 <= len(content) <= 32 and base64.b64encode(content).decode() == record["content_b64"], "invalid canonical content")
        require(record["sha256"] == hashlib.sha256(content).hexdigest(), "digest does not match returned content")
        require(matches is None, "record outcome has matches")
    else:
        require(record is None, "nonrecord outcome has record")
        if code == "SEARCHED":
            require(isinstance(matches, list) and all(ident(i) for i in matches), "invalid search matches")
            require(matches == sorted(set(matches)), "matches not unique and sorted")
        else:
            require(matches is None, "nonsearch outcome has matches")


def validate_pack(pack, expected):
    require(isinstance(pack, dict) and set(pack) == {"schema_version", "cases"}, "invalid trace pack fields")
    require(type(pack["schema_version"]) is int and pack["schema_version"] == 1, "trace schema version")
    cases = pack["cases"]
    require(isinstance(cases, list) and bool(cases), "empty case denominator")
    found = {}
    for case in cases:
        require(isinstance(case, dict) and set(case) == {"case_id", "phase", "mode", "observations"},
                "invalid case shape")
        require(ident(case["case_id"]) and case["phase"] in PHASES and case["mode"] in MODES,
                "invalid case identity")
        key = (case["phase"], case["mode"], case["case_id"])
        require(key not in found, "duplicate case identity")
        observations = case["observations"]
        require(isinstance(observations, list) and bool(observations), "empty observation denominator")
        seen = set()
        for item in observations:
            validate_observation(item, case["mode"], expected)
            require(item["request_id"] not in seen, "duplicate request id")
            seen.add(item["request_id"])
        found[key] = observations
    return found


def compare(expected_bytes, actual_bytes, expected_sha256, phase, mode):
    require(phase in PHASES and mode in MODES, "unknown selected phase/mode")
    require(re.fullmatch(r"[0-9a-f]{64}", expected_sha256) is not None and
            hashlib.sha256(expected_bytes).hexdigest() == expected_sha256,
            "reviewer expected-trace pin mismatch")
    expected_all = validate_pack(strict_json(expected_bytes), expected=True)
    selected = {key: value for key, value in expected_all.items() if key[:2] == (phase, mode)}
    require(bool(selected), "no expected cases for selected phase/mode")
    result = {"phase": phase, "mode": mode, "expected_sha256": expected_sha256,
              "expected_cases": len(selected),
              "expected_observations": sum(len(v) for v in selected.values()),
              "actual_cases": 0, "matched_observations": 0, "matched_cases": 0,
              "passed": False, "mismatches": []}
    try:
        actual = validate_pack(strict_json(actual_bytes), expected=False)
    except (TypeError, KeyError, ValueError, UnicodeError):
        result["mismatches"].append({"kind": "malformed_actual_pack"})
        return result
    result["actual_cases"] = len(actual)
    for key in sorted(set(selected) - set(actual)):
        result["mismatches"].append({"kind": "missing_case", "case_id": key[2]})
    for key in sorted(set(actual) - set(selected)):
        result["mismatches"].append({"kind": "unexpected_case", "case_id": key[2]})
    for key in sorted(set(selected) & set(actual)):
        expected_trace, actual_trace = selected[key], actual[key]
        if len(expected_trace) != len(actual_trace):
            result["mismatches"].append({"kind": "observation_count", "case_id": key[2]})
        matched = 0
        for index, (want, got) in enumerate(zip(expected_trace, actual_trace)):
            if canonical(want) == canonical(got):
                matched += 1
            else:
                differing_fields = sorted(k for k in FIELDS if canonical(want[k]) != canonical(got[k]))
                result["mismatches"].append({"kind": "observation_mismatch", "case_id": key[2],
                                             "index": index, "fields": differing_fields})
        result["matched_observations"] += matched
        if matched == len(expected_trace) == len(actual_trace):
            result["matched_cases"] += 1
    result["passed"] = (not result["mismatches"] and
                        result["matched_observations"] == result["expected_observations"] and
                        result["matched_cases"] == result["expected_cases"])
    return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--expected", required=True)
    p.add_argument("--expected-sha256", required=True)
    p.add_argument("--actual", required=True)
    p.add_argument("--phase", required=True, choices=sorted(PHASES))
    p.add_argument("--mode", required=True, choices=sorted(MODES))
    args = p.parse_args()
    try:
        expected = Path(args.expected).read_bytes()
        actual = Path(args.actual).read_bytes()
        result = compare(expected, actual, args.expected_sha256, args.phase, args.mode)
        print(json.dumps(result, ensure_ascii=False, indent=2))
        return 0 if result["passed"] else 1
    except (OSError, TypeError, KeyError, ValueError, UnicodeError):
        # Don't print reviewer-only paths or expected values.
        print(json.dumps({"passed": False, "kind": "input_or_expected_pin_invalid"}))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
