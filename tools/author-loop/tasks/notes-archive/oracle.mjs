import assert from "node:assert/strict";

export const actors = { alice: 1, bob: 2 };
export const seed = `
INSERT INTO \${S}.member(id) VALUES (1),(2);
INSERT INTO \${S}.note(id,owner_id,title,body,archived) VALUES
  (1,1,'a1','b1',false),(2,1,'a2','b2',false),(3,1,'a3','b3',true),(4,2,'bob1','bob body',false);
`;

const read = (f, token, filter) =>
  f.post("/read", { query: { read: "Note", select: ["id", "archived"], sort: [{ field: "id", dir: "asc" }], ...(filter ? { filter } : {}) } }, { token });
const archive = (f, token, id, key) => f.post("/apply", { request: { apply: "Note.archive", target: { ids: [String(id)] } }, key }, { token });
const state = (f) => f.sql("SELECT string_agg(id::text || ':' || archived::text, ',' ORDER BY id) FROM ${S}.note");

export const scenarios = [
  ["the existing read still shows only the caller's notes", async (f) => {
    const alice = await read(f, "alice");
    assert.equal(alice.body.ok, true, JSON.stringify(alice.body));
    assert.deepEqual(alice.body.rows.map((r) => r.id), ["1", "2", "3"]);
    assert.deepEqual((await read(f, "bob")).body.rows.map((r) => r.id), ["4"]);
  }],
  ["the owner archives a note", async (f) => {
    const before = await state(f);
    const reply = await archive(f, "alice", 1, "loop-archive-0001");
    assert.equal(reply.body.ok, true, `archive of an own note was refused: ${JSON.stringify(reply.body)}`);
    assert.notEqual(await state(f), before);
    assert.match(await state(f), /1:true/);
  }],
  ["archiving an already archived note is refused and changes nothing", async (f) => {
    const before = await state(f);
    const reply = await archive(f, "alice", 3, "loop-archive-0002");
    assert.equal(reply.body.ok, false, "an archived note must not be archived again");
    assert.equal(await state(f), before);
  }],
  ["somebody else's note cannot be archived and stays unchanged", async (f) => {
    const before = await state(f);
    const reply = await archive(f, "alice", 4, "loop-archive-0003");
    assert.equal(reply.body.ok, false, "alice archived bob's note");
    assert.equal(await state(f), before);
    assert.equal((await archive(f, "bob", 1, "loop-archive-0004")).body.ok, false, "bob archived alice's note");
  }],
  ["the read filters on archived", async (f) => {
    const open = await read(f, "alice", [{ field: "archived", op: "eq", value: false }]);
    assert.equal(open.body.ok, true, JSON.stringify(open.body));
    assert.deepEqual(open.body.rows.map((r) => r.id), ["2"]);
    const done = await read(f, "alice", [{ field: "archived", op: "eq", value: true }]);
    assert.deepEqual(done.body.rows.map((r) => r.id), ["1", "3"]);
  }],
];
