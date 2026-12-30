// Opt-in known-gap diagnostic, NOT acceptance or a default test selector.
// SDK-01/DATA-05: existing generated reference equality descriptor versus
// explicit server target refusal. No expansion of reference visibility.
import assert from "node:assert/strict";
import {readFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {binary,cleanupTemp,run,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,sdkEntry,tsClient} from "../final-support.mjs";
const definition=`resource Curator { fields { id: Id } rows read when true }
actor Curator
resource Category { fields { id: Id; label: Text } rows read when true }
resource Exhibit {
 fields { id: Id; owner: Curator; category: Category; reviewed: Bool }
 rows read when owner = actor
 transition review { from reviewed = false; allow owner = actor; to reviewed = true }
 expose read { select id,reviewed; filter category.eq; sort id; budget { rows 20; depth 1; deadline 2s; cost 1000 } }
 expose apply review { target id, where; bulk maxRows 2 }
}`;
const seed="INSERT INTO ${S}.curator(id) VALUES(1),(2); INSERT INTO ${S}.category(id,label) VALUES(7,'Display'); INSERT INTO ${S}.exhibit(id,owner_id,category_id,reviewed) VALUES(10,1,7,false),(20,2,7,false);";
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("ordinary reference read-vs-apply target contract ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{alice:1,bob:2},sdkImport:sdkEntry});
 try{
  const id=n=>wire==="safe"?n:String(n),state=()=>JSON.parse(f.sql("SELECT json_agg(json_build_array(id,reviewed) ORDER BY id) FROM ${S}.exhibit"));
  const where=[{field:"category",op:"eq",value:id(7)}],q={read:"Exhibit",select:["id","reviewed"],filter:where};
  const a=await tsClient(f,"alice"),b=await tsClient(f,"bob");
  assert.deepEqual((await a.read(q)).rows,[{id:id(10),reviewed:false}]);
  assert.deepEqual((await b.read(q)).rows,[{id:id(20),reviewed:false}]);
  const sourceTs=readFileSync(join(f.dir,"binding.ts"),"utf8"),sourcePy=readFileSync(join(f.dir,"binding.py"),"utf8");
  assert.match(sourceTs,/where: \{\s+category: Id<"Category">;/u);
  assert.match(sourcePy,/class ExhibitReviewFilter_category\(TypedDict\):\n    field: Literal\["category"\]\n    op: Literal\["eq"\]\n    value: CategoryId/u);
  const catalog=JSON.parse(run(binary,["service","catalog",f.appPath,"--wire",wire,"--canonical"]));
  const descriptor=catalog.model.resources.Exhibit.apply.review.whereFields.category;
  assert.equal(descriptor.filterable,true);assert.equal(descriptor.resource,"Category");assert.equal(descriptor.nullable,false);
  const initial=[[10,false],[20,false]];assert.deepEqual(state(),initial);
  const requested={apply:"Exhibit.review",target:{where}};
  const raw=(await f.post("/apply",{request:requested,key:"raw-ref-equality"},{token:"alice"})).body;
  assert.equal(raw.ok,false,JSON.stringify(raw));assert.equal(raw.code,"WIRE.FILTER_NOT_ALLOWED");
  const ts=await a.apply(requested,{key:"ts-ref-equality"});
  assert.equal(ts.ok,false,JSON.stringify(ts));assert.equal(ts.code,"WIRE.FILTER_NOT_ALLOWED");
  const py=pythonRun(f,`
n=7 if binding.ID_WIRE=="safe-number-v13" else "7"
q={"read":"Exhibit","select":["id","reviewed"],"filter":[{"field":"category","op":"eq","value":n}]}
r=binding.apply_exhibit_review(client,{"where":[{"field":"category","op":"eq","value":n}]},key="py-ref-equality")
print(json.dumps({"rows":binding.read_exhibit(client,q),"apply":r}))
`,{token:"alice"});
  assert.deepEqual(py.rows,[{id:id(10),reviewed:false}]);assert.equal(py.apply.ok,false);assert.equal(py.apply.code,"WIRE.FILTER_NOT_ALLOWED");
  assert.deepEqual(state(),initial);
  // Use only the caller's already-visible explicit row ID under its unchanged policy.
  const valid=await a.apply({apply:"Exhibit.review",target:{ids:[id(10)]}},{key:"known-visible-id"});
  assert.equal(valid.ok,true);assert.deepEqual(valid.changed,[id(10)]);assert.deepEqual(state(),[[10,true],[20,false]]);
  const other=await b.read(q);assert.deepEqual(other.rows,[{id:id(20),reviewed:false}]);
  console.log(JSON.stringify({wire,catalogKeys:Object.keys(catalog),canonical:descriptor,refusals:[raw.code,ts.code,py.apply.code],valid:valid.ok,state:state()}));
 }finally{await f.stop();}
});
