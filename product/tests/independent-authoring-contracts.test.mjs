// Independent replacement *candidate* for the offline author-workflow coverage
// previously obtained from several domain-specific app fixtures. This is pure
// product CLI evidence; no runtime/extension execution or deployment claim.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.AIP_BIN ?? resolve(root, process.env.CARGO_TARGET_DIR ?? "target", "debug/aip"));
const fixture = join(root, "product/tests/fixtures/independent-authoring/app.aip");
const env = Object.fromEntries(["PATH", "HOME", "TMPDIR", "LANG"].filter(k => process.env[k] !== undefined).map(k => [k, process.env[k]]));
const marker = "fictional-sentinel-text";
function run(args, expectedCode) {
  const result = spawnSync(binary, ["service", ...args], { cwd: root, env, encoding: "utf8", timeout: 30_000, maxBuffer: 4 * 1024 * 1024 });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  assert.equal(result.status, expectedCode ? 1 : 0, `${args[0]}: ${result.stderr.slice(0, 1500)}`);
  assert.equal(expectedCode ? result.stdout : result.stderr, "");
  const report = JSON.parse(expectedCode ? result.stderr : result.stdout);
  if (expectedCode) {
    assert.equal(report.code, expectedCode);
    assert.equal(report.ok, false);
    assert.ok(!JSON.stringify(report).includes(marker), "diagnostic echoes synthetic input");
  } else {
    assert.equal(report.ok, true);
  }
  return report;
}

function offline(report, catalog) {
  for (const key of ["executed", "authorizationChecked", "deploymentChecked", "adapterChecked", "costMeasured"]) {
    assert.equal(report[key], false, key);
  }
  assert.equal(report.executionDigest, catalog.executionDigest);
  assert.equal(report.contractFingerprint, catalog.contractFingerprint);
}

for (const wire of ["decimal", "safe"]) {
  test(`independent authoring contract parity (${wire})`, () => {
    const dir = mkdtempSync(join(tmpdir(), "aip-independent-authoring-"));
    try {
      const file = (name, value) => {
        const p = join(dir, name);
        writeFileSync(p, typeof value === "string" ? value : JSON.stringify(value));
        return p;
      };
      const id = wire === "decimal" ? "1" : 1;
      const check = run(["check", fixture]);
      const catalog = run(["catalog", fixture, "--wire", wire]);
      assert.equal(check.executionDigest, catalog.executionDigest);
      assert.equal(catalog.availabilityScope, "declared-only");
      assert.equal(catalog.deploymentChecked, false);
      assert.match(catalog.contractFingerprint, /^[a-f0-9]{64}$/u);
      assert.match(catalog.readOnlyContractFingerprint, /^[a-f0-9]{64}$/u);
      const diff = run(["diff", fixture, "--against", fixture, "--wire", wire]);
      assert.equal(diff.impact, "identical-definition");
      assert.equal(diff.executionChanged, false);
      assert.equal(diff.contractChanged, false);
      assert.equal(diff.readOnlyContractChanged, false);
      assert.equal(diff.before.contractFingerprint, catalog.contractFingerprint);
      assert.equal(diff.after.executionDigest, catalog.executionDigest);

      const query = file("read.json", { read: "Exhibit", select: ["id"], limit: 1 });
      const read = run(["explain-read", fixture, "--request", query, "--now", "2026-12-01T00:00:00Z", "--wire", wire]);
      offline(read, catalog);
      assert.ok(!("sql" in read) && !("params" in read));

      const input = file("extension.json", { exhibit: id });
      const extension = run(["explain-extension", fixture, "--name", "Exhibit.layoutEstimate", "--input", input, "--wire", wire]);
      offline(extension, catalog);
      assert.deepEqual(extension.contract, catalog.extensionDescriptors["Exhibit.layoutEstimate"]);
      assert.equal(extension.inputValidated, true);
      writeFileSync(input, JSON.stringify({ exhibit: marker }));
      run(["explain-extension", fixture, "--name", "Exhibit.layoutEstimate", "--input", input, "--wire", wire], "WIRE.BAD_VALUE");

      const compose = { compose: "Exhibit", targets: { ids: [id] }, steps: [
        { transition: "markPrinted" },
        { create: "LabelRecord", values: { owner: { item: "owner" }, caption: { item: "caption" } } },
      ] };
      const write = file("write.json", compose);
      const direct = run(["explain-write", fixture, "--request", write, "--wire", wire]);
      offline(direct, catalog);
      assert.equal(direct.plan.targetRowUpperBound, 2);
      assert.deepEqual(direct.plan.stepKinds, ["transition", "create"]);
      assert.deepEqual(direct.plan.cacheInvalidationTags, ["Exhibit", "LabelRecord"]);
      writeFileSync(write, JSON.stringify({ atomic: [compose] }));
      const atomic = run(["explain-write", fixture, "--request", write, "--wire", wire]);
      offline(atomic, catalog);
      assert.deepEqual(atomic.plan.operationKinds, ["compose"]);
      assert.deepEqual(atomic.plan.cacheInvalidationTags, direct.plan.cacheInvalidationTags);
      assert.equal(atomic.plan.targetRowUpperBound, direct.plan.targetRowUpperBound);
      assert.equal(atomic.plan.effectsObserved, false);
      writeFileSync(write, '{"' + marker + '":invalid}');
      run(["explain-write", fixture, "--request", write, "--wire", wire], "BAD_REQUEST");

      const empty = file("operation.json", {});
      const operation = run(["explain-operation", fixture, "--name", "catalogueFormat", "--input", empty, "--wire", wire]);
      offline(operation, catalog);
      assert.equal(operation.idempotencyKeyRequired, true);
      assert.equal(operation.inputValidated, true);
      assert.deepEqual(operation.contract, catalog.operations.catalogueFormat);

      for (const [lang, filename, extra, fingerprint] of [
        ["ts", "full.ts", [], catalog.contractFingerprint],
        ["python", "full.py", [], catalog.contractFingerprint],
        ["ts", "read-only.ts", ["--read-only"], catalog.readOnlyContractFingerprint],
      ]) {
        const out = join(dir, filename);
        const generated = run(["gen", fixture, "--lang", lang, "--out", out, "--wire", wire, ...extra]);
        assert.equal(generated.fingerprint, fingerprint);
        assert.ok(readFileSync(out, "utf8").includes(fingerprint), filename);
      }
      const rejectedOutput = join(dir, "unsupported.py");
      run(["gen", fixture, "--lang", "python", "--read-only", "--out", rejectedOutput, "--wire", wire], "BINDING_SCOPE");
      assert.equal(existsSync(rejectedOutput), false);
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
}

for (const wire of ["decimal", "safe"]) {
  test(`current canonical and public discovery on neutral input (${wire})`, () => {
    const legacy = run(["catalog", fixture, "--wire", wire]);
    const canonical = run(["catalog", fixture, "--canonical", "--wire", wire]);
    assert.equal(canonical.pinnedFingerprint, "legacy");
    assert.equal(canonical.legacyFingerprints["all-extensions"], legacy.contractFingerprint);
    assert.equal(canonical.legacyFingerprints.extensions, legacy.readOnlyContractFingerprint);
    assert.equal(canonical.canonicalVersion, "aip-canonical-contract/1");
    assert.equal(canonical.deploymentChecked, false);
    const diff = run(["diff", fixture, "--against", fixture, "--canonical", "--wire", wire]);
    assert.equal(diff.canonicalContract.pinnedFingerprint, "legacy");
    assert.equal(diff.canonicalContract.allExtensions.agreement, "identical");
    assert.equal(diff.canonicalContract.readOnly.agreement, "identical");
    const report = run(["catalog", fixture, "--public", "--wire", wire]);
    assert.equal(report.contractFingerprint, legacy.contractFingerprint);
    const used = report.declarations.featuresInUse;
    const builtIn = new Set(report.featureCatalog.features.map(f => f.id));
    for (const id of Object.keys(used)) assert.ok(builtIn.has(id), id);
    assert.deepEqual(used["expose.extension"], ["Exhibit.layoutEstimate"]);
    assert.deepEqual(used["expose.compose"], ["Exhibit"]);
    assert.deepEqual(used["operation.job"], ["catalogueFormat"]);
  });
}
