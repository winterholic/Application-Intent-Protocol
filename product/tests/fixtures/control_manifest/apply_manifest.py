"""Independent fixture-only operator reconciliation; never a product feature claim."""
import argparse
import json
import os
import re
import sys
from pathlib import Path
from urllib.parse import urlsplit

SECTION_FIELDS = ["id", "code", "caption", "instructions"]
PARAMETER_FIELDS = ["id", "code", "section", "caption", "kind", "value_json", "constraints_json"]


def json_text(value):
    return json.dumps(value, ensure_ascii=False, sort_keys=True, separators=(",", ":"), allow_nan=False)


def code(value):
    if not isinstance(value, str) or not re.fullmatch(r"[a-z][a-z0-9_]{0,39}", value):
        raise ValueError("invalid manifest code")
    return value


def text(value, maximum):
    if not isinstance(value, str) or not 1 <= len(value) <= maximum or "\0" in value:
        raise ValueError("invalid manifest text")
    return value


def normalize(manifest):
    if not isinstance(manifest, dict) or set(manifest) != {"sections", "parameters"}:
        raise ValueError("manifest must contain sections and parameters")
    sections, parameters = {}, {}
    if not isinstance(manifest["sections"], list) or not isinstance(manifest["parameters"], list):
        raise ValueError("manifest members must be lists")
    for row in manifest["sections"]:
        if not isinstance(row, dict) or set(row) != {"code", "caption", "instructions"}:
            raise ValueError("invalid section fields")
        key = code(row["code"])
        if key in sections:
            raise ValueError("duplicate section")
        sections[key] = {"code": key, "caption": text(row["caption"], 100), "instructions": text(row["instructions"], 300)}
    for row in manifest["parameters"]:
        if not isinstance(row, dict) or set(row) != {"code", "section", "caption", "kind", "value", "constraints"}:
            raise ValueError("invalid parameter fields")
        key = code(row["code"])
        if key in parameters:
            raise ValueError("duplicate parameter")
        group = code(row["section"])
        if group not in sections:
            raise ValueError("unknown section " + group)
        kind, value = row["kind"], row["value"]
        valid = (kind == "NUMBER" and type(value) is int) or (kind == "SWITCH" and type(value) is bool) or (kind == "LABEL" and isinstance(value, str))
        if not valid:
            raise ValueError("value does not match parameter kind")
        constraints = row["constraints"]
        if constraints is not None and not isinstance(constraints, dict):
            raise ValueError("constraints must be object or null")
        parameters[key] = {"code": key, "section": group, "caption": text(row["caption"], 100), "kind": kind,
                           "value_json": text(json_text(value), 1000),
                           "constraints_json": None if constraints is None else text(json_text(constraints), 1000)}
    return sections, parameters


def action(resource, desired, current, replace):
    if current is None:
        return {"create": resource, "values": dict(desired)}
    if not replace:
        return None
    patch = {k: v for k, v in desired.items() if k != "code" and current[k] != v}
    return {"apply": resource + ".revise", "target": {"ids": [current["id"]]}, "values": patch} if patch else None


def section_plan(sections, current, replace=False):
    return [op for key, desired in sections.items() if (op := action("ControlSection", desired, current.get(key), replace))]


def parameter_plan(parameters, resolved, current, replace=False):
    # Resolve all references before issuing a single parameter mutation.
    absent = sorted({row["section"] for row in parameters.values()} - resolved.keys())
    if absent:
        raise ValueError("unresolved section " + ",".join(absent))
    result = []
    for key, data in parameters.items():
        desired = {**data, "section": resolved[data["section"]]["id"]}
        op = action("ControlParameter", desired, current.get(key), replace)
        if op:
            result.append(op)
    return result


def lookup(client, resource, fields, keys):
    rows = {}
    for key in keys:
        found = client.read({"read": resource, "select": fields, "filter": [{"field": "code", "op": "eq", "value": key}], "limit": 1})
        if len(found) > 1 or (found and found[0]["code"] != key):
            raise RuntimeError("ambiguous catalog lookup")
        if found:
            rows[key] = found[0]
    return rows


def execute(client, operations):
    done = 0
    for operation in operations:
        result = client.bundle([operation])
        if result.get("ok") is not True:
            raise RuntimeError("mutation refused: " + str(result.get("code", "UNKNOWN")))
        done += 1
    return done


def reconcile(client, manifest, replace=False):
    sections, parameters = normalize(manifest)
    existing = lookup(client, "ControlSection", SECTION_FIELDS, sections)
    groups_written = execute(client, section_plan(sections, existing, replace))
    resolved = lookup(client, "ControlSection", SECTION_FIELDS, sections)
    if set(resolved) != set(sections):
        raise ValueError("section reconciliation incomplete")
    current = lookup(client, "ControlParameter", PARAMETER_FIELDS, parameters)
    entries_written = execute(client, parameter_plan(parameters, resolved, current, replace))
    return {"sections_written": groups_written, "parameters_written": entries_written}


def unsettled_record(failure):
    return {"ok": False, "code": failure.code, "key": failure.key, "request": failure.request,
            "requestId": failure.request_id, "retry": failure.retry}


def main(argv=None):
    from aip_sdk import connect, WriteUnsettled
    p = argparse.ArgumentParser()
    p.add_argument("--url", required=True)
    p.add_argument("--fingerprint", required=True)
    p.add_argument("--manifest", type=Path, default=Path(__file__).with_name("manifest.json"))
    p.add_argument("--reconcile", action="store_true")
    args = p.parse_args(argv)
    url = urlsplit(args.url)
    if url.scheme != "http" or url.hostname != "127.0.0.1" or not url.port or url.port <= 1024 or url.username or url.password or url.path or url.query or url.fragment:
        raise ValueError("fixture permits explicit high-port loopback HTTP only")
    client = connect(args.url, os.environ["AIP_CONTROL_TEST_TOKEN"], args.fingerprint)
    try:
        outcome = reconcile(client, json.loads(args.manifest.read_text()), args.reconcile)
    except WriteUnsettled as failure:
        # Keep exact SDK key/request for explicit recovery; no guessed retry or next writes.
        print(json.dumps(unsettled_record(failure), sort_keys=True), file=sys.stderr)
        raise SystemExit(1) from failure
    print(json.dumps({"ok": True, **outcome}, sort_keys=True))


if __name__ == "__main__":
    main()
