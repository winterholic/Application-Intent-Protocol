// Exercise the documented author workflow against the built product CLI, not a mock.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { test } from "node:test";
import "./aggregate-authoring-catalog.test.mjs"; // Local request discovery also runs through the official CLI.

const root = resolve(import.meta.dirname, "../..");
const binary = resolve(process.env.AIP_BIN || resolve(root, process.env.CARGO_TARGET_DIR || "target", "debug/aip"));

// Independently authored calibration archive: a technician closes one
// calibration into its durable measurement record; a station-scoped count
// feeds a read extension and a managed job can prepare an inspection digest.
// The offline workflow tests need no customer project, ported DSL, or worker.
const definition = `
resource Technician { fields { id: Id; active: Bool } }
actor Technician
resource Station { fields { id: Id; label: Text(1..40) } }
access activeTechnician(t: Technician) = t.active = true
resource Calibration {
  fields { id: Id; technician: Technician; station: Station; sampleCode: Text(1..40); reading: Int(1..100); archived: Bool }
  rows read when technician = actor
  expose read { select id, sampleCode, reading, archived; filter reading.gte, archived.eq; sort id; budget { rows 50; depth 1; deadline 2s; cost 1000 } }
  transition archive { allow technician = actor; from archived = false; to archived = true }
  expose apply archive { target id; bulk maxRows 20 }
  expose compose { bulk maxRows 20; sameScope technician; transitions archive; create Measurement from this.technician, this.station, this.sampleCode, this.reading }
  extension read stationSummary {
    input { stationId: Station.Id }
    output { completed: Int }
    access Measurement.completedCount
    effect none
    deadline 2s
    implementation "calibration.stationSummary"
  }
  extension write archiveOne {
    input { id: Calibration.Id }
    output { count: Int }
    access Calibration.archive
    effect db
    deadline 2s
    implementation "calibration.archiveOne"
  }
}
resource Measurement {
  fields { id: Id; technician: Technician; station: Station; sampleCode: Text(1..40); reading: Int(1..100) }
  rows read when technician = actor
  expose create { allow technician = actor; fields technician, station, sampleCode, reading }
  aggregate completedCount: Int {
    input { stationId: Station.Id }
    sourceAccess activeTechnician(actor)
    where station.id = input.stationId
    callerFilter none
    rowOutput none
    release count
  }
  expose aggregate completedCount
}
operation job prepareInspectionDigest {
  input { }
  output { count: Int(0..100000); batches: Int(0..100) }
  allow actor != null
  access read.Calibration, files.reports, events.notifications
  effect managed
  deadline 120s
  implementation "calibration.prepareInspectionDigest"
}
`;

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
      const app = join(dir, "app.aip");
      writeFileSync(app, definition);
      const readInput = join(dir, "read.json");
      const extensionInput = join(dir, "extension.json");
      const writeInput = join(dir, "write.json");
      const operationInput = join(dir, "operation.json");
      const id = wire === "decimal" ? "1" : 1;
      const check = run(["check", app]);
      const catalog = run(["catalog", app, "--wire", wire]);
      assert.equal(check.executionDigest, catalog.executionDigest);
      assert.equal(catalog.availabilityScope, "declared-only");
      assert.equal(catalog.deploymentChecked, false);
      assert.match(catalog.contractFingerprint, /^[a-f0-9]{64}$/);
      assert.match(catalog.readOnlyContractFingerprint, /^[a-f0-9]{64}$/);
      assert.notEqual(catalog.readOnlyContractFingerprint, catalog.contractFingerprint, "write-extension binding scope differs");
      assert.deepEqual(catalog.writeExtensionDescriptors["Calibration.archiveOne"].access, ["Calibration.archive"]);
      const diff = run(["diff", app, "--against", app, "--wire", wire]);
      assert.equal(diff.impact, "identical-definition");
      assert.equal(diff.executionChanged, false);
      assert.equal(diff.contractChanged, false);
      assert.equal(diff.readOnlyContractChanged, false);
      assert.equal(diff.before.contractFingerprint, catalog.contractFingerprint);
      assert.equal(diff.after.executionDigest, catalog.executionDigest);

      writeFileSync(readInput, JSON.stringify({ read: "Calibration", select: ["id"], limit: 1 }));
      const read = run(["explain-read", app, "--request", readInput, "--now", "2026-12-06T00:00:00Z", "--wire", wire]);
      assertOffline(read, catalog);
      assert.equal("sql" in read, false);
      assert.equal("params" in read, false);

      writeFileSync(extensionInput, JSON.stringify({ stationId: id }));
      const extension = run(["explain-extension", app, "--name", "Calibration.stationSummary", "--input", extensionInput, "--wire", wire]);
      assertOffline(extension, catalog);
      assert.deepEqual(extension.contract, catalog.extensionDescriptors["Calibration.stationSummary"]);
      assert.equal(extension.inputValidated, true);
      assert.deepEqual(extension.contract.input.stationId, {type:"Id",nullable:false});
      assert.deepEqual(extension.contract.output.completed, {type:"Int",nullable:false});
      writeFileSync(extensionInput, JSON.stringify({ stationId: "private-marker" }));
      run(["explain-extension", app, "--name", "Calibration.stationSummary", "--input", extensionInput, "--wire", wire], "WIRE.BAD_VALUE");

      // The same declaration's standalone aggregate is callable without
      // inventing an endpoint; its required typed input is independently
      // validated by the official planner.
      writeFileSync(readInput, JSON.stringify({aggregate:"Measurement.completedCount",input:{stationId:id}}));
      const aggregate = run(["explain-read", app, "--request", readInput, "--now", "2026-12-06T00:00:00Z", "--wire", wire]);
      assertOffline(aggregate, catalog);
      assert.equal(aggregate.outputType.value.ty, "Int");
      assert.equal(aggregate.nullIsDenied, true);
      writeFileSync(readInput, JSON.stringify({aggregate:"Measurement.completedCount"}));
      run(["explain-read", app, "--request", readInput, "--now", "2026-12-06T00:00:00Z", "--wire", wire], "WIRE.BAD_REQUEST");
      writeFileSync(readInput, JSON.stringify({aggregate:"Measurement.completedCount",input:{stationId:id},filter:[]}));
      run(["explain-read", app, "--request", readInput, "--now", "2026-12-06T00:00:00Z", "--wire", wire], "WIRE.FILTER_NOT_ALLOWED");

      const composeCatalog = run(["catalog", app, "--wire", wire]);
      const compose = { compose: "Calibration", targets: { ids: [id] }, steps: [
        { transition: "archive" },
        { create: "Measurement", values: { technician: { item: "technician" }, station: { item: "station" }, sampleCode: { item: "sampleCode" }, reading: { item: "reading" } } },
      ] };
      writeFileSync(writeInput, JSON.stringify(compose));
      const direct = run(["explain-write", app, "--request", writeInput, "--wire", wire]);
      assertOffline(direct, composeCatalog);
      assert.equal(direct.plan.targetRowUpperBound, 2);
      assert.deepEqual(direct.plan.stepKinds, ["transition", "create"]);
      assert.deepEqual(direct.plan.cacheInvalidationTags, ["Calibration", "Measurement"]);
      writeFileSync(writeInput, JSON.stringify({ atomic: [compose] }));
      const write = run(["explain-write", app, "--request", writeInput, "--wire", wire]);
      assertOffline(write, composeCatalog);
      assert.deepEqual(write.plan.operationKinds, ["compose"]);
      assert.equal(write.plan.targetRowUpperBound, 2);
      assert.deepEqual(write.plan.cacheInvalidationTags, ["Calibration", "Measurement"]);
      assert.equal(write.plan.effectsObserved, false);
      writeFileSync(writeInput, '{"private-marker":invalid}');
      run(["explain-write", app, "--request", writeInput, "--wire", wire], "BAD_REQUEST");

      const operationCatalog = run(["catalog", app, "--wire", wire]);
      writeFileSync(operationInput, "{}");
      const operation = run(["explain-operation", app, "--name", "prepareInspectionDigest", "--input", operationInput, "--wire", wire]);
      assertOffline(operation, operationCatalog);
      assert.equal(operation.idempotencyKeyRequired, true);
      assert.equal(operation.inputValidated, true);
      assert.deepEqual(operation.contract, operationCatalog.operations.prepareInspectionDigest);
      assert.equal(operation.contract.effect, "managed");
      assert.equal(operation.contract.lifetime, "durable");
      assert.equal(operation.contract.deadlineMs, 120000);
      assert.deepEqual(operation.contract.output.batches.range, [0,100]);
      for (const [lang, filename, extra, fingerprint] of [
        ["ts", "full.ts", [], operationCatalog.contractFingerprint],
        ["python", "full.py", [], operationCatalog.contractFingerprint],
        ["ts", "read-only.ts", ["--read-only"], operationCatalog.readOnlyContractFingerprint],
      ]) {
        const out = join(dir, filename);
        const generated = run(["gen", app, "--lang", lang, "--out", out, "--wire", wire, ...extra]);
        assert.equal(generated.fingerprint, fingerprint);
        assert.ok(readFileSync(out, "utf8").includes(fingerprint), filename);
      }
      run(["gen", app, "--lang", "python", "--read-only", "--out", join(dir, "unsupported.py"), "--wire", wire], "BINDING_SCOPE");
    } finally {
      rmSync(dir, { recursive: true, force: true });
    }
  });
}
