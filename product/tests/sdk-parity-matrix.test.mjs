// OPS-06: machine-checked TypeScript/Python SDK parity matrix. The public surface of each SDK is extracted from the code itself
// (module exports, the members of a connected client including the helper namespaces, the Python constructor options), then
// compared with sdk-parity-matrix.json: every public name must have exactly one row, a deliberate gap needs a reason, and every
// "wire-parity" row must name scenarios that the wire test (sdk-parity-wire.test.mjs) really runs on both SDKs.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { test } from "node:test";
import * as sdk from "../sdk/index.ts";

const root = resolve(import.meta.dirname, "../..");
const matrix = JSON.parse(readFileSync(join(import.meta.dirname, "sdk-parity-matrix.json"), "utf8"));
const wireFixture = JSON.parse(readFileSync(join(import.meta.dirname, "fixtures/sdk-parity-routes.json"), "utf8"));

function typescriptSurface() {
  // A binding with a durable operation, so that jobs, files and events exist exactly as they do for a real application.
  const binding = {
    fingerprint: "a".repeat(64), idWire: "safe-number-v13", readDescriptors: {}, extensions: {},
    operations: { work: { lifetime: "durable", effect: "none", input: {}, output: {} } },
  };
  const client = sdk.connect("http://surface.invalid", "token", binding, async () => new Response("{}"));
  const members = [];
  const walk = (object, prefix) => {
    for (const key of Object.keys(object).sort()) {
      members.push(prefix + key);
      const value = object[key];
      if (value && typeof value === "object" && !Array.isArray(value)) walk(value, `${prefix}${key}.`);
    }
  };
  walk(client, "client.");
  return [...Object.keys(sdk).map(name => `export:${name}`), ...members].sort();
}

function pythonSurface() {
  const out = execFileSync("python3", ["-I", join(import.meta.dirname, "sdk_parity_surface.py")], { cwd: root, encoding: "utf8" });
  const parsed = JSON.parse(out);
  return [...parsed.exports.map(name => `export:${name}`), ...parsed.client, ...parsed.options.map(name => `option:${name}`)].sort();
}

const tsSurface = typescriptSurface();
const pySurface = pythonSurface();
const rows = matrix.rows;

test("rows are well formed and ids are unique", () => {
  const ids = rows.map(row => row.id);
  assert.equal(new Set(ids).size, ids.length, "duplicate row id");
  const statuses = new Set(["wire-parity", "tested", "idiom", "generated", "ts-only", "python-only"]);
  for (const row of rows) {
    assert.ok(statuses.has(row.status), `${row.id}: status ${row.status}`);
    assert.ok(Array.isArray(row.ts) && Array.isArray(row.python), `${row.id}: ts/python lists`);
    if (["idiom", "generated", "ts-only", "python-only"].includes(row.status)) {
      assert.ok(typeof row.reason === "string" && row.reason.length >= 40, `${row.id}: a deliberate difference needs a written reason`);
    }
    if (row.status === "ts-only") assert.deepEqual(row.python, [], `${row.id}: ts-only row lists Python names`);
    if (row.status === "python-only") assert.deepEqual(row.ts, [], `${row.id}: python-only row lists TypeScript names`);
    if (["wire-parity", "tested"].includes(row.status)) {
      assert.ok(row.ts.length > 0 && row.python.length > 0, `${row.id}: a parity row needs both sides`);
    }
  }
});

test("every public TypeScript name has exactly one matrix row and every row name exists", () => {
  const listed = rows.flatMap(row => row.ts);
  assert.deepEqual(listed.filter((name, i) => listed.indexOf(name) !== i), [], "a TypeScript name appears in two rows");
  assert.deepEqual(tsSurface.filter(name => !listed.includes(name)), [], "public TypeScript API without a matrix row");
  assert.deepEqual(listed.filter(name => !tsSurface.includes(name)), [], "matrix row names a TypeScript API that does not exist");
});

test("every public Python name has exactly one matrix row and every row name exists", () => {
  const listed = rows.flatMap(row => row.python);
  assert.deepEqual(listed.filter((name, i) => listed.indexOf(name) !== i), [], "a Python name appears in two rows");
  assert.deepEqual(pySurface.filter(name => !listed.includes(name)), [], "public Python API without a matrix row");
  assert.deepEqual(listed.filter(name => !pySurface.includes(name)), [], "matrix row names a Python API that does not exist");
});

test("wire-parity rows name scenarios that both SDKs run", () => {
  const scenarios = new Set(Object.keys(wireFixture.scenarios));
  const used = new Set();
  for (const row of rows.filter(row => row.status === "wire-parity")) {
    assert.ok(Array.isArray(row.scenarios) && row.scenarios.length > 0, `${row.id}: no scenarios`);
    for (const name of row.scenarios) { assert.ok(scenarios.has(name), `${row.id}: unknown scenario ${name}`); used.add(name); }
  }
  // A scenario nobody claims is a test without a purpose in the matrix.
  assert.deepEqual([...scenarios].filter(name => !used.has(name)), [], "scenario not referenced by any wire-parity row");
});

test("tested and generated rows point at real proof", () => {
  for (const row of rows.filter(row => ["tested", "generated"].includes(row.status))) {
    assert.ok(Array.isArray(row.proof) && row.proof.length > 0, `${row.id}: no proof`);
    for (const { file, contains } of row.proof) {
      const path = join(root, file);
      assert.ok(existsSync(path), `${row.id}: ${file} does not exist`);
      assert.ok(readFileSync(path, "utf8").includes(contains), `${row.id}: ${file} does not contain ${JSON.stringify(contains)}`);
    }
  }
});

test("the matrix covers the features the SDK documentation promises", () => {
  // A feature added to SDK.md's headline list must be added to the matrix before this passes.
  const required = ["stream", "upsert", "privacy", "jobs", "delegation", "bundle-create", "compose", "pending-recovery", "write-status", "files", "events", "rag", "messages", "objects", "aggregate", "report-window", "operation"];
  const ids = new Set(rows.map(row => row.id));
  for (const id of required) assert.ok(ids.has(id), `matrix lacks ${id}`);
  assert.ok(rows.find(row => row.id === "jobs").ts.includes("client.jobs.signal"), "jobs.signal must be listed");
});
