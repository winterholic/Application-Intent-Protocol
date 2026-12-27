// FINAL-05: the declarative read and write shapes (aggregate, window, report, relation, create, upsert, bundle, compose) obey a data-level
// permission change on the next request, through the official CLI service. A member who gets suspended (the policies read
// `not actor.suspended`) loses every shape at once; reinstating restores them; nothing a suspended caller sent was stored.
//   cargo build -p aip-cli && AIP_BIN=<aip> AIP_TEST_DATABASE_URL=... node --test product/tests/final-authz-declarative.test.mjs
import assert from "node:assert/strict";
import { after, before, test } from "node:test";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient } from "./final-support.mjs";

const definition = `
resource Member { fields { id: Id; suspended: Bool } rows read when true }
actor Member
predicate working(m: Member) = not m.suspended
access workingOnly(a: Member) = working(a)
resource Trade {
  fields { id: Id; owner: Member; market: Text(1..10); volume: Int(0..1000); amount: Decimal(8,2) }
  rows read when working(actor) and owner = actor
  expose create { allow owner = actor and working(actor); fields owner, market, volume, amount }
  aggregate totalVolume: Int { source Trade; sourceAccess workingOnly(actor); where volume >= 0; callerFilter none; rowOutput none; release sum(volume) }
  expose aggregate totalVolume
  expose read {
    select id, market, volume, amount
    sort id
    window top = rank partition market order volume desc
    report market.value; reportSum amount
    budget { rows 20; depth 1; deadline 2s; cost 1000; windowRows 40 }
  }
}
resource Counter {
  fields { id: Id; owner: Member; code: Text(1..20); hits: Int(0..100) }
  rows read when working(actor) and owner = actor
  unique owner, code
  expose create { allow owner = actor and working(actor); fields owner, code, hits }
  transition bump { from true; allow owner = actor and working(actor); to hits = hits + 1 }
  expose apply bump { target id; bulk maxRows 1 }
  expose upsert { key owner, code; onConflict bump }
  expose read { select id, code, hits; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Project {
  fields { id: Id; owner: Member; name: Text(1..50); archived: Bool }
  rows read when working(actor) and owner = actor
  transition archive { allow owner = actor and working(actor); from archived = false; to archived = true }
  expose apply archive { target id; bulk maxRows 5 }
  expose compose { bulk maxRows 2; transitions archive; create Log from owner, name }
  expose create { allow owner = actor and working(actor); fields owner, name, archived }
  expose read { select id, name, archived; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
resource Log {
  fields { id: Id; owner: Member; name: Text(1..50) }
  rows read when working(actor) and owner = actor
  expose create { allow owner = actor and working(actor); fields owner, name }
  expose read { select id, name; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
}
`;

let f;
before(async () => {
  f = await startFixture({
    definition, actors: { alice: 1, bob: 2 }, sdkImport: sdkEntry,
    seed: "INSERT INTO ${S}.member(id, suspended) VALUES (1,false),(2,false);",
  });
});
after(async () => { await f?.stop(); cleanupTemp(); });

test("suspension and reinstatement take effect on the next request for every declarative shape", { timeout: 180_000 }, async () => {
  const bob = await tsClient(f, "bob");
  const alice = await tsClient(f, "alice");
  const apply = (token, key, request) => f.post("/apply", { key, request }, { token }).then((r) => r.body);

  // Seed through the public paths while both are in good standing.
  assert.equal((await bob.bundle((b) => {
    b.create("Trade", { owner: "2", market: "A", volume: 30, amount: "1.50" });
    b.create("Trade", { owner: "2", market: "A", volume: 10, amount: "2.00" });
    b.create("Project", { owner: "2", name: "p1", archived: false });
    b.create("Counter", { owner: "2", code: "c1", hits: 0 });
  }, { key: "bob-seed" })).ok, true);
  await alice.bundle((b) => { b.create("Trade", { owner: "1", market: "A", volume: 999, amount: "9.99" }); }, { key: "alice-seed" });
  const project = f.sql("SELECT id FROM ${S}.project WHERE owner_id=2");
  const counter = f.sql("SELECT id FROM ${S}.counter WHERE owner_id=2");

  // Raw /read: the SDK's own read cache (bounded by the server's maxAgeMs, at most 1 s) would hide a policy change for up to a second.
  const read = (query) => f.post("/read", { query }, { token: "bob" }).then((r) => (r.body.ok === false ? { error: r.body.code } : r.body));
  const shapes = {
    aggregate: () => read({ aggregate: "Trade.totalVolume" }),
    window: () => read({ read: "Trade", window: ["top"], select: ["id"] }),
    report: () => read({ read: "Trade", report: true, order: "sumDesc" }),
    plain: () => read({ read: "Trade", select: ["id", "volume"] }),
  };
  // In good standing: bob sees exactly his own two trades in every shape, never alice's 999.
  const before_ = {};
  for (const [name, run] of Object.entries(shapes)) before_[name] = await run().then((r) => r, (e) => ({ error: e.code }));
  assert.equal(before_.plain.rows.length, 2);
  assert.ok(!JSON.stringify(before_).includes("999"), "another member's row leaked into an aggregate or report: " + JSON.stringify(before_));

  f.sql("UPDATE ${S}.member SET suspended = true WHERE id = 2");
  const suspended = {};
  for (const [name, run] of Object.entries(shapes)) suspended[name] = await run().then((r) => r, (e) => ({ error: e.code }));
    assert.deepEqual(suspended.plain.rows, []);
  assert.deepEqual((suspended.window.rows ?? []), []);
  assert.ok(!JSON.stringify(suspended).includes("30"), "a suspended member still received data: " + JSON.stringify(suspended));

  const writes = {
    create: await apply("bob", "s-create", { atomic: [{ create: "Trade", values: { owner: "2", market: "B", volume: 1, amount: "1.00" } }] }),
    bump: await apply("bob", "s-bump", { apply: "Counter.bump", target: { ids: [counter] } }),
    upsertInsert: await apply("bob", "s-upsert-new", { upsert: "Counter", values: { owner: "2", code: "c2", hits: 0 }, update: {} }),
    upsertUpdate: await apply("bob", "s-upsert-old", { upsert: "Counter", values: { owner: "2", code: "c1", hits: 0 }, update: {} }),
    bundle: await apply("bob", "s-bundle", { atomic: [{ create: "Log", values: { owner: "2", name: "l" } }, { apply: "Project.archive", target: { ids: [project] } }] }),
    compose: await apply("bob", "s-compose", { compose: "Project", targets: { ids: [project] }, steps: [{ transition: "archive" }, { create: "Log", values: { owner: { item: "owner" }, name: { item: "name" } } }] }),
  };
  console.log("suspended writes:", JSON.stringify(Object.fromEntries(Object.entries(writes).map(([k, v]) => [k, v.ok ? "OK" : v.code]))));
  for (const [name, reply] of Object.entries(writes)) assert.equal(reply.ok, false, `${name} by a suspended member was accepted: ${JSON.stringify(reply)}`);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.trade WHERE owner_id=2"), "2");
  assert.equal(f.sql("SELECT hits FROM ${S}.counter WHERE id=" + counter), "0");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.counter WHERE owner_id=2"), "1");
  assert.equal(f.sql("SELECT archived FROM ${S}.project WHERE id=" + project), "f");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.log"), "0");

  // Reinstated: the very next requests work again (no server-side cache of the refusal), and replaying a key that was refused is a fresh evaluation.
  f.sql("UPDATE ${S}.member SET suspended = false WHERE id = 2");
  const after_ = {};
  for (const [name, run] of Object.entries(shapes)) after_[name] = await run().then((r) => r, (e) => ({ error: e.code }));
  assert.equal(after_.plain.rows.length, 2);
  const retry = await apply("bob", "s-bump", { apply: "Counter.bump", target: { ids: [counter] } });
  assert.equal(retry.ok, true, JSON.stringify(retry));
  assert.equal(f.sql("SELECT hits FROM ${S}.counter WHERE id=" + counter), "1");
  const composed = await apply("bob", "s-compose", { compose: "Project", targets: { ids: [project] }, steps: [{ transition: "archive" }, { create: "Log", values: { owner: { item: "owner" }, name: { item: "name" } } }] });
  assert.equal(composed.ok, true, JSON.stringify(composed));
  assert.equal(f.sql("SELECT count(*) FROM ${S}.log"), "1");

  // The Python SDK reads the same permission state.
  const py = pythonRun(f, `print(json.dumps(len(client.read({"read": "Trade", "select": ["id"]}))))`, { token: "bob" });
  assert.equal(py, 2);
});
