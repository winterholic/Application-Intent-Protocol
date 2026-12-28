// Native DATA-04: an authorized transition produces a dependent record in its own transaction,
// without exposing independent creation of that dependent resource.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { startFixture, cleanupTemp } from "../test-support/service-fixture.mjs";

const definition = `
actor Operator
resource Operator { fields { id: Id } }
resource PackingRun {
  fields { id: Id; label: Text(1..30); quantity: Int(1..100); sealed: Bool }
  rows read when true
  transition seal {
    from sealed = false
    allow actor != null
    to sealed = true
    create PackingCertificate { run = this; label = label; quantity = quantity }
  }
  expose apply seal { target id; bulk maxRows 1 }
  expose compose { bulk maxRows 1; transitions seal }
  expose read { select id, label, quantity, sealed; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
resource PackingCertificate {
  fields { id: Id; run: PackingRun; label: Text(1..30); quantity: Int(1..100) }
  unique run
  rows read when true
  expose read {
    select id, label, quantity
    traverse run { select id }
    sort id
    budget { rows 10; depth 2; deadline 2s; cost 200 }
  }
}
`;
const seed = `
INSERT INTO \${S}.operator(id) VALUES (1);
INSERT INTO \${S}.packing_run(id,label,quantity,sealed) VALUES
  (1,'north batch',3,false),(2,'south batch',7,false);
`;

after(cleanupTemp);
test("declared packing transition creates a dependent certificate and preserves its identity on replay", { timeout: 120_000 }, async () => {
  const f = await startFixture({ definition, seed, wire: "decimal" });
  try {
    const binding = readFileSync(join(f.dir, "binding.ts"), "utf8");
    // The generated declaration contains the apply/compose operation but no
    // standalone public create contract. There is no extra create exposure.
    assert.match(binding, /PackingRun\.seal/);
    assert.doesNotMatch(binding, /export interface CreateContract/);
    const readRuns = async () => {
      const reply = await f.post("/read", { query: { read: "PackingRun", select: ["id", "label", "quantity", "sealed"] } });
      assert.equal(reply.body.ok, true, JSON.stringify(reply.body));
      return reply.body.rows;
    };
    const readCertificates = async () => {
      const reply = await f.post("/read", { query: { read: "PackingCertificate", select: ["id", "label", "quantity", { run: { select: ["id"] } }] } });
      assert.equal(reply.body.ok, true, JSON.stringify(reply.body));
      return reply.body.rows;
    };
    const persisted = () => JSON.parse(f.sql(
      "SELECT json_build_object('runs',(SELECT json_agg(json_build_array(id,label,quantity,sealed) ORDER BY id) FROM ${S}.packing_run)," +
      "'certificates',(SELECT COALESCE(json_agg(json_build_array(id,run_id,label,quantity) ORDER BY id),'[]'::json) FROM ${S}.packing_certificate))"
    ));
    const expectedRuns = (first, second) => [
      { id: "1", label: "north batch", quantity: 3, sealed: first },
      { id: "2", label: "south batch", quantity: 7, sealed: second },
    ];
    const request1 = { key: "packing-seal-0001", request: { apply: "PackingRun.seal", target: { ids: ["1"] } } };
    const request2 = { key: "packing-seal-0002", request: { compose: "PackingRun", targets: { ids: ["2"] }, steps: [{ transition: "seal" }] } };
    assert.deepEqual(await readRuns(), expectedRuns(false, false));
    assert.deepEqual(await readCertificates(), []);
    assert.deepEqual(persisted(), { runs: [[1,"north batch",3,false],[2,"south batch",7,false]], certificates: [] });

    const first = (await f.post("/apply", request1)).body;
    assert.equal(first.ok, true, JSON.stringify(first));
    assert.deepEqual(first.changed, ["1"]);
    const firstRows = await readCertificates();
    assert.equal(firstRows.length, 1);
    const firstId = firstRows[0].id;
    assert.deepEqual(firstRows, [{ id: firstId, label: "north batch", quantity: 3, run: { id: "1" } }]);
    assert.deepEqual(await readRuns(), expectedRuns(true, false));
    assert.deepEqual(persisted(), { runs: [[1,"north batch",3,true],[2,"south batch",7,false]], certificates: [[Number(firstId),1,"north batch",3]] });

    const second = (await f.post("/apply", request2)).body;
    assert.equal(second.ok, true, JSON.stringify(second));
    assert.deepEqual(second.applied, [{ changed: ["2"], unchanged: [] }]);
    const rows = await readCertificates();
    assert.equal(rows.length, 2);
    const secondId = rows[1].id;
    assert.notEqual(firstId, secondId);
    assert.deepEqual(rows, [firstRows[0], { id: secondId, label: "south batch", quantity: 7, run: { id: "2" } }]);
    assert.deepEqual(await readRuns(), expectedRuns(true, true));
    const final = { runs: [[1,"north batch",3,true],[2,"south batch",7,true]], certificates: [[Number(firstId),1,"north batch",3],[Number(secondId),2,"south batch",7]] };
    assert.deepEqual(persisted(), final);

    await f.restart();
    assert.deepEqual(await readRuns(), expectedRuns(true, true));
    assert.deepEqual(await readCertificates(), rows);
    for (const [request, original] of [[request1, first], [request2, second]]) {
      const replay = (await f.post("/apply", request)).body;
      assert.equal(replay.ok, true, JSON.stringify(replay));
      assert.equal(replay.replayed, true, JSON.stringify(replay));
      for (const key of ["changed", "unchanged", "applied", "created", "tags"]) assert.deepEqual(replay[key], original[key]);
    }
    assert.deepEqual(await readCertificates(), rows);
    assert.deepEqual(persisted(), final);
  } finally {
    await f.stop();
  }
});
