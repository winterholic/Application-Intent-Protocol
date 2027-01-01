"""Negative controls for the locked dependency ownership guard."""
import importlib.util
import io
from contextlib import redirect_stdout
from types import SimpleNamespace
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch


spec = importlib.util.spec_from_file_location(
    "engine_ownership", Path(__file__).with_name("check-engine-ownership.py")
)
guard = importlib.util.module_from_spec(spec)
spec.loader.exec_module(guard)


def entry(name, path):
    return f"{name} v1.0.0 ({guard.ROOT / path})"


def tree(scope="aip-service"):
    return [
        entry(scope, f"crates/{scope}"),
        entry("aip-protocol", "crates/aip-protocol"),
        *(entry(name, f"engine/{owner}") for name, owner in guard.OWNERS.items()),
        "serde v1.0.0",
    ]


def errors(lines, scope="aip-service", poc_runtime=False):
    return guard.check_tree("\n".join(lines), scope, poc_runtime=poc_runtime)


class EngineOwnershipTests(unittest.TestCase):
    def test_service_canonical_only(self):
        self.assertEqual(errors(tree()), [])

    def test_service_rejects_indirect_poc_compiler_and_runtime(self):
        for name in (*guard.POC_COMPILER, "aip-runtime"):
            with self.subTest(name=name):
                self.assertTrue(any("PoC dependency" in item for item in errors(
                    tree() + [entry(name, f"crates/{name}")]
                )))

    def test_any_historical_or_test_dependency_rejected(self):
        for name, path in (
            ("spike-v7-migrate", "spikes/spike-v7-migrate"),
            ("historical", "prototype"),
            ("aip-test-support", "crates/aip-test-support"),
            ("aip-test-fault-proxy", "crates/aip-test-fault-proxy"),
        ):
            with self.subTest(name=name):
                self.assertTrue(errors(tree() + [entry(name, path)]))

    def test_local_application_and_historical_macro_origins_rejected(self):
        for path in ("porting", "porting/neutral-application", "prototype", "spikes"):
            for marker in ("", " (*)", " (proc-macro)", " (proc-macro) (*)"):
                with self.subTest(path=path, marker=marker):
                    self.assertTrue(errors(tree() + [entry("neutral-local-package", path) + marker]))

    def test_tree_presentation_markers_preserve_allowed_origins(self):
        for marker in ("", " (*)", " (proc-macro)", " (proc-macro) (*)"):
            with self.subTest(marker=marker):
                marked = [line + marker for line in tree()[:-1]]
                marked.extend(["serde_derive v1.0.151 (proc-macro)", "serde_derive v1.0.151 (proc-macro) (*)"])
                self.assertEqual(errors(marked), [])
                cli = tree("aip-cli") + [entry("aip-contract", "crates/aip-contract") + marker,
                    entry("aip-runtime", "crates/aip-runtime") + marker]
                self.assertEqual(errors(cli, "aip-cli", poc_runtime=True), [])
                self.assertTrue(errors(cli, "aip-cli"))

    def test_originless_registry_entries_cannot_shadow_framework_owners(self):
        for name in (*guard.OWNERS, "aip-protocol", "aip-service", "aip-runtime"):
            for marker in ("", " (*)", " (proc-macro) (*)"):
                with self.subTest(name=name, marker=marker):
                    self.assertTrue(any("without a local origin" in item for item in errors(
                        tree() + [f"{name} v9.0.0{marker}"]
                    )))

    def test_originless_poc_and_test_only_names_are_checked(self):
        for name in (*guard.POC_COMPILER, *guard.TEST_ONLY, "aip-runtime"):
            with self.subTest(name=name):
                self.assertTrue(errors(tree() + [f"{name} v9.0.0"]))
        self.assertEqual(errors(tree() + ["serde v2.0.0 (*)"]), [])
        cli = tree("aip-cli") + [entry("aip-runtime", "crates/aip-runtime")]
        self.assertTrue(errors(cli + ["aip-runtime v9.0.0"], "aip-cli", poc_runtime=True))

    def test_duplicate_wrong_owner_rejected(self):
        alias = next(iter(guard.OWNERS))
        self.assertTrue(errors(tree() + [entry(alias, f"spikes/{alias}")]))

    def test_required_entries_are_not_optional(self):
        self.assertTrue(errors(tree()[1:]))
        self.assertTrue(errors(tree()[:1] + tree()[2:]))
        self.assertTrue(errors(tree()[:-2] + tree()[-1:]))

    def test_cli_compiler_compatibility_but_runtime_explicit_only(self):
        cli = tree("aip-cli") + [entry("aip-contract", "crates/aip-contract")]
        runtime = entry("aip-runtime", "crates/aip-runtime")
        self.assertEqual(errors(cli, "aip-cli"), [])
        self.assertTrue(errors(cli + [runtime], "aip-cli"))
        self.assertTrue(errors(cli, "aip-cli", poc_runtime=True))
        self.assertEqual(errors(cli + [runtime], "aip-cli", poc_runtime=True), [])


class HistoricalCompatibilitySourceTests(unittest.TestCase):
    def test_complete_historical_source_group_required_by_full_ownership_gate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            # Use exact real manifests and canonical source paths from the
            # current checkout. No compilation/connection is mocked here;
            # this tests the actual source-ownership check directly.
            for name, owner in guard.OWNERS.items():
                for relative in (f"spikes/{name}/Cargo.toml", f"engine/{owner}/Cargo.toml",
                                 f"engine/{owner}/src/lib.rs"):
                    destination = root / relative
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(guard.ROOT / relative, destination)
            (root / "crates/aip-protocol").mkdir(parents=True)
            shutil.copyfile(guard.ROOT / "crates/aip-protocol/Cargo.toml",
                            root / "crates/aip-protocol/Cargo.toml")
            with patch.object(guard, "ROOT", root):
                self.assertEqual(guard.check_sources(), [])
                for name in guard.OWNERS:
                    manifest = root / "spikes" / name / "Cargo.toml"
                    data = manifest.read_bytes()
                    manifest.unlink()
                    self.assertTrue(any(name in error and "mandatory historical compatibility manifest missing" in error
                                        for error in guard.check_sources()), name)
                    manifest.write_bytes(data)
                shutil.rmtree(root / "spikes")
                errors = guard.check_sources()
                self.assertEqual(len(errors), len(guard.OWNERS))
                self.assertTrue(all("mandatory historical compatibility manifest missing" in error for error in errors))


    def test_wrapper_compile_contract_matches_formal_and_rejects_drift(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name, owner in guard.OWNERS.items():
                for relative in (f"spikes/{name}/Cargo.toml", f"engine/{owner}/Cargo.toml",
                                 f"engine/{owner}/src/lib.rs"):
                    destination = root / relative
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(guard.ROOT / relative, destination)
            (root / "crates/aip-protocol").mkdir(parents=True)
            shutil.copyfile(guard.ROOT / "crates/aip-protocol/Cargo.toml",
                            root / "crates/aip-protocol/Cargo.toml")
            with patch.object(guard, "ROOT", root):
                self.assertEqual(guard.check_sources(), [])
                manifest = root / "spikes/spike-v1-fixture/Cargo.toml"
                original = manifest.read_text()
                mutations = (
                    (original.replace('serde_json = "1.0.151"',
                                      'serde_json = { version = "1.0.151", features = ["preserve_order"] }'), "normal/build dependencies"),
                    (original + '\n[build-dependencies]\nsha2 = "0.10.9"\n', "normal/build dependencies"),
                    (original + '\n[features]\nwrapper_only = []\n', "features"),
                    (original + '\n[target."cfg(unix)".dependencies]\nsha2 = "0.10.9"\n', "target normal/build dependencies"),
                    (original + '\n[target."cfg(unix)".build-dependencies]\nsha2 = "0.10.9"\n', "target normal/build dependencies"),
                    (original.replace('[lib]', '[lib]\ntest = false'), "library target options"),
                    (original.replace('edition = "2021"', 'edition = "2024"'), "package compile options"),
                )
                for body, section in mutations:
                    with self.subTest(section=section, body=body[-90:]):
                        self.assertNotEqual(body, original)
                        manifest.write_text(body)
                        self.assertIn(f"spike-v1-fixture: compatibility manifest differs from formal {section}",
                                      guard.check_sources())
                # Intentional dev-only compatibility harness dependencies do
                # not alter the normal formal graph and are not forbidden.
                manifest.write_text(original + '\n[dev-dependencies]\nsha2 = "0.10.9"\n'
                                    + '\n[target."cfg(unix)".dev-dependencies]\nsha2 = "0.10.9"\n')
                self.assertEqual(guard.check_sources(), [])
                manifest.write_text(original)
                # Reverse drift on the formal side is also detected.
                formal = root / "engine/aip-definition/Cargo.toml"
                formal.write_text(formal.read_text() + '\n[features]\nformal_only = []\n')
                self.assertIn("spike-v1-fixture: compatibility manifest differs from formal features", guard.check_sources())


class StaticEngineOwnershipTests(unittest.TestCase):
    def test_advisory_graph_has_only_definition_and_self(self):
        scope = "spike-v11-dev-checks"
        for historical in (False, True):
            with self.subTest(historical=historical):
                owner = "spikes/spike-v11-dev-checks" if historical else "engine/aip-dev-checks"
                lines = [entry(scope, owner), entry("spike-v1-fixture", "engine/aip-definition"),
                         "serde_json v1.0.151", "serde_json v1.0.151 (*)"]
                self.assertEqual(guard.check_static_tree("\n".join(lines), scope, historical=historical), [])
                for bad in (entry("spike-v2-read", "engine/aip-read"),
                            entry("spike-v5-sdk", "engine/aip-codegen"),
                            "tokio-postgres v0.7.18", "tokio v1.53.1"):
                    self.assertTrue(guard.check_static_tree("\n".join(lines + [bad]), scope, historical=historical))
                self.assertTrue(guard.check_static_tree("\n".join(lines[1:]), scope, historical=historical))


    def test_static_registry_framework_name_cannot_bypass_local_boundary(self):
        scope = "spike-v5-sdk"
        lines = [entry(scope, "engine/aip-codegen"), entry("spike-v1-fixture", "engine/aip-definition")]
        for name in (*guard.OWNERS, *guard.POC_COMPILER, *guard.TEST_ONLY, "aip-protocol", "aip-runtime"):
            with self.subTest(name=name):
                self.assertTrue(any("without a local origin" in item for item in guard.check_static_tree(
                    "\n".join(lines + [f"{name} v9.0.0 (proc-macro) (*)"]), scope
                )))
        self.assertEqual(guard.check_static_tree("\n".join(lines + ["serde_derive v1.0.0 (proc-macro)"]), scope), [])

    def test_codegen_has_no_sql_adapter_or_tokio_dependency(self):
        scope = "spike-v5-sdk"
        for historical in (False, True):
            owner = "spikes/spike-v5-sdk" if historical else "engine/aip-codegen"
            lines = [entry(scope, owner), entry("spike-v1-fixture", "engine/aip-definition"), "serde v1.0.151", "serde_derive v1.0.151 (proc-macro)", "serde_derive v1.0.151 (proc-macro) (*)", "sha2 v0.10.9"]
            self.assertEqual(guard.check_static_tree("\n".join(lines), scope, historical=historical), [])
            for bad in (entry("spike-v2-read", "engine/aip-read"), entry("aip-execution", "crates/aip-execution"), entry("fake-local-macro", "crates/fake-local-macro") + " (proc-macro)", "tokio-postgres v0.7.18"):
                self.assertTrue(guard.check_static_tree("\n".join(lines + [bad]), scope, historical=historical))


class FormalSourceDiagnosticTests(unittest.TestCase):
    def test_formal_source_checks_canonical_ownership_and_refuses_historical_presence(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for owner in guard.OWNERS.values():
                for relative in (f"engine/{owner}/Cargo.toml", f"engine/{owner}/src/lib.rs"):
                    destination = root / relative
                    destination.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(guard.ROOT / relative, destination)
            (root / "crates/aip-protocol").mkdir(parents=True)
            shutil.copyfile(guard.ROOT / "crates/aip-protocol/Cargo.toml", root / "crates/aip-protocol/Cargo.toml")
            with patch.object(guard, "ROOT", root):
                self.assertEqual(guard.check_formal_sources(), [])
                self.assertEqual(len(guard.check_sources()), len(guard.OWNERS))
                wrapper = root / "spikes/spike-v1-fixture"
                wrapper.parent.mkdir()
                wrapper.symlink_to(root / "missing-wrapper")
                self.assertTrue(any("historical" in error for error in guard.check_formal_sources()))
                wrapper.unlink()
                wrapper.mkdir()
                self.assertTrue(any("historical" in error for error in guard.check_formal_sources()))
                wrapper.rmdir()
                wrapper.parent.rmdir()
                wrapper.parent.symlink_to(root / "missing-tree")
                self.assertTrue(any("historical compatibility root" in error for error in guard.check_formal_sources()))
                wrapper.parent.unlink()
                manifest = root / "engine/aip-definition/Cargo.toml"
                original = manifest.read_text()
                manifest.unlink()
                self.assertTrue(any("formal engine manifest missing" in error for error in guard.check_formal_sources()))
                manifest.write_text(original.replace('name = "spike-v1-fixture"', 'name = "wrong-owner"', 1))
                self.assertTrue(any("package identity" in error for error in guard.check_formal_sources()))
                manifest.write_text(original)
                entrypoint = root / "engine/aip-definition/src/lib.rs"
                source = entrypoint.read_bytes()
                outside = root / "engine/foreign.rs"
                outside.write_bytes(source)
                entrypoint.unlink()
                entrypoint.symlink_to(outside)
                self.assertTrue(any("formal library entrypoint" in error for error in guard.check_formal_sources()))
                entrypoint.unlink()
                entrypoint.write_bytes(source)
                manifest.write_text(original.replace("[package]\n", '[package]\nbuild = "../foreign.rs"\n', 1))
                self.assertTrue(any("formal build hook is outside" in error for error in guard.check_formal_sources()))
                manifest.write_text(original)
                protocol = root / "crates/aip-protocol/Cargo.toml"
                protocol_data = protocol.read_bytes()
                protocol.unlink()
                self.assertTrue(any("aip-protocol" in error for error in guard.check_formal_sources()))
                protocol.write_bytes(protocol_data)
                self.assertEqual(guard.check_formal_sources(), [])

    def test_explicit_formal_mode_only_runs_product_rows_default_retains_fourteen(self):
        result = SimpleNamespace(returncode=0, stdout="", stderr="")
        with patch.object(guard, "check_sources", return_value=[]) as full, \
                patch.object(guard, "check_formal_sources", return_value=[]) as formal, \
                patch.object(guard, "check_tree", return_value=[]), \
                patch.object(guard, "check_static_tree", return_value=[]), \
                patch.object(guard.subprocess, "run", return_value=result) as run:
            out = io.StringIO()
            with redirect_stdout(out):
                self.assertEqual(guard.main(["--formal-source-only"]), 0)
            self.assertEqual(run.call_count, 12)
            self.assertFalse(any("--manifest-path" in call.args[0] for call in run.call_args_list))
            self.assertIn("historical", out.getvalue())
            self.assertIn("NOT_RUN", out.getvalue())
            formal.assert_called_once()
            full.assert_not_called()
            run.reset_mock()
            with redirect_stdout(io.StringIO()):
                self.assertEqual(guard.main([]), 0)
            self.assertEqual(run.call_count, 14)
            self.assertEqual(sum("--manifest-path" in call.args[0] for call in run.call_args_list), 2)
            full.assert_called_once()
            run.reset_mock()
            with patch.object(guard, "check_formal_sources", return_value=["invalid partial group"]), \
                    patch.object(guard.sys, "stderr", io.StringIO()), redirect_stdout(io.StringIO()):
                self.assertEqual(guard.main(["--formal-source-only"]), 1)
            run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
