#!/usr/bin/env python3
"""Record the five fixed ordinary native lifecycle checks on one clean source SHA.

Manual additive proof only. This does not replace any legacy Verify/RC gate,
exercise a real account/provider, or establish browser/SDK/Worker coverage.
Only a disposable loopback PostgreSQL 17 UTF8 trust fixture is accepted.
"""
import argparse
import json
import os
from pathlib import Path
import re
import runpy
import subprocess
import sys

# Reuse the existing bounded subprocess capture, source observation and regular
# retained-file hashing. Do not accept arbitrary argv plans in this gate.
HERE = Path(__file__).resolve().parent
RECORDER = runpy.run_path(str(HERE / "record-purification-receipt.py"))
VALIDATOR = RECORDER["VALIDATOR"]

CASES = (
    ("aip-transport", "ordinary_exhibit_publication", "approved_contribution_and_atomic_publication_survive_listener_restart"),
    ("aip-transport", "ordinary_studio_data_closure", "approved_bulk_profile_closure_removes_only_declared_drafts_and_replays_after_restart"),
    ("aip-transport", "ordinary_measurement_reassignment_http", "ordinary_latest_group_transfer_and_withdrawal_restore_replay_over_real_http"),
    ("aip-write", "ordinary_measurement_reassignment", "reassignment_and_restore_recompute_both_projections_atomically"),
    ("aip-auth", "ordinary_mapped_profile", "ordinary_mapped_profile_edit_and_issuer_renewal_survive_listener_restart"),
)
SCHEMA = "aip-framework-lifecycle-receipt/1"
TIMEOUT_SECONDS = 1200


def fixed_command(case):
    package, target, _ = case
    return ["cargo", "test", "--locked", "--color", "never", "-p", package, "--test", target, "--", "--test-threads=1"]


def strict_harness_result(log_bytes, expected_test):
    """Require the actual single selected test, not just exit zero."""
    try:
        lines = log_bytes.decode("utf-8").splitlines()
    except UnicodeError:
        return False
    starts = [line for line in lines if re.fullmatch(r"running [0-9]+ tests?", line)]
    summaries = [line for line in lines if line.startswith("test result:")]
    tests = [line for line in lines if line.startswith("test ") and " ... " in line]
    return (
        starts == ["running 1 test"]
        and tests == [f"test {expected_test} ... ok"]
        and len(summaries) == 1
        and re.fullmatch(
            r"test result: ok\. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in [0-9]+(?:\.[0-9]+)?s",
            summaries[0],
        ) is not None
    )


def fixture_fields(value):
    """This narrowly scoped runner accepts only explicit simple trust DSNs."""
    fields = {}
    for part in (value or "").split():
        key, sep, field = part.partition("=")
        if not sep or key in fields or key not in {"host", "port", "dbname", "user"} or not field:
            raise ValueError("expected a simple disposable fixture DSN")
        fields[key] = field
    if set(fields) != {"host", "port", "dbname", "user"}:
        raise ValueError("fixture endpoint, DB and user must be explicit")
    if fields["host"] != "127.0.0.1" or not re.fullmatch(r"[0-9]{1,5}", fields["port"]):
        raise ValueError("fixture must use explicit local loopback and port")
    port = int(fields["port"])
    if not 1024 < port <= 65535 or port == 5432:
        raise ValueError("fixture must use a nondefault high port")
    if not re.fullmatch(r"[a-zA-Z_][a-zA-Z_0-9]*", fields["user"]):
        raise ValueError("fixture user must be an explicit simple identifier")
    return fields


def fixture_environment(env):
    if any(name.startswith("PG") for name in env) or env.get("AIP_TEST_NO_DB") == "1":
        raise ValueError("fixture defaults or no-DB mode are forbidden")
    test = fixture_fields(env.get("AIP_TEST_DATABASE_URL"))
    admin = fixture_fields(env.get("AIP_TEST_ADMIN_URL"))
    if not re.fullmatch(r"aip_test_[a-z0-9_]+", test["dbname"]) or admin["dbname"] != "postgres":
        raise ValueError("fixture database names are not dedicated")
    if any(test[key] != admin[key] for key in ("host", "port", "user")):
        raise ValueError("fixture DB and admin endpoint must match")
    return test


def fixture_preflight(repo):
    fields = fixture_environment(os.environ)
    # The actual product strict-db build guard independently checks both DSNs
    # again. This query additionally establishes the concrete fixture version
    # and encoding without storing the DSN, environment or credentials.
    proc = subprocess.run(
        ["psql", "-d", os.environ["AIP_TEST_DATABASE_URL"], "-X", "-A", "-t", "-F", "\t",
         "-v", "ON_ERROR_STOP=1", "-c",
         "SELECT current_database(),current_user,current_setting('server_version_num'),current_setting('server_encoding')"],
        cwd=repo, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=20,
    )
    if proc.returncode != 0:
        raise ValueError("dedicated PostgreSQL fixture preflight failed")
    try:
        dbname, user, version, encoding = proc.stdout.decode("ascii").strip().split("\t")
        version_num = int(version)
    except (UnicodeError, ValueError):
        raise ValueError("fixture preflight returned unexpected fields") from None
    if dbname != fields["dbname"] or user != fields["user"] or not 170000 <= version_num < 180000 or encoding != "UTF8":
        raise ValueError("expected a disposable PostgreSQL 17 UTF8 fixture")
    return {"postgres_server_version_num": version_num, "encoding": encoding}


def pinned_toolchain(repo):
    proc = subprocess.run(
        ["bash", str(repo / "scripts" / "rust-toolchain.sh"), "check"], cwd=repo,
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30,
    )
    if proc.returncode != 0:
        raise ValueError("active Rust toolchain does not match the repository pin")
    return proc.stdout.decode("utf-8").strip()


def record(repo, expected_sha, output):
    repo, output = Path(repo).resolve(), Path(output).resolve()
    if os.name != "posix" or not VALIDATOR["_full_sha"](expected_sha):
        raise ValueError("expected POSIX and an exact full Git SHA")
    if repo != HERE.parent:
        raise ValueError("runner must come from the same pinned checkout")
    if output == repo or repo in output.parents:
        raise ValueError("output directory must be outside checkout")
    sha, clean = RECORDER["git_state"](repo)
    if sha != expected_sha or not clean:
        raise ValueError("checkout must be clean and match the expected SHA")
    output.mkdir()  # Never merge earlier evidence with a new run.
    receipt = {"schema": SCHEMA, "candidate_sha": expected_sha, "source_clean_after": False,
               "fixture": None, "toolchain": None, "tests": [], "passed": False}
    try:
        receipt["fixture"] = fixture_preflight(repo)
        receipt["toolchain"] = pinned_toolchain(repo)
        for case in CASES:
            package, target, expected_test = case
            sha, clean = RECORDER["git_state"](repo)
            result = {"package": package, "target": target, "test": expected_test, "argv": fixed_command(case),
                      "git_sha": sha, "git_sha_after": None, "source_clean_after": None,
                      "status": "not-run", "exit_code": None, "output_sha256": None,
                      "harness_exact": False, "passed": False}
            if sha != expected_sha or not clean:
                result["status"] = "source-changed"
                receipt["tests"].append(result)
                continue
            log_path = output / f"{target}.log"
            stage = {"argv": result["argv"], "timeout_seconds": TIMEOUT_SECONDS}
            with log_path.open("xb") as log:
                status, exit_code = RECORDER["run_command"](stage, repo, log)
            result["status"], result["exit_code"] = status, exit_code
            result["output_sha256"] = VALIDATOR["_regular_output_digest"](log_path)
            sha_after, clean_after = RECORDER["git_state"](repo)
            result["git_sha_after"], result["source_clean_after"] = sha_after, clean_after
            result["harness_exact"] = strict_harness_result(log_path.read_bytes(), expected_test)
            result["passed"] = (
                status == "completed" and type(exit_code) is int and exit_code == 0
                and result["harness_exact"] and sha_after == expected_sha and clean_after
            )
            if not clean_after or sha_after != expected_sha:
                result["status"] = "source-changed"
            receipt["tests"].append(result)
    finally:
        sha, clean = RECORDER["git_state"](repo)
        receipt["source_clean_after"] = sha == expected_sha and clean
        receipt["passed"] = (
            receipt["fixture"] is not None and receipt["toolchain"] is not None
            and receipt["source_clean_after"] and len(receipt["tests"]) == len(CASES)
            and all(item["passed"] for item in receipt["tests"])
        )
        (output / "receipt.json").write_text(json.dumps(receipt, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    return receipt


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", default=".")
    parser.add_argument("--sha", required=True)
    parser.add_argument("--output", required=True)
    args = parser.parse_args()
    try:
        receipt = record(args.repo, args.sha, args.output)
    except (OSError, ValueError, subprocess.SubprocessError, UnicodeError):
        print("native lifecycle preflight or recording failed", file=sys.stderr)
        return 1
    for result in receipt["tests"]:
        print(f"{result['target']}: {'PASS' if result['passed'] else 'FAIL'}")
    print("Additive native lifecycle proof only; no legacy RC or release disposition.")
    return 0 if receipt["passed"] else 1


if __name__ == "__main__":
    sys.exit(main())
