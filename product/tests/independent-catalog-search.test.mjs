// Product journey for ordinary committed read-after-write substring search:
// no index-provider integration, custom worker, private fixture or app code.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient } from "./final-support.mjs";

const definition = readFileSync(join(root, "product/tests/fixtures/independent-catalog-search/app.aip"), "utf8");
after(cleanupTemp);

test("owned catalogue substring results follow create, partial edit, physical delete and service restart", { timeout: 90_000 }, async () => {
  const f = await startFixture({
    definition, seed: "INSERT INTO ${S}.cataloguer(id) VALUES (1);",
    actors: { cataloguer: 1 }, sdkImport: sdkEntry,
  });
  try {
    let writer = await tsClient(f, "cataloguer");
    const entries = [
      { title: "Cobalt Prints", detail: "paper sample" },
      { title: "Archive 80% cotton", detail: "drawer_a linen cotton" },
      { title: "Archive 80 cotton", detail: "drawera linen" },
      { title: "Ceramic Study", detail: "glaze sample" },
    ];
    const registered = await writer.bundle(b => {
      for (const item of entries) b.create("Sample", { owner: "1", ...item });
    }, { key: "catalogue-seed" });
    assert.equal(registered.ok, true, JSON.stringify(registered));
    const [changing, punctuation, plain, ceramic] = registered.created.map(row => row.id);
    const query = (field, value) => ({
      read: "Sample", select: ["id", "title", "detail"], filter: [{ field, op: "contains", value }],
    });
    // Query with an independently connected fresh consumer: the persistent
    // store, not an earlier SDK cache entry, is the immediate-read oracle.
    const matches = async (field, value) => {
      const reader = await tsClient(f, "cataloguer");
      return (await reader.read(query(field, value))).rows;
    };
    const anyMatch = async (value) => {
      const reader = await tsClient(f, "cataloguer");
      return (await reader.read({ read: "Sample", select: ["id", "title", "detail"], filterTree: { or: [
        { field: "title", op: "contains", value }, { field: "detail", op: "contains", value },
      ] } })).rows;
    };
    const row = (id, title, detail) => ({ id, title, detail });
    const expected = {
      changing: row(changing, entries[0].title, entries[0].detail),
      punctuation: row(punctuation, entries[1].title, entries[1].detail),
      plain: row(plain, entries[2].title, entries[2].detail),
      ceramic: row(ceramic, entries[3].title, entries[3].detail),
    };

    assert.deepEqual(await matches("title", "Cobalt"), [expected.changing]);
    assert.deepEqual(await matches("detail", "paper"), [expected.changing]);
    assert.deepEqual(await matches("detail", "sample"), [expected.changing, expected.ceramic]);

    // A partial edit changes one value; the unmodified detail and its search
    // result remain. The same declared query sees the new title immediately.
    const first = await writer.apply({ apply: "Sample.edit", target: { ids: [changing] }, values: { title: "Ochre Prints" } }, { key: "rename-sample" });
    assert.equal(first.ok, true, JSON.stringify(first));
    expected.changing.title = "Ochre Prints";
    assert.deepEqual(await matches("title", "Cobalt"), []);
    assert.deepEqual(await matches("title", "Ochre"), [expected.changing]);
    assert.deepEqual(await matches("detail", "paper"), [expected.changing]);

    const second = await writer.apply({ apply: "Sample.edit", target: { ids: [changing] }, values: { detail: "silk sample" } }, { key: "revise-detail" });
    assert.equal(second.ok, true, JSON.stringify(second));
    expected.changing.detail = "silk sample";
    assert.deepEqual(await matches("detail", "paper"), []);
    assert.deepEqual(await matches("detail", "silk"), [expected.changing]);

    // These are ordinary catalogue characters: contains is literal,
    // case-sensitive PostgreSQL substring search, not LIKE or token matching.
    assert.deepEqual(await matches("title", "80%"), [expected.punctuation]);
    assert.deepEqual(await matches("detail", "drawer_a"), [expected.punctuation]);
    assert.deepEqual(await matches("title", "Archive"), [expected.punctuation, expected.plain]);
    assert.deepEqual(await matches("title", "archive"), []);
    assert.deepEqual(await matches("title", "cotton Archive"), []);
    assert.deepEqual(await matches("detail", "drawera"), [expected.plain]);
    // A single bounded OR query replaces a client-side merge: the first
    // record matches both fields but must appear only once.
    assert.deepEqual(await anyMatch("cotton"), [expected.punctuation, expected.plain]);
    assert.deepEqual(await anyMatch("sample"), [expected.changing, expected.ceramic]);

    const removed = await writer.apply({ apply: "Sample.discard", target: { ids: [changing] } }, { key: "discard-sample" });
    assert.equal(removed.ok, true, JSON.stringify(removed));
    assert.deepEqual(await matches("title", "Ochre"), []);
    assert.deepEqual(await matches("detail", "silk"), []);
    assert.equal(f.sql("SELECT count(*) FROM ${S}.sample"), "3");

    await f.restart();
    writer = await tsClient(f, "cataloguer");
    assert.deepEqual((await writer.read(query("title", "Archive"))).rows, [expected.punctuation, expected.plain]);
    assert.deepEqual(await matches("title", "Ochre"), []);
    assert.deepEqual(await matches("detail", "drawer_a"), [expected.punctuation]);
    assert.deepEqual(await anyMatch("sample"), [expected.ceramic]);
    assert.deepEqual(await anyMatch("cotton"), [expected.punctuation, expected.plain]);
    const persisted = pythonRun(f, `
def search(field, value):
    return client.read({"read":"Sample","select":["id","title","detail"],"filter":[{"field":field,"op":"contains","value":value}]})
both = client.read({"read":"Sample","select":["id","title","detail"],"filterTree":{"or":[{"field":"title","op":"contains","value":"cotton"},{"field":"detail","op":"contains","value":"cotton"}]}})
print(json.dumps([search("title","80%"),search("detail","drawera"),search("detail","silk"),both]))
`, { token: "cataloguer" });
    assert.deepEqual(persisted, [[expected.punctuation], [expected.plain], [], [expected.punctuation, expected.plain]]);
  } finally {
    await f.stop();
  }
});
