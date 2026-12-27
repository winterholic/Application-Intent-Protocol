import test from "node:test";
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { dirname, join, resolve } from "node:path";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const checker = resolve(repo, "scripts/check-postgres-toolchain.sh");
const serverVersionNum = "170011";
const clients = {
  psql: "psql (PostgreSQL) 17.11 (Ubuntu 17.11-1.pgdg24.04+2)",
  pg_dump: "pg_dump (PostgreSQL) 17.11 (Ubuntu 17.11-1.pgdg24.04+2)",
  pg_restore: "pg_restore (PostgreSQL) 17.11 (Ubuntu 17.11-1.pgdg24.04+2)",
};

function check(versions) {
  return spawnSync("bash", [checker, serverVersionNum, versions.psql, versions.pg_dump, versions.pg_restore], {
    cwd: repo,
    encoding: "utf8",
  });
}

test("release gate rejects any PostgreSQL client major that differs from the server", () => {
  for (const name of Object.keys(clients)) {
    const mismatched = { ...clients, [name]: clients[name].replace("17.11", "16.15").replace("17.11-", "16.15-") };
    const result = check(mismatched);
    assert.notEqual(result.status, 0, name + " mismatch should fail");
    assert.match(result.stderr, new RegExp(name + " client major 16 does not match PostgreSQL server major 17"));
  }
});

test("release gate accepts PostgreSQL 17 server and all three PostgreSQL 17 clients", () => {
  const result = check(clients);
  assert.equal(result.status, 0, result.stderr);
  assert.match(result.stdout, /PostgreSQL server major 17 matches psql, pg_dump and pg_restore major 17/);
});

const releaseGate = resolve(repo, "scripts/release-gate.sh");
const workflow = resolve(repo, ".github/workflows/aip-release-gate.yml");
const stubRoot = resolve(repo, ".aip-harness/tmp/postgres17-cli-compat-20261107");

function runReleaseGate({ override = true, missingTool, mismatchTool } = {}) {
  mkdirSync(stubRoot, { recursive: true });
  const testRoot = mkdtempSync(join(stubRoot, "case-"));
  const bin = join(testRoot, "custom-client-bin");
  mkdirSync(bin);
  const versions = {
    psql: mismatchTool === "psql" ? "16.15" : "17.11",
    pg_dump: mismatchTool === "pg_dump" ? "16.15" : "17.11",
    pg_restore: mismatchTool === "pg_restore" ? "16.15" : "17.11",
  };
  for (const [name, version] of Object.entries(versions)) {
    if (name === missingTool) continue;
    const versionOutput = `${name} (PostgreSQL) ${version} (stub)`;
    writeFileSync(join(bin, name), `#!/bin/sh\nif [ "$1" = "-XAt" ]; then echo 170011; else echo '${versionOutput}'; fi\n`, { mode: 0o755 });
  }
  writeFileSync(join(bin, "git"), "#!/bin/sh\necho stub-stop-after-toolchain >&2\nexit 77\n", { mode: 0o755 });
  const env = {
    ...process.env,
    PATH: `${bin}:${process.env.PATH}`,
    AIP_TEST_DATABASE_URL: "host=127.0.0.1 port=55432 dbname=aip_test_stub user=stub",
    AIP_TEST_ADMIN_URL: "host=127.0.0.1 port=55432 dbname=postgres user=stub",
  };
  if (override) env.AIP_PG_BIN_DIR = bin;
  else delete env.AIP_PG_BIN_DIR;
  try {
    return spawnSync("bash", [releaseGate, "--baseline", "HEAD"], { cwd: repo, env, encoding: "utf8" });
  } finally {
    rmSync(testRoot, { recursive: true, force: true });
  }
}

test("release gate accepts an absolute custom PostgreSQL bin directory without a versioned suffix", () => {
  const result = runReleaseGate();
  assert.equal(result.status, 77, result.stderr || result.stdout);
  assert.match(result.stdout, /matches psql, pg_dump and pg_restore major 17/);
  assert.match(result.stderr, /stub-stop-after-toolchain/);
});

test("release gate rejects a missing tool in a custom PostgreSQL bin directory", () => {
  const result = runReleaseGate({ missingTool: "pg_restore" });
  assert.equal(result.status, 2);
  assert.match(result.stderr, /missing PostgreSQL client tool: .*\/pg_restore/);
});

test("release gate rejects a custom PostgreSQL bin directory with a mismatched client major", () => {
  const result = runReleaseGate({ mismatchTool: "pg_dump" });
  assert.equal(result.status, 1);
  assert.match(result.stderr, /pg_dump client major 16 does not match PostgreSQL server major 17/);
});

test("release gate keeps PATH resolution when AIP_PG_BIN_DIR is unset", () => {
  const result = runReleaseGate({ override: false });
  assert.equal(result.status, 77, result.stderr || result.stdout);
  assert.match(result.stdout, /matches psql, pg_dump and pg_restore major 17/);
  assert.match(result.stderr, /stub-stop-after-toolchain/);
});

test("release workflow invokes PGDG setup noninteractively and keeps PostgreSQL 17 bin override", async () => {
  const text = readFileSync(workflow, "utf8");
  assert.match(text, /apt\.postgresql\.org\.sh\s+-y/);
  assert.match(text, /AIP_PG_BIN_DIR:\s*\/usr\/lib\/postgresql\/17\/bin/);
});


// Exercise the real gate orchestration with disposable fake tools. No actual DB,
// package, or release action is performed; the verification child is a stub.
test("release gate preserves the nested failure stage and status even when the log tail omits it", () => {
  mkdirSync(stubRoot, { recursive: true });
  const testRoot = mkdtempSync(join(stubRoot, "failure-"));
  const bin = join(testRoot, "bin");
  mkdirSync(bin);
  const stub = (name, body) => writeFileSync(join(bin, name), "#!/bin/bash\n" + body + "\n", { mode: 0o755 });
  for (const name of ["psql", "pg_dump", "pg_restore"]) {
    stub(name, 'if [[ "$1" == -XAt ]]; then echo 170011; else echo "' + name + ' (PostgreSQL) 17.11 (stub)"; fi');
  }
  stub("git", [
    'if [[ "$1" == clone ]]; then',
    '  target="${@: -1}"',
    '  mkdir -p "$target/tools"',
    '  cp "$AIP_GATE_STUB_VERIFY" "$target/tools/verify.sh"',
    '  mkdir -p "$target/scripts"',
    '  cp "$AIP_GATE_STUB_REPO/scripts/rust-toolchain.sh" "$target/scripts/rust-toolchain.sh"',
    '  cp "$AIP_GATE_STUB_REPO/rust-toolchain.toml" "$target/rust-toolchain.toml"',
    'elif [[ "$3" == rev-parse ]]; then',
    '  echo 1111111111111111111111111111111111111111',
    'fi',
  ].join("\n"));
  stub("npm", "exit 0");
  stub("cargo", 'echo "unexpected release build" >&2; exit 99');
  // The gate refuses a host whose rustc is not the one the SHA pins, so the stub reports the pinned version.
  const pinned = readFileSync(join(repo, "rust-toolchain.toml"), "utf8").match(/^channel\s*=\s*"([^"]+)"/mu)[1];
  stub("rustc", `echo "rustc ${pinned} (stub 2026-01-01)"`);
  const verify = join(testRoot, "verify.sh");
  writeFileSync(verify, [
    "set -euo pipefail",
    'printf "stage=Rust formatting\\ncommand=diagnostic-placeholder\\nexit_status=37\\n" > "$AIP_VERIFY_FAILURE_FILE"',
    "echo FIRST_FAILURE",
    "for i in {1..40}; do echo subsequent-check-output; done",
    "exit 37",
  ].join("\n"));
  const env = {
    ...process.env,
    PATH: bin + ":" + process.env.PATH,
    AIP_PG_BIN_DIR: bin,
    AIP_TEST_DATABASE_URL: "host=127.0.0.1 port=55432 dbname=aip_test_stub user=stub",
    AIP_TEST_ADMIN_URL: "host=127.0.0.1 port=55432 dbname=postgres user=stub",
    AIP_GATE_STUB_VERIFY: verify,
    AIP_GATE_STUB_REPO: repo,
  };
  try {
    const result = spawnSync("bash", [releaseGate, "--baseline", "HEAD", "--out", "evidence"], {
      cwd: testRoot, env, encoding: "utf8",
    });
    assert.equal(result.status, 37, result.stderr);
    assert.match(result.stderr, /^stage=Rust formatting$/m);
    assert.match(result.stderr, /^exit_status=37$/m);
    assert.doesNotMatch(result.stderr, /FIRST_FAILURE|diagnostic-placeholder|unexpected release build/);
    const summary = readFileSync(join(testRoot, "evidence/summary.txt"), "utf8");
    assert.match(summary, /FAIL  full-regression .*exit=37/);
    assert.doesNotMatch(summary, /release-build|ALL STEPS PASSED/);
    assert.match(readFileSync(join(testRoot, "evidence/logs/full-regression.failure.txt"), "utf8"), /^exit_status=37$/m);
    assert.match(readFileSync(join(testRoot, "evidence/logs/full-regression.log"), "utf8"), /FIRST_FAILURE/);
  } finally {
    rmSync(testRoot, { recursive: true, force: true });
  }
});
