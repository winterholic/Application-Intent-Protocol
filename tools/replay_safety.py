"""Small local-only helpers for isolated verification fixtures.

No process launching, source cloning, credential discovery or network access.
Callers supply the owned scope callbacks and the already obtained archive bytes.
"""
from dataclasses import dataclass
from io import BytesIO
from pathlib import Path, PurePosixPath
import os
import shutil
import tarfile
import tempfile
from typing import Callable


@dataclass(frozen=True)
class ScopeResult:
    startup: int
    workload: int | None
    teardown: int

    @property
    def passed(self) -> bool:
        return self.startup == self.workload == self.teardown == 0


def may_allocate(observed_ids: str) -> bool:
    """An owned fixture may start only when its namespace has no resources."""
    return not bool(observed_ids.split())


def verify_owned_scope(
    startup: Callable[[], int],
    workload: Callable[[], int],
    teardown: Callable[[], int],
) -> ScopeResult:
    """Guarantee teardown once, including failed starts and raised workloads."""
    result = None
    try:
        initial = startup()
        if initial == 0:
            result = workload()
    finally:
        final = teardown()
    return ScopeResult(initial, result, final)


def stage_regular_archive(
    payload: bytes,
    destination: Path,
    *,
    byte_limit: int = 64 * 1024 * 1024,
    member_limit: int = 10000,
) -> None:
    """Publish an archive of regular files into an owned empty directory.

    All members are validated before writing. Extraction occurs in a separate
    bounded staging directory; links and special entries are never extracted.
    """
    destination = Path(destination)
    if destination.is_symlink() or not destination.is_dir() or any(destination.iterdir()):
        raise ValueError("destination must be an owned empty directory")
    destination = destination.resolve()
    with tarfile.open(fileobj=BytesIO(payload), mode="r:*") as archive:
        planned = {}
        total = 0
        for member in archive:
            name = member.name
            path = PurePosixPath(name)
            if (path.is_absolute() or not path.parts or ".." in path.parts
                    or "\\" in name or ":" in path.parts[0]
                    or not (member.isfile() or member.isdir())):
                raise ValueError("archive has an unsafe member")
            if path in planned or len(planned) >= member_limit:
                raise ValueError("archive exceeds entry constraints")
            if member.isfile():
                total += member.size
                if member.size < 0 or total > byte_limit:
                    raise ValueError("archive exceeds file byte budget")
            planned[path] = member
        for path in planned:
            for ancestor in path.parents:
                if ancestor in planned and planned[ancestor].isfile():
                    raise ValueError("archive path has a regular-file ancestor")
        staging = Path(tempfile.mkdtemp(prefix=".replay-stage-", dir=destination.parent))
        try:
            for path, member in planned.items():
                target = staging.joinpath(*path.parts)
                if member.isdir():
                    target.mkdir(parents=True, exist_ok=True)
                    continue
                target.parent.mkdir(parents=True, exist_ok=True)
                source = archive.extractfile(member)
                if source is None:
                    raise ValueError("archive member missing file content")
                with source, target.open("xb") as output:
                    shutil.copyfileobj(source, output)
            if destination.is_symlink() or any(destination.iterdir()):
                raise ValueError("destination changed during staging")
            os.replace(staging, destination)
        finally:
            if staging.exists():
                shutil.rmtree(staging)
