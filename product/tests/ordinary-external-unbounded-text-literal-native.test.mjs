// Ordinary unbounded legacy Text literal integrity, including existing decision ordering.
// Test-owned neutral rows; no access-policy change or external dependency.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync,mkdirSync,mkdtempSync,rmSync} from "node:fs";
import {tmpdir} from "node:os";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {join} from "node:path";
import {cleanupTemp,startFixture,psql,run,binary,root} from "../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=`
resource Reader { fields { id: Id } }
actor Reader
resource Note {
 fields { id: Id; label: Text; optional: Text? }
 rows read when true
 expose create {allow true;fields label,optional}
 transition relabel {from true;allow true;patch label,optional}
 expose apply relabel {target id;bulk maxRows 1}
 transition checkLabel {from true;allow true;expect label;patch label}
 expose apply checkLabel {target id;bulk maxRows 1}
 transition deny {from true;allow false;patch label}
 expose apply deny {target id;bulk maxRows 1}
 expose read {select id,label,optional;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000}}
}
resource AllowedNote {
 fields { id: Id; label: Text }
 rows read when true
 expose create {allow label != "xxx";fields label}
 expose read {select id,label;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000}}
}
resource DenyAfter {
 fields { id: Id; label: Text }
 rows read when true
 expose create {allow label != "abc";fields label}
 expose read {select id,label;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000}}
}
resource FreeNote {
 fields { id: Id; label: Text }
 rows read when true
 expose create {allow true;fields label}
 expose read {select id,label;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000}}
}
resource DeniedNote {
 fields { id: Id; label: Text }
 rows read when true
 expose create {allow false;fields label}
}
`;
const seed="INSERT INTO ${S}.reader(id) VALUES(1); INSERT INTO ${S}.note(id,label,optional) VALUES(1,'ok',NULL); SELECT setval(pg_get_serial_sequence('${S}.note','id'),1);";
const db=requireTestDatabase().raw;
const infraName=s=>"aip_infra_"+createHash("sha256").update(s).digest("hex").slice(0,52);
async function launch(app,config,fingerprint){
 const child=spawn(binary,["service","serve",app,"--config",config],{cwd:root,env:{...process.env,AIP_TEST_DATABASE:db},stdio:["ignore","pipe","pipe"]});
 let out="",err="";
 child.stdout.setEncoding("utf8");child.stderr.setEncoding("utf8");child.stderr.on("data",c=>err+=c);
 const stop=async()=>{if(child.exitCode===null&&child.signalCode===null){const ended=once(child,"exit");child.kill("SIGTERM");await ended;}};
 try{
  const event=await new Promise((resolve,reject)=>{
   const t=setTimeout(()=>reject(Error("service start timeout "+err)),20000);
   child.stdout.on("data",c=>{out+=c;const n=out.indexOf("\n");if(n>=0){clearTimeout(t);try{resolve(JSON.parse(out.slice(0,n)));}catch(e){reject(e);}}});
   child.once("error",e=>{clearTimeout(t);reject(e);});child.once("exit",code=>{clearTimeout(t);reject(Error("service exit "+code+" "+err));});
  });
  assert.equal(event.ok,true,JSON.stringify(event));assert.equal(event.event,"listening");assert.equal(event.fingerprint,fingerprint);
  return {base:"http://"+event.address,stop};
 }catch(e){await stop();throw e;}
}
async function adopted(f){
 const suffix=randomUUID().replaceAll("-","").slice(0,20);
 const src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra=infraName(schema);
 const config=join(f.dir,"adopt-width.json"),mapping=join(f.dir,"adopt-width-mapping.json");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
 let created=false,attempted=false,primary;const peers=[];
 const cleanup=async()=>{for(const peer of peers)await peer.stop();await primary?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(created)psql("DROP SCHEMA "+src+" CASCADE");};
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default,numeric_precision,numeric_scale) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 try{
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".reader(id bigint PRIMARY KEY); CREATE TABLE "+src+".note(id bigserial PRIMARY KEY,label varchar(3) NOT NULL,optional varchar(3)); CREATE TABLE "+src+".allowed_note(id bigserial PRIMARY KEY,label varchar(3) NOT NULL); CREATE TABLE "+src+".deny_after(id bigserial PRIMARY KEY,label varchar(3) NOT NULL); CREATE TABLE "+src+".free_note(id bigserial PRIMARY KEY,label text NOT NULL); CREATE TABLE "+src+".denied_note(id bigserial PRIMARY KEY,label varchar(3) NOT NULL); "+seed.replaceAll("${S}",src)+" COMMIT;");
  created=true;const baseline=structure();
  writeFileSync(config,JSON.stringify(settings));const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",join(f.dir,"adopt-width-draft.aip"),"--mapping-out",mapping).ok,true);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",f.appPath,"--config",config);assert.deepEqual(plan.businessDDL,[]);attempted=true;
  assert.equal(aip("adopt-external",f.appPath,"--config",config,"--apply",plan.digest).ok,true);
  assert.equal(aip("provision","--config",config).ok,true);assert.equal(aip("principal","--config",config,"bind","--subject","reader","--actor","1").ok,true);
  assert.deepEqual(structure(),baseline);primary=await launch(f.appPath,config,f.fingerprint);
  return {src,schema,infra,base:primary.base,dir:f.dir,tokens:f.tokens,structureUnchanged:()=>assert.deepEqual(structure(),baseline),
   addInstance:async()=>{const peer=await launch(f.appPath,config,f.fingerprint);peers.push(peer);return peer;},
   restart:async()=>{await primary.stop();primary=await launch(f.appPath,config,f.fingerprint);return primary.base;},cleanup};
 }catch(e){await cleanup();throw e;}
}
after(cleanupTemp);
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary legacy unbounded Text literal fidelity "+profile+" "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{reader:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,cleanup=async()=>{},restart;
 try{
  if(profile==="adopted"){env=await adopted(f);cleanup=env.cleanup;restart=env.restart;}
  else{env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,dir:f.dir,tokens:f.tokens,addInstance:()=>f.addInstance(),structureUnchanged:()=>{}};restart=async()=>{await f.restart();return f.base;};}
  const id=n=>wire==="safe"?n:String(n),{src,schema,infra}=env;
  const width=psql("SELECT format_type(a.atttypid,a.atttypmod) FROM pg_attribute a JOIN pg_class c ON c.oid=a.attrelid JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='"+src+"' AND c.relname='note' AND a.attname='label'");
  assert.equal(width,profile==="adopted"?"character varying(3)":"text");
  const list=t=>"(SELECT COALESCE(json_agg(json_build_array(id,label,char_length(label),octet_length(label)) ORDER BY id),'[]'::json) FROM "+src+"."+t+")";
  const state=()=>JSON.parse(psql("SELECT json_build_object('rows',(SELECT json_agg(json_build_array(id,label,optional,char_length(label),octet_length(label)) ORDER BY id) FROM "+src+".note),'allowed',"+list("allowed_note")+",'postDenied',"+list("deny_after")+",'denied',"+list("denied_note")+",'free',"+list("free_note")+",'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM "+schema+".aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state();assert.deepEqual(initial,{rows:[[1,"ok",null,2,2]],allowed:[],postDenied:[],denied:[],free:[],journal:[],audit:0});
  const client=await tsClient(env,"reader");
  const create=(resource,values)=>({atomic:[{create:resource,values}]});
  const patch=values=>({apply:"Note.relabel",target:{ids:[id(1)]},values});
  const raw=async(request,key)=>{const r=await fetch(env.base+"/apply",{method:"POST",headers:{authorization:"Bearer "+env.tokens.reader,"content-type":"application/json","x-aip-contract":f.fingerprint},body:JSON.stringify({request,key})});return r.json();};
  async function refuse(p,code,before=state()){
   const r=await p;assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));
   assert.equal(r.retry,["WIRE.INTERNAL","WIRE.CONFLICT"].includes(code)?"later":"never",JSON.stringify(r));
   assert.deepEqual(state(),before);
   for(const physical of [src,schema,infra,"varchar","physical character capacity"])assert.ok(!JSON.stringify(r).includes(physical),"no physical storage details in receipt");
   return r;
  }
  const expected=structuredClone(initial);
  const commit=(key)=>{expected.journal.push(key);expected.journal.sort();expected.audit++;};
  if(profile==="managed"){
   const made=await client.bundle(create("Note",{label:"abc ",optional:"a🧊b "}),{key:"create"});assert.equal(made.ok,true,JSON.stringify(made));
   expected.rows.push([Number(made.created[0].id),"abc ","a🧊b ",4,4]);commit("create");
   const updated=await client.apply(patch({label:"abcd",optional:null}),{key:"patch"});assert.equal(updated.ok,true,JSON.stringify(updated));
   expected.rows[0]=[1,"abcd",null,4,4];commit("patch");
   const py=pythonRun(env,`
r=json.loads(os.environ["REQUEST"])
out=binding.apply_note_relabel(client,r["target"],r["values"],key="py")
print(json.dumps({"out":out,"pending":client.pending()}))
`,{token:"reader",env:{REQUEST:JSON.stringify(patch({label:"a🧊b "}))}});
   assert.equal(py.out.ok,true,JSON.stringify(py));assert.deepEqual(py.pending,[]);expected.rows[0]=[1,"a🧊b ",null,4,7];commit("py");
   assert.deepEqual(state(),expected);
  }else{
   await refuse(client.bundle(create("Note",{label:"abc ",optional:null}),{key:"create"}),"WIRE.BAD_VALUE",initial);assert.deepEqual(client.pending(),[]);
   await refuse(raw(create("Note",{label:"abcd",optional:null}),"raw-create"),"WIRE.BAD_VALUE",initial);
   const made=await client.bundle(create("Note",{label:"abc",optional:"a🧊b"}),{key:"create"});assert.equal(made.ok,true,JSON.stringify(made));
   expected.rows.push([Number(made.created[0].id),"abc","a🧊b",3,3]);commit("create");assert.deepEqual(state(),expected);
   await refuse(client.apply(patch({label:"a🧊b "}),{key:"patch"}),"WIRE.BAD_VALUE",expected);assert.deepEqual(client.pending(),[]);
   await refuse(raw(patch({label:"abcd"}),"raw-patch"),"WIRE.BAD_VALUE",expected);
   const py=pythonRun(env,`
r=json.loads(os.environ["REQUEST"])
out=binding.apply_note_relabel(client,r["target"],r["values"],key="patch")
print(json.dumps({"out":out,"pending":client.pending()}))
`,{token:"reader",env:{REQUEST:JSON.stringify(patch({label:"a🧊b",optional:null}))}});
   assert.equal(py.out.ok,true,JSON.stringify(py));assert.deepEqual(py.pending,[]);expected.rows[0]=[1,"a🧊b",null,3,6];commit("patch");assert.deepEqual(state(),expected);
   const pyBad=pythonRun(env,`
r=json.loads(os.environ["REQUEST"])
out=binding.apply_note_relabel(client,r["target"],r["values"],key="py-long")
print(json.dumps({"out":out,"pending":client.pending()}))
`,{token:"reader",env:{REQUEST:JSON.stringify(patch({label:"wxyz"}))}});
   await refuse(Promise.resolve(pyBad.out),"WIRE.BAD_VALUE",expected);assert.deepEqual(pyBad.pending,[]);
   await refuse(client.apply(patch({optional:"abc "}),{key:"optional"}),"WIRE.BAD_VALUE",expected);
   const opt=await client.apply(patch({optional:""}),{key:"optional"});assert.equal(opt.ok,true,JSON.stringify(opt));expected.rows[0][2]="";commit("optional");assert.deepEqual(state(),expected);
   await refuse(client.apply({apply:"Note.checkLabel",target:{ids:[id(1)]},expect:{label:"wrong"},values:{label:"abcd"}},{key:"stale"}),"WIRE.CONFLICT",expected);
   await refuse(client.apply({apply:"Note.deny",target:{ids:[id(1)]},values:{label:"abcd"}},{key:"deny-patch"}),"WIRE.FORBIDDEN",expected);
   await refuse(client.bundle(create("DeniedNote",{label:"abcd"}),{key:"deny-create"}),"WIRE.FORBIDDEN",expected);
   // A row-dependent create allow is not final until the existing stored-row
   // check runs. Raw trailing-space candidate may satisfy it; clipped row may
   // be denied. Preserve existing refusal order, no domain oracle.
   await refuse(client.bundle(create("DenyAfter",{label:"abc "}),{key:"deny-after"}),"WIRE.FORBIDDEN",expected);
   await refuse(client.bundle(create("AllowedNote",{label:"abc "}),{key:"allow-after"}),"WIRE.BAD_VALUE",expected);
   const good=await client.bundle(create("AllowedNote",{label:"abc"}),{key:"allow-after"});assert.equal(good.ok,true,JSON.stringify(good));expected.allowed=[[Number(good.created[0].id),"abc",3,3]];commit("allow-after");assert.deepEqual(state(),expected);
   const unresolved=await refuse(raw(create("AllowedNote",{label:"abcd"}),"deferred-physical"),"WIRE.INTERNAL",expected);assert.match(unresolved.msg??"",/22001/u);
   const retry=await client.apply(patch({optional:null}),{key:"clear"});assert.equal(retry.ok,true,JSON.stringify(retry));expected.rows[0][2]=null;commit("clear");assert.deepEqual(state(),expected);
  }
  const free=await client.bundle(create("FreeNote",{label:"a🧊b "}),{key:"free-text"});assert.equal(free.ok,true,JSON.stringify(free));
  expected.free=[[Number(free.created[0].id),"a🧊b ",4,7]];commit("free-text");assert.deepEqual(state(),expected);
  env.structureUnchanged();env.base=await restart();
  const pyRead=pythonRun(env,`
rows=binding.read_note(client,{"read":"Note","select":["id","label","optional"],"sort":[{"field":"id"}]})
print(json.dumps(rows))
`,{token:"reader"});
  assert.deepEqual(pyRead.map(r=>[Number(r.id),r.label,r.optional]),expected.rows.map(r=>r.slice(0,3)));assert.deepEqual(state(),expected);env.structureUnchanged();
  console.log(JSON.stringify({wire,profile,width,final:expected,definitiveLiteralGuard:profile==="adopted",knownDeferredPhysical:profile==="adopted"?"WIRE.INTERNAL":"not-applicable"}));
 }finally{try{await cleanup();}finally{await f.stop();}}
});

// Ordinary external DB-owned default allow: same raw literal guard must not
// precede the existing final stored-row authorization on a deferred candidate.
const defaultDefinition=`
resource Reader { fields { id: Id } }
actor Reader
resource DefaultNote {
 fields { id: Id; label: Text; priority: Int default database }
 rows read when true
 expose create {allow label != "abc" and priority = 1;fields label}
 expose read {select id,label,priority;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000}}
}
`;
for(const wire of ["decimal","safe"])for(const dbDefault of [0,1])test("ordinary unbounded Text literal deferred DB default "+dbDefault+" "+wire,{timeout:120000},async()=>{
 const dir=mkdtempSync(join(tmpdir(),"aip-width-default-")),suffix=randomUUID().replaceAll("-","").slice(0,20);
 const src="aip_src_"+suffix,schema="aip_deploy_"+suffix,infra=infraName(schema);
 const app=join(dir,"app.aip"),config=join(dir,"service.json"),mapping=join(dir,"mapping.json");
 const settings={schema,database_url_env:"AIP_TEST_DATABASE",listen:"127.0.0.1:0",wire,auth:{issuer:"https://issuer.example",audience:"aip-api",jwks:{kind:"file",path:join(dir,"idp","jwks.json")}}};
 let created=false,attempted=false,service;
 const structure=()=>JSON.parse(psql("SELECT json_agg(json_build_array(table_name,column_name,data_type,character_maximum_length,column_default,is_nullable) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'"));
 try{
  assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".reader(id bigint PRIMARY KEY); CREATE TABLE "+src+".default_note(id bigserial PRIMARY KEY,label varchar(3) NOT NULL,priority bigint NOT NULL DEFAULT "+dbDefault+"); INSERT INTO "+src+".reader(id) VALUES(1); COMMIT;");created=true;
  const beforeStructure=structure();
  writeFileSync(app,defaultDefinition);mkdirSync(join(dir,"idp"),{recursive:true});
  const token=run(process.execPath,[join(root,"product/tools/dev-jwt.mjs"),"--dir",join(dir,"idp"),"--subject","reader"],{cwd:dir});
  writeFileSync(config,JSON.stringify(settings));
  const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:dir}));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",join(dir,"adopt-draft.aip"),"--mapping-out",mapping).ok,true);
  writeFileSync(config,JSON.stringify({...settings,external_mapping:mapping}));
  const plan=aip("adopt-external",app,"--config",config);assert.deepEqual(plan.businessDDL,[]);attempted=true;
  assert.equal(aip("adopt-external",app,"--config",config,"--apply",plan.digest).ok,true);assert.equal(aip("provision","--config",config).ok,true);assert.equal(aip("principal","--config",config,"bind","--subject","reader","--actor","1").ok,true);
  const fingerprint=aip("gen",app,"--wire",wire,"--out",join(dir,"binding.ts"),"--sdk-import",sdkEntry).fingerprint;
  assert.equal(aip("gen",app,"--lang","python","--wire",wire,"--out",join(dir,"binding.py")).fingerprint,fingerprint);
  service=await launch(app,config,fingerprint);const env={dir,base:service.base,tokens:{reader:token}};
  const client=await tsClient(env,"reader");
  const state=()=>JSON.parse(psql("SELECT json_build_object('rows',(SELECT COALESCE(json_agg(json_build_array(label,priority) ORDER BY id),'[]'::json) FROM "+src+".default_note),'journal',(SELECT count(*) FROM "+schema+".aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state(),create=label=>({atomic:[{create:"DefaultNote",values:{label}}]});
  const raw=async(request,key)=>(await fetch(env.base+"/apply",{method:"POST",headers:{authorization:"Bearer "+token,"content-type":"application/json","x-aip-contract":fingerprint},body:JSON.stringify({request,key})})).json();
  const observed=[];
  for(const [label,code] of [["abc ","WIRE.FORBIDDEN"],["xyz ",dbDefault===1?"WIRE.BAD_VALUE":"WIRE.FORBIDDEN"],["snow","WIRE.INTERNAL"]]){
   const r=await raw(create(label),"raw-"+label);assert.equal(r.ok,false,JSON.stringify(r));assert.equal(r.code,code,JSON.stringify(r));
   if(code==="WIRE.INTERNAL")assert.match(r.msg??"",/22001/u);
   else{
    const ts=await client.bundle(create(label),{key:"ts-"+label});assert.equal(ts.code,code);assert.deepEqual(client.pending(),[]);
    const py=pythonRun(env,`
r=json.loads(os.environ["REQUEST"])
out=client.bundle(r["atomic"],key=os.environ["KEY"])
print(json.dumps({"out":out,"pending":client.pending()}))
`,{token:"reader",env:{REQUEST:JSON.stringify(create(label)),KEY:"py-"+label}});assert.equal(py.out.code,code);assert.deepEqual(py.pending,[]);
   }
   assert.deepEqual(state(),initial);assert.deepEqual(structure(),beforeStructure);observed.push({label,code});
  }
  if(dbDefault===1){
   const ok=await client.bundle(create("ok"),{key:"valid"});assert.equal(ok.ok,true,JSON.stringify(ok));assert.deepEqual(state(),{rows:[["ok",1]],journal:1,audit:1});
  }else{assert.equal((await client.bundle(create("ok"),{key:"valid"})).code,"WIRE.FORBIDDEN");assert.deepEqual(state(),initial);}
  assert.deepEqual(structure(),beforeStructure);
  console.log(JSON.stringify({wire,dbDefault,observed,final:state(),preauthorizationPhysicalOverflowUnchanged:true}));
 }finally{await service?.stop();try{if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");}finally{try{if(created)psql("DROP SCHEMA "+src+" CASCADE");}finally{rmSync(dir,{recursive:true,force:true});}}}
});
