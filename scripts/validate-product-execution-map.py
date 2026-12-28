#!/usr/bin/env python3
"""Read-only structural and lease audit for the derived product work map.

The canonical checklist is the only acceptance ledger. This tool checks local
routing consistency and identifies expired leases for explicit reconciliation.
It never changes status, assigns work, contacts GitHub, or proves verification.
Exit 1 means malformed/inconsistent data; 2 means otherwise consistent but
expired leases exist. Exit 0 means structural consistency, not release readiness.
"""

import argparse
from collections import Counter
from datetime import datetime, timezone
import hashlib
import json
from pathlib import Path
import re
from urllib.parse import urlsplit

SCHEMA = "aip.1.0.derived-execution-queue.v1"
EXPECTED_PRIORITIES = {"P0": 73, "P1": 27, "P2": 3}
STATUSES = {
    "BASELINE_REVIEW", "TODO", "IN_PROGRESS", "IMPLEMENTED_UNVERIFIED",
    "VERIFIED_PENDING_REVIEW", "DONE", "BLOCKED_DECISION", "BLOCKED_ENV",
    "STALE", "DEFERRED_APPROVED",
}
ROW = re.compile(r"^\|\s*([A-Z]+-\d+)\s*\|\s*(P[012])\s*\|.*\|\s*([A-Z_]+)\s*\|\s*$")
FULL_SHA = re.compile(r"[0-9a-f]{40}")
DEFAULT_DIR = Path(__file__).resolve().parent.parent / "plan-docs/1.0-product-standard"


def unique_object(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key")
        result[key] = value
    return result


def utc_time(value):
    if not isinstance(value, str):
        raise ValueError("timestamp must be text")
    parsed = datetime.fromisoformat(value.replace("Z", "+00:00"))
    if parsed.utcoffset() is None or parsed.utcoffset().total_seconds() != 0:
        raise ValueError("timestamp must be UTC")
    return parsed


def full_sha(value):
    return isinstance(value, str) and FULL_SHA.fullmatch(value) is not None


def local_ref_exists(directory, ref):
    if not isinstance(ref, str) or not ref:
        return False
    if ref.startswith("https://"):
        # A pointer only; remote existence/provenance is deliberately unverified.
        parsed = urlsplit(ref)
        return bool(parsed.hostname) and parsed.username is None and parsed.password is None
    if Path(ref).is_absolute():
        return False
    target = (directory / ref).resolve()
    return target.is_relative_to(directory) and target.is_file()


def audit(directory, now):
    directory = Path(directory).resolve()
    checklist = (directory / "04-IMPLEMENTATION-CHECKLIST.md").read_bytes()
    queue = json.loads((directory / "execution-map.json").read_text(),
                       object_pairs_hook=unique_object)
    errors, canonical = [], {}
    for line in checklist.decode("utf-8").splitlines():
        match = ROW.fullmatch(line)
        if not match:
            continue
        item_id, priority, status = match.groups()
        if item_id in canonical:
            errors.append(f"{item_id}: duplicate canonical row")
        if status not in STATUSES:
            errors.append(f"{item_id}: unknown canonical status")
        canonical[item_id] = priority, status
    if Counter(priority for priority, _ in canonical.values()) != EXPECTED_PRIORITIES:
        errors.append("canonical 103-row priority denominator differs")
    if queue.get("schema") != SCHEMA or queue.get("canonical_checklist") != "04-IMPLEMENTATION-CHECKLIST.md":
        errors.append("incorrect schema or canonical checklist path")
    if queue.get("canonical_checklist_sha256") != hashlib.sha256(checklist).hexdigest():
        errors.append("canonical checklist digest mismatch")
    if not full_sha(queue.get("canonical_main")) or queue.get("latest_main_checkpoint") != queue.get("canonical_main"):
        errors.append("main checkpoint pins disagree or are malformed")
    items, packages = queue.get("items"), queue.get("packages")
    if not isinstance(items, dict) or not isinstance(packages, dict):
        raise ValueError("items and packages must be objects")
    if set(items) != set(canonical):
        errors.append("work map and canonical IDs differ")

    package_counts = Counter()
    for package, item_ids in packages.items():
        if not isinstance(item_ids, list) or not all(isinstance(i, str) for i in item_ids):
            errors.append(f"{package}: invalid package membership")
            continue
        for item_id in item_ids:
            package_counts[item_id] += 1
            entry = items.get(item_id)
            if not isinstance(entry, dict) or entry.get("package") != package:
                errors.append(f"{item_id}: package membership mismatch")
    if set(package_counts) != set(canonical) or any(count != 1 for count in package_counts.values()):
        errors.append("package membership must cover each canonical item exactly once")

    valid_dependencies = {}
    active, expired, unleased = [], [], []
    blocked, unleased_unblocked = [], []
    for item_id in sorted(set(items) & set(canonical)):
        entry = items[item_id]
        priority, status = canonical[item_id]
        if not isinstance(entry, dict):
            errors.append(f"{item_id}: invalid item")
            continue
        if entry.get("canonical_row") != item_id or entry.get("priority") != priority:
            errors.append(f"{item_id}: row or priority mismatch")
        next_action = entry.get("next")
        if not isinstance(next_action, str) or not next_action.strip() or not full_sha(entry.get("checkpoint_sha")):
            errors.append(f"{item_id}: missing next action or invalid checkpoint")
        dependencies = entry.get("acceptance_dependencies")
        if not isinstance(dependencies, list) or any(not isinstance(dep, str) or dep not in canonical or dep == item_id for dep in dependencies):
            errors.append(f"{item_id}: invalid acceptance dependency")
        elif len(dependencies) != len(set(dependencies)):
            errors.append(f"{item_id}: duplicate acceptance dependency")
        else:
            valid_dependencies[item_id] = dependencies
        refs = entry.get("evidence_refs")
        if not isinstance(refs, list) or not refs or not all(local_ref_exists(directory, ref) for ref in refs):
            errors.append(f"{item_id}: missing or invalid evidence reference")
        blocker = entry.get("blocker")
        if blocker is not None:
            if not isinstance(blocker, str) or not blocker.strip():
                errors.append(f"{item_id}: invalid blocker")
            blocked.append(item_id)

        lease = entry.get("lease")
        if not isinstance(lease, dict) or set(lease) != {"owner", "heartbeat_utc", "expires_utc"}:
            errors.append(f"{item_id}: invalid lease shape")
            continue
        if all(value is None for value in lease.values()):
            unleased.append(item_id)
            if blocker is None and status not in {"DONE", "DEFERRED_APPROVED"}:
                unleased_unblocked.append(item_id)
            continue
        if not isinstance(lease["owner"], str) or not lease["owner"].strip():
            errors.append(f"{item_id}: lease has no owner")
            continue
        try:
            heartbeat = utc_time(lease["heartbeat_utc"])
            expiry = utc_time(lease["expires_utc"])
            if heartbeat > now or expiry <= heartbeat:
                raise ValueError("invalid lease interval")
        except (TypeError, ValueError):
            errors.append(f"{item_id}: invalid lease interval")
            continue
        if status in {"DONE", "DEFERRED_APPROVED"}:
            errors.append(f"{item_id}: closed canonical item retains lease")
        (expired if expiry <= now else active).append(item_id)

    remaining = {key: set(value) for key, value in valid_dependencies.items()}
    # Topological pruning detects cycles without turning acceptance dependencies
    # into launch eligibility: independent preparatory work may still proceed.
    while remaining:
        roots = {key for key, value in remaining.items() if not value.intersection(remaining)}
        if not roots:
            errors.append("cycle in acceptance dependencies")
            break
        for key in roots:
            del remaining[key]

    return {
        "schema": SCHEMA,
        "consistent": not errors,
        "canonical_count": len(canonical),
        "canonical_status_counts": dict(sorted(Counter(status for _, status in canonical.values()).items())),
        "active_leases": active,
        "expired_leases": expired,
        "unleased_count": len(unleased),
        "recorded_blockers": blocked,
        "unleased_without_recorded_blocker": unleased_unblocked,
        "errors": errors,
        "release_readiness_assessed": False,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--directory", type=Path, default=DEFAULT_DIR)
    parser.add_argument("--now", help="explicit UTC timestamp for reproducible lease audit")
    args = parser.parse_args(argv)
    try:
        now = utc_time(args.now) if args.now else datetime.now(timezone.utc)
        result = audit(args.directory, now)
    except (OSError, UnicodeError, TypeError, ValueError, AttributeError, RuntimeError, RecursionError):
        result = {"schema": SCHEMA, "consistent": False, "errors": ["unreadable or malformed local work map/checklist"], "release_readiness_assessed": False}
    print(json.dumps(result, ensure_ascii=False, sort_keys=True))
    if not result["consistent"]:
        return 1
    return 2 if result["expired_leases"] else 0


if __name__ == "__main__":
    raise SystemExit(main())
