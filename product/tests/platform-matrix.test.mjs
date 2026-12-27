// OPS-10: the platform matrix is a checked artifact. The declared targets must equal the release build matrix, the install guide and the
// support policy; the machine running this test must be one of the declared targets and satisfy that row's dependency and sandbox
// requirements; dependency absence must fail closed instead of running a worker unsandboxed.
import assert from "node:assert/strict";
import { spawnSync, spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync, rmSync, mkdtempSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { after, test } from "node:test";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const read = (path) => readFileSync(join(root, path), "utf8");
const matrix = JSON.parse(read("product/platform-matrix.json"));
const binary = process.env.AIP_BIN ?? join(root, "target/debug/aip");
const temp = mkdtempSync(join(tmpdir(), "aip-platform-"));
after(() => rmSync(temp, { recursive: true, force: true }));

const hostTarget = () => matrix.targets.find((t) => t.os === process.platform && t.arch === process.arch);

test("the matrix is well formed and every ci-proven row names proof that exists", () => {
  assert.equal(matrix.version, "aip-platform-matrix/1");
  const targets = matrix.targets.map((t) => t.target);
  assert.equal(new Set(targets).size, targets.length, "targets are unique");
  for (const t of matrix.targets) {
    assert.equal(t.tier, "ci-proven");
    assert.ok(["bubblewrap", "seatbelt"].includes(t.sandbox), t.target);
    assert.ok(t.dependencies.node && t.dependencies.postgresql, t.target);
    assert.ok(t.proof.length >= 2, `${t.target} names its proof`);
    for (const proof of t.proof) {
      const [file, job] = proof.split(" ")[0].split("#");
      const text = read(`.github/workflows/${file}`);
      if (job) assert.match(text, new RegExp(`^  ${job}:`, "mu"), `${proof}: job exists`);
    }
  }
  assert.deepEqual(matrix.unsupported.map((u) => u.platform), ["windows"]);
});

test("declared targets equal the release build matrix, the platform CI matrix and the install guide", () => {
  const declared = matrix.targets.map((t) => [t.target, t.runner]).sort();
  const release = read(".github/workflows/release.yml");
  const fromRelease = [...release.matchAll(/- target: (\S+)\n\s+runner: (\S+)/gu)].map((m) => [m[1], m[2]]).sort();
  assert.deepEqual(fromRelease, declared, "release.yml build-cli matrix");
  const ci = read(".github/workflows/ops-gaps.yml");
  const runners = [...ci.matchAll(/^\s+- runner: (\S+)/gmu)].map((m) => m[1]).sort();
  assert.deepEqual(runners, matrix.targets.map((t) => t.runner).sort(), "ops-gaps.yml platform-matrix runners");
  const install = read("product/INSTALL.md");
  for (const t of matrix.targets) assert.ok(install.includes(`\`${t.target}\``), `INSTALL.md lists ${t.target}`);
  for (const t of matrix.targets.filter((x) => x.glibcFloor)) assert.ok(install.includes(`glibc ${t.glibcFloor}`), "INSTALL.md states the glibc floor");
});

// FINAL-18 decision 1: the Python SDK and the Python worker have different minimums and every document says both. The worker minimum is
// not a documentation choice: the worker starts `python3 -P` (3.11+), and the probe in spike-v4-worker refuses an older python3 at start.
test("the Python SDK minimum (3.9) and the Python worker minimum (3.11) are stated alike by the code, the matrix and the documents", () => {
  const sdkMinimum = read("product/python/pyproject.toml").match(/^requires-python = ">=(\d+\.\d+)"/mu)[1];
  assert.equal(sdkMinimum, "3.9");
  const lib = read("spikes/spike-v4-worker/src/lib.rs");
  assert.match(lib, /runtime_args\.extend\(\["-P"\.into\(\), "-c"\.into\(\), PYTHON_WORKER/u, "the Python worker still starts as python3 -P (3.11+)");
  const probe = read("spikes/spike-v4-worker/src/isolation.rs");
  const workerMinimum = probe.match(/const PYTHON_WORKER_MINIMUM: \(u32, u32\) = \((\d+), (\d+)\);/u).slice(1).join(".");
  assert.equal(workerMinimum, "3.11", "the start-time probe enforces the worker minimum");
  for (const t of matrix.targets) {
    const python = t.dependencies.python3;
    assert.match(python, new RegExp(`Python worker >=${workerMinimum.replace(".", "\\.")}`, "u"), `${t.target}: worker minimum`);
    assert.match(python, new RegExp(`Python SDK >=${sdkMinimum.replace(".", "\\.")}`, "u"), `${t.target}: SDK minimum`);
    assert.doesNotMatch(python, /3\.10/u, `${t.target}: no third minimum`);
  }
  const install = read("product/INSTALL.md");
  assert.match(install, /\*\*Python SDK는 Python 3\.9 이상\*\*/u);
  assert.match(install, /\*\*Python worker 확장은 서버 호스트의 `python3`가 3\.11 이상\*\*/u);
  assert.match(install, /SDK 3\.9\+, Python worker 3\.11\+/u);
  assert.match(install, /Python 3\.9 이상, 외부 의존성은 없다/u);
  assert.match(read("product/SUPPORT.md"), /Python 확장은 서버 호스트의 `python3`가 3\.11 이상일 때만 지원한다/u);
  assert.match(read("product/GETTING-STARTED.md"), /Python SDK에는 Python 3\.9 이상, Python worker 확장에는 서버 호스트의 Python 3\.11 이상/u);
  assert.match(read("product/SDK.md"), /Python 3\.9 이상에서 동작한다[^\n]*Python worker는 3\.11 이상/u);
  assert.match(read("product/python/README.md"), /Python 3\.9 이상에서 동작합니다/u);
  // A document that gives a single minimum for "Python SDK and worker" is the drift this test exists to stop.
  for (const file of ["product/INSTALL.md", "product/GETTING-STARTED.md", "product/SUPPORT.md", "product/SDK.md", "product/platform-matrix.json"]) {
    assert.doesNotMatch(read(file), /Python SDK와 Python worker[^\n.]*3\.(?:9|10) 이상|>=3\.10/u, `${file}: one minimum for both`);
  }
});

test("the Windows policy is stated, separated from the supported tiers and not contradicted by any workflow", () => {
  const [windows] = matrix.unsupported;
  assert.match(windows.reason, /no Windows runner/iu);
  assert.match(windows.revisit, /founder decision/iu);
  assert.match(read("product/INSTALL.md"), /Windows는 지원하지 않는다/u);
  assert.match(read("product/SUPPORT.md"), /Windows는 지원하지 않는다/u);
  assert.match(read("product/SUPPORT.md"), /platform-matrix\.json/u, "SUPPORT.md points at the machine-checked matrix");
  for (const file of ["release.yml", "ops-gaps.yml", "verify.yml", "app-packages.yml", "release-candidate.yml"]) {
    assert.doesNotMatch(read(`.github/workflows/${file}`), /windows-(?:latest|20|2[0-9])/u, `${file} has no Windows runner`);
  }
});

test("this machine is a declared target and satisfies its dependency and sandbox rows", () => {
  const row = hostTarget();
  assert.ok(row, `${process.platform}/${process.arch} is not a supported target`);
  const major = Number(process.versions.node.split(".")[0]);
  assert.ok(major >= Number(row.dependencies.node.replace(">=", "")), `node ${process.versions.node}`);
  const version = spawnSync(binary, ["--version"], { encoding: "utf8" });
  assert.equal(version.status, 0, version.stderr);
  const cargo = read("Cargo.toml").match(/^version = "([^"]+)"/mu)[1];
  assert.match(version.stdout, new RegExp(`aip ${cargo.replaceAll(".", "\\.")}`));
  const psql = spawnSync("psql", ["--version"], { encoding: "utf8" });
  assert.equal(psql.status, 0, "psql client present");
  if (row.sandbox === "bubblewrap") {
    const probe = spawnSync("bwrap", ["--ro-bind", "/", "/", "--unshare-net", "--dev", "/dev", "true"], { encoding: "utf8" });
    assert.equal(probe.status, 0, `bwrap usable: ${probe.stderr}`);
  } else {
    const probe = spawnSync("sandbox-exec", ["-p", "(version 1)(allow default)(deny network*)", "/usr/bin/true"], { encoding: "utf8" });
    assert.equal(probe.status, 0, `sandbox-exec usable: ${probe.stderr}`);
  }
});

test("without the sandbox executable a worker-enabled service refuses to start instead of running unisolated", async () => {
  const row = hostTarget();
  const dir = join(temp, "nosandbox");
  mkdirSync(join(dir, "extensions"), { recursive: true });
  const app = join(dir, "app.aip");
  writeFileSync(app, "resource Member { fields { id: Id } }\nactor Member\noperation read ping { input { label: Text } output { n: Int } allow actor != null effect none deadline 2s implementation \"s.ping\" }\n");
  writeFileSync(join(dir, "extensions", "s.mjs"), "export function ping(input) { return { n: 1 }; }\n");
  writeFileSync(join(dir, "service.json"), JSON.stringify({
    schema: "aip_platform_nosandbox", database_url_env: "AIP_TEST_DATABASE", listen: "127.0.0.1:0", wire: "decimal",
    auth: { issuer: "https://issuer.example", audience: "aip-api", jwks: { kind: "file", path: join(dir, "jwks.json") } },
    workers: { directory: join(dir, "extensions"), language: "node", enable_writes: false },
  }));
  writeFileSync(join(dir, "jwks.json"), JSON.stringify({ keys: [] }));
  // A PATH that has the tools the service itself needs (the binary is absolute) but neither bwrap nor sandbox-exec.
  const emptyBin = join(dir, "bin");
  mkdirSync(emptyBin);
  const env = { PATH: emptyBin, HOME: dir, AIP_TEST_DATABASE: process.env.AIP_TEST_DATABASE_URL ?? "host=127.0.0.1 port=1 dbname=none user=none" };
  const child = spawn(binary, ["service", "serve", app, "--config", join(dir, "service.json")], { env, stdio: ["ignore", "pipe", "pipe"] });
  let out = "";
  child.stdout.on("data", (c) => { out += c; });
  child.stderr.on("data", (c) => { out += c; });
  const code = await new Promise((done) => { const timer = setTimeout(() => { child.kill("SIGKILL"); done("timeout"); }, 20_000); child.once("exit", (c) => { clearTimeout(timer); done(c); }); });
  assert.notEqual(code, "timeout", "the service must not hang");
  assert.notEqual(code, 0, `refused: ${out}`);
  assert.doesNotMatch(out, /"event":"listening"/u, "never listens without isolation");
  assert.ok(row, "host row");
});
