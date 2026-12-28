// Exercise a standalone progressive product example, without a DB or private
// project source. Only the product CLI's actual JSON determines acceptance.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { score } from "../examples/workshop-inventory/catalogue.mjs";

const root = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.AIP_BIN ?? resolve(root, process.env.CARGO_TARGET_DIR ?? "target", "debug/aip"));
const example = join(root, "product/examples/workshop-inventory");
const stages = ["01-basic.aip", "02-small-page.aip", "03-composed.aip", "04-custom-score.aip"].map(n => join(example, n));
// No inherited test DB, service config or arbitrary provider credentials.
const env = Object.fromEntries(["PATH", "HOME", "TMPDIR", "LANG"].filter(k => process.env[k] !== undefined).map(k => [k, process.env[k]]));
function cli(args, { reject = false } = {}) {
  const result = spawnSync(binary, args, { cwd: root, env, encoding: "utf8", timeout: 30_000, maxBuffer: 4 * 1024 * 1024 });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  assert.equal(result.status, reject ? 1 : 0, `${args.join(" ")}: ${result.stderr.slice(0, 1200)}`);
  assert.equal(reject ? result.stdout : result.stderr, "");
  return JSON.parse(reject ? result.stderr : result.stdout);
}
const service = (args, opts) => cli(["service", ...args], opts);
const text = (file) => readFileSync(file, "utf8");
const fileScope = (fn) => {
  const dir = mkdtempSync(join(tmpdir(), "aip-workshop-authoring-"));
  try { return fn(dir); } finally { rmSync(dir, { recursive: true, force: true }); }
};

test("partial override changes only one documented budget value in the base definition", () => {
  assert.equal(text(stages[1]), text(stages[0]).replace("budget { rows 20;", "budget { rows 5;"));
  assert.notEqual(text(stages[0]), text(stages[1]));
  for (const stage of stages.slice(0, 3)) assert.equal(service(["check", stage]).workers.required, false);
  assert.equal(service(["check", stages[3]]).workers.required, true);
});

for (const wire of ["decimal", "safe"]) {
  test(`authoring ${wire}: discover read/write/compose, inspect change and generate language bindings`, () => fileScope(dir => {
    const [base, partial, combined, extended] = stages.map(file => service(["catalog", file, "--wire", wire]));
    for (const catalog of [base, partial, combined, extended]) {
      assert.equal(catalog.availabilityScope, "declared-only");
      assert.equal(catalog.adapterChecked, false);
      assert.equal(catalog.dependenciesChecked, false);
      assert.match(catalog.contractFingerprint, /^[a-f0-9]{64}$/u);
    }
    assert.equal(base.readDescriptors.Tool.maxRows, 20);
    assert.equal(partial.readDescriptors.Tool.maxRows, 5);
    assert.deepEqual(partial.read.Tool.budget, { ...base.read.Tool.budget, rows: 5 });
    assert.deepEqual(partial.apply, base.apply);
    assert.deepEqual(partial.createContractDescriptors, base.createContractDescriptors);
    assert.deepEqual(partial.read.Tool.filter, base.read.Tool.filter);
    assert.deepEqual(partial.read.Tool.sort, base.read.Tool.sort);
    const diff = service(["diff", stages[1], "--against", stages[0], "--wire", wire]);
    assert.equal(diff.executionChanged, true);
    assert.equal(diff.contractChanged, true);
    assert.equal(diff.compatibilityAssessed, false, "offline diff does not approve deployment compatibility");
    assert.deepEqual(diff.publicSurface.read.changed, ["Tool"]);
    assert.deepEqual(diff.publicSurface.apply.changed, []);
    assert.deepEqual(combined.composeContractDescriptors.Tool.transitions, ["review"]);
    assert.ok(combined.composeContractDescriptors.Tool.creates.Inspection);
    assert.equal(combined.readDescriptors.Tool.maxRows, 5);
    assert.deepEqual(combined.read.Tool, extended.read.Tool);
    assert.deepEqual(combined.composeContractDescriptors, extended.composeContractDescriptors);
    const request = join(dir, "review.json");
    const id = wire === "decimal" ? "1" : 1;
    const shape = { compose: "Tool", targets: { ids: [id] }, steps: [
      { transition: "review" },
      { create: "Inspection", values: { owner: { item: "owner" }, label: { item: "label" }, condition: { item: "condition" } } },
    ] };
    writeFileSync(request, JSON.stringify(shape));
    const plan = service(["explain-write", stages[2], "--request", request, "--wire", wire]);
    assert.equal(plan.executed, false);
    assert.equal(plan.authorizationChecked, false);
    assert.equal(plan.contractFingerprint, combined.contractFingerprint);
    assert.equal(plan.plan.targetRowUpperBound, 2);
    assert.deepEqual(plan.plan.stepKinds, ["transition", "create"]);
    assert.deepEqual(plan.plan.cacheInvalidationTags, ["Inspection", "Tool"]);

    const input = join(dir, "score.json");
    writeFileSync(input, JSON.stringify({ surfaces: 3, completeness: 4 }));
    const operation = service(["explain-operation", stages[3], "--name", "catalogueScore", "--input", input, "--wire", wire]);
    assert.equal(operation.inputValidated, true);
    assert.equal(operation.executed, false);
    assert.equal(operation.idempotencyKeyRequired, true);
    assert.deepEqual(operation.contract, extended.operations.catalogueScore);
    for (const [lang, output] of [["ts", "binding.ts"], ["python", "binding.py"]]) {
      const out = join(dir, output);
      const generated = service(["gen", stages[3], "--lang", lang, "--out", out, "--wire", wire]);
      assert.equal(generated.fingerprint, extended.contractFingerprint);
      assert.ok(text(out).includes(generated.fingerprint));
    }
  }));

  test(`public machine discovery ${wire}: only declared example features and consumer descriptors`, () => {
    const { declarations } = service(["catalog", stages[3], "--public", "--wire", wire]);
    assert.equal(declarations.version, "aip-public-declarations/1");
    assert.equal(declarations.scope, "declared-public");
    assert.equal(declarations.resources.Tool.read.maxRows, 5);
    assert.deepEqual(declarations.resources.Tool.compose.transitions, ["review"]);
    assert.deepEqual(declarations.featuresInUse["expose.compose"], ["Tool"]);
    assert.deepEqual(declarations.featuresInUse["operation.job"], ["catalogueScore"]);
    assert.ok(declarations.operations.catalogueScore);
  });
}

test("common authoring mistakes have registered, actionable diagnoses; correcting the exact typo preserves the reference contract", () => fileScope(dir => {
  const original = text(stages[0]);
  const correct = service(["check", stages[0]]);
  const mistakes = [
    ["select id, label", "select id, lable", "DEF.UNKNOWN_FIELD", "label"],
    ["rows 20", "rows twenty", "DEF.PARSE_EXPECTED", "budget"],
    ["from reviewed = false; ", "", "DEF.MISSING_ITEM", "from"],
  ];
  for (const [good, bad, code, hint] of mistakes) {
    const path = join(dir, "candidate.aip");
    const changed = original.replace(good, bad);
    assert.notEqual(changed, original);
    writeFileSync(path, changed);
    const failure = service(["check", path], { reject: true });
    assert.equal(failure.ok, false);
    assert.equal(failure.code, "DEF.INVALID_DEFINITION");
    const diag = failure.diagnostics.find(d => d.code === code);
    assert.ok(diag, JSON.stringify(failure.diagnostics));
    assert.ok(diag.line > 0 && diag.column > 0, "located diagnosis");
    assert.ok(diag.help.includes(hint), diag.help);
    assert.ok(diag.help.includes("fix:"), diag.help);
    const registry = cli(["explain-code", code, "--json"]);
    assert.equal(registry.code, code);
    assert.ok(registry.fix.length > 0);
    // Restore the intended source, rather than loosening the review condition or
    // adding an accidental field that simply makes a typo compile.
    writeFileSync(path, original);
    assert.equal(service(["check", path]).executionDigest, correct.executionDigest);
  }
}));

test("custom algorithm's exact finite domain has monotonic, bounded integer scores", () => {
  for (let surfaces = 1; surfaces <= 5; surfaces++) {
    for (let completeness = 1; completeness <= 5; completeness++) {
      const { points } = score({ surfaces, completeness });
      assert.ok(Number.isInteger(points) && points >= 0 && points <= 100);
      if (surfaces > 1) assert.ok(points > score({ surfaces: surfaces - 1, completeness }).points);
      if (completeness > 1) assert.ok(points > score({ surfaces, completeness: completeness - 1 }).points);
    }
  }
  assert.deepEqual(score({ surfaces: 3, completeness: 4 }), { points: 57 });
  assert.deepEqual(score({ surfaces: 5, completeness: 5 }), { points: 100 });
});
