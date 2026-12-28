// Exercise the documented author workflow against the built product CLI, not a mock.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const binary = resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip");
const recruitment = join(root, "crates/aip-definition/fixture/recruitment.aip");
const cart = join(root, "plan-docs/expressiveness-1.0/fixtures/s17_compose_copy.aip");
const ledger = join(root, "product/tests/fixtures/calibration-ledger/ledger.aip");

// No inherited service configuration, credentials or database URLs.
const env = Object.fromEntries(["PATH", "HOME", "TMPDIR", "LANG"].filter((key) => process.env[key] !== undefined).map((key) => [key, process.env[key]]));

function run(args, code) {
  const result = spawnSync(binary, ["service", ...args], { cwd: root, env, encoding: "utf8", timeout: 30_000, maxBuffer: 4 * 1024 * 1024 });
  assert.ifError(result.error);
  assert.equal(result.signal, null, args[0]);
  // The fixed repository gen fixtures carry no credentials. Identify the language/scope
  // and report bounded stderr for unexpected generation failures instead of only "gen".
  const generation = args[0] === "gen" && !code;
  const context = generation
    ? `gen ${args[args.indexOf("--lang") + 1]} ${args.includes("--read-only") ? "read-only" : "full"}: ${result.stderr.slice(0, 1200)}`
    : args[0];
  assert.equal(result.status, code ? 1 : 0, context);
  assert.equal(code ? result.stdout : result.stderr, "", args[0]);
  const report = JSON.parse(code ? result.stderr : result.stdout);
  if (code) {
    assert.equal(report.code, code);
    assert.equal(JSON.stringify(report).includes("private-marker"), false);
  } else {
    assert.equal(report.ok, true);
  }
  return report;
}

function assertOffline(report, catalog) {
  for (const key of ["executed", "authorizationChecked", "deploymentChecked", "adapterChecked", "costMeasured"]) {
    assert.equal(report[key], false, key);
  }
  assert.equal(report.executionDigest, catalog.executionDigest);
  assert.equal(report.contractFingerprint, catalog.contractFingerprint);
}

for (const wire of ["decimal", "safe"]) {
  test(`documented author workflow, ${wire} wire`, () => {
    const dir = mkdtempSync(join(tmpdir(), "aip-author-workflow-"));
    try {
      const readInput = join(dir, "read.json");
      const extensionInput = join(dir, "extension.json");
      const writeInput = join(dir, "write.json");
      const operationInput = join(dir, "operation.json");
      const id = wire === "decimal" ? "1" : 1;
      const check = run(["check", recruitment]);
      const catalog = run(["catalog", recruitment, "--wire", wire]);
      assert.equal(check.executionDigest, catalog.executionDigest);
      assert.equal(catalog.availabilityScope, "declared-only");
      assert.equal(catalog.deploymentChecked, false);
      assert.match(catalog.contractFingerprint, /^[a-f0-9]{64}$/);
      assert.match(catalog.readOnlyContractFingerprint, /^[a-f0-9]{64}$/);
      const diff = run(["diff", recruitment, "--against", recruitment, "--wire", wire]);
      assert.equal(diff.impact, "identical-definition");
      assert.equal(diff.executionChanged, false);
      assert.equal(diff.contractChanged, false);
      assert.equal(diff.readOnlyContractChanged, false);
      assert.equal(diff.before.contractFingerprint, catalog.contractFingerprint);
      assert.equal(diff.after.executionDigest, catalog.executionDigest);

      writeFileSync(readInput, JSON.stringify({ read: "Recruitment", select: ["id"], limit: 1 }));
      const read = run(["explain-read", recruitment, "--request", readInput, "--now", "2026-12-06T00:00:00Z", "--wire", wire]);
      assertOffline(read, catalog);
      assert.equal("sql" in read, false);
      assert.equal("params" in read, false);

      writeFileSync(extensionInput, JSON.stringify({ clubId: id }));
      const extension = run(["explain-extension", recruitment, "--name", "Recruitment.stats", "--input", extensionInput, "--wire", wire]);
      assertOffline(extension, catalog);
      assert.deepEqual(extension.contract, catalog.extensionDescriptors["Recruitment.stats"]);
      assert.equal(extension.inputValidated, true);
      writeFileSync(extensionInput, JSON.stringify({ clubId: "private-marker" }));
      run(["explain-extension", recruitment, "--name", "Recruitment.stats", "--input", extensionInput, "--wire", wire], "WIRE.BAD_VALUE");

      const cartCatalog = run(["catalog", cart, "--wire", wire]);
      const compose = { compose: "Cart", targets: { ids: [id] }, steps: [
        { transition: "checkout" },
        { create: "OrderItem", values: { owner: { item: "owner" }, sku: { item: "sku" }, qty: { item: "qty" } } },
      ] };
      writeFileSync(writeInput, JSON.stringify(compose));
      const direct = run(["explain-write", cart, "--request", writeInput, "--wire", wire]);
      assertOffline(direct, cartCatalog);
      assert.equal(direct.plan.targetRowUpperBound, 2);
      assert.deepEqual(direct.plan.stepKinds, ["transition", "create"]);
      assert.deepEqual(direct.plan.cacheInvalidationTags, ["Cart", "OrderItem"]);
      writeFileSync(writeInput, JSON.stringify({ atomic: [compose] }));
      const write = run(["explain-write", cart, "--request", writeInput, "--wire", wire]);
      assertOffline(write, cartCatalog);
      assert.deepEqual(write.plan.operationKinds, ["compose"]);
      assert.equal(write.plan.targetRowUpperBound, 2);
      assert.deepEqual(write.plan.cacheInvalidationTags, ["Cart", "OrderItem"]);
      assert.equal(write.plan.effectsObserved, false);
      writeFileSync(writeInput, '{"private-marker":invalid}');
      run(["explain-write", cart, "--request", writeInput, "--wire", wire], "BAD_REQUEST");

      const ledgerCatalog = run(["catalog", ledger, "--wire", wire]);
      writeFileSync(operationInput, JSON.stringify({ windowDays: 7 }));
      const operation = run(["explain-operation", ledger, "--name", "summarizeCalibration", "--input", operationInput, "--wire", wire]);
      assertOffline(operation, ledgerCatalog);
      assert.equal(operation.idempotencyKeyRequired, true);
      assert.equal(operation.inputValidated, true);
      assert.deepEqual(operation.contract, ledgerCatalog.operations.summarizeCalibration);
      for (const [lang, filename, extra, fingerprint] of [
        ["ts", "full.ts", [], ledgerCatalog.contractFingerprint],
        ["python", "full.py", [], ledgerCatalog.contractFingerprint],
        ["ts", "read-only.ts", ["--read-only"], ledgerCatalog.readOnlyContractFingerprint],
      ]) {
        const out = join(dir, filename);
        const generated = run(["gen", ledger, "--lang", lang, "--out", out, "--wire", wire, ...extra]);
        assert.equal(generated.fingerprint, fingerprint);
        assert.ok(readFileSync(out, "utf8").includes(fingerprint), filename);
      }
      run(["gen", ledger, "--lang", "python", "--read-only", "--out", join(dir, "unsupported.py"), "--wire", wire], "BINDING_SCOPE");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
