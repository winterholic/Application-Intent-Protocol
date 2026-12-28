"""Independent preregistration and accounting, not a product test runner.

Python 3.9+; stdlib only. Every report is tied to an externally pinned plan digest.
An approval reference is metadata; this module never grants release approval.
"""
import argparse
import hashlib
import json
import math
from collections import Counter, defaultdict
from pathlib import Path, PurePosixPath
from statistics import median

MODES = ("native", "integration")
PHASES = ("initial", "change1", "change2")
STATUSES = ("PASS", "FAIL", "TIMEOUT", "SKIP", "NOT_RUN")
DIRECT = ("declaration", "configuration", "application", "extension", "gateway",
          "migration", "operations")
OTHER = ("generated", "vendor", "lockfile", "test")
CATEGORIES = DIRECT + OTHER
METRICS = ("first_run_seconds", "acceptance_seconds", "input_tokens",
           "output_tokens", "repair_iterations", "change1_seconds",
           "change2_seconds", "change1_input_tokens", "change1_output_tokens",
           "change2_input_tokens", "change2_output_tokens", "change1_diff_lines",
           "change2_diff_lines", "external_apps", "infrastructure_services",
           "documentation_failures")
COUNT_METRICS = frozenset(name for name in METRICS if not name.endswith("_seconds"))


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique(items, label):
    require(all(isinstance(item, str) and item.strip() for item in items),
            f"{label}: expected nonempty strings")
    require(len(items) == len(set(items)), f"{label}: duplicate")
    return items


def canonical_digest(value):
    return hashlib.sha256(json.dumps(
        value, sort_keys=True, separators=(",", ":"), ensure_ascii=False,
        allow_nan=False).encode("utf-8")).hexdigest()


def read_json(path):
    def strict(pairs):
        out = {}
        for key, value in pairs:
            require(key not in out, f"duplicate JSON key: {key}")
            out[key] = value
        return out
    def reject_constant(value):
        raise ValueError(f"invalid JSON numeric constant: {value}")
    return json.loads(Path(path).read_text(encoding="utf-8"),
                      object_pairs_hook=strict, parse_constant=reject_constant)


def valid_sha(value, length=64):
    return isinstance(value, str) and len(value) == length and all(
        c in "0123456789abcdef" for c in value)


def validate_registry(registry):
    require(registry["schema_version"] == 1, "registry version")
    domains = registry["domains"]
    require([d["id"] for d in domains] == [f"S{i:02}" for i in range(1, 11)],
            "registry must contain the ten canonical domain IDs in order")
    ids = []
    for domain in domains:
        require(bool(domain["setting"].strip()), "domain setting missing")
        require(set(domain["phases"]) == set(PHASES), "all three phases required")
        for phase, spec in domain["phases"].items():
            require(bool(spec["requirement"].strip()), f"{domain['id']}/{phase}: missing requirement")
            require(set(spec["assertions"]) == set(MODES), "both mode assertions required")
            for mode in MODES:
                assertions = spec["assertions"][mode]
                require(bool(assertions), "empty assertion denominator")
                for entry in assertions:
                    require(entry["id"].startswith(f"{domain['id']}.{phase}.{mode}."),
                            "assertion id not scoped to exact cell")
                    require(bool(entry["observable"].strip()), "observable missing")
                    require(type(entry["ordinary"]) is bool, "ordinary classification required")
                    ids.append(entry["id"])
    unique(ids, "registry assertion IDs")
    return domains


def nonempty_text(value):
    return isinstance(value, str) and bool(value.strip())


def validate_versions(plan, frameworks, models):
    """Require exact identities in advance, not after the winning run."""
    real = plan["purpose"] != "synthetic"
    specs = plan["framework_specs"]
    require(set(specs) == set(frameworks), "framework version registry mismatch")
    for spec in specs.values():
        require(set(spec) == {"role", "product", "version", "lock_sha256"}, "framework identity fields")
        require(spec["role"] in ("candidate", "baseline"), "invalid comparator role")
        require(nonempty_text(spec["product"]) and nonempty_text(spec["version"]), "framework product/version required")
        require(valid_sha(spec["lock_sha256"]) if real else spec["lock_sha256"] is None,
                "framework lock digest required for real attempts, absent in synthetic sample")
    if plan["purpose"] == "main_experiment":
        require(len(frameworks) >= 2, "main experiment requires at least two frameworks")
        roles = Counter(spec["role"] for spec in specs.values())
        require(roles["candidate"] == 1 and roles["baseline"] >= 1,
                "main experiment requires exactly one candidate and at least one baseline")
        require(len({spec["product"].casefold() for spec in specs.values()}) == len(frameworks),
                "comparator products must be distinct")
    model_specs = plan["model_specs"]
    require(set(model_specs) == set(models), "model version registry mismatch")
    for spec in model_specs.values():
        require(set(spec) == {"model_id", "version", "configuration_sha256"}, "model identity fields")
        require(nonempty_text(spec["model_id"]) and nonempty_text(spec["version"]), "model id/version required")
        require(valid_sha(spec["configuration_sha256"]) if real else spec["configuration_sha256"] is None,
                "model configuration digest required for real attempts, absent in synthetic sample")
    if plan["purpose"] == "main_experiment":
        require(len({spec["model_id"] for spec in model_specs.values()}) == len(models),
                "model families must identify independent models")
    providers = plan["provider_profiles"]
    require(bool(providers), "provider profiles required, use explicit none when not needed")
    for name, spec in providers.items():
        require(nonempty_text(name), "invalid provider profile name")
        require(set(spec) == {"kind", "provider", "version", "configuration_sha256"}, "provider identity fields")
        require(spec["kind"] in ("none", "deterministic_fixture", "actual"), "invalid provider kind")
        if spec["kind"] == "none":
            require(all(spec[k] is None for k in ("provider", "version", "configuration_sha256")),
                    "provider none cannot carry a version")
        else:
            require(nonempty_text(spec["provider"]) and nonempty_text(spec["version"]), "provider id/version required")
            require(valid_sha(spec["configuration_sha256"]) if real else spec["configuration_sha256"] is None,
                    "provider configuration digest required for real attempts, absent in synthetic sample")
            require(real or spec["kind"] != "actual", "synthetic sample cannot claim actual provider")
    return providers


def planned_identity(plan, slot):
    domain, mode, framework, model, _ = slot.split("/")
    profile = next(cell["provider_profile"] for cell in plan["selected_cells"]
                   if (cell["domain"], cell["mode"]) == (domain, mode))
    return {"framework": plan["framework_specs"][framework],
            "model": plan["model_specs"][model],
            "provider": plan["provider_profiles"][profile]}


def validate_plan(plan, registry):
    validate_registry(registry)
    require(plan["schema_version"] == 1, "plan version")
    require(plan["registry_sha256"] == canonical_digest(registry), "registry digest mismatch")
    require(plan["purpose"] in ("synthetic", "pilot", "main_experiment"), "invalid plan purpose")
    require(plan["decision_state"] in ("PROPOSED", "APPROVED"), "invalid decision state")
    if plan["decision_state"] == "APPROVED":
        require(isinstance(plan.get("approval_reference"), str) and plan["approval_reference"].strip(),
                "approval reference missing")
    else:
        require(plan.get("approval_reference") is None, "proposal cannot claim approval")
    require(plan["purpose"] != "main_experiment" or plan["decision_state"] == "APPROVED",
            "main experiment needs an approved preregistration")
    require(plan["purpose"] != "synthetic" or plan["decision_state"] == "PROPOSED",
            "synthetic dataset cannot claim approval")
    require(set(plan["goals"]) == {"direct_loc_reduction", "token_reduction",
            "initial_time_reduction", "change_effort_reduction", "ordinary_ux0_3",
            "required_assertions"}, "goal fields differ from standard")
    for value in plan["goals"].values():
        require(type(value) in (int, float) and math.isfinite(value) and 0 <= value <= 1,
                "goal outside [0,1]")
    require(plan["goals"]["required_assertions"] == 1, "required assertions cannot be relaxed")
    for key in ("environment", "tool_access", "time_budget", "token_budget",
                "dependency_policy", "change_primary_metric", "performance_tolerance",
                "hidden_holdout_commitment", "failure_policy"):
        require(isinstance(plan[key], str) and plan[key].strip(), f"missing fixed condition {key}")
    require(plan["failure_policy"] == "all_registered_slots_and_assertions", "failure policy cannot drop slots")
    if plan["purpose"] == "main_experiment":
        require(valid_sha(plan["hidden_holdout_commitment"]), "actual hidden holdout content digest required")
    frameworks = unique(plan["frameworks"], "frameworks")
    require(bool(frameworks) and all("/" not in name for name in frameworks), "empty or invalid framework denominator")
    models = unique(plan["model_families"], "model families")
    require(bool(models) and all("/" not in name for name in models), "empty or invalid model family denominator")
    require(plan["purpose"] != "main_experiment" or len(models) >= 2,
            "main experiment requires two model families")
    providers = validate_versions(plan, frameworks, models)
    repetitions = plan["repetitions"]
    require(type(repetitions) is int and 1 <= repetitions <= 100, "invalid repetitions")
    require(plan["purpose"] != "main_experiment" or repetitions >= 3,
            "main experiment requires at least three repetitions per selected cell")
    selected = plan["selected_cells"]
    require(bool(selected), "empty cell denominator")
    selected_keys = [(x["domain"], x["mode"]) for x in selected]
    require(len(selected_keys) == len(set(selected_keys)), "duplicate selected cell")
    require(all(cell.get("provider_profile") in providers for cell in selected),
            "selected cell must declare a registered provider profile")
    domain_map = {d["id"]: d for d in registry["domains"]}
    slots = {}
    for domain, mode in selected_keys:
        require(domain in domain_map and mode in MODES, "unknown cell")
        assertions = {
            item["id"]: item for phase in PHASES
            for item in domain_map[domain]["phases"][phase]["assertions"][mode]
        }
        require(bool(assertions), "empty slot assertions")
        for framework in frameworks:
            for model in models:
                for trial in range(1, repetitions + 1):
                    slot = "/".join((domain, mode, framework, model, str(trial)))
                    require(slot not in slots, "duplicate slot")
                    slots[slot] = assertions
    require(set(plan["attempt_ids"]) == set(slots), "preregistered attempt identities must exactly match slots")
    unique(list(plan["attempt_ids"].values()), "preregistered attempt identities")
    return slots


def safe_relative(path):
    require(isinstance(path, str) and path and "\\" not in path, "invalid relative file path")
    pure = PurePosixPath(path)
    require(not pure.is_absolute() and ".." not in pure.parts and pure.as_posix() == path,
            f"invalid relative file path: {path}")
    return pure


def inventory(root, classifications):
    """Enumerate all files relative to a disposable application root.

    No implicit ignore patterns except the root .git metadata directory. Review
    classifications and snapshot source externally; the scanner detects omission,
    not dishonesty about authorship. Binary direct files are rejected.
    """
    root = Path(root).resolve(strict=True)
    require(root.is_dir(), "inventory root must be a directory")
    for path, category in classifications.items():
        safe_relative(path)
        require(category in CATEGORIES, f"unknown category: {category}")
    found = {}
    for path in sorted(root.rglob("*")):
        relative = path.relative_to(root)
        if relative.parts[0] == ".git":
            continue
        require(not path.is_symlink(), f"symlink not accepted: {relative}")
        if path.is_dir():
            continue
        require(path.is_file(), f"nonregular file: {relative}")
        found[relative.as_posix()] = path
    require(set(found) == set(classifications),
            f"inventory mismatch: unclassified={sorted(set(found)-set(classifications))}; missing={sorted(set(classifications)-set(found))}")
    entries = []
    for path, file in found.items():
        value = file.read_bytes()
        category = classifications[path]
        try:
            text = value.decode("utf-8")
            require("\x00" not in text, f"binary UTF-8 file: {path}")
            loc = sum(bool(line.strip()) for line in text.splitlines())
            reason = None
        except (UnicodeError, ValueError):
            require(category not in DIRECT, f"unmeasurable direct file: {path}")
            loc, reason = None, "non_text"
        entries.append({"path": path, "category": category, "sha256": hashlib.sha256(value).hexdigest(),
                        "bytes": len(value), "nonblank_loc": loc, "loc_na_reason": reason})
    return {"entries": entries, "inventory_sha256": canonical_digest(entries)}


def account(receipt):
    entries = receipt["entries"]
    require(receipt["inventory_sha256"] == canonical_digest(entries), "inventory receipt digest mismatch")
    unique([e["path"] for e in entries], "inventory paths")
    totals = {category: {"files": 0, "loc": 0, "bytes": 0, "unmeasured_files": 0} for category in CATEGORIES}
    for entry in entries:
        safe_relative(entry["path"])
        category = entry["category"]
        require(category in CATEGORIES, f"unknown category: {category}")
        require(valid_sha(entry["sha256"]), "file digest required")
        require(type(entry["bytes"]) is int and entry["bytes"] >= 0, "invalid byte count")
        loc = entry["nonblank_loc"]
        require(loc is None or type(loc) is int and loc >= 0, "invalid LOC")
        require((loc is None) == bool(entry["loc_na_reason"]), "LOC N/A requires reason")
        require(loc is not None or category not in DIRECT, "direct LOC cannot be N/A")
        totals[category]["files"] += 1
        totals[category]["bytes"] += entry["bytes"]
        totals[category]["loc"] += loc or 0
        totals[category]["unmeasured_files"] += int(loc is None)
    return {"direct_loc": sum(totals[c]["loc"] for c in DIRECT), "categories": totals}


def rate(numerator, denominator):
    require(type(numerator) is int and type(denominator) is int and 0 <= numerator <= denominator,
            "invalid rate counts")
    return {"numerator": numerator, "denominator": denominator,
            "value": numerator / denominator if denominator else None}


def reduction(candidate, baseline):
    if candidate is None or baseline is None or baseline == 0:
        return None
    require(candidate >= 0 and baseline > 0, "invalid reduction input")
    return 1 - candidate / baseline


def distribution(values, expected):
    require(len(values) <= expected, "too many measured values")
    return {"measured": len(values), "expected": expected,
            "missing": expected - len(values),
            "median": median(values) if values else None,
            "min": min(values) if values else None,
            "max": max(values) if values else None}


def validate_observation(value, metric):
    require(set(value) == {"value", "na_reason"}, f"{metric}: value and reason required")
    number = value["value"]
    if number is None:
        require(isinstance(value["na_reason"], str) and value["na_reason"].strip(),
                f"{metric}: N/A requires reason")
    else:
        require(type(number) in (int, float) and math.isfinite(number) and number >= 0,
                f"{metric}: invalid measurement")
        require(value["na_reason"] is None, f"{metric}: measured value cannot carry N/A")
        if metric in COUNT_METRICS:
            require(type(number) is int, f"{metric}: count must be an integer")
    return number


def report(plan, registry, observations, pinned_plan_sha256):
    digest = canonical_digest(plan)
    require(valid_sha(pinned_plan_sha256) and pinned_plan_sha256 == digest, "external plan pin mismatch")
    slots = validate_plan(plan, registry)
    require(observations["plan_sha256"] == digest, "observations refer to another plan")
    rows = observations["attempts"]
    unique([row["slot"] for row in rows], "observation slots")
    require(all(row["slot"] in slots for row in rows), "unregistered observation slot")
    require(all(row.get("attempt_id") == plan["attempt_ids"][row["slot"]] for row in rows),
            "observation attempt identity differs from preregistration")
    actual = {row["slot"]: row for row in rows}
    summaries = defaultdict(list)
    outcomes = []
    for slot, assertions in slots.items():
        row = actual.get(slot)
        observed = row["assertions"] if row else {}
        require(set(observed) <= set(assertions), f"{slot}: unknown assertion")
        statuses = Counter()
        recorded_assertions = {}
        ux_pass = 0
        ordinary_count = sum(item["ordinary"] for item in assertions.values())
        for aid, assertion in assertions.items():
            result = observed.get(aid, {"status": "NOT_RUN", "reason": "missing assertion"})
            status = result["status"]
            require(status in STATUSES, f"{aid}: invalid status")
            if status == "PASS":
                require(isinstance(result.get("evidence"), str) and result["evidence"].strip(),
                        f"{aid}: passing assertion missing evidence")
                require(type(result.get("ux")) is int and 0 <= result["ux"] <= 5, f"{aid}: UX classification missing")
                ux_pass += int(assertion["ordinary"] and result["ux"] <= 3)
            else:
                require(bool(result.get("reason")), f"{aid}: unsuccessful assertion missing reason")
            statuses[status] += 1
            recorded_assertions[aid] = result
        status = row["status"] if row else "NOT_RUN"
        require(status in STATUSES, f"{slot}: invalid attempt status")
        if status == "PASS":
            require(statuses["PASS"] == len(assertions), f"{slot}: PASS with missing or failed assertions")
        else:
            require(not row or bool(row.get("reason")), f"{slot}: unsuccessful slot needs reason")
            if status in ("SKIP", "NOT_RUN"):
                require(statuses["PASS"] == 0, f"{slot}: unexecuted attempt cannot have passing assertions")
        identity = planned_identity(plan, slot)
        observed_identity = row.get("observed_identity") if row else None
        identity_na_reason = row.get("identity_na_reason") if row else "missing attempt"
        if observed_identity is None:
            require(nonempty_text(identity_na_reason), "missing observed identity requires reason")
        else:
            require(identity_na_reason is None, "observed identity cannot carry N/A reason")
            if observed_identity != identity:
                require(status in ("FAIL", "TIMEOUT") and statuses["PASS"] == 0,
                        "observed framework/model/provider differs from preregistration")
        if row and plan["purpose"] != "synthetic":
            require(nonempty_text(row.get("run_receipt")) or status == "NOT_RUN", "attempt evidence required")
            if statuses["PASS"] or status == "PASS":
                require(observed_identity == identity, "passing observations require measured registered identities")
                require(valid_sha(row.get("source_sha"), 40) or valid_sha(row.get("source_sha")), "exact source revision required")
                require(nonempty_text(row.get("product_installation")), "installation receipt required")
        metrics = {}
        accounting = None
        if row:
            require(set(row["metrics"]) == set(METRICS), "metric set must be complete (use N/A with reason)")
            metrics = {name: validate_observation(row["metrics"][name], name) for name in METRICS}
            if row["inventory"] is None:
                require(bool(row.get("inventory_na_reason")), "inventory N/A requires reason")
                loc = None
            else:
                require(row.get("inventory_na_reason") is None, "measured inventory has N/A reason")
                accounting = account(row["inventory"])
                loc = accounting["direct_loc"]
        else:
            metrics = {name: None for name in METRICS}
            loc = None
        result = {"slot": slot, "attempt_id": plan["attempt_ids"][slot],
                  "planned_identity": identity, "observed_identity": observed_identity,
                  "identity_matches_plan": observed_identity == identity if observed_identity is not None else None,
                  "identity_na_reason": identity_na_reason,
                  "source_sha": row.get("source_sha") if row else None,
                  "product_installation": row.get("product_installation") if row else None,
                  "run_receipt": row.get("run_receipt") if row else None,
                  "inventory_sha256": row["inventory"]["inventory_sha256"] if row and row["inventory"] is not None else None,
                  "inventory_na_reason": row.get("inventory_na_reason") if row else "missing attempt",
                  "status": status, "assertions": dict(statuses),
                  "assertion_denominator": len(assertions), "ordinary_ux0_3": rate(ux_pass, ordinary_count),
                  "direct_loc": loc, "accounting": accounting, "metrics": metrics,
                  "metric_na_reasons": {
                      name: row["metrics"][name]["na_reason"] if row else "missing attempt"
                      for name in METRICS if metrics[name] is None
                  },
                  "assertion_results": recorded_assertions,
                  "reason": row.get("reason") if row else "missing attempt"}
        outcomes.append(result)
        summaries[slot.rsplit("/", 1)[0]].append(result)
    cells = {}
    for cell, results in sorted(summaries.items()):
        n = len(results)
        counts = Counter(r["status"] for r in results)
        total = sum(r["assertion_denominator"] for r in results)
        passes = sum(r["assertions"].get("PASS", 0) for r in results)
        ux = sum(r["ordinary_ux0_3"]["numerator"] for r in results)
        ux_total = sum(r["ordinary_ux0_3"]["denominator"] for r in results)
        cells[cell] = {"attempts": n, "statuses": {s: counts[s] for s in STATUSES},
                       "attempt_success": rate(counts["PASS"], n),
                       "required_assertions": rate(passes, total),
                       "ordinary_ux0_3": rate(ux, ux_total),
                       "direct_loc": distribution([r["direct_loc"] for r in results if r["direct_loc"] is not None], n),
                       "metrics": {metric: distribution([r["metrics"][metric] for r in results
                                                        if r["metrics"][metric] is not None], n)
                                   for metric in METRICS}}
    return {"schema_version": 1, "plan_sha256": digest, "purpose": plan["purpose"],
            "decision_state": plan["decision_state"], "approval_reference": plan["approval_reference"],
            "goals": plan["goals"],
            "expected_slots": len(slots), "received_slots": len(rows),
            "gate_G6": "UNVERIFIED", "cells": cells, "slot_results": outcomes}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("digest")
    p.add_argument("json")
    p = sub.add_parser("inventory")
    p.add_argument("root")
    p.add_argument("classifications")
    p = sub.add_parser("report")
    p.add_argument("registry")
    p.add_argument("plan")
    p.add_argument("observations")
    p.add_argument("--plan-sha256", required=True)
    args = parser.parse_args()
    if args.command == "digest":
        print(canonical_digest(read_json(args.json)))
    else:
        if args.command == "inventory":
            result = inventory(args.root, read_json(args.classifications))
        else:
            result = report(read_json(args.plan), read_json(args.registry),
                            read_json(args.observations), args.plan_sha256)
        print(json.dumps(result, ensure_ascii=False, indent=2, allow_nan=False))


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError) as error:
        raise SystemExit(f"benchmark kit rejected input: {error}")
