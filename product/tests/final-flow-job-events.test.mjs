// FINAL-09 시나리오 1: 데이터 생성 → 비동기 Job → 상태 전이 → 이벤트 전달(구독자가 받음).
// 공식 제품 경로만 쓴다: `aip service check/gen/init/principal/serve` 바이너리, 서버가 띄운 Node worker, 생성 TypeScript binding과
// 제품 SDK 소스(`product/sdk`), 공식 Python SDK(`product/python`). Store를 직접 부르거나 서버를 시험이 소유하지 않는다.
//   cargo build -p aip-cli && AIP_BIN=<aip> AIP_TEST_DATABASE_URL=... node --test product/tests/final-flow-job-events.test.mjs
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, sseSubscribe, tsClient, until } from "./final-support.mjs";

const definition = `
actor Member
resource Member { fields { id: Id } rows read when id = actor }
resource Task {
  fields { id: Id; owner: Member; title: Text(1..40); phase: Text(1..12) }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, title, phase }
  transition start { allow owner = actor; from phase = "NEW"; to phase = "RUNNING" }
  transition finish { allow owner = actor; from phase = "RUNNING"; to phase = "DONE" }
  expose read { select id, title, phase; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  expose apply start { target id; bulk maxRows 1; internal }
  expose apply finish { target id; bulk maxRows 1; internal }
}
operation job process {
  input { task: Task.Id }
  output { phase: Text(1..12); steps: Int }
  allow actor != null
  access read.Task, Task.start, Task.finish, events.progress
  effect managed
  deadline 20s
  implementation "flow.process"
}
`;
const extension = `
export async function process(input, ctx) {
  const page = await ctx.data.read({ read: "Task", select: ["id", "phase"] });
  const row = page.rows.find((r) => String(r.id) === String(input.task));
  if (!row) throw new Error("task is not visible to the job principal");
  await ctx.data.apply("Task", "start", [row.id], "start-" + row.id);
  await ctx.events.publish("progress", "started", { task: String(row.id), step: "started" });
  await ctx.data.apply("Task", "finish", [row.id], "finish-" + row.id);
  await ctx.events.publish("progress", "finished", { task: String(row.id), step: "finished" });
  return { phase: "DONE", steps: 2 };
}
`;

let f;
before(async () => {
  f = await startFixture({
    definition, actors: { alice: 1, bob: 2 }, extensions: { "flow.mjs": extension },
    sdkImport: sdkEntry,
    seed: "INSERT INTO ${S}.member(id) VALUES (1),(2);",
  });
});
after(async () => { await f?.stop(); cleanupTemp(); });

test("create → durable job → transitions → events reach the owner's subscribers only (HTTP, TS SDK, Python SDK)", { timeout: 180_000 }, async () => {
  const alice = await tsClient(f, "alice");
  assert.ok(alice.jobs && alice.events, "generated binding exposes durable job and event clients");

  // The client creates the task through the public create route; the transitions are internal, so a client cannot skip the job.
  const created = await alice.bundle((b) => { b.create("Task", { owner: "1", title: "ship it", phase: "NEW" }); }, { key: "create-task-1" });
  assert.equal(created.ok, true, JSON.stringify(created));
  const taskId = created.created[0].id;
  const direct = await f.post("/apply", { key: "skip-job-1", request: { apply: "Task.start", target: { ids: [taskId] } } }, { token: "alice" });
  assert.equal(direct.body.ok, false, "an internal transition is not callable by a client");

  // Two subscribers first (the owner over SSE, another user over SSE), then the job.
  const ownerSse = await sseSubscribe(f, "alice", "progress");
  const strangerSse = await sseSubscribe(f, "bob", "progress");
  assert.equal(ownerSse.seen.status, 200, JSON.stringify(ownerSse.seen));

  const queued = await alice.jobs.enqueue("process", { task: taskId }, { key: "process-1" });
  const again = await alice.jobs.enqueue("process", { task: taskId }, { key: "process-1" });
  assert.equal(again.id, queued.id, "same key and input is the same job");
  const receipt = await until("job to settle", async () => {
    const s = await alice.jobs.status(queued.id);
    assert.ok(!["FAILED", "CANCELLED"].includes(s.status), JSON.stringify(s));
    return s.status === "SUCCEEDED" ? s : null;
  });
  assert.equal(receipt.status, "SUCCEEDED");
  assert.deepEqual(await alice.jobs.result(queued.id, "process"), { phase: "DONE", steps: 2 });

  // State transition actually committed.
  assert.equal(f.sql("SELECT phase FROM ${S}.task"), "DONE");
  const read = await alice.read({ read: "Task", select: ["id", "phase"] });
  assert.deepEqual(read.rows.map((r) => r.phase), ["DONE"]);

  // The owner's SSE subscriber received both events in order; the stranger received nothing.
  await until("two events over SSE", () => ownerSse.seen.events.length >= 2);
  assert.deepEqual(ownerSse.seen.events.map((e) => e.data.step), ["started", "finished"]);
  assert.deepEqual(ownerSse.seen.events.map((e) => e.id), ["1", "2"]);
  await new Promise((resolve) => setTimeout(resolve, 600));
  assert.deepEqual(strangerSse.seen.events, [], "another user's subscriber saw the owner's events");
  ownerSse.close();
  strangerSse.close();

  // Cursor reads (the same stream, TS SDK) agree with what was pushed; the stranger's stream is empty and the job is not theirs.
  const page = await alice.events.read("progress", { after: "0" });
  assert.deepEqual(page.events.map((e) => e.payload.step), ["started", "finished"]);
  const bob = await tsClient(f, "bob");
  assert.deepEqual((await bob.events.read("progress", { after: "0" })).events, []);
  await assert.rejects(() => bob.jobs.status(queued.id), (error) => { assert.match(error.code, /NOT_FOUND/u); return true; });
  await assert.rejects(() => bob.jobs.result(queued.id, "process"), (error) => { assert.match(error.code, /NOT_FOUND/u); return true; });

  // The official Python SDK sees the same job, the same events and the same idempotent enqueue.
  const py = pythonRun(f, `
job = client.jobs.enqueue("process", {"task": ${JSON.stringify(taskId)}}, "process-1")
status = client.jobs.status(job["id"])
events = client.events.read("progress", "0")
print(json.dumps({"id": job["id"], "status": status.get("status", status.get("state")), "result": client.jobs.result(job["id"]), "steps": [e["payload"]["step"] for e in events["events"]]}))
`, { token: "alice" });
  assert.deepEqual(py, { id: queued.id, status: "SUCCEEDED", result: { phase: "DONE", steps: 2 }, steps: ["started", "finished"] });
});
