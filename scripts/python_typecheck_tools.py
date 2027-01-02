"""Shared pinned verification checker selection, never an installer.

The existing uv fallback is returned as argv only. It is invoked by the
actual typecheck lane, with the project's existing pinned dependency policy.
Importing this module or checking availability never provisions dependencies.
"""
import argparse
import importlib
import importlib.metadata
import json
import os
import re
import shutil
import subprocess
import sys

MYPY_VERSION = "2.4.0"
PYRIGHT_VERSION = "1.1.414"
JSONSCHEMA_VERSION = "4.26.0"


class ToolError(RuntimeError):
    pass


def _which(program, env):
    found = shutil.which(program, path=env.get("PATH", os.defpath))
    # Absolute locator before callers enter their disposable source/venv.
    # Do not resolve symlinks: a venv entry point can depend on its location.
    return os.path.abspath(found) if found else None


def _version(executable, name, expected, env):
    try:
        result = subprocess.run(
            [executable, "--version"], env=env, capture_output=True,
            text=True, timeout=15, check=False,
        )
    except (OSError, subprocess.SubprocessError, UnicodeError):
        return False
    pattern = rf"(?m)^{re.escape(name)} {re.escape(expected)}(?:[ \t(]|$)"
    return result.returncode == 0 and bool(re.search(pattern, result.stdout))


def resolve_mypy(env=None, *, which=_which, version=_version):
    env = os.environ if env is None else env
    if "AIP_MYPY" in env:
        explicit = env["AIP_MYPY"]
        executable = which(explicit, env) if explicit else None
        if executable and version(executable, "mypy", MYPY_VERSION, env):
            return [executable]
        raise ToolError(f"AIP_MYPY must select an executable mypy {MYPY_VERSION}; no fallback for an explicit selection")
    installed = which("mypy", env)
    if installed and version(installed, "mypy", MYPY_VERSION, env):
        return [installed]
    uv = which("uv", env)
    if uv:
        return [uv, "run", "--no-project", "--with", f"mypy=={MYPY_VERSION}", "mypy"]
    raise ToolError(f"Install mypy {MYPY_VERSION} or uv, or set AIP_MYPY to the pinned checker")


def resolve_pyright(env=None, *, which=_which, version=_version):
    env = os.environ if env is None else env
    if "AIP_PYRIGHT" in env:
        explicit = env["AIP_PYRIGHT"]
        executable = which(explicit, env) if explicit else None
        if executable and version(executable, "pyright", PYRIGHT_VERSION, env):
            return [executable]
        raise ToolError(f"AIP_PYRIGHT must select an executable pyright {PYRIGHT_VERSION}; no fallback for an explicit selection")
    installed = which("pyright", env)
    if installed:
        if version(installed, "pyright", PYRIGHT_VERSION, env):
            return [installed]
        raise ToolError(f"Installed pyright is not the pinned {PYRIGHT_VERSION}; set AIP_PYRIGHT to the pinned checker")
    if env.get("AIP_REQUIRE_PYRIGHT"):
        raise ToolError(f"AIP_REQUIRE_PYRIGHT requires pyright {PYRIGHT_VERSION}")
    return None


def analysis_version(*, importer=importlib.import_module, metadata_version=importlib.metadata.version):
    try:
        importer("jsonschema")
    except ImportError as exc:
        raise ToolError(
            f"Selected analysis Python lacks jsonschema; install {JSONSCHEMA_VERSION} in that environment "
            "or explicitly select a prepared interpreter with AIP_TOOLING_PYTHON"
        ) from exc
    try:
        return metadata_version("jsonschema")
    except importlib.metadata.PackageNotFoundError:
        # Preserve existing local imports even for an unpackaged module,
        # but do not present that environment as the official pinned version.
        return "unknown"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("mode", choices=("mypy", "all", "check", "analysis"))
    args = parser.parse_args()
    try:
        if args.mode == "analysis":
            observed = analysis_version()
            print(f"analysis jsonschema: {observed} (official pin {JSONSCHEMA_VERSION})")
        elif args.mode == "mypy":
            print(json.dumps(resolve_mypy()))
        else:
            mypy = resolve_mypy()
            pyright = resolve_pyright()
            if args.mode == "all":
                print(json.dumps({"mypy": mypy, "pyright": pyright}))
            else:
                kind = "existing pinned uv runner" if len(mypy) > 1 else "direct pinned executable"
                print(f"mypy {MYPY_VERSION}: {kind}")
                print(f"pyright {PYRIGHT_VERSION}: {'selected' if pyright else 'optional checker absent'}")
    except ToolError as exc:
        print(str(exc), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
