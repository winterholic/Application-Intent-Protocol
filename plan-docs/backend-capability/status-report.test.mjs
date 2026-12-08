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
  assert.throws(() => summarize(matrix, backlog.replace("- [ ] **G-01", "- [x] **G-01"), crosswalk), /checkbox\/status mismatch/);
});

test("an unknown status fails closed", () => {
  assert.throws(() => summarize(matrix, backlog.replace("[IN_PROGRESS]**", "[MADE_UP]**"), crosswalk), /unknown state/);
});
