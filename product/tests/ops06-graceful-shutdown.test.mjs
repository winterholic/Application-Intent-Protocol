// FINAL-06 on the native product path: the real `aip service serve` binary receives SIGTERM while a request and a durable job are in flight.
// A drained stop answers the request, settles the job, exits 0 and says so on stderr; a stop whose grace is shorter than the job aborts
// the job with its lease still held (a takeover finishes it), also exiting 0.
//   AIP_BIN=<aip> node --test product/tests/ops06-graceful-shutdown.test.mjs
import assert from "node:assert/strict";
import { test } from "node:test";
import { cleanupTemp, psql, startFixture } from "../test-support/service-fixture.mjs";

const definition = `
resource Member { fields { id: Id } }
actor Member
operation read nap { input { ms: Int(0..4000) } output { length: Int } allow actor != null effect none deadline 4s implementation "s.nap" }
operation job hold { input { ms: Int(0..60000) } output { length: Int } allow actor != null effect none deadline 60s implementation "s.hold" }
`;
const extension = `const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
export async function nap(input) { await sleep(input.ms); return { length: input.ms }; }
export async function hold(input) { await sleep(input.ms); return { length: input.ms }; }\n`;
const seed = "INSERT INTO ${S}.member(id) VALUES (1);";

// The fixture's own stderr buffer is not exposed (it is copied into the fixture object at start), so the lines from here on are collected here.
const collect = (f) => { const log = { text: "" }; f.child.stderr.on("data", (chunk) => { log.text += chunk; }); return log; };
const exited = (child, ms) => new Promise((resolve, reject) => {
  const timer = setTimeout(() => reject(new Error(`the service did not exit within ${ms} ms of SIGTERM`)), ms);
  child.once("exit", (code, signal) => { clearTimeout(timer); resolve({ code, signal }); });
});
const state = (f, id) => psql(`SELECT state || '|' || attempt || '|' || (lease_owner IS NOT NULL) FROM ${f.schema}.aip_jobs WHERE id = '${id}'`);
async function waitRunning(f, id) {
  for (let i = 0; i < 100; i += 1) {
    if (state(f, id).startsWith("RUNNING")) return;
    await new Promise((r) => setTimeout(r, 100));
  }
  assert.fail(`job ${id} never started: ${state(f, id)}`);
}

test("SIGTERM drains: the in-flight request is answered, the job settles, the process exits 0", { timeout: 90_000 }, async () => {
  const f = await startFixture({ definition, actors: { alice: 1 }, extensions: { "s.mjs": extension }, python: false, seed, config: { rate_limit: null } });
  try {
    const log = collect(f);
    const request = f.post("/operation", { operation: "nap", input: { ms: 1500 } }, { token: "alice" });
    const queued = await f.post("/jobs/enqueue", { operation: "hold", input: { ms: 2500 }, key: "term-finish", delayMs: 0 }, { token: "alice" });
    assert.equal(queued.body.ok, true, JSON.stringify(queued.body));
    const id = queued.body.run.id;
    await waitRunning(f, id);
    await new Promise((r) => setTimeout(r, 300));
    const stopped = exited(f.child, 30_000);
    const started = Date.now();
    f.child.kill("SIGTERM");
    const reply = await request;
    assert.equal(reply.body.ok, true, `the request in flight at SIGTERM was answered: ${JSON.stringify(reply.body)}`);
    const { code } = await stopped;
    const took = Date.now() - started;
    assert.equal(code, 0, `a drained stop exits 0 (stderr: ${log.text.slice(-400)})`);
    assert.ok(took >= 1000, `the stop waited for the work: ${took} ms`);
    assert.match(state(f, id), /^SUCCEEDED\|1\|false$/u, "the job settled before the process exited");
    assert.match(log.text, /"event":"shutdown_draining"/u);
    assert.match(log.text, /"drained":true[^\n]*"event":"shutdown_complete"|"event":"shutdown_complete"[^\n]*"drained":true/u, log.text.slice(-600));
  } finally {
    await f.stop();
  }
});

test("a stop whose grace is shorter than the job aborts it recoverably and still exits 0", { timeout: 90_000 }, async () => {
  const f = await startFixture({
    definition, actors: { alice: 1 }, extensions: { "s.mjs": extension }, python: false, seed,
    config: { rate_limit: null, limits: { shutdown_grace_ms: 700 } },
  });
  try {
    const log = collect(f);
    const queued = await f.post("/jobs/enqueue", { operation: "hold", input: { ms: 30_000 }, key: "term-abort", delayMs: 0 }, { token: "alice" });
    assert.equal(queued.body.ok, true, JSON.stringify(queued.body));
    const id = queued.body.run.id;
    await waitRunning(f, id);
    const stopped = exited(f.child, 20_000);
    const started = Date.now();
    f.child.kill("SIGTERM");
    const { code } = await stopped;
    assert.equal(code, 0, log.text.slice(-400));
    assert.ok(Date.now() - started < 10_000, "bounded by the grace, not by the job");
    assert.equal(state(f, id), "RUNNING|1|true", "the run keeps its lease: a takeover after the lease ends finishes it");
    assert.match(log.text, /"abortedJobLoops":1/u);
  } finally {
    await f.stop();
    cleanupTemp();
  }
});
