import assert from "node:assert/strict";

export const actors = { alice: 1, bob: 2 };
export const seed = `
INSERT INTO \${S}.member(id) VALUES (1),(2);
INSERT INTO \${S}.item(id,owner_id,title,stock,version) VALUES (1,1,'one',10,0),(2,1,'two',990,0),(3,2,'bobs',10,0);
`;

const apply = (f, token, name, id, payload, key) => f.post("/apply", { request: { apply: `Item.${name}`, target: { ids: [String(id)] }, ...payload }, key }, { token });
const rows = (f) => f.sql("SELECT string_agg(id||':'||title||'/'||stock||'/v'||version, ' ' ORDER BY id) FROM ${S}.item");
const refused = async (f, run, what) => {
  const before = await rows(f);
  const reply = await run();
  assert.equal(reply.body.ok, false, `${what} was accepted: ${JSON.stringify(reply.body)}`);
  assert.equal(await rows(f), before, `${what} changed the data`);
  return reply;
};

export const scenarios = [
  ["reserve lowers the stock", async (f) => {
    const reply = await apply(f, "alice", "reserve", 1, { input: { qty: 3 } }, "loop-stock-0001");
    assert.equal(reply.body.ok, true, JSON.stringify(reply.body));
    assert.match(await rows(f), /1:one\/7\/v0/);
  }],
  ["reserving exactly the remaining stock is allowed", async (f) => {
    const reply = await apply(f, "alice", "reserve", 1, { input: { qty: 7 } }, "loop-stock-exact");
    assert.equal(reply.body.ok, true, `reserving exactly the stock was refused: ${JSON.stringify(reply.body)}`);
    assert.match(await rows(f), /1:one\/0\/v0/);
    const back = await apply(f, "alice", "restock", 1, { input: { qty: 7 } }, "loop-stock-exact-back");
    assert.equal(back.body.ok, true);
  }],
  ["reserve above the stock is refused", async (f) => {
    await refused(f, () => apply(f, "alice", "reserve", 1, { input: { qty: 11 } }, "loop-stock-0002"), "reserving more than the stock");
  }],
  ["reserve with an invalid quantity is refused", async (f) => {
    for (const [i, qty] of [0, 51, 1.5, "3"].entries()) await refused(f, () => apply(f, "alice", "reserve", 2, { input: { qty } }, `loop-stock-bad-${i}0001`), `quantity ${JSON.stringify(qty)}`);
  }],
  ["restock raises the stock and stops at the field limit", async (f) => {
    const ok = await apply(f, "alice", "restock", 2, { input: { qty: 10 } }, "loop-stock-0003");
    assert.equal(ok.body.ok, true, JSON.stringify(ok.body));
    assert.match(await rows(f), /2:two\/1000\/v0/);
    await refused(f, () => apply(f, "alice", "restock", 2, { input: { qty: 1 } }, "loop-stock-0004"), "restock above 1000");
  }],
  ["rename needs the current version and bumps it", async (f) => {
    const ok = await apply(f, "alice", "rename", 1, { values: { title: "renamed" }, expect: { version: 0 } }, "loop-stock-0005");
    assert.equal(ok.body.ok, true, JSON.stringify(ok.body));
    assert.match(await rows(f), /1:renamed\/\d+\/v1/);
    const stale = await refused(f, () => apply(f, "alice", "rename", 1, { values: { title: "stale" }, expect: { version: 0 } }, "loop-stock-0006"), "a rename with a stale version");
    assert.equal(stale.body.code, "WIRE.CONFLICT");
    await refused(f, () => apply(f, "alice", "rename", 1, { values: { title: "" }, expect: { version: 1 } }, "loop-stock-0007"), "an empty title");
  }],
  ["somebody else's item cannot be changed", async (f) => {
    await refused(f, () => apply(f, "alice", "reserve", 3, { input: { qty: 1 } }, "loop-stock-0008"), "alice reserving bob's stock");
    await refused(f, () => apply(f, "alice", "rename", 3, { values: { title: "mine" }, expect: { version: 0 } }, "loop-stock-0009"), "alice renaming bob's item");
    await refused(f, () => apply(f, "bob", "restock", 1, { input: { qty: 1 } }, "loop-stock-0010"), "bob restocking alice's item");
  }],
  ["the same key applies a reservation once", async (f) => {
    const first = await apply(f, "alice", "reserve", 1, { input: { qty: 2 } }, "loop-stock-0011");
    assert.equal(first.body.ok, true, JSON.stringify(first.body));
    const before = await rows(f);
    const replay = await apply(f, "alice", "reserve", 1, { input: { qty: 2 } }, "loop-stock-0011");
    assert.equal(replay.body.replayed, true);
    assert.equal(await rows(f), before);
  }],
];
