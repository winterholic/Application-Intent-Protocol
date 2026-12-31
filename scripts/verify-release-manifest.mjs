#!/usr/bin/env node
// Read-only verification of an assembled or downloaded distribution.
// The expected SHA/tag come from the caller, never from the downloaded manifest.
import { readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { buildManifest, sha256sums } from "./make-release-manifest.mjs";

export function verifyDistribution(directory, { tag, gitSha } = {}) {
  if (typeof tag !== "string" || !tag || typeof gitSha !== "string" || !gitSha) {
    throw new Error("expected release tag and full git SHA are required");
  }
  const expected = buildManifest(directory, { tag, gitSha });
  const checks = [
    [`aip-${expected.version}-manifest.json`, JSON.stringify(expected, null, 2) + "\n"],
    ["SHA256SUMS", sha256sums(expected)],
  ];
  // Comparing canonical bytes rejects duplicate JSON keys, missing/extra entries,
  // inconsistent metadata, and checksums that do not cover the exact inventory.
  for (const [name, content] of checks) {
    if (!readFileSync(join(directory, name)).equals(Buffer.from(content, "utf8"))) {
      throw new Error(`${name} does not match the expected distribution`);
    }
  }
  return expected;
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  try {
    const args = process.argv.slice(2);
    const dist = args.shift();
    if (!dist || dist.startsWith("--")) throw new Error("dist directory is required");
    const options = new Map();
    while (args.length) {
      const key = args.shift();
      const value = args.shift();
      if (!["--tag", "--git-sha"].includes(key) || options.has(key) || !value || value.startsWith("--")) {
        throw new Error("invalid or duplicate verification option");
      }
      options.set(key, value);
    }
    const verified = verifyDistribution(resolve(dist), { tag: options.get("--tag"), gitSha: options.get("--git-sha") });
    console.log(JSON.stringify({ ok: true, version: verified.version, git_sha: verified.git_sha, files: verified.files.length }));
  } catch (error) {
    console.error(JSON.stringify({ ok: false, message: error.message }));
    process.exitCode = 1;
  }
}
