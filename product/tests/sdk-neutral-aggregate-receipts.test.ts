import assert from "node:assert/strict";
import {test} from "node:test";
import {connect} from "../sdk/index.ts";
import {connectTyped} from "../sdk/transport/typed.ts";

// Independent measurement console. Mock receipts below are protocol inputs,
// not a source application, generated schema or live authority claim.
const fp="4".repeat(64);
const Count="Intake.total",Window="Intake.byWindow",Mass="Calibration.totalMass",EmptySum="Calibration.net";
const readDescriptors={Intake:{root:true,maxRows:10,fields:{id:{type:"Id",nullable:false}},traverse:{}}};
const amount=(ty="Decimal<20,2>")=>({[Mass]:{type:ty,nullable:false}});
const full=(decimals=amount())=>({fingerprint:fp,idWire:"legacy",decimalAggregateDescriptors:decimals,readDescriptors});
type Packet={rows:unknown[],deps?:string[],maxAgeMs?:number,requestId?:string,retry?:string,headerId?:string};
type Query=Record<string,unknown>;
function scripted(packets:Packet[],rejectEmpty?:string){
 const sent:Query[]=[];let at=0;
 const fetcher:typeof fetch=async(input,init)=>{
  const path=new URL(String(input)).pathname;
  if(path==="/session")return new Response(JSON.stringify({ok:true,principal:{actorId:null},remainingMs:null}),{headers:{"content-type":"application/json"}});
  assert.equal(path,"/read");
  const query=JSON.parse(String(init?.body)).query as Query;sent.push(query);
  if(rejectEmpty&&query.aggregate===rejectEmpty&&Object.hasOwn(query,"filter"))return new Response(JSON.stringify({ok:false,code:"WIRE.FILTER_NOT_ALLOWED"}),{headers:{"content-type":"application/json"}});
  assert.ok(at<packets.length,"unexpected read without planned packet");
  const {headerId,rows,deps=["Intake","Calibration"],maxAgeMs=60000,...metadata}=packets[at++];
  return new Response(JSON.stringify({ok:true,contractFingerprint:fp,rows,deps,maxAgeMs,...metadata}),{headers:{"content-type":"application/json",...(headerId?{"x-request-id":headerId}:{})}});
 };
 return {sent,reads:()=>at,fetcher};
}
const base="https://measurement.invalid";
const open=(s:ReturnType<typeof scripted>,b:unknown=full())=>connect(base,null,b as any,s.fetcher);
const compat=(s:ReturnType<typeof scripted>,d:unknown={fingerprint:fp})=>connectTyped(base,null,d as any,s.fetcher);
const aggregateQuery=(aggregate:string,input:Record<string,unknown>={},filter?:unknown[])=>({aggregate,input,...(filter===undefined?{}:{filter})});

test("neutral standalone scalar request preserves input, omitted filters and explicit empty",async()=>{
 const filter=[{field:"phase",op:"eq",value:"WAITING"}];
 const input={from:"2026-06-01T00:00:00Z",to:"2026-07-01T00:00:00Z"};
 const r=scripted([{rows:[37]},{rows:[6]},{rows:[null]}],Window);
 const client=open(r);
 assert.equal(await client.aggregate({aggregate:Count,filter}),37);
 assert.equal(await client.aggregate({aggregate:Window,input}),6);
 await assert.rejects(client.aggregate({aggregate:Window,input,filter:[]}),{code:"WIRE.FILTER_NOT_ALLOWED"});
 assert.equal(await client.aggregate({aggregate:EmptySum,input:{category:"unused"}}),null);
 assert.deepEqual(r.sent,[aggregateQuery(Count,{},filter),aggregateQuery(Window,input),aggregateQuery(Window,input,[]),aggregateQuery(EmptySum,{category:"unused"})]);
 assert.equal(Object.hasOwn(r.sent[1],"filter"),false);
 const invalid=scripted([]);
 const other=open(invalid);
 for(const name of ["total","Intake.","intake.total","Intake.total-count",""])await assert.rejects(other.aggregate({aggregate:name}),{code:"WIRE.BAD_VALUE"});
 assert.deepEqual(invalid.sent,[]);
});

test("neutral standalone scalar type and precision are distinct wire contracts",async t=>{
 for(const rows of [[],[2,3],["41"],[{number:1}],[2**53],[0.25],[true]])await t.test("integer shape "+JSON.stringify(rows),async()=>{
  const r=scripted([{rows}]);await assert.rejects(open(r).aggregate({aggregate:Count}),{code:"CLIENT.PROTOCOL_ERROR"});
 });
 const exact="9007199254740999.75",r=scripted([{rows:[exact]}]);
 const client=open(r);
 await assert.rejects(client.aggregate({aggregate:Mass}),{code:"WIRE.BAD_VALUE"});assert.equal(r.sent.length,0);
 assert.equal(await client.aggregateDecimal({aggregate:Mass}),exact);
 for(const rows of [[null],[7],["1.001"],["1000000000000000000.00"],["2e2"],["NaN"],[]]){
  const s=scripted([{rows}]);await assert.rejects(open(s).aggregateDecimal({aggregate:Mass}),{code:"CLIENT.PROTOCOL_ERROR"});
 }
 const missing=scripted([]);await assert.rejects(open(missing,full({})).aggregateDecimal({aggregate:Mass}),{code:"WIRE.NOT_EXPOSED"});assert.equal(missing.sent.length,0);
});

test("neutral typed aggregate refuses malformed data before storing, including compatibility mode",async t=>{
 const q={aggregate:Mass};
 const binding={fingerprint:fp,decimalAggregateDescriptors:amount("Decimal<6,2>")};
 const malformed:unknown[][]=[[],[null],[1],["10000.00"],["1.234"],["1.00","2.00"]];
 for(const [index,rows] of malformed.entries())await t.test("legacy declared Decimal shape "+index,async()=>{
  const r=scripted([{rows},{rows:["2.50"]}]);const client=compat(r,binding);
  await assert.rejects(client.aggregateDecimal(q),{code:"CLIENT.PROTOCOL_ERROR"});assert.equal(client.cache.size(),0);
  assert.equal(await client.aggregateDecimal(q),"2.50");assert.equal(await client.aggregateDecimal(q),"2.50");
  assert.equal(client.cache.size(),1);assert.deepEqual(r.sent,[aggregateQuery(Mass),aggregateQuery(Mass)]);
 });
 const normalBinding={...binding,idWire:"legacy"};
 assert.throws(()=>open(scripted([]),normalBinding),{code:"CLIENT.PROTOCOL_ERROR"});
 const r=scripted([{rows:["10000.00"]},{rows:["2.50"]}]);const normal=open(r,{...normalBinding,readDescriptors:{}});
 await assert.rejects(normal.aggregateDecimal(q),{code:"CLIENT.PROTOCOL_ERROR"});assert.equal(normal.cache.size(),0);
 assert.equal(await normal.aggregateDecimal(q),"2.50");assert.equal(await normal.aggregateDecimal(q),"2.50");assert.equal(r.reads(),2);
 const dynamic=scripted([{rows:["untyped observation"],maxAgeMs:0}]);
 const legacy=compat(dynamic,binding);
 assert.deepEqual((await legacy.read({aggregate:"Calibration.unlisted"} as any)).rows,["untyped observation"]);
 assert.equal(legacy.cache.size(),0);assert.equal(dynamic.reads(),1);
});

test("neutral legacy raw cache is reusable only when typed aggregate accepts it",async()=>{
 for(const first of [["untyped observation"],[19]]){
  const r=scripted([{rows:first},{rows:[19]}]);const client=compat(r);
  const query=aggregateQuery(Count);
  assert.deepEqual((await client.read(query as any)).rows,first);assert.equal(client.cache.size(),1);
  assert.equal(await client.aggregate({aggregate:Count}),19);assert.equal(await client.aggregate({aggregate:Count}),19);
  assert.equal(r.reads(),typeof first[0]==="number"?1:2);
 }
});

test("neutral rejected row/scalar receipts keep diagnostics and never expose payload or poison cache",async t=>{
 const secret="fixture-untrusted-row",id="trace-neutral-123";
 for(const rows of [[],[true],[4,5],[secret],[2**53],[0.75]])await t.test("legacy integer invalid "+JSON.stringify(rows),async()=>{
  const r=scripted([{rows,requestId:id,retry:"later"},{rows:[null]}]);const client=compat(r);
  await assert.rejects(client.aggregate({aggregate:Count}),(e:any)=>e.code==="CLIENT.PROTOCOL_ERROR"&&e.requestId===id&&e.retry==="later"&&!e.message.includes(secret));
  assert.equal(client.cache.size(),0);assert.equal(await client.aggregate({aggregate:Count}),null);assert.equal(await client.aggregate({aggregate:Count}),null);assert.equal(r.reads(),2);
 });
 const plans=[
  {name:"typed row",invalid:[{id:secret}],good:[{id:19}],invoke:(c:ReturnType<typeof open>)=>c.read({read:"Intake",select:["id"]} as any),value:(x:any)=>x.rows,expected:[{id:19}]},
  {name:"integer scalar",invalid:[secret],good:[19],invoke:(c:ReturnType<typeof open>)=>c.aggregate({aggregate:Count}),value:(x:any)=>x,expected:19},
  {name:"decimal scalar",invalid:["10000.00"],good:["2.50"],invoke:(c:ReturnType<typeof open>)=>c.aggregateDecimal({aggregate:Mass}),value:(x:any)=>x,expected:"2.50"}
 ];
 const diagnostics:[
  string,string|undefined,string|undefined,string,string|undefined
 ][]=[
  ["trace-body-456","trace-header-456","trace-body-456","later","later"],
  ["bad","trace-header-456","trace-header-456","check-first","check-first"],
  ["bad",undefined,undefined,"invalid",undefined]
 ];
 for(const plan of plans)for(const [bodyId,headerId,expected,retry,expectedRetry] of diagnostics)await t.test(plan.name+" "+String(expected),async()=>{
  const r=scripted([{rows:plan.invalid,requestId:bodyId,headerId,retry},{rows:plan.good}],undefined),client=open(r,full(amount("Decimal<6,2>")));
  await assert.rejects(plan.invoke(client),(e:any)=>e.code==="CLIENT.PROTOCOL_ERROR"&&e.requestId===expected&&e.retry===expectedRetry&&!e.message.includes(secret));
  assert.equal(client.cache.size(),0);
  assert.deepEqual(plan.value(await plan.invoke(client)),plan.expected);
  assert.deepEqual(plan.value(await plan.invoke(client)),plan.expected);assert.equal(r.reads(),2);
 });
});
