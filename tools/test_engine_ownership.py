"""Negative controls for the locked dependency ownership guard."""
import importlib.util
from pathlib import Path
import unittest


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


    def test_codegen_has_no_sql_adapter_or_tokio_dependency(self):
        scope = "spike-v5-sdk"
        for historical in (False, True):
            owner = "spikes/spike-v5-sdk" if historical else "engine/aip-codegen"
            lines = [entry(scope, owner), entry("spike-v1-fixture", "engine/aip-definition"), "serde v1.0.151", "serde_derive v1.0.151 (proc-macro)", "serde_derive v1.0.151 (proc-macro) (*)", "sha2 v0.10.9"]
            self.assertEqual(guard.check_static_tree("\n".join(lines), scope, historical=historical), [])
            for bad in (entry("spike-v2-read", "engine/aip-read"), entry("aip-execution", "crates/aip-execution"), entry("fake-local-macro", "crates/fake-local-macro") + " (proc-macro)", "tokio-postgres v0.7.18"):
                self.assertTrue(guard.check_static_tree("\n".join(lines + [bad]), scope, historical=historical))


if __name__ == "__main__":
    unittest.main()
