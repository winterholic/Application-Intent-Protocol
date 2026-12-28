// Native generated SDK regression: root selections can contain only relations.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { connect } from "../sdk/index.ts";
import { startFixture, cleanupTemp, root, run } from "../test-support/service-fixture.mjs";
const definition = `actor Curator
resource Curator { fields { id: Id } }
resource Room {
  fields { id: Id; label: Text }
  rows read when true
  expose read { select id, label }
}
resource Rack {
  fields { id: Id; label: Text; room: Room }
  rows read when true
  expose read { select id, label, room; traverse room { select id, label } }
}
resource Artifact {
  fields { id: Id; rack: Rack? }
  rows read when true
  expose read {
    traverse rack { select id, label, room }
    budget { rows 10; depth 3; deadline 2s; cost 1000 }
  }
}
resource Crate {
  fields { id: Id }
  rows read when true
  expose read {
    traverse compartments via Compartment.crate { select id, label; limit 3 }
    budget { rows 10; depth 2; deadline 2s; cost 1000 }
  }
}
resource Compartment {
  fields { id: Id; crate: Crate; label: Text }
  rows read when true
  expose read { select id, label; budget { rows 5; depth 1; deadline 1s; cost 100 } }
}
resource Blank { fields { id: Id } rows read when true expose read { budget { rows 5; depth 1; deadline 1s; cost 100 } } }
`;
const seed = `
INSERT INTO \${S}.curator(id) VALUES (1);
INSERT INTO \${S}.room(id,label) VALUES (1,'reading room'),(2,'work room');
INSERT INTO \${S}.rack(id,label,room_id) VALUES (7,'north rack',1),(8,'south rack',2);
INSERT INTO \${S}.artifact(id,rack_id) VALUES (1,7),(2,NULL),(3,8);
INSERT INTO \${S}.crate(id) VALUES (1),(2);
INSERT INTO \${S}.compartment(id,crate_id,label) VALUES (9,1,'overflow'),(7,1,'right'),(5,1,'left');
`;
const queries = {
  artifacts: { read: "Artifact", select: [{ rack: { select: ["id", "label", { room: { select: ["label"] } }] } }] },
  crates: { read: "Crate", select: [{ compartments: { select: ["id", "label"], limit: 2 } }] },
  compartments: { read: "Compartment", select: ["id", "label"] },
};
after(cleanupTemp);
for (const wire of ["decimal", "safe"]) test("native relation-only root generated SDK (" + wire + ")", { timeout: 120_000 }, async () => {
  const f = await startFixture({ definition, seed, sdkImport: join(root, "product/sdk/index.ts"), wire });
  try {
    const id = n => wire === "safe" ? n : String(n);
    const expected = {
      artifacts: [
        { rack: { id: id(7), label: "north rack", room: { label: "reading room" } } },
        { rack: null },
        { rack: { id: id(8), label: "south rack", room: { label: "work room" } } },
      ],
      crates: [{ compartments: [{ id: id(5), label: "left" }, { id: id(7), label: "right" }] }, { compartments: [] }],
      compartments: [{ id: id(5), label: "left" }, { id: id(7), label: "right" }, { id: id(9), label: "overflow" }],
    };
    assert.equal(f.serviceFingerprint, f.fingerprint);
    const { contract } = await import(join(f.dir, "binding.ts"));
    const ts = connect(f.base, f.tokens.user, contract);
    for (const [name, query] of Object.entries(queries)) {
      const result = await f.post("/read", { query });
      assert.equal(result.body.ok, true, JSON.stringify(result.body));
      assert.deepEqual(result.body.rows, expected[name]);
      assert.deepEqual((await ts.read(query)).rows, expected[name]);
    }
    // Independent persisted-row check: the unselected third child still exists.
    assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(id,label) ORDER BY id) FROM ${S}.compartment")), [[5,"left"],[7,"right"],[9,"overflow"]]);
    // The Python import itself must succeed before a generated query can execute.
    writeFileSync(join(f.dir, "run.py"), `
import json, sys
sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, read_artifact, read_crate, read_compartment
client = Client(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, contract_fingerprint=CONTRACT_FINGERPRINT)
queries = ${JSON.stringify(queries)}
print(json.dumps({
    "artifacts": read_artifact(client, queries["artifacts"]),
    "crates": read_crate(client, queries["crates"]),
    "compartments": read_compartment(client, queries["compartments"]),
}))
`);
    const py = JSON.parse(run("python3", [join(f.dir, "run.py")], { cwd: f.dir, env: { PYTHONDONTWRITEBYTECODE: "1" } }));
    assert.deepEqual(py, expected);
  } finally {
    await f.stop();
  }
});
