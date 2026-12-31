// CLEAN-02 / DATA-04: independent lab ledger migration. Historical registration order
// must not be inferred from UUIDs or observation timestamps. Native allocation resumes
// only after this fixture explicitly installs its reviewed sparse numeric history.
import assert from "node:assert/strict";
import {readFileSync,writeFileSync} from "node:fs";
import {join} from "node:path";
import {after,test} from "node:test";
import {connect} from "../sdk/index.ts";
import {binary,cleanupTemp,root,run,startFixture} from "../test-support/service-fixture.mjs";

const folder=join(root,"product/tests/fixtures/ordinary-receipt-ledger");
const before=readFileSync(join(folder,"v1.aip"),"utf8");
const afterDefinition=readFileSync(join(folder,"v2.aip"),"utf8");
const tray="c21ac412-7381-43d5-bdce-0c0381e2ae51";
const samples=[
  "06e74f75-b7bc-4f51-8b8a-e3eb8036ed65",
  "e940ba1b-dd0f-46ee-a2bd-20c6c76e0ea5",
  "74b73535-d8bf-4a93-a35b-0517daef777d",
  "4089a3f1-683a-44c8-b23b-d18414ea3483",
  "9328f6a3-191d-4b9f-bfaa-c4b01cf34926",
];
const seed=[
  "INSERT INTO ${S}.technician(id,name) VALUES(4,'Survey technician')",
  "INSERT INTO ${S}.tray(id,title) VALUES('"+tray+"','Ceramic heat series')",
  "INSERT INTO ${S}.reading(id,tray_id,technician_id,label,observed_at,value) VALUES"+
    samples.map((id,i)=>"('"+id+"','"+tray+"',4,'reading "+(i+1)+"','2026-03-0"+[5,2,1,4,3][i]+"T10:00:00Z',"+(10+i)+".25)").join(",")
].join(";")+";";
const inventory=sql=>JSON.parse(sql("SELECT json_build_object('technicians',(SELECT json_agg(to_jsonb(t) ORDER BY id) FROM ${S}.technician t),'trays',(SELECT json_agg(json_build_array(id::text,title) ORDER BY id) FROM ${S}.tray),'readings',(SELECT json_agg(json_build_array(id::text,tray_id::text,technician_id,label,observed_at,value::text) ORDER BY id) FROM ${S}.reading))"));
const ledger=sql=>JSON.parse(sql("SELECT COALESCE(json_agg(json_build_array(id::text,reading_id::text) ORDER BY id),'[]'::json) FROM ${S}.receipt"));
const columns=sql=>sql("SELECT count(*) FROM information_schema.columns WHERE table_schema='${S}' AND ((table_name='reading' AND column_name='review_receipt_id') OR (table_name='tray' AND column_name='review_sample_id'))");
after(cleanupTemp);

for(const wire of ["decimal","safe"]) test(`independent field receipt migration and sequence (${wire})`,{timeout:120_000},async()=>{
  let original;
  const f=await startFixture({
    definition:before,seed,wire,actors:{operator:4},sdkImport:join(root,"product/sdk/index.ts"),
    async beforeServe({sql,appPath,configPath,dir}) {
      original=inventory(sql);
      assert.equal(original.readings.length,5);
      assert.equal(columns(sql),"0");
      const next=join(dir,"v2.aip");
      writeFileSync(next,afterDefinition);
      assert.equal(JSON.parse(run(binary,["service","check",next])).ok,true);
      const args=["service","migrate",next,"--config",configPath];
      const plan=JSON.parse(run(binary,args));
      assert.equal(plan.ok,true,JSON.stringify(plan));
      assert.equal(plan.blocked,false,JSON.stringify(plan));
      assert.equal(plan.requiresReview,true,JSON.stringify(plan));
      assert.match(plan.digest,/^[a-f0-9]{64}$/u);
      assert.notEqual(plan.oldDigest,plan.newDigest);
      assert.equal(columns(sql),"0","preview cannot apply columns");
      assert.deepEqual(inventory(sql),original);
      const rejected=run(binary,[...args,"--apply","0".repeat(64)],{allowFail:true});
      assert.notEqual(rejected.status,0);
      assert.match(rejected.stdout+rejected.stderr,/PLAN_CHANGED/u);
      assert.equal(columns(sql),"0");
      assert.deepEqual(inventory(sql),original);
      assert.equal(JSON.parse(run(binary,[...args,"--apply",plan.digest])).ok,true);
      assert.equal(columns(sql),"2");
      assert.deepEqual(inventory(sql),original);
      assert.deepEqual(ledger(sql),[],"migration must not invent historic registrations");
      assert.equal(sql("SELECT count(*) FROM ${S}.reading WHERE review_receipt_id IS NULL"),"5");
      assert.equal(sql("SELECT count(*) FROM ${S}.tray WHERE review_sample_id IS NULL"),"1");
      // Deliberate operator-side data import, not an AIP importer claim. Independent
      // archive-source sequence values are sparse, not row UUID or observedAt order.
      sql("INSERT INTO ${S}.receipt(id,reading_id,registered_at) VALUES (23,'"+samples[0]+"','2026-05-01T10:00:00Z'),(91,'"+samples[1]+"','2026-05-02T10:00:00Z'),(610,'"+samples[2]+"','2026-05-03T10:00:00Z')");
      sql("SELECT setval(pg_get_serial_sequence('${S}.receipt','id'),610,true)");
      sql("UPDATE ${S}.reading SET review_receipt_id=91 WHERE id='"+samples[1]+"'; UPDATE ${S}.tray SET review_sample_id='"+samples[1]+"' WHERE id='"+tray+"'");
      assert.deepEqual(ledger(sql),[["23",samples[0]],["91",samples[1]],["610",samples[2]]]);
      assert.equal(sql("SELECT reading_id::text FROM ${S}.receipt ORDER BY id DESC LIMIT 1"),samples[2]);
      assert.equal(sql("SELECT id::text FROM ${S}.reading ORDER BY observed_at DESC LIMIT 1"),samples[0]);
      assert.deepEqual(inventory(sql),original);
      // Start the exact migrated definition and generate matching official bindings.
      writeFileSync(appPath,afterDefinition);
      run(binary,["service","gen",appPath,"--wire",wire,"--out",join(dir,"binding.ts"),"--sdk-import",join(root,"product/sdk/index.ts")]);
    }
  });
  try {
    const {contract,contractFingerprint}=await import(join(f.dir,"binding.ts"));
    assert.equal(f.serviceFingerprint,contractFingerprint);
    assert.notEqual(f.fingerprint,contractFingerprint,"migration changed definition, old binding is not the evidence");
    const client=()=>connect(f.base,f.tokens.operator,contract);
    const create=async(index,key)=>client().bundle({atomic:[{create:"Receipt",values:{reading:samples[index],registeredAt:"2026-06-01T11:00:00Z"}}]},{key});
    const action=await create(3,"new-registration");
    assert.equal(action.ok,true,JSON.stringify(action));
    const first=ledger(f.sql).at(-1);
    assert.equal(first[1],samples[3]);
    assert.ok(BigInt(first[0])>610n);
    assert.equal(ledger(f.sql).length,4);
    const sequenceBefore=f.sql("SELECT last_value::text FROM ${S}.receipt_id_seq");
    await f.restart();
    const replay=await create(3,"new-registration");
    assert.equal(replay.ok,true,JSON.stringify(replay));
    assert.equal(replay.replayed,true);
    assert.equal(ledger(f.sql).length,4);
    assert.equal(f.sql("SELECT last_value::text FROM ${S}.receipt_id_seq"),sequenceBefore);
    const second=await create(4,"second-registration");
    assert.equal(second.ok,true,JSON.stringify(second));
    const stored=ledger(f.sql);
    assert.equal(stored.length,5);
    assert.deepEqual(stored.slice(0,3),[["23",samples[0]],["91",samples[1]],["610",samples[2]]]);
    assert.equal(stored.at(-1)[1],samples[4]);
    assert.ok(BigInt(stored.at(-1)[0])>BigInt(first[0]));
    const out=await client().read({read:"Receipt",select:["id","reading"],sort:[{field:"id",dir:"asc"}]});
    assert.deepEqual(out.rows.map(r=>[String(r.id),r.reading]),stored);
    assert.deepEqual(inventory(f.sql),original);
    assert.equal(f.sql("SELECT review_receipt_id FROM ${S}.reading WHERE id='"+samples[1]+"'"),"91");
    assert.equal(f.sql("SELECT review_sample_id::text FROM ${S}.tray WHERE id='"+tray+"'"),samples[1]);
    console.log(JSON.stringify({wire,migrated:original.readings.length,registered:stored.length,highWater:610,allocated:stored.slice(3).map(x=>x[0]),replayed:replay.replayed}));
  }finally{await f.stop();}
});
