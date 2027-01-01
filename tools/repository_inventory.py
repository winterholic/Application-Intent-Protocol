#!/usr/bin/env python3
"""Read-only inventory of literal path/text references in a committed Git tree.

Terms are supplied locally; no application identifiers are embedded here.
Reports paths, matching line numbers, and counts, never matched source text.
"""
import argparse
import json
import re
import subprocess
import sys
from pathlib import Path


def git(repo, *args):
    return subprocess.check_output(["git", "--no-replace-objects", "-C", str(repo), *args])


def inventory(repo, ref, terms, max_bytes):
    needles = tuple(dict.fromkeys(t.casefold() for t in terms if t))
    if not needles:
        raise ValueError("at least one nonempty literal term is required")
    if max_bytes < 1:
        raise ValueError("max_bytes must be positive")
    sha = git(repo, "rev-parse", "--verify", "--end-of-options", ref + "^{commit}").decode("ascii").strip()
    entries = git(repo, "ls-tree", "-r", "-z", "--full-tree", sha).split(b"\0")
    matches, skipped = [], []
    blobs = 0
    with subprocess.Popen(
        ["git", "--no-replace-objects", "-C", str(repo), "cat-file", "--batch"],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE,
    ) as proc:
        try:
            for entry in entries:
                if not entry:
                    continue
                meta, raw_path = entry.split(b"\t", 1)
                mode, kind, oid = meta.split(b" ")
                path = raw_path.decode("utf-8", errors="surrogateescape")
                path_match = any(n in path.casefold() for n in needles)
                lines = []
                if kind != b"blob":
                    skipped.append({"path": path, "reason": "non_blob"})
                else:
                    blobs += 1
                    proc.stdin.write(oid + b"\n")
                    proc.stdin.flush()
                    header = proc.stdout.readline().split()
                    if len(header) != 3 or header[0] != oid or header[1] != b"blob":
                        raise RuntimeError("unexpected git cat-file response")
                    size = int(header[2])
                    if size > max_bytes:
                        remaining = size
                        while remaining:
                            chunk = proc.stdout.read(min(remaining, 65536))
                            if not chunk:
                                raise RuntimeError("truncated git blob")
                            remaining -= len(chunk)
                        skipped.append({"path": path, "reason": "size_limit"})
                    else:
                        data = proc.stdout.read(size)
                        if len(data) != size:
                            raise RuntimeError("truncated git blob")
                        if b"\0" in data:
                            skipped.append({"path": path, "reason": "binary"})
                        else:
                            try:
                                content = data.decode("utf-8")
                            except UnicodeDecodeError:
                                skipped.append({"path": path, "reason": "non_utf8"})
                            else:
                                if re.fullmatch(r"version https://git-lfs\.github\.com/spec/v1\n(?:ext-[^\n]+\n)*oid sha256:[0-9a-f]{64}\nsize [0-9]+\n?", content):
                                    skipped.append({"path": path, "reason": "lfs_pointer"})
                                lines = [
                                    i for i, line in enumerate(content.splitlines(), 1)
                                    if any(n in line.casefold() for n in needles)
                                ]
                    if proc.stdout.read(1) != b"\n":
                        raise RuntimeError("missing git blob separator")
                if path_match or lines:
                    matches.append({"path": path, "path_match": path_match, "line_numbers": lines})
        finally:
            proc.stdin.close()
            proc.stdout.close()
        if proc.wait():
            raise RuntimeError("git cat-file failed")
    return {
        "schema": 1, "commit": sha, "blobs": blobs,
        "matched_files": len(matches), "unscanned_content": len(skipped),
        "matches": matches, "skipped": skipped,
        "clean": not matches and not skipped,
    }


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", type=Path, default=Path("."))
    parser.add_argument("--ref", default="HEAD")
    parser.add_argument("--term", action="append", default=[])
    parser.add_argument("--terms-file", type=Path, help="Local UTF-8 file, one literal per line")
    parser.add_argument("--max-bytes", type=int, default=8 * 1024 * 1024)
    parser.add_argument("--require-clean", action="store_true", help="Exit 1 if matches or unscanned content remain")
    args = parser.parse_args(argv)
    try:
        terms = args.term + (args.terms_file.read_text(encoding="utf-8").splitlines() if args.terms_file else [])
        report = inventory(args.repo, args.ref, terms, args.max_bytes)
    except (OSError, ValueError, RuntimeError, subprocess.CalledProcessError) as exc:
        # Do not echo terms or source content, including in errors.
        print("inventory failed: " + type(exc).__name__, file=sys.stderr)
        return 2
    print(json.dumps(report, ensure_ascii=True, indent=2))
    return int(args.require_clean and not report["clean"])


if __name__ == "__main__":
    sys.exit(main())
