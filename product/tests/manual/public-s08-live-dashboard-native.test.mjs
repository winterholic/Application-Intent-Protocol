// Public S08 live native slice. Never claims the required materialized or IANA dashboard.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../../test-support/service-fixture.mjs";
import {pythonRun,tsClient,sdkEntry} from "../final-support.mjs";
const phases=["initial","change1","change2"];
const example=new URL("../../examples/public-s08-live-dashboard/",import.meta.url);
const seed="INSERT INTO ${S}.weight_collector(id) VALUES (1),(2);";
after(cleanupTemp);
for(const [phaseIndex,phase] of phases.entries())for(const wire of ["decimal","safe"])test("public S08 live dashboard slice "+phase+" "+wire,{timeout:120000},async()=>{
 const definition=readFileSync(new URL(phase+"/app.aip",example),"utf8");
 const request=await import(new URL(phase+"/request.mjs",example).href);
 const f=await startFixture({definition,wire,seed,actors:{collector:1,other:2},sdkImport:sdkEntry});
 try{
  const a=await tsClient(f,"collector"),b=await tsClient(f,"other");
  const snap=()=>JSON.parse(f.sql("SELECT json_build_object('entries',(SELECT coalesce(json_agg(json_build_array(id::text,code,owner_id::text,station,grams) ORDER BY id),'[]') FROM ${S}.weight_entry)"+(phaseIndex>1?",'corrections',(SELECT coalesce(json_agg(json_build_array(id::text,entry_id::text,correction_no,direction,magnitude) ORDER BY id),'[]') FROM ${S}.weight_correction)":"")+")"));
  const oracle=where=>JSON.parse(f.sql("SELECT coalesce(json_agg(json_build_object('group0',station,'count',n,'sum',total) ORDER BY station),'[]') FROM (SELECT station,count(*) n,sum(grams)::numeric(38,0)::text total FROM ${S}.weight_entry "+where+" GROUP BY station) grouped"));
  const chart=async(options,where,expected)=>{
   const fresh=await tsClient(f,"collector");const result=(await fresh.report("WeightEntry",options)).rows;
   assert.deepEqual(result,expected);assert.deepEqual(result,oracle(where));
   const py=pythonRun(f,`
opts=json.loads(os.environ["OPTIONS"])
print(json.dumps(binding.report_weight_entry(client,**opts)))
`,{token:"collector",env:{OPTIONS:JSON.stringify(options)}});
   assert.deepEqual(py,result);
  };
  const ingest=async(client,code,station,time,grams,key)=>{
   const receipt=await client.bundle(request.ingest(code,station,time,grams),{key});
   assert.equal(receipt.ok,true,JSON.stringify(receipt));assert.equal(receipt.created.length,1);assert.equal(receipt.created[0].resource,"WeightEntry");
   assert.equal(typeof receipt.created[0].id,wire==="safe"?"number":"string");return receipt.created[0].id;
  };
  const reject=async(who,body,key,code,appCode)=>{
   const before=snap();const r=(await f.post("/apply",{request:body,key},{token:who})).body;
   assert.equal(r.ok,false,JSON.stringify(r));if(code)assert.equal(r.code,code,JSON.stringify(r));
   if(appCode)assert.equal(r.appCode,appCode,JSON.stringify(r));
   assert.deepEqual(snap(),before,"every refused write is side-effect-free");
  };
  const group=(station,count,sum)=>({group0:station,count,sum:String(sum)});
  const live=request.dashboard();
  await chart(live,"",[]);
  const first=await ingest(a,"weigh-one","alpine","2026-03-07T23:59:59Z",125,"first");
  assert.equal(await ingest(a,"weigh-one","alpine","2026-03-07T23:59:59Z",125,"first"),first);
  // An actual native report is live, not a materialized snapshot. Keep this
  // deliberately failing-to-meet-the-pilot semantic visible in the evidence.
  await chart(live,"",[group("alpine",1,125)]);
  const second=await ingest(a,"weigh-two","alpine","2026-03-08T00:00:00Z",275,"second");
  const third=await ingest(b,"weigh-three","delta","2026-03-08T12:00:00Z",40,"third");
  const last=await ingest(b,"weigh-four","delta","2026-03-09T00:00:00Z",60,"last");
  await chart(live,"",[group("alpine",2,400),group("delta",2,100)]);
  assert.deepEqual(snap().entries.map(r=>[r[0],r[2]]),[[String(first),"1"],[String(second),"1"],[String(third),"2"],[String(last),"2"]]);
  await reject("collector",request.ingest("weigh-one","alpine","2026-03-07T23:59:59Z",1),"unique-code");
  await reject("collector",request.ingest("zero","alpine","2026-03-08T00:00:00Z",0),"zero-weight");
  const from="2026-03-08T00:00:00Z",until="2026-03-09T00:00:00Z";
  const rangeSql="WHERE occurred >= '2026-03-08T00:00:00Z' AND occurred < '2026-03-09T00:00:00Z'";
  if(phaseIndex===0){
   const r=await f.post("/read",{query:{read:"WeightEntry",report:true,filter:[{field:"occurred",op:"gte",value:from}]}},{token:"collector"});
   assert.equal(r.body.ok,false,JSON.stringify(r.body));
  }else{
   await chart(request.utcRange(from,until),rangeSql,[group("alpine",1,275),group("delta",1,40)]);
   await chart(request.utcRange("2026-03-10T00:00:00Z","2026-03-11T00:00:00Z"),"WHERE occurred >= '2026-03-10T00:00:00Z' AND occurred < '2026-03-11T00:00:00Z'",[]);
  }
  if(phaseIndex<2){
   await reject("collector",{apply:"WeightEntry.addWeight",target:{ids:[first]},input:{correctionNo:1,magnitude:1}},"undeclared-correction");
  }else{
   const apply=async(client,body,key)=>{
    const r=await client.apply(body,{key});assert.equal(r.ok,true,JSON.stringify(r));assert.deepEqual(r.changed,body.target.ids);return r;
   };
   await reject("other",request.removeWeight(first,11,1),"not-owner","WIRE.FORBIDDEN");
   // Existing arithmetic transition input contract accepts only positive magnitude.
   await reject("collector",request.removeWeight(first,12,0),"zero-magnitude","WIRE.BAD_VALUE");
   await reject("collector",request.addWeight(first,13,-1),"negative-magnitude","WIRE.BAD_VALUE");
   await reject("collector",request.removeWeight(first,14,126),"underflow","WIRE.RULE_REFUSED","WEIGHT_RANGE");
   await apply(a,request.removeWeight(first,21,125),"correct-first");const settled=snap();
   await apply(a,request.removeWeight(first,21,125),"correct-first");
   assert.deepEqual(snap(),settled,"same key replay retains one correction and original entry");
   await reject("collector",request.addWeight(second,21,10),"duplicate-adjustment-number");
   await apply(a,request.addWeight(second,22,25),"correct-second");
   await reject("collector",request.addWeight(first,23,1000001),"out-of-range-input","WIRE.BAD_VALUE");
   await reject("collector",request.addWeight(second,24,1000000),"out-of-range-result");
   const after=snap();
   assert.deepEqual(after.entries.map(r=>[r[0],r[4]]),[[String(first),0],[String(second),300],[String(third),40],[String(last),60]]);
   assert.deepEqual(after.corrections.map(r=>r.slice(1)),[[String(first),21,"REMOVE",125],[String(second),22,"ADD",25]]);
   await chart(live,"",[group("alpine",2,300),group("delta",2,100)]);
   await chart(request.utcRange(from,until),rangeSql,[group("alpine",1,300),group("delta",1,40)]);
   const corrections={read:"WeightCorrection",select:["id","entry","correctionNo","direction","magnitude"],filter:[{field:"entry",op:"eq",value:first}],sort:[{field:"id",dir:"asc"}]};
   const owner=(await (await tsClient(f,"collector")).read(corrections)).rows;
   assert.deepEqual(owner.map(x=>[String(x.id),String(x.entry),x.correctionNo,x.direction,x.magnitude]),[after.corrections[0]]);
   assert.deepEqual((await (await tsClient(f,"other")).read(corrections)).rows,[]);
   const py=pythonRun(f,`
print(json.dumps(binding.read_weight_correction(client,json.loads(os.environ["QUERY"]))))
`,{token:"collector",env:{QUERY:JSON.stringify(corrections)}});
   assert.deepEqual(py,owner);
   const competing=[[31,"parallel-a"],[32,"parallel-b"]];
   const submit=async([code,key])=>(await f.post("/apply",{request:request.removeWeight(second,code,200),key},{token:"collector"})).body;
   const replies=await Promise.all(competing.map(submit));
   assert.equal(replies.filter(r=>r.ok===true).length,1,JSON.stringify(replies));
   const losing=replies.findIndex(r=>!r.ok);let refused=replies[losing];
   if(refused.code==="WIRE.CONFLICT")refused=await submit(competing[losing]);
   assert.equal(refused.ok,false);assert.equal(refused.code,"WIRE.RULE_REFUSED");assert.equal(refused.appCode,"WEIGHT_RANGE");
   const final=snap();assert.equal(final.entries[1][4],100);
   assert.deepEqual(final.entries.slice(0,1).concat(final.entries.slice(2)),after.entries.slice(0,1).concat(after.entries.slice(2)));
   assert.deepEqual(final.corrections.slice(0,2),after.corrections);
   assert.equal(final.corrections.length,3);
   assert.deepEqual(final.corrections[2].slice(1),[String(second),competing[1-losing][0],"REMOVE",200]);
   await chart(live,"",[group("alpine",2,100),group("delta",2,100)]);
   await f.restart();
   assert.deepEqual(snap(),final);
   await chart(live,"",[group("alpine",2,100),group("delta",2,100)]);
  }
  console.log(JSON.stringify({phase,wire,liveReport:true,materializedSnapshot:"UNSUPPORTED_NOT_CLAIMED",namedTimezone:"UNSUPPORTED_NOT_CLAIMED",onReadCutoff:"UNSUPPORTED_NOT_CLAIMED",illustrationOnly:true}));
 }finally{await f.stop();}
});
