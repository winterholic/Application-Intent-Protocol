"""Independent Rust failures are collected while unsafe prerequisites stay fatal."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[2]
ENGINES = [f"spike-v{number}-{name}" for number, name in
           [(1, "fixture"), (2, "read"), (3, "write"), (4, "worker"), (5, "sdk"), (6, "transport"), (11, "dev-checks")]]


FORMAL_SDK_SOURCE_TESTS = (
    "wire-json.test.ts",
    "json-validation.test.ts",
    "websocket.test.ts",
    "grouped-report.test.ts",
    "window.test.ts",
    "request-id.test.ts",
    "read-sse-refusal.test.ts",
    "query-websocket.test.ts",
    "operation-stream.test.ts",
    "scalar-validation.test.ts",
    "traverse-many.test.ts",
    "status-wait.test.ts",
    "privacy.test.ts",
    "rag.test.ts",
    "infrastructure.test.ts",
    "declarations.test.ts",
    "operations.test.ts",
)


NEUTRAL_CACHE_TESTS = (
    "product/tests/sdk-neutral-cache-policy.test.ts",
    "product/tests/sdk-neutral-aggregate-receipts.test.ts",
    "product/tests/sdk-neutral-job-cache.test.ts",
)
HISTORICAL_CACHE_TESTS = (
    "spikes/spike-v5-sdk/sdk/cache.test.ts",
    "spikes/spike-v5-sdk/sdk/lifetime.test.ts",
    "spikes/spike-v6-transport/client/aggregate.test.ts",
    "spikes/spike-v6-transport/client/job-cache.test.ts",
)
POLICY_CACHE_NATIVE_TEST = "product/tests/ordinary-policy-cache-dependency-native.test.mjs"
WORKER_AUTHOR_TEST = "product/tests/local-worker-author-contract.test.mjs"


class RustLintGateTest(unittest.TestCase):
    def test_formal_sdk_source_regression_ownership(self):
        formal = ROOT / "product/tests/sdk-source"
        self.assertEqual({path.name for path in formal.glob("*.test.ts")}, set(FORMAL_SDK_SOURCE_TESTS))
        for name in FORMAL_SDK_SOURCE_TESTS:
            with self.subTest(name=name):
                source = (formal / name).read_text()
                self.assertNotIn("spikes/", source)
                self.assertNotIn("spike-v5-sdk/", source)
                self.assertIn("../../sdk/", source)
                legacy = ROOT / "spikes/spike-v6-transport/client" / name
                self.assertEqual(legacy.read_text(),
                                 "// Historical test entrypoint; the formal product SDK owns the unchanged regression.\n"
                                 f'import "../../../product/tests/sdk-source/{name}";\n')

    def test_cache_selector_ownership_preserves_historical_generated_fact_gate(self):
        # The legacy Rust test still generates actual dependency/tag facts and invokes
        # the historical Node cache and lifetime assertions inside that fixture.
        for path in HISTORICAL_CACHE_TESTS:
            self.assertTrue((ROOT / path).is_file(), path)
        self.assertTrue((ROOT / "spikes/spike-v5-sdk/sdk/cache-fixture.json").is_file())
        rust = (ROOT / "spikes/spike-v5-sdk/tests/v5_3_cache.rs").read_text()
        self.assertIn("fn v5_3_cache_runtime()", rust)
        self.assertIn('/sdk/cache-fixture.json', rust)
        self.assertIn('.args(["--test", "cache.test.ts", "lifetime.test.ts"])', rust)
        workflow = (ROOT / ".github/workflows/focused-recovery.yml").read_text()
        node = next(line.split() for line in workflow.splitlines()
                    if line.strip().startswith("node --test prototype/tests/read-decoder.test.mjs"))
        self.assertEqual(node.count(NEUTRAL_CACHE_TESTS[0]), 1)
        self.assertNotIn(HISTORICAL_CACHE_TESTS[0], node)
        self.assertNotIn(POLICY_CACHE_NATIVE_TEST, node)
        self.assertIn("cargo test --manifest-path spikes/spike-v5-sdk/Cargo.toml --locked --target-dir target", workflow)
        preflight = (ROOT / "tools/verify-contract-preflight.sh").read_text().split()
        for path in NEUTRAL_CACHE_TESTS[1:]:
            self.assertEqual(preflight.count(path), 1, path)
        for path in HISTORICAL_CACHE_TESTS[2:]:
            self.assertNotIn(path, preflight)
        self.assertNotIn(POLICY_CACHE_NATIVE_TEST, preflight)

    def run_gate(self, fail=(), locator_enabled=True, runtime_stop=True, through_sdk=False, fail_python="", rustc_version=None, separate_analysis=False):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            for name in ("tools", "scripts", "bin", "checkout-tmp", "spikes/spike-0-ts/node_modules/.bin", "product/sdk-toolchain/node_modules/.bin"):
                (root / name).mkdir(parents=True)
            for name in ("tools/verify.sh", "scripts/verify-safe-locator.sh", "scripts/rust-toolchain.sh", "rust-toolchain.toml"):
                shutil.copyfile(ROOT / name, root / name)
            # The gate refuses a rustc other than the one rust-toolchain.toml pins, so the fixture reports the pinned one unless told otherwise.
            pinned = subprocess.run(["bash", str(root / "scripts/rust-toolchain.sh"), "version"], capture_output=True, text=True, check=True).stdout.strip()
            (root / "bin/rustc").write_text(f"#!/bin/sh\necho 'rustc {rustc_version or pinned} (fixture 2026-01-01)'\n")
            (root / "bin/rustc").chmod(0o755)
            executable = root / "bin/cargo"
            executable.write_text(f'''#!{sys.executable}
import json, os, sys
args = sys.argv[1:]
with open(os.environ["RECEIPT"], "a") as receipt:
    receipt.write(json.dumps(args) + "\\n")
if args[0] == "test":
    if "aip-test-support" in args:
        stage = "guard"
    elif "--manifest-path" in args:
        stage = "runtime-" + args[args.index("--manifest-path") + 1].split("/")[1]
    elif "aip-crypto" in args:
        stage = "runtime-crypto"
    elif "poc-runtime" in args:
        stage = "runtime-poc"
    else:
        stage = "runtime"
elif args[0] == "fmt":
    stage = "format"
elif "--manifest-path" in args:
    stage = args[args.index("--manifest-path") + 1].split("/")[1]
else:
    stage = "mysql" if "mysql,aip-cli/mysql" in args else "workspace"
if stage in json.loads(os.environ["FAIL_STAGES"]):
    print("fixture failure: " + stage, file=sys.stderr)
    sys.exit(19 if stage in ("spike-v6-transport", "runtime-spike-v6-transport") else 7)
if stage == "runtime" and os.environ["RUNTIME_STOP"] == "1":
    sys.exit(73)  # Prove the first runtime status survives later successful suites.
''')
            executable.chmod(0o755)
            for name in ("node", "npm", "psql", "python3", "mypy"):
                program = root / "bin" / name
                program.write_text("#!/bin/sh\nexit 0\n")
                program.chmod(0o755)
            (root / "bin/python3").write_text(f'''#!{sys.executable}
import json, os, sys
with open(os.environ["PYTHON_RECEIPT"], "a") as receipt:
    receipt.write(json.dumps([os.path.basename(sys.argv[0]), *sys.argv[1:]]) + "\\n")
target = os.environ["FAIL_PYTHON_SUBSTR"]
if target:
    print("fixture-python: " + " ".join(sys.argv[1:]), file=sys.stderr)
    if target in " ".join(sys.argv[1:]):
        sys.exit(89)
''')
            analysis = root / "bin" / "analysis python"
            shutil.copyfile(root / "bin/python3", analysis)
            analysis.chmod(0o700)
            (root / "bin/npm").write_text(
                '#!/bin/sh\ntouch "$NONCARGO_RECEIPT"\n' + ("exit 0\n" if through_sdk else "exit 67\n"))
            (root / "bin/node").write_text(f'''#!{sys.executable}
import json, os, sys
with open(os.environ["SDK_RECEIPT"], "a") as receipt:
    receipt.write(json.dumps(["node", *sys.argv[1:]]) + "\\n")
    receipt.write(json.dumps(["prototype-binary", os.environ.get("AIP_PROTOTYPE_BINARY", "")]) + "\\n")
    if "product/tests/local-worker-author-contract.test.mjs" in sys.argv[1:]:
        receipt.write(json.dumps(["worker-author-env", os.environ.get("TMPDIR", ""), os.environ.get("AIP_BIN", ""), os.environ.get("AIP_TSC", "")]) + "\\n")
''')
            (root / "spikes/spike-0-ts/node_modules/.bin/tsc").touch(mode=0o755)
            (root / "product/sdk-toolchain/node_modules/.bin/tsc").touch(mode=0o755)
            env = {**os.environ, "PATH": str(root / "bin") + os.pathsep + os.environ["PATH"],
                   "FAIL_STAGES": json.dumps(fail), "FAIL_PYTHON_SUBSTR": fail_python, "RECEIPT": str(root / "receipt"),
                   "RUNTIME_STOP": "1" if runtime_stop else "0", "NONCARGO_RECEIPT": str(root / "noncargo"),
                   "SDK_RECEIPT": str(root / "sdk-receipt"), "PYTHON_RECEIPT": str(root / "python-receipt"),
                   "AIP_VERIFY_FAILURE_FILE": str(root / "failure"), "AIP_TEST_DATABASE_URL": "fixture"}
            env.pop("AIP_PROTOTYPE_BINARY", None)
            env.pop("AIP_TOOLING_PYTHON", None)
            if separate_analysis:
                env["AIP_TOOLING_PYTHON"] = str(analysis)
            # Simulate inherited checkout TMPDIR and stale caller-selected tools.
            # Only the new private author stage must replace these with its own paths.
            env.update({"TMPDIR": str(root / "checkout-tmp"),
                        "AIP_BIN": str(root / "stale-aip"), "AIP_TSC": str(root / "stale-tsc")})
            if not locator_enabled:
                env.pop("AIP_VERIFY_FAILURE_FILE", None)
            result = subprocess.run(["bash", str(root / "tools/verify.sh")], env=env,
                                    capture_output=True, text=True)
            calls = [json.loads(line) for line in (root / "receipt").read_text().splitlines()] if (root / "receipt").exists() else []
            if (root / "noncargo").exists():
                calls.append(["npm-boundary"])
            if (root / "sdk-receipt").exists():
                sdk_calls = [json.loads(line) for line in (root / "sdk-receipt").read_text().splitlines()]
                for call in sdk_calls:
                    if call[0] == "prototype-binary" and call[1]:
                        call[1] = Path(call[1]).relative_to(root).as_posix()
                    if call[0] == "worker-author-env":
                        # Reject inherited, stale or relative paths: the actual command must own absolute compiled CLI/toolchain paths.
                        for index in (2, 3):
                            self.assertTrue(Path(call[index]).is_absolute(), call)
                            call[index] = Path(call[index]).relative_to(root).as_posix()
                calls.extend(sdk_calls)
            self.python_calls = ([json.loads(line) for line in (root / "python-receipt").read_text().splitlines()]
                                 if (root / "python-receipt").exists() else [])
            return result, calls, (root / "failure").read_text() if locator_enabled else ""

    def assert_all_lints_ran(self, calls):
        lints = [args for args in calls if args[0] == "clippy"]
        self.assertEqual(len(lints), 12, lints)
        self.assertEqual([args[args.index("--manifest-path") + 1].split("/")[1]
                          for args in lints if "--manifest-path" in args], ENGINES)
        self.assertTrue(all(args[-3:] == ["--", "-D", "warnings"] for args in lints))

    def test_multiple_failures_collect_all_lints_and_keep_first_locator(self):
        result, calls, locator = self.run_gate(("mysql", "spike-v6-transport"))
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assert_all_lints_ran(calls)
        self.assertFalse(any(args[:2] == ["test", "--workspace"] for args in calls))
        self.assertIn("stage=MySQL migrate service CLI all-target clippy", locator)
        self.assertIn("command=cargo clippy -p aip-migrate", locator)
        self.assertIn("exit_status=7", locator)
        self.assertIn("spike-v6-transport", result.stderr)

    def test_format_failure_also_collects_lints_without_running_runtime(self):
        result, calls, locator = self.run_gate(("format",))
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assert_all_lints_ran(calls)
        self.assertFalse(any(args[:2] == ["test", "--workspace"] for args in calls))
        self.assertIn("stage=Rust formatting", locator)

    def test_late_failure_preserves_its_status_after_following_success(self):
        result, calls, locator = self.run_gate(("spike-v6-transport",))
        self.assertEqual(result.returncode, 19, result.stderr)
        self.assert_all_lints_ran(calls)
        self.assertIn("stage=rust engine clippy: spike-v6-transport", locator)
        self.assertIn("exit_status=19", locator)

    def test_a_rustc_other_than_the_pinned_one_stops_the_gate_before_any_cargo_call(self):
        result, calls, _ = self.run_gate(rustc_version="1.98.1")
        self.assertNotEqual(result.returncode, 0, result.stdout)
        self.assertIn("not the version pinned", result.stderr)
        self.assertEqual(calls, [], "no cargo command may run on a rustc the SHA does not pin")

    def test_the_pinned_rustc_is_recorded_in_the_gate_output(self):
        result, _, _ = self.run_gate(runtime_stop=False, through_sdk=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertRegex(result.stdout, r"rust toolchain: rustc \d+\.\d+\.\d+ .*\(pinned \d+\.\d+\.\d+\)")

    def test_failure_without_ci_locator_is_still_fatal(self):
        result, calls, _ = self.run_gate(("mysql",), locator_enabled=False)
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assert_all_lints_ran(calls)
        self.assertFalse(any(args[:2] == ["test", "--workspace"] for args in calls))

    def test_success_runs_every_lint_before_runtime(self):
        result, calls, _ = self.run_gate()
        self.assertEqual(result.returncode, 73, result.stderr)
        self.assert_all_lints_ran(calls)
        self.assert_all_runtime_suites_ran(calls)
        runtime_index = next(index for index, args in enumerate(calls) if args[:2] == ["test", "--workspace"])
        self.assertTrue(all(index < runtime_index for index, args in enumerate(calls) if args[0] == "clippy"))

    def assert_all_runtime_suites_ran(self, calls):
        runtime = [args for args in calls if args[0] == "test" and "aip-test-support" not in args]
        self.assertEqual(len(runtime), 10, runtime)
        self.assertTrue(all("--no-fail-fast" in args for args in runtime), runtime)
        self.assertTrue(all("--locked" in args for args in runtime), runtime)
        self.assertEqual([args[args.index("--manifest-path") + 1].split("/")[1]
                          for args in runtime if "--manifest-path" in args], ENGINES)

    def test_runtime_failures_collect_all_engines_and_preserve_first_locator(self):
        result, calls, locator = self.run_gate(("runtime-spike-v2-read", "runtime-spike-v6-transport"), runtime_stop=False)
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assert_all_runtime_suites_ran(calls)
        self.assertNotIn(["npm-boundary"], calls)
        self.assertIn("stage=rust engine tests: spike-v2-read", locator)
        self.assertIn("command=cargo test --manifest-path spikes/spike-v2-read/Cargo.toml", locator)
        self.assertIn("exit_status=7", locator)
        self.assertIn("spike-v6-transport", result.stderr)

    def test_late_runtime_failure_is_fatal_without_locator(self):
        result, calls, _ = self.run_gate(("runtime-spike-v6-transport",), locator_enabled=False, runtime_stop=False)
        self.assertEqual(result.returncode, 19, result.stderr)
        self.assert_all_runtime_suites_ran(calls)
        self.assertNotIn(["npm-boundary"], calls)

    def test_crypto_and_poc_runtime_failures_do_not_block_other_engines(self):
        result, calls, locator = self.run_gate(("runtime-crypto", "runtime-poc"), runtime_stop=False)
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assert_all_runtime_suites_ran(calls)
        self.assertIn("stage=crypto all-feature tests", locator)
        self.assertNotIn(["npm-boundary"], calls)

    def test_all_runtime_success_continues_to_the_next_gate(self):
        result, calls, _ = self.run_gate(runtime_stop=False)
        self.assertEqual(result.returncode, 67, result.stderr)
        self.assert_all_runtime_suites_ran(calls)
        self.assertEqual(calls[-1], ["npm-boundary"])

    def test_portable_python_failure_preserves_exact_post_rust_stage(self):
        for target, stage in [("test_data.py", "portable Python job-data fixtures"),
                              ("python_frame_limit.py", "portable Python worker frame and lifecycle tests")]:
            with self.subTest(target=target):
                result, calls, locator = self.run_gate(runtime_stop=False, through_sdk=True, fail_python=target)
                self.assertEqual(result.returncode, 89, result.stderr)
                self.assertIn("stage=" + stage + "\n", locator)
                self.assertIn("exit_status=89", locator)
                self.assertIn("command=python3 ", locator)
                self.assertIn(target, locator)
                # The independent sibling suite still ran, but the next SDK gate did not.
                self.assertIn("fixture-python: -m unittest discover -s spikes/spike-v6-transport", result.stderr)
                self.assertIn("fixture-python: -W error::ResourceWarning spikes/spike-v4-worker/tests/python_frame_limit.py", result.stderr)
                self.assertFalse(any(call[0] == "node" for call in calls))

    def test_database_guard_failure_still_stops_before_lints(self):
        result, calls, locator = self.run_gate(("guard",))
        self.assertEqual(result.returncode, 7, result.stderr)
        self.assertEqual(len(calls), 1)
        self.assertIn("stage=explicit database guard tests", locator)

    def test_success_runs_both_sdk_packages_with_the_current_shared_target_binary(self):
        result, calls, _ = self.run_gate(runtime_stop=False, through_sdk=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        node_calls = [call for call in calls if call[0] == "node" and WORKER_AUTHOR_TEST not in call]
        self.assertEqual(len(node_calls), 2, node_calls)
        self.assertIn("product/tests/sdk-package.test.mjs", node_calls[0])
        for path in NEUTRAL_CACHE_TESTS:
            self.assertEqual(node_calls[0].count(path), 1, path)
        for path in HISTORICAL_CACHE_TESTS:
            self.assertNotIn(path, node_calls[0])
        self.assertEqual(node_calls[0].count(POLICY_CACHE_NATIVE_TEST), 1)
        self.assertIn(["test", "--manifest-path", "spikes/spike-v5-sdk/Cargo.toml", "--locked",
                       "--target-dir", "target", "--no-fail-fast"], calls)
        self.assertIn("product/tests/sdk-source/json-validation.test.ts", node_calls[0])
        self.assertNotIn("spikes/spike-v6-transport/client/json-validation.test.ts", node_calls[0])
        self.assertIn("prototype/tests/sdk-package.test.mjs", node_calls[0])
        # 문서 ```aip 예제 검사는 위에서 빌드한 target/debug/aip로 도는 Verify의 node 단계에 있어야 한다. 빠지면 예제가 낡아도 CI가 모른다.
        self.assertIn("product/tests/doc-aip-examples.test.mjs", node_calls[0])
        for neutral in ("product/tests/fixtures/ordinary-receipt-ledger/manifest.test.mjs",
                        "product/tests/fixtures/ordinary-receipt-ledger/targeted-manifest.test.mjs",
                        "product/tests/fixtures/calibration-reference/reference-designations.test.mjs",
                        "product/tests/fixtures/ordinary-receipt-ledger/review-envelope.test.mjs"):
            self.assertEqual(node_calls[0].count(neutral), 1, neutral)
        self.assertEqual(node_calls[1], ["node", "--test", "--test-name-pattern=^(a transition the caller may not make|a create the caller may not make)",
                                         "product/tests/policy-residual-paths.test.mjs"])
        self.assertIn(["prototype-binary", "target/debug/aip-prototype"], calls)
        self.assertTrue(any(call[0] == "test" and "prototype/Cargo.toml" in call
                            and call[call.index("--target-dir") + 1] == "target" for call in calls))

    def test_analysis_python_is_explicit_and_schema_coverage_remains_mandatory(self):
        result, _, _ = self.run_gate(runtime_stop=False, through_sdk=True, separate_analysis=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        selected = [call for call in self.python_calls if call[0] == "analysis python"]
        self.assertEqual(selected, [
            ["analysis python", "scripts/python_typecheck_tools.py", "analysis"],
            ["analysis python", "-W", "error::ResourceWarning", "-m", "unittest", "product.tests.public_declarations_schema_test"],
            ["analysis python", "-W", "error::ResourceWarning", "-m", "unittest", "discover", "-s", "tools", "-p", "test_*.py"],
            ["analysis python", "-W", "error::ResourceWarning", "-m", "unittest", "discover", "-s", "scripts", "-p", "test_*.py"],
        ])
        self.assertIn(["python3", "scripts/python_typecheck_tools.py", "check"], self.python_calls)
        self.assertEqual(sum("product.tests.public_declarations_schema_test" in call for call in self.python_calls), 1)
        self.assertTrue(any("product.tests.python_sdk_test" in call and call[0] == "python3" for call in self.python_calls))
        # Missing analysis dependency is a fatal precondition, not a fallback.
        result, calls, locator = self.run_gate(runtime_stop=False, through_sdk=True,
                                               separate_analysis=True, fail_python="python_typecheck_tools.py analysis")
        self.assertEqual(result.returncode, 89, result.stderr)
        self.assertEqual(calls, [])
        self.assertIn("stage=analysis Python jsonschema dependency", locator)
        self.assertEqual(self.python_calls, [
            ["python3", "scripts/python_typecheck_tools.py", "check"],
            ["analysis python", "scripts/python_typecheck_tools.py", "analysis"],
        ])

    def test_worker_author_private_full_only_selector(self):
        result, calls, _ = self.run_gate(runtime_stop=False, through_sdk=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        node_calls = [call for call in calls if call[0] == "node"]
        worker_calls = [call for call in node_calls if WORKER_AUTHOR_TEST in call]
        self.assertEqual(worker_calls, [["node", "--test", WORKER_AUTHOR_TEST]])
        self.assertEqual(len(node_calls), 3, node_calls)
        self.assertEqual(node_calls[0], worker_calls[0])
        self.assertEqual([call for call in calls if call[0] == "worker-author-env"],
                         [["worker-author-env", "/tmp", "target/debug/aip",
                           "product/sdk-toolchain/node_modules/.bin/tsc"]])
        self.assertIn(["build", "-p", "aip-cli", "--locked"], calls)
        self.assertIn("private local Worker author contracts", (ROOT / "tools/verify.sh").read_text())
        # The structural fake process is not a compiled-CLI or typechecker receipt.

    def test_node_step_runs_the_external_create_order_regression(self):
        # 이 시험은 빌드된 target/debug/aip와 PostgreSQL이 필요하다(AIP_BIN, AIP_TEST_DATABASE_URL). 둘 다 갖춘 곳은 Verify core의 이 node 단계뿐이라
        # 빠지면 외부 저장소 create가 권한 없는 호출자에게 유일 제약 충돌을 알리는 퇴행(policy.md D13)을 CI가 모른다.
        result, calls, _ = self.run_gate(runtime_stop=False, through_sdk=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        node_calls = [call for call in calls if call[0] == "node" and WORKER_AUTHOR_TEST not in call]
        self.assertEqual(len(node_calls), 2, node_calls)
        self.assertIn("product/tests/external-create-order.test.mjs", node_calls[0])

    def test_portable_mode_runs_both_languages_without_full_gate_prerequisites(self):
        # Deliberately omit scripts/verify-safe-locator.sh, Cargo, npm, psql,
        # compiled binaries and installed SDK toolchains.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "tools").mkdir()
            (root / "bin").mkdir()
            shutil.copyfile(ROOT / "tools/verify.sh", root / "tools/verify.sh")
            for program, variable in (("node", "NODE_EXIT"), ("python3", "PYTHON_EXIT")):
                executable = root / "bin" / program
                executable.write_text(f"""#!{sys.executable}
import json, os, sys
with open(os.environ["RECEIPT"], "a") as receipt:
    receipt.write(json.dumps([sys.argv[0].rsplit("/", 1)[-1], *sys.argv[1:]]) + "\\n")
sys.exit(int(os.environ["{variable}"]))
""")
                executable.chmod(0o755)
            for node_exit, python_exit, expected in [(0, 0, 0), (7, 0, 7), (0, 9, 9), (7, 9, 7)]:
                receipt = root / "receipt"
                receipt.write_text("")
                env = {**os.environ, "PATH": str(root / "bin") + os.pathsep + os.environ["PATH"],
                       "RECEIPT": str(receipt), "NODE_EXIT": str(node_exit), "PYTHON_EXIT": str(python_exit)}
                result = subprocess.run(["bash", str(root / "tools/verify.sh"), "--portable"],
                                        env=env, capture_output=True, text=True)
                self.assertEqual(result.returncode, expected, result.stderr)
                calls = [json.loads(line) for line in receipt.read_text().splitlines()]
                self.assertEqual([call[0] for call in calls], ["node", "python3", "python3", "python3"])
                self.assertIn("product/tests/sdk-source/json-validation.test.ts", calls[0])
                self.assertIn("product/tests/sdk-source/websocket.test.ts", calls[0])
                self.assertIn("test_data.py", calls[1])
                self.assertIn("spikes/spike-v4-worker/tests/python_frame_limit.py", calls[2])
                for path in NEUTRAL_CACHE_TESTS:
                    self.assertEqual(calls[0].count(path), 1, path)
                for path in HISTORICAL_CACHE_TESTS:
                    self.assertNotIn(path, calls[0])
                self.assertNotIn(POLICY_CACHE_NATIVE_TEST, calls[0])
                self.assertNotIn(WORKER_AUTHOR_TEST, calls[0])
                self.assertIn("product/tests/sdk-source/request-id.test.ts", calls[0])
                self.assertIn("product/tests/sdk-parity-wire.test.mjs", calls[0])
                for name in FORMAL_SDK_SOURCE_TESTS:
                    self.assertEqual(calls[0].count("product/tests/sdk-source/" + name), 1, name)
                    self.assertNotIn("spikes/spike-v6-transport/client/" + name, calls[0])
                self.assertIn("product.tests.python_sdk_test.PythonSdkTest", calls[3])
                self.assertIn("product.tests.python_sdk_contract_test", calls[3])
                self.assertIn("product.tests.python_sdk_wire_json_test", calls[3])
                self.assertIn("product.tests.python_sdk_compatibility_reads_test", calls[3])
                self.assertEqual(calls[0].count("product/tests/sdk-neutral-jobs-direct.test.ts"), 1)
                self.assertEqual(calls[0].count("product/tests/sdk-neutral-job-uuid-framing.test.ts"), 1)
                self.assertNotIn("spikes/spike-v6-transport/client/jobs.test.ts", calls[0])
                self.assertIn("product/tests/sdk-source/infrastructure.test.ts", calls[0])
                self.assertIn("product/tests/sdk-source/privacy.test.ts", calls[0])
                self.assertIn("product.tests.python_sdk_event_ws_test", calls[3])
                self.assertIn("product.tests.python_sdk_privacy_test", calls[3])
                self.assertIn("product.tests.python_sdk_infrastructure_test", calls[3])
                self.assertNotIn("product.tests.python_sdk_test", calls[3])
                self.assertEqual("portable verification passed" in result.stdout, expected == 0)

    def test_node_step_runs_the_upgrade_drill_unit_tests(self):
        # product/tools/upgrade-drill.mjs itself runs in the release gate (scripts/release-gate.sh) against a baseline build. Its decision
        # logic (stored-result preservation, rollback refusal, cleanup ownership) has unit tests that need only Node, so they run on every Verify.
        result, calls, _ = self.run_gate(runtime_stop=False, through_sdk=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        node_calls = [call for call in calls if call[0] == "node" and WORKER_AUTHOR_TEST not in call]
        self.assertEqual(len(node_calls), 2, node_calls)
        self.assertIn("product/tests/upgrade-drill.test.mjs", node_calls[0])


if __name__ == "__main__":
    unittest.main()
