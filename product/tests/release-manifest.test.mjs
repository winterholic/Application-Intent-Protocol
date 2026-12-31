import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { npmTarballName, releaseConfig, wheelFileName, workspaceVersion } from "../tools/version.mjs";

const repo = resolve(dirname(fileURLToPath(import.meta.url)), "../..");
const script = join(repo, "scripts/make-release-manifest.mjs");
const version = workspaceVersion();
const targets = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin", "x86_64-apple-darwin"];
const sha = "a".repeat(40);

function dist(t, omit = [], env = process.env) {
  const dir = mkdtempSync(join(tmpdir(), "aip-release-manifest-"));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const config = releaseConfig(env);
  const wheel = wheelFileName(config.pypiDistribution, version);
  const names = [
    ...targets.map((target) => `aip-${version}-${target}.tar.gz`), npmTarballName(config.npmPackage, version),
    wheel, wheel.replace(/-py3-none-any\.whl$/u, ".tar.gz"),
  ];
  for (const name of names.filter((item) => !omit.includes(item))) writeFileSync(join(dir, name), `content of ${name}\n`);
  return { dir, names };
}

const run = (dir, ...extra) => spawnSync(process.execPath, [script, dir, ...extra], { encoding: "utf8" });

function rejected(dir, result, pattern) {
  assert.equal(result.status, 1, result.stderr);
  assert.match(JSON.parse(result.stderr).message, pattern);
  assert.throws(() => readFileSync(join(dir, "SHA256SUMS")), { code: "ENOENT" });
  assert.throws(() => readFileSync(join(dir, `aip-${version}-manifest.json`)), { code: "ENOENT" });
}

test("manifest and SHA256SUMS cover every artifact and verify with shasum", (t) => {
  const { dir, names } = dist(t);
  const result = run(dir, "--tag", `v${version}`, "--git-sha", sha);
  assert.equal(result.status, 0, result.stderr);
  const manifest = JSON.parse(readFileSync(join(dir, `aip-${version}-manifest.json`), "utf8"));
  assert.equal(manifest.version, version);
  assert.equal(manifest.tag, `v${version}`);
  assert.equal(manifest.git_sha, sha);
  assert.match(manifest.protocol, /^aip-protocol\/\d+\.\d+$/u);
  assert.match(manifest.core_ir, /^aip-core\//u);
  assert.deepEqual(manifest.files.map((file) => file.name).sort(), [...names].sort());
  assert.deepEqual(manifest.files.filter((file) => file.kind === "cli-archive").map((file) => file.target).sort(), [...targets].sort());
  const check = spawnSync("shasum", ["-a", "256", "-c", "SHA256SUMS"], { cwd: dir, encoding: "utf8" });
  assert.equal(check.status, 0, check.stdout + check.stderr);
  assert.equal(readFileSync(join(dir, "SHA256SUMS"), "utf8").trim().split("\n").length, names.length);
  assert.equal(run(dir, "--tag", `v${version}`, "--git-sha", sha).status, 0, "regeneration permits only current outputs");
});

test("a tampered file fails the SHA256SUMS check", (t) => {
  const { dir, names } = dist(t);
  assert.equal(run(dir).status, 0);
  writeFileSync(join(dir, names[0]), "tampered\n");
  assert.notEqual(spawnSync("shasum", ["-a", "256", "-c", "SHA256SUMS"], { cwd: dir, encoding: "utf8" }).status, 0);
});

test("a missing platform archive or package fails before anything is written", (t) => {
  const missing = dist(t, [`aip-${version}-x86_64-apple-darwin.tar.gz`]);
  rejected(missing.dir, run(missing.dir), /x86_64-apple-darwin/u);
  const missingWheel = dist(t, [wheelFileName()]);
  rejected(missingWheel.dir, run(missingWheel.dir), /python-wheel/u);
});

test("unexpected versions, duplicate target, foreign package and stale output fail closed", (t) => {
  for (const extra of ["aip-999.0.0-x86_64-apple-darwin.tar.gz", "foreign.tgz", "foreign.whl", "foreign.tar.gz", "aip-old-manifest.json", "notes.txt"]) {
    const { dir } = dist(t);
    writeFileSync(join(dir, extra), "unexpected\n");
    rejected(dir, run(dir), /unexpected release artifact/u);
  }
});

test("zero-length artifacts, directories and symlinks are not release evidence", (t) => {
  const empty = dist(t);
  writeFileSync(join(empty.dir, empty.names[0]), "");
  rejected(empty.dir, run(empty.dir), /empty release artifact/u);
  const directory = dist(t);
  rmSync(join(directory.dir, directory.names[0]));
  mkdirSync(join(directory.dir, directory.names[0]));
  rejected(directory.dir, run(directory.dir), /non-regular/u);
  const link = dist(t);
  rmSync(join(link.dir, link.names[0]));
  symlinkSync(join(link.dir, link.names[1]), join(link.dir, link.names[0]));
  rejected(link.dir, run(link.dir), /non-regular/u);
});

test("invalid tag, short SHA and malformed CLI flags are rejected", (t) => {
  for (const [args, pattern] of [
    [["--tag", "v999.0.0"], /release tag/u], [["--git-sha", "abc123"], /full lowercase/u],
    [["--git-sha"], /invalid or duplicate/u], [["--tag", `v${version}`, "--tag", `v${version}`], /invalid or duplicate/u],
    [["--unknown", "value"], /invalid or duplicate/u],
  ]) {
    const { dir } = dist(t);
    rejected(dir, run(dir, ...args), pattern);
  }
});

test("dry-run package name overrides retain the same exact artifact rules", (t) => {
  const env = { ...process.env, AIP_NPM_PACKAGE: "@test/aip-candidate", AIP_PYPI_PACKAGE: "Aip.Candidate-SDK" };
  const { dir, names } = dist(t, [], env);
  const result = spawnSync(process.execPath, [script, dir, "--git-sha", sha], { encoding: "utf8", env });
  assert.equal(result.status, 0, result.stderr);
  const manifest = JSON.parse(readFileSync(join(dir, `aip-${version}-manifest.json`), "utf8"));
  assert.deepEqual(manifest.files.map((file) => file.name), [...names].sort());
  assert.ok(names.some((name) => name.startsWith("aip_candidate_sdk-")));
});
