#!/usr/bin/env python3
"""Validate the structure of a local, independently collected purification receipt.

Usage: python3 scripts/validate-purification-receipt.py --sha FULL_SHA --receipt receipt.json [--outputs DIR]

A receipt has schema "aip-purification-receipt/1", candidate_sha and stages.
Each required wrapper job has one record with id, git_sha, status "completed",
exit_code 0 and output_sha256 (64 lowercase hexadecimal digits).

By default this is a shape-only check. With --outputs, compare the recorded
SHA-256 digests against retained local files named <stage-id>.log, one per
required wrapper job. Only regular files are accepted; symbolic links and
other file types are refused. Neither mode executes stages, fetches CI results,
authenticates provenance, or confers RC/gate equivalence. Only use results from
independently verified sources. Matching bytes do not prove the claims are true.
"""

import argparse
import hashlib
import json
import os
import re
import stat
from pathlib import Path

SCHEMA = "aip-purification-receipt/1"
MAX_RECEIPT_BYTES = 64 * 1024
# These are top-level jobs in purification-candidate-proof.yml, not old RC gates.
REQUIRED_STAGES = (
    "relational",
    "sequence",
    "browser",
    "managed",
    "mysql-cache",
    "independent-product",
)
RECEIPT_KEYS = {"schema", "candidate_sha", "stages"}
STAGE_KEYS = {"id", "git_sha", "status", "exit_code", "output_sha256"}


def _full_sha(value):
    return type(value) is str and re.fullmatch(r"(?:[0-9a-f]{40}|[0-9a-f]{64})", value) is not None


def _output_hash(value):
    return type(value) is str and re.fullmatch(r"[0-9a-f]{64}", value) is not None


def _unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("receipt contains a duplicate JSON key")
        result[key] = value
    return result


def _reject_constant(_value):
    raise ValueError("receipt is not finite JSON")


def read_receipt(path):
    with Path(path).open("rb") as source:
        payload = source.read(MAX_RECEIPT_BYTES + 1)
    if len(payload) > MAX_RECEIPT_BYTES:
        raise ValueError("receipt exceeds size limit")
    return json.loads(payload.decode("utf-8"), object_pairs_hook=_unique_object, parse_constant=_reject_constant)


def validate_receipt(receipt, expected_sha):
    """Return consistency errors; no execution/provenance verdict is implied."""
    errors = []
    if not _full_sha(expected_sha):
        errors.append("expected SHA must be a full lowercase commit SHA")
    if type(receipt) is not dict or set(receipt) != RECEIPT_KEYS:
        return errors + ["receipt keys must match the versioned schema"]
    if receipt["schema"] != SCHEMA:
        errors.append("unsupported receipt schema")
    if not _full_sha(receipt["candidate_sha"]) or receipt["candidate_sha"] != expected_sha:
        errors.append("receipt candidate SHA differs from expected full SHA")
    stages = receipt["stages"]
    if type(stages) is not list:
        return errors + ["stages must be a list"]
    seen = set()
    for index, stage in enumerate(stages):
        if type(stage) is not dict or set(stage) != STAGE_KEYS:
            errors.append(f"stage at index {index} has incorrect keys")
            continue
        stage_id = stage["id"]
        if type(stage_id) is not str or stage_id not in REQUIRED_STAGES:
            errors.append(f"stage at index {index} is not a known wrapper job")
            continue
        if stage_id in seen:
            errors.append(f"duplicate stage: {stage_id}")
        seen.add(stage_id)
        if not _full_sha(stage["git_sha"]) or stage["git_sha"] != expected_sha:
            errors.append(f"{stage_id}: stage SHA differs from expected full SHA")
        if stage["status"] != "completed":
            errors.append(f"{stage_id}: stage is not completed")
        if type(stage["exit_code"]) is not int or stage["exit_code"] != 0:
            errors.append(f"{stage_id}: stage exit code is not integer zero")
        if not _output_hash(stage["output_sha256"]):
            errors.append(f"{stage_id}: malformed output SHA-256")
    for stage_id in REQUIRED_STAGES:
        if stage_id not in seen:
            errors.append(f"missing stage: {stage_id}")
    return errors


def _regular_output_digest(path):
    """Hash one regular retained file, refusing links and non-file artifacts."""
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode):
        raise OSError("retained output is not a regular file")
    # On supporting systems, refuse symbolic links at open and avoid waiting on
    # a FIFO if the file changed after lstat. Verify identity before reading;
    # portable fallbacks still reject different or non-regular opened files.
    flags = os.O_RDONLY | getattr(os, "O_BINARY", 0)
    flags |= getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    descriptor = os.open(path, flags)
    try:
        opened = os.fstat(descriptor)
        if not stat.S_ISREG(opened.st_mode) or not os.path.samestat(metadata, opened):
            raise OSError("retained output changed while opening")
        digest = hashlib.sha256()
        with os.fdopen(descriptor, "rb", closefd=False) as source:
            for chunk in iter(lambda: source.read(64 * 1024), b""):
                digest.update(chunk)
        return digest.hexdigest()
    finally:
        os.close(descriptor)


def verify_outputs(receipt, directory):
    """Compare retained bytes after receipt shape validation; no provenance verdict."""
    errors = []
    digests = {stage["id"]: stage["output_sha256"] for stage in receipt["stages"]}
    directory = Path(directory)
    for stage_id in REQUIRED_STAGES:
        try:
            digest = _regular_output_digest(directory / f"{stage_id}.log")
        except OSError:
            errors.append(f"{stage_id}: retained output is missing or unreadable")
            continue
        if digest != digests[stage_id]:
            errors.append(f"{stage_id}: retained output SHA-256 differs from receipt")
    return errors


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--sha", required=True, help="independently known exact candidate commit SHA")
    parser.add_argument("--receipt", required=True, help="local JSON receipt")
    parser.add_argument("--outputs", help="directory of retained <stage-id>.log files to verify against the receipt")
    args = parser.parse_args(argv)
    try:
        receipt = read_receipt(args.receipt)
    except (OSError, UnicodeError, ValueError, RecursionError):
        # Do not echo receipt strings, paths, or arbitrary parser diagnostics.
        errors = ["receipt is unreadable or is not bounded unique-key UTF-8 JSON"]
    else:
        errors = validate_receipt(receipt, args.sha)
    if args.outputs is not None and not errors:
        errors = verify_outputs(receipt, args.outputs)
    result = {"schema": SCHEMA, "consistent": not errors, "required_stages": len(REQUIRED_STAGES), "errors": errors}
    if args.outputs is not None:
        result["outputs_verified"] = not errors
    print(json.dumps(result))
    return 1 if errors else 0


if __name__ == "__main__":
    raise SystemExit(main())
