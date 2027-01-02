// FLOW-02 P3: the typed SDK reads `run.compensation` (the undo of a workflow that ended without success) from /jobs/status and
// /jobs/cancel. The shape is additive: a server without it, or a run without compensation, answers exactly what it did before.
// The reader is strict: known keys and states only, codes and ids only, anything else is CLIENT.PROTOCOL_ERROR.
import assert from "node:assert/strict";
import { test } from "node:test";
import { createJobsClient } from "../sdk/transport/jobs.ts";

const fingerprint = "a".repeat(64);
const binding = {
  fingerprint,
  idWire: "safe-number-v13",
  operations: {
    placeOrder: {
      input: { orderId: { type: "Int", nullable: false } },
      output: { chargeId: { type: "Int", nullable: false } },
      lifetime: "durable",
      effect: "none",
      deadlineMs: 2000,
      dependencies: { worker: [], authorization: ["database"] },
    },
  },
};
const ok = (fields = {}) => ({ ok: true, contractFingerprint: fingerprint, ...fields });
const jobId = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d";
const undoJob = "1b0c3b0a-6b8f-4f0e-8a3e-2d3f4a5b6c7d";
const failed = { id: jobId, operation: "placeOrder", state: "FAILED", attempt: 1, error: "WIRE.JOB_FAILED" };

// What the server sends for a run halted at an unknown step (design section 8).
const halted = () => ({
  state: "HALTED",
  reason: "UNKNOWN",
  code: "WIRE.EFFECT_UNKNOWN",
  steps: [
    { step: "ship", state: "SUCCEEDED", job: undoJob },
    { step: "charge", state: "UNKNOWN", unknown: "step", job: null },
    { step: "reserve", state: "PENDING", job: null },
    { step: "audit", state: "SKIPPED", reason: "when_false", job: null },
  ],
});
const client = run => createJobsClient(async () => ok({ run }), binding);
const status = async compensation => client({ ...failed, ...(compensation === undefined ? {} : { compensation }) }).status(jobId);
const refused = async (compensation, run = {}) =>
  assert.rejects(client({ ...failed, ...run, compensation }).status(jobId), error => error.code === "CLIENT.PROTOCOL_ERROR", JSON.stringify(compensation));

test("a halted undo is read with its reason, code and every step, and the receipt is a frozen snapshot", async () => {
  const wire = halted();
  const receipt = await status(wire);
  assert.deepEqual(receipt, { id: jobId, status: "FAILED", error: "WIRE.JOB_FAILED", compensation: halted() });
  assert.equal(receipt.compensation.code, "WIRE.EFFECT_UNKNOWN");
  assert.ok(Object.isFrozen(receipt.compensation) && Object.isFrozen(receipt.compensation.steps) && Object.isFrozen(receipt.compensation.steps[0]));
  // The server's object is not shared with the caller.
  wire.steps[0].state = "FAILED";
  assert.equal(receipt.compensation.steps[0].state, "SUCCEEDED");
});

test("every halt reason carries its own code, and running and completed undo have neither", async () => {
  for (const [reason, code] of [["UNKNOWN", "WIRE.EFFECT_UNKNOWN"], ["FAILED", "WIRE.COMPENSATION_FAILED"], ["HELD", "WIRE.UNAUTHENTICATED"]]) {
    const failing = reason === "FAILED" ? { step: "charge", state: "FAILED", error: "WIRE.JOB_FAILED", job: undoJob } : { step: "charge", state: "PENDING", job: null };
    assert.equal((await status({ state: "HALTED", reason, code, steps: [failing] })).compensation.reason, reason);
  }
  const running = { state: "RUNNING", steps: [{ step: "ship", state: "RUNNING", job: undoJob }, { step: "charge", state: "PENDING", job: null }] };
  assert.deepEqual((await status(running)).compensation, running);
  const done = { state: "COMPLETED", steps: [{ step: "ship", state: "SUCCEEDED", job: undoJob }, { step: "charge", state: "WAIVED", job: null }, { step: "reserve", state: "SKIPPED", reason: "step_failed", job: null }] };
  assert.deepEqual((await status(done)).compensation, done);
  // An UNKNOWN compensating job and a failed step with a null code are both in the server's vocabulary.
  await status({ state: "HALTED", reason: "UNKNOWN", code: "WIRE.EFFECT_UNKNOWN", steps: [{ step: "charge", state: "UNKNOWN", unknown: "compensation", job: undoJob }] });
  await status({ state: "HALTED", reason: "FAILED", code: "WIRE.COMPENSATION_FAILED", steps: [{ step: "charge", state: "FAILED", error: null, job: undoJob }] });
});

test("a run without compensation, or a server that does not send it, is exactly what it was", async () => {
  assert.deepEqual(await status(undefined), { id: jobId, status: "FAILED", error: "WIRE.JOB_FAILED" });
  assert.equal("compensation" in (await status(undefined)), false);
  const queued = await client({ id: jobId, operation: "placeOrder", state: "QUEUED", attempt: 0 }).status(jobId);
  assert.deepEqual(queued, { id: jobId, status: "QUEUED" });
});

test("a cancelled workflow's undo is on the cancel receipt as well", async () => {
  const cancelled = { id: jobId, operation: "placeOrder", state: "CANCELLED", attempt: 1, compensation: { state: "RUNNING", steps: [{ step: "ship", state: "RUNNING", job: undoJob }] } };
  const receipt = await client(cancelled).cancel(jobId);
  assert.equal(receipt.status, "CANCELLED");
  assert.equal(receipt.compensation.steps[0].state, "RUNNING");
});

test("an unknown state, key, code or combination is a protocol error, never passed on", async () => {
  const step = (extra = {}) => ({ step: "charge", state: "PENDING", job: null, ...extra });
  const bad = [
    { ...halted(), state: "PAUSED" },
    { ...halted(), extra: "stack at /srv/app.js:1" },
    { ...halted(), steps: "none" },
    { ...halted(), steps: [step({ state: "DISPATCHED" })] },
    { ...halted(), steps: [step({ input: { orderId: 12 } })] },
    { ...halted(), steps: [step({ output: { chargeId: 7 } })] },
    { ...halted(), steps: [step({ job: "not-an-id" })] },
    { ...halted(), steps: [step({ step: "" })] },
    { ...halted(), steps: [step(), step()] },
    { ...halted(), steps: [step({ error: "WIRE.JOB_FAILED" })] },
    { ...halted(), steps: [step({ state: "FAILED", error: 5 })] },
    { ...halted(), steps: [step({ unknown: "step" })] },
    { ...halted(), steps: [step({ state: "UNKNOWN" })] },
    { ...halted(), steps: [step({ state: "UNKNOWN", unknown: "provider" })] },
    { ...halted(), steps: [step({ reason: "when_false" })] },
    { ...halted(), steps: [step({ state: "SKIPPED", reason: 7 })] },
    { ...halted(), steps: [null] },
    { ...halted(), reason: "PAUSED" },
    { ...halted(), code: "WIRE.COMPENSATION_FAILED" },
    { ...halted(), code: undefined },
    { ...halted(), reason: undefined },
    { state: "RUNNING", reason: "UNKNOWN", steps: [] },
    { state: "RUNNING", code: "WIRE.EFFECT_UNKNOWN", steps: [] },
    { state: "COMPLETED", steps: [step()] },
    { state: "COMPLETED", steps: [step({ state: "FAILED" })] },
    { steps: [] },
    null,
    [],
    "HALTED",
    { ...halted(), steps: Array.from({ length: 257 }, (_, i) => step({ step: `s${i}` })) },
  ];
  for (const compensation of bad) await refused(compensation);
});

test("compensation belongs to a workflow that ended without success only", async () => {
  const running = { state: "RUNNING", steps: [{ step: "ship", state: "RUNNING", job: undoJob }] };
  for (const state of ["QUEUED", "RUNNING", "CANCEL_REQUESTED", "SUCCEEDED"]) {
    await assert.rejects(
      client({ id: jobId, operation: "placeOrder", state, attempt: 1, compensation: running }).status(jobId),
      error => error.code === "CLIENT.PROTOCOL_ERROR",
      state,
    );
  }
});
