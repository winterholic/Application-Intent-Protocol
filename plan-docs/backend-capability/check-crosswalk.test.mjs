import assert from "node:assert/strict";
import { test } from "node:test";
import { validateCrosswalk } from "./check-crosswalk.mjs";

const legacy = Array.from({ length: 105 }, (_, i) => `${i < 99 ? "A" : "B"}${String(i < 99 ? i + 1 : i - 98).padStart(2, "0")}`);
const matrix = legacy.map(id => `| ${id} | feature |`).join("\n");
const backlog = Array.from({ length: 126 }, (_, i) => `- [ ] **TEST-${i + 1} [P1] item**`).join("\n");
const crosswalk = legacy.map(id => `| ${id} | feature | TEST-1 |`).join("\n");

test("distinct denominators and additional unlinked tasks remain visible", () => {
  const result = validateCrosswalk(matrix, backlog, crosswalk);
  assert.deepEqual([result.legacy, result.tasks, result.mapped, result.linkedTasks, result.unlinkedTasks.length], [105, 126, 105, 1, 125]);
});
test("missing and duplicate capability IDs fail closed", () => {
  assert.throws(() => validateCrosswalk(matrix, backlog, crosswalk.split("\n").slice(1).join("\n")), /missing mapping/);
  assert.throws(() => validateCrosswalk(matrix, backlog, crosswalk + "\n| A01 | feature | TEST-1 |"), /duplicate crosswalk ID/);
});
test("unknown and duplicate task references fail closed", () => {
  assert.throws(() => validateCrosswalk(matrix, backlog, crosswalk.replace("TEST-1", "TEST-999")), /unknown task/);
  assert.throws(() => validateCrosswalk(matrix, backlog, crosswalk.replace("TEST-1", "TEST-1, TEST-1")), /duplicate reference/);
});
test("denominator drift is not silently accepted", () => {
  assert.throws(() => validateCrosswalk(matrix, backlog + "\n- [ ] **TEST-127 [P1] item**", crosswalk), /denominator changed/);
});

test("a capability label must match the historical matrix", () => {
  assert.throws(() => validateCrosswalk(matrix, backlog, crosswalk.replace("| A01 | feature |", "| A01 | different feature |")), /capability name mismatch: A01/);
});
