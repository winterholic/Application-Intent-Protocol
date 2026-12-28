// Worker-free ordinary deletion metadata and replay through generated SDKs.
// Reuse the independently authored catalogue definition, with fresh fixture rows.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { cleanupTemp, root, startFixture } from "../test-support/service-fixture.mjs";
import { pythonRun, sdkEntry, tsClient } from "./final-support.mjs";

const definition = readFileSync(join(root, "product/tests/fixtures/independent-catalog-search/app.aip"), "utf8");
const seed = "INSERT INTO ${S}.cataloguer(id) VALUES (1); INSERT INTO ${S}.sample(id,owner_id,title,detail) VALUES (11,1,'Linen','blue'),(22,1,'Cotton','gold'),(33,1,'Silk','green');";
after(cleanupTemp);
for (const wire of ["decimal", "safe"]) test(`ordinary delete receipt and cross-SDK restart replay (${wire})`, { timeout: 120_000 }, async () => {
  const f = await startFixture({ definition, seed, wire, sdkImport: sdkEntry, actors: { cataloguer: 1 } });
  try {
    const id = n => wire === "safe" ? n : String(n);
    const query = { read: "Sample", select: ["id", "title", "detail"], sort: [{ field: "id", dir: "asc" }] };
    const initial = [
      { id: id(11), title: "Linen", detail: "blue" },
      { id: id(22), title: "Cotton", detail: "gold" },
      { id: id(33), title: "Silk", detail: "green" },
    ];
    const db = () => JSON.parse(f.sql("SELECT json_agg(json_build_array(id,title,detail) ORDER BY id) FROM ${S}.sample"));
    const oracle = rows => rows.map(row => [Number(row.id), row.title, row.detail]);
    const fresh = async () => (await (await tsClient(f, "cataloguer")).read(query)).rows;
    const receipt = (value, n, replay = false) => {
      assert.equal(value.ok, true, JSON.stringify(value));
      assert.deepEqual(value.changed, [id(n)]);
      assert.deepEqual(value.unchanged, []);
      assert.deepEqual(value.tags, ["Sample"]);
      assert.equal(value.replayed === true, replay);
    };
    const request = n => ({ apply: "Sample.discard", target: { ids: [id(n)] } });
    const ts = await tsClient(f, "cataloguer");
    assert.deepEqual(await fresh(), initial);
    assert.deepEqual(db(), oracle(initial));

    receipt(await ts.apply(request(11), { key: "ordinary-delete-ts" }), 11);
    assert.deepEqual(await fresh(), initial.slice(1));
    assert.deepEqual(db(), oracle(initial.slice(1)));

    await f.restart();
    const py = (n, key) => pythonRun(f, `
from binding import apply_sample_discard, read_sample
q = json.loads(${JSON.stringify(JSON.stringify(query))})
before = read_sample(client,q)
result = apply_sample_discard(client,{"ids":[${JSON.stringify(id(n))}]},key=${JSON.stringify(key)})
print(json.dumps({"before":before,"result":result,"after":read_sample(client,q)}))
`, { token: "cataloguer" });
    const firstReplay = py(11, "ordinary-delete-ts");
    receipt(firstReplay.result, 11, true);
    assert.deepEqual(firstReplay.before, initial.slice(1));
    assert.deepEqual(firstReplay.after, initial.slice(1));
    assert.deepEqual(db(), oracle(initial.slice(1)));

    const second = py(22, "ordinary-delete-py");
    receipt(second.result, 22);
    assert.deepEqual(second.before, initial.slice(1));
    assert.deepEqual(second.after, initial.slice(2));
    assert.deepEqual(db(), oracle(initial.slice(2)));

    await f.restart();
    const restarted = await tsClient(f, "cataloguer");
    receipt(await restarted.apply(request(22), { key: "ordinary-delete-py" }), 22, true);
    assert.deepEqual(await fresh(), initial.slice(2));
    assert.deepEqual(db(), oracle(initial.slice(2)));
  } finally { await f.stop(); }
});
