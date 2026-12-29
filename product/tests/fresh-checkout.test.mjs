// DX-08: a brand-new clone of the committed HEAD runs the commands documented in every template README (see
// tools/fresh-checkout-walkthrough.mjs). It proves the docs work without anything that exists only in a working tree.
//
//   cargo build -p aip-cli && AIP_BIN=<absolute aip> node --test product/tests/fresh-checkout.test.mjs
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { join, resolve } from "node:path";
import { test } from "node:test";
import "./fresh-checkout-shell.test.mjs"; // Existing native walkthrough remains required; add controlled shell regressions.

const root = resolve(import.meta.dirname, "../..");

test("a fresh clone runs the documented commands of every template", { timeout: 900_000 }, () => {
  const bin = resolve(process.env.AIP_BIN ?? join(root, process.env.CARGO_TARGET_DIR ?? "target", "debug/aip"));
  const result = spawnSync(process.execPath, [join(root, "tools/fresh-checkout-walkthrough.mjs")], {
    cwd: root, encoding: "utf8", env: { ...process.env, AIP_BIN: bin }, timeout: 840_000, maxBuffer: 16 << 20,
  });
  assert.equal(result.status, 0, `${result.stdout}\n${result.stderr}`);
  const ok = result.stdout.split("\n").filter((line) => line.startsWith("ok  ")).length;
  assert.ok(ok >= 24, `expected every documented command to run, saw ${ok}\n${result.stdout}`);
  assert.doesNotMatch(result.stdout, /^FAIL/mu);
});
