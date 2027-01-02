// Reuse the unchanged neutral artifact projection model. Every case starts
// with explicit pointers; no historical application rows or oracle are imported.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {readFileSync} from "node:fs";
import {cleanupTemp,startFixture} from "../test-support/service-fixture.mjs";
import {sdkEntry,tsClient} from "./final-support.mjs";
const definition=readFileSync(new URL("./fixtures/ordinary-artifact-projection/app.aip",import.meta.url),"utf8");
// Different UTC timestamps deliberately conflict with the registration order.
const at=d=>"2026-08-"+String(d).padStart(2,"0")+"T13:25:00Z";
const cases=[
 // Nonpointer target: do not recompute a stored pointer or timestamp.
 {key:"nonpointer",channel:1,edition:11,target:112,head:113,preview:113,fallbackHead:113,fallbackPreview:113},
 // Target is edition preview only; channel already points to another edition.
 {key:"edition-only",channel:2,edition:21,target:212,head:223,preview:212,fallbackHead:223,fallbackPreview:211},
 // Both pre-state pointers match target. Higher receipt order beats newer time.
 {key:"both",channel:3,edition:31,target:313,head:313,preview:313,fallbackHead:322,fallbackPreview:312},
 // No available replacement; other edition not released and own sibling held.
 {key:"empty-eligible",channel:4,edition:41,target:412,head:412,preview:412,fallbackHead:null,fallbackPreview:null},
 // Another released edition's available record is eligible, unreleased newer
 // record is not. Target edition fallback determined independently.
 {key:"release-boundary",channel:5,edition:51,target:512,head:512,preview:512,fallbackHead:522,fallbackPreview:511}
];
const editions=[
 [11,1,"Feldspar imaging",true,113,at(21)],
 [21,2,"Pine pigment",true,212,at(20)],[22,2,"Oil pigment",true,223,at(19)],
 [31,3,"Glass index",true,313,at(18)],[32,3,"Ceramic index",true,322,at(17)],
 [41,4,"Paper spectra",true,412,at(16)],[42,4,"Pending vellum",false,421,at(15)],
 [51,5,"Copper tray",true,512,at(14)],[52,5,"Iron tray",true,522,at(13)],[53,5,"Pending alloy",false,531,at(12)]
];
// [scanId, editionId, scanner, receiptId, day, available]
const scans=[
 [111,11,11,81,26,true],[112,11,22,99,22,true],[113,11,11,105,11,true],
 [211,21,11,208,8,true],[212,21,22,260,6,true],[223,22,22,280,3,true],
 [311,31,11,305,28,true],[312,31,22,350,5,true],[313,31,11,390,2,true],[321,32,11,358,29,true],[322,32,22,365,4,true],
 [411,41,11,401,27,false],[412,41,22,420,7,true],[421,42,11,490,30,true],
 [511,51,11,510,10,true],[512,51,22,590,9,true],[522,52,11,585,1,true],[531,53,22,999,31,true]
];
const scanOf=n=>scans.find(r=>r[0]===n);
const editionOf=n=>editions.find(r=>r[0]===n);
function projection(n){
 if(n===null)return [null,null,null,null,null];
 const [id,e,who,,day]=scanOf(n);return [id,who,who===11?"Moss scanner":"Amber scanner",editionOf(e)[2],at(day)];
}
const seed=[
 "INSERT INTO ${S}.registrar(id,name,steward) VALUES(1,'archive viewer',false),(2,'conservation steward',true)",
 "INSERT INTO ${S}.recorder(id,label) VALUES(11,'Moss scanner'),(22,'Amber scanner')",
 "INSERT INTO ${S}.channel(id,name) VALUES "+cases.map(c=>"("+c.channel+",'"+c.key+"')").join(","),
 "INSERT INTO ${S}.edition(id,channel_id,title,released,issue_time) VALUES "+editions.map(([id,ch,title,released,,time])=>"("+id+","+ch+",'"+title+"',"+released+",'"+time+"')").join(","),
 "INSERT INTO ${S}.scan_register(id,imported_at) VALUES "+scans.map(r=>"("+r[3]+",'2026-09-01T10:00:00Z')").join(","),
 "INSERT INTO ${S}.scan(id,edition_id,recorder_id,ordinal_id,captured,label,available) VALUES "+scans.map(([id,e,who,ordinal,day,available])=>"("+id+","+e+","+who+","+ordinal+",'"+at(day)+"','plate-"+id+"',"+available+")").join(","),
 ...editions.map(([id,,,,preview])=>"UPDATE ${S}.edition SET preview_id="+preview+" WHERE id="+id),
 ...cases.map(c=>{const [id,who,credit,title,time]=projection(c.head);return "UPDATE ${S}.channel SET head_id="+id+",source_id="+who+",credit='"+credit+"',headline='"+title+"',captured='"+time+"' WHERE id="+c.channel})
].join(";")+";";
const snapshot=sql=>JSON.parse(sql("SELECT jsonb_build_object('channels',(SELECT jsonb_agg(to_jsonb(c) ORDER BY id) FROM ${S}.channel c),'editions',(SELECT jsonb_agg(to_jsonb(e) ORDER BY id) FROM ${S}.edition e),'scans',(SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM ${S}.scan s),'registers',(SELECT jsonb_agg(to_jsonb(r) ORDER BY id) FROM ${S}.scan_register r),'recorders',(SELECT jsonb_agg(to_jsonb(r) ORDER BY id) FROM ${S}.recorder r),'actors',(SELECT jsonb_agg(to_jsonb(a) ORDER BY id) FROM ${S}.registrar a))"));
const time=x=>x===null?null:new Date(x).toISOString();
const rowProjection=r=>[r.head_id,r.source_id,r.credit,r.headline,time(r.captured)];
const expectedProjection=n=>{const r=projection(n);return [...r.slice(0,4),time(r[4])];};
after(cleanupTemp);
for(const wire of ["decimal","safe"])for(const action of ["hold","destroy"])test("ordinary conditional pointer matrix "+wire+" "+action,{timeout:180000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{viewer:1,steward:2},sdkImport:sdkEntry});
 try{
  const id=n=>n===null?null:wire==="safe"?n:String(n);
  const viewer=await tsClient(f,"viewer"),steward=await tsClient(f,"steward");
  const request=n=>({atomic:[{apply:"Scan."+action,target:{ids:[id(n)]}}]});
  const original=snapshot(f.sql);
  const denied=await viewer.bundle(request(cases[0].target),{key:"matrix-denied"});
  assert.equal(denied.ok,false);assert.equal(denied.code,"WIRE.FORBIDDEN");assert.deepEqual(snapshot(f.sql),original);
  const absent=await steward.bundle(request(9999),{key:"matrix-absent"});
  assert.equal(absent.ok,false);assert.deepEqual(snapshot(f.sql),original);
  for(const c of cases){
   const before=snapshot(f.sql);
   const oldChannel=before.channels.find(r=>r.id===c.channel);
   const oldEdition=before.editions.find(r=>r.id===c.edition);
   assert.equal(oldChannel.head_id,c.head);assert.equal(oldEdition.preview_id,c.preview);
   assert.deepEqual(rowProjection(oldChannel),expectedProjection(c.head),c.key+" pre-state projection");
   const key="matrix-"+c.key, receipt=await steward.bundle(request(c.target),{key});
   assert.equal(receipt.ok,true,JSON.stringify(receipt));
   const now=snapshot(f.sql),channel=now.channels.find(r=>r.id===c.channel),edition=now.editions.find(r=>r.id===c.edition);
   const expected=expectedProjection(c.fallbackHead);
   assert.deepEqual(rowProjection(channel),expected,c.key+" exact five-field projection");
   if(c.head!==c.target)assert.deepEqual(channel,oldChannel,c.key+" untouched channel");
   if(c.key==="both")for(const field of ["head_id","source_id","credit","headline","captured"])assert.notEqual(channel[field],oldChannel[field],field+" must change");
   const expectedTime=c.preview===c.target&&action==="destroy"?(c.fallbackPreview===null?null:at(scanOf(c.fallbackPreview)[4])):editionOf(c.edition)[5];
   assert.deepEqual([edition.preview_id,time(edition.issue_time)],[c.fallbackPreview,time(expectedTime)],c.key+" independent pointer/time rule");
   if(c.preview!==c.target)assert.deepEqual(edition,oldEdition);
   assert.deepEqual(now.editions.filter(r=>r.id!==c.edition),before.editions.filter(r=>r.id!==c.edition),"other editions unchanged");
   assert.deepEqual(now.channels.filter(r=>r.id!==c.channel),before.channels.filter(r=>r.id!==c.channel),"other channels unchanged");
   assert.deepEqual(now.scans.filter(r=>r.id!==c.target),before.scans.filter(r=>r.id!==c.target),"other scans unchanged");
   for(const field of ["registers","recorders","actors"])assert.deepEqual(now[field],before[field],field+" unchanged");
   if(action==="hold")assert.deepEqual(now.scans.find(r=>r.id===c.target),{...before.scans.find(r=>r.id===c.target),available:false});
   else assert.equal(now.scans.some(r=>r.id===c.target),false);
   const reader=await tsClient(f,"viewer");
   const [sdkChannel]=(await reader.read({read:"Channel",select:["id","head","source","credit","headline","captured"]})).rows.filter(r=>r.id===id(c.channel));
   assert.deepEqual([sdkChannel.head,sdkChannel.source,sdkChannel.credit,sdkChannel.headline,time(sdkChannel.captured)],[id(expected[0]),id(expected[1]),...expected.slice(2)]);
   const [sdkEdition]=(await reader.read({read:"Edition",select:["id","preview","issueTime"]})).rows.filter(r=>r.id===id(c.edition));
   assert.deepEqual([sdkEdition.preview,time(sdkEdition.issueTime)],[id(c.fallbackPreview),time(expectedTime)]);
   const replay=await steward.bundle(request(c.target),{key});
   assert.equal(replay.ok,true);assert.equal(replay.replayed,true);assert.deepEqual(snapshot(f.sql),now,c.key+" replay");
  }
  console.log(JSON.stringify({wire,action,cases:cases.map(c=>c.key),denied:denied.code,absent:absent.code,fullProjection:true}));
 }finally{await f.stop()}
});
