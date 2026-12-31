#!/usr/bin/env python3
"""Check the existing technical release prerequisites before enabling publication.

Inputs are the JSON lists returned by gh run list for the two named workflows,
filtered by the tagged SHA, manual dispatch and success. Never authorize a
release: independent review and owner/environment approval remain separate.
"""
import argparse
import json
import os
import re
import sys
from pathlib import Path


def unique_members(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON member")
        result[key] = value
    return result


def read_json(path):
    return json.loads(Path(path).read_text(encoding="utf-8"), object_pairs_hook=unique_members)


def successful_runs(records, sha, workflow):
    if not isinstance(records, list) or not records:
        raise ValueError(f"no successful {workflow} run for the tagged SHA")
    ids = set()
    for run in records:
        if not isinstance(run, dict):
            raise ValueError("invalid workflow run record")
        ident = run.get("databaseId")
        if type(ident) is not int or ident <= 0 or ident in ids:
            raise ValueError("invalid or duplicate workflow run ID")
        if (run.get("workflowName") != workflow or run.get("headSha") != sha
                or run.get("event") != "workflow_dispatch" or run.get("status") != "completed"
                or run.get("conclusion") != "success"):
            raise ValueError(f"unexpected scope or result in {workflow} evidence")
        ids.add(ident)
    return sorted(ids)


def check(sha, rc_runs, gate_runs, config, env):
    if not isinstance(sha, str) or not re.fullmatch(r"[a-f0-9]{40}", sha):
        raise ValueError("expected a full lowercase tagged commit SHA")
    if (not isinstance(config, dict) or config.get("namesApprovedByOwner") is not True
            or env.get("AIP_NPM_PACKAGE") or env.get("AIP_PYPI_PACKAGE")):
        raise ValueError("publication requires owner-approved package names without overrides")
    rc = successful_runs(rc_runs, sha, "Release candidate")
    gate = successful_runs(gate_runs, sha, "AIP 1.0 release gate")
    if set(rc) & set(gate):
        raise ValueError("the two workflows cannot share a run ID")
    return {"sha": sha, "rc_run_ids": rc, "technical_gate_run_ids": gate}


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("sha", "rc-runs", "gate-runs", "config"):
        parser.add_argument("--" + flag, required=True)
    args = parser.parse_args(argv)
    try:
        result = check(args.sha, read_json(args.rc_runs), read_json(args.gate_runs), read_json(args.config), os.environ)
    except (OSError, ValueError, RecursionError) as error:
        print(f"NOT PROVEN: {error}", file=sys.stderr)
        return 1
    print(json.dumps({"ok": True, **result}, sort_keys=True))
    return 0


if __name__ == "__main__":
    sys.exit(main())
