"""Prepare the copied SDK tree without modifying checked-in release inputs."""
import os
import re
import sys
from pathlib import Path


def replace_one(text: str, pattern: str, replacement: str) -> str:
    result, count = re.subn(pattern, lambda _: replacement, text, flags=re.MULTILINE)
    if count != 1:
        raise ValueError("expected exactly one package metadata or README line")
    return result


def prepare(source: Path) -> None:
    manifest = source / "pyproject.toml"
    text = manifest.read_text(encoding="utf-8")
    # The checked-in manifest is synchronized separately by sync-version.mjs.
    # A build-only name override must not write that source manifest or authorize publication.
    name = re.search(r'^name = "([^"]+)"$', text, re.MULTILINE)
    version = re.search(r'^version = "([^"]+)"$', text, re.MULTILINE)
    if name is None or version is None:
        raise ValueError("missing Python SDK distribution metadata")
    distribution = os.environ.get("AIP_PYPI_PACKAGE") or name.group(1)
    if not re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?", distribution):
        raise ValueError("invalid Python SDK distribution name")
    if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:rc[1-9][0-9]*)?", version.group(1)):
        raise ValueError("invalid Python SDK version")
    normalized = re.sub(r"[-_.]+", "_", distribution).lower()
    wheel = f"{normalized}-{version.group(1)}-py3-none-any.whl"
    readme = source / "README.md"
    rendered = replace_one(
        readme.read_text(encoding="utf-8"),
        r"^python -m pip install --no-index --no-deps \./[A-Za-z0-9_.-]+\.whl$",
        f"python -m pip install --no-index --no-deps ./{wheel}",
    )
    manifest.write_text(replace_one(text, r'^name = "[^"]+"$', f'name = "{distribution}"'), encoding="utf-8")
    readme.write_text(rendered, encoding="utf-8")


if __name__ == "__main__":
    prepare(Path(sys.argv[1]))
