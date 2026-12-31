#!/usr/bin/env node
// dist 디렉터리의 산출물로 SHA256SUMS와 aip-<version>-manifest.json을 만든다.
// 사용: node scripts/make-release-manifest.mjs <dist-dir> [--tag vX.Y.Z] [--git-sha <sha>]
import { createHash } from "node:crypto";
import { lstatSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { npmTarballName, protocolVersion, repoRoot, wheelFileName, workspaceVersion } from "../product/tools/version.mjs";

const TARGETS = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-apple-darwin", "x86_64-apple-darwin"];

export function describeFile(name) {
  const archive = /^aip-.+-(x86_64|aarch64)-(unknown-linux-gnu|apple-darwin)\.tar\.gz$/u.exec(name);
  if (archive) return { kind: "cli-archive", target: `${archive[1]}-${archive[2]}` };
  if (name.endsWith(".tgz")) return { kind: "npm-tarball", target: null };
  if (name.endsWith(".whl")) return { kind: "python-wheel", target: null };
  if (name.endsWith(".tar.gz")) return { kind: "python-sdist", target: null };
  return { kind: "other", target: null };
}

export function buildManifest(dist, { tag = null, gitSha = null } = {}) {
  const version = workspaceVersion();
  if (tag !== null && tag !== `v${version}`) throw new Error("release tag does not match workspace version");
  if (gitSha !== null && (typeof gitSha !== "string" || !/^[a-f0-9]{40}$/u.test(gitSha) || gitSha.length !== 40)) {
    throw new Error("git SHA must be a full lowercase commit SHA");
  }
  const coreIr = /pub const CORE_IR_VERSION: &str = "([^"]+)";/u.exec(readFileSync(resolve(repoRoot, "crates/aip-ir/src/lib.rs"), "utf8"))?.[1];
  if (!coreIr) throw new Error("missing CORE_IR_VERSION");
  const wheel = wheelFileName();
  const sdist = wheel.replace(/-py3-none-any\.whl$/u, ".tar.gz");
  const expected = new Set([...TARGETS.map((target) => `aip-${version}-${target}.tar.gz`), npmTarballName(), wheel, sdist]);
  const outputs = new Set(["SHA256SUMS", `aip-${version}-manifest.json`]);
  const names = readdirSync(dist).sort();
  for (const name of names) {
    const file = lstatSync(join(dist, name));
    if (!file.isFile() || file.isSymbolicLink()) throw new Error(`non-regular artifact or output: ${name}`);
    if (!expected.has(name) && !outputs.has(name)) throw new Error(`unexpected release artifact: ${name}`);
  }
  for (const name of expected) {
    if (!names.includes(name)) throw new Error(`missing ${describeFile(name).kind} artifact: ${name}`);
  }
  const files = [...expected].sort().map((name) => {
    const bytes = readFileSync(join(dist, name));
    if (bytes.length === 0) throw new Error(`empty release artifact: ${name}`);
    return { name, sha256: createHash("sha256").update(bytes).digest("hex"), size: bytes.length, ...describeFile(name) };
  });
  return { version, git_sha: gitSha, tag, protocol: protocolVersion(), core_ir: coreIr, files };
}

export function sha256sums(manifest) {
  return manifest.files.map((file) => `${file.sha256}  ${file.name}`).join("\n") + "\n";
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const dist = args.shift();
  try {
    if (!dist || dist.startsWith("--")) throw new Error("dist directory is required");
    const options = new Map();
    while (args.length) {
      const key = args.shift();
      const value = args.shift();
      if (!["--tag", "--git-sha"].includes(key) || options.has(key) || !value || value.startsWith("--")) {
        throw new Error("invalid or duplicate manifest option");
      }
      options.set(key, value);
    }
    const directory = resolve(dist);
    const manifest = buildManifest(directory, { tag: options.get("--tag") ?? null, gitSha: options.get("--git-sha") ?? null });
    writeFileSync(join(directory, "SHA256SUMS"), sha256sums(manifest));
    writeFileSync(join(directory, `aip-${manifest.version}-manifest.json`), JSON.stringify(manifest, null, 2) + "\n");
    console.log(JSON.stringify({ ok: true, version: manifest.version, files: manifest.files.length }));
  } catch (error) {
    console.error(JSON.stringify({ ok: false, message: error.message }));
    process.exit(1);
  }
}
