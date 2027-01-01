// DX-07: pure helpers of the author-loop evaluation harness (ledger, revision diff, usage, report). No I/O except the ledger file.
import { createHash, randomUUID } from "node:crypto";
import { closeSync, existsSync, mkdtempSync, openSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { markdownCell } from "./arguments.mjs";
import { decodeAuthorJson, validateAuthorLedger } from "./ledger-contract.mjs";
export { validateUsage } from "./arguments.mjs";

export const LEDGER_VERSION = "aip-author-loop-ledger/1";
export const TASK_REVISION_VERSION = "aip-author-task/1";
const TASK_FILES = ["TASK.md", "start/app.aip", "oracle.mjs"];

export const sha256 = (text) => createHash("sha256").update(text).digest("hex");

// The specification, exact starting bytes, and acceptance oracle define the
// task. Reference answers are not used for acceptance. This is task identity,
// not a claim about the compiler, database, model, or complete environment.
export function captureTask(taskDir) {
  const files = Object.fromEntries(TASK_FILES.map(name => [name, readFileSync(join(taskDir, name))]));
  const hashes = Object.fromEntries(TASK_FILES.map(name => [name, sha256(files[name])]));
  const digest = sha256(JSON.stringify([TASK_REVISION_VERSION, TASK_FILES.map(name => [name, hashes[name]])]));
  return { files, revision: { version: TASK_REVISION_VERSION, files: hashes, digest } };
}

function sameTaskRevision(a, b) {
  return a?.version === TASK_REVISION_VERSION && a.digest === b.digest &&
    TASK_FILES.every(name => a.files?.[name] === b.files[name]);
}

/** Detect ordinary task/source drift before and after an evaluation. Old
 * ledgers do not acquire a retroactive task pin; each new round can still
 * identify the task bundle it observed. */
export function verifyTaskRevision(workspace, ledger, taskDir, expected) {
  let observed;
  try { observed = captureTask(taskDir).revision; }
  catch { throw new Error("author-loop task revision inputs are missing or unreadable"); }
  if ((ledger.taskRevision !== undefined && !sameTaskRevision(ledger.taskRevision, observed)) ||
      (expected !== undefined && !sameTaskRevision(expected, observed))) {
    throw new Error("author-loop task revision differs; restore the original task or initialize a new workspace");
  }
  if (ledger.taskRevision !== undefined) {
    const copies = [["TASK.md", "TASK.md", "task instructions"], [".author-loop/start.aip", "start/app.aip", "starter"]];
    for (const [copy, original, label] of copies) {
      const path = join(workspace, copy);
      if (!existsSync(path) || sha256(readFileSync(path)) !== observed.files[original]) {
        throw new Error(`author-loop ${label} differs from the pinned task; restore the original bytes`);
      }
    }
  }
  return observed;
}

/** Line-level edit size between two revisions: multiset difference, so a pure reorder counts as 0 and a changed line as 1+1. */
export function lineEdits(before, after) {
  const count = (text) => {
    const map = new Map();
    for (const line of text.split("\n").map((l) => l.trimEnd()).filter((l) => l.trim() !== "")) map.set(line, (map.get(line) ?? 0) + 1);
    return map;
  };
  const a = count(before);
  const b = count(after);
  let added = 0;
  let removed = 0;
  for (const [line, n] of b) added += Math.max(0, n - (a.get(line) ?? 0));
  for (const [line, n] of a) removed += Math.max(0, n - (b.get(line) ?? 0));
  return { added, removed };
}

export function ledgerPath(workspace) {
  return join(workspace, ".author-loop", "ledger.json");
}

export function readLedger(workspace) {
  const path = ledgerPath(workspace);
  if (!existsSync(path)) throw new Error(`not an author-loop workspace: ${workspace}`);
  return validateAuthorLedger(decodeAuthorJson(readFileSync(path, "utf8")), LEDGER_VERSION);
}

export function writeLedger(workspace, ledger) {
  validateAuthorLedger(ledger, LEDGER_VERSION);
  const path = ledgerPath(workspace);
  const dir = mkdtempSync(join(dirname(path), "ledger-"));
  const temporary = join(dir, "ledger.json");
  try {
    writeFileSync(temporary, JSON.stringify(ledger, null, 2), { flag: "wx", mode: 0o600 });
    renameSync(temporary, path);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

/**
 * Serialize the complete read/modify/write operation, not just its atomic
 * replacement. Other processes fail closed instead of losing an evaluation
 * or measured usage. A crash may leave a marker: verify its owner process
 * has stopped before removing it (never automatically steal the lock).
 */
export async function withLedgerMutation(workspace, action) {
  if (!existsSync(ledgerPath(workspace))) throw new Error(`not an author-loop workspace: ${workspace}`);
  const path = join(workspace, ".author-loop", "ledger.lock");
  const marker = JSON.stringify({ pid: process.pid, startedAt: new Date().toISOString(), token: randomUUID() });
  let fd;
  try {
    fd = openSync(path, "wx", 0o600);
  } catch (error) {
    if (error.code === "EEXIST") throw new Error("author-loop ledger is busy; retry after the writer finishes. For a stale .author-loop/ledger.lock, verify its owner process stopped before removing it.");
    throw error;
  }
  try {
    writeFileSync(fd, marker);
  } catch (error) {
    rmSync(path, { force: true });
    throw error;
  } finally {
    closeSync(fd);
  }
  try {
    return await action(readLedger(workspace));
  } finally {
    // Do not remove another owner's lock if an operator replaced the marker.
    if (existsSync(path) && readFileSync(path, "utf8") === marker) rmSync(path);
  }
}

/** The harness accepts one standalone Form A .aip, just as startFixture
 * materializes one app.aip from spec.definition. Both check and scenarios
 * must receive the same revision even if the author edits the workspace. */
export async function withRevisionSnapshot(workspace, source, action) {
  const dir = mkdtempSync(join(workspace, ".author-loop", "revision-"));
  const path = join(dir, "app.aip");
  try {
    writeFileSync(path, source, { flag: "wx", mode: 0o600 });
    return await action(path);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
}

export function initialRevision(workspace, ledger, fallbackPath) {
  const pinned = join(workspace, ".author-loop", "start.aip");
  const bytes = readFileSync(existsSync(pinned) ? pinned : fallbackPath);
  const source = bytes.toString("utf8");
  if (!Buffer.from(source, "utf8").equals(bytes)) {
    throw new Error("author-loop initial revision must be valid UTF-8; restore the exact original starter before evaluating");
  }
  if (sha256(bytes) !== ledger.startSha256) {
    throw new Error("author-loop initial revision differs from its recorded pin; restore the original starter before evaluating");
  }
  return source;
}

/** Legacy ledgers may omit a round's source text. The edit metric must
 * still use exact prior bytes, not a guessed starter or today's draft. */
export function previousRevision(workspace, ledger, fallbackPath, current) {
  const previous = ledger.rounds.at(-1);
  if (!previous) return initialRevision(workspace, ledger, fallbackPath);
  const expected = previous.sha256;
  // JSON strings can contain unpaired UTF-16 surrogates. Hashing such a
  // string substitutes U+FFFD, which is not the same text for lineEdits.
  const matches = source => typeof source === "string" &&
    Buffer.from(source, "utf8").toString("utf8") === source && sha256(source) === expected;
  if (matches(previous.text)) return previous.text;
  if (matches(current)) return current;
  // A repeated older revision can retain the exact prior source even when
  // its most recent historical occurrence kept only the digest.
  for (let i = ledger.rounds.length - 2; i >= 0; i--) {
    const round = ledger.rounds[i];
    if (round.sha256 === expected && matches(round.text)) return round.text;
  }
  if (expected === ledger.startSha256) return initialRevision(workspace, ledger, fallbackPath);
  const pin = typeof expected === "string" && /^[a-f0-9]{64}$/u.exec(expected)?.[0] === expected ? ` (${expected})` : "";
  throw new Error(`author-loop previous revision source unavailable${pin}; save the current draft, restore the exact prior app.aip for one evaluation, then resume editing; or initialize a new workspace. Existing ledger and current draft were not changed.`);
}

/** One arm's summary from its ledger. */
export function summarize(ledger) {
  const rounds = ledger.rounds;
  const first = rounds.findIndex((round) => round.ok);
  const finalRound = rounds.at(-1);
  // A round's timestamp is its start, not its completion. Include the
  // measured final duration; old ledgers without it retain their prior
  // start-to-start lower bound rather than an invented duration.
  const finalDurationMs = Number.isSafeInteger(finalRound?.durationMs) && finalRound.durationMs >= 0 ? finalRound.durationMs : 0;
  let editLines = 0;
  for (const round of rounds) editLines += round.edit.added + round.edit.removed;
  const codes = new Set();
  for (const round of rounds) for (const diagnostic of round.diagnostics ?? []) codes.add(diagnostic.code);
  const taskRevision = ledger.taskRevision?.digest ?? null;
  const taskRevisionStatus = taskRevision === null ? "legacy-unpinned"
    : rounds.some(round => round.taskRevisionVerified === false) ? "drift-observed"
    : rounds.some(round => round.taskRevision !== taskRevision || round.taskRevisionVerified !== true) ? "unverified-round"
    : "pinned";
  return {
    task: ledger.task,
    agent: ledger.agent ?? null,
    taskRevision,
    taskRevisionStatus,
    succeeded: Boolean(finalRound?.ok),
    evaluations: rounds.length,
    firstSuccessAtEvaluation: first === -1 ? null : first + 1,
    // Edits after the first candidate: how much the author had to change in response to feedback.
    correctionEditLines: rounds.slice(1).reduce((sum, round) => sum + round.edit.added + round.edit.removed, 0),
    totalEditLinesFromStart: editLines,
    revisions: new Set(rounds.map((round) => round.sha256)).size,
    failedStages: rounds.filter((round) => !round.ok).map((round) => round.stage),
    diagnosticCodes: [...codes].sort(),
    finalScenarios: finalRound ? `${finalRound.scenarios?.passed ?? 0}/${finalRound.scenarios?.total ?? (finalRound.scenarios ? "?" : 0)}` : null,
    usage: ledger.usage ?? null,
    tokens: ledger.usage ? ledger.usage.totalTokens : null,
    wallClockMs: finalRound ? Date.parse(finalRound.at) - Date.parse(ledger.startedAt) + finalDurationMs : 0,
  };
}

export function renderComparison(summaries) {
  const header = ["agent", "task", "task revision", "success", "evaluations", "first success at", "edit lines from start", "correction lines", "scenarios", "tokens (measured)", "usage source"];
  const rows = summaries.map((s) => [
    s.agent ?? "?", s.task, s.taskRevision ? `${s.taskRevision.slice(0, 12)} (${s.taskRevisionStatus})` : "legacy-unpinned", s.succeeded ? "yes" : "no", s.evaluations, s.firstSuccessAtEvaluation ?? "-", s.totalEditLinesFromStart, s.correctionEditLines,
    s.finalScenarios ?? "-", s.tokens ?? "unavailable", s.usage?.source ?? "-",
  ]);
  return [header, ...rows].map((row, index) => `| ${row.map(markdownCell).join(" | ")} |${index === 0 ? `\n|${row.map(() => " --- |").join("")}` : ""}`).join("\n");
}
