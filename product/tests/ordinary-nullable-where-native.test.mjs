// SDK-01/02: ordinary scalar equality cannot carry SQL null; only read
// isNull and nullable stored values/patches have their own null contracts.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {cleanupTemp,root,startFixture} from "../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(join(root,"product/tests/fixtures/ordinary-nullable-equality/app.aip"),"utf8");
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary nullable equality/patch/read runtime ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed:"INSERT INTO ${S}.exhibit(id,label,rank,reviewed) VALUES (1,NULL,NULL,false),(2,'label',4,false); SELECT setval(pg_get_serial_sequence('${S}.exhibit','id'),2);",wire,actors:{reader:1},sdkImport:sdkEntry});
 try{
  assert.equal(f.fingerprint,f.serviceFingerprint);
  const id=n=>wire==="safe"?n:String(n),state=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,label,rank,reviewed) ORDER BY id) FROM ${S}.exhibit"));
  const initial=[[1,null,null,false],[2,"label",4,false]];assert.deepEqual(state(),initial);
  const q={read:"Exhibit",select:["id","label","rank","reviewed"],sort:[{field:"id"}]};
  const sdk=await tsClient(f,"reader");
  assert.deepEqual((await sdk.read({...q,filter:[{field:"label",op:"isNull",value:true}]})).rows,[{id:id(1),label:null,rank:null,reviewed:false}]);
  for(const field of ["label","rank"]){
   const r=(await f.post("/apply",{request:{apply:"Exhibit.review",target:{where:[{field,op:"eq",value:null}]}},key:"null-"+field},{token:"reader"})).body;
   assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,"WIRE.BAD_VALUE");
  }
  assert.deepEqual(state(),initial);
  const py=pythonRun(f,`
n=2 if binding.ID_WIRE=="safe-number-v13" else "2"
nulls=binding.read_exhibit(client,{"read":"Exhibit","select":["id","label","rank","reviewed"],"filter":[{"field":"label","op":"isNull","value":True}]})
review=binding.apply_exhibit_review(client,{"where":[{"field":"label","op":"eq","value":"label"},{"field":"rank","op":"eq","value":4}]},key="valid-review")
patch=binding.apply_exhibit_edit(client,{"ids":[n]},{"label":None,"rank":None},key="clear-fields")
create=binding.create_exhibit(client,{"label":None,"rank":None,"reviewed":False},key="create-null")
print(json.dumps({"nulls":nulls,"review":review,"patch":patch,"create":create}))
`,{token:"reader"});
  assert.deepEqual(py.nulls,[{id:id(1),label:null,rank:null,reviewed:false}]);assert.equal(py.review.ok,true);assert.deepEqual(py.review.changed,[id(2)]);assert.equal(py.patch.ok,true);assert.deepEqual(py.patch.changed,[id(2)]);assert.equal(py.create.ok,true,JSON.stringify(py.create));
  const created=py.create.created[0].id;assert.deepEqual(state(),[[1,null,null,false],[2,null,null,true],[Number(created),null,null,false]]);
  console.log(JSON.stringify({wire,review:py.review,patch:py.patch,created,final:state()}));
 }finally{await f.stop();}
});
