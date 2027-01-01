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
// The workspace is a single-file authoring task; check and scenarios run the same captured app.aip revision.
// Evaluate/record-usage serialize ledger writes. Retry a busy workspace after its writer finishes; after a crash,
// inspect .author-loop/ledger.lock and verify the recorded owner process stopped before removing the marker.
import { existsSync, mkdirSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { LEDGER_VERSION, captureTask, initialRevision, lineEdits, readLedger, renderComparison, sha256, summarize, validateUsage, verifyTaskRevision, withLedgerMutation, withRevisionSnapshot, writeLedger } from "./lib.mjs";

import { parseAuthorArgs } from "./arguments.mjs";
import { decodeAuthorJson } from "./ledger-contract.mjs";

const here = dirname(fileURLToPath(import.meta.url));
export const tasksDir = join(here, "tasks");
const SDK_ENTRY = resolve(here, "../../product/sdk/index.ts");
let serviceFixture;

function fail(message) {
  process.stderr.write(`${message}\n`);
  process.exit(2);
}

export function listTasks() {
  return readdirSync(tasksDir, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name).sort();
}

export function init(task, workspace, agent) {
  if (!listTasks().includes(task)) throw new Error(`unknown task ${task}; tasks: ${listTasks().join(", ")}`);
  if (existsSync(workspace) && readdirSync(workspace).length) throw new Error("workspace must be new or empty");
  const { files, revision } = captureTask(join(tasksDir, task));
  mkdirSync(workspace, { recursive: true });
  mkdirSync(join(workspace, ".author-loop"));
  const starter = files["start/app.aip"];
  writeFileSync(join(workspace, ".author-loop", "start.aip"), starter);
  writeFileSync(join(workspace, "app.aip"), starter);
  writeFileSync(join(workspace, "TASK.md"), files["TASK.md"]);
  writeLedger(workspace, { version: LEDGER_VERSION, task, agent: agent ?? null, startedAt: new Date().toISOString(), startSha256: sha256(starter), taskRevision: revision, rounds: [] });
}

// A definition check is offline. Do not import the DB fixture (which
// correctly requires an isolated PostgreSQL) until check has accepted.
function checkRevision(path) {
  const root = resolve(here, "../..");
  const binary = process.env.AIP_BIN ?? join(root, "target/debug/aip");
  const result = spawnSync(binary, ["service", "check", path], {
    cwd: root, encoding: "utf8", timeout: 120_000, maxBuffer: 8 * 1024 * 1024,
  });
  const failed = (message) => ({ ok: false, code: "CHECK_FAILED", diagnostics: [{ code: "CHECK_FAILED", message }] });
  if (result.error) return failed(`cannot start or finish compiler check: ${result.error.message}`.slice(0, 300));
  if (result.signal) return failed(`compiler check terminated by ${result.signal}`);
  if (result.status !== 0) {
    let parsed;
    const raw = result.stderr?.trim() || result.stdout?.trim() || "";
    try { parsed = decodeAuthorJson(raw); } catch { return failed(raw.slice(0, 300) || "compiler check failed without diagnostics"); }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return failed("compiler check returned malformed diagnostics");
    const code = typeof parsed.code === "string" ? parsed.code : "CHECK_FAILED";
    const diagnostics = (Array.isArray(parsed.diagnostics) ? parsed.diagnostics : [])
      .filter((d) => d && typeof d === "object").slice(0, 10)
      .map((d) => ({ code: d.code, line: d.line, column: d.column, message: d.message, help: d.help }));
    return { ok: false, code, diagnostics: diagnostics.length ? diagnostics : [{
      code, message: typeof parsed.message === "string" ? parsed.message : "compiler check failed without diagnostics",
    }] };
  }
  let report;
  try { report = decodeAuthorJson(result.stdout); } catch { return failed("compiler check returned malformed success JSON"); }
  if (!report || report.ok !== true || (report.advisories !== undefined && !Array.isArray(report.advisories))) {
    return failed("compiler check returned malformed success JSON");
  }
  if (typeof report.executionDigest !== "string" || /^[a-f0-9]{64}$/u.exec(report.executionDigest)?.[0] !== report.executionDigest) {
    return failed("compiler check returned malformed success JSON: missing or invalid executionDigest");
  }
  const advisories = (report.advisories ?? []).filter((a) => a && typeof a === "object").slice(0, 10)
    .map((a) => ({ code: a.code, line: a.line, message: a.message }));
  return { ok: true, executionDigest: report.executionDigest, advisories };
}

/** Runs one evaluation of the workspace's current `app.aip`, appends the round to the ledger and returns it. */
export async function evaluate(workspace) {
  return withLedgerMutation(workspace, async (ledger) => {
    if (!listTasks().includes(ledger.task)) throw new Error("author-loop ledger refers to an unknown task");
    const taskDir = join(tasksDir, ledger.task);
    const taskRevision = verifyTaskRevision(workspace, ledger, taskDir);
    const source = readFileSync(join(workspace, "app.aip"));
    const text = source.toString("utf8");
    // The ledger and fixture store text. Refuse invalid UTF-8 rather than
    // silently measuring a replacement-decoded revision as source bytes.
    if (!Buffer.from(text, "utf8").equals(source)) throw new Error("author-loop app.aip must be valid UTF-8");
    const previous = ledger.rounds.length ? ledger.rounds.at(-1).text : initialRevision(workspace, ledger, join(tasksDir, ledger.task, "start", "app.aip"));
    const started = Date.now();
    const monotonicStart = performance.now();
    const round = { n: ledger.rounds.length + 1, at: new Date(started).toISOString(), sha256: sha256(text), edit: lineEdits(previous, text), text,
      taskRevision: taskRevision.digest, taskRevisionVerified: true };
    const check = await withRevisionSnapshot(workspace, source, checkRevision);
    const verified = () => {
      try { verifyTaskRevision(workspace, ledger, taskDir, taskRevision); return true; }
      catch {
        round.taskRevisionVerified = false;
        round.code = "TASK_REVISION_CHANGED";
        round.ok = false;
        return false;
      }
    };
    if (check.ok) round.executionDigest = check.executionDigest;
    if (!verified()) {
      round.stage = "check";
      round.diagnostics = [{ code: round.code, message: "task revision changed during evaluation; restore it and retry" }];
    } else if (!check.ok) {
      round.stage = "check";
      round.ok = false;
      round.code = check.code;
      round.diagnostics = check.diagnostics;
    } else {
      let fixture, total = null;
      round.stage = "scenarios";
      const results = [];
      try {
        const oracleUrl = pathToFileURL(join(taskDir, "oracle.mjs"));
        // If an in-process caller evaluates an updated task in a new
        // workspace, Node must not reuse an import of the earlier oracle.
        oracleUrl.searchParams.set("revision", taskRevision.digest);
        const oracle = await import(oracleUrl.href);
        if (!Array.isArray(oracle.scenarios) || !oracle.scenarios.length ||
            oracle.scenarios.some(scenario => !Array.isArray(scenario) || typeof scenario[0] !== "string" || !scenario[0].trim() || typeof scenario[1] !== "function") ||
            new Set(oracle.scenarios.map(scenario => scenario[0])).size !== oracle.scenarios.length) {
          throw new Error("task oracle must declare nonempty, uniquely named scenarios");
        }
        total = oracle.scenarios.length;
        // Importing here retains the fixture's existing DB isolation guard.
        // A missing/invalid DB is a failed scenario setup, never an accepted round.
        serviceFixture = await import("../../product/test-support/service-fixture.mjs");
        fixture = await serviceFixture.startFixture({ definition: text, wire: "decimal", actors: oracle.actors, seed: oracle.seed, sdkImport: SDK_ENTRY });
        for (const [name, body] of oracle.scenarios) {
          try { await body(fixture); results.push({ name, ok: true }); } catch (error) { results.push({ name, ok: false, why: String(error.message ?? error).slice(0, 400) }); }
        }
      } catch (error) {
        results.push({ name: total === null ? "task oracle setup" : "service start and schema/seed", ok: false, why: String(error.message ?? error).slice(0, 600) });
      } finally {
        if (fixture) {
          try { await fixture.stop(); }
          catch {
            // A failed teardown must not erase the evaluated revision or be mistaken for success.
            // The fixture's underlying subprocess error may contain connection details; retain a bounded reason.
            results.push({ name: "fixture cleanup", ok: false, why: "fixture cleanup failed; inspect the isolated service and schema before continuing" });
          }
        }
      }
      round.scenarios = { passed: results.filter((r) => r.ok).length, total, results };
      round.ok = total !== null && results.length === total && results.every((r) => r.ok);
      round.diagnostics = check.advisories;
      if (!verified()) results.push({ name: "task revision", ok: false, why: "task revision changed during evaluation; restore it and retry" });
    }
    round.durationMs = Math.round(performance.now() - monotonicStart);
    ledger.rounds.push(round);
    writeLedger(workspace, ledger);
    return round;
  });
}

/** Removes the scratch directory the service fixture keeps for the whole process. Call once, when no evaluation is running. */
export async function cleanup() {
  serviceFixture?.cleanupTemp();
}

function feedback(round) {
  const out = { evaluation: round.n, ok: round.ok, stage: round.stage, editLinesSincePrevious: round.edit,
    taskRevision: round.taskRevision, taskRevisionVerified: round.taskRevisionVerified };
  if (round.executionDigest) out.executionDigest = round.executionDigest;
  if (round.stage === "check") out.diagnostics = round.diagnostics;
  else {
    out.scenarios = `${round.scenarios.passed}/${round.scenarios.total ?? "?"}`;
    out.failed = round.scenarios.results.filter((r) => !r.ok).map(({ name, why }) => ({ name, why }));
    if (round.diagnostics?.length) out.advisories = round.diagnostics;
  }
  return out;
}

async function main(argv) {
  let parsed;
  try { parsed = parseAuthorArgs(argv); } catch (error) { fail(error.message); }
  const { command, positionals: rest, flags } = parsed;
  if (command === "init") {
    const [task, workspace] = rest;
    if (!task || !workspace) fail("usage: init <task> <workspace> [--agent NAME]");
    init(task, resolve(workspace), flags.agent);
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
    const usage = await withLedgerMutation(workspace, (ledger) => {
      ledger.usage = validateUsage({ input: flags.input, output: flags.output, total: flags.total, source: flags.source });
      writeLedger(workspace, ledger);
      return ledger.usage;
    });
    console.log(JSON.stringify({ ok: true, usage }));
  } else if (command === "report") {
    const workspaces = rest.map((p) => resolve(p));
    if (!workspaces.length) fail("usage: report <workspace>... [--markdown]");
    const summaries = workspaces.map((workspace) => summarize(readLedger(workspace)));
    console.log(flags.markdown ? renderComparison(summaries) : JSON.stringify(summaries, null, 2));
  } else fail("usage: init | evaluate | record-usage | report");
}

if (process.argv[1] && pathToFileURL(resolve(process.argv[1])).href === import.meta.url) await main(process.argv.slice(2));
