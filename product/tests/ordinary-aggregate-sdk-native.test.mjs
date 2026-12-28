// Native DATA-03: conditional grouped calculations and standalone totals through real generated SDKs.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { connect } from "../sdk/index.ts";
import { startFixture, cleanupTemp, root, run } from "../test-support/service-fixture.mjs";

const definition = `
actor MeterOperator
resource MeterOperator { fields { id: Id } }
access allMeters(a: MeterOperator) = true
resource MeterBatch {
  fields { id: Id }
  rows read when true
  aggregate total: Decimal(24,2) { source MeterReading; sourceAccess allMeters(actor); groupKey batch; where accepted = true; callerFilter none; rowOutput none; release sum(rate) }
  aggregate low: Decimal(18,2)? { source MeterReading; sourceAccess allMeters(actor); groupKey batch; where accepted = true; callerFilter none; rowOutput none; release min(rate) }
  aggregate high: Decimal(18,2)? { source MeterReading; sourceAccess allMeters(actor); groupKey batch; where accepted = true; callerFilter none; rowOutput none; release max(rate) }
  aggregate mean: Decimal(20,2)? { source MeterReading; sourceAccess allMeters(actor); groupKey batch; where accepted = true; callerFilter none; rowOutput none; release avg(rate) }
  aggregate distinctRates: Int { source MeterReading; sourceAccess allMeters(actor); groupKey batch; where accepted = true; callerFilter none; rowOutput none; release countDistinct(rate) }
  aggregate billed: Decimal(38,4) { source MeterReading; sourceAccess allMeters(actor); groupKey batch; where accepted = true; callerFilter none; rowOutput none; release sumProduct(rate, units) }
  aggregate allBilled: Decimal(38,4) { source MeterReading; sourceAccess allMeters(actor); where accepted = true; callerFilter none; rowOutput none; release sumProduct(rate, units) }
  aggregate allDistinct: Int { source MeterReading; sourceAccess allMeters(actor); where accepted = true; callerFilter none; rowOutput none; release countDistinct(rate) }
  expose aggregate allBilled
  expose aggregate allDistinct
  expose read { select id, total, low, high, mean, distinctRates, billed; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
resource MeterReading {
  fields { id: Id; batch: MeterBatch; accepted: Bool; rate: Decimal(18,2)?; units: Decimal(8,2)? }
  rows read when true
}
`;
const seed = `
INSERT INTO \${S}.meter_operator(id) VALUES (1);
INSERT INTO \${S}.meter_batch(id) VALUES (1),(2),(3),(4),(5);
INSERT INTO \${S}.meter_reading(id,batch_id,accepted,rate,units) VALUES
  (1,1,true,'1.10','2.00'),(2,1,true,'2.25','1.50'),(3,1,true,'-1.00','3.00'),
  (4,1,true,'1.10',NULL),(5,1,true,NULL,'5.00'),(6,1,false,'999.99','10.00'),
  (7,2,true,NULL,'5.00'),(8,2,true,NULL,NULL),
  (9,4,true,'-1.00','1.00'),(10,4,true,'-1.01','1.00'),
  (11,5,true,'9007199254740993.10','2.00');
`;
const query = { read: "MeterBatch", select: ["id", "total", "low", "high", "mean", "distinctRates", "billed"], sort: [{ field: "id" }] };
// Hand-calculated oracle: the duplicate rate counts once for distinct; NULL
// operands never contribute to products. A rejected observation is normal data,
// excluded by the declared business condition, not by a visibility policy.
const expected = [
  { id: "1", total: "3.45", low: "-1.00", high: "2.25", mean: "0.86", distinctRates: 3, billed: "2.5750" },
  { id: "2", total: "0.00", low: null, high: null, mean: null, distinctRates: 0, billed: "0.0000" },
  { id: "3", total: "0.00", low: null, high: null, mean: null, distinctRates: 0, billed: "0.0000" },
  { id: "4", total: "-2.01", low: "-1.01", high: "-1.00", mean: "-1.01", distinctRates: 2, billed: "-2.0100" },
  { id: "5", total: "9007199254740993.10", low: "9007199254740993.10", high: "9007199254740993.10",
    mean: "9007199254740993.10", distinctRates: 1, billed: "18014398509481986.2000" },
];
const allBilled = "18014398509481986.7650";
const allDistinct = 5;

after(cleanupTemp);
for (const wire of ["decimal", "safe"]) test("native conditional grouped aggregate SDK parity (" + wire + ")", { timeout: 120_000 }, async () => {
  const f = await startFixture({ definition, seed, sdkImport: join(root, "product/sdk/index.ts"), wire });
  try {
    const rows = expected.map(row => ({ ...row, id: wire === "safe" ? Number(row.id) : row.id }));
    assert.equal(f.serviceFingerprint, f.fingerprint);
    assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(id,accepted,rate::text,units::text) ORDER BY id) FROM ${S}.meter_reading")), [
      [1,true,"1.10","2.00"],[2,true,"2.25","1.50"],[3,true,"-1.00","3.00"],[4,true,"1.10",null],[5,true,null,"5.00"],
      [6,false,"999.99","10.00"],[7,true,null,"5.00"],[8,true,null,null],[9,true,"-1.00","1.00"],[10,true,"-1.01","1.00"],
      [11,true,"9007199254740993.10","2.00"],
    ]);
    const grouped = await f.post("/read", { query });
    assert.equal(grouped.body.ok, true, JSON.stringify(grouped.body));
    assert.deepEqual(grouped.body.rows, rows);
    for (const [aggregate, result] of [["MeterBatch.allBilled", allBilled], ["MeterBatch.allDistinct", allDistinct]]) {
      const raw = await f.post("/read", { query: { aggregate, input: {} } });
      assert.equal(raw.body.ok, true, JSON.stringify(raw.body));
      assert.deepEqual(raw.body.rows, [result]);
    }
    const { contract } = await import(join(f.dir, "binding.ts"));
    const ts = connect(f.base, f.tokens.user, contract);
    assert.deepEqual((await ts.read(query)).rows, rows);
    assert.equal(await ts.aggregateDecimal({ aggregate: "MeterBatch.allBilled" }), allBilled);
    assert.equal(await ts.aggregate({ aggregate: "MeterBatch.allDistinct" }), allDistinct);
    writeFileSync(join(f.dir, "run.py"), `
import json, sys
sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, read_meter_batch
client = Client(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, contract_fingerprint=CONTRACT_FINGERPRINT)
print(json.dumps({
    "grouped": read_meter_batch(client, ${JSON.stringify(query)}),
    "allBilled": client.aggregate_decimal("MeterBatch.allBilled"),
    "allDistinct": client.aggregate("MeterBatch.allDistinct"),
}))
`);
    const py = JSON.parse(run("python3", [join(f.dir, "run.py")], { cwd: f.dir, env: { PYTHONDONTWRITEBYTECODE: "1" } }));
    assert.deepEqual(py, { grouped: rows, allBilled, allDistinct });
  } finally {
    await f.stop();
  }
});
