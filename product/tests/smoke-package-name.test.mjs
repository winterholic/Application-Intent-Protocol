import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

// Exercise the real strict SDK build and offline npm pack before the first engine invocation.
// This is deliberately NOT a live DB smoke: the engine path is absent and cannot access a DB.
for (const [label, override] of [["default", undefined], ["configured", "@aip-local-fixture/consumer-sdk"]]) {
  test(`smoke builds and packs the ${label} SDK identity before native init`, () => {
    const directory = mkdtempSync(join(tmpdir(), "aip smoke identity "));
    try {
      const definition = join(directory, "neutral.aip");
      writeFileSync(definition, "resource Parcel { field note: Text; }\n");
      // npm pack needs a writable cache even when the package is entirely local.
      // Isolate it so the regression is independent of the developer's home/cache.
      const home = join(directory, "home");
      mkdirSync(home);
      const env = {
        PATH: process.env.PATH,
        HOME: home,
        TMPDIR: process.env.TMPDIR,
        LANG: process.env.LANG,
        AIP_TEST_DATABASE_URL: "host=127.0.0.1 port=65432 dbname=aip_test_unused user=fixture",
        ...(override ? { AIP_NPM_PACKAGE: override } : {}),
      };
      const result = spawnSync(process.execPath, [
        fileURLToPath(new URL("../tools/smoke.mjs", import.meta.url)),
        "--app-definition", definition, "--bin", join(directory, "intentionally-missing-engine"), "--wire", "decimal",
      ], { env, encoding: "utf8", timeout: 120_000 });
      assert.equal(result.error, undefined);
      assert.equal(result.status, 1);
      const report = JSON.parse(result.stderr);
      assert.equal(report.stage, "init", result.stderr);
      assert.equal(report.code, "COMMAND_START", result.stderr);
      assert.equal(report.ok, false); // No native runtime success is claimed.
    } finally {
      rmSync(directory, { recursive: true, force: true });
    }
  });
}
