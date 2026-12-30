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


if __name__ == "__main__":
    unittest.main()
