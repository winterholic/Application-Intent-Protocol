// Offline, neutral ordinary definition impact: caller-visible versus execution-only.
// No service, database, provider, authenticated session or actual cost claim.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";

const root = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.AIP_BIN || resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip"));
const env = Object.fromEntries(["PATH", "HOME", "TMPDIR", "LANG"].filter(k => process.env[k] !== undefined).map(k => [k, process.env[k]]));
function run(args, exit = 0) {
  const result = spawnSync(binary, ["service", ...args], { cwd: root, env, encoding: "utf8", timeout: 30000, maxBuffer: 4 * 1024 * 1024 });
  assert.ifError(result.error);
  assert.equal(result.signal, null);
  assert.equal(result.status, exit, args[0]);
  assert.equal(exit ? result.stdout : result.stderr, "");
  const value = JSON.parse(exit ? result.stderr : result.stdout);
  assert.equal(value.ok, exit === 0);
  return value;
}

const before = `actor Curator
resource Curator { fields { id: Id } }
resource SampleTray {
  fields { id: Id; label: Text(1..40); available: Int(0..100) }
  rows read when true
  expose read {
    select id, label, available
    sort id
    filter label.eq
    budget { rows 20; depth 1; deadline 2s; cost 500 }
  }
}
`;
const variants = [
  ["before", before, false, null, 2000, 0],
  ["deadline", before.replace("deadline 2s", "deadline 1s"), false, null, 1000, 0],
  ["budget", before.replace("rows 20", "rows 5"), true, "resources.SampleTray.read.maxRows", 2000, 0],
  ["select", before.replace("select id, label, available", "select id, available"), true, "resources.SampleTray.read.fields.label", 2000, 1],
];

for (const wire of ["decimal", "safe"]) {
  test(`ordinary offline changed-definition impact (${wire})`, () => {
    const dir = mkdtempSync(join(tmpdir(), "aip-definition-impact-"));
    try {
      const base = join(dir, "before.aip");
      const request = join(dir, "request.json");
      const label = "tray-amber";
      writeFileSync(request, JSON.stringify({read:"SampleTray",select:["id","label","available"],sort:[{field:"id"}],filter:[{field:"label",op:"eq",value:label}],limit:4}));
      writeFileSync(base, before);
      const baselineCheck = run(["check", base]);
      for (const [name, source, changed, path, deadline, exit] of variants) {
        const file = join(dir, name+".aip");
        writeFileSync(file, source);
        const check = run(["check", file]);
        let diff;
        if (name !== "before") {
          diff = run(["diff", file, "--against", base, "--wire", wire, "--canonical"]);
          assert.equal(diff.impact, "requires-review");
          assert.equal(diff.before.executionDigest, baselineCheck.executionDigest);
          assert.equal(diff.after.executionDigest, check.executionDigest);
          assert.equal(diff.executionChanged, true);
          assert.equal(diff.contractChanged, changed);
          assert.equal(diff.readOnlyContractChanged, changed);
          for (const scope of ["allExtensions","readOnly"]) {
            const contract = diff.canonicalContract[scope];
            assert.equal(contract.legacy.changed, changed);
            assert.equal(contract.canonical.changed, changed);
            if (path) assert.ok(contract.changes.some(c=>c.path===path));
            else assert.deepEqual(contract.changes, []);
          }
        }
        for (const sql of [false, true]) {
          const plan = run(["explain-read",file,"--request",request,"--wire",wire,"--now","2026-12-28T00:00:00Z","--actor","1",...(sql ? ["--sql"] : [])],exit);
          assert.equal(JSON.stringify(plan).includes(label), false);
          if (exit) {
            assert.equal(plan.code,"WIRE.FIELD_NOT_EXPOSED");
            continue;
          }
          assert.equal(plan.executionDigest,check.executionDigest);
          if (diff) assert.equal(plan.contractFingerprint,diff.after.contractFingerprint);
          assert.equal(plan.deadlineMs,deadline);
          for (const key of ["executed","authorizationChecked","adapterChecked","deploymentChecked","runtimePreparationChecked","costMeasured"]) {
            assert.equal(plan[key],false,key);
          }
          assert.equal(plan.costEstimate,4);
          assert.equal(plan.outputType.maxRows,4);
          assert.equal(plan.outputType.rows.label.ty,"Text");
          assert.equal(plan.parameterCount,2);
          assert.equal("sql" in plan,sql);
        }
      }
    } finally {
      rmSync(dir,{recursive:true,force:true});
    }
  });
}
