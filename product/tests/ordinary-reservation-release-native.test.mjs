// Ordinary explicit native release, not a Saga or automatic compensation engine.
// Reservation state and resource accounting share a transaction.
import assert from "node:assert/strict";
import { writeFileSync } from "node:fs";
import { join } from "node:path";
import { after, test } from "node:test";
import { connect } from "../sdk/index.ts";
import { startFixture, cleanupTemp, root, run } from "../test-support/service-fixture.mjs";

const definition = `
actor Coordinator
resource Coordinator { fields { id: Id } }
resource DeskPool {
  fields { id: Id; total: Int(1..20); free: Int(0..20) }
  rows read when true
  check enoughCapacity when free <= total
  expose read { select id, total, free; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
}
enum ReservationState { REQUESTED, HELD, RELEASED }
resource DeskReservation {
  fields { id: Id; pool: DeskPool; units: Int(1..10); state: ReservationState }
  rows read when true
  expose read { select id, units, state; sort id; budget { rows 10; depth 1; deadline 2s; cost 1000 } }
  transition hold {
    allow actor != null
    from state = REQUESTED
    to state = HELD
    update DeskPool where id = this.pool { free = free - this.units }
  }
  expose apply hold { target id; bulk maxRows 1 }
  transition release {
    allow actor != null
    from state = HELD
    to state = RELEASED
    update DeskPool where id = this.pool { free = free + this.units }
  }
  expose apply release { target id; bulk maxRows 1 }
}
`;
const seed = `
INSERT INTO \${S}.coordinator(id) VALUES (1);
INSERT INTO \${S}.desk_pool(id,total,free) VALUES (1,10,10),(2,8,8);
INSERT INTO \${S}.desk_reservation(id,pool_id,units,state) VALUES
 (1,1,3,'REQUESTED'),(2,1,4,'REQUESTED'),(3,2,2,'REQUESTED');
`;
const pools = { read: "DeskPool", select: ["id","total","free"], sort: [{field:"id"}] };
const reservations = { read: "DeskReservation", select: ["id","units","state"], sort: [{field:"id"}] };

after(cleanupTemp);
for (const wire of ["decimal","safe"]) test("ordinary reservation and explicit release conserve capacity ("+wire+")", { timeout: 120_000 }, async () => {
  const f = await startFixture({ definition, seed, sdkImport: join(root,"product/sdk/index.ts"), wire });
  const id = n => wire === "safe" ? n : String(n);
  try {
    assert.equal(f.serviceFingerprint,f.fingerprint);
    const { contract } = await import(join(f.dir,"binding.ts"));
    writeFileSync(join(f.dir,"run.py"), `
import json, sys
sys.path.insert(0, ${JSON.stringify(join(root,"product/python"))})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, read_desk_pool, read_desk_reservation
client = Client(${JSON.stringify(f.base)}, ${JSON.stringify(f.tokens.user)}, contract_fingerprint=CONTRACT_FINGERPRINT)
print(json.dumps([read_desk_pool(client, ${JSON.stringify(pools)}), read_desk_reservation(client, ${JSON.stringify(reservations)})]))
`);
    const verify = async (free,states) => {
      const poolRows = [{id:id(1),total:10,free:free[0]},{id:id(2),total:8,free:free[1]}];
      const reservationRows = [3,4,2].map((units,i)=>({id:id(i+1),units,state:states[i]}));
      const client = connect(f.base,f.tokens.user,contract);
      for (const [query,expected] of [[pools,poolRows],[reservations,reservationRows]]) {
        const raw = await f.post("/read",{query});
        assert.equal(raw.body.ok,true,JSON.stringify(raw.body));
        assert.deepEqual(raw.body.rows,expected);
        assert.deepEqual((await client.read(query)).rows,expected);
      }
      assert.deepEqual(JSON.parse(run("python3",[join(f.dir,"run.py")],{cwd:f.dir,env:{PYTHONDONTWRITEBYTECODE:"1"}})),[poolRows,reservationRows]);
      assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(id,pool_id,units,state) ORDER BY id) FROM ${S}.desk_reservation")),[
        [1,1,3,states[0]],[2,1,4,states[1]],[3,2,2,states[2]]
      ]);
      const accounting = JSON.parse(f.sql("SELECT json_agg(json_build_array(p.id,p.total,p.free,coalesce(r.held,0)) ORDER BY p.id) FROM ${S}.desk_pool p LEFT JOIN (SELECT pool_id,sum(units) held FROM ${S}.desk_reservation WHERE state='HELD' GROUP BY pool_id) r ON r.pool_id=p.id"));
      assert.deepEqual(accounting,[[1,10,free[0],10-free[0]],[2,8,free[1],8-free[1]]]);
      for (const [,total,available,held] of accounting) assert.equal(available+held,total);
    };
    const apply = async (transition,n,key) => (await f.post("/apply",{key,request:{apply:"DeskReservation."+transition,target:{ids:[id(n)]}}})).body;
    const accepted = async (transition,n,key) => {
      const result = await apply(transition,n,key);
      assert.equal(result.ok,true,JSON.stringify(result));
      assert.deepEqual(result.changed,[id(n)]);
      assert.deepEqual(result.unchanged,[]);
      return result;
    };
    await verify([10,8],["REQUESTED","REQUESTED","REQUESTED"]);
    await accepted("hold",1,"ordinary-reserve-1");
    await accepted("hold",2,"ordinary-reserve-2");
    await accepted("hold",3,"ordinary-reserve-3");
    await verify([3,6],["HELD","HELD","HELD"]);
    const released = await accepted("release",1,"ordinary-release-1");
    await verify([6,6],["RELEASED","HELD","HELD"]);
    const replay = await apply("release",1,"ordinary-release-1");
    assert.equal(replay.replayed,true);
    assert.deepEqual(replay.changed,released.changed);
    assert.deepEqual(replay.unchanged,released.unchanged);
    await verify([6,6],["RELEASED","HELD","HELD"]);
    const duplicate = await apply("release",1,"ordinary-release-1-new");
    assert.equal(duplicate.ok,false);
    assert.equal(duplicate.code,"WIRE.INVALID_STATE");
    await verify([6,6],["RELEASED","HELD","HELD"]);
    await accepted("release",2,"ordinary-release-2");
    await accepted("release",3,"ordinary-release-3");
    await verify([10,8],["RELEASED","RELEASED","RELEASED"]);
  } finally { await f.stop(); }
});
