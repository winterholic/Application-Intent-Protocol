#!/usr/bin/env python3
"""Read-only operator advisory for an exact AIP service diff and optional migrate plan.

This is not a service response, compatibility-admission rule, migration approval,
or plan authenticity check. Only a narrow structural case is labelled additive.
The supplied local report files must come from reviewed invocations.
"""
import argparse
from collections import Counter
import json
import re
import sys
from pathlib import Path

DIFF_VERSION = "aip-definition-diff/1"
DIGEST = re.compile(r"[0-9a-f]{64}\Z")
MAX_JSON = 8 * 1024 * 1024
PLAN_CLASSES = {"Safe", "Breaking", "Destructive", "SecurityReview", "Blocked", "Unsupported"}
# Restrict the affirmative case to simple ordinary nullable scalar column additions.
# No SQL executes or leaves this operator report. Other valid SQL is unknown.
PLAIN_NULLABLE_ADD = re.compile(r"ALTER TABLE (?P<schema>[a-z_][a-z0-9_]*)\.(?P<table>[a-z_][a-z0-9_]*) ADD COLUMN (?P<column>[a-z_][a-z0-9_]*) (?:bigint|text|boolean)\Z")
SIMPLE_RESOURCE = re.compile(r"[A-Z][a-zA-Z0-9]*\Z")
SIMPLE_FIELD = re.compile(r"[a-z][a-zA-Z0-9]*\Z")

def simple_physical_name(logical, resource=False):
    # Exact sqlgen::snake for this deliberately restricted ASCII domain.
    # Quotes, underscores, non-ASCII, reserved identity/suffix aliases, overlong
    # identifiers and Ref<T> generated _id suffixes are not inferred here.
    if not (SIMPLE_RESOURCE if resource else SIMPLE_FIELD).fullmatch(logical):
        return None
    physical = "".join(("_" if i else "") + c.lower() if "A" <= c <= "Z" else c for i, c in enumerate(logical))
    if len(physical) > 63 or (not resource and (physical == "id" or physical.endswith("_id"))):
        return None
    return physical
CHANGE_KEYS = {"added", "changed", "removed"}
SURFACE = {
    "apply", "create", "compose", "aggregate", "extensions", "read",
    "readDescriptors", "applyInputDescriptors", "createContractDescriptors",
    "composeContractDescriptors", "aggregateContractDescriptors",
    "extensionDescriptors", "writeExtensionDescriptors", "operations",
}
DETAILS = (
    "operationContractDetails", "readContractDetails", "readExposureDetails",
    "applyInputDetails", "createContractDetails", "composeContractDetails",
    "aggregateContractDetails", "extensionContractDetails", "writeExtensionContractDetails",
)
RESOURCE_KEYS = {"sections", "members", "identityChanged", "rowPolicyChanged", "fieldPolicyChanged", "exposureChanged"}

def require(test, message):
    if not test:
        raise ValueError(message)

def obj(value):
    require(isinstance(value, dict), "expected object")
    return value

def bool_field(value, key):
    result = value.get(key)
    require(type(result) is bool, "invalid boolean field")
    return result

def digest(value):
    require(isinstance(value, str) and DIGEST.fullmatch(value) is not None, "invalid digest")
    return value

def names(value):
    require(isinstance(value, list) and all(isinstance(n, str) and n for n in value), "invalid name list")
    require(len(set(value)) == len(value), "duplicate name")
    return set(value)

def changes(value):
    value = obj(value)
    require(set(value) == CHANGE_KEYS, "invalid changed-name map")
    parsed = {k: names(value[k]) for k in CHANGE_KEYS}
    require(not any(parsed[x] & parsed[y] for x in CHANGE_KEYS for y in CHANGE_KEYS if x != y), "overlapping changes")
    return parsed

def empty(value):
    return not any(value.values())

def pair_details(value, compose=False):
    parsed = {}
    for name, detail in obj(value).items():
        d = obj(detail)
        allowed = {"sections", "members"} | ({"createDetails"} if compose else set())
        require(set(d) == allowed, "invalid descriptor details")
        parsed[name] = {
            "sections": changes(d["sections"]),
            "members": {k: changes(v) for k, v in obj(d["members"]).items()},
        }
        if compose:
            parsed[name]["createDetails"] = pair_details(d["createDetails"])
    return parsed

def all_removals(details):
    for value in details.values():
        if value["sections"]["removed"] or any(change["removed"] for change in value["members"].values()):
            return True
        if all_removals(value.get("createDetails", {})):
            return True
    return False

def parse_plan(plan, before, after):
    if plan is None:
        return None
    p = obj(plan)
    require(set(p) == {"ok", "blocked", "changes", "digest", "newDigest", "oldDigest", "requiresReview", "steps"}, "unknown migration plan format")
    require(p["ok"] is True, "migration plan is not successful")
    require(digest(p["oldDigest"]) == before and digest(p["newDigest"]) == after, "diff and migration plan execution digests do not match")
    pd = digest(p["digest"])
    blocks, review = bool_field(p, "blocked"), bool_field(p, "requiresReview")
    def classes(items, step):
        require(isinstance(items, list), "invalid plan entry list")
        out = {}
        for entry in items:
            e = obj(entry)
            expect = {"class", "reason", "sql", "value"} if step else {"class", "reason"}
            require((set(e) == expect or not step and set(e) == expect | {"resource"} and isinstance(e["resource"], str)) and isinstance(e["reason"], str), "invalid plan entry")
            if step:
                require(isinstance(e["sql"], str), "invalid plan step")
            c = e["class"]
            require(isinstance(c, str) and c in PLAN_CLASSES, "unknown migration class")
            out[c] = out.get(c, 0) + 1
        return out
    c, steps = classes(p["changes"], False), classes(p["steps"], True)
    require(blocks == bool({"Blocked", "Unsupported"} & set(c)), "inconsistent blocked plan")
    require(review == bool({"Breaking", "SecurityReview", "Destructive"} & set(c)), "inconsistent review requirement")
    plain_nullable_adds = sum(e["class"] == "Safe" and e["value"] is None and PLAIN_NULLABLE_ADD.fullmatch(e["sql"]) is not None for e in p["steps"])
    return {"digest": pd, "blocked": blocks, "requiresReview": review, "changeClasses": c, "stepClasses": steps, "observedPlainNullableAddSteps": plain_nullable_adds}

def report(diff, plan=None):
    d = obj(diff)
    expected = {
        "ok", "reportVersion", "idWire", "executionChanged", "contractChanged", "readOnlyContractChanged",
        "before", "after", "impact", "resources", "resourceDetails", "operations", "publicSurface",
        "otherSections", "compatibilityAssessed", "migrationAssessed", "deploymentChecked", *DETAILS,
    }
    require(set(d) == expected and d["ok"] is True and d["reportVersion"] == DIFF_VERSION, "unsupported definition diff format")
    require(d["idWire"] in ("decimal-string-v13", "safe-number-v13"), "unknown id wire")
    require(all(d[k] is False for k in ("compatibilityAssessed", "migrationAssessed", "deploymentChecked")), "unexpected assessment flags")
    b, a = obj(d["before"]), obj(d["after"])
    required = {"executionDigest", "contractFingerprint", "readOnlyContractFingerprint"}
    require(set(b) == required and set(a) == required, "invalid fingerprint section")
    for k in required:
        digest(b[k]); digest(a[k])
    ec, sc, rc = (bool_field(d, k) for k in ("executionChanged", "contractChanged", "readOnlyContractChanged"))
    require((ec, sc, rc) == (b["executionDigest"] != a["executionDigest"], b["contractFingerprint"] != a["contractFingerprint"], b["readOnlyContractFingerprint"] != a["readOnlyContractFingerprint"]), "inconsistent digest-change flags")
    require(d["impact"] == ("requires-review" if ec or sc or rc else "identical-definition"), "inconsistent diff impact")
    res, ops, other = (changes(d[k]) for k in ("resources", "operations", "otherSections"))
    surf = obj(d["publicSurface"])
    require(set(surf) == SURFACE, "unexpected public surface sections")
    surf = {k: changes(v) for k, v in surf.items()}
    details = {k: pair_details(d[k], k == "composeContractDetails") for k in DETAILS}
    rd = {}
    for resource, raw in obj(d["resourceDetails"]).items():
        r = obj(raw)
        require(set(r) == RESOURCE_KEYS, "invalid resource detail")
        rd[resource] = {
            "sections": changes(r["sections"]),
            "members": {k: changes(v) for k, v in obj(r["members"]).items()},
            **{k: bool_field(r, k) for k in RESOURCE_KEYS - {"sections", "members"}},
        }
    require(set(rd) == res["changed"], "resource change detail mismatch")
    p = parse_plan(plan, b["executionDigest"], a["executionDigest"])
    policy_review = any(r["rowPolicyChanged"] or r["fieldPolicyChanged"] or r["exposureChanged"] for r in rd.values()) or bool(p and "SecurityReview" in p["changeClasses"])
    destructive = bool(p and ({"Breaking", "Destructive"} & (set(p["changeClasses"]) | set(p["stepClasses"]))))
    explicit_removal = bool(res["removed"] or ops["removed"] or any(c["removed"] for c in surf.values()) or any(all_removals(c) for c in details.values()) or any(r["members"].get("fields", {}).get("removed") for r in rd.values()))
    no_changes = not (ec or sc or rc or not empty(res) or not empty(ops) or not empty(other) or any(not empty(c) for c in surf.values()) or any(details.values()) or rd)
    # Only the fully observed nullable-column-add pattern with exact reviewed plan:
    # existing resources, fields additions only, optionally matching read-select additions.
    def isolated_field_additions():
        if not p or p["blocked"] or not ec or res["added"] or res["removed"] or not rd or not empty(ops) or not empty(other):
            return False
        if set(p["changeClasses"]) - {"Safe", "SecurityReview"} or set(p["stepClasses"]) != {"Safe"}:
            return False
        if any(not empty(v) for k, v in surf.items() if k not in {"read", "readDescriptors"}):
            return False
        if any(details[k] for k in DETAILS if k not in {"readContractDetails", "readExposureDetails"}):
            return False
        exposed = set()
        total = 0
        expected_targets = {}
        expected_review_reasons = Counter()
        table_names = set()
        for name, r in rd.items():
            if r["identityChanged"] or r["rowPolicyChanged"] or r["fieldPolicyChanged"] or set(r["members"]) != {"fields"}:
                return False
            f = r["members"]["fields"]
            if not f["added"] or f["removed"] or f["changed"]:
                return False
            table = simple_physical_name(name, resource=True)
            if table is None or table in table_names:
                return False
            table_names.add(table)
            for field in f["added"]:
                col = simple_physical_name(field)
                if col is None or (table, col) in expected_targets:
                    return False
                expected_targets[(table, col)] = f"{name}.{field} 추가"
            total += len(f["added"])
            section = r["sections"]
            if section["added"] or section["removed"] or section["changed"] != ({"fields", "exposeRead"} if r["exposureChanged"] else {"fields"}):
                return False
            if r["exposureChanged"]:
                exposed.add(name)
                read = details["readContractDetails"].get(name)
                exp = details["readExposureDetails"].get(name)
                if not read or not exp:
                    return False
                if read["sections"] != {"added": set(), "changed": {"fields"}, "removed": set()} or set(read["members"]) != {"fields"}:
                    return False
                m = read["members"]["fields"]
                if not m["added"] or not m["added"] <= f["added"] or m["changed"] or m["removed"]:
                    return False
                if exp["sections"] != {"added": set(), "changed": {"select"}, "removed": set()} or exp["members"]:
                    return False
                expected_review_reasons.update(f"{name} read select {field} 추가" for field in m["added"])
        for name in ("read", "readDescriptors"):
            if surf[name] != {"added": set(), "changed": exposed, "removed": set()}:
                return False
        if set(details["readContractDetails"]) != exposed or set(details["readExposureDetails"]) != exposed:
            return False
        if not (p["stepClasses"]["Safe"] == total and p["changeClasses"].get("Safe") == total and p["observedPlainNullableAddSteps"] == total and sc == bool(exposed) and rc == bool(exposed)):
            return False
        # Exact target correspondence, not merely matching step counts.
        # SQL is inspected internally and never emitted. Because the source diff
        # has no deployment schema, require one consistent schema in the plan,
        # and never infer its identity/authenticity or permit a deployment.
        actual_targets = set()
        schemas = set()
        for step in plan["steps"]:
            match = PLAIN_NULLABLE_ADD.fullmatch(step["sql"])
            if not match:
                return False
            schema, table, col = (match[group] for group in ("schema", "table", "column"))
            key = (table, col)
            if len(schema) > 63 or key in actual_targets or expected_targets.get(key) != step["reason"]:
                return False
            actual_targets.add(key)
            schemas.add(schema)
        if actual_targets != set(expected_targets) or len(schemas) != 1:
            return False
        declared_safe = Counter(c["reason"] for c in plan["changes"] if c["class"] == "Safe")
        declared_review = Counter(c["reason"] for c in plan["changes"] if c["class"] == "SecurityReview")
        return declared_safe == Counter(expected_targets.values()) and declared_review == expected_review_reasons
    if no_changes and (p is None or not p["blocked"] and not p["requiresReview"] and not p["changeClasses"] and not p["stepClasses"]):
        impact, reason = "identical", "no-definition-or-observed-plan-change"
    elif explicit_removal or destructive:
        impact, reason = "breaking", "declared-removal-or-breaking-destructive-plan-class"
    elif isolated_field_additions():
        impact, reason = "additive", "bounded-field-addition-pattern-with-matched-safe-ddl-targets"
    else:
        impact, reason = "unknown", "remaining-structure-policy-or-migration-requires-review"
    return {
        "reportVersion": "aip-operator-impact-advisory/1",
        "structuralImpact": impact,
        "classificationReason": reason,
        "executionChanged": ec,
        "sdkFingerprintChanged": sc,
        "readOnlySdkFingerprintChanged": rc,
        "policyReviewIndicated": policy_review,
        "operatorReviewRequired": impact != "identical",
        "migrationPlan": p,
        "compatibilityGranted": False,
        "migrationApproved": False,
        "deploymentChecked": False,
        "inputAuthenticityVerified": False,
        "note": "Structural advisory over supplied reports only; never admits another fingerprint, vouches for a plan, or approves DDL.",
    }

def reject_duplicate(pairs):
    result = {}
    for k, v in pairs:
        require(k not in result, "duplicate JSON key")
        result[k] = v
    return result

def load(path):
    with Path(path).open("rb") as f:
        data = f.read(MAX_JSON + 1)
    require(len(data) <= MAX_JSON, "JSON exceeds 8 MiB")
    return json.loads(data, object_pairs_hook=reject_duplicate, parse_constant=lambda _: (_ for _ in ()).throw(ValueError("invalid JSON constant")))

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--diff", required=True, help="local service diff JSON file")
    parser.add_argument("--plan", help="optional local service migrate plan JSON file; does not apply")
    args = parser.parse_args()
    try:
        print(json.dumps(report(load(args.diff), load(args.plan) if args.plan else None), indent=2, sort_keys=True))
    except (ValueError, OSError, TypeError, KeyError) as e:
        print("impact advisory refused malformed or unmatched evidence", file=sys.stderr)
        return 1
    return 0

if __name__ == "__main__":
    raise SystemExit(main())

