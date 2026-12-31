import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { buildReport, parseCsv } from "./coverage-evidence-report.mjs";
import { summarize, summarizeAudit } from "./checklist-progress.mjs";

const read = name => readFileSync(new URL(name, import.meta.url), "utf8");
const data = {
  matrixCsv: read("capability-matrix.csv"),
  matrixMarkdown: read("capability-matrix.md"),
  backlog: read("framework-completeness-checklist-2026-12-06.md"),
  crosswalk: read("capability-crosswalk-2026-12-08.md")
};

test("CSV preserves quoted delimiters, escaped quotes, and line endings", () => {
  assert.deepEqual(parseCsv('a,b,c\r\n1,"hello, world","quoted ""word"""\r\n2,"line\nbreak",\r\n'), [
    ["a", "b", "c"], ["1", "hello, world", 'quoted "word"'], ["2", "line\nbreak", ""]
  ]);
  assert.throws(() => parseCsv('a,"unclosed'), /Unclosed/);
  assert.throws(() => parseCsv('a,"quoted"x'), /Unexpected/);
  assert.throws(() => parseCsv('a,b"q'), /Quote in/);
});

test("real ledger reconciles three denominators while retaining partial evidence limits", () => {
  const result = buildReport(data);
  const state = summarize(data.backlog);
  const audit = summarizeAudit(data.backlog, state.items);
  assert.deepEqual(result.counts, {
    historicalCapabilities: 105,
    extendedAuditCapabilities: 107,
    backlogTasks: 126,
    acceptedBacklogTasks: state.done,
    resolvedByDesign: state.resolvedByDesign,
    partialAuditLinks: audit.linked,
    unverifiedAuditRows: audit.unverified,
    evidenceGroups: audit.evidenceGroups
  });
  assert.deepEqual(result.extraAuditIds, ["K01", "K02"]);
  assert.equal(result.capabilities.length, 107);
  assert.ok(result.capabilities.every(row => row.auditFeature && row.auditHistoricalDisposition));
  assert.equal(result.tasks.length, 126);
  assert.ok(result.capabilities.every(row => row.productSupport === "not_assessed_by_this_report"));
  assert.ok(result.capabilities.filter(row => result.extraAuditIds.includes(row.id)).every(row => row.historical === null));
  assert.ok(result.capabilities.filter(row => !result.extraAuditIds.includes(row.id)).every(row => row.historical.historicalLevel && row.historical.targetLevel));
  assert.deepEqual(result.evidenceGroups, audit.evidence);
});

test("crosswalk and current mapping differences remain explicit, not overwritten", () => {
  const report = buildReport(data);
  for (const row of report.capabilities) {
    assert.equal(row.mappingDiffers, row.historical !== null
      && JSON.stringify(row.historicalTaskIds) !== JSON.stringify(row.currentTaskIds));
  }
  assert.deepEqual(report.mappingDifferenceIds, report.capabilities.filter(row => row.mappingDiffers).map(row => row.id));
});

test("task associations cannot upgrade incomplete tasks to accepted", () => {
  const report = buildReport(data);
  const audit = summarizeAudit(data.backlog, summarize(data.backlog).items);
  const ids = new Set(audit.evidence.map(row => row.id));
  assert.equal(report.tasks.filter(task => task.acceptanceState === "DONE").length, report.counts.acceptedBacklogTasks);
  assert.ok(report.tasks.some(task => task.acceptanceState === "IN_PROGRESS" && task.associatedPartialAuditEvidenceIds.length > 0));
  for (const task of report.tasks) {
    assert.ok(task.associatedPartialAuditEvidenceIds.every(id => ids.has(id)));
    assert.equal(task.acceptanceState, task.status);
  }
});

test("historical CSV duplicate, missing, renamed, and ragged rows fail closed", () => {
  const rows = data.matrixCsv.split("\n");
  const row = rows[1];
  assert.throws(() => buildReport({...data, matrixCsv: data.matrixCsv + (data.matrixCsv.endsWith("\n") ? "" : "\n") + row + "\n"}), /duplicate historical matrix ID/);
  assert.throws(() => buildReport({...data, matrixCsv: rows.filter((_, i) => i !== 1).join("\n")}), /Missing historical matrix ID/);
  assert.throws(() => buildReport({...data, matrixCsv: data.matrixCsv.replace("A01,A,CRUD,", "A01,A,Renamed,")}), /label mismatch/);
  assert.throws(() => buildReport({...data, matrixCsv: rows.map((r, i) => i === 1 ? r + ",extra" : r).join("\n")}), /Ragged/);
});

test("malformed current evidence references and checkbox status fail closed", () => {
  const invalidAudit = data.backlog.replace(/부분 실행 증거: V\d+/, "부분 실행 증거: V9999");
  assert.throws(() => buildReport({...data, backlog: invalidAudit}), /Unknown evidence reference/);
  for (const original of [" ", "x"]) {
    const row = new RegExp(`^- \\[${original}\\] \\*\\*[A-Z]+-\\d+ \\[P[0-3]\\] .+\\*\\*`, "m");
    const match = data.backlog.match(row);
    assert.ok(match, `fixture needs an actual ${original === "x" ? "checked" : "unchecked"} task`);
    const replacement = match[0].replace(`- [${original}]`, `- [${original === "x" ? " " : "x"}]`);
    const changedCheckbox = data.backlog.replace(match[0], replacement);
    assert.notEqual(changedCheckbox, data.backlog);
    assert.throws(() => buildReport({...data, backlog: changedCheckbox}), /mismatch/);
  }
});
