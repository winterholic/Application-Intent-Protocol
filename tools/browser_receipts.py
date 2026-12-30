"""Pure receipt validation for explicitly owned local browser fixture pilots.

The policy is supplied by the test, never inferred from an observed URL or
historical application's ports. No connection, browser launch or source replay.
"""
from dataclasses import dataclass
import re
from urllib.parse import urlsplit
from tools.verification_receipts import sensitive_fields

_LOCAL_HOSTS = frozenset(("127.0.0.1", "host.docker.internal"))
_LOCAL_SCHEMES = frozenset(("http", "ws"))
_METHOD = re.compile(r"[A-Z]{1,16}")
_SCOPE = "owned-local-browser-pilot"


def _origin(url):
    if not isinstance(url, str) or any(ord(c) < 32 for c in url):
        return None
    try:
        p = urlsplit(url)
        if (p.scheme not in _LOCAL_SCHEMES or p.hostname not in _LOCAL_HOSTS
                or p.port is None or p.username is not None or p.password is not None):
            return None
        return f"{p.scheme}://{p.hostname}:{p.port}"
    except ValueError:
        return None


@dataclass(frozen=True)
class BrowserReceiptPolicy:
    origins: frozenset[str]
    cases: frozenset[tuple[str, str]]
    paths: frozenset[str]

    def __post_init__(self):
        if not self.origins or any(_origin(origin) != origin for origin in self.origins):
            raise ValueError("Policy requires explicit canonical owned local origins")
        if not self.cases or any(not isinstance(c, tuple) or len(c) != 2
                or any(not isinstance(v, str) or not v for v in c) for c in self.cases):
            raise ValueError("Policy requires expected case identities")
        if not self.paths or any(not isinstance(path,str) or not path.startswith("/")
                or "?" in path or "#" in path or any(ord(c)<32 for c in path) for path in self.paths):
            raise ValueError("Policy requires explicit literal local route paths")

    def allows(self, url):
        return _origin(url) in self.origins


def request_record(policy, method, url, status):
    """Record only an owned request's method, origin, path and status."""
    if (not policy.allows(url) or not isinstance(method, str) or not _METHOD.fullmatch(method)
            or type(status) is not int or not 100 <= status <= 599):
        raise ValueError("Request outside the owned receipt policy")
    path = urlsplit(url).path or "/"
    if path not in policy.paths:
        raise ValueError("Request path outside receipt allowlist")
    return {"method": method, "origin": _origin(url), "path": path, "status": status}


def check_browser_receipt(policy, receipt):
    """Fail closed on incomplete/overstated, unsafe, or failed pilot evidence."""
    if not isinstance(receipt, dict):
        return ["receipt must be an object"]
    if sensitive_fields(receipt):
        return ["sensitive receipt fields"]
    errors = []
    if set(receipt) != {"scope","complete","provider_executed","runtime_certified","cases","network","page_errors"}:
        errors.append("receipt fields outside declared shape")
    if (receipt.get("scope") != _SCOPE or receipt.get("complete") is not False
            or receipt.get("provider_executed") is not False
            or receipt.get("runtime_certified") is not False):
        errors.append("pilot scope cannot claim full/runtime/provider certification")
    cases = receipt.get("cases")
    pairs = []
    if not isinstance(cases, list):
        errors.append("case evidence missing")
    else:
        for row in cases:
            if not isinstance(row, dict) or set(row)!={"actor","label","result"} or row.get("result") != "pass":
                errors.append("case failed or malformed")
                continue
            actor, label = row.get("actor"), row.get("label")
            if not isinstance(actor, str) or not isinstance(label, str):
                errors.append("case identity malformed")
                continue
            pairs.append((actor, label))
        if len(pairs) != len(policy.cases) or set(pairs) != policy.cases:
            errors.append("case evidence missing, unexpected or duplicated")
    network = receipt.get("network")
    if not isinstance(network, list) or not network:
        errors.append("real network evidence missing")
    else:
        for row in network:
            if not isinstance(row, dict) or set(row) != {"method", "origin", "path", "status"}:
                errors.append("network record malformed")
                continue
            method, origin, path, status = (row["method"], row["origin"], row["path"], row["status"])
            if (not isinstance(origin, str) or origin not in policy.origins
                    or not isinstance(path, str) or path not in policy.paths
                    or "?" in path or "#" in path or any(ord(c) < 32 for c in path)
                    or not isinstance(method, str) or not _METHOD.fullmatch(method)
                    or type(status) is not int or not 100 <= status < 500):
                errors.append("network record outside safe successful observation boundary")
    if receipt.get("page_errors") != []:
        errors.append("unhandled page errors or missing evidence")
    return errors
