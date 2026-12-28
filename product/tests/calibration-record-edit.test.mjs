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
  const input={apply:"Inspection.revise",target:{ids:[recordId]},values:{label:"Verified reading",remarks:"Gauge stable"},expect:{version:0}};
  assert.equal((await client.apply(input,{key:"inspection-1"})).ok,true);
  const again=await client.apply(input,{key:"inspection-1"});
  assert.equal(again.ok,true);
  assert.equal(again.replayed,true);
  assert.equal((await client.apply({apply:"Inspection.revise",target:{ids:[recordId]},values:{label:"Revised label"},expect:{version:1}},{key:"inspection-2"})).ok,true);
  const read={read:"Inspection",select:["id","label","remarks","version"]};
  let current=(await client.read(read)).rows.find(row=>row.id===recordId);
  assert.equal(current.label,"Revised label");
  assert.equal(current.remarks,"Gauge stable");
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
result=apply_inspection_revise(c,{"ids":["11"]},{"label":"Python inspected","remarks":"reference pressure OK"},{"version":3},key="inspection-python")
assert result["ok"]
row=next(r for r in c.read({"read":"Inspection","select":["id","label","remarks","version"]}) if r["id"]=="11")
assert row["label"]=="Python inspected"
assert row["remarks"]=="reference pressure OK"
assert row["version"]==4
`);
  const python=spawnSync("python3",[script,fixture.base],{cwd:fixture.dir,env:{...process.env,PYTHONPATH:join(root,"product/python")},input:fixture.tokens.inspector,encoding:"utf8",timeout:30000});
  assert.equal(python.status,0,python.stderr);
  assert.equal(fixture.sql("SELECT version||'|'||instrument_id FROM ${S}.inspection WHERE id=11"),"4|7");
  assert.equal(fixture.sql("SELECT count(*) FROM ${S}.aip_outbox"),"4");
  assert.equal(fixture.sql("SELECT version||'|'||label FROM ${S}.inspection WHERE id=22"),"0|Second reading");

  // Two independently connected SDK instances see their own write immediately
  // and eventually re-read externally committed data through the cache TTL.
  fixture.sql("INSERT INTO ${S}.inspection(id,owner_id,instrument_id,label,version,flagged,archived) VALUES(33,1,7,'cache baseline',0,false,false)");
  const a=connect(fixture.base,fixture.tokens.inspector,contract),b=connect(fixture.base,fixture.tokens.inspector,contract);
  const cachedQuery={read:"Inspection",select:["id","label","version"]};
  const onCacheRow=reply=>reply.rows.find(row=>row.id==="33");
  assert.equal(onCacheRow(await a.read(cachedQuery)).label,"cache baseline");
  assert.equal(onCacheRow(await b.read(cachedQuery)).label,"cache baseline");
  assert.equal((await b.apply({apply:"Inspection.revise",target:{ids:["33"]},values:{label:"client revised"},expect:{version:0}},{key:"cache-write"})).ok,true);
  const aRead=await a.read(cachedQuery);
  assert.equal(onCacheRow(aRead).label,aRead.cached?"cache baseline":"client revised");
  const own=await b.read(cachedQuery);
  assert.equal(own.cached,false);
  assert.equal(onCacheRow(own).label,"client revised");
  fixture.sql("UPDATE ${S}.inspection SET label='external measurement',version=2 WHERE id=33");
  const fresh=connect(fixture.base,fixture.tokens.inspector,contract);
  assert.equal(onCacheRow(await fresh.read(cachedQuery)).label,"external measurement");
  await delay(1100);
  for(const instance of [a,b]){
    const expired=await instance.read(cachedQuery);
    assert.equal(expired.cached,false);
    assert.equal(onCacheRow(expired).label,"external measurement");
    assert.equal(onCacheRow(expired).version,2);
  }

  const changed=join(fixture.dir,"changed.aip");
  writeFileSync(changed,definition.replace("patch label, remarks","patch label"));
  const plan=JSON.parse(run(binary,["service","migrate",changed,"--config",fixture.configPath]));
  assert.equal(plan.requiresReview,true);
  const generated=JSON.parse(run(binary,["service","gen",changed,"--out",join(fixture.dir,"changed.binding.ts")]));
  assert.notEqual(generated.fingerprint,fixture.fingerprint);
});
