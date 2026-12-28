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
  const absentReply=await create("missing-title",{memo:"ordinary note"});
  const absent=absentReply.body;
  assert.equal(absent.ok,false);assert.equal(absent.code,"WIRE.BAD_VALUE");
  const refusalId=absentReply.headers.get("x-request-id");
  assert.ok(refusalId);assert.equal(absent.requestId,refusalId);
  assert.equal(f.sql("SELECT count(*) FROM ${S}.label"),"0");
  const validReply=await create("valid-title",{title:"ordinary label"});
  const valid=validReply.body;
  assert.equal(valid.ok,true,JSON.stringify(valid));
  assert.ok(validReply.headers.get("x-request-id"));
  assert.equal(Object.hasOwn(valid,"requestId"),false);assert.equal(Object.hasOwn(valid,"retry"),false);
  assert.deepEqual(JSON.parse(f.sql("SELECT json_agg(json_build_array(title,memo) ORDER BY id) FROM ${S}.label")),[["ordinary label",null]]);
  const id=f.sql("SELECT id::text FROM ${S}.label");
  const read=await f.post("/read",{query:{read:"Label",select:["id","title","memo"],sort:[{field:"id"}]}});
  assert.equal(read.body.ok,true,JSON.stringify(read.body));
  assert.ok(read.headers.get("x-request-id"));
  assert.deepEqual(read.body.rows,[{id,title:"ordinary label",memo:null}]);
  console.log(JSON.stringify({fingerprint:f.fingerprint,missing:absent.code,persisted:[["ordinary label",null]]}));
 }finally{await f.stop();}
});
