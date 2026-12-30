#!/usr/bin/env python3
"""Prints the SEC-13 timing evidence JSON files of one CI run as a Markdown table (for $GITHUB_STEP_SUMMARY).

    python3 tools/sec13_timing_summary.py <evidence-dir>

Exit status 1 when no evidence was written, so a run that silently skipped the measurement does not look green.
"""
import glob
import json
import os
import sys


def main(directory):
    files = sorted(glob.glob(os.path.join(directory, "*.json")))
    if not files:
        print(f"no timing evidence in {directory}", file=sys.stderr)
        return 1
    print("## SEC-13 enumeration timing evidence\n")
    print("| measurement | rounds | tolerance ms | passed | path | median ms | p90 ms |")
    print("|---|---|---|---|---|---|---|")
    for path in files:
        with open(path, encoding="utf-8") as handle:
            doc = json.load(handle)
        for group in doc["groups"]:
            print(f"| {doc['label']} | {doc['rounds']} | {doc['toleranceMs']:.1f} | {doc['passed']} | {group['path']} | {group['medianMs']:.2f} | {group['p90Ms']:.2f} |")
    print("\n| measurement | pair | median difference ms | 99% bootstrap interval ms |")
    print("|---|---|---|---|")
    for path in files:
        with open(path, encoding="utf-8") as handle:
            doc = json.load(handle)
        for pair in doc["pairs"]:
            low, high = pair["ci99Ms"]
            print(f"| {doc['label']} | {pair['a']} vs {pair['b']} | {pair['medianDifferenceMs']:.2f} | [{low:.2f}, {high:.2f}] |")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1] if len(sys.argv) > 1 else "."))
