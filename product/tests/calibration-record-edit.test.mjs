import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync, mkdirSync, writeFileSync, copyFileSync } from "node:fs";
import { spawnSync } from "node:child_process";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { setTimeout as delay } from "node:timers/promises";
import { startFixture, cleanupTemp, root, run, tsc, binary } from "../test-support/service-fixture.mjs";

test("calibration records preserve typed partial edits and downstream consistency", {timeout:180000}, async (t)=>{
  const definition=readFileSync(join(root,"product/tests/fixtures/calibration-records/records.aip"),"utf8");
  const fixture=await startFixture({
    definition,actors:{inspector:1,peer:2},
    seed: `
INSERT INTO \${S}.technician(id) VALUES (1),(2);
INSERT INTO \${S}.instrument(id,serial,laboratory) VALUES (7,'G-102','Calibration lab'),(8,'M-204','Field lab');
INSERT INTO \${S}.inspection(id,owner_id,instrument_id,label,remarks,version,flagged,archived)
VALUES (11,1,7,'First reading','baseline',0,false,false),(22,2,8,'Second reading','peer record',0,false,false);
`,
  });
  t.after(async()=>{await fixture.stop();cleanupTemp();});
  const consumer=join(fixture.dir,"consumer"),sdk=join(fixture.dir,"sdk");
  mkdirSync(consumer);
  writeFileSync(join(consumer,"package.json"),'{"private":true,"type":"module"}');
  run(process.execPath,["product/tools/build-sdk.mjs","--out",sdk]);
  const packed=JSON.parse(run("npm",["pack","--offline","--json"],{cwd:sdk}))[0].filename;
  run("npm",["install","--offline","--ignore-scripts","--no-audit","--no-fund",join(sdk,packed)],{cwd:consumer});
  const binding=join(consumer,"binding.ts");
  copyFileSync(join(fixture.dir,"binding.ts"),binding);
  // The two official generators advertise the very same deployed contract.
  const pins=["ts","python"].map(lang=>{
    const out=join(fixture.dir,`pinned.${lang==="ts"?"ts":"py"}`);
    return JSON.parse(run(binary,["service","gen",fixture.appPath,"--lang",lang,"--out",out])).fingerprint;
  });
  assert.deepEqual(pins,[fixture.fingerprint,fixture.fingerprint]);
  assert.match(fixture.fingerprint,/^[a-f0-9]{64}$/);
  const typeSource=`
import {connect} from '@aip/sdk';
import {contract} from './binding.ts';
const c=connect('http://localhost:1',null,contract);
c.apply({apply:'Inspection.revise',target:{ids:['11']},values:{label:'Adjusted'},expect:{version:0}});
// @ts-expect-error label is nullable text, not a number
c.apply({apply:'Inspection.revise',target:{ids:['11']},values:{label:42},expect:{version:0}});
// @ts-expect-error expected version is required
c.apply({apply:'Inspection.revise',target:{ids:['11']},values:{remarks:null}});
// @ts-expect-error instrument reference is outside the patch
c.apply({apply:'Inspection.revise',target:{ids:['11']},values:{instrument:'8'},expect:{version:0}});
// @ts-expect-error owner is not part of the revision request contract
c.apply({apply:'Inspection.revise',target:{ids:['11']},values:{owner:'1'},expect:{version:0}});
// @ts-expect-error flag transition is not a general patch
c.apply({apply:'Inspection.flag',target:{ids:['11']},values:{label:'x'}});
`;
  writeFileSync(join(consumer,"types.ts"),typeSource);
  const compiler=process.env.AIP_TSC ?? tsc;
  const flags=["--strict","--noEmit","--module","nodenext","--moduleResolution","nodenext","--target","esnext","--allowImportingTsExtensions","--skipLibCheck"];
  run(compiler,[...flags,"types.ts"],{cwd:consumer});
  writeFileSync(join(consumer,"negative.ts"),typeSource.replaceAll("@ts-expect-error","negative control"));
  assert.notEqual(spawnSync(compiler,[...flags,"negative.ts"],{cwd:consumer}).status,0);

  const {connect,WriteUnsettled}=await import(pathToFileURL(join(consumer,"node_modules/@aip/sdk/product/sdk/index.js")).href);
  const {contract}=await import(pathToFileURL(binding).href);
  const client=connect(fixture.base,fixture.tokens.inspector,contract);
  const recordId="11";
  const input={apply:"Inspection.revise",target:{ids:[recordId]},values:{label:"교정 1차",remarks:"온도 23°C · 안정"},expect:{version:0}};
  assert.equal((await client.apply(input,{key:"inspection-1"})).ok,true);
  const again=await client.apply(input,{key:"inspection-1"});
  assert.equal(again.ok,true);
  assert.equal(again.replayed,true);
  assert.equal((await client.apply({apply:"Inspection.revise",target:{ids:[recordId]},values:{label:"점검 완료 ✓"},expect:{version:1}},{key:"inspection-2"})).ok,true);
  const read={read:"Inspection",select:["id","label","remarks","version"]};
  let current=(await client.read(read)).rows.find(row=>row.id===recordId);
  assert.equal(current.label,"점검 완료 ✓");
  assert.equal(current.remarks,"온도 23°C · 안정");
  assert.equal(current.version,2);
  const stale=await client.apply(input,{key:"stale-version"});
  assert.equal(stale.ok,false);
  assert.equal(stale.code,"WIRE.CONFLICT");
  assert.equal(stale.retry,"later");
  const other=await client.apply({...input,target:{ids:["22"]}},{key:"peer-record"});
  assert.equal(other.ok,false);
  assert.equal(other.code,"WIRE.MISSING_TARGET");

  let loseResponse=true;
  const transient=connect(fixture.base,fixture.tokens.inspector,contract,async(url,options)=>{
    const response=await fetch(url,options);
    if(loseResponse && String(url).endsWith("/apply")) {await response.arrayBuffer();throw new Error("fixture response lost");}
    return response;
  });
  await assert.rejects(()=>transient.apply({apply:"Inspection.revise",target:{ids:[recordId]},values:{remarks:null},expect:{version:2}},{key:"inspection-lost",retries:0}),WriteUnsettled);
  loseResponse=false;
  const recovered=await transient.retryPending();
  assert.equal(recovered.length,1);
  assert.equal(recovered[0].ok,true);
  const persisted=(await connect(fixture.base,fixture.tokens.inspector,contract).read(read)).rows.find(row=>row.id===recordId);
  assert.equal(persisted.label,"점검 완료 ✓");
  assert.equal(persisted.remarks,null);
  assert.equal(persisted.version,3);
  assert.equal(fixture.sql("SELECT version||'|'||(remarks IS NULL)::text FROM ${S}.inspection WHERE id=11"),"3|true");
  const mismatch=await client.apply({...input,values:{label:"Different payload"}},{key:"inspection-1"});
  assert.equal(mismatch.ok,false);
  assert.equal(mismatch.code,"WIRE.IDEMPOTENCY_MISMATCH");
  const obsolete=connect(fixture.base,fixture.tokens.inspector,{...contract,fingerprint:"0".repeat(64)});
  const invalidContract=await obsolete.apply(input,{key:"outdated-binding"});
  assert.equal(invalidContract.ok,false);
  assert.equal(invalidContract.code,"WIRE.CONTRACT_MISMATCH");

  // Use a generated Python client in its process with the same contract.
  const script=join(fixture.dir,"consume.py");
  writeFileSync(script,`
import sys
from aip_sdk import connect
from binding import apply_inspection_revise, CONTRACT_FINGERPRINT
c=connect(sys.argv[1],sys.stdin.read(),CONTRACT_FINGERPRINT)
result=apply_inspection_revise(c,{"ids":["11"]},{"label":"교정 결과 (Python)","remarks":"Δp 0.03 — 기준 범위"},{"version":3},key="inspection-python")
assert result["ok"]
row=next(r for r in c.read({"read":"Inspection","select":["id","label","remarks","version"]}) if r["id"]=="11")
assert row["label"]=="교정 결과 (Python)"
assert row["remarks"]=="Δp 0.03 — 기준 범위"
assert row["version"]==4
`);
  const python=spawnSync("python3",[script,fixture.base],{cwd:fixture.dir,env:{...process.env,PYTHONPATH:join(root,"product/python")},input:fixture.tokens.inspector,encoding:"utf8",timeout:30000});
  assert.equal(python.status,0,python.stderr);
  assert.equal(fixture.sql("SELECT version||'|'||instrument_id FROM ${S}.inspection WHERE id=11"),"4|7");
  assert.equal(fixture.sql("SELECT label||'|'||remarks FROM ${S}.inspection WHERE id=11"),"교정 결과 (Python)|Δp 0.03 — 기준 범위");
  assert.equal(fixture.sql("SELECT count(*) FROM ${S}.aip_outbox"),"4");
  assert.equal(fixture.sql("SELECT version||'|'||label FROM ${S}.inspection WHERE id=22"),"0|Second reading");

  // Two independently connected SDK instances see their own write immediately
  // and eventually re-read externally committed data through the cache TTL.
  fixture.sql("INSERT INTO ${S}.inspection(id,owner_id,instrument_id,label,version,flagged,archived) VALUES(33,1,7,'cache baseline',0,false,false)");
  const readCalls=new Map();
  const instrumented=name=>connect(fixture.base,fixture.tokens.inspector,contract,(url,options)=>{
    if(String(url).endsWith("/read")) readCalls.set(name,(readCalls.get(name)??0)+1);
    return fetch(url,options);
  });
  const a=instrumented("a"),b=instrumented("b");
  const cachedQuery={read:"Inspection",select:["id","label","version"]};
  const onCacheRow=reply=>reply.rows.find(row=>row.id==="33");
  assert.equal(onCacheRow(await a.read(cachedQuery)).label,"cache baseline");
  assert.equal(onCacheRow(await b.read(cachedQuery)).label,"cache baseline");
  assert.deepEqual([...readCalls],[["a",1],["b",1]]);
  assert.equal((await b.apply({apply:"Inspection.revise",target:{ids:["33"]},values:{label:"client revised"},expect:{version:0}},{key:"cache-write"})).ok,true);
  const aRead=await a.read(cachedQuery);
  assert.equal(onCacheRow(aRead).label,aRead.cached?"cache baseline":"client revised");
  assert.equal(readCalls.get("a"),aRead.cached?1:2);
  const own=await b.read(cachedQuery);
  assert.equal(own.cached,false);
  assert.equal(onCacheRow(own).label,"client revised");
  assert.equal(readCalls.get("b"),2,"the writing client invalidates its cached query");
  fixture.sql("UPDATE ${S}.inspection SET label='external measurement',version=2 WHERE id=33");
  const external=await b.read(cachedQuery);
  assert.equal(onCacheRow(external).label,external.cached?"client revised":"external measurement");
  assert.equal(readCalls.get("b"),external.cached?2:3);
  const fresh=instrumented("fresh");
  const direct=await fresh.read(cachedQuery);
  assert.equal(direct.cached,false);
  assert.equal(onCacheRow(direct).label,"external measurement");
  assert.equal(onCacheRow(direct).version,2);
  assert.equal(readCalls.get("fresh"),1);
  const countsBeforeExpiry=new Map(readCalls);
  const started=performance.now();
  await delay(1100);
  assert.ok(performance.now()-started>=1000);
  for(const [name,instance] of [["a",a],["b",b]]){
    const expired=await instance.read(cachedQuery);
    assert.equal(expired.cached,false);
    assert.equal(onCacheRow(expired).label,"external measurement");
    assert.equal(onCacheRow(expired).version,2);
    assert.equal(readCalls.get(name),countsBeforeExpiry.get(name)+1);
  }
  assert.equal(readCalls.get("fresh"),1);

  const changed=join(fixture.dir,"changed.aip");
  writeFileSync(changed,definition.replace("patch label, remarks","patch label"));
  const plan=JSON.parse(run(binary,["service","migrate",changed,"--config",fixture.configPath]));
  assert.equal(plan.requiresReview,true);
  const generated=JSON.parse(run(binary,["service","gen",changed,"--out",join(fixture.dir,"changed.binding.ts")]));
  assert.notEqual(generated.fingerprint,fixture.fingerprint);
});
