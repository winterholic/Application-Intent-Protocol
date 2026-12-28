// Real generated Python and TypeScript SDKs read the same ordinary native window projections.
// Run with an isolated PostgreSQL test database and AIP_BIN; no worker/provider needed.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { startFixture, cleanupTemp, root, run } from "../test-support/service-fixture.mjs";

const sdk = join(root, "product/sdk/index.ts");
const python = join(root, "product/python");
const definition = `
actor Reader
resource Reader { fields { id: Id } rows read when true }
resource Observation {
  fields { id: Id; batch: Text; sequence: Int; score: Int; charge: Decimal(10,2); sample: Decimal(10,2)?; observed: Time? }
  rows read when true
  expose read {
    select id, batch, sequence, score, charge, sample, observed
    sort id
    window top = rank partition batch order score desc
    window rolling = sum charge partition batch order sequence rows 1 preceding
    window average = avg sample partition batch order sequence rows 1 preceding
    budget { rows 20; depth 1; deadline 2s; cost 1000; windowRows 100 }
  }
}
`;
const seed = `
INSERT INTO \${S}.reader(id) VALUES (1);
INSERT INTO \${S}.observation(id,batch,sequence,score,charge,sample,observed) VALUES
  (4,'cedar',4,2,'3.25','1.00','2026-12-28T04:00:00Z'),
  (1,'cedar',1,8,'1.10',NULL,NULL),
  (6,'spruce',2,3,'1.25','2.50','2026-12-28T06:00:00Z'),
  (2,'cedar',2,9,'2.20','2.00','2026-12-28T02:00:00Z'),
  (5,'spruce',1,4,'5.00',NULL,'2026-12-28T05:00:00Z'),
  (3,'cedar',3,9,'0.30','4.00','2026-12-28T03:00:00Z');
`;
const input = {
  select: ["id", "batch", "sequence", "observed"], window: ["top", "rolling", "average"],
};
const time = hour => `2026-12-28T${hour}:00:00+00:00`;
const expected = [
  { id: "2", batch: "cedar", sequence: 2, observed: time("02"), top: 1, rolling: "3.30", average: "2.000000" },
  { id: "3", batch: "cedar", sequence: 3, observed: time("03"), top: 1, rolling: "2.50", average: "3.000000" },
  { id: "1", batch: "cedar", sequence: 1, observed: null, top: 3, rolling: "1.10", average: null },
  { id: "4", batch: "cedar", sequence: 4, observed: time("04"), top: 4, rolling: "3.55", average: "2.500000" },
  { id: "5", batch: "spruce", sequence: 1, observed: time("05"), top: 1, rolling: "5.00", average: null },
  { id: "6", batch: "spruce", sequence: 2, observed: time("06"), top: 2, rolling: "6.25", average: "2.500000" },
];

after(cleanupTemp);
for (const wire of ["decimal", "safe"]) for (const boundary of [false, true]) test(`native ordinary window result parity (${wire} wire, ${boundary ? "UTC boundary" : "ordinary UTC"})`, { timeout: 120_000 }, async () => {
  const suppliedSeed = boundary ? seed.replace("2026-12-28T02:00:00Z", "9999-12-31T23:59:59-14:00")
    .replace("2026-12-28T03:00:00Z", "0001-01-01T00:00:00+14:00") : seed;
  const f = await startFixture({ definition, seed: suppliedSeed, sdkImport: sdk, wire });
  try {
    const rows = expected.map(row => ({ ...row,
      observed: boundary && row.id === "2" ? "10000-01-01T13:59:59+00:00"
        : boundary && row.id === "3" ? "0001-12-31T10:00:00+00:00 BC" : row.observed,
      id: wire === "safe" ? Number(row.id) : row.id,
    }));
    const wanted = { all: rows, filtered: rows.slice(0, 2), spruce: rows.slice(4, 5) };
    assert.equal(f.serviceFingerprint, f.fingerprint);
    writeFileSync(join(f.dir, "package.json"), '{"private":true,"type":"module"}');
    writeFileSync(join(f.dir, "run.ts"), `
import { connect } from ${JSON.stringify(sdk)};
import { contract } from "./binding.ts";
const client = connect(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, contract);
const base = ${JSON.stringify(input)} as const;
const all = (await client.window("Observation", base)).rows;
const filtered = (await client.window("Observation", { ...base, partition: { batch: "cedar" }, rankAtMost: { top: 1 } })).rows;
const spruce = (await client.window("Observation", { ...base, partition: { batch: "spruce" }, limit: 1 })).rows;
console.log(JSON.stringify({ all, filtered, spruce }));
`);
    writeFileSync(join(f.dir, "run.py"), `
import json, sys
sys.path.insert(0, ${JSON.stringify(python)})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, window_observation
client = Client(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, contract_fingerprint=CONTRACT_FINGERPRINT)
base = ${JSON.stringify(input)}
all_rows = window_observation(client, **base)
filtered = window_observation(client, **base, partition={"batch":"cedar"}, rank_at_most={"top":1})
spruce = window_observation(client, **base, partition={"batch":"spruce"}, limit=1)
print(json.dumps({"all":all_rows,"filtered":filtered,"spruce":spruce}))
`);
    const native = await f.post("/read", { query: { read: "Observation", ...input } });
    assert.equal(native.body.ok, true);
    assert.deepEqual(native.body.rows, rows);
    const ts = run(process.execPath, [join(f.dir, "run.ts")], { cwd: f.dir, allowFail: true });
    const py = run("python3", [join(f.dir, "run.py")], { cwd: f.dir, allowFail: true, env: { PYTHONDONTWRITEBYTECODE: "1" } });
    assert.deepEqual([ts.status, py.status], [0, 0], `TypeScript: ${ts.stderr}\nPython: ${py.stderr}`);
    assert.deepEqual(JSON.parse(ts.stdout), wanted);
    assert.deepEqual(JSON.parse(py.stdout), wanted);
    // Independent persisted-row oracle: input values, not a second copy of the runtime's window SQL.
    assert.deepEqual(JSON.parse(f.sql(`SELECT json_agg(json_build_array(id,batch,sequence,score,charge::text,sample::text) ORDER BY id) FROM \${S}.observation`)), [
      [1,"cedar",1,8,"1.10",null], [2,"cedar",2,9,"2.20","2.00"], [3,"cedar",3,9,"0.30","4.00"],
      [4,"cedar",4,2,"3.25","1.00"], [5,"spruce",1,4,"5.00",null], [6,"spruce",2,3,"1.25","2.50"],
    ]);
  } finally {
    await f.stop();
  }
});
