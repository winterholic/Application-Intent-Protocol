// FINAL-09 시나리오 2: 외부 작업(로컬 fake provider) → 결과 확인 → 데이터 반영 → 실패 시 복구/재시도.
// 서비스는 공식 CLI(`aip service serve`)가 띄우고 외부 호출은 서버가 소유한 이름 기반 integration(`ctx.http.call`)으로만 나간다.
// fake provider는 시험이 소유한 HTTP 서버이므로 실제 provider 성공으로 세지 않는다.
//   cargo build -p aip-cli && AIP_BIN=<aip> AIP_TEST_DATABASE_URL=... node --test product/tests/final-flow-external-effect.test.mjs
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";
import { fakeProvider, pythonRun, sdkEntry, tsClient, until } from "./final-support.mjs";

const definition = `
actor Member
resource Member { fields { id: Id } rows read when id = actor }
resource Invoice {
  fields { id: Id; owner: Member; amount: Int(1..100000); phase: Text(1..12); ref: Text(0..40); touched: Bool }
  rows read when owner = actor
  expose create { allow owner = actor; fields owner, amount, phase, ref, touched }
  transition touch { allow owner = actor; from touched = false; to touched = true }
  transition settle { allow owner = actor; from phase = "OPEN"; patch ref; to phase = "PAID" }
  transition decline { allow owner = actor; from phase = "OPEN"; to phase = "DECLINED" }
  expose read { select id, amount, phase, ref, touched; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
  expose apply touch { target id; bulk maxRows 1; internal }
  expose apply settle { target id; bulk maxRows 1; internal }
  expose apply decline { target id; bulk maxRows 1; internal }
}
operation job collect {
  input { invoice: Invoice.Id; round: Int(1..100); crashAfterCharge: Bool }
  output { phase: Text(1..12); ref: Text(0..40); tried: Int }
  allow actor != null
  access read.Invoice, Invoice.touch, Invoice.settle, Invoice.decline, http.gateway
  effect managed
  deadline 30s
  implementation "pay.collect"
}
`;
// The effect key of a provider call is settled with its answer (a 503 included), so a retry of the same key replays the 503
// and never asks again. The extension therefore derives one key per round (`charge-<id>-r<round>`) and the caller starts the
// next job with a higher `round` when the provider stayed down: every key is sent at most once, replays are deterministic.
const extension = `
export async function collect(input, ctx) {
  const page = await ctx.data.read({ read: "Invoice", select: ["id", "amount", "phase", "touched"] });
  const row = page.rows.find((r) => String(r.id) === String(input.invoice));
  if (!row) throw new Error("invoice is not visible to the job principal");
  let tried = 0;
  let reply;
  for (let round = input.round; round < input.round + 3; round++) {
    tried++;
    reply = await ctx.http.call("gateway", { invoice: String(row.id), amount: row.amount }, "charge-" + row.id + "-r" + round);
    if (reply.status < 500) break;
    await new Promise((r) => setTimeout(r, 100));
  }
  if (reply.status >= 500) return { phase: "OPEN", ref: "", tried };
  if (input.crashAfterCharge && !row.touched) {
    // Die after the provider answered and before the business change: the retried attempt must replay the journal.
    await ctx.data.apply("Invoice", "touch", [row.id], "touch-" + row.id);
    process.exit(1);
  }
  if (reply.status === 402) {
    await ctx.data.apply("Invoice", "decline", [row.id], "decline-" + row.id);
    return { phase: "DECLINED", ref: "", tried };
  }
  await ctx.data.apply("Invoice", "settle", [row.id], "settle-" + row.id, { ref: reply.body.ref });
  return { phase: "PAID", ref: reply.body.ref, tried };
}
`;

let provider;
let f;
const charged = new Map();
before(async () => {
  provider = await fakeProvider((request) => {
    const { invoice } = JSON.parse(request.body);
    const seen = (charged.get(invoice) ?? 0);
    if (invoice === "1" && provider_down) return { status: 503, body: { error: "down" } };
    if (invoice === "2") return { status: 402, body: { error: "declined" } };
    charged.set(invoice, seen + 1);
    return { status: 200, body: { ref: "R-" + invoice } };
  });
  f = await startFixture({
    definition, actors: { alice: 1, bob: 2 }, extensions: { "pay.mjs": extension }, sdkImport: sdkEntry,
    seed: "INSERT INTO ${S}.member(id) VALUES (1),(2);",
    workersConfig: {
      integrations: [{ name: "gateway", url: provider.url + "/charge", method: "POST", timeout_ms: 3000, max_request_bytes: 4096, max_response_bytes: 4096, allow_loopback: true }],
    },
  });
});
let provider_down = true;
after(async () => { await f?.stop(); await provider?.close(); cleanupTemp(); });

const settled = (client, id) => until("job " + id, async () => {
  const s = await client.jobs.status(id);
  return ["SUCCEEDED", "FAILED", "CANCELLED"].includes(s.status) ? s : null;
}, { tries: 400 });
const rows = (f) => f.sql("SELECT id||':'||phase||':'||ref FROM ${S}.invoice ORDER BY id").split("\n");

test("provider outage, decline and worker crash all converge without a duplicate charge", { timeout: 180_000 }, async () => {
  const alice = await tsClient(f, "alice");
  const made = await alice.bundle((b) => {
    for (const amount of [50, 60, 70]) b.create("Invoice", { owner: "1", amount, phase: "OPEN", ref: "", touched: false });
  }, { key: "invoices" });
  const [out, decl, crash] = made.created.map((c) => c.id);

  // 1. Provider is down for three rounds: the job succeeds as a business outcome "still OPEN, tried 3", and nothing was charged.
  const first = await alice.jobs.enqueue("collect", { invoice: out, round: 1, crashAfterCharge: false }, { key: "collect-out-1" });
  assert.equal((await settled(alice, first.id)).status, "SUCCEEDED");
  assert.deepEqual(await alice.jobs.result(first.id, "collect"), { phase: "OPEN", ref: "", tried: 3 });
  assert.equal(provider.requests.length, 3);
  assert.equal(charged.get(out) ?? 0, 0);
  assert.equal(rows(f)[0], `${out}:OPEN:`);

  // 2. Recovery: the provider is back, the caller starts the next round with new keys. The same job key still answers the old receipt.
  provider_down = false;
  const sameKey = await alice.jobs.enqueue("collect", { invoice: out, round: 1, crashAfterCharge: false }, { key: "collect-out-1" });
  assert.equal(sameKey.id, first.id, "re-enqueue with the same key and input is not a new run");
  await assert.rejects(() => alice.jobs.enqueue("collect", { invoice: out, round: 4, crashAfterCharge: false }, { key: "collect-out-1" }), (e) => /IDEMPOTENCY|CONFLICT/u.test(e.code), "same key, other input");
  const second = await alice.jobs.enqueue("collect", { invoice: out, round: 4, crashAfterCharge: false }, { key: "collect-out-2" });
  assert.equal((await settled(alice, second.id)).status, "SUCCEEDED");
  assert.deepEqual(await alice.jobs.result(second.id, "collect"), { phase: "PAID", ref: `R-${out}`, tried: 1 });
  assert.equal(charged.get(out), 1, "the provider charged this invoice exactly once");
  assert.equal(rows(f)[0], `${out}:PAID:R-${out}`);

  // 3. A decline is a definite business outcome and ends in DECLINED.
  const declined = await alice.jobs.enqueue("collect", { invoice: decl, round: 1, crashAfterCharge: false }, { key: "collect-decl" });
  assert.equal((await settled(alice, declined.id)).status, "SUCCEEDED");
  assert.equal((await alice.jobs.result(declined.id, "collect")).phase, "DECLINED");
  assert.equal(rows(f)[1], `${decl}:DECLINED:`);

  // 4. The worker dies after the provider answered; the retried attempt replays the journaled answer, the provider sees one request.
  const before = provider.requests.filter((r) => JSON.parse(r.body).invoice === crash).length;
  const crashed = await alice.jobs.enqueue("collect", { invoice: crash, round: 1, crashAfterCharge: true }, { key: "collect-crash" });
  const status = await settled(alice, crashed.id);
  assert.equal(status.status, "SUCCEEDED", JSON.stringify(status));
  assert.equal((await alice.jobs.result(crashed.id, "collect")).phase, "PAID");
  const asked = provider.requests.filter((r) => JSON.parse(r.body).invoice === crash).length - before;
  assert.equal(asked, 1, "the crashed attempt's provider call was replayed from the journal");
  assert.equal(charged.get(crash), 1);
  assert.equal(f.sql("SELECT touched FROM ${S}.invoice WHERE id=" + crash), "t", "the first attempt did reach the crash point");
  assert.equal(rows(f)[2], `${crash}:PAID:R-${crash}`);

  // 5. Another user can neither see the invoices nor the jobs, and the Python SDK reads the same final state.
  const bob = await tsClient(f, "bob");
  assert.deepEqual((await bob.read({ read: "Invoice", select: ["id", "phase"] })).rows, []);
  await assert.rejects(() => bob.jobs.result(second.id, "collect"), (e) => /NOT_FOUND/u.test(e.code));
  const py = pythonRun(f, `
rows = client.read({"read": "Invoice", "select": ["id", "phase", "ref"], "sort": [{"field": "id"}]})
print(json.dumps([[r["id"], r["phase"], r["ref"]] for r in rows]))
`, { token: "alice" });
  assert.deepEqual(py, [[out, "PAID", `R-${out}`], [decl, "DECLINED", ""], [crash, "PAID", `R-${crash}`]]);
});
