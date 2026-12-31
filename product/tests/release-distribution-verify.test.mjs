import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";
import { npmTarballName, wheelFileName, workspaceVersion } from "../tools/version.mjs";
import { buildManifest, sha256sums } from "../../scripts/make-release-manifest.mjs";
import { verifyDistribution } from "../../scripts/verify-release-manifest.mjs";

const version = workspaceVersion();
const tag = `v${version}`;
const gitSha = "a".repeat(40);
const expected = { tag, gitSha };
const manifestName = `aip-${version}-manifest.json`;
const script = fileURLToPath(new URL("../../scripts/verify-release-manifest.mjs", import.meta.url));

function fixture(t) {
  const directory = mkdtempSync(join(tmpdir(), "aip-dist-verify-"));
  t.after(() => rmSync(directory, { recursive: true, force: true }));
  const wheel = wheelFileName();
  const names = [
    ...["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin", "x86_64-apple-darwin"].map(target => `aip-${version}-${target}.tar.gz`),
    npmTarballName(), wheel, wheel.replace(/-py3-none-any\.whl$/u, ".tar.gz"),
  ];
  for (const name of names) writeFileSync(join(directory, name), `fixture ${name}\n`);
  const manifest = buildManifest(directory, expected);
  writeFileSync(join(directory, manifestName), JSON.stringify(manifest, null, 2) + "\n");
  writeFileSync(join(directory, "SHA256SUMS"), sha256sums(manifest));
  return { directory, names, manifest };
}

function run(directory, args = ["--tag", tag, "--git-sha", gitSha]) {
  return spawnSync(process.execPath, [script, directory, ...args], { encoding: "utf8" });
}

test("fresh verification is read-only and binds the expected SHA and tag", t => {
  const { directory, manifest } = fixture(t);
  const before = readFileSync(join(directory, manifestName));
  assert.deepEqual(verifyDistribution(directory, expected), manifest);
  const result = run(directory);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(JSON.parse(result.stdout), { ok: true, version, git_sha: gitSha, files: 7 });
  assert.deepEqual(readFileSync(join(directory, manifestName)), before);
  assert.throws(() => verifyDistribution(directory, { tag, gitSha: "b".repeat(40) }), /does not match/u);
});

test("changed artifact bytes cannot pass even if SHA256SUMS is regenerated", t => {
  const { directory, names } = fixture(t);
  writeFileSync(join(directory, names[0]), "changed artifact\n");
  assert.throws(() => verifyDistribution(directory, expected), /does not match/u);
  writeFileSync(join(directory, "SHA256SUMS"), sha256sums(buildManifest(directory, expected)));
  assert.throws(() => verifyDistribution(directory, expected), /does not match/u);
});

test("manifest mutations and duplicate JSON members fail closed", t => {
  const { directory, manifest } = fixture(t);
  const path = join(directory, manifestName);
  for (const altered of [
    JSON.stringify({ ...manifest, git_sha: "b".repeat(40) }, null, 2) + "\n",
    JSON.stringify({ ...manifest, files: manifest.files.slice(1) }, null, 2) + "\n",
    JSON.stringify({ ...manifest, files: [...manifest.files, manifest.files[0]] }, null, 2) + "\n",
    JSON.stringify(manifest, null, 2).replace('"version":', `"version": "${version}", "version":`) + "\n",
  ]) {
    writeFileSync(path, altered);
    assert.throws(() => verifyDistribution(directory, expected), /does not match/u);
  }
});

test("missing, extra or duplicated checksums are refused", t => {
  const { directory, manifest } = fixture(t);
  const path = join(directory, "SHA256SUMS");
  const correct = sha256sums(manifest);
  for (const altered of [correct.split("\n").slice(1).join("\n"), correct + correct.split("\n")[0] + "\n", correct + "extra\n"]) {
    writeFileSync(path, altered);
    assert.throws(() => verifyDistribution(directory, expected), /SHA256SUMS does not match/u);
  }
  rmSync(path);
  assert.notEqual(run(directory).status, 0);
});

test("unexpected inventory or a symbolic link to a manifest is refused", t => {
  const { directory, names } = fixture(t);
  const extra = join(directory, "extra.txt");
  writeFileSync(extra, "extra");
  assert.throws(() => verifyDistribution(directory, expected), /unexpected release artifact/u);
  rmSync(extra);
  const path = join(directory, manifestName);
  rmSync(path);
  symlinkSync(join(directory, names[0]), path);
  assert.throws(() => verifyDistribution(directory, expected), /non-regular/u);
});

test("CLI requires unambiguous caller metadata and never creates missing outputs", t => {
  const { directory } = fixture(t);
  for (const args of [[], ["--tag", tag], ["--git-sha", gitSha], ["--tag", tag, "--git-sha", "short"], ["--tag", tag, "--tag", tag, "--git-sha", gitSha], ["--tag", tag, "--git-sha", gitSha, "--extra", "x"]]) {
    assert.equal(run(directory, args).status, 1, JSON.stringify(args));
  }
  const path = join(directory, manifestName);
  rmSync(path);
  assert.equal(run(directory).status, 1);
  assert.throws(() => readFileSync(path), { code: "ENOENT" });
});
