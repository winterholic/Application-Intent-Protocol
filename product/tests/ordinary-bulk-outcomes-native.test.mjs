// DATA-08: atomic bounded ordinary bulk, including declared unchanged outcomes.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { connect } from "../sdk/index.ts";
import { startFixture, cleanupTemp, root, run } from "../test-support/service-fixture.mjs";
const definition = `
actor Operator
resource Operator { fields { id: Id } }
resource Parcel {
  fields { id: Id; ready: Bool; finished: Bool }
  rows read when true
  expose read { select id, ready, finished; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
  transition finish { allow actor != null; from ready = true and finished = false; to finished = true; repeat unchanged }
  expose apply finish { target id; bulk maxRows 2 }
  transition prepare { allow actor != null; from ready = false; to ready = true }
  expose apply prepare { target id; bulk maxRows 1 }
}
`;
const seed = `
INSERT INTO \${S}.operator(id) VALUES(1);
INSERT INTO \${S}.parcel(id,ready,finished) VALUES(1,true,false),(2,true,false),(3,false,false),(4,true,true);
`;
const query = { read: "Parcel", select: ["id", "ready", "finished"], sort: [{ field: "id" }] };
after(cleanupTemp);
for (const wire of ["decimal", "safe"]) test("native bounded bulk atomic and declared unchanged outcomes (" + wire + ")", { timeout: 120_000 }, async () => {
  const f = await startFixture({ definition, seed, sdkImport: join(root, "product/sdk/index.ts"), wire });
  const id = n => wire === "safe" ? n : String(n);
  try {
    const { contract } = await import(join(f.dir, "binding.ts"));
    assert.equal(f.serviceFingerprint, f.fingerprint);
    writeFileSync(join(f.dir, "run.py"), `
import json, sys
sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})
from aip_sdk import Client
from binding import read_parcel, CONTRACT_FINGERPRINT
client = Client(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, contract_fingerprint=CONTRACT_FINGERPRINT)
print(json.dumps(read_parcel(client, ${JSON.stringify(query)})))
`);
    const verify = async rows => {
      const expected = rows.map(([n,ready,finished]) => ({ id: id(n), ready, finished }));
      const raw = await f.post("/read", { query });
      assert.equal(raw.body.ok, true);
      assert.deepEqual(raw.body.rows, expected);
      assert.deepEqual((await connect(f.base, f.tokens.user, contract).read(query)).rows, expected);
      assert.deepEqual(JSON.parse(run("python3", [join(f.dir,"run.py")], { cwd: f.dir, env: { PYTHONDONTWRITEBYTECODE: "1" } })), expected);
      assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(id,ready,finished) ORDER BY id) FROM ${S}.parcel")), rows);
    };
    const apply = async (transition, ids, key) => (await f.post("/apply", { key, request: { apply: "Parcel."+transition, target: { ids: ids.map(id) } } })).body;
    const initial = [[1,true,false],[2,true,false],[3,false,false],[4,true,true]];
    await verify(initial);
    const bounded = await apply("finish", [1,2,4], "ordinary-bulk-limit");
    assert.equal(bounded.ok, false);
    assert.equal(bounded.code, "WIRE.BULK_LIMIT");
    await verify(initial);
    const mixed = await apply("finish", [1,3], "ordinary-bulk-mixed");
    assert.equal(mixed.ok, false);
    assert.equal(mixed.code, "WIRE.INVALID_STATE");
    await verify(initial);
    const accepted = await apply("finish", [1,4], "ordinary-bulk-success");
    assert.equal(accepted.ok, true, JSON.stringify(accepted));
    assert.deepEqual(accepted.changed, [id(1)]);
    assert.deepEqual(accepted.unchanged, [id(4)]);
    const replay = await apply("finish", [1,4], "ordinary-bulk-success");
    assert.equal(replay.replayed, true);
    assert.deepEqual(replay.changed, accepted.changed);
    assert.deepEqual(replay.unchanged, accepted.unchanged);
    await verify([[1,true,true],[2,true,false],[3,false,false],[4,true,true]]);
    assert.equal((await apply("prepare", [3], "ordinary-bulk-prepare")).ok, true);
    const recovered = await apply("finish", [2,3], "ordinary-bulk-recovered");
    assert.equal(recovered.ok, true);
    assert.deepEqual(recovered.changed, [id(2),id(3)]);
    assert.deepEqual(recovered.unchanged, []);
    await verify([[1,true,true],[2,true,true],[3,true,true],[4,true,true]]);
  } finally { await f.stop(); }
});
