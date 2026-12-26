// DX-07: pure helpers of the author-loop evaluation harness (ledger, revision diff, usage, report). No I/O except the ledger file.
import { createHash } from "node:crypto";
import { existsSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

export const LEDGER_VERSION = "aip-author-loop-ledger/1";
export const sha256 = (text) => createHash("sha256").update(text).digest("hex");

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
  const ledger = JSON.parse(readFileSync(path, "utf8"));
  if (ledger.version !== LEDGER_VERSION) throw new Error("unknown ledger version");
  return ledger;
}

export function writeLedger(workspace, ledger) {
  const path = ledgerPath(workspace);
  writeFileSync(`${path}.tmp`, JSON.stringify(ledger, null, 2));
  renameSync(`${path}.tmp`, path);
}

/** Token usage is a measurement or it is null. A missing counter is never replaced by an estimate. */
export function validateUsage({ input, output, total, source }) {
  const integer = (value, name) => {
    if (value === undefined) return null;
    if (!/^\d{1,12}$/u.test(String(value))) throw new Error(`${name} must be a non-negative integer`);
    return Number(value);
  };
  const usage = { inputTokens: integer(input, "input"), outputTokens: integer(output, "output"), totalTokens: integer(total, "total") };
  if (usage.totalTokens === null && usage.inputTokens !== null && usage.outputTokens !== null) usage.totalTokens = usage.inputTokens + usage.outputTokens;
  if (usage.totalTokens === null) throw new Error("give --total, or both --input and --output");
  if (typeof source !== "string" || source.trim().length < 3 || source.length > 200) throw new Error("--source must name where the number came from");
  return { ...usage, source: source.trim(), measured: true };
}

/** One arm's summary from its ledger. */
export function summarize(ledger) {
  const rounds = ledger.rounds;
  const first = rounds.findIndex((round) => round.ok);
  const finalRound = rounds.at(-1);
  let editLines = 0;
  for (const round of rounds) editLines += round.edit.added + round.edit.removed;
  const codes = new Set();
  for (const round of rounds) for (const diagnostic of round.diagnostics ?? []) codes.add(diagnostic.code);
  return {
    task: ledger.task,
    agent: ledger.agent ?? null,
    succeeded: Boolean(finalRound?.ok),
    evaluations: rounds.length,
    firstSuccessAtEvaluation: first === -1 ? null : first + 1,
    // Edits after the first candidate: how much the author had to change in response to feedback.
    correctionEditLines: rounds.slice(1).reduce((sum, round) => sum + round.edit.added + round.edit.removed, 0),
    totalEditLinesFromStart: editLines,
    revisions: new Set(rounds.map((round) => round.sha256)).size,
    failedStages: rounds.filter((round) => !round.ok).map((round) => round.stage),
    diagnosticCodes: [...codes].sort(),
    finalScenarios: finalRound ? `${finalRound.scenarios?.passed ?? 0}/${finalRound.scenarios?.total ?? 0}` : null,
    usage: ledger.usage ?? null,
    tokens: ledger.usage ? ledger.usage.totalTokens : null,
    wallClockMs: ledger.rounds.length ? Date.parse(rounds.at(-1).at) - Date.parse(ledger.startedAt) : 0,
  };
}

export function renderComparison(summaries) {
  const header = ["agent", "task", "success", "evaluations", "first success at", "edit lines from start", "correction lines", "scenarios", "tokens (measured)", "usage source"];
  const rows = summaries.map((s) => [
    s.agent ?? "?", s.task, s.succeeded ? "yes" : "no", s.evaluations, s.firstSuccessAtEvaluation ?? "-", s.totalEditLinesFromStart, s.correctionEditLines,
    s.finalScenarios ?? "-", s.tokens ?? "unavailable", s.usage?.source ?? "-",
  ]);
  return [header, ...rows].map((row, index) => `| ${row.join(" | ")} |${index === 0 ? `\n|${row.map(() => " --- |").join("")}` : ""}`).join("\n");
}
