// Ordinary ordered catalogue projection: a to-one relation and conditional count.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { connect } from "../sdk/index.ts";
import { startFixture, cleanupTemp, root, run } from "../test-support/service-fixture.mjs";

const definition = `
actor Librarian
resource Librarian { fields { id: Id } }
access catalogueReservations(a: Librarian) = true
resource Shelf {
  fields { id: Id; label: Text }
  rows read when true
  expose read { select id, label }
}
resource Book {
  fields { id: Id; title: Text; shelf: Shelf? }
  rows read when true
  aggregate activeReservations: Int { source Reservation; sourceAccess catalogueReservations(actor); groupKey book; where active = true; callerFilter none; rowOutput none; release count }
  expose read {
    select id, title, activeReservations
    traverse shelf { select id, label }
    sort id
    budget { rows 10; depth 2; deadline 2s; cost 1000 }
  }
}
resource Reservation {
  fields { id: Id; book: Book; active: Bool }
  rows read when true
  transition release { allow actor != null; from active = true; to active = false }
  expose apply release { target id; bulk maxRows 1 }
}
`;
const seed = `
INSERT INTO \${S}.librarian(id) VALUES (1);
INSERT INTO \${S}.shelf(id,label) VALUES (4,'Window'),(9,'Quiet');
INSERT INTO \${S}.book(id,title,shelf_id) VALUES (1,'Atlas',4),(2,'Herbs',9),(3,'Birds',NULL);
INSERT INTO \${S}.reservation(id,book_id,active) VALUES (1,1,true),(2,1,true),(3,1,false),(4,2,false);
`;
const query = { read: "Book", select: ["id", "title", "activeReservations", { shelf: { select: ["id", "label"] } }], sort: [{ field: "id", dir: "desc" }] };
after(cleanupTemp);
for (const wire of ["decimal", "safe"]) test("ordered native relation and conditional count after reservation release (" + wire + ")", { timeout: 120_000 }, async () => {
  const f = await startFixture({ definition, seed, sdkImport: join(root, "product/sdk/index.ts"), wire });
  const id = n => wire === "safe" ? n : String(n);
  try {
    assert.equal(f.serviceFingerprint, f.fingerprint);
    const { contract } = await import(join(f.dir, "binding.ts"));
    writeFileSync(join(f.dir, "run.py"), `
import json, sys
sys.path.insert(0, ${JSON.stringify(join(root, "product/python"))})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, read_book
client = Client(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, contract_fingerprint=CONTRACT_FINGERPRINT)
print(json.dumps(read_book(client, ${JSON.stringify(query)})))
`);
    const verify = async count => {
      const expected = [
        { id: id(3), title: "Birds", shelf: null, activeReservations: 0 },
        { id: id(2), title: "Herbs", shelf: { id: id(9), label: "Quiet" }, activeReservations: 0 },
        { id: id(1), title: "Atlas", shelf: { id: id(4), label: "Window" }, activeReservations: count },
      ];
      const raw = await f.post("/read", { query });
      assert.equal(raw.body.ok, true, JSON.stringify(raw.body));
      assert.deepEqual(raw.body.rows, expected);
      // Each phase creates fresh TS and Python clients.
      const ts = connect(f.base, f.tokens.user, contract);
      assert.deepEqual((await ts.read(query)).rows, expected);
      assert.deepEqual(JSON.parse(run("python3", [join(f.dir, "run.py")], { cwd: f.dir, env: { PYTHONDONTWRITEBYTECODE: "1" } })), expected);
    };
    await verify(2);
    const changed = await f.post("/apply", { key: "catalogue-release-ordinary-1", request: { apply: "Reservation.release", target: { ids: [id(1)] } } });
    assert.equal(changed.body.ok, true, JSON.stringify(changed.body));
    await verify(1);
    assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(id,book_id,active) ORDER BY id) FROM ${S}.reservation")), [[1,1,false],[2,1,true],[3,1,false],[4,2,false]]);
    assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(id,title,shelf_id) ORDER BY id) FROM ${S}.book")), [[1,"Atlas",4],[2,"Herbs",9],[3,"Birds",null]]);
  } finally {
    await f.stop();
  }
});
