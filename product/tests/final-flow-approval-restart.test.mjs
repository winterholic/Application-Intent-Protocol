// FINAL-09 시나리오 4: 장기 승인 → 담당자 변경 → 서비스 재시작 → 업무 재개.
// 승인 대기는 선언형 workflow의 `wait`(worker를 잡지 않고 DB에 열려 있음)다. 서비스는 공식 CLI로 띄우고, 중간에 프로세스를
// SIGKILL로 끝낸 뒤 같은 설정으로 다시 띄워 같은 workflow가 이어지는지 본다.
//   cargo build -p aip-cli && AIP_BIN=<aip> AIP_TEST_DATABASE_URL=... node --test product/tests/final-flow-approval-restart.test.mjs
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient, until } from "./final-support.mjs";

const definition = `
actor Member
resource Member { fields { id: Id } rows read when true }
predicate assignedTo(r: Request, m: Member) = r.assignee = m
resource Request {
  fields { id: Id; owner: Member; assignee: Member; title: Text(1..40); status: Text(1..10) }
  rows read when owner = actor or assignee = actor
  expose create { allow owner = actor; fields owner, assignee, title, status }
  transition reassign { allow owner = actor; from status = "PENDING"; patch assignee }
  expose apply reassign { target id; bulk maxRows 1 }
  transition decide { allow owner = actor; from status = "PENDING"; patch status }
  expose apply decide { target id; bulk maxRows 1; internal }
}
operation job finalize {
  input { request: Request.Id; approved: Bool }
  output { status: Text(1..10) }
  allow actor != null
  access read.Request, Request.decide
  effect managed
  deadline 20s
  implementation "approval.finalize"
}
operation job approveRequest {
  input { request: Request.Id }
  output { status: Text(1..10) }
  allow actor != null
  effect none
  workflow {
    expire 2 days
    step approval {
      wait decision timeout 1 days
      payload { approved: Bool }
      allow actor != null and exists Request where id = input.request and assignee = actor
    }
    step finish {
      after approval
      operation finalize
      with { request: input.request; approved: approval.approved }
    }
    result { status: finish.status }
  }
}
`;
const extension = `
export async function finalize(input, ctx) {
  const status = input.approved ? "APPROVED" : "REJECTED";
  await ctx.data.apply("Request", "decide", [input.request], "decide-" + input.request, { status });
  return { status };
}
`;

let f;
before(async () => {
  f = await startFixture({
    definition, actors: { alice: 1, bob: 2, carol: 3 }, extensions: { "approval.mjs": extension }, sdkImport: sdkEntry,
    seed: "INSERT INTO ${S}.member(id) VALUES (1),(2),(3);",
  });
});
after(async () => { await f?.stop(); cleanupTemp(); });

test("a long approval survives an assignee change and a hard restart, and only the current assignee can decide", { timeout: 240_000 }, async () => {
  let alice = await tsClient(f, "alice");
  let bob = await tsClient(f, "bob");
  let carol = await tsClient(f, "carol");

  const made = await alice.bundle((b) => { b.create("Request", { owner: "1", assignee: "2", title: "budget", status: "PENDING" }); }, { key: "req-1" });
  const request = made.created[0].id;
  const run = await alice.jobs.enqueue("approveRequest", { request }, { key: "approval-1" });
  await until("approval to wait", async () => {
    const s = await alice.jobs.status(run.id);
    assert.ok(!["FAILED", "CANCELLED"].includes(s.status), JSON.stringify(s));
    return s.status === "RUNNING" || s.status === "WAITING" || s.status;
  });
  const waiting = (await alice.jobs.status(run.id)).status;
  assert.notEqual(waiting, "SUCCEEDED");

  // Only the current assignee (bob) may sign; the requester and an outsider cannot, and every refusal looks like "no such run".
  const refused = [];
  for (const [who, client] of [["alice", alice], ["carol", carol]]) {
    refused.push(await client.jobs.signal(run.id, "decision", { approved: true }, { key: "no-" + who }).then(() => "accepted", (e) => e.code));
  }
  assert.deepEqual(refused, ["WIRE.NOT_FOUND", "WIRE.NOT_FOUND"]);

  // The assignee changes while the approval waits: the requester hands the request to carol through the public transition.
  const moved = await alice.apply({ apply: "Request.reassign", target: { ids: [request] }, values: { assignee: "3" } }, { key: "reassign-1" });
  assert.equal(moved.ok, true, JSON.stringify(moved));
  assert.equal(f.sql("SELECT assignee_id FROM ${S}.request"), "3");

  // Hard restart in the middle of the wait (SIGKILL: no shutdown path runs).
  await f.restart({ signal: "SIGKILL" });
  alice = await tsClient(f, "alice");
  bob = await tsClient(f, "bob");
  carol = await tsClient(f, "carol");
  assert.notEqual((await alice.jobs.status(run.id)).status, "SUCCEEDED", "the approval is still open after the restart");

  // The old assignee lost the right to decide; the new one holds it. Business policy is evaluated at signal time, not at enqueue time.
  const old = await bob.jobs.signal(run.id, "decision", { approved: true }, { key: "bob-1" }).then(() => "accepted", (e) => e.code);
  assert.equal(old, "WIRE.NOT_FOUND", "a former assignee cannot approve");
  const signalled = await carol.jobs.signal(run.id, "decision", { approved: true }, { key: "carol-1" });
  assert.equal(signalled.accepted, true, JSON.stringify(signalled));
  const replay = await carol.jobs.signal(run.id, "decision", { approved: true }, { key: "carol-1" });
  assert.equal(replay.replayed, true);

  // The work resumes after the restart: the finishing job runs as the requester and the request is decided exactly once.
  await until("workflow to finish", async () => {
    const s = await alice.jobs.status(run.id);
    assert.ok(!["FAILED", "CANCELLED"].includes(s.status), JSON.stringify(s));
    return s.status === "SUCCEEDED";
  }, { tries: 300 });
  assert.deepEqual(await alice.jobs.result(run.id, "approveRequest"), { status: "APPROVED" });
  assert.equal(f.sql("SELECT status FROM ${S}.request"), "APPROVED");

  // A late second signal after completion is refused like an unknown run, and the Python SDK reads the same result.
  const late = await carol.jobs.signal(run.id, "decision", { approved: false }, { key: "carol-2" }).then(() => "accepted", (e) => e.code);
  assert.equal(late, "WIRE.NOT_FOUND");
  const py = pythonRun(f, `print(json.dumps(client.jobs.result(${JSON.stringify(run.id)})))`, { token: "alice" });
  assert.deepEqual(py, { status: "APPROVED" });
  void bob;
});
