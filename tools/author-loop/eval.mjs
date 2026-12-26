#!/usr/bin/env node
// DX-07: author-loop evaluation harness. An agent (or a person) edits `app.aip` in a workspace and calls `evaluate` as often as
// it wants. Each call runs the compiler check, then (for an accepted definition) generates both SDK bindings and runs the task's
// scenarios against a live `aip service serve` on a disposable PostgreSQL. Every call is appended to the workspace ledger.
//
//   node tools/author-loop/eval.mjs init <task> <workspace> [--agent NAME]
//   node tools/author-loop/eval.mjs evaluate <workspace>
//   node tools/author-loop/eval.mjs record-usage <workspace> --total N [--input N --output N] --source TEXT
//   node tools/author-loop/eval.mjs report <workspace>... [--markdown]
//
// Token usage is recorded only when a runtime measured it. Nothing here estimates tokens.
import { cpSync, existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { LEDGER_VERSION, lineEdits, readLedger, renderComparison, sha256, summarize, validateUsage, writeLedger } from "./lib.mjs";

const here = dirname(fileURLToPath(import.meta.url));
export const tasksDir = join(here, "tasks");
const SDK_ENTRY = resolve(here, "../../product/sdk/index.ts");

function fail(message) {
  process.stderr.write(`${message}\n`);
  process.exit(2);
}

function flag(args, name) {
  const index = args.indexOf(`--${name}`);
  return index === -1 ? undefined : args[index + 1];
}

export function listTasks() {
  return readdirSync(tasksDir, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name).sort();
}

export function init(task, workspace, agent) {
  if (!listTasks().includes(task)) throw new Error(`unknown task ${task}; tasks: ${listTasks().join(", ")}`);
  if (existsSync(workspace) && readdirSync(workspace).length) throw new Error("workspace must be new or empty");
  mkdirSync(join(workspace, ".author-loop"), { recursive: true });
  cpSync(join(tasksDir, task, "start", "app.aip"), join(workspace, "app.aip"));
  cpSync(join(tasksDir, task, "TASK.md"), join(workspace, "TASK.md"));
  writeLedger(workspace, { version: LEDGER_VERSION, task, agent: agent ?? null, startedAt: new Date().toISOString(), startSha256: sha256(readFileSync(join(workspace, "app.aip"), "utf8")), rounds: [] });
}

/** Runs one evaluation of the workspace's current `app.aip`, appends the round to the ledger and returns it. */
export async function evaluate(workspace) {
  const ledger = readLedger(workspace);
  const definitionPath = join(workspace, "app.aip");
  const text = readFileSync(definitionPath, "utf8");
  const previous = ledger.rounds.length ? ledger.rounds.at(-1).text : readFileSync(join(tasksDir, ledger.task, "start", "app.aip"), "utf8");
  const started = Date.now();
  const round = { n: ledger.rounds.length + 1, at: new Date().toISOString(), sha256: sha256(text), edit: lineEdits(previous, text), text };
  // Imported late: the fixture module needs the isolated PostgreSQL environment and builds paths from the repository.
  const { binary, run, startFixture } = await import("../../product/test-support/service-fixture.mjs");
  const check = run(binary, ["service", "check", definitionPath], { allowFail: true });
  if (check.status !== 0) {
    round.stage = "check";
    round.ok = false;
    let parsed;
    try { parsed = JSON.parse(check.stderr.trim() || check.stdout.trim()); } catch { parsed = { code: "CHECK_FAILED", message: String(check.stderr).slice(0, 300) }; }
    round.code = parsed.code;
    round.diagnostics = (parsed.diagnostics ?? []).slice(0, 10).map((d) => ({ code: d.code, line: d.line, column: d.column, message: d.message, help: d.help }));
    if (!round.diagnostics.length) round.diagnostics = [{ code: parsed.code ?? "CHECK_FAILED", message: parsed.message }];
  } else {
    const oracle = await import(pathToFileURL(join(tasksDir, ledger.task, "oracle.mjs")).href);
    let fixture;
    round.stage = "scenarios";
    const results = [];
    try {
      fixture = await startFixture({ definition: text, wire: "decimal", actors: oracle.actors, seed: oracle.seed, sdkImport: SDK_ENTRY });
      for (const [name, body] of oracle.scenarios) {
        try { await body(fixture); results.push({ name, ok: true }); } catch (error) { results.push({ name, ok: false, why: String(error.message ?? error).slice(0, 400) }); }
      }
    } catch (error) {
      results.push({ name: "service start and schema/seed", ok: false, why: String(error.message ?? error).slice(0, 600) });
    } finally {
      if (fixture) await fixture.stop();
    }
    round.scenarios = { passed: results.filter((r) => r.ok).length, total: oracle.scenarios.length, results };
    round.ok = results.length === oracle.scenarios.length && results.every((r) => r.ok);
    round.diagnostics = (check.stdout ? (JSON.parse(check.stdout).advisories ?? []) : []).slice(0, 10).map((a) => ({ code: a.code, line: a.line, message: a.message }));
  }
  round.durationMs = Date.now() - started;
  ledger.rounds.push(round);
  writeLedger(workspace, ledger);
  return round;
}

/** Removes the scratch directory the service fixture keeps for the whole process. Call once, when no evaluation is running. */
export async function cleanup() {
  (await import("../../product/test-support/service-fixture.mjs")).cleanupTemp();
}

function feedback(round) {
  const out = { evaluation: round.n, ok: round.ok, stage: round.stage, editLinesSincePrevious: round.edit };
  if (round.stage === "check") out.diagnostics = round.diagnostics;
  else {
    out.scenarios = `${round.scenarios.passed}/${round.scenarios.total}`;
    out.failed = round.scenarios.results.filter((r) => !r.ok).map(({ name, why }) => ({ name, why }));
    if (round.diagnostics?.length) out.advisories = round.diagnostics;
  }
  return out;
}

async function main(argv) {
  const [command, ...rest] = argv;
  if (command === "init") {
    const [task, workspace] = rest;
    if (!task || !workspace) fail("usage: init <task> <workspace> [--agent NAME]");
    init(task, resolve(workspace), flag(rest, "agent"));
    console.log(JSON.stringify({ ok: true, workspace: resolve(workspace), tasks: listTasks() }));
  } else if (command === "evaluate") {
    if (!rest[0]) fail("usage: evaluate <workspace>");
    let round;
    try { round = await evaluate(resolve(rest[0])); } finally { await cleanup(); }
    console.log(JSON.stringify(feedback(round), null, 2));
    process.exitCode = round.ok ? 0 : 1;
  } else if (command === "record-usage") {
    const workspace = rest[0] && resolve(rest[0]);
    if (!workspace) fail("usage: record-usage <workspace> --total N [--input N --output N] --source TEXT");
    const ledger = readLedger(workspace);
    ledger.usage = validateUsage({ input: flag(rest, "input"), output: flag(rest, "output"), total: flag(rest, "total"), source: flag(rest, "source") });
    writeLedger(workspace, ledger);
    console.log(JSON.stringify({ ok: true, usage: ledger.usage }));
  } else if (command === "report") {
    const workspaces = rest.filter((arg) => !arg.startsWith("--")).map((p) => resolve(p));
    if (!workspaces.length) fail("usage: report <workspace>... [--markdown]");
    const summaries = workspaces.map((workspace) => summarize(readLedger(workspace)));
    console.log(rest.includes("--markdown") ? renderComparison(summaries) : JSON.stringify(summaries, null, 2));
  } else fail("usage: init | evaluate | record-usage | report");
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) await main(process.argv.slice(2));
