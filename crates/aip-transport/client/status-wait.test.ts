import { test } from "node:test";
import assert from "node:assert/strict";
import { connect } from "../../../product/sdk/index.ts";

const fingerprint = "c".repeat(64);
const jobId = "9d05f3a0-29ef-4efc-9000-4c5e3f3eb10d";
const binding = {
  fingerprint, idWire: "safe-number-v13" as const, readDescriptors: {}, extensions: {},
  operations: { work: { lifetime: "durable" as const, effect: "none" as const, deadlineMs: 1000, input: {}, output: {}, dependencies: { worker: [], authorization: ["database"] } } },
};
const json = (body: unknown) => new Response(JSON.stringify(body), { headers: { "content-type": "application/json" } });
const run = (state: string) => ({ ok: true, contractFingerprint: fingerprint, run: { id: jobId, operation: "work", state, attempt: 1 } });

function client(replies: Record<string, unknown[]>, seen: { path: string; body: any }[] = []) {
  return connect("http://status.invalid", "token", binding as any, async (url, init) => {
    const path = new URL(String(url)).pathname;
    if (path === "/session") return json({ ok: true, principal: { actorId: "1" }, remainingMs: 60_000 });
    seen.push({ path, body: JSON.parse(String(init?.body)) });
    const queue = replies[path] ?? [];
    return json(queue.length > 1 ? queue.shift() : queue[0]);
  });
}

test("status observes a committed write without sending or settling it", async () => {
  const seen: { path: string; body: any }[] = [];
  const c: any = client({ "/status": [{ ok: false, code: "WIRE.NOT_FOUND", retry: "never" }, { ok: true, changed: [1], unchanged: [], tags: ["Item"], replayed: true, contractFingerprint: fingerprint }] }, seen);
  const request = { apply: "Item.archive", target: { ids: [1] } };
  const missing = await c.status(request, "k1");
  assert.equal(missing.ok, false);
  assert.equal(missing.code, "WIRE.NOT_FOUND");
  const found = await c.status(request, "k1");
  assert.equal(found.ok, true);
  assert.deepEqual(seen.map(s => s.path), ["/status", "/status"]);
  assert.deepEqual(seen[0].body, { request, key: "k1" });
  assert.deepEqual(c.pending(), [], "status never creates a pending write");
  assert.ok(Object.isFrozen(found));
});

test("status refuses bad input before sending and a malformed or foreign receipt is a protocol error", async () => {
  const seen: { path: string; body: any }[] = [];
  const request = { apply: "Item.archive", target: { ids: [1] } };
  const bad: any = client({}, seen);
  await assert.rejects(bad.status(request, ""), { code: "WIRE.BAD_REQUEST" });
  await assert.rejects(bad.status(request, "x".repeat(101)), { code: "WIRE.BAD_REQUEST" });
  await assert.rejects(bad.status("not an object", "k"), { code: "WIRE.BAD_VALUE" });
  await assert.rejects(bad.status({ n: Number.NaN }, "k"), { code: "WIRE.BAD_VALUE" });
  assert.deepEqual(seen, []);
  for (const reply of [{ ok: true }, { ok: true, changed: [1], unchanged: [], tags: ["Item"], contractFingerprint: "d".repeat(64) }, { nothing: true }, "x"]) {
    const c: any = client({ "/status": [reply] });
    await assert.rejects(c.status(request, "k"), { code: "CLIENT.PROTOCOL_ERROR" }, JSON.stringify(reply));
  }
});

test("jobs.wait polls until the job leaves the active states and then stops", async () => {
  const seen: { path: string; body: any }[] = [];
  const c: any = client({ "/jobs/status": [run("QUEUED"), run("RUNNING"), run("SUCCEEDED")] }, seen);
  const receipt = await c.jobs.wait(jobId, { timeoutMs: 5000, intervalMs: 5 });
  assert.equal(receipt.status, "SUCCEEDED");
  assert.equal(seen.length, 3);
});

test("jobs.wait returns the last observation at the deadline, never starts a request after it and validates its options", async () => {
  const seen: { path: string; body: any }[] = [];
  const c: any = client({ "/jobs/status": [run("RUNNING")] }, seen);
  const started = Date.now();
  const receipt = await c.jobs.wait(jobId, { timeoutMs: 60, intervalMs: 20 });
  assert.equal(receipt.status, "RUNNING", "a job still active at the deadline is returned, not an error");
  assert.ok(Date.now() - started < 1000);
  const polled = seen.length;
  await new Promise(resolve => setTimeout(resolve, 100));
  assert.equal(seen.length, polled, "no request after the budget is spent");
  const before = seen.length;
  for (const options of [{ timeoutMs: -1 }, { intervalMs: 0 }, { intervalMs: Number.NaN }, { timeoutMs: "1" }, [] as any, null as any]) {
    await assert.rejects(c.jobs.wait(jobId, options), { code: "WIRE.BAD_VALUE" }, JSON.stringify(options));
  }
  await assert.rejects(c.jobs.wait("not-a-job", {}), { code: "WIRE.BAD_VALUE" });
  assert.equal(seen.length, before);
});

test("jobs.wait can be cancelled by its signal", async () => {
  const c: any = client({ "/jobs/status": [run("RUNNING")] });
  const controller = new AbortController();
  const waiting = c.jobs.wait(jobId, { timeoutMs: 60_000, intervalMs: 10_000, signal: controller.signal });
  setTimeout(() => controller.abort(new Error("stop")), 30);
  await assert.rejects(waiting, { message: "stop" });
});
