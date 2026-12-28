// Worker-free DEFAULT-01 / SDK-01: valid nonempty subset patches preserve
// absent fields; explicit null clears only a nullable field. Numeric IDs in
// both wire modes, both generated SDKs, independent persisted-row oracle.
// Complementary to the broader mixed-worker SDK semantics suite.
import assert from "node:assert/strict";
import {writeFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {startFixture,cleanupTemp,root,run} from "../test-support/service-fixture.mjs";

const definition=`
actor Archivist
resource Archivist { fields { id: Id } }
resource DisplayCard {
  fields { id: Id; heading: Text(1..80); annotation: Text(1..100)? }
  rows read when true
  transition revise {
    from true
    allow actor != null
    patch heading, annotation
  }
  expose apply revise { target id; bulk maxRows 1 }
  expose read {
    select id, heading, annotation
    sort id
    budget { rows 10; depth 1; deadline 2s; cost 100 }
  }
}
`;
const seed=`
INSERT INTO \${S}.archivist(id) VALUES (1);
INSERT INTO \${S}.display_card(id,heading,annotation) VALUES
 (1,'river','blue ink'),(2,'garden','pencil'),(3,'hill','untouched');
`;
after(cleanupTemp);
for(const wire of ["decimal","safe"]) test("nonempty partial patch preserves omitted field ("+wire+")",{timeout:120000},async()=>{
  const f=await startFixture({definition,seed,wire,sdkImport:join(root,"product/sdk/index.ts")});
  try {
    assert.equal(f.serviceFingerprint,f.fingerprint);
    const {contract}=await import(join(f.dir,"binding.ts"));
    const id=n=>wire==="safe"?n:String(n);
    const card=(n,heading,annotation)=>({id:id(n),heading,annotation});
    const initial=[card(1,"river","blue ink"),card(2,"garden","pencil"),card(3,"hill","untouched")];
    const first=[card(1,"riverbank","blue ink"),initial[1],initial[2]];
    const second=[card(1,"riverbank",null),initial[1],initial[2]];
    const third=[second[0],card(2,"orchard","pencil"),initial[2]];
    const final=[second[0],card(2,"orchard",null),initial[2]];
    const query={read:"DisplayCard",select:["id","heading","annotation"],sort:[{field:"id",dir:"asc"}]};
    const db=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,heading,annotation) ORDER BY id) FROM ${S}.display_card"));
    const oracle=rows=>rows.map(r=>[Number(r.id),r.heading,r.annotation]);
    const ts=connect(f.base,f.tokens.user,contract);
    assert.deepEqual(db(),oracle(initial));assert.deepEqual((await ts.read(query)).rows,initial);
    const patch=async(values,key)=>{
      const result=await ts.apply({apply:"DisplayCard.revise",target:{ids:[id(1)]},values},{key});
      assert.equal(result.ok,true,JSON.stringify(result));assert.deepEqual(result.changed,[id(1)]);
    };
    await patch({heading:"riverbank"},"display-ts-heading");
    assert.deepEqual((await ts.read(query)).rows,first);assert.deepEqual(db(),oracle(first));
    await patch({annotation:null},"display-ts-clear");
    assert.deepEqual((await ts.read(query)).rows,second);assert.deepEqual(db(),oracle(second));

    // Each Python step starts from a fresh typed read and is independently
    // checked against physical persisted rows by the parent test.
    const pyStep=async(values,key)=>{
      writeFileSync(join(f.dir,"patch.py"),`
import json,sys
sys.path.insert(0,${JSON.stringify(join(root,"product/python"))})
from aip_sdk import Client
from binding import CONTRACT_FINGERPRINT, read_display_card, apply_display_card_revise
c=Client(${JSON.stringify(f.base)},${JSON.stringify(f.tokens.user)},contract_fingerprint=CONTRACT_FINGERPRINT)
query=${JSON.stringify(query)}
before=read_display_card(c,query)
values=json.loads(${JSON.stringify(JSON.stringify(values))})
r=apply_display_card_revise(c,{"ids":[${JSON.stringify(id(2))}]},values,key=${JSON.stringify(key)})
print(json.dumps({"before":before,"result":r,"after":read_display_card(c,query)}))
`);
      const py=JSON.parse(run("python3",[join(f.dir,"patch.py")],{cwd:f.dir,env:{PYTHONDONTWRITEBYTECODE:"1"}}));
      assert.equal(py.result.ok,true,JSON.stringify(py.result));assert.deepEqual(py.result.changed,[id(2)]);
      return py;
    };
    const rename=await pyStep({heading:"orchard"},"display-py-heading");
    assert.deepEqual(rename.before,second);assert.deepEqual(rename.after,third);assert.deepEqual(db(),oracle(third));
    const clear=await pyStep({annotation:null},"display-py-clear");
    assert.deepEqual(clear.before,third);assert.deepEqual(clear.after,final);assert.deepEqual(db(),oracle(final));
    const fresh=connect(f.base,f.tokens.user,contract);
    assert.deepEqual((await fresh.read(query)).rows,final);
    console.log(JSON.stringify({wire,fingerprint:f.fingerprint,initial:oracle(initial),tsAfter:oracle(second),pythonAfter:oracle(final)}));
  } finally {await f.stop();}
});
