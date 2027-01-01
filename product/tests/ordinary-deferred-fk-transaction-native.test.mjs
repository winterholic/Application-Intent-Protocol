// Ordinary FK transaction deferral and definitive same-key recovery.
// Test-owned neutral rows; no access-policy change or external dependency.
import assert from "node:assert/strict";
import {after,test} from "node:test";
import {createHash,randomUUID} from "node:crypto";
import {readFileSync,writeFileSync} from "node:fs";
import {spawn} from "node:child_process";
import {once} from "node:events";
import {join} from "node:path";
import {cleanupTemp,startFixture,psql,run,binary,root} from "../test-support/service-fixture.mjs";
import {requireTestDatabase} from "../test-support/postgres-guard.mjs";
import {pythonRun,sdkEntry,tsClient} from "./final-support.mjs";
const definition=`
resource Reader { fields { id: Id } }
actor Reader
resource Folder {
 fields { id: Id; label: Text }
 rows read when true
 transition retire { from true; allow true; delete }
 expose apply retire { target id; bulk maxRows 1 }
 expose read { select id,label;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000} }
}
resource Item {
 fields { id: Id; folder: Folder; label: Text }
 rows read when true
 transition retire { from true; allow true; delete }
 expose apply retire { target id; bulk maxRows 1 }
 expose read { select id,label;sort id;budget {rows 10;depth 1;deadline 2s;cost 1000} }
}
resource Meter {
 fields { id: Id; marks: Int(0..10) }
 rows read when true
 transition bump { from true; allow true; to marks = marks + 1 }
 expose apply bump { target id; bulk maxRows 1 }
}
`;
const seed="INSERT INTO ${S}.reader(id) VALUES(1); INSERT INTO ${S}.folder(id,label) VALUES(1,'archive'),(2,'keep'); INSERT INTO ${S}.item(id,folder_id,label) VALUES(11,1,'record'),(21,2,'keep'); INSERT INTO ${S}.meter(id,marks) VALUES(1,0);";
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
 const config=join(f.dir,"adopt-fk.json"),mapping=join(f.dir,"adopt-fk-mapping.json");
 const settings={...JSON.parse(readFileSync(f.configPath,"utf8")),schema};
 assert.equal(psql("SELECT count(*) FROM pg_namespace WHERE nspname IN ('"+src+"','"+schema+"','"+infra+"')"),"0");
 let created=false,attempted=false,primary;const peers=[];
 const cleanup=async()=>{for(const peer of peers)await peer.stop();await primary?.stop();if(attempted)psql("DROP SCHEMA IF EXISTS "+schema+" CASCADE; DROP SCHEMA IF EXISTS "+infra+" CASCADE");if(created)psql("DROP SCHEMA "+src+" CASCADE");};
 const structure=()=>JSON.parse(psql("SELECT json_build_object('columns',(SELECT json_agg(json_build_array(table_name,column_name,data_type,is_nullable,column_default,numeric_precision,numeric_scale) ORDER BY table_name,column_name) FROM information_schema.columns WHERE table_schema='"+src+"'),'constraints',(SELECT json_agg(pg_get_constraintdef(c.oid) ORDER BY r.relname,c.conname) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"'))"));
 try{
  psql("BEGIN; CREATE SCHEMA "+src+"; CREATE TABLE "+src+".reader(id bigint PRIMARY KEY); CREATE TABLE "+src+".folder(id bigint PRIMARY KEY,label text NOT NULL); CREATE TABLE "+src+".item(id bigint PRIMARY KEY,folder_id bigint NOT NULL REFERENCES "+src+".folder(id) DEFERRABLE INITIALLY DEFERRED,label text NOT NULL); CREATE TABLE "+src+".meter(id bigint PRIMARY KEY,marks bigint NOT NULL); "+seed.replaceAll("${S}",src)+" COMMIT;");
  created=true;const baseline=structure();
  writeFileSync(config,JSON.stringify(settings));const aip=(...args)=>JSON.parse(run(binary,["service",...args],{cwd:f.dir}));
  assert.equal(aip("introspect","--config",config,"--source-schema",src,"--out",join(f.dir,"adopt-fk-draft.aip"),"--mapping-out",mapping).ok,true);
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
for(const wire of ["decimal","safe"])for(const profile of ["managed","adopted"])test("ordinary FK constraint timing "+profile+" "+wire,{timeout:120000},async()=>{
 const f=await startFixture({definition,seed,wire,actors:{reader:1},sdkImport:sdkEntry,serve:profile==="managed"});
 let env,cleanup=async()=>{},restart;
 try{
  if(profile==="adopted"){env=await adopted(f);cleanup=env.cleanup;restart=env.restart;}
  else{env={src:f.schema,schema:f.schema,infra:infraName(f.schema),base:f.base,dir:f.dir,tokens:f.tokens,addInstance:()=>f.addInstance(),structureUnchanged:()=>{}};restart=async()=>{await f.restart();return f.base;};}
  const id=n=>wire==="safe"?n:String(n),{src,schema,infra}=env;
  const fk=JSON.parse(psql("SELECT json_agg(json_build_array(c.condeferrable,c.condeferred,pg_get_constraintdef(c.oid))) FROM pg_constraint c JOIN pg_class r ON r.oid=c.conrelid JOIN pg_namespace n ON n.oid=r.relnamespace WHERE n.nspname='"+src+"' AND r.relname='item' AND c.contype='f'"));
  assert.equal(fk.length,1);assert.deepEqual(fk[0].slice(0,2),profile==="adopted"?[true,true]:[false,false]);
  const state=()=>JSON.parse(psql("SELECT json_build_object('folders',(SELECT json_agg(json_build_array(id,label) ORDER BY id) FROM "+src+".folder),'items',(SELECT json_agg(json_build_array(id,folder_id,label) ORDER BY id) FROM "+src+".item),'marks',(SELECT marks FROM "+src+".meter WHERE id=1),'journal',(SELECT COALESCE(json_agg(key ORDER BY key),'[]'::json) FROM "+schema+".aip_idem),'audit',(SELECT count(*) FROM "+infra+".aip_audit))"));
  const initial=state();assert.deepEqual(initial,{folders:[[1,"archive"],[2,"keep"]],items:[[11,1,"record"],[21,2,"keep"]],marks:0,journal:[],audit:0});
  const client=await tsClient(env,"reader"),step=(apply,n)=>({apply,target:{ids:[id(n)]}});
  const bump=step("Meter.bump",1),parent=step("Folder.retire",1),child=step("Item.retire",11);
  const failure={atomic:[bump,parent]};
  function definitiveRefusal(out){
   assert.equal(out.ok,false,JSON.stringify(out));assert.equal(out.code,"WIRE.REFERENCE_CONFLICT");assert.equal(out.retry,"never");
   assert.match(out.msg??"",profile==="adopted"?/^커밋:/u:/^삭제:/u);
   const serialized=JSON.stringify(out);
   for(const physical of [src,schema,infra,"item_folder_id_fkey"])assert.ok(!serialized.includes(physical), "physical storage names must not appear in the definitive receipt");
  }
  const denied=await client.bundle(failure,{key:"correctable"});
  definitiveRefusal(denied);assert.deepEqual(client.pending(),[]);
  assert.deepEqual(state(),initial);
  const pyFailure=pythonRun(env,`
q=json.loads(os.environ["REQUEST"])
out=client.bundle(q["atomic"],key="py-refusal")
print(json.dumps({"out":out,"pending":client.pending()}))
`,{token:"reader",env:{REQUEST:JSON.stringify(failure)}});
  definitiveRefusal(pyFailure.out);assert.deepEqual(pyFailure.pending,[]);assert.deepEqual(state(),initial);
  // Exact existing physical FK timing changes whether parent-first is legal.
  const parentFirst={atomic:[bump,parent,child]},childFirst={atomic:[bump,child,parent]};
  if(profile==="managed"){
   const wrong=await client.bundle(parentFirst,{key:"correctable"});definitiveRefusal(wrong);assert.deepEqual(state(),initial);
  }
  const corrected=profile==="adopted"?parentFirst:childFirst;
  const done=await client.bundle(corrected,{key:"correctable"});
  assert.equal(done.ok,true,JSON.stringify(done));assert.deepEqual(done.tags,["Folder","Item","Meter"]);
  assert.deepEqual(done.applied.map(x=>x.changed),profile==="adopted"?[[id(1)],[id(1)],[id(11)]]:[[id(1)],[id(11)],[id(1)]]);
  const final=state();assert.deepEqual(final,{folders:[[2,"keep"]],items:[[21,2,"keep"]],marks:1,journal:["correctable"],audit:3});
  await assert.doesNotReject(async()=>{env.structureUnchanged();});
  env.base=await restart();
  const replay=pythonRun(env,`
q=json.loads(os.environ["REQUEST"])
out=client.bundle(q["atomic"],key="correctable")
rows=binding.read_item(client,{"read":"Item","select":["id","label"],"sort":[{"field":"id"}]})
print(json.dumps({"out":out,"rows":rows,"pending":client.pending()}))
`,{token:"reader",env:{REQUEST:JSON.stringify(corrected)}});
  assert.equal(replay.out.ok,true,JSON.stringify(replay));assert.equal(replay.out.replayed,true);assert.deepEqual(replay.out.applied,done.applied);assert.deepEqual(replay.out.tags,done.tags);assert.deepEqual(replay.pending,[]);
  assert.deepEqual(replay.rows,[{id:id(21),label:"keep"}]);assert.deepEqual(state(),final);env.structureUnchanged();
  console.log(JSON.stringify({wire,profile,fk,code:denied.code,retry:denied.retry,pyCode:pyFailure.out.code,stage:denied.msg,redacted:true,correctedOrder:profile==="adopted"?"parent-first":"child-first",final,replayed:replay.out.replayed}));
 }finally{try{await cleanup();}finally{await f.stop();}}
});
