// Neutral conservation cabinet: a cold 5-way race for exactly 3 drying
// positions, across real processes; independent SQL, durable receipts and
// complete pages. Explicit manual selector until native proof is available.
import assert from "node:assert/strict";
import { after, test } from "node:test";
import { createHash, randomUUID } from "node:crypto";
import { spawn } from "node:child_process";
import { once } from "node:events";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { binary, cleanupTemp, psql, root, run, startFixture } from "../../test-support/service-fixture.mjs";
import { requireTestDatabase } from "../../test-support/postgres-guard.mjs";
import { pythonRun, sdkEntry, tsClient } from "../final-support.mjs";

const definition = readFileSync(new URL("../fixtures/ordinary-drying-cabinet/app.aip", import.meta.url), "utf8");
const seed = [
  "INSERT INTO ${S}.keeper(id) VALUES(1)",
  "INSERT INTO ${S}.drying_cabinet(id,label) VALUES(1,'paper work'),(2,'textile work')",
  "INSERT INTO ${S}.specimen_envelope(id,cabinet_id,label,drying) SELECT n,CASE WHEN n<=5 THEN 1 ELSE 2 END,'sample-'||n,false FROM generate_series(1,8)n",
].join(";") + ";";
const db = requireTestDatabase().raw;
const infrastructure = schema => "aip_infra_" + createHash("sha256").update(schema).digest("hex").slice(0,52);
after(cleanupTemp);

async function launch(app, config, expectedFingerprint) {
  const child = spawn(binary,["service","serve",app,"--config",config],{
    cwd:root,env:{...process.env,AIP_TEST_DATABASE:db},stdio:["ignore","pipe","pipe"],
  });
  let out="",err="";
  child.stdout.setEncoding("utf8"); child.stderr.setEncoding("utf8");
  child.stderr.on("data",value=>err+=value);
  const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const exited=once(child,"exit");child.kill("SIGTERM");await exited;}};
  try {
    const event=await new Promise((resolve,reject)=>{
      const timer=setTimeout(()=>reject(new Error("cabinet service timeout: "+err)),20_000);
      child.stdout.on("data",chunk=>{out+=chunk;const n=out.indexOf("\n");if(n>=0){clearTimeout(timer);try{resolve(JSON.parse(out.slice(0,n)));}catch(error){reject(error);}}});
      child.once("error",error=>{clearTimeout(timer);reject(error);});
      child.once("exit",code=>{clearTimeout(timer);reject(new Error("cabinet service exit "+code+": "+err));});
    });
    assert.equal(event.ok,true); assert.equal(event.event,"listening"); assert.equal(event.fingerprint,expectedFingerprint);
    return {base:"http://"+event.address,stop};
  } catch(error){await stop();throw error;}
}

// Manually supplied physical source in the adopted profile: exact ownership
// and schema-shape comparison; no business DDL by AIP and no external server.
async function adopted(fixture) {
  const suffix=randomUUID().replaceAll("-","").slice(0,20);
  const source="aip_cabinet_src_"+suffix, schema="aip_cabinet_app_"+suffix, infra=infrastructure(schema);
  const cfg=join(fixture.dir,"cabinet-adopt.json"), mapping=join(fixture.dir,"cabinet-mapping.json");
  const settings={...JSON.parse(readFileSync(fixture.configPath,"utf8")),schema};
  const count=()=>psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+source+"','"+schema+"','"+infra+"')");
  assert.equal(count(),"0");
  let sourceOwned=false, deploymentOwned=false, primary, secondary;
  const close=async()=>{
    await secondary?.stop(); await primary?.stop();
    if(deploymentOwned)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");
    if(sourceOwned)psql("DROP SCHEMA "+source+" CASCADE");
    assert.equal(count(),"0");
  };
  const shape=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+source+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+source+"'))"));
  try {
    psql("BEGIN; CREATE SCHEMA "+source+"; CREATE TABLE "+source+".keeper(id bigint PRIMARY KEY); CREATE TABLE "+source+".drying_cabinet(id bigint PRIMARY KEY,label text NOT NULL CHECK(char_length(label) BETWEEN 1 AND 60)); CREATE TABLE "+source+".specimen_envelope(id bigint PRIMARY KEY,cabinet_id bigint NOT NULL REFERENCES "+source+".drying_cabinet(id),label text NOT NULL CHECK(char_length(label) BETWEEN 1 AND 80),drying boolean NOT NULL); "+seed.replaceAll("${S}",source)+" COMMIT;");
    sourceOwned=true;
    const before=shape();
    writeFileSync(cfg,JSON.stringify(settings));
    const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:fixture.dir}));
    assert.equal(aip("introspect","--config",cfg,"--source-schema",source,"--out",join(fixture.dir,"cabinet-draft.aip"),"--mapping-out",mapping).ok,true);
    writeFileSync(cfg,JSON.stringify({...settings,external_mapping:mapping}));
    const plan=aip("adopt-external",fixture.appPath,"--config",cfg);
    assert.deepEqual(plan.businessDDL,[]);
    deploymentOwned=true;
    assert.equal(aip("adopt-external",fixture.appPath,"--config",cfg,"--apply",plan.digest).ok,true);
    assert.equal(aip("provision","--config",cfg).ok,true);
    assert.equal(aip("principal","--config",cfg,"bind","--subject","keeper","--actor","1").ok,true);
    assert.deepEqual(shape(),before);
    primary=await launch(fixture.appPath,cfg,fixture.fingerprint);
    secondary=await launch(fixture.appPath,cfg,fixture.fingerprint);
    return {
      source,schema,infra,base:primary.base,peer:secondary.base,dir:fixture.dir,tokens:fixture.tokens,
      close,assertShape:()=>assert.deepEqual(shape(),before),
      restart:async()=>{await secondary.stop();await primary.stop();primary=await launch(fixture.appPath,cfg,fixture.fingerprint);return primary.base;},
    };
  }catch(error){await close();throw error;}
}

for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("cold five-way drying capacity "+profile+" ("+wire+")",{timeout:120_000},async()=>{
  const fixture=await startFixture({definition,seed,wire,actors:{keeper:1},sdkImport:sdkEntry,serve:profile==="managed"});
  let env;
  try{
    if(profile==="adopted")env=await adopted(fixture);
    else{
      const peer=await fixture.addInstance();
      env={source:fixture.schema,schema:fixture.schema,infra:infrastructure(fixture.schema),base:fixture.base,peer:peer.base,dir:fixture.dir,tokens:fixture.tokens,
        close:peer.stop,assertShape:()=>{},restart:async()=>{await peer.stop();await fixture.restart();return fixture.base;}};
    }
    const {source,schema,infra}=env;
    const state=()=>JSON.parse(psql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id,cabinet_id,label,drying) ORDER BY id) FROM "+source+".specimen_envelope),'keys',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM "+schema+".aip_idem),'audits',(SELECT count(*) FROM "+infra+".aip_audit))"));
    const id=n=>wire==="safe"?n:String(n);
    const step=(action,ns)=>({apply:"SpecimenEnvelope."+action,target:{ids:ns.map(id)}});
    const client=await tsClient(env,"keeper");
    const binding=await import(pathToFileURL(join(fixture.dir,"binding.ts")).href);
    const {connect}=await import(pathToFileURL(sdkEntry).href);
    const peer=connect(env.peer,fixture.tokens.keeper,binding.contract);
    const apply=(c,action,n,key)=>c.apply(step(action,[n]),{key});
    const initial=state();
    assert.equal(initial.rows.length,8);assert.equal(initial.rows.filter(row=>row[3]).length,0);assert.deepEqual(initial.keys,[]);assert.equal(initial.audits,0);

    // A single atomic bundle trying to load four distinct cold positions
    // cannot leave a prefix, an idempotency receipt, or a single audit row.
    const tooMany=await client.bundle({atomic:[1,2,3,4].map(n=>step("load",[n]))},{key:"too-many"});
    assert.equal(tooMany.ok,false,JSON.stringify(tooMany));
    assert.equal(tooMany.code,"WIRE.INVARIANT_VIOLATED",JSON.stringify(tooMany));
    assert.deepEqual(state(),initial);

    // A fully occupied second cabinet is independent of the first cabinet's
    // available positions, proving the per-cabinet (not global) denominator.
    for(const n of [6,7,8]){
      const r=await apply(client,"load",n,"control-"+n);
      assert.equal(r.ok,true,JSON.stringify(r));assert.deepEqual(r.changed,[id(n)]);
    }
    const control=state();
    assert.equal(control.audits,3);assert.deepEqual(control.keys,["control-6","control-7","control-8"]);
    assert.deepEqual(control.rows.filter(row=>row[3]).map(row=>row[0]),[6,7,8]);

    // Five independently keyed commands enter concurrently across two real
    // service instances. Only a documented transient conflict may be retried;
    // the exact first responses and retry counts remain in the receipt.
    const race=[1,2,3,4,5].map((n,i)=>({n,key:"dry-"+n,c:i%2?peer:client}));
    const first=await Promise.all(race.map(x=>apply(x.c,"load",x.n,x.key)));
    const initialCodes=first.map(r=>r.ok?"OK":r.code);
    let conflicts=0;
    const outcomes=await Promise.all(first.map(async(r,i)=>{
      for(let attempt=0;r.ok===false&&r.code==="WIRE.CONFLICT"&&attempt<8;attempt++){
        conflicts++;
        r=await apply(race[i].c,"load",race[i].n,race[i].key);
      }
      return r;
    }));
    const wins=race.filter((_,i)=>outcomes[i].ok===true),losses=race.filter((_,i)=>outcomes[i].ok===false);
    assert.equal(wins.length,3,JSON.stringify(outcomes));assert.equal(losses.length,2,JSON.stringify(outcomes));
    for(let i=0;i<outcomes.length;i++){
      if(outcomes[i].ok)assert.deepEqual(outcomes[i].changed,[id(race[i].n)]);
      else assert.equal(outcomes[i].code,"WIRE.INVARIANT_VIOLATED",JSON.stringify(outcomes[i]));
    }
    const settled=state(),winningIds=wins.map(x=>x.n),winningKeys=wins.map(x=>x.key);
    assert.deepEqual(settled.rows,control.rows.map(row=>winningIds.includes(row[0])?[row[0],row[1],row[2],true]:row));
    assert.deepEqual(settled.keys,[...control.keys,...winningKeys].sort());
    assert.equal(settled.audits,6); // exactly one audit per successful distinct mutation
    for(const x of losses)assert.equal(psql("SELECT count(*) FROM "+schema+".aip_idem WHERE key='"+x.key+"'"),"0");

    // Re-open one occupied position, then correct the formerly refused
    // command using the identical request/key. No second rejected key settles.
    const released=wins[0],admitted=losses[0],stillCold=losses[1];
    const unload=await apply(client,"unload",released.n,"unload-"+released.n);
    assert.equal(unload.ok,true);assert.deepEqual(unload.changed,[id(released.n)]);
    const retry=await apply(admitted.c,"load",admitted.n,admitted.key);
    assert.equal(retry.ok,true);assert.deepEqual(retry.changed,[id(admitted.n)]);
    const closed=state();
    assert.equal(closed.audits,8);
    assert.deepEqual(closed.keys,[...settled.keys,"unload-"+released.n,admitted.key].sort());
    assert.deepEqual(closed.rows,settled.rows.map(row=>row[0]===released.n?[row[0],row[1],row[2],false]:row[0]===admitted.n?[row[0],row[1],row[2],true]:row));
    const again=await apply(stillCold.c,"load",stillCold.n,stillCold.key);
    assert.equal(again.ok,false);assert.equal(again.code,"WIRE.INVARIANT_VIOLATED");assert.deepEqual(state(),closed);
    env.assertShape();

    // Complete independent keyset oracle for both directions in both
    // languages. Five rows in cabinet one yield 2/2/1/0, and physical SQL
    // counts remain exactly three active rows in each cabinet.
    assert.deepEqual(JSON.parse(psql("SELECT json_agg(json_build_array(cabinet_id,n) ORDER BY cabinet_id) FROM (SELECT cabinet_id,count(*) n FROM "+source+".specimen_envelope WHERE drying GROUP BY cabinet_id)q")),[[1,3],[2,3]]);
    const queries=[];
    const query={read:"SpecimenEnvelope",select:["id","cabinet","label","drying"],filter:[{field:"cabinet",op:"eq",value:id(1)}],limit:2};
    for(const dir of ["asc","desc"]){
      const expected=JSON.parse(psql("SELECT json_agg(json_build_array(id,cabinet_id,label,drying) ORDER BY id "+dir+") FROM "+source+".specimen_envelope WHERE cabinet_id=1"));
      const base={...query,sort:[{field:"id",dir}]};let q=base;const rows=[];
      for(const count of [2,2,1,0]){
        const page=(await client.read(q)).rows;assert.equal(page.length,count);
        for(const x of page){assert.equal(typeof x.id,wire==="safe"?"number":"string");rows.push([Number(x.id),Number(x.cabinet),x.label,x.drying]);}
        if(page.length)q={...base,after:{id:page.at(-1).id}};
      }
      assert.deepEqual(rows,expected);assert.equal(new Set(rows.map(x=>x[0])).size,5);
      queries.push({query:base,expected});
    }

    // A genuine process restart must preserve the prior success receipt;
    // replay via independently generated Python cannot reload a released
    // sample or append another audit/key.
    env.base=await env.restart();
    const result=pythonRun(env,`
i=int(os.environ["REPLAY_ID"]) if binding.ID_WIRE=="safe-number-v13" else os.environ["REPLAY_ID"]
r=binding.apply_specimen_envelope_load(client,{"ids":[i]},key=os.environ["REPLAY_KEY"])
assert r["ok"] and r["replayed"] and r["changed"]==[i]
for case in json.loads(os.environ["QUERIES"]):
    q=case["query"]
    seen=[]
    for n in (2,2,1,0):
        rows=binding.read_specimen_envelope(client,q)
        assert len(rows)==n
        seen.extend([[int(x["id"]),int(x["cabinet"]),x["label"],x["drying"]] for x in rows])
        if rows:q={**case["query"],"after":{"id":rows[-1]["id"]}}
    assert seen==case["expected"]
print(json.dumps({"replayed":r["replayed"],"walks":2}))
`,{token:"keeper",env:{REPLAY_ID:String(released.n),REPLAY_KEY:released.key,QUERIES:JSON.stringify(queries)}});
    assert.deepEqual(result,{replayed:true,walks:2});assert.deepEqual(state(),closed);
    env.assertShape();
    console.log(JSON.stringify({wire,profile,initialCodes,conflicts,winners:winningIds,refused:losses.map(x=>x.n),final:closed,replay:result.replayed,walks:result.walks}));
  }finally{try{await env?.close();}finally{await fixture.stop();}}
});
