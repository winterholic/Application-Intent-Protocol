// Exact baseline reproduction of a legal stored Time result as next-page key.
// Generic write/filter Time input stays the existing strict RFC3339 contract.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const definition=`
resource Observer { fields { id: Id } }
actor Observer
resource Observation {
 fields { id: Id; label: Text; occurred: Time? }
 rows read when true
 expose create { allow true; fields label,occurred }
 expose read {
  select id,label,occurred
  filter occurred.eq
  sort occurred,id
  budget { rows 20; depth 1; deadline 2s; cost 1000; cursor; nullableCursor }
 }
}
resource Route {
 fields { id: Id; label: Text; observation: Observation? }
 rows read when true
 expose read {
  select id,label,observation
  traverse observation { select id,label,occurred }
  relationSort observation.occurred
  sort id
  budget { rows 20; depth 2; deadline 2s; cost 2000; cursor; nullableCursor }
 }
}
`;
const values=[
 ["past-a","0001-01-01T00:30:00.123456+02:00"],
 ["past-b","0001-01-01T00:30:00.123456+02:00"],
 ["normal-a","2026-12-31T23:30:00-02:00"],
 ["normal-b","2027-01-01T03:00:00Z"],
 ["future-a","9999-12-31T23:30:00.654321-02:00"],
 ["future-b","9999-12-31T23:30:00.654321-02:00"],
 ["unobserved",null]
];
after(cleanupTemp);
for(const wire of ["decimal","safe"])test("actual Time result keyset echo baseline ("+wire+")",{timeout:120000},async()=>{
 const f=await startFixture({definition,seed:"INSERT INTO ${S}.observer(id) VALUES(1);",wire,actors:{observer:1},sdkImport:sdkEntry});
 try{
  const rawApply=async(label,occurred,key)=>(await f.post("/apply",{request:{atomic:[{create:"Observation",values:{label,occurred}}]},key},{token:"observer"})).body;
  for(const [n,[label,occurred]] of values.entries()){
   const result=await rawApply(label,occurred,"create-"+n);assert.equal(result.ok,true,JSON.stringify(result));
   const id=result.created[0].id;assert.equal(typeof id,wire==="safe"?"number":"string");assert.equal(Number(id),n+1);
  }
  f.sql("INSERT INTO ${S}.route(id,label,observation_id) SELECT id,'route-'||label,id FROM ${S}.observation; INSERT INTO ${S}.route(id,label,observation_id) VALUES(8,'route-absent',NULL);");
  const client=await tsClient(f,"observer"),idType=wire==="safe"?"number":"string";
  const canon=(row,kind)=>{assert.equal(typeof row.id,idType);return {...row,id:String(row.id),...(kind==="route"?{observation:row.observation===null?null:{...row.observation,id:String(row.observation.id)}}:{})};};
  const states=[];
  const scenarios=[
   {resource:"Observation",kind:"direct",field:"occurred",helper:"read_observation",select:["id","label","occurred"]},
   {resource:"Route",kind:"route",field:"observation.occurred",helper:"read_route",select:["id","label",{observation:{select:["id","label","occurred"]}}]}
  ];
  const py=queries=>pythonRun(f,`
from aip_sdk import AipError
out=[]
for item in json.loads(os.environ["QUERIES"]):
 try:
  rows=getattr(binding,item["helper"])(client,item["query"])
  for r in rows:
   r["id"]=str(r["id"])
   if item["helper"]=="read_route" and r["observation"] is not None: r["observation"]["id"]=str(r["observation"]["id"])
  out.append({"ok":True,"rows":rows})
 except AipError as error: out.append({"ok":False,"code":error.code})
print(json.dumps(out))
`,{token:"observer",env:{QUERIES:JSON.stringify(queries)}});
  const raw=async(q,kind)=>{const r=(await f.post("/read",{query:q},{token:"observer"})).body;return r.ok?{ok:true,rows:r.rows.map(x=>canon(x,kind))}:{ok:false,code:r.code};};
  const ts=async(q,kind)=>{try{return {ok:true,rows:(await client.read(q)).rows.map(x=>canon(x,kind))};}catch(e){return {ok:false,code:e.code};}};
  for(const sc of scenarios)for(const dir of ["asc","desc"]){
   const order=dir==="asc"?"ASC NULLS LAST":"DESC NULLS FIRST";
   const source=sc.kind==="direct"?"${S}.observation o":"${S}.route r LEFT JOIN ${S}.observation o ON o.id=r.observation_id";
   const row=sc.kind==="direct"?"json_build_object('id',o.id::text,'label',o.label,'occurred',o.occurred)":"json_build_object('id',r.id::text,'label',r.label,'observation',CASE WHEN o.id IS NULL THEN NULL ELSE json_build_object('id',o.id::text,'label',o.label,'occurred',o.occurred) END)";
   const idCol=sc.kind==="direct"?"o.id":"r.id";
   const expected=JSON.parse(f.sql("SET TIME ZONE 'UTC'; SELECT json_agg("+row+" ORDER BY o.occurred "+order+","+idCol+" ASC) FROM "+source).split("\n").at(-1));
   const query={read:sc.resource,select:sc.select,sort:[{field:sc.field,dir},{field:"id",dir:"asc"}],limit:20};
   const full=await client.read(query);assert.deepEqual(full.rows.map(x=>canon(x,sc.kind)),expected);
   assert.deepEqual(py([{helper:sc.helper,query}]),[{ok:true,rows:expected}]);
   const timeOf=r=>sc.kind==="direct"?r.occurred:r.observation?.occurred??null;
   const cases=full.rows.slice(0,-1).map((r,index)=>({query:{...query,limit:1,after:{[sc.field]:timeOf(r),id:r.id}},expected:expected.slice(index+1,index+2),boundary:timeOf(r)}));
   const pyResults=py(cases.map(c=>({helper:sc.helper,query:c.query})));
   for(let i=0;i<cases.length;i++){
    const c=cases[i],extended=typeof c.boundary==="string"&&(c.boundary.startsWith("10000-")||c.boundary.endsWith(" BC"));
    const rawResult=await raw(c.query,sc.kind),tsResult=await ts(c.query,sc.kind);
    const wanted=extended?{ok:false,code:"WIRE.BAD_VALUE"}:{ok:true,rows:c.expected};
    assert.deepEqual(rawResult,wanted,JSON.stringify({scenario:sc.kind,dir,boundary:c.boundary}));
    assert.deepEqual(tsResult,wanted);assert.deepEqual(pyResults[i],wanted);
    states.push({kind:sc.kind,dir,boundary:c.boundary,raw:rawResult.ok?"PASS":rawResult.code,ts:tsResult.ok?"PASS":tsResult.code,python:pyResults[i].ok?"PASS":pyResults[i].code,expectedNext:c.expected[0].id});
   }
  }
  const future="10000-01-01T01:30:00.654321+00:00",past="0001-12-31T22:30:00.123456+00:00 BC";
  assert.ok(states.some(s=>s.boundary===future));assert.ok(states.some(s=>s.boundary===past));
  for(const [i,value] of [future,past].entries()){
   const attempt=await rawApply("invalid",value,"invalid-"+i);assert.equal(attempt.ok,false,JSON.stringify(attempt));assert.equal(attempt.code,"WIRE.BAD_VALUE");
   const q={read:"Observation",select:["id"],filter:[{field:"occurred",op:"eq",value}]};
   assert.deepEqual(await raw(q,"direct"),{ok:false,code:"WIRE.BAD_VALUE"});
  }
  assert.equal(f.sql("SELECT count(*) FROM ${S}.observation"),"7");assert.equal(f.sql("SELECT count(*) FROM ${S}.aip_idem"),"7");
  console.log(JSON.stringify({wire,states,onlyCursorEchoGap:true,createAndFilterStillStrict:true}));
 }finally{await f.stop();}
});
