#!/usr/bin/env python3
"""Strict stdin admission for independent fixture review, not a product CLI."""
import json
import pathlib
import subprocess
import sys

MAX_BYTES = 1024 * 1024

def unique_pairs(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("DUPLICATE_JSON_KEY")
        result[key] = value
    return result

def deny_constant(_):
    raise ValueError("NONFINITE_JSON")

def main():
    if len(sys.argv) != 2 or sys.argv[1] not in {"order-review", "reference-review"}:
        print("EXPLICIT_REVIEW_MODE_REQUIRED", file=sys.stderr)
        return 1
    try:
        data = sys.stdin.buffer.read(MAX_BYTES + 1)
        if len(data) > MAX_BYTES:
            raise ValueError("REVIEW_INPUT_LIMIT")
        request = json.loads(data.decode("utf-8", errors="strict"), object_pairs_hook=unique_pairs, parse_constant=deny_constant)
        normalized = json.dumps(request, ensure_ascii=True, allow_nan=False, separators=(",", ":"))
    except (ValueError, UnicodeError, RecursionError) as exc:
        reason = str(exc)
        print(reason if reason in {"DUPLICATE_JSON_KEY", "NONFINITE_JSON", "REVIEW_INPUT_LIMIT"} else "BAD_REVIEW_JSON", file=sys.stderr)
        return 1
    path = pathlib.Path(__file__).with_name("review-stdin.mjs")
    try:
        result = subprocess.run(["node", str(path), sys.argv[1]], input=normalized, text=True, encoding="utf-8", capture_output=True, timeout=15, check=False)
    except (OSError, subprocess.TimeoutExpired):
        print("REVIEW_RUNTIME_UNAVAILABLE", file=sys.stderr)
        return 1
    if result.returncode:
        sys.stderr.write(result.stderr)
        return 1
    sys.stdout.write(result.stdout)
    return 0

if __name__ == "__main__":
    raise SystemExit(main())
