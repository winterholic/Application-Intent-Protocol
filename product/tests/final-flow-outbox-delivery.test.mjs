// FINAL-09 시나리오 5: 트랜잭션 → outbox → 외부 전달 → 중복 처리 방지.
// 전이가 commit되면 같은 transaction의 `aip_outbox` 행이 handler job이 되고, job이 서버 소유 integration으로 fake provider에 전달한다.
// rollback된 묶음은 outbox 행도 전달도 남기지 않고, 인스턴스 둘과 SIGKILL 재시작이 있어도 이벤트마다 전달은 한 번이다.
//   cargo build -p aip-cli && AIP_BIN=<aip> AIP_TEST_DATABASE_URL=... node --test product/tests/final-flow-outbox-delivery.test.mjs
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { binary, cleanupTemp, run, startFixture } from "../test-support/service-fixture.mjs";
import { fakeProvider, sdkEntry, tsClient, until } from "./final-support.mjs";

const definition = `
actor Member
resource Member { fields { id: Id } rows read when id = actor }
resource Order {
  fields { id: Id; member: Member; paid: Bool; note: Text(0..40) }
  rows read when member = actor
  expose create { allow member = actor; fields member, paid, note }
  transition pay { allow member = actor; from paid = false; to paid = true; notify member "order.paid" }
  expose read { select id, paid, note; sort id; budget { rows 50; depth 1; deadline 2s; cost 1000 } }
  expose apply pay { target id; bulk maxRows 5 }
}
operation job deliver {
  input { event: Text(1..4096) }
  output { delivered: Bool }
  allow actor != null
  access http.fulfilment
  effect managed
  deadline 20s
  implementation "relay.deliver"
}
`;
const extension = `
export async function deliver(input, ctx) {
  const event = JSON.parse(input.event); // {id, topic, source, sourceId, recipientId, createdAt}
  const reply = await ctx.http.call("fulfilment", { eventId: String(event.id), order: String(event.sourceId) }, "deliver-" + event.id);
  return { delivered: reply.status === 200 };
}
`;

let provider;
let f;
let second;
const deliveries = new Map();
const lostAnswerFor = new Set();
before(async () => {
  provider = await fakeProvider((request) => {
    const body = JSON.parse(request.body);
    if (lostAnswerFor.has(body.order)) throw new Error("connection lost after the request was received");
    deliveries.set(body.eventId, (deliveries.get(body.eventId) ?? 0) + 1);
    return { status: 200, body: { received: body.eventId } };
  });
  f = await startFixture({
    definition, actors: { alice: 1, relay: 1 }, extensions: { "relay.mjs": extension }, sdkImport: sdkEntry,
    seed: "INSERT INTO ${S}.member(id) VALUES (1);",
    workersConfig: {
      integrations: [{ name: "fulfilment", url: provider.url + "/deliver", method: "POST", timeout_ms: 3000, max_request_bytes: 4096, max_response_bytes: 4096, allow_loopback: true }],
    },
    config: { outbox_handlers: [{ topic: "order.paid", operation: "deliver", principal: "relay" }] },
  });
});
after(async () => { await second?.stop(); await f?.stop(); await provider?.close(); cleanupTemp(); });

test("committed transitions are delivered once each across two instances and a hard restart; a rolled-back bundle delivers nothing", { timeout: 240_000 }, async () => {
  const alice = await tsClient(f, "alice");
  const made = await alice.bundle((b) => {
    for (const note of ["a", "b", "c", "d"]) b.create("Order", { member: "1", paid: false, note });
  }, { key: "orders" });
  const [a, b, c, d] = made.created.map((x) => x.id);

  // A transaction that fails after its first transition: pay(a) is rolled back with its outbox row because the second pay(a) finds the order already paid.
  const rolledBack = await alice.bundle((x) => { x.apply({ apply: "Order.pay", target: { ids: [a] } }); x.apply({ apply: "Order.pay", target: { ids: [a] } }); }, { key: "dup-pay" })
    .catch((e) => ({ ok: false, code: e.code }));
  assert.equal(rolledBack.ok, false, JSON.stringify(rolledBack));
  assert.equal(f.sql('SELECT paid FROM ${S}."order" WHERE id=' + a), "f", "the failed bundle changed nothing");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_outbox"), "0", "and left no outbox row");

  // Two instances are relaying the same outbox.
  second = await f.addInstance();

  // Two committed payments in one atomic bundle.
  const ok = await alice.bundle((x) => { x.apply({ apply: "Order.pay", target: { ids: [a] } }); x.apply({ apply: "Order.pay", target: { ids: [b] } }); }, { key: "pay-ab" });
  assert.equal(ok.ok, true, JSON.stringify(ok));
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_outbox"), "2");
  await until("two deliveries", () => deliveries.size >= 2);

  // A hard restart of the first instance between two commits does not lose or duplicate anything.
  const more = await alice.apply({ apply: "Order.pay", target: { ids: [c] } }, { key: "pay-c" });
  assert.equal(more.ok, true);
  await f.restart({ signal: "SIGKILL" });
  const afterRestart = await tsClient(f, "alice");
  const last = await afterRestart.apply({ apply: "Order.pay", target: { ids: [d] } }, { key: "pay-d" });
  assert.equal(last.ok, true);
  await until("four deliveries", () => deliveries.size >= 4);
  await new Promise((resolve) => setTimeout(resolve, 2500));

  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_outbox"), "4");
  assert.deepEqual([...deliveries.values()], [1, 1, 1, 1], "each outbox event reached the provider exactly once: " + JSON.stringify([...deliveries]));
  assert.equal(provider.requests.length, 4);
  assert.equal(new Set(provider.requests.map((r) => JSON.parse(r.body).order)).size, 4);

  // Re-paying an already paid order is a no-op refusal and writes no new outbox row.
  const again = await afterRestart.apply({ apply: "Order.pay", target: { ids: [a] } }, { key: "pay-a-again" });
  assert.equal(again.ok, false);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_outbox"), "4");
  // Replaying the same apply key returns the first answer and does not write a second row.
  const replay = await afterRestart.apply({ apply: "Order.pay", target: { ids: [d] } }, { key: "pay-d" });
  assert.equal(replay.replayed, true);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_outbox"), "4");
});

test("a delivery whose answer was lost stays UNKNOWN, is never resent on its own, and an operator settlement lets the retry finish from the journal", { timeout: 240_000 }, async () => {
  const alice = await tsClient(f, "alice");
  const made = await alice.bundle((b) => { b.create("Order", { member: "1", paid: false, note: "lost" }); }, { key: "order-lost" });
  const lost = made.created[0].id;
  lostAnswerFor.add(lost);
  const before = provider.requests.length;
  assert.equal((await alice.apply({ apply: "Order.pay", target: { ids: [lost] } }, { key: "pay-lost" })).ok, true);
  const jobs = () => JSON.parse(run(binary, ["service", "jobs", "--config", f.configPath, "list", "--state", "FAILED"])).jobs;
  const failed = await until("the delivery job to fail as unknown", () => jobs().find((j) => j.unsettledEffects === 1), { tries: 200 });
  assert.equal(failed.operation, "deliver");
  await new Promise((resolve) => setTimeout(resolve, 2500));
  assert.equal(provider.requests.length - before, 1, "an unknown outcome is not resent automatically");

  // Retrying before the operator decides is refused: the journal does not know whether the provider applied it.
  const early = run(binary, ["service", "jobs", "--config", f.configPath, "retry", "--id", failed.id], { allowFail: true });
  assert.notEqual(early.status, 0);
  assert.match(early.stdout + early.stderr, /EFFECT_UNKNOWN/u);

  const effects = JSON.parse(run(binary, ["service", "jobs", "--config", f.configPath, "effects", "list", "--run", failed.id])).effects;
  assert.equal(effects.length, 1);
  lostAnswerFor.delete(lost);
  run(binary, ["service", "jobs", "--config", f.configPath, "effects", "settle", "--run", failed.id, "--key", effects[0].effectKey, "--outcome", "applied",
    "--status", "200", "--body", "{}", "--operator", "final-09-test", "--reason", "provider log shows the delivery"]);
  run(binary, ["service", "jobs", "--config", f.configPath, "retry", "--id", failed.id]);
  await until("the retried job to succeed", () => !jobs().some((j) => j.id === failed.id), { tries: 200 });
  const status = await alice.jobs.status(failed.id).catch((e) => e.code);
  assert.equal(provider.requests.length - before, 1, "the settled delivery was replayed from the journal, not sent again");
  void status;
});
