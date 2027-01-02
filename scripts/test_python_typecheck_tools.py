"""Deterministic tool selection tests; no uv install, network, or real checker."""
import importlib.metadata
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from scripts import python_typecheck_tools as tools


class FakeTools:
    def __init__(self, paths, versions=()):
        self.paths = paths
        self.versions = set(versions)
        self.calls = []

    def which(self, name, env):
        self.calls.append(("which", name))
        return self.paths.get(name)

    def version(self, executable, name, expected, env):
        self.calls.append(("version", executable, name, expected))
        return (executable, name, expected) in self.versions

    def mypy(self, env=None):
        return tools.resolve_mypy({} if env is None else env, which=self.which, version=self.version)

    def pyright(self, env=None):
        return tools.resolve_pyright({} if env is None else env, which=self.which, version=self.version)


class CheckerSelectionTest(unittest.TestCase):
    def test_explicit_mypy_has_priority_and_cannot_fall_back(self):
        fake = FakeTools({"chosen": "/owned/checker with space", "mypy": "/path/mypy", "uv": "/path/uv"},
                         [("/owned/checker with space", "mypy", "2.4.0")])
        self.assertEqual(fake.mypy({"AIP_MYPY": "chosen"}), ["/owned/checker with space"])
        self.assertEqual(fake.calls, [("which", "chosen"), ("version", "/owned/checker with space", "mypy", "2.4.0")])
        for explicit in ("", "missing", "mypy"):
            with self.subTest(explicit=explicit):
                fake.calls.clear()
                with self.assertRaisesRegex(tools.ToolError, "no fallback"):
                    fake.mypy({"AIP_MYPY": explicit})
                self.assertNotIn(("which", "uv"), fake.calls)

    def test_exact_installed_mypy_wins_over_uv_and_mismatch_uses_existing_pin(self):
        direct = FakeTools({"mypy": "/path/mypy", "uv": "/path/uv"}, [("/path/mypy", "mypy", "2.4.0")])
        self.assertEqual(direct.mypy(), ["/path/mypy"])
        self.assertNotIn(("which", "uv"), direct.calls)
        for paths in ({"mypy": "/path/old-mypy", "uv": "/path/uv"}, {"uv": "/path/uv"}):
            fake = FakeTools(paths)
            self.assertEqual(fake.mypy(), ["/path/uv", "run", "--no-project", "--with", "mypy==2.4.0", "mypy"])
        with self.assertRaisesRegex(tools.ToolError, "Install mypy 2.4.0 or uv"):
            FakeTools({"mypy": "/path/wrong-version"}).mypy()

    def test_pyright_absent_optional_but_wrong_explicit_or_installed_is_fatal(self):
        self.assertIsNone(FakeTools({}).pyright())
        with self.assertRaisesRegex(tools.ToolError, "AIP_REQUIRE_PYRIGHT"):
            FakeTools({}).pyright({"AIP_REQUIRE_PYRIGHT": "1"})
        fake = FakeTools({"chosen": "/owned/pyright", "pyright": "/path/pyright"},
                         [("/owned/pyright", "pyright", "1.1.414"), ("/path/pyright", "pyright", "1.1.414")])
        self.assertEqual(fake.pyright({"AIP_PYRIGHT": "chosen"}), ["/owned/pyright"])
        self.assertNotIn(("which", "pyright"), fake.calls)
        self.assertEqual(fake.pyright({"AIP_REQUIRE_PYRIGHT": "1"}), ["/path/pyright"])
        with self.assertRaisesRegex(tools.ToolError, "not the pinned"):
            FakeTools({"pyright": "/path/old"}).pyright()
        with self.assertRaisesRegex(tools.ToolError, "no fallback"):
            fake.pyright({"AIP_PYRIGHT": "missing", "AIP_REQUIRE_PYRIGHT": "1"})

    def test_version_probe_requires_exact_output_and_success(self):
        cases = [
            ("mypy", "2.4.0", "mypy 2.4.0 (compiled: yes)\n", 0, True),
            ("mypy", "2.4.0", "mypy 2.4.01\n", 0, False),
            ("mypy", "2.4.0", "mypy 2.4.0+dev\n", 0, False),
            ("pyright", "1.1.414", "pyright 1.1.414\n", 0, True),
            ("pyright", "1.1.414", "pyright 1.1.414\n", 7, False),
        ]
        for name, pin, output, status, expected in cases:
            with self.subTest(name=name, output=output, status=status):
                with patch.object(tools.subprocess, "run", return_value=subprocess.CompletedProcess([], status, output, "")) as run:
                    self.assertEqual(tools._version("/owned/checker", name, pin, {}), expected)
                    self.assertEqual(run.call_args.args[0], ["/owned/checker", "--version"])
                    self.assertEqual(run.call_args.kwargs["timeout"], 15)
        with patch.object(tools.subprocess, "run", side_effect=OSError("not executable")):
            self.assertFalse(tools._version("/missing", "mypy", "2.4.0", {}))

    def test_path_lookup_keeps_executable_location_with_spaces(self):
        with tempfile.TemporaryDirectory(prefix="aip checker ") as directory:
            executable = Path(directory) / "mypy"
            executable.write_text("#!/bin/sh\nexit 0\n")
            executable.chmod(0o700)
            self.assertEqual(tools._which("mypy", {"PATH": directory}), str(executable))
            self.assertEqual(tools._which(str(executable), {"PATH": ""}), str(executable))
            self.assertIsNone(tools._which("missing", {"PATH": directory}))

    def test_analysis_import_failure_is_fatal_not_a_fallback(self):
        self.assertEqual(tools.analysis_version(importer=lambda _: object(), metadata_version=lambda _: "4.26.0"), "4.26.0")
        def unavailable(_):
            raise ImportError("not installed")
        with self.assertRaisesRegex(tools.ToolError, "AIP_TOOLING_PYTHON"):
            tools.analysis_version(importer=unavailable, metadata_version=lambda _: self.fail("metadata not reached"))
        def no_metadata(_):
            raise importlib.metadata.PackageNotFoundError("jsonschema")
        self.assertEqual(tools.analysis_version(importer=lambda _: object(), metadata_version=no_metadata), "unknown")


if __name__ == "__main__":
    unittest.main()
