#!/usr/bin/env python3
"""Decide whether a release-candidate run proved every required workflow on one SHA.

Only `success` passes. A skipped, cancelled, failed, missing or unfinished workflow or job fails the gate, and so does any job
that ran for a different commit. The decision lives here, not in YAML, so product/tests/test_release_candidate_required.py can
run it against recorded results.

  release-candidate-required.py --sha <sha> --needs needs.json --workflow .github/workflows/release-candidate.yml \
      --jobs jobs.jsonl [--allow-skipped 'job name' ...]

needs.json is `toJSON(needs)` of the aggregating job. jobs.jsonl is one JSON object per line from
`GET /repos/{repo}/actions/runs/{run}/attempts/{n}/jobs` (`--jq '.jobs[]'`). Without --jobs the `needs` diagnostics are reported, but the candidate is not proven.
"""
import argparse
import json
import re
import sys
from pathlib import Path

AGGREGATOR_JOB = "required"
AGGREGATOR_DISPLAY_NAME = "required (all workflows green on this SHA)"


def workflow_job_ids(path):
    """Job ids under the top-level `jobs:` key, read without a YAML dependency (GitHub-hosted python3 has none guaranteed)."""
    ids, in_jobs = [], False
    for line in Path(path).read_text().splitlines():
        if re.match(r"^jobs:\s*$", line):
            in_jobs = True
            continue
        if in_jobs and re.match(r"^\S", line) and not line.startswith("#"):
            break
        match = re.match(r"^  ([A-Za-z0-9_-]+):\s*$", line) if in_jobs else None
        if match:
            ids.append(match.group(1))
    return ids


def evaluate(sha, needs, expected, jobs=None, allow_skipped=()):
    """Return (problems, rows). An empty problem list means the candidate is proven for `sha`."""
    problems, rows = [], []
    if not isinstance(sha, str) or not re.fullmatch(r"(?:[a-f0-9]{40}|[a-f0-9]{64})", sha):
        problems.append("candidate SHA must be a full lowercase commit SHA")
    if not isinstance(needs, dict):
        return problems + ["invalid needs results"], rows
    if not needs:
        problems.append("the aggregating job has no `needs` results")
    if not expected or len(expected) != len(set(expected)):
        problems.append("missing or duplicate required workflow declarations")
    for name in sorted(set(expected) - set(needs)):
        problems.append(f"workflow job `{name}` is declared but not aggregated in `needs`")
    for name in sorted(set(needs) - set(expected)):
        problems.append(f"`needs` lists `{name}`, which the workflow does not declare")
    for name, value in sorted(needs.items()):
        result = value.get("result") if isinstance(value, dict) else None
        rows.append(f"{name}\t{result}")
        if result != "success":
            problems.append(f"workflow `{name}` finished as `{result}`, not `success`")
    if jobs is None:
        problems.append("job evidence is required to prove the candidate SHA")
    elif not isinstance(jobs, list):
        problems.append("invalid jobs results")
    else:
        seen = set()
        succeeded = set()
        for job in jobs:
            if not isinstance(job, dict) or not isinstance(job.get("name"), str) or not job["name"]:
                problems.append("invalid job record")
                continue
            name = job["name"]
            if name in (AGGREGATOR_JOB, AGGREGATOR_DISPLAY_NAME):
                continue
            head, conclusion = job.get("head_sha"), job.get("conclusion")
            rows.append(f"  job {name}\t{conclusion}\t{str(head or '')[:12]}")
            workflow = name.split(" / ")[0]
            seen.add(workflow)
            if workflow not in expected:
                problems.append(f"job `{name}` does not belong to a required workflow")
            if head != sha:
                problems.append(f"job `{name}` ran for {head}, not {sha}")
            if job.get("status") != "completed":
                problems.append(f"job `{name}` is not completed")
                continue
            if conclusion == "skipped" and name in allow_skipped:
                continue
            if conclusion != "success":
                problems.append(f"job `{name}` concluded `{conclusion}`, not `success`")
            elif head == sha:
                succeeded.add(workflow)
        for name in sorted(set(expected) - seen):
            problems.append(f"no job was observed for workflow `{name}`")
        for name in sorted((set(expected) & seen) - succeeded):
            problems.append(f"no successful job was observed for workflow `{name}`")
    return problems, rows


def unique_members(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON member")
        result[key] = value
    return result


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--needs", required=True, help="file holding toJSON(needs), or - for stdin")
    parser.add_argument("--workflow", required=True, help="the release-candidate workflow file that declares the jobs")
    parser.add_argument("--jobs", help="jsonl of the run's jobs from the Actions API")
    parser.add_argument("--allow-skipped", action="append", default=[],
                        help="exact job name that may legitimately be skipped (a job-level `if:` that cannot hold in this run)")
    args = parser.parse_args(argv)
    try:
        raw = sys.stdin.read() if args.needs == "-" else Path(args.needs).read_text()
        needs = json.loads(raw, object_pairs_hook=unique_members)
        jobs = None
        if args.jobs:
            jobs = [json.loads(line, object_pairs_hook=unique_members)
                    for line in Path(args.jobs).read_text().splitlines() if line.strip()]
        declared = workflow_job_ids(args.workflow)
    except (OSError, ValueError, RecursionError):
        print("NOT PROVEN: unreadable or malformed candidate evidence", file=sys.stderr)
        return 1
    expected = [name for name in declared if name != AGGREGATOR_JOB]
    problems, rows = evaluate(args.sha, needs, expected, jobs, args.allow_skipped)
    if declared.count(AGGREGATOR_JOB) != 1:
        problems.append("expected exactly one required aggregator declaration")
    print(f"release candidate SHA: {args.sha}")
    print("\n".join(rows))
    if problems:
        for problem in problems:
            print(f"NOT PROVEN: {problem}", file=sys.stderr)
        return 1
    print(f"ALL REQUIRED WORKFLOWS PASSED for {args.sha}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
