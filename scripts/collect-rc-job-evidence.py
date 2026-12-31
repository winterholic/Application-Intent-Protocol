#!/usr/bin/env python3
"""Validate complete GitHub Actions job pages before RC aggregation.

Input is the JSON array from `gh api --paginate --slurp` for the exact run
attempt. Emit JSONL only after all pages and their scope have been checked.
This checks completeness/identity, not job success (the RC gate owns that).
"""
import argparse
import json
import re
import sys
from pathlib import Path

AGGREGATOR_NAMES = {"required", "required (all workflows green on this SHA)"}


def unique_members(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON member")
        result[key] = value
    return result


def positive_int(value):
    return type(value) is int and value > 0


def collect(pages, *, sha, run_id, attempt):
    if not isinstance(sha, str) or not re.fullmatch(r"[a-f0-9]{40}", sha):
        raise ValueError("expected full lowercase commit SHA")
    if not positive_int(run_id) or not positive_int(attempt):
        raise ValueError("expected positive run ID and attempt")
    if not isinstance(pages, list) or not pages:
        raise ValueError("missing job pages")
    expected_count = None
    ids = set()
    jobs = []
    aggregator_count = 0
    for page in pages:
        if not isinstance(page, dict) or not positive_int(page.get("total_count")) or not isinstance(page.get("jobs"), list):
            raise ValueError("invalid jobs page")
        if expected_count is None:
            expected_count = page["total_count"]
        elif expected_count != page["total_count"]:
            raise ValueError("inconsistent job total_count across pages")
        if not page["jobs"]:
            raise ValueError("empty jobs page")
        for job in page["jobs"]:
            if not isinstance(job, dict) or not positive_int(job.get("id")):
                raise ValueError("invalid job ID")
            if job["id"] in ids:
                raise ValueError("duplicate job ID")
            ids.add(job["id"])
            if not positive_int(job.get("run_id")) or job["run_id"] != run_id:
                raise ValueError("job belongs to another run")
            if not positive_int(job.get("run_attempt")) or job["run_attempt"] != attempt:
                raise ValueError("job belongs to another attempt")
            if job.get("head_sha") != sha:
                raise ValueError("job belongs to another commit")
            name = job.get("name")
            if not isinstance(name, str) or not name.strip():
                raise ValueError("invalid job name")
            if name in AGGREGATOR_NAMES:
                aggregator_count += 1
            jobs.append(job)
    if len(jobs) != expected_count:
        raise ValueError("incomplete or excess job inventory")
    if aggregator_count != 1:
        raise ValueError("expected exactly one aggregator job")
    return jobs


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--pages", required=True, type=Path)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--run-id", required=True, type=int)
    parser.add_argument("--attempt", required=True, type=int)
    args = parser.parse_args(argv)
    try:
        pages = json.loads(args.pages.read_text(), object_pairs_hook=unique_members)
        jobs = collect(pages, sha=args.sha, run_id=args.run_id, attempt=args.attempt)
        # Build the complete result before emitting anything. Failed input never
        # leaves apparently valid partial evidence for the next gate.
        output = "".join(json.dumps(job, separators=(",", ":")) + "\n" for job in jobs)
    except (OSError, ValueError, RecursionError):
        print("NOT PROVEN: invalid, incomplete or wrong-scope RC job pages", file=sys.stderr)
        return 1
    sys.stdout.write(output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
