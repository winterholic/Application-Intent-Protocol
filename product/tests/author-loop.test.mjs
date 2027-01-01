// DX-07: the author-loop evaluation harness. Pure helpers are tested offline; the live part drives scripted "authors" through a
// real `aip service check` and a live service on a disposable PostgreSQL, so success, correction counts and the refusal of weak
// solutions are the harness's own measurements, not claims.
//
//   cargo build -p aip-cli && AIP_BIN=<aip> node --test --test-concurrency=1 product/tests/author-loop.test.mjs
import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { lineEdits, renderComparison, summarize, validateUsage } from "../../tools/author-loop/lib.mjs";
import "./author-loop-arguments.test.mjs";
import "./author-ledger-contract.test.mjs";
import "./author-loop-offline-check.test.mjs"; // The existing verification suite retains live tests and includes local check-stage regressions.
import "./author-loop-task-revision.test.mjs"; // Retain task and compiler-receipt provenance checks.
import "./author-loop-cleanup.test.mjs"; // The same suite includes the controlled cleanup-failure ledger regression.

const root = join(import.meta.dirname, "../..");
const temp = mkdtempSync(join(tmpdir(), "aip-author-loop-test-"));
after(() => rmSync(temp, { recursive: true, force: true }));

test("lineEdits counts changed lines, ignores reorder and blank lines", () => {
  assert.deepEqual(lineEdits("a\nb\nc\n", "a\nb\nc\n"), { added: 0, removed: 0 });
  assert.deepEqual(lineEdits("a\nb\nc\n", "c\n\nb\na   \n"), { added: 0, removed: 0 });
  assert.deepEqual(lineEdits("a\nb\n", "a\nx\n"), { added: 1, removed: 1 });
  assert.deepEqual(lineEdits("a\n", "a\nz\nz\n"), { added: 2, removed: 0 });
});

test("token usage is recorded only as a measurement and never estimated", () => {
  assert.deepEqual(validateUsage({ input: "10", output: "5", source: "agent runtime usage report" }), {
    inputTokens: 10, outputTokens: 5, totalTokens: 15, source: "agent runtime usage report", measured: true,
  });
  assert.equal(validateUsage({ total: "4242", source: "agent runtime usage report" }).inputTokens, null);
  for (const bad of [{ source: "x runtime" }, { total: "-1", source: "x runtime" }, { total: "1.5", source: "x runtime" }, { total: "5" }, { total: "5", source: "" }, { input: "5", source: "x runtime" }]) {
    assert.throws(() => validateUsage(bad), undefined, JSON.stringify(bad));
  }
});

test("summaries report success, correction edits and unavailable tokens honestly", () => {
  const round = (n, ok, edit, extra = {}) => ({ n, at: `2026-12-27T00:00:0${n}.000Z`, sha256: `h${n}`, ok, stage: ok ? "scenarios" : "check", edit, diagnostics: ok ? [] : [{ code: "DEF.UNKNOWN_FIELD" }], ...extra });
  const ledger = {
    task: "t", agent: "a", startedAt: "2026-12-27T00:00:00.000Z",
    rounds: [round(1, false, { added: 4, removed: 0 }), round(2, false, { added: 1, removed: 1 }), round(3, true, { added: 2, removed: 1 }, { scenarios: { passed: 5, total: 5 } })],
  };
  const summary = summarize(ledger);
  assert.equal(summary.succeeded, true);
  assert.equal(summary.evaluations, 3);
  assert.equal(summary.firstSuccessAtEvaluation, 3);
  assert.equal(summary.correctionEditLines, 5, "edits after the first candidate");
  assert.equal(summary.totalEditLinesFromStart, 9);
  assert.deepEqual(summary.diagnosticCodes, ["DEF.UNKNOWN_FIELD"]);
  assert.equal(summary.tokens, null);
  assert.equal(summary.wallClockMs, 3000, "legacy rounds without measured durations retain the prior lower bound");
  const timed = summarize({ ...ledger, rounds: [...ledger.rounds.slice(0, 2), { ...ledger.rounds[2], durationMs: 250 }] });
  assert.equal(timed.wallClockMs, 3250, "include the actual final evaluation duration, not only its start");
  assert.equal(summarize({ ...ledger, rounds: [] }).wallClockMs, 0);
  assert.match(renderComparison([summary]), /unavailable/);
  const measured = summarize({ ...ledger, usage: validateUsage({ total: "900", source: "runtime usage report" }) });
  assert.equal(measured.tokens, 900);
});

// ---- live part ---------------------------------------------------------------------------------------------------------------
const { cleanup, evaluate, init, listTasks } = await import("../../tools/author-loop/eval.mjs");
after(cleanup);
const authorLib = await import("../../tools/author-loop/lib.mjs");
const { readLedger } = authorLib;
const reference = (task) => readFileSync(join(root, "tools/author-loop/tasks", task, "reference/app.aip"), "utf8");

function workspace(task) {
  const dir = join(temp, `${task}-${Math.random().toString(16).slice(2, 8)}`);
  init(task, dir, "scripted");
  return dir;
}


function command(...args) {
  return spawnSync(process.execPath, [join(root, "tools/author-loop/eval.mjs"), ...args],
                   { encoding: "utf8", timeout: 10_000 });
}

test("offline integrity: actual record-usage refuses an existing writer and preserves recorded rounds", async () => {
  const dir = workspace("notes-archive");
  const lock = join(dir, ".author-loop/ledger.lock");
  // A real second CLI process must respect an occupied ledger. No services
  // are started: this tests the actual local record/report commands.
  writeFileSync(lock, JSON.stringify({ pid: process.pid, startedAt: new Date().toISOString() }));
  try {
    const refusal = command("record-usage", dir, "--total", "91", "--source", "offline test measurement");
    assert.ifError(refusal.error);
    assert.notEqual(refusal.status, 0);
    assert.match(refusal.stderr, /ledger is busy/);
    assert.equal(readLedger(dir).usage, undefined);
  } finally {
    rmSync(lock, { force: true });
  }
  await authorLib.withLedgerMutation(dir, async (ledger) => {
    assert.equal(existsSync(lock), true);
    await assert.rejects(authorLib.withLedgerMutation(dir, () => assert.fail("overlapping writer")), /ledger is busy/);
    const refusal = command("record-usage", dir, "--total", "92", "--source", "offline test measurement");
    assert.notEqual(refusal.status, 0);
    // Synthetic local ledger state for testing serialized accounting only.
    ledger.rounds.push({ n: 1, at: new Date().toISOString(), ok: false, stage: "check",
                         edit: { added: 1, removed: 0 }, sha256: "test-revision", diagnostics: [] });
    authorLib.writeLedger(dir, ledger);
    const report = command("report", dir);
    assert.equal(report.status, 0, report.stderr);
    assert.equal(JSON.parse(report.stdout)[0].evaluations, 1);
  });
  assert.equal(existsSync(lock), false);
  const usage = command("record-usage", dir, "--total", "93", "--source", "offline test measurement");
  assert.equal(usage.status, 0, usage.stderr);
  assert.equal(readLedger(dir).usage.totalTokens, 93);
  assert.equal(readLedger(dir).rounds.length, 1);
  await assert.rejects(authorLib.withLedgerMutation(dir, () => { throw new Error("ordinary interruption"); }), /ordinary interruption/);
  assert.equal(existsSync(lock), false);
  await authorLib.withLedgerMutation(dir, (ledger) => assert.equal(ledger.usage.totalTokens, 93));
});

test("offline integrity: a captured revision remains exact if the live author file changes", async () => {
  const dir = workspace("notes-archive");
  const live = join(dir, "app.aip");
  const captured = Buffer.from("\ufeffactor principal\r\n// 한글😀\r\n");
  writeFileSync(live, captured);
  let snapshot;
  await authorLib.withRevisionSnapshot(dir, readFileSync(live), async (path) => {
    snapshot = path;
    assert.ok(path.endsWith("/app.aip") || path.endsWith("\\app.aip"));
    writeFileSync(live, "actor principal\n// later author edit\n");
    assert.deepEqual(readFileSync(path), captured);
    assert.notDeepEqual(readFileSync(live), captured);
    assert.equal(authorLib.sha256(readFileSync(path)), authorLib.sha256(captured));
  });
  assert.equal(existsSync(snapshot), false);
  await assert.rejects(authorLib.withRevisionSnapshot(dir, captured, () => { throw new Error("check interruption"); }), /check interruption/);
  assert.equal(readdirSync(join(dir, ".author-loop")).some((name) => name.startsWith("revision-")), false);
});

test("offline integrity: pinned starter is stable and legacy fallback rejects changed baseline", () => {
  const dir = workspace("notes-archive");
  const ledger = readLedger(dir);
  const pinned = join(dir, ".author-loop/start.aip");
  const fallback = join(dir, "fallback.aip");
  const starter = readFileSync(pinned, "utf8");
  assert.equal(ledger.startSha256, authorLib.sha256(starter));
  writeFileSync(join(dir, "app.aip"), "new draft");
  writeFileSync(fallback, "new upstream starter");
  assert.equal(authorLib.initialRevision(dir, ledger, fallback), starter);
  rmSync(pinned);
  writeFileSync(fallback, starter);
  assert.equal(authorLib.initialRevision(dir, ledger, fallback), starter);
  writeFileSync(fallback, "changed upstream starter");
  assert.throws(() => authorLib.initialRevision(dir, ledger, fallback), /initial revision differs/);
});

test("offline integrity: invalid source encoding refuses without altering the ledger or leaking the lock", async () => {
  const dir = workspace("notes-archive");
  const before = readLedger(dir);
  writeFileSync(join(dir, "app.aip"), Buffer.from([0xff, 0x61]));
  await assert.rejects(evaluate(dir), /valid UTF-8/);
  assert.deepEqual(readLedger(dir), before);
  assert.equal(existsSync(join(dir, ".author-loop/ledger.lock")), false);
});

test("every task starts failing, the reference solution passes, and the ledger records both", async () => {
  assert.deepEqual(listTasks(), ["notes-archive", "stock-fix", "stock-ledger", "tickets-create"]);
  for (const task of listTasks()) {
    const dir = workspace(task);
    const start = await evaluate(dir);
    assert.equal(start.ok, false, `${task}: the starting definition must not already satisfy the task`);
    assert.equal(start.edit.added + start.edit.removed, 0);
    writeFileSync(join(dir, "app.aip"), reference(task));
    const solved = await evaluate(dir);
    assert.equal(solved.ok, true, `${task}: ${JSON.stringify(solved.scenarios)}`);
    const ledger = readLedger(dir);
    assert.equal(ledger.rounds.length, 2);
    const summary = summarize(ledger);
    assert.equal(summary.firstSuccessAtEvaluation, 2);
    assert.ok(summary.correctionEditLines > 0);
  }
});

test("weakened solutions are refused by the scenarios, and a compile error is reported with its fix help", async () => {
  const weak = [
    ["tickets-create", (text) => text.replace("fields owner, title, status", "fields owner, title"), "status"],
    ["tickets-create", (text) => text.replace("fields owner, title, status", "fields owner, status"), "title"],
    ["notes-archive", (text) => text.replace("from archived = false; ", "from true; "), "already archived"],
    ["notes-archive", (text) => text.replace("    filter archived.eq\n", ""), "filters on archived"],
    ["stock-ledger", (text) => text.replace("patch title; expect version; to version = version + 1", "patch title; to version = version + 1"), "rename needs the current version"],
    ["stock-ledger", (text) => text.replace("qty: Int(1..50) }; allow owner = actor; from stock", "qty: Int(1..500) }; allow owner = actor; from stock"), "invalid quantity"],
  ];
  for (const [task, mutate, expected] of weak) {
    const dir = workspace(task);
    const text = mutate(reference(task));
    assert.notEqual(text, reference(task), "the mutation must change the reference");
    writeFileSync(join(dir, "app.aip"), text);
    const round = await evaluate(dir);
    assert.equal(round.ok, false, `${task}: weakened solution passed (${expected})`);
    const failures = round.scenarios?.results.filter((r) => !r.ok).map((r) => r.name).join(" | ") ?? JSON.stringify(round.diagnostics);
    assert.match(failures, new RegExp(expected, "u"), `${task}: ${failures}`);
  }
  // Defense in depth, measured: `allow true` on create is still refused for a forged owner because the created row must satisfy
  // the resource's `rows read` policy, so the harness correctly counts this looser definition as a passing solution.
  const loose = workspace("tickets-create");
  writeFileSync(join(loose, "app.aip"), reference("tickets-create").replace("allow owner = actor", "allow true"));
  assert.equal((await evaluate(loose)).ok, true);
  // Same for a transition: its target rows are found through `rows read`, so `allow true` cannot reach another owner's note.
  const looseArchive = workspace("notes-archive");
  writeFileSync(join(looseArchive, "app.aip"), reference("notes-archive").replace("allow owner = actor; from", "allow true; from"));
  assert.equal((await evaluate(looseArchive)).ok, true);
  const dir = workspace("notes-archive");
  writeFileSync(join(dir, "app.aip"), reference("notes-archive").replace("archived = false; to", "archivd = false; to"));
  const broken = await evaluate(dir);
  assert.equal(broken.stage, "check");
  assert.equal(broken.ok, false);
  assert.equal(broken.diagnostics[0].code.startsWith("DEF."), true);
  assert.ok(broken.diagnostics[0].help, "the diagnostic carries fix help");
  writeFileSync(join(dir, "app.aip"), reference("notes-archive"));
  const fixed = await evaluate(dir);
  assert.equal(fixed.ok, true);
  const summary = summarize(readLedger(dir));
  assert.equal(summary.evaluations, 2);
  assert.equal(summary.firstSuccessAtEvaluation, 2);
  assert.deepEqual(summary.failedStages, ["check"]);
  assert.equal(summary.tokens, null, "no runtime measured tokens, so none are reported");
});
