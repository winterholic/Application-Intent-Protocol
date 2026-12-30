// Independent product-service protocol identity regression; actual PostgreSQL,
// generated contracts and HTTP, no workers or foreign provider.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { cleanupTemp, startFixture } from "../test-support/service-fixture.mjs";
import { protocolVersion } from "../tools/version.mjs";

const definition = `resource Visitor { fields { id: Id } rows read when id = actor }
actor Visitor
resource ReadingShelf {
  fields { id: Id; label: Text(1..60) }
  rows read when true
  expose read { select id,label; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}`;
const seed = "INSERT INTO ${S}.visitor(id) VALUES (1); INSERT INTO ${S}.reading_shelf(id,label) VALUES (101,'Field atlas');";
after(cleanupTemp);

for (const wire of ["decimal", "safe"]) test(`protocol identity matches the shared owner in actual service (${wire})`, { timeout: 120_000 }, async () => {
  const f = await startFixture({ definition, seed, wire, actors: { reader: 1 } });
  try {
    const result = await f.post("/capabilities", {}, { token: "reader", contract: false });
    assert.equal(result.body.ok, true, JSON.stringify(result.body));
    assert.equal(protocolVersion(), "aip-protocol/1.0");
    assert.equal(result.body.protocol, protocolVersion());
    assert.equal(result.body.idWire, wire === "safe" ? "safe-number-v13" : "decimal-string-v13");
    assert.equal(result.body.contractFingerprint, f.fingerprint);
    assert.equal(f.serviceFingerprint, f.fingerprint);
    assert.match(result.body.canonicalContractFingerprint, /^[a-f0-9]{64}$/u);
    const read = await f.post("/read", { query: { read: "ReadingShelf", select: ["id", "label"], sort: [{ field: "id", dir: "asc" }], limit: 10 } }, { token: "reader" });
    assert.equal(read.body.ok, true, JSON.stringify(read.body));
    assert.deepEqual(read.body.rows, [{ id: wire === "safe" ? 101 : "101", label: "Field atlas" }]);
  } finally { await f.stop(); }
});
