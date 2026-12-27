import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import { summarize } from "./status-report.mjs";

const read = name => readFileSync(new URL(name, import.meta.url), "utf8");
const matrix = read("capability-matrix.md");
const backlog = read("framework-completeness-checklist-2026-12-06.md");
const crosswalk = read("capability-crosswalk-2026-12-08.md");

test("real ledger reports separate denominators without inferring product support", () => {
  const report = summarize(matrix, backlog, crosswalk);
  assert.deepEqual(report.denominators, { historicalCapabilities: 105, backlogTasks: 126 });
  assert.equal(Object.values(report.counts).reduce((sum, n) => sum + n, 0), 126);
  assert.equal(report.legacy.length, 105);
  assert.ok(report.legacy.every(row => row.productSupport === "not_assessed_by_task_status"));
});

test("a checked task without DONE or RESOLVED_BY_DESIGN fails closed", () => {
  const checkedWithoutState = backlog.replace("- [ ] **OPS-09", "- [x] **OPS-09");
  assert.notEqual(checkedWithoutState, backlog);
  assert.throws(() => summarize(matrix, checkedWithoutState, crosswalk), /checkbox\/status mismatch/);
});

test("an unknown status fails closed", () => {
  assert.throws(() => summarize(matrix, backlog.replace("[IN_PROGRESS]**", "[MADE_UP]**"), crosswalk), /unknown state/);
});

test("group and priority breakdowns reconcile every state with canonical totals", () => {
  const report = summarize(matrix, backlog, crosswalk);
  for (const groups of [report.byGroup, report.byPriority]) {
    const values = Object.values(groups);
    for (const key of ["total", "closed", "remaining"]) {
      assert.equal(values.reduce((sum, value) => sum + value[key], 0), report.totals[key]);
    }
    for (const [state, count] of Object.entries(report.counts)) {
      assert.equal(values.reduce((sum, value) => sum + value.counts[state], 0), count);
    }
    for (const value of values) {
      assert.equal(value.closed + value.remaining, value.total);
      assert.equal(value.closed, value.counts.DONE + value.counts.RESOLVED_BY_DESIGN);
    }
  }
  assert.deepEqual(report.totals.counts, report.counts);
  assert.equal(report.totals.total, report.denominators.backlogTasks);
  assert.ok(report.tasks.every(task => task.group === task.id.split("-")[0] && /^P[0-3]$/.test(task.priority)));
});

test("a design resolution is closed but remains distinct from DONE", () => {
  const changed = backlog.replace(/^- \[ \] \*\*OPS-09 (.*?) \[IN_PROGRESS\]\*\*/m, "- [x] **OPS-09 $1 [RESOLVED_BY_DESIGN]**");
  assert.notEqual(changed, backlog);
  const before = summarize(matrix, backlog, crosswalk);
  const after = summarize(matrix, changed, crosswalk);
  assert.equal(after.counts.DONE, before.counts.DONE);
  assert.equal(after.counts.RESOLVED_BY_DESIGN, before.counts.RESOLVED_BY_DESIGN + 1);
  assert.equal(after.byGroup.OPS.closed, before.byGroup.OPS.closed + 1);
  assert.equal(after.byPriority.P1.remaining, before.byPriority.P1.remaining - 1);
});
