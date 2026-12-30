#!/usr/bin/env python3
"""Read-only candidate audit for bounded Python worker projections (DX-06).

This is a conservative syntax report, not an authorization, DSL, or compatibility
checker. Explicit caps remain visible; equal projections do not imply that call
contexts, scope, effects, sort semantics, or public contracts are interchangeable.
Only a human-reviewed, behavior-preserving extraction is actionable.
"""

import argparse
import ast
import json
from collections import defaultdict
from pathlib import Path


def _literal(node):
    try:
        return ast.literal_eval(node)
    except (ValueError, TypeError):
        return None


def _name(node):
    if isinstance(node, ast.Name):
        return node.id
    if isinstance(node, ast.Attribute):
        return _name(node.value) + "." + node.attr
    return ""


def _dict(node):
    if not isinstance(node, ast.Dict):
        return {}
    keys = [_literal(key) for key in node.keys]
    if any(not isinstance(key, str) for key in keys) or len(set(keys)) != len(keys):
        return {}
    return dict(zip(keys, node.values))


_NESTED_SCOPE = (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef, ast.Lambda)


def _body_nodes(fn):
    """Do not attribute nested lexical bodies or function defaults to their containing worker."""
    pending = list(reversed(fn.body))
    while pending:
        node = pending.pop()
        if isinstance(node, _NESTED_SCOPE):
            continue
        yield node
        pending.extend(reversed(list(ast.iter_child_nodes(node))))


def _context_escapes(fn, nodes):
    """Known direct call shapes only. Any other ctx use is candidate-unsafe.

    This is not call-graph resolution. In particular, a helper named _read_all
    may still have a hidden implementation; its recognition is a syntax label.
    """
    parents = {child: parent for parent in nodes for child in ast.iter_child_nodes(parent)}
    for node in nodes:
        if not isinstance(node, ast.Name) or node.id != "ctx":
            continue
        if not isinstance(node.ctx, ast.Load):
            return True
        outer = node
        while isinstance(parents.get(outer), ast.Attribute):
            outer = parents[outer]
        parent = parents.get(outer)
        if isinstance(parent, ast.Call):
            if parent.func is outer and _name(outer) in ("ctx.data.read", "ctx.reject"):
                continue
            if outer is node and parent.args and parent.args[0] is node and _name(parent.func).split(".")[-1] == "_read_all":
                continue
        return True
    # Nested helpers closing over ctx may be invoked indirectly. Refuse a
    # candidate in the parent instead of pretending its effect scope is known.
    for nested in ast.walk(fn):
        if nested is not fn and isinstance(nested, _NESTED_SCOPE):
            if any(isinstance(n, ast.Name) and n.id == "ctx" for n in ast.walk(nested)):
                return True
    return False


def scan_source(path, source):
    tree = ast.parse(source, filename=path)
    candidates, excluded = [], []
    # Only top-level async worker helpers. Nested functions and indirect dynamic
    # calls are outside this deliberately bounded analysis.
    for fn in tree.body:
        if not isinstance(fn, ast.AsyncFunctionDef):
            continue
        nodes = list(_body_nodes(fn))
        calls = [node for node in nodes if isinstance(node, ast.Call)]
        # Never recommend a projection extraction from mixed-effect code. The
        # retained labels are names only (no input/payload/secret values).
        operations = sorted({name for call in calls if (name := _name(call.func)).startswith("ctx.")})
        effects = [name for name in operations if name not in ("ctx.data.read", "ctx.reject")]
        if effects:
            excluded.append({"path": path, "function": fn.name, "operations": effects,
                             "reason": "mixed-or-unknown-context-effects"})
            continue
        found = []
        for call in calls:
            if _name(call.func).split(".")[-1] != "_read_all" or len(call.args) != 2:
                continue
            if _name(call.args[0]) != "ctx":
                continue
            keywords = {kw.arg: kw.value for kw in call.keywords}
            if len(keywords) != len(call.keywords) or set(keywords) != {"cap", "cursor"}:
                continue
            query = _dict(call.args[1])
            if set(query) != {"read", "select", "sort"}:
                continue
            read = _literal(query["read"])
            fields = _literal(query["select"])
            if (not isinstance(read, str) or not isinstance(fields, list) or not fields
                    or not all(isinstance(field, str) for field in fields)
                    or len(fields) != len(set(fields)) or _literal(keywords["cursor"]) is not True):
                continue
            cap = keywords["cap"]
            # A positive constant or explicit symbolic cap (not an opaque
            # computed expression) is required.
            if isinstance(cap, ast.Constant):
                if type(cap.value) is not int or cap.value <= 0:
                    continue
            elif not isinstance(cap, ast.Name):
                continue
            sort = query["sort"]
            # Report the expression rather than presuming identical symbolic
            # names from different modules resolve to identical values.
            found.append({"path": path, "function": fn.name, "line": call.lineno,
                               "read": read, "fields": fields,
                               "cursor": True, "sortExpression": ast.unparse(sort),
                               "capExpression": ast.unparse(cap),
                               "kind": "candidate-only"})
        if found and _context_escapes(fn, nodes):
            excluded.append({"path": path, "function": fn.name, "operations": [],
                             "reason": "unresolved-context-use"})
        else:
            candidates.extend(found)
    return candidates, excluded


def audit(sources):
    candidates, excluded = [], []
    for path, source in sources:
        found, skipped = scan_source(path, source)
        candidates.extend(found)
        excluded.extend(skipped)
    grouped = defaultdict(list)
    for row in candidates:
        # This deliberately groups only structural read/select/cursor shape,
        # never treating distinct caps or sort expressions as equivalent.
        grouped[(row["read"], tuple(row["fields"]))].append(row)
    groups = [{"read": read, "fields": list(fields), "occurrences": rows}
              for (read, fields), rows in sorted(grouped.items()) if len(rows) >= 2]
    return {"candidateCalls": len(candidates), "repeatedProjectionGroups": groups,
            "excludedContextEffects": excluded,
            "note": "Syntax-only candidate groups, not safe replacements or product support."}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("files", nargs="+", type=Path)
    args = parser.parse_args()
    report = audit((str(path), path.read_text(encoding="utf-8")) for path in args.files)
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
