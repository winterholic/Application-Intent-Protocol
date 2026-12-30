"""Independent local verification receipts and expected observations.

These helpers validate explicitly supplied synthetic plans and owned artifact
directories. They do not launch commands, access a network, or discover source.
"""
from dataclasses import dataclass
from hashlib import sha256
import json
from pathlib import Path
import re
from typing import Mapping


_PRIVATE_KEYS = frozenset(("access_token", "refresh_token", "authorization",
                           "cookie", "set-cookie", "password", "password_hash"))
_LABEL = re.compile(r"[A-Za-z0-9_.-]{1,64}")
_UUID = re.compile(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}")
_PRIVATE_ARG = re.compile(r"(?:authorization|password|(?:access|refresh)[_-]token|cookie)(?:[=:]|$)", re.I)


def sensitive_fields(value, path="result"):
    """Report field paths only, preserving established browser check behavior."""
    pending = [(path, value)]
    errors = []
    while pending:
        here, item = pending.pop()
        if isinstance(item, dict):
            for key, child in reversed(tuple(item.items())):
                child_path = f"{here}.{key}"
                if isinstance(key, str) and key.lower() in _PRIVATE_KEYS:
                    pending.append((child_path, _PrivateMarker()))
                else:
                    pending.append((child_path, child))
        elif isinstance(item, list):
            for index in reversed(range(len(item))):
                pending.append((f"{here}[{index}]", item[index]))
        elif isinstance(item, _PrivateMarker):
            errors.append(f"sensitive field {here}")
    return errors


class _PrivateMarker:
    pass


def presence_only(payload: Mapping, field: str) -> dict:
    """The actual credential value is never emitted."""
    return {"present": bool(payload.get(field))}


@dataclass(frozen=True)
class GeneratedParameter:
    route: str
    name: str
    placeholder: str

    def normalize(self, path):
        if not isinstance(path, str):
            return path
        route, sep, query = path.partition("?")
        if route != self.route or not sep:
            return path
        parts = []
        for part in query.split("&"):
            key, equals, value = part.partition("=")
            if equals and key == self.name and _UUID.fullmatch(value):
                part = key + equals + self.placeholder
            parts.append(part)
        return route + sep + "&".join(parts)


def same_json(left, right):
    try:
        return (json.dumps(left, sort_keys=True, allow_nan=False)
                == json.dumps(right, sort_keys=True, allow_nan=False))
    except (ValueError, TypeError):
        return False


def _rows(raw, label, errors):
    if not isinstance(raw, list):
        errors.append(f"{label} rows must be a list")
        return {}
    observed = {}
    for item in raw:
        name = item.get("label") if isinstance(item, dict) else None
        if not isinstance(name, str) or not _LABEL.fullmatch(name):
            errors.append(f"invalid {label} identity")
        elif name in observed:
            errors.append(f"duplicate {label} identity")
        else:
            observed[name] = item
    return observed


def compare_observations(observed, plan, *, generated=()):
    """Compare actual observations with an independently supplied plan."""
    if not isinstance(observed, dict) or not isinstance(plan, dict):
        return ["observation and plan must be objects"]
    if sensitive_fields(observed):
        return ["sensitive field detected"]
    errors = []
    for k in ("source_revision", "runtime", "packages", "expected_count"):
        if k not in plan or not same_json(observed.get(k), plan[k]):
            errors.append(f"{k} mismatch")
    if observed.get("completed") is not True:
        errors.append("completed must be true")
    if (not isinstance(plan.get("scope"), str) or not plan["scope"]
            or observed.get("scope") != plan["scope"] or observed.get("implementation_verified") is not False):
        errors.append("scope cannot exceed the observation plan")
    if observed.get("missing_routes") != []:
        errors.append("missing_routes must be empty")
    if not same_json(observed.get("anomalies"), plan.get("anomalies")):
        errors.append("anomalies mismatch")
    expected_cases = _rows(plan.get("cases"), "planned case", errors)
    actual_cases = _rows(observed.get("observations"), "case", errors)
    if not expected_cases:
        errors.append("plan must contain cases")
    for label in sorted(expected_cases.keys() - actual_cases.keys()):
        errors.append(f"missing case {label}")
    for label in sorted(actual_cases.keys() - expected_cases.keys()):
        errors.append("unplanned case identity")
    for label in expected_cases.keys() & actual_cases.keys():
        wanted = expected_cases[label]
        actual = actual_cases[label]
        for field in ("method", "path", "status", "response_keys", "code", "checks"):
            a, b = actual.get(field), wanted.get(field)
            if field == "path":
                for rule in generated:
                    a, b = rule.normalize(a), rule.normalize(b)
            if field not in actual or field not in wanted or not same_json(a, b):
                errors.append(f"{label}.{field} mismatch")
    expected_states = plan.get("states")
    if not isinstance(expected_states, dict) or not expected_states:
        errors.append("plan must contain storage states")
        expected_states = {}
    actual_states = _rows(observed.get("state_checks"), "state", errors)
    for label, wanted in expected_states.items():
        if label not in actual_states:
            errors.append(f"missing state {label}")
        elif "observed" not in actual_states[label] or not same_json(actual_states[label]["observed"], wanted):
            errors.append(f"state {label} mismatch")
    for label in actual_states.keys() - expected_states.keys():
        errors.append("unplanned state identity")
    return sorted(errors)


_ARTIFACTS = ("observations.json", "expected.json", "source.json", "dependencies.lock",
              "environment.json")


def _decode_unique_json(raw):
    def unique(pairs):
        decoded = {}
        for key, value in pairs:
            if key in decoded:
                raise ValueError("duplicate JSON member")
            decoded[key] = value
        return decoded
    return json.loads(raw, object_pairs_hook=unique)


def validate_artifacts(manifest, directory: Path, plan, *, scope, environment_digest):
    """Validate a manifest against local immutable inputs, not manifest claims.

    Only a fixed set of local artifact names is ever opened. A supplied receipt
    cannot direct this helper to a different path.
    """
    if not isinstance(manifest, dict) or not isinstance(plan, dict):
        return ["manifest and independent plan must be objects"]
    if sensitive_fields(manifest):
        return ["sensitive field detected"]
    base = Path(directory)
    if base.is_symlink() or not base.is_dir():
        return ["artifact directory must be owned locally"]
    base = base.resolve()
    errors = []
    if manifest.get("kind") != "local-verification" or not same_json(manifest.get("scope"), scope):
        errors.append("scope mismatch")
    if manifest.get("source_revision") != plan.get("source_revision"):
        errors.append("source_revision mismatch")
    for field in ("work_exit", "cleanup_exit"):
        val = manifest.get(field)
        if type(val) is not int or val != 0:
            errors.append(f"{field} must be zero")
    commands = manifest.get("commands")
    if not isinstance(commands, list) or not commands:
        errors.append("commands missing")
    else:
        for command in commands:
            if not isinstance(command, dict):
                errors.append("invalid command receipt")
                continue
            argv = command.get("argv")
            if not isinstance(argv, list) or not argv or not all(isinstance(x, str) for x in argv):
                errors.append("invalid command argv")
                continue
            if any(_PRIVATE_ARG.search(arg) for arg in argv):
                errors.append("sensitive command argument")
            if type(command.get("exit")) is not int or command.get("exit") != 0:
                errors.append("command exit must be zero")
    files = manifest.get("files")
    if not isinstance(files, dict):
        errors.append("artifact list missing")
        return sorted(errors)
    if set(files) - set(_ARTIFACTS):
        errors.append("unexpected artifact")
    content = {}
    for name in _ARTIFACTS:
        metadata = files.get(name)
        if not isinstance(metadata, dict):
            errors.append(f"missing artifact {name}")
            continue
        if metadata.get("path") != name:
            errors.append(f"outside permitted artifact path {name}")
            continue
        artifact = base / name
        if artifact.is_symlink() or not artifact.is_file() or not artifact.resolve().is_relative_to(base):
            errors.append(f"missing or outside artifact {name}")
            continue
        try:
            if artifact.stat().st_size > 1024 * 1024:
                errors.append(f"artifact too large: {name}")
                continue
            raw = artifact.read_bytes()
        except OSError:
            errors.append(f"unable to read artifact {name}")
            continue
        if sha256(raw).hexdigest() != metadata.get("sha256"):
            errors.append(f"artifact hash mismatch: {name}")
            continue
        content[name] = raw
    if len(content) != len(_ARTIFACTS):
        return sorted(errors)
    try:
        expected = _decode_unique_json(content["expected.json"])
        source = _decode_unique_json(content["source.json"])
        result = _decode_unique_json(content["observations.json"])
        dependency_lines = content["dependencies.lock"].decode("utf-8").splitlines()
        _decode_unique_json(content["environment.json"])
    except (ValueError, UnicodeError, TypeError):
        return sorted(errors + ["artifact data is malformed"])
    if not same_json(expected, plan):
        errors.append("independent expected plan mismatch")
    if not same_json(source, {"revision": plan.get("source_revision")}):
        errors.append("source provenance mismatch")
    if not same_json(dependency_lines, plan.get("packages")):
        errors.append("lock packages mismatch")
    if sha256(content["environment.json"]).hexdigest() != environment_digest:
        errors.append("independent environment digest mismatch")
    if isinstance(result, dict):
        errors.extend(compare_observations(result, plan))
    else:
        errors.append("observation must be an object")
    return sorted(errors)
