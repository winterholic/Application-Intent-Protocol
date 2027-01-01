// Controlled process proof for task and compiler-receipt provenance. Does not run the AIP compiler/DB.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

const root = join(import.meta.dirname, "../..");
const digest = value => createHash("sha256").update(value).digest("hex");

function fixture(oracleSource) {
  const dir = mkdtempSync(join(tmpdir(), "aip-author-task-revision-"));
  const loop = join(dir, "tools/author-loop");
  const task = join(loop, "tasks/instrument");
  const support = join(dir, "product/test-support");
  const workspace = join(dir, "workspace");
  const trace = join(dir, "check.log");
  mkdirSync(join(task, "start"), { recursive: true });
  mkdirSync(support, { recursive: true });
  for (const name of ["eval.mjs", "lib.mjs", "arguments.mjs", "ledger-contract.mjs"]) copyFileSync(join(root, "tools/author-loop", name), join(loop, name));
  const sources = {
    "TASK.md": "# Record an instrument inspection\n",
    "start/app.aip": "actor principal\n",
    "oracle.mjs": oracleSource ?? "export const actors = {}; export const seed = ''; export const scenarios = [['inspection', async () => {}]];\n",
  };
  for (const [name, text] of Object.entries(sources)) writeFileSync(join(task, name), text);
  writeFileSync(join(support, "service-fixture.mjs"), "export async function startFixture() { return {stop: async () => {}}; } export function cleanupTemp() {}\n");
  const compiler = join(dir, "check.mjs");
  writeFileSync(compiler, `#!/usr/bin/env node
import { appendFileSync, writeFileSync } from "node:fs";
appendFileSync(process.env.TRACE, "check\\n");
if (process.env.DRIFT) writeFileSync(process.env.DRIFT, "changed task after check started\\n");
const report = {ok:true, advisories:[]};
if (process.env.DIGEST_MODE !== "missing") report.executionDigest = process.env.DIGEST_MODE || "a".repeat(64);
console.log(JSON.stringify(report));`);
  chmodSync(compiler, 0o700);
  const invoke = (args, extras = {}) => spawnSync(process.execPath, [join(loop, "eval.mjs"), ...args], {
    cwd: dir, encoding: "utf8", timeout: 10000,
    env: { ...process.env, AIP_BIN: compiler, TRACE: trace, ...extras },
  });
  const initial = invoke(["init", "instrument", workspace]);
  assert.ifError(initial.error);
  assert.equal(initial.status, 0, initial.stderr);
  const ledgerPath = join(workspace, ".author-loop/ledger.json");
  return { dir, task, sources, workspace, trace, invoke, ledgerPath,
    ledger: () => JSON.parse(readFileSync(ledgerPath, "utf8")),
    close: () => rmSync(dir, { recursive: true, force: true }),
  };
}

test("new author workspaces retain task specification, starter, and oracle provenance", { skip: process.platform === "win32" }, () => {
  const f = fixture();
  try {
    const ledger = f.ledger();
    assert.equal(ledger.taskRevision.version, "aip-author-task/1");
    const expected = Object.fromEntries(Object.entries(f.sources).map(([name, text]) => [name, digest(text)]));
    assert.deepEqual(ledger.taskRevision.files, expected);
    assert.match(ledger.taskRevision.digest, /^[a-f0-9]{64}$/u);
    const result = f.invoke(["evaluate", f.workspace]);
    assert.equal(result.status, 0, result.stderr);
    const round = f.ledger().rounds[0];
    assert.equal(round.taskRevision, ledger.taskRevision.digest);
    assert.equal(round.taskRevisionVerified, true);
    assert.equal(round.executionDigest, "a".repeat(64));
    const report = f.invoke(["report", f.workspace]);
    const [summary] = JSON.parse(report.stdout);
    assert.equal(summary.taskRevision, ledger.taskRevision.digest);
    assert.equal(summary.taskRevisionStatus, "pinned");
    const markdown = f.invoke(["report", f.workspace, "--markdown"]);
    assert.match(markdown.stdout, new RegExp(ledger.taskRevision.digest.slice(0, 12), "u"));
  } finally { f.close(); }
});

test("changed task input cannot silently change a previously initialized evaluation", { skip: process.platform === "win32" }, async t => {
  for (const path of ["TASK.md", "start/app.aip", "oracle.mjs", "workspace TASK.md", "workspace starter"]) await t.test(path, () => {
    const f = fixture();
    try {
      const before = readFileSync(f.ledgerPath);
      const changed = path === "workspace TASK.md" ? join(f.workspace, "TASK.md")
        : path === "workspace starter" ? join(f.workspace, ".author-loop/start.aip") : join(f.task, path);
      writeFileSync(changed, "changed\n");
      const result = f.invoke(["evaluate", f.workspace]);
      assert.notEqual(result.status, 0);
      assert.match(result.stderr, /task revision|task instructions|starter/iu);
      assert.equal(existsSync(f.trace), false, "must refuse before executing check");
      assert.deepEqual(readFileSync(f.ledgerPath), before);
      assert.equal(existsSync(join(f.workspace, ".author-loop/ledger.lock")), false);
    } finally { f.close(); }
  });
});

test("compiler receipt digest is mandatory and mid-evaluation drift does not produce success", { skip: process.platform === "win32" }, async t => {
  for (const DIGEST_MODE of ["missing", "not-a-digest", "a".repeat(64)+"\n"]) await t.test(DIGEST_MODE.slice(0, 12), () => {
    const f = fixture();
    try {
      const result = f.invoke(["evaluate", f.workspace], { DIGEST_MODE });
      assert.equal(result.status, 1, result.stderr);
      const [round] = f.ledger().rounds;
      assert.equal(round.ok, false);
      assert.equal(round.stage, "check");
      assert.match(round.diagnostics[0].message, /executionDigest/u);
      assert.equal(round.executionDigest, undefined);
    } finally { f.close(); }
  });
  await t.test("task changes during check", () => {
    const f = fixture();
    try {
      const result = f.invoke(["evaluate", f.workspace], { DRIFT: join(f.task, "oracle.mjs") });
      assert.equal(result.status, 1, result.stderr);
      const [round] = f.ledger().rounds;
      assert.equal(round.ok, false);
      assert.equal(round.taskRevisionVerified, false);
      assert.equal(round.code, "TASK_REVISION_CHANGED");
      assert.match(result.stdout, /task revision/iu);
      const [summary] = JSON.parse(f.invoke(["report", f.workspace]).stdout);
      assert.equal(summary.taskRevisionStatus, "drift-observed");
      assert.equal(summary.succeeded, false);
    } finally { f.close(); }
  });
});

test("historical unpinned ledgers remain reportable without inventing task provenance", { skip: process.platform === "win32" }, () => {
  const f = fixture();
  try {
    const prior = f.ledger();
    delete prior.taskRevision;
    writeFileSync(f.ledgerPath, JSON.stringify(prior));
    const [summary] = JSON.parse(f.invoke(["report", f.workspace]).stdout);
    assert.equal(summary.taskRevision, null);
    assert.equal(summary.taskRevisionStatus, "legacy-unpinned");
    const result = f.invoke(["evaluate", f.workspace]);
    assert.equal(result.status, 0, result.stderr);
    const actual = f.ledger();
    assert.equal(actual.taskRevision, undefined, "do not retroactively attest historical rounds");
    assert.match(actual.rounds[0].taskRevision, /^[a-f0-9]{64}$/u);
    assert.equal(JSON.parse(f.invoke(["report", f.workspace]).stdout)[0].taskRevisionStatus, "legacy-unpinned");
  } finally { f.close(); }
});

test("an absent, empty, or ambiguous oracle never admits a zero-scenario result", { skip: process.platform === "win32" }, async t => {
  const oracles = [
    ["missing", "export const actors = {};"],
    ["empty", "export const scenarios = [];"],
    ["duplicate", "export const scenarios = [['same', async () => {}], ['same', async () => {}]];"],
    ["not callable", "export const scenarios = [['inspection', false]];"],
    ["unloadable", "throw new Error('controlled oracle load error');"],
  ];
  for (const [label, source] of oracles) await t.test(label, () => {
    const f = fixture(source);
    try {
      const result = f.invoke(["evaluate", f.workspace]);
      assert.equal(result.status, 1, result.stderr);
      const [round] = f.ledger().rounds;
      assert.equal(round.ok, false);
      assert.equal(round.stage, "scenarios");
      assert.equal(round.scenarios.passed, 0);
      assert.equal(round.scenarios.total, null, "unknown denominator is not zero");
      assert.equal(round.scenarios.results[0].name, "task oracle setup");
      assert.equal(JSON.parse(result.stdout).scenarios, "0/?");
      const [summary] = JSON.parse(f.invoke(["report", f.workspace]).stdout);
      assert.equal(summary.finalScenarios, "0/?");
      assert.equal(summary.succeeded, false);
    } finally { f.close(); }
  });
});

test("task drift during a scenario preserves its measured result but refuses round success", { skip: process.platform === "win32" }, () => {
  const f = fixture(`
import {writeFileSync} from "node:fs";
export const actors = {};
export const seed = "";
export const scenarios = [["inspection", async () => { writeFileSync(process.env.DRIFT_SCENARIO, "revised spec"); }]];
`);
  try {
    const result = f.invoke(["evaluate", f.workspace], { DRIFT_SCENARIO: join(f.task, "TASK.md") });
    assert.equal(result.status, 1, result.stderr);
    const [round] = f.ledger().rounds;
    assert.equal(round.ok, false);
    assert.equal(round.stage, "scenarios");
    assert.equal(round.taskRevisionVerified, false);
    assert.equal(round.scenarios.passed, 1);
    assert.equal(round.scenarios.total, 1);
    assert.deepEqual(round.scenarios.results.map(({name,ok}) => [name,ok]), [["inspection",true],["task revision",false]]);
    assert.equal(JSON.parse(f.invoke(["report", f.workspace]).stdout)[0].taskRevisionStatus, "drift-observed");
  } finally { f.close(); }
});
