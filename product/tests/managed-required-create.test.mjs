import assert from "node:assert/strict";
import {after,test} from "node:test";
import {startFixture,cleanupTemp} from "../test-support/service-fixture.mjs";
const definition=`
actor Clerk
resource Clerk { fields { id: Id } }
resource Label {
 fields { id: Id; title: Text; memo: Text? }
 rows read when true
 expose create { allow actor != null; fields title, memo }
 expose read { select id,title,memo; sort id; budget { rows 10; depth 1; deadline 2s; cost 100 } }
}
`;
after(cleanupTemp);
test("managed ordinary required field remains required; omitted nullable field is null",async()=>{
 const f=await startFixture({definition,seed:"INSERT INTO ${S}.clerk(id) VALUES (1);"});
 try {
  const create=(key,values)=>f.post("/apply",{key,request:{atomic:[{create:"Label",values}]}});
  const absent=(await create("missing-title",{memo:"ordinary note"})).body;
  assert.equal(absent.ok,false);assert.equal(absent.code,"WIRE.BAD_VALUE");
  assert.equal(f.sql("SELECT count(*) FROM ${S}.label"),"0");
  const valid=(await create("valid-title",{title:"ordinary label"})).body;
  assert.equal(valid.ok,true,JSON.stringify(valid));
  assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(title,memo) ORDER BY id) FROM ${S}.label")),[["ordinary label",null]]);
  console.log(JSON.stringify({fingerprint:f.fingerprint,missing:absent.code,persisted:[["ordinary label",null]]}));
 }finally{await f.stop();}
});
