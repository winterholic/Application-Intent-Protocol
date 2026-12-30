import assert from "node:assert/strict";
import { test } from "node:test";
import { cleanupUnit, runUnitSequence } from "./unit-lifecycle.mjs";

const pass = unit => ({ unit, status: "PASS", name: "scenario", detail: "" });
const failure = (unit, name) => ({ unit, status: "FAIL", name, detail: "generic" });
const units = [{ app: "a", lang: "ts" }, { app: "b", lang: "py", label: "second" }, { app: "c", lang: "ts" }];
const label = u => u.label ?? `${u.app}/${u.lang}`;
const redact = s => s.replaceAll("private-value", "[redacted]");

test("successful cleanup keeps completed rows and does not append failure", async () => {
  const rows = [pass("a/ts")], calls = [];
  await cleanupUnit("a/ts", rows, { stop: async () => calls.push("stop"), drop: async () => calls.push("drop"), redact });
  assert.deepEqual(calls, ["stop", "drop"]);
  assert.deepEqual(rows, [pass("a/ts")]);
});

test("both cleanup failures retain all executed rows and redact without exposing thrown values", async () => {
  const rows = [{ ...pass("a/ts"), detail: "private-value" }, failure("a/ts", "business-failure")], calls = [];
  await cleanupUnit("a/ts", rows, { stop: async () => { calls.push("stop"); throw Error("private-value"); }, drop: () => { calls.push("drop"); throw Error("unreported raw error"); }, redact });
  assert.deepEqual(calls, ["stop", "drop"]);
  assert.deepEqual(rows.map(r => r.name), ["scenario", "business-failure", "service-cleanup", "schema-cleanup"]);
  assert.equal(rows[0].detail, "[redacted]");
  assert.ok(!JSON.stringify(rows).includes("private-value"));
  assert.ok(!JSON.stringify(rows).includes("unreported raw error"));
});

test("schema cleanup failure keeps the denominator and runs other isolated units", async () => {
  const calls = [], emitted = [];
  const { results, cleanupFailed } = await runUnitSequence(units, async u => {
    calls.push(label(u));
    return label(u) === "a/ts" ? [pass(label(u)), failure(label(u), "schema-cleanup")] : [pass(label(u))];
  }, rows => emitted.push(...rows));
  assert.equal(cleanupFailed, true);
  assert.deepEqual(calls, ["a/ts", "second", "c/ts"]);
  assert.deepEqual(emitted, results);
  assert.equal(results.filter(r => r.status === "PASS").length, 3);
});

test("uncertain service shutdown preserves rows and records all subsequent units as not run", async () => {
  const calls = [];
  const { results, cleanupFailed } = await runUnitSequence(units, async u => {
    calls.push(label(u)); return [pass(label(u)), failure(label(u), "service-cleanup")];
  });
  assert.equal(cleanupFailed, true);
  assert.deepEqual(calls, ["a/ts"]);
  assert.deepEqual(results.map(r => [r.unit, r.name]), [["a/ts", "scenario"], ["a/ts", "service-cleanup"], ["second", "unit-not-run"], ["c/ts", "unit-not-run"]]);
});

test("unexpected harness rejection records prior results and the remaining denominator", async () => {
  const { results, cleanupFailed } = await runUnitSequence(units, async u => {
    if (label(u) === "second") throw Error("private-value");
    return [pass(label(u))];
  });
  assert.equal(cleanupFailed, true);
  assert.deepEqual(results.map(r => r.name), ["scenario", "unit-harness", "unit-not-run"]);
  assert.ok(!JSON.stringify(results).includes("private-value"));
});

test("ordinary business failures do not prevent execution of independent units", async () => {
  const { results, cleanupFailed } = await runUnitSequence(units, async u => label(u) === "a/ts" ? [failure(label(u), "ordinary-business")] : [pass(label(u))]);
  assert.equal(cleanupFailed, false);
  assert.deepEqual(results.map(r => r.status), ["FAIL", "PASS", "PASS"]);
});
