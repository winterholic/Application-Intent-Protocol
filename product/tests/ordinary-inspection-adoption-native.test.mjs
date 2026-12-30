// Independent external PostgreSQL safety register: real adoption, installed TS
// SDK, generated Python helper, ordinary authorization and persistence.
import assert from "node:assert/strict";
import { test } from "node:test";
import { spawn, spawnSync } from "node:child_process";
import { createHash, generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { mkdtempSync, mkdirSync, readFileSync, writeFileSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { once } from "node:events";
import { createInterface } from "node:readline";
import { pathToFileURL } from "node:url";
import { requireTestDatabase, withDatabase, withUser } from "../test-support/postgres-guard.mjs";

const root=resolve(import.meta.dirname,"../..");
const binary=process.env.AIP_BIN ?? join(root,"target/debug/aip");
const definition=join(root,"product/tests/fixtures/independent-inspection-adoption/app.aip");
const admin=requireTestDatabase({admin:true}).raw;
requireTestDatabase();
test("neutral inspection register uses existing UUID/default schema and installed consumer SDKs",{timeout:240_000},async t=>{
  const temp=mkdtempSync(join(tmpdir(),"aip-inspection-"));
  const suffix=randomUUID().replaceAll("-","").slice(0,12);
  const dbName="aip_test_inspection_"+suffix, role="inspection_runtime_"+suffix;
  const source="legacy_safety", schema="aip_safety";
  const migration=withDatabase(admin,dbName), runtime=withUser(migration,role);
  const inspectors=[randomUUID(),randomUUID()], machines=[randomUUID(),randomUUID()];
  const env={PATH:process.env.PATH,HOME:process.env.HOME,TMPDIR:process.env.TMPDIR,
    AIP_INSPECTION_DB:runtime,AIP_INSPECTION_MIGRATION:migration,npm_config_cache:join(temp,"npm-cache")};
  const config=join(temp,"config.json"), mapping=join(temp,"mapping.json");
  const run=(program,args,options={})=>{
    const p=spawnSync(program,args,{cwd:root,env,encoding:"utf8",timeout:120_000,maxBuffer:8<<20,...options});
    assert.equal(p.status,0,`${program} ${args.join(" ")}\n${p.stdout}\n${p.stderr}`);return p.stdout.trim();
  };
  const sql=(text,url=migration)=>run("psql",["-X","-v","ON_ERROR_STOP=1","-At","-d",url,"-c",text]);
  const cli=(args)=>JSON.parse(run(binary,["service",...args]));
  const dbRows=()=>sql(`SELECT coalesce(json_agg(i ORDER BY inspection_id),'[]') FROM ${source}.inspection i`);
  let server,lines,dbCreated=false,roleCreated=false;
  try{
    sql(`CREATE DATABASE ${dbName}`,admin);dbCreated=true;
    sql(`CREATE ROLE ${role} LOGIN`);roleCreated=true;
    sql(`CREATE SCHEMA ${source};
      CREATE TABLE ${source}.inspector(inspector_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),display_name varchar(60) NOT NULL);
      CREATE TABLE ${source}.instrument(instrument_id uuid PRIMARY KEY DEFAULT gen_random_uuid(),asset_tag varchar(40) NOT NULL,in_service boolean NOT NULL DEFAULT true);
      CREATE TABLE ${source}.inspection(
        inspection_id uuid PRIMARY KEY DEFAULT gen_random_uuid(), instrument_id uuid NOT NULL REFERENCES ${source}.instrument(instrument_id),
        inspector_id uuid NOT NULL REFERENCES ${source}.inspector(inspector_id), visit_day integer NOT NULL,
        condition_note text NOT NULL,severity integer NOT NULL,revised boolean NOT NULL DEFAULT false,withdrawn boolean NOT NULL DEFAULT false,
        revision integer NOT NULL DEFAULT 0,recorded_at timestamptz NOT NULL DEFAULT now(),changed_at timestamptz NOT NULL DEFAULT now(),
        UNIQUE(instrument_id,inspector_id,visit_day));
      INSERT INTO ${source}.inspector(inspector_id,display_name) VALUES ('${inspectors[0]}','Rae'),('${inspectors[1]}','Sol');
      INSERT INTO ${source}.instrument(instrument_id,asset_tag,in_service) VALUES ('${machines[0]}','PUMP-17',true),('${machines[1]}','RETIRED-08',false);
      GRANT CONNECT ON DATABASE ${dbName} TO ${role};
      GRANT USAGE ON SCHEMA ${source} TO ${role};
      GRANT SELECT ON ${source}.inspector,${source}.instrument TO ${role};
      GRANT SELECT,INSERT,UPDATE ON ${source}.inspection TO ${role};`);
    const keys=generateKeyPairSync("rsa",{modulusLength:2048});
    const jwk={...keys.publicKey.export({format:"jwk"}),kid:"inspection-key",alg:"RS256",use:"sig",key_ops:["verify"]};
    const jwks=join(temp,"jwks.json");writeFileSync(jwks,JSON.stringify({keys:[jwk]}));
    const conf={schema,database_url_env:"AIP_INSPECTION_DB",migrate_database_url_env:"AIP_INSPECTION_MIGRATION",
      listen:"127.0.0.1:0",wire:"decimal",auth:{issuer:"https://inspection.example",audience:"aip-api",jwks:{kind:"file",path:jwks}}};
    writeFileSync(config,JSON.stringify(conf));
    const token=subject=>{
      const enc=x=>Buffer.from(JSON.stringify(x)).toString("base64url"), now=Math.floor(Date.now()/1000);
      const msg=enc({alg:"RS256",kid:jwk.kid,typ:"at+jwt"})+"."+enc({iss:conf.auth.issuer,aud:conf.auth.audience,sub:subject,iat:now,nbf:now,exp:now+600});
      return msg+"."+sign("RSA-SHA256",Buffer.from(msg),keys.privateKey).toString("base64url");
    };
    const draft=join(temp,"unreviewed.aip");
    await t.test("introspection finds UUID/FKs/defaults and does not invent public authority",()=>{
      const outcome=cli(["introspect","--source-schema",source,"--out",draft,"--mapping-out",mapping,"--config",config]);
      assert.equal(outcome.ok,true);
      const text=readFileSync(draft,"utf8");
      assert.match(text,/id: Uuid/);assert.match(text,/inspector: Inspector/);assert.match(text,/instrument: Instrument/);
      assert.match(text,/recorded_at: Time default database/);assert.match(text,/rows read when false/);
      const admitted=cli(["check",definition]);assert.equal(admitted.ok,true);
    });
    conf.external_mapping=mapping;writeFileSync(config,JSON.stringify(conf));
    await t.test("adopt only metadata/views; exact replay does not change business schema",()=>{
      const plan=cli(["adopt-external",definition,"--config",config]);
      assert.deepEqual(plan.businessDDL,[]);
      assert.equal(cli(["adopt-external",definition,"--apply",plan.digest,"--config",config]).ok,true);
      assert.equal(cli(["adopt-external",definition,"--apply",plan.digest,"--config",config]).alreadyApplied,true);
      assert.equal(sql(`SELECT count(*) FROM ${source}.instrument`),"2");
      assert.equal(dbRows(),"[]");
    });
    assert.equal(cli(["provision","--config",config]).ok,true);
    const infra="aip_infra_"+createHash("sha256").update(schema).digest("hex").slice(0,52);
    sql(`GRANT USAGE ON SCHEMA ${schema},${infra} TO ${role};
      GRANT SELECT,INSERT,UPDATE,DELETE ON ALL TABLES IN SCHEMA ${schema},${infra} TO ${role};
      GRANT USAGE,SELECT ON ALL SEQUENCES IN SCHEMA ${schema},${infra} TO ${role};`);
    for(const [i,subject] of ["rae","sol"].entries())assert.equal(cli(["principal","--config",config,"bind","--subject",subject,"--actor",inspectors[i]]).ok,true);
    const consumer=join(temp,"installed"), sdk=join(temp,"sdk");
    mkdirSync(consumer);writeFileSync(join(consumer,"package.json"),'{"private":true,"type":"module"}');
    run(process.execPath,["product/tools/build-sdk.mjs","--out",sdk]);
    const packageFile=JSON.parse(run("npm",["pack","--offline","--json"],{cwd:sdk}))[0].filename;
    run("npm",["install","--offline","--ignore-scripts","--no-audit","--no-fund",join(sdk,packageFile)],{cwd:consumer});
    const binding=join(consumer,"inspection.ts"), py=join(temp,"inspection_binding.py");
    const generated=cli(["gen",definition,"--out",binding]), generatedPy=cli(["gen",definition,"--lang","python","--out",py]);
    await t.test("installed TypeScript and Python generation agree; immutable identity and missing CAS types reject",()=>{
      assert.equal(generated.fingerprint,generatedPy.fingerprint);
      const sourceText=`import {connect} from "@aip/sdk"; import {contract} from "./inspection.ts";
const c=connect("http://localhost:1",null,contract);
const target={ids:["00000000-0000-0000-0000-000000000001"]};
c.apply({apply:"Inspection.correct",target,values:{severity:3},expect:{revision:0}});
// @ts-expect-error inspector ID never patchable
c.apply({apply:"Inspection.correct",target,values:{inspector:"not-a-uuid"},expect:{revision:0}});
// @ts-expect-error revision is necessary
c.apply({apply:"Inspection.correct",target,values:{condition_note:"new"}});
`;
      const compiler=join(root,"product/sdk-toolchain/node_modules/.bin/tsc");
      const flags=["--strict","--noEmit","--module","nodenext","--moduleResolution","nodenext","--target","esnext","--allowImportingTsExtensions","--skipLibCheck"];
      writeFileSync(join(consumer,"positive.ts"),sourceText);run(compiler,[...flags,"positive.ts"],{cwd:consumer});
      writeFileSync(join(consumer,"negative.ts"),sourceText.replaceAll("@ts-expect-error","negative control"));
      const bad=spawnSync(compiler,[...flags,"negative.ts"],{cwd:consumer,env,encoding:"utf8"});
      assert.ok([1,2].includes(bad.status),bad.stdout+bad.stderr);
      assert.match(bad.stdout,/negative.ts\(6,\d+\): error TS2353/);
      assert.match(bad.stdout,/negative.ts\(8,\d+\): error TS2345/);
    });
    server=spawn(binary,["service","serve",definition,"--config",config],{cwd:temp,env,stdio:["ignore","pipe","pipe"]});
    let errors="";server.stderr.on("data",d=>errors+=d);lines=createInterface({input:server.stdout});
    const started=await Promise.race([once(lines,"line").then(([l])=>JSON.parse(l)),once(server,"exit").then(([c])=>{throw Error("serve exit "+c+": "+errors);}),new Promise((_,reject)=>setTimeout(()=>reject(Error("serve timeout "+errors)),20_000).unref())]);
    assert.equal(started.ok,true);const base="http://"+started.address;
    const {connect,WriteUnsettled}=await import(pathToFileURL(join(consumer,"node_modules/@aip/sdk/product/sdk/index.js")).href);
    const {contract}=await import(pathToFileURL(binding).href);assert.equal(contract.fingerprint,started.fingerprint);
    const actor=subject=>connect(base,subject===null?null:token(subject),contract);
    const create=(day,note,severity=2,person=inspectors[0],instrument=machines[0])=>({atomic:[{create:"Inspection",values:{instrument,inspector:person,visit_day:day,condition_note:note,severity}}]});
    const raw=(request,key,subject="rae")=>fetch(base+"/apply",{method:"POST",headers:{"Content-Type":"application/json",Authorization:"Bearer "+token(subject),"x-aip-contract":contract.fingerprint},body:JSON.stringify({request,key})}).then(r=>r.json());
    const query={read:"Inspection",select:["id","instrument","inspector","visit_day","condition_note","severity","revised","revision","recorded_at","changed_at"],filter:[{field:"instrument",op:"eq",value:machines[0]}],sort:[{field:"id",dir:"asc"}],limit:50};
    const read=async(subject="rae")=>(await actor(subject).read(query)).rows;
    const edit=(id,revision,values)=>({apply:"Inspection.correct",target:{ids:[id]},values,expect:{revision}});
    const withdraw=id=>({apply:"Inspection.withdraw",target:{ids:[id]}});
    const positive=r=>{assert.equal(r.ok,true,JSON.stringify(r));return r;};
    const select=async id=>(await read()).find(r=>r.id===id);
    let id,foreign;
    await t.test("minimal runtime grants: lock refusal leaves no row; primary key column grants suffice",async()=>{
      const denied=await raw(create(21,"pump check"),"inspect-no-lock");
      assert.equal(denied.code,"WIRE.INTERNAL",JSON.stringify(denied));assert.match(denied.msg,/42501/);
      assert.equal(dbRows(),"[]");
      sql(`GRANT UPDATE(inspector_id) ON ${source}.inspector TO ${role}; GRANT UPDATE(instrument_id) ON ${source}.instrument TO ${role};`);
      assert.equal(sql(`SELECT has_column_privilege('${role}','${source}.inspector','display_name','UPDATE'),has_column_privilege('${role}','${source}.instrument','in_service','UPDATE'),has_schema_privilege('${role}','${source}','CREATE')`),"f|f|f");
    });
    await t.test("UUID created by database and optional DB defaults survive actual native transport",async()=>{
      const a=positive(await actor("rae").bundle(create(21,"pump check"),{key:"inspect-create"}));
      id=a.created[0].id;assert.match(id,/^[a-f0-9-]{36}$/);
      const item=await select(id);assert.equal(item.revision,0);assert.equal(item.revised,false);
      assert.equal(typeof item.recorded_at,"string");assert.equal(item.condition_note,"pump check");
      assert.equal(sql(`SELECT severity,revision,revised,withdrawn FROM ${source}.inspection WHERE inspection_id='${id}'`),"2|0|f|f");
    });
    assert.ok(id);
    await t.test("typed traversal returns related inspector's UUID and display value",async()=>{
      const rows=(await actor(null).read({...query,select:["id",{inspector:{select:["id","display_name"]}}]})).rows;
      assert.deepEqual(rows[0].inspector,{id:inspectors[0],display_name:"Rae"});
    });
    await t.test("same key replays exact UUID; changed request and duplicate daily inspection refused",async()=>{
      const replay=positive(await actor("rae").bundle(create(21,"pump check"),{key:"inspect-create"}));
      assert.equal(replay.replayed,true);assert.equal(replay.created[0].id,id);
      assert.equal((await raw(create(21,"changed"),"inspect-create")).code,"WIRE.IDEMPOTENCY_MISMATCH");
      const duplicate=await raw(create(21,"duplicate"),"inspect-dupe");assert.equal(duplicate.ok,false);
      assert.equal((await read()).length,1);
    });
    await t.test("public read by a different inspector does not authorize correction",async()=>{
      const before=dbRows();assert.equal((await read("sol"))[0].condition_note,"pump check");
      assert.equal((await actor("sol").apply(edit(id,0,{severity:4}),{key:"inspect-foreign-edit"})).code,"WIRE.FORBIDDEN");
      assert.equal(dbRows(),before);
    });
    await t.test("anonymous inspection read is permitted but anonymous create is refused",async()=>{
      const before=dbRows();assert.equal((await read(null))[0].condition_note,"pump check");
      assert.equal((await actor(null).bundle(create(22,"anon"),{key:"inspect-anon"})).ok,false);
      assert.equal(dbRows(),before);assert.equal((await read()).length,1);
    });
    await t.test("server refuses forged author and unavailable instrument",async()=>{
      assert.equal((await raw(create(22,"spoof",2,inspectors[1]),"inspect-spoof")).code,"WIRE.FORBIDDEN");
      assert.equal((await raw(create(22,"retired",2,inspectors[0],machines[1]),"inspect-retired")).code,"WIRE.MISSING_TARGET");
      assert.equal((await read()).length,1);
    });
    await t.test("direct server scalar bounds, Unicode length and protected DB defaults",async()=>{
      for(const [i,value] of ["","😀".repeat(501),null,123].entries()){
        assert.equal((await raw(create(22,value),"inspect-invalid-"+i)).code,"WIRE.BAD_VALUE");
      }
      assert.equal((await raw(create(22,"severity",6),"inspect-severity")).code,"WIRE.BAD_VALUE");
      const forged=create(22,"defaults");forged.atomic[0].values.revision=77;
      assert.equal((await raw(forged,"inspect-forged-default")).code,"WIRE.FIELD_NOT_EXPOSED");
      positive(await actor("rae").bundle(create(22,"😀".repeat(500),1),{key:"inspect-unicode-max"}));
      assert.equal((await read()).length,2);
    });
    await t.test("partial correction changes severity but not note; audit/revision and timestamp",async()=>{
      positive(await actor("rae").apply(edit(id,0,{severity:3}),{key:"inspect-correct"}));
      const row=await select(id);assert.equal(row.condition_note,"pump check");assert.equal(row.severity,3);
      assert.equal(row.revised,true);assert.equal(row.revision,1);assert.ok(Date.parse(row.changed_at)>=Date.parse(row.recorded_at));
      const audit=cli(["audit","--config",config,"list","--resource","Inspection","--target-id",id]);
      assert.equal(audit.audit[0].targetId,id);
    });
    await t.test("two concurrent corrections with one expected revision; one winner",async()=>{
      const results=await Promise.all([4,5].map((severity,i)=>actor("rae").apply(edit(id,1,{severity}),{key:"inspect-race-"+i})));
      assert.equal(results.filter(x=>x.ok).length,1);assert.equal(results.find(x=>!x.ok).code,"WIRE.CONFLICT");
      assert.equal((await select(id)).revision,2);
    });
    await t.test("second write unauthorized rolls back first correction byte-identically",async()=>{
      foreign=positive(await actor("sol").bundle(create(21,"other inspector",1,inspectors[1]),{key:"inspect-foreign-create"})).created[0].id;
      const before=dbRows();
      const denied=await actor("rae").bundle({atomic:[edit(id,2,{condition_note:"must rollback"}),edit(foreign,0,{severity:3})]},{key:"inspect-rollback"});
      assert.equal(denied.code,"WIRE.FORBIDDEN");assert.equal(dbRows(),before);
    });
    await t.test("instrument retirement hides all dependent records on filtered and general reads",async()=>{
      sql(`UPDATE ${source}.instrument SET in_service=false WHERE instrument_id='${machines[0]}'`);
      try{
        assert.deepEqual(await read(),[]);
        assert.deepEqual((await actor(null).read({read:"Inspection",select:["id","condition_note"],limit:50})).rows,[]);
      }finally{sql(`UPDATE ${source}.instrument SET in_service=true WHERE instrument_id='${machines[0]}'`);}
    });
    await t.test("committed response lost; installed SDK recovers once with same key",async()=>{
      let lose=true;
      const uncertain=connect(base,token("rae"),contract,async(input,init)=>{
        const resp=await fetch(input,init);
        if(lose&&String(input).endsWith("/apply")){await resp.arrayBuffer();throw Error("response lost after commit");}
        return resp;
      });
      await assert.rejects(uncertain.apply(edit(id,2,{condition_note:"intermittent vibration"}),{key:"inspect-recover",retries:0}),err=>err instanceof WriteUnsettled);
      lose=false;const recovered=await uncertain.retryPending();assert.equal(recovered.length,1);positive(recovered[0]);
      assert.equal(sql(`SELECT condition_note,revision FROM ${source}.inspection WHERE inspection_id='${id}'`),"intermittent vibration|3");
    });
    await t.test("generated Python helper operates on same UUID row and revision",()=>{
      const consumerPy=join(temp,"check.py");
      writeFileSync(consumerPy,`import sys\nfrom aip_sdk import connect\nfrom inspection_binding import CONTRACT_FINGERPRINT, apply_inspection_correct\nc=connect(sys.argv[1],sys.stdin.read(),CONTRACT_FINGERPRINT)\nr=apply_inspection_correct(c,{"ids":["${id}"]},{"condition_note":"python verified"},{"revision":3},key="inspect-py")\nassert r["ok"],r\nrows=c.read({"read":"Inspection","select":["id","condition_note","revision"],"filter":[{"field":"id","op":"eq","value":"${id}"}]})\nassert rows[0]["condition_note"]=="python verified" and rows[0]["revision"]==4,rows\nprint("passed")\n`);
      assert.match(run("python3",[consumerPy,base],{cwd:temp,env:{...env,PYTHONPATH:join(root,"product/python")},input:token("rae")}),/passed/);
    });
    await t.test("soft withdrawal denies unrelated user, retains source row, rejects later writes",async()=>{
      assert.equal((await actor("sol").apply(withdraw(id),{key:"inspect-wrong-withdraw"})).code,"WIRE.FORBIDDEN");
      positive(await actor("rae").apply(withdraw(id),{key:"inspect-withdraw"}));
      assert.ok(!(await read()).some(r=>r.id===id));assert.equal(sql(`SELECT withdrawn,revision FROM ${source}.inspection WHERE inspection_id='${id}'`),"t|5");
      assert.equal((await actor("rae").apply(edit(id,5,{severity:1}),{key:"inspect-after-withdraw"})).code,"WIRE.MISSING_TARGET");
    });
    await t.test("adopted source DB default drift blocks writes and closes readiness",async()=>{
      sql(`ALTER TABLE ${source}.inspection ALTER COLUMN revision SET DEFAULT 1`);
      assert.equal((await raw(create(23,"after drift"),"inspect-drift")).code,"WIRE.DEPLOYMENT_CHANGED");
      assert.equal((await fetch(base+"/ready")).status,503);
    });
  }finally{
    if(server&&server.exitCode===null&&server.signalCode===null){const ended=once(server,"exit");server.kill("SIGTERM");await ended;}
    lines?.close();if(dbCreated)sql(`DROP DATABASE ${dbName}`,admin);if(roleCreated)sql(`DROP ROLE ${role}`,admin);
    rmSync(temp,{recursive:true,force:true});
  }
});
