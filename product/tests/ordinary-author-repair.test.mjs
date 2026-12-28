// Ordinary offline authoring repair: follow documented check/catalog/explain.
// No live service, credentials, database, or runtime execution.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, writeFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.AIP_BIN || resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip"));
const env = Object.fromEntries(["PATH", "HOME", "TMPDIR", "LANG"].filter(k => process.env[k] !== undefined).map(k => [k, process.env[k]]));

function run(args, exit = 0) {
  const result = spawnSync(binary, args, { cwd: root, env, encoding: "utf8", timeout: 30_000, maxBuffer: 4 * 1024 * 1024 });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  assert.equal(result.status, exit, args[1] || args[0]);
  assert.equal(exit ? result.stdout : result.stderr, "");
  return JSON.parse(exit ? result.stderr : result.stdout);
}

const definition = `actor principal
resource Instrument {
  fields { id: Id; displayLabel: Text(1..40); quantity: Int(0..20) }
  rows read when true
  expose read {
    select id, displayLabel, quantity
    sort id
    budget { rows 10; depth 1; deadline 2s; cost 1000 }
  }
}
`;
const request = { read: "Instrument", select: ["id", "displayLabel", "quantity"], sort: [{ field: "id" }] };

for (const wire of ["decimal", "safe"]) {
  test(`ordinary field spelling repair (${wire})`, () => {
    const dir = mkdtempSync(join(tmpdir(), "aip-author-repair-"));
    try {
      const input = join(dir, "instrument.aip");
      const read = join(dir, "read.json");
      writeFileSync(input, definition.replace("select id, displayLabel", "select id, displayLabl"));
      const rejected = run(["service", "check", input], 1);
      assert.equal(rejected.ok, false);
      assert.equal(rejected.code, "DEF.INVALID_DEFINITION");
      const diagnostic = rejected.diagnostics.find(d => d.code === "DEF.UNKNOWN_FIELD");
      assert.ok(diagnostic);
      assert.equal(diagnostic.located, true);
      assert.equal(diagnostic.line, 6);
      assert.equal(diagnostic.column, 16);
      assert.match(diagnostic.help, /displayLabel/);
      writeFileSync(input, definition);
      const check = run(["service", "check", input]);
      const catalog = run(["service", "catalog", input, "--wire", wire]);
      assert.equal(check.ok, true);
      assert.equal(catalog.ok, true);
      assert.equal(catalog.availabilityScope, "declared-only");
      assert.equal(check.executionDigest, catalog.executionDigest);

      writeFileSync(read, JSON.stringify({ ...request, select: ["id", "displayLabl", "quantity"] }));
      const explain = ["service", "explain-read", input, "--request", read, "--now", "2026-01-01T00:00:00Z", "--wire", wire];
      const badRead = run(explain, 1);
      assert.equal(badRead.ok, false);
      assert.equal(badRead.code, "WIRE.FIELD_NOT_EXPOSED");
      const guidance = run(["explain-code", badRead.code, "--json"]);
      assert.equal(guidance.code, badRead.code);
      assert.equal(guidance.retry, "never");
      writeFileSync(read, JSON.stringify(request));
      const plan = run(explain);
      assert.equal(plan.ok, true);
      for (const key of ["executed", "authorizationChecked", "deploymentChecked", "adapterChecked", "costMeasured"]) assert.equal(plan[key], false, key);
      assert.equal(plan.executionDigest, check.executionDigest);
      assert.equal(plan.contractFingerprint, catalog.contractFingerprint);
      assert.equal(plan.outputType.maxRows, 10);
      assert.equal(plan.outputType.rows.displayLabel.ty, "Text");
      assert.equal(plan.outputType.rows.quantity.ty, "Int");
      assert.equal(plan.outputType.rows.id.ty, "Id<Instrument>");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
