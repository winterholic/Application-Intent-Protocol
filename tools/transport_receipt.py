"""Validate local transport observations without connecting to a service.

The expected plan and source hashes are independent inputs. No production
address, payload, credentials, original-app code or transport client is needed.
"""
from dataclasses import dataclass
from hashlib import sha256
from ipaddress import ip_address
from pathlib import Path, PurePosixPath
import re
from typing import Mapping
from urllib.parse import urlsplit


def is_local_http(address: str) -> bool:
    if not isinstance(address, str):
        return False
    try:
        url = urlsplit(address)
        host = url.hostname
        port = url.port
        if (url.scheme != "http" or host is None or port is None
                or not 0 < port <= 65535 or url.username is not None
                or url.password is not None or url.path not in ("", "/")
                or url.query or url.fragment):
            return False
        return host == "localhost" or ip_address(host).is_loopback
    except (ValueError, TypeError):
        return False


@dataclass(frozen=True)
class ProbePlan:
    revision: str
    endpoint: str
    origin: str
    refusal_code: str

    def __post_init__(self):
        if (not isinstance(self.revision, str) or not isinstance(self.refusal_code, str)
                or not re.fullmatch(r"[0-9a-f]{40}", self.revision)
                or not is_local_http(self.endpoint)
                or not is_local_http(self.origin)
                or not re.fullmatch(r"[a-z][a-z0-9-]{0,40}", self.refusal_code)):
            raise ValueError("probe requires a pinned local observation plan")

    def authorize_address(self, endpoint: str, origin: str) -> None:
        if endpoint != self.endpoint or origin != self.origin:
            raise ValueError("address outside owned probe plan")

    def validate_receipt(self, receipt: object) -> list[str]:
        """Return only fixed validation messages; never echo receipt content."""
        required = {
            "revision": self.revision,
            "kind": "local-partial-observation",
            "transport": "polling",
            "origin": self.origin,
            "established": True,
            "closed": True,
            "response": {"outcome": "rejected", "code": self.refusal_code},
            "payload_sent": False,
            "writes_expected": False,
            "implementation_verified": False,
            "heavy_processing": "not-run",
            "complete": False,
        }
        if not isinstance(receipt, dict) or set(receipt) != set(required):
            return ["observation fields do not match the scoped contract"]
        errors = []
        for key, expected in required.items():
            observed = receipt[key]
            if type(observed) is not type(expected) or observed != expected:
                errors.append(f"observation mismatch: {key}")
        return errors


def verify_owned_sources(directory: Path, hashes: Mapping[str, str]) -> bool:
    """Verify explicitly listed, owned source files without discovering files."""
    directory = Path(directory)
    if directory.is_symlink() or not directory.is_dir() or (directory / ".env").exists():
        return False
    base = directory.resolve()
    for name, digest in hashes.items():
        if not isinstance(name, str) or not isinstance(digest, str):
            return False
        relative = PurePosixPath(name)
        if (relative.is_absolute() or not relative.parts or ".." in relative.parts
                or any(p.startswith(".") for p in relative.parts)
                or relative.suffix != ".py" or "\\" in name
                or not re.fullmatch(r"[0-9a-f]{64}", digest)):
            return False
        candidate = base.joinpath(*relative.parts)
        if (not candidate.is_file() or candidate.is_symlink()
                or not candidate.resolve().is_relative_to(base)
                or any(parent.is_symlink() for parent in candidate.parents if parent != base)):
            return False
        try:
            actual = sha256(candidate.read_bytes().replace(b"\r\n", b"\n")).hexdigest()
        except OSError:
            return False
        if actual != digest:
            return False
    return bool(hashes)
