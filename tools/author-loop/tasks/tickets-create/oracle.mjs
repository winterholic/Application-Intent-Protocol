import assert from "node:assert/strict";

export const actors = { alice: 1, bob: 2 };
export const seed = `
INSERT INTO \${S}.member(id) VALUES (1),(2);
INSERT INTO \${S}.ticket(id,owner_id,title,status) VALUES (1,1,'seed one','OPEN'),(2,2,'bob seed','OPEN');
SELECT setval(pg_get_serial_sequence('\${S}.ticket','id'), 10);
`;

const create = (f, token, values, key) => f.post("/apply", { request: { atomic: [{ create: "Ticket", values }] }, key }, { token });
const count = (f) => f.sql("SELECT count(*) FROM ${S}.ticket");
const read = (f, token) => f.post("/read", { query: { read: "Ticket", select: ["id", "title", "status"], sort: [{ field: "id", dir: "asc" }] } }, { token });

export const scenarios = [
  ["the existing read still shows only the caller's tickets", async (f) => {
    const reply = await read(f, "alice");
    assert.equal(reply.body.ok, true, JSON.stringify(reply.body));
    assert.deepEqual(reply.body.rows.map((r) => r.id), ["1"]);
  }],
  ["a member creates a ticket for themselves and reads it back", async (f) => {
    const reply = await create(f, "alice", { owner: "1", title: "new one", status: "OPEN" }, "loop-create-0001");
    assert.equal(reply.body.ok, true, `create of an own ticket was refused: ${JSON.stringify(reply.body)}`);
    const rows = (await read(f, "alice")).body.rows;
    assert.deepEqual(rows.map((r) => r.title), ["seed one", "new one"]);
    assert.equal(await count(f), "3");
  }],
  ["a ticket owned by somebody else is refused and adds nothing", async (f) => {
    const before = await count(f);
    const reply = await create(f, "alice", { owner: "2", title: "forged", status: "OPEN" }, "loop-create-0002");
    assert.equal(reply.body.ok, false, "alice created a ticket owned by bob");
    assert.equal(await count(f), before);
    assert.deepEqual((await read(f, "bob")).body.rows.map((r) => r.title), ["bob seed"]);
  }],
  ["an empty or oversized title is refused and adds nothing", async (f) => {
    const before = await count(f);
    for (const [i, title] of ["", "x".repeat(81)].entries()) {
      const reply = await create(f, "alice", { owner: "1", title, status: "OPEN" }, `loop-create-bad-${i}00001`);
      assert.equal(reply.body.ok, false, `title of length ${title.length} was accepted`);
    }
    assert.equal(await count(f), before);
  }],
  ["an anonymous caller cannot create", async (f) => {
    const before = await count(f);
    const reply = await f.post("/apply", { request: { atomic: [{ create: "Ticket", values: { owner: "1", title: "anon", status: "OPEN" } }] }, key: "loop-create-0003" }, { token: "" });
    assert.equal(reply.body.ok, false);
    assert.equal(await count(f), before);
  }],
];
