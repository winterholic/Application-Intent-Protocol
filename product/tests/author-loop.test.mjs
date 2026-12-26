// DX-07: the author-loop evaluation harness. Pure helpers are tested offline; the live part drives scripted "authors" through a
// real `aip service check` and a live service on a disposable PostgreSQL, so success, correction counts and the refusal of weak
// solutions are the harness's own measurements, not claims.
//
//   cargo build -p aip-cli && AIP_BIN=<aip> node --test --test-concurrency=1 product/tests/author-loop.test.mjs
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { lineEdits, renderComparison, summarize, validateUsage } from "../../tools/author-loop/lib.mjs";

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
  assert.match(renderComparison([summary]), /unavailable/);
  const measured = summarize({ ...ledger, usage: validateUsage({ total: "900", source: "runtime usage report" }) });
  assert.equal(measured.tokens, 900);
});

// ---- live part ---------------------------------------------------------------------------------------------------------------
const { cleanup, evaluate, init, listTasks } = await import("../../tools/author-loop/eval.mjs");
after(cleanup);
const { readLedger } = await import("../../tools/author-loop/lib.mjs");
const reference = (task) => readFileSync(join(root, "tools/author-loop/tasks", task, "reference/app.aip"), "utf8");

function workspace(task) {
  const dir = join(temp, `${task}-${Math.random().toString(16).slice(2, 8)}`);
  init(task, dir, "scripted");
  return dir;
}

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
