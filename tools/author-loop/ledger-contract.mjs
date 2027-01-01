import { createHash } from "node:crypto";

const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
const text = value => typeof value === "string" && value.trim().length > 0;
const integer = value => Number.isSafeInteger(value) && value >= 0;
const digest = value => typeof value === "string" && /^[a-f0-9]{64}$/u.exec(value)?.[0] === value;
const timestamp = value => typeof value === "string" && Number.isFinite(Date.parse(value));
const hash = value => createHash("sha256").update(value).digest("hex");

// Receipts and ledgers are persisted evidence. Reject ambiguous JSON before
// interpreting a result, without changing the historical ledger version.
export function decodeAuthorJson(raw) {
  const value = JSON.parse(raw);
  const stack = [];
  for (const match of raw.matchAll(/"(?:[^"\\]|\\.)*"|[{}\[\]]/gu)) {
    const token = match[0];
    if (token === "{") stack.push(new Set());
    else if (token === "[") stack.push(null);
    else if (token === "}" || token === "]") stack.pop();
    else {
      const keys = stack.at(-1);
      if (!keys) continue;
      let next = match.index + token.length;
      while (" \t\r\n".includes(raw[next] ?? "\0")) next++;
      if (raw[next] !== ":") continue;
      const key = JSON.parse(token);
      if (keys.has(key)) throw new Error("ambiguous author-loop JSON");
      keys.add(key);
    }
  }
  return value;
}

export function validateAuthorLedger(ledger, version) {
  const need = (ok, field) => { if (!ok) throw new Error(`invalid author-loop ledger: ${field}`); };
  need(object(ledger), "envelope");
  if (ledger.version !== version) throw new Error("unknown ledger version");
  need(text(ledger.task) && timestamp(ledger.startedAt) && digest(ledger.startSha256) && Array.isArray(ledger.rounds), "metadata");
  need(ledger.agent == null || typeof ledger.agent === "string", "agent");
  if (ledger.taskRevision !== undefined) {
    const rev = ledger.taskRevision;
    need(object(rev) && rev.version === "aip-author-task/1" && digest(rev.digest) && object(rev.files) &&
      ["TASK.md", "start/app.aip", "oracle.mjs"].every(key => digest(rev.files[key])), "task revision");
  }
  for (const [index, round] of ledger.rounds.entries()) {
    const at = `round ${index + 1}`;
    need(object(round) && round.n === index + 1 && timestamp(round.at) && typeof round.ok === "boolean" &&
      ["check", "scenarios"].includes(round.stage) && text(round.sha256) && object(round.edit) &&
      integer(round.edit.added) && integer(round.edit.removed), at);
    if (round.text !== undefined) need(typeof round.text === "string" && hash(round.text) === round.sha256, `${at} source digest`);
    if (round.durationMs !== undefined) need(integer(round.durationMs), `${at} duration`);
    if (round.taskRevision !== undefined) need(digest(round.taskRevision), `${at} task revision`);
    if (round.taskRevisionVerified !== undefined) need(typeof round.taskRevisionVerified === "boolean", `${at} revision status`);
    if (round.executionDigest !== undefined) need(digest(round.executionDigest), `${at} execution digest`);
    if (round.diagnostics !== undefined) need(Array.isArray(round.diagnostics) && round.diagnostics.every(object), `${at} diagnostics`);
    if (round.stage === "check") {
      need(!round.ok && round.scenarios === undefined, `${at} check outcome`);
      continue;
    }
    const s = round.scenarios;
    need(object(s) && integer(s.passed) && (s.total === null ? s.passed === 0 : integer(s.total) && s.total > 0 && s.passed <= s.total), `${at} scenario counts`);
    if (s.results !== undefined) {
      need(Array.isArray(s.results) && s.results.every(r => object(r) && text(r.name) && typeof r.ok === "boolean") &&
        s.results.filter(r => r.ok).length === s.passed, `${at} scenario results`);
    }
    if (round.ok) need(s.total !== null && s.passed === s.total && round.taskRevisionVerified !== false &&
      (s.results === undefined || s.results.length === s.total && s.results.every(r => r.ok)), `${at} success accounting`);
  }
  if (ledger.usage !== undefined) {
    const u = ledger.usage;
    need(object(u) && u.measured === true && integer(u.totalTokens) && text(u.source) &&
      [u.inputTokens, u.outputTokens].every(value => value === null || integer(value)), "measured usage");
  }
  return ledger;
}
