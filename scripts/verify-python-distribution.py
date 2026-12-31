#!/usr/bin/env python3
"""Inspect the official pure-Python wheel/sdist without installing or extracting it."""
import argparse
from email import policy
from email.parser import BytesParser
from pathlib import Path
import re
import stat
import sys
import tarfile
import zipfile

MAX_METADATA = 8 * 1024 * 1024


def require(condition, message):
    if not condition:
        raise ValueError(message)


def inventory(names):
    seen = set()
    for name in names:
        key = name.removesuffix("/")
        require(key and not key.startswith("/") and "\\" not in key and
                all(part not in ("", ".", "..") for part in key.split("/")), "invalid archive member path")
        require(key not in seen, "duplicate archive member")
        seen.add(key)
    return seen


def header(message, key, expected):
    require(message.get_all(key, []) == [expected], f"invalid or duplicate {key} metadata")


def parse_metadata(data):
    require(len(data) <= MAX_METADATA, "metadata too large")
    message = BytesParser(policy=policy.default).parsebytes(data)
    require(not message.defects, "malformed package metadata")
    return message


def metadata(data, name, version):
    message = parse_metadata(data)
    header(message, "Name", name)
    header(message, "Version", version)
    header(message, "Requires-Python", ">=3.9")
    require(not message.get_all("Requires-Dist"), "unexpected SDK dependency")
    header(message, "Description-Content-Type", "text/markdown")
    require(isinstance(message.get_payload(), str) and "# AIP Python SDK" in message.get_payload(), "missing SDK README metadata")


def verify_wheel(path, name, version, module, stem):
    require(path.name == stem + "-py3-none-any.whl", "unexpected wheel filename")
    info = stem + ".dist-info"
    with zipfile.ZipFile(path) as archive:
        entries = archive.infolist()
        inventory(entry.filename for entry in entries)
        for entry in entries:
            kind = stat.S_IFMT(entry.external_attr >> 16)
            require(kind in (0, stat.S_IFREG, stat.S_IFDIR), "non-regular wheel member")
            require(entry.filename.split("/")[0] in (module, info), "unexpected wheel root")
        def read(member):
            entry = archive.getinfo(member)
            require(not entry.is_dir() and entry.file_size <= MAX_METADATA, "invalid wheel metadata member")
            return archive.read(entry)
        metadata(read(info + "/METADATA"), name, version)
        wheel = parse_metadata(read(info + "/WHEEL"))
        header(wheel, "Root-Is-Purelib", "true")
        header(wheel, "Tag", "py3-none-any")
        for member in (info + "/licenses/LICENSE", info + "/RECORD", module + "/__init__.py", module + "/py.typed"):
            require(not archive.getinfo(member).is_dir(), f"missing or invalid wheel member: {member}")


def verify_sdist(path, name, version, module, stem):
    require(path.name == stem + ".tar.gz", "unexpected sdist filename")
    with tarfile.open(path, "r:gz") as archive:
        entries = archive.getmembers()
        inventory(entry.name for entry in entries)
        for entry in entries:
            require(entry.isfile() or entry.isdir(), "non-regular sdist member")
            require(entry.name.split("/")[0] == stem, "unexpected sdist root")
        def read(member):
            entry = archive.getmember(stem + "/" + member)
            require(entry.isfile() and entry.size <= MAX_METADATA, "invalid sdist metadata member")
            with archive.extractfile(entry) as stream:
                return stream.read(MAX_METADATA + 1)
        metadata(read("PKG-INFO"), name, version)
        for member in ("LICENSE", "README.md", "pyproject.toml", module + "/__init__.py", module + "/py.typed"):
            require(archive.getmember(stem + "/" + member).isfile(), f"missing or invalid sdist member: {member}")


def verify(name, version, module, wheel=None, sdist=None):
    require(re.fullmatch(r"[A-Za-z0-9](?:[A-Za-z0-9._-]*[A-Za-z0-9])?", name), "invalid distribution name")
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:rc[1-9][0-9]*)?", version), "invalid Python version")
    require(re.fullmatch(r"[A-Za-z_][A-Za-z0-9_]*", module), "invalid import name")
    require(wheel is not None or sdist is not None, "at least one distribution is required")
    stem = re.sub(r"[-_.]+", "_", name).lower() + "-" + version
    if wheel is not None:
        verify_wheel(Path(wheel), name, version, module, stem)
    if sdist is not None:
        verify_sdist(Path(sdist), name, version, module, stem)


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("name", "version", "module"):
        parser.add_argument("--" + flag, required=True)
    parser.add_argument("--wheel")
    parser.add_argument("--sdist")
    args = parser.parse_args(argv)
    try:
        verify(args.name, args.version, args.module, args.wheel, args.sdist)
    except (OSError, ValueError, KeyError, RuntimeError, tarfile.TarError, zipfile.BadZipFile) as error:
        print(f"Python distribution verification failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
