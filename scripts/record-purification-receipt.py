#!/usr/bin/env python3
"""Record local purification commands and their actual outcomes on one clean Git SHA.

This is an internal evidence collector, not a release gate or hosted-job receipt.
Use only an independently reviewed, trusted local argv plan (no shell parsing).
An exit zero means the command reported success, not that tests ran or RC passed.
Plans must enforce their own required assertions/no-skip policy and omit secrets.
The output directory must be fresh, outside the repository.
"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import runpy
import selectors
import signal
import subprocess
import sys
import time

VALIDATOR = runpy.run_path(str(Path(__file__).with_name("validate-purification-receipt.py")))
REQUIRED_STAGES = VALIDATOR["REQUIRED_STAGES"]
SCHEMA = VALIDATOR["SCHEMA"]
MAX_PLAN_BYTES = 64 * 1024
MAX_STAGE_OUTPUT_BYTES = 16 * 1024 * 1024


def read_plan(path):
    with Path(path).open("rb") as source:
        raw = source.read(MAX_PLAN_BYTES + 1)
    if len(raw) > MAX_PLAN_BYTES:
        raise ValueError("plan exceeds size limit")
    plan = json.loads(raw.decode("utf-8"), object_pairs_hook=VALIDATOR["_unique_object"],
                      parse_constant=VALIDATOR["_reject_constant"])
    if type(plan) is not dict or set(plan) != {"schema", "stages"} or plan["schema"] != "aip-local-stage-plan/1":
        raise ValueError("invalid plan schema")
    if type(plan["stages"]) is not list:
        raise ValueError("plan stages must be a list")
    stages = {}
    for stage in plan["stages"]:
        if type(stage) is not dict or set(stage) != {"id", "argv", "timeout_seconds"}:
            raise ValueError("invalid stage keys")
        stage_id, argv, timeout = stage["id"], stage["argv"], stage["timeout_seconds"]
        if type(stage_id) is not str or stage_id not in REQUIRED_STAGES or stage_id in stages:
            raise ValueError("unknown or duplicate stage")
        if (type(argv) is not list or not argv or
                any(type(arg) is not str or "\x00" in arg for arg in argv) or not argv[0]):
            raise ValueError("stage argv must be a nonempty list of strings")
        if type(timeout) is not int or not 1 <= timeout <= 86400:
            raise ValueError("timeout_seconds must be an integer from 1 to 86400")
        stages[stage_id] = stage
    return stages, raw


def git_state(repo):
    """Return the observed commit and whether the checkout is clean."""
    def git(*args):
        return subprocess.run(["git", "-C", str(repo), *args], check=True, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, timeout=30).stdout

    try:
        root = Path(os.fsdecode(git("rev-parse", "--show-toplevel").rstrip(b"\n"))).resolve()
        if root != repo:
            return None, False
        sha = git("rev-parse", "--verify", "HEAD^{commit}").decode("ascii").strip()
        if not VALIDATOR["_full_sha"](sha):
            return None, False
        clean = not git("status", "--porcelain=v1", "--untracked-files=all", "--ignore-submodules=none")
        return sha, clean
    except (OSError, subprocess.SubprocessError, UnicodeError):
        return None, False


def run_command(stage, repo, log):
    """Capture bounded exact merged output and preserve actual exit status."""
    try:
        with subprocess.Popen(stage["argv"], cwd=repo, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                              stderr=subprocess.STDOUT, start_new_session=True) as child:
            def stop(status):
                # Stop the command's process group, not only its direct child.
                try:
                    os.killpg(child.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                child.wait()
                return status, None

            deadline = time.monotonic() + stage["timeout_seconds"]
            remaining_bytes = MAX_STAGE_OUTPUT_BYTES
            try:
                with selectors.DefaultSelector() as selector:
                    selector.register(child.stdout, selectors.EVENT_READ)
                    while True:
                        remaining_time = deadline - time.monotonic()
                        if remaining_time <= 0 or not selector.select(remaining_time):
                            return stop("timeout")
                        chunk = os.read(child.stdout.fileno(), 64 * 1024)
                        if not chunk:
                            break
                        if len(chunk) > remaining_bytes:
                            log.write(chunk[:remaining_bytes])
                            return stop("output-limit")
                        log.write(chunk)
                        remaining_bytes -= len(chunk)
            except OSError:
                return stop("io-error")
            try:
                return "completed", child.wait(timeout=max(0, deadline - time.monotonic()))
            except subprocess.TimeoutExpired:
                return stop("timeout")
    except OSError:
        return "launch-error", None


def record(repo, expected_sha, plan_path, output):
    if os.name != "posix":
        raise ValueError("local recorder requires a POSIX host")
    if not VALIDATOR["_full_sha"](expected_sha):
        raise ValueError("expected SHA must be a full lowercase commit SHA")
    repo, output = Path(repo).resolve(), Path(output).resolve()
    if output == repo or repo in output.parents:
        raise ValueError("output directory must be outside the checkout")
    stages, plan_raw = read_plan(plan_path)
    observed, clean = git_state(repo)
    if observed != expected_sha or not clean:
        raise ValueError("checkout must be clean and match the expected SHA")
    output.mkdir()  # Never mix receipts with an earlier run.
    (output / "plan.json").write_bytes(plan_raw)
    receipt = {"schema": SCHEMA, "candidate_sha": expected_sha, "stages": []}
    source_ok = True
    for stage_id in REQUIRED_STAGES:
        stage = stages.get(stage_id)
        # Pin the actual source immediately before each command, including when
        # the previous command silently edited tracked or untracked source.
        before, clean = git_state(repo)
        source_ok = source_ok and before == expected_sha and clean
        log_path = output / f"{stage_id}.log"
        with log_path.open("xb") as log:
            if not source_ok:
                status, code = "source-changed", None
            elif stage is None:
                status, code = "missing", None
            else:
                status, code = run_command(stage, repo, log)
        after, clean = git_state(repo)
        source_ok = source_ok and after == expected_sha and clean
        if not source_ok:
            status = "source-changed"
        receipt["stages"].append({
            "id": stage_id, "git_sha": before, "status": status, "exit_code": code,
            "output_sha256": VALIDATOR["_regular_output_digest"](log_path),
        })
    # A complete failure receipt is useful too. The existing validator refuses
    # any incomplete, missing, failed, timed-out or wrong-source stage.
    path = output / "receipt.json"
    path.write_text(json.dumps(receipt, indent=2) + "\n", encoding="utf-8")
    errors = VALIDATOR["validate_receipt"](receipt, expected_sha)
    if not errors:
        errors = VALIDATOR["verify_outputs"](receipt, output)
    return errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", required=True, help="root of a dedicated clean checkout")
    parser.add_argument("--sha", required=True, help="independently known exact commit SHA")
    parser.add_argument("--plan", required=True, help="trusted local JSON argv plan")
    parser.add_argument("--out", required=True, help="fresh directory outside the checkout")
    args = parser.parse_args(argv)
    try:
        errors = record(args.repo, args.sha, args.plan, args.out)
    except (OSError, ValueError, RecursionError, UnicodeError):
        # Fail closed, without accidentally printing local paths or argv.
        print("NOT RECORDED: invalid plan, checkout or output directory", file=sys.stderr)
        return 2
    if errors:
        for error in errors:
            print("NOT PROVEN: " + error, file=sys.stderr)
        return 1
    print("Local commands completed and retained output hashes match; release acceptance is NOT established.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
