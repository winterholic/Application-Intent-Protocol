// Official CLI, isolated test DB and SDKs only. Ordinary positive journey;
// requires the product CLI, configured test DB, Node/Python and safe worker
// isolation on the host for the final managed-extension scenario.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { cleanupTemp, startFixture, root } from "../test-support/service-fixture.mjs";
import { sdkEntry, tsClient, pythonRun, until } from "./final-support.mjs";
const directory = join(root, "product/examples/workshop-inventory");
const source = name => readFileSync(join(directory, name), "utf8");
const seed = "INSERT INTO ${S}.curator(id) VALUES (1);";
const start = (name, extra = {}) => startFixture({ definition: source(name), seed, actors: { curator: 1 }, sdkImport: sdkEntry, ...extra });
after(cleanupTemp);

test("baseline and narrow read override keep the same ordinary write, filter and row values", { timeout: 90_000 }, async () => {
  for (const [stage, pageSize] of [["01-basic.aip", 6], ["02-small-page.aip", 5]]) {
    const f = await start(stage);
    try {
      const client = await tsClient(f, "curator");
      const created = await client.bundle(b => {
        for (let i = 1; i <= 6; i++) b.create("Tool", { owner: "1", label: "Tool " + i, condition: 3, reviewed: false });
      }, { key: "register-tools" });
      assert.equal(created.ok, true, JSON.stringify(created));
      const ids = created.created.map(c => c.id);
      const page = await client.read({ read: "Tool", select: ["id", "label", "condition", "reviewed"] });
      assert.equal(page.rows.length, pageSize);
      assert.deepEqual(page.rows.map(r => r.condition), Array(pageSize).fill(3));
      const written = await client.apply({ apply: "Tool.review", target: { ids: [ids[0]] } }, { key: "review-tool" });
      assert.equal(written.ok, true, JSON.stringify(written));
      assert.equal(f.sql("SELECT count(*) FROM ${S}.tool WHERE reviewed"), "1");
      const reviewed = await client.read({ read: "Tool", select: ["id", "reviewed"], filter: [{ field: "reviewed", op: "eq", value: true }] });
      assert.deepEqual(reviewed.rows, [{ id: ids[0], reviewed: true }]);
      assert.deepEqual(pythonRun(f, `
rows = client.read({"read":"Tool","select":["id","label","condition","reviewed"]})
print(json.dumps([r["condition"] for r in rows]))
`, { token: "curator" }), Array(pageSize).fill(3));
    } finally { await f.stop(); }
  }
});

test("compose reuses the existing review transition and creates one persisted inspection with captured values", { timeout: 90_000 }, async () => {
  const f = await start("03-composed.aip");
  try {
    const client = await tsClient(f, "curator");
    const created = await client.bundle(b => b.create("Tool", {
      owner: "1", label: "Wooden caliper", condition: 4, reviewed: false,
    }), { key: "register-caliper" });
    assert.equal(created.ok, true, JSON.stringify(created));
    const [{ id }] = created.created;
    const request = { compose: "Tool", targets: { ids: [id] }, steps: [
      { transition: "review" },
      { create: "Inspection", values: { owner: { item: "owner" }, label: { item: "label" }, condition: { item: "condition" } } },
    ] };
    const result = await client.compose(request, { key: "review-and-record" });
    assert.equal(result.ok, true, JSON.stringify(result));
    const replay = await client.compose(request, { key: "review-and-record" });
    assert.equal(replay.ok, true, JSON.stringify(replay));
    assert.equal(f.sql("SELECT count(*) FROM ${S}.inspection"), "1");
    assert.equal(f.sql("SELECT reviewed FROM ${S}.tool"), "t");
    assert.deepEqual((await client.read({ read: "Inspection", select: ["label", "condition"] })).rows, [{ label: "Wooden caliper", condition: 4 }]);
    await f.restart();
    assert.deepEqual(pythonRun(f, `
rows = client.read({"read":"Inspection","select":["label","condition"]})
print(json.dumps(rows))
`, { token: "curator" }), [{ label: "Wooden caliper", condition: 4 }]);
  } finally { await f.stop(); }
});

test("custom catalogue rubric runs as a typed managed job on the ordinary product path", { timeout: 90_000 }, async () => {
  const f = await start("04-custom-score.aip", { extensions: { "catalogue.mjs": source("catalogue.mjs") } });
  try {
    const client = await tsClient(f, "curator");
    const job = await client.jobs.enqueue("catalogueScore", { surfaces: 3, completeness: 4 }, { key: "catalogue-rubric" });
    const terminal = await until("catalogue rubric", async () => {
      const status = await client.jobs.status(job.id);
      return ["SUCCEEDED", "FAILED", "CANCELLED"].includes(status.status) ? status : null;
    });
    assert.equal(terminal.status, "SUCCEEDED", JSON.stringify(terminal));
    assert.deepEqual(await client.jobs.result(job.id, "catalogueScore"), { points: 57 });
  } finally { await f.stop(); }
});
